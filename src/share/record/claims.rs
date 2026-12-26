//! Who used a link, and what becomes of it (Decision 017, amendment 1, "Connecting").
//!
//! The first request that proves it has a link claims it. Nothing is answered, searched or
//! connected then: the owner types the four digits the person sent, and only a match uses the
//! link. A link that fails before that (three wrong entries, the 24 hours, a claim that does
//! not fit) is over, with its secret, digits and question. The share it was for goes on
//! without one until its own last day, for the same person, until the owner makes a new link.
//!
//! As everywhere in the record, a change here is one on the caller's copy, and nothing is
//! shown or sent before it is committed.

use super::*;
use crate::share::connect::{Claimant, Device, Digits, Envelope, Kind, Question};
use crate::share::setup::Step;

/// How many wrong entries end a link.
pub const TRIES: u8 = 3;
/// How long the digits work once the owner has seen that somebody used the link.
pub const DIGITS_LAST: Duration = Duration::hours(24);

/// Why a link ended before anybody was connected by it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Lost {
    /// Nobody used it in time.
    Unused,
    /// Three wrong entries.
    Tries,
    /// The time for the digits, or the link's own, passed.
    Late,
    /// Somebody used it who can't be the person it is for.
    Misfit,
    /// The relay never said whether it made the room.
    Room,
}

/// A link in use by one request that waits for its digits.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Claim {
    pub(super) by: Claimant,
    digits: String,
    /// The question's object, as it arrived.
    question: Option<String>,
    left: u8,
    /// Set when the owner is first shown the claim, and never moved.
    #[serde(with = "time::serde::rfc3339::option")]
    pub(super) ends: Option<OffsetDateTime>,
}

/// How this inbox knows a contact.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    /// Connected by a link.
    Linked,
    /// Paired by comparing codes.
    Coded,
    /// Ended; the name is taken until it is retired.
    Ended,
}

/// A contact as the inbox has it at this moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contact {
    pub name: String,
    pub relay: String,
    pub who: Device,
    pub how: How,
}

/// Where a share goes if the digits match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub name: String,
    /// A contact there is; otherwise the match makes one of this name.
    pub known: bool,
}

/// Why a claim can't be from the person the link is for. Each names a contact there is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Misfit {
    /// Another account than this contact's.
    Account(String),
    /// This contact's account, with another device or key.
    Device(String),
    /// It is the account and device of another contact.
    Theirs(String),
    /// It is this contact, who has the project already.
    Has(String),
}

impl Misfit {
    /// The contact it names.
    pub fn name(&self) -> &str {
        match self {
            Misfit::Account(n) | Misfit::Device(n) | Misfit::Theirs(n) | Misfit::Has(n) => n,
        }
    }
}

/// What an envelope did. Only a proven one does anything.
#[derive(Debug, PartialEq, Eq)]
pub enum Taken {
    /// Nothing is sent. `changed` says whether there is something to commit.
    Silence { changed: bool },
    /// The link has a claimant now. Nothing is sent.
    Claimed,
    /// The request that was accepted already, once more: the owner's side goes on from where
    /// it stands. The share's ID.
    Again(String),
    /// Another request for a link that is used: the one fixed refusal, to send.
    Refuse(Box<Envelope>),
}

/// A claim as the owner sees it before the digits. Neither the digits nor the question.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    pub share: String,
    /// The attempt that is shown: digits typed for it are used for no other.
    pub connect: String,
    pub project: String,
    /// The name typed when the link was made.
    pub typed: String,
    pub place: Place,
    pub asked: bool,
    pub ends: OffsetDateTime,
    pub left: u8,
}

/// What there is to show of a claim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Look {
    Digits(Shown),
    /// The link is over; the share waits for a new one.
    Misfit {
        typed: String,
        why: Misfit,
    },
    Late,
    /// No claim waits on that share.
    Nothing,
}

/// What four digits did.
#[derive(Debug, PartialEq, Eq)]
pub enum Entered {
    /// The link is used. The first question, if one was asked and has not ended.
    Matched {
        by: Claimant,
        place: Place,
        question: Option<Question>,
        /// It was asked, but its time passed.
        late: bool,
    },
    Wrong {
        left: u8,
    },
    /// The third wrong entry: the link is over.
    Last,
    /// The account that asked has not the device and keys any more that it asked with: the
    /// link is over. Nothing was compared.
    Gone,
    /// Something changed since the screen: nothing was compared and no try used.
    Moved(Look),
    /// The copy was no longer the one the owner said yes to: the share has ended.
    Altered,
}

impl Contact {
    fn is(&self, relay: &str, who: &Device) -> bool {
        self.relay == relay && self.who == *who
    }
}

impl Shares {
    /// Takes in a connect message that was decrypted from `sender`, a device the relay says
    /// belongs to that account now.
    pub fn take(
        &mut self,
        envelope: &Envelope,
        sender: &Device,
        contacts: &[Contact],
        now: OffsetDateTime,
    ) -> Taken {
        let silence = Taken::Silence { changed: false };
        let by = envelope.by();
        let holds = |s: &Share| s.any_link().is_some_and(|l| l.id() == envelope.link_id());
        let Some(at) = self.shares.iter().position(holds) else {
            return silence;
        };
        let share = &mut self.shares[at];
        let link = share.any_link().expect("just found").clone();
        if !envelope.proves(Kind::Connect, &link) || by.who != *sender {
            return silence;
        }
        let over = share.until <= now;
        match &mut share.state {
            _ if over => silence,
            State::Live { .. } => {
                let coded = |c: &Contact| c.who.user == by.who.user && c.how == How::Coded;
                let Some(digits) = envelope.digits() else {
                    return silence;
                };
                if link.until().is_none_or(|u| u <= now) || contacts.iter().any(coded) {
                    return silence;
                }
                let claim = Claim {
                    by,
                    digits: digits.text(),
                    question: envelope.question().map(|q| q.object()),
                    left: TRIES,
                    ends: None,
                };
                share.state = State::Claimed {
                    link: Box::new(link),
                    claim: Box::new(claim),
                };
                Taken::Claimed
            }
            State::Claimed { claim, .. } => {
                let changed = claim.by != by && share.others < u32::MAX;
                share.others += u32::from(changed);
                Taken::Silence { changed }
            }
            State::Used { by: used, .. } if *used == by => Taken::Again(share.id.clone()),
            State::Used { .. } => {
                share.others = share.others.saturating_add(1);
                match Envelope::answer(&link, &by, false) {
                    Ok(refusal) => Taken::Refuse(Box::new(refusal)),
                    Err(_) => Taken::Silence { changed: true },
                }
            }
            State::Unlinked { .. } | State::Ended { .. } => silence,
        }
    }

    /// Whether anyone can come by a link now: only then are strangers' messages looked at.
    pub fn listening(&self, now: OffsetDateTime) -> bool {
        let open = |s: &Share| s.any_link().is_some() && s.until > now;
        self.shares.iter().any(open)
    }

    /// Whether this request was made with the secret of a link that is kept here. It says
    /// nothing yet about the account and device it names.
    pub fn knows(&self, envelope: &Envelope) -> bool {
        let mut links = self.shares.iter().filter_map(Share::any_link);
        let link = links.find(|l| l.id() == envelope.link_id());
        link.is_some_and(|l| envelope.proves(Kind::Connect, l))
    }

    /// The shares whose link is claimed, oldest share first.
    pub fn waiting(&self) -> Vec<&str> {
        let waits = |s: &&Share| matches!(s.state, State::Claimed { .. });
        self.shares.iter().filter(waits).map(Share::id).collect()
    }

    /// Prepares a claim for the owner's eyes. The first time, this sets the end of its digits,
    /// so what it returns is shown only after a commit. A claim that is late or can't be from
    /// the person the link is for ends the link here.
    pub fn look(&mut self, id: &str, contacts: &[Contact], now: OffsetDateTime) -> Look {
        self.expire(now);
        let Some(at) = self.shares.iter().position(|s| s.id == id) else {
            return Look::Nothing;
        };
        let place = self.place(at, contacts);
        let share = &mut self.shares[at];
        let State::Claimed { link, claim } = &mut share.state else {
            let late = matches!(
                share.state,
                State::Unlinked {
                    why: Lost::Late,
                    told: false
                }
            );
            return if late { Look::Late } else { Look::Nothing };
        };
        let place = match place {
            Ok(place) => place,
            Err(why) => {
                let typed = share.whom.clone();
                self.unlink(at, Lost::Misfit);
                return Look::Misfit { typed, why };
            }
        };
        let last = link.until().unwrap_or(now).min(share.until);
        let ends = *claim
            .ends
            .get_or_insert_with(|| whole(now + DIGITS_LAST).min(last));
        Look::Digits(Shown {
            share: share.id.clone(),
            connect: claim.by.connect.clone(),
            project: share.project.clone(),
            typed: share.whom.clone(),
            place,
            asked: claim.question.is_some(),
            ends,
            left: claim.left,
        })
    }

    /// The rooms that are still being made.
    pub fn connecting(&self) -> impl Iterator<Item = &Share> {
        let open = |s: &&Share| s.setup().is_some_and(|w| !w.ready());
        self.shares.iter().filter(open)
    }

    /// Records the next step of making a share's room. False, and nothing changed, if the
    /// share has ended meanwhile or the step does not follow.
    pub fn step(&mut self, share: &str, operation: &str, to: Step) -> bool {
        self.shares.iter_mut().any(|s| match &mut s.state {
            State::Used { setup, .. } if s.id == share && setup.operation() == operation => {
                setup.advance(to.clone())
            }
            _ => false,
        })
    }

    /// The relay refused to make the room and said so. See [`Setup::not_made`].
    pub fn not_made(&mut self, share: &str, operation: &str) -> bool {
        self.shares.iter_mut().any(|s| match &mut s.state {
            State::Used { setup, .. } if s.id == share && setup.operation() == operation => {
                setup.not_made()
            }
            _ => false,
        })
    }

    /// Ends the links whose room never showed itself. The shares stay.
    pub fn give_up(&mut self, now: OffsetDateTime) -> bool {
        let lost = |s: &Share| s.setup().is_some_and(|w| w.given_up(now));
        let lost: Vec<usize> = (0..self.shares.len())
            .filter(|at| lost(&self.shares[*at]))
            .collect();
        for at in &lost {
            self.unlink(*at, Lost::Room);
        }
        !lost.is_empty()
    }

    /// Who made the attempt that is shown, while it still waits.
    pub fn claimant(&self, shown: &Shown) -> Option<&Claimant> {
        let share = self.shares.iter().find(|s| s.id == shown.share)?;
        match &share.state {
            State::Claimed { claim, .. } if claim.by.connect == shown.connect => Some(&claim.by),
            _ => None,
        }
    }

    /// The relay shows this claimant's account with another device or key now.
    pub fn gone(&mut self, shown: &Shown) -> Entered {
        if self.claimant(shown).is_none() {
            return Entered::Moved(Look::Nothing);
        }
        let at = self.shares.iter().position(|s| s.id == shown.share);
        self.unlink(at.expect("just found"), Lost::Misfit);
        Entered::Gone
    }

    /// Four digits the owner typed for the claim on the screen, and for no other. What this
    /// says is told only after the change is committed.
    pub fn enter(
        &mut self,
        inbox: &Path,
        shown: &Shown,
        typed: &Digits,
        contacts: &[Contact],
        now: OffsetDateTime,
    ) -> Entered {
        match self.look(&shown.share, contacts, now) {
            Look::Digits(same) if same.connect == shown.connect && same.place == shown.place => {}
            other => return Entered::Moved(other),
        }
        let at = self.shares.iter().position(|s| s.id == shown.share);
        let at = at.expect("just looked at");
        let share = &mut self.shares[at];
        let State::Claimed { link, claim } = &mut share.state else {
            return Entered::Moved(Look::Nothing);
        };
        if !Digits::read(&claim.digits).is_some_and(|d| d.same(typed)) {
            claim.left = claim.left.saturating_sub(1);
            let left = claim.left;
            if left > 0 {
                return Entered::Wrong { left };
            }
            self.unlink(at, Lost::Tries);
            return Entered::Last;
        }
        if copy::open(inbox, &share.revision, &share.digest).is_err() {
            self.end(at, End::Altered);
            return Entered::Altered;
        }
        let by = claim.by.clone();
        let asked = claim
            .question
            .as_deref()
            .and_then(|q| Question::read(q).ok());
        let late = asked.as_ref().is_some_and(|q| q.until() <= now);
        let question = asked.filter(|_| !late);
        share.state = State::Used {
            setup: Setup::new(link.id(), &by.connect),
            link: link.clone(),
            by: by.clone(),
            question: question.as_ref().map(Question::object),
        };
        share.whom.clone_from(&shown.place.name);
        // An ended share of that project and person gives its place to this one.
        let (id, project) = (share.id.clone(), share.project.clone());
        self.shares
            .retain(|s| s.id == id || s.ended().is_none() || !s.is(&project, &shown.place.name));
        Entered::Matched {
            by,
            place: shown.place.clone(),
            question,
            late,
        }
    }

    /// Whose the share of a claim will be: by account, device and whole key, never by the
    /// typed name alone.
    fn place(&self, at: usize, contacts: &[Contact]) -> Result<Place, Misfit> {
        let share = &self.shares[at];
        let State::Claimed { link, claim } = &share.state else {
            return Err(Misfit::Account(share.whom.clone()));
        };
        let (relay, who) = (link.relay(), &claim.by.who);
        let fits = |c: &&Contact| c.how == How::Linked && c.is(relay, who);
        // Whom it has to be: the contact the link was made for, or the one that has the
        // typed name by now.
        let meant = match &share.bound {
            Some(b) => {
                let made_for = |c: &&Contact| c.is(&b.relay, &b.device());
                Some(contacts.iter().find(made_for))
            }
            None => {
                let named = contacts.iter().find(|c| c.name == share.whom);
                named.map(Some)
            }
        };
        let mut fitting = contacts.iter().filter(fits);
        let known = match (meant, fitting.next(), fitting.next()) {
            (Some(Some(meant)), _, _) if fits(&meant) => meant,
            (Some(meant), other, _) => {
                let name = meant.map_or(&share.whom, |c| &c.name).clone();
                let user = share.bound.as_ref().map(|b| b.user.as_str());
                let user = user.or(meant.map(|c| c.who.user.as_str()));
                return Err(match other {
                    _ if user == Some(who.user.as_str()) => Misfit::Device(name),
                    Some(other) => Misfit::Theirs(other.name.clone()),
                    None => Misfit::Account(name),
                });
            }
            (None, Some(one), None) => one,
            (None, ..) => {
                // A known account never becomes a new contact.
                return match contacts.iter().find(|c| c.who.user == who.user) {
                    Some(c) => Err(Misfit::Device(c.name.clone())),
                    None => Ok(Place {
                        name: share.whom.clone(),
                        known: false,
                    }),
                };
            }
        };
        let has = |s: &Share| {
            s.id != share.id
                && matches!(&s.state, State::Used { by, .. } if by.who == *who)
                && same_project(&s.project, &share.project)
        };
        // Two live shares of one project never have one name.
        let named = |s: &Share| {
            s.id != share.id && s.ended().is_none() && s.is(&share.project, &known.name)
        };
        if self.shares.iter().any(|s| has(s) || named(s)) {
            return Err(Misfit::Has(known.name.clone()));
        }
        Ok(Place {
            name: known.name.clone(),
            known: true,
        })
    }

    /// The end of a link nobody was connected by. Its secret, the claim, the digits and the
    /// question are gone with this; the share stays, without a link.
    pub(super) fn unlink(&mut self, at: usize, why: Lost) {
        // The owner is told at once of what ends while they type, and `links` shows the rest.
        let told = !matches!(why, Lost::Late | Lost::Room);
        self.shares[at].state = State::Unlinked { why, told };
    }

    /// Ends what is over at `now` of links and claims. Says whether anything did.
    pub(super) fn expire_links(&mut self, now: OffsetDateTime) -> bool {
        let mut any = false;
        for at in 0..self.shares.len() {
            let past = |link: &Link| link.until().is_none_or(|u| u <= now);
            let why = match &self.shares[at].state {
                State::Live { link } if past(link) => Lost::Unused,
                State::Claimed { link, claim }
                    if past(link) || claim.ends.is_some_and(|e| e <= now) =>
                {
                    Lost::Late
                }
                _ => continue,
            };
            self.unlink(at, why);
            any = true;
        }
        any
    }

    /// The owner ended a contact, or the contact's pinned device or key changed: all of the
    /// contact's shares end, with every link made for the contact. A claim by that device on
    /// a link for somebody else ends that link only. The names of the ended projects.
    pub fn end_contact(&mut self, contact: &Contact, why: End) -> Vec<String> {
        let mut ended = Vec::new();
        for at in 0..self.shares.len() {
            let share = &self.shares[at];
            let bound = |b: &Bound| contact.is(&b.relay, &b.device());
            let theirs = share.bound.as_ref().is_some_and(bound)
                || matches!(&share.state, State::Used { link, by, .. }
                    if contact.is(link.relay(), &by.who));
            let claims = matches!(&share.state, State::Claimed { link, claim }
                if contact.is(link.relay(), &claim.by.who));
            if theirs && share.ended().is_none() {
                ended.push(share.project.clone());
                self.end(at, why);
                // They read it in the answer to what they typed, or as the reason of the stop.
                self.shares[at].state = State::Ended { why, told: true };
            } else if claims {
                self.unlink(at, Lost::Misfit);
            }
        }
        ended
    }

    /// The contact has another name now: so have the shares that are theirs. A name that was
    /// only typed for a link stays what it was.
    pub fn rename(&mut self, contact: &Contact, name: &str) {
        for share in &mut self.shares {
            let bound = |b: &Bound| contact.is(&b.relay, &b.device());
            let theirs = share.bound.as_ref().is_some_and(bound)
                || matches!(&share.state, State::Used { link, by, .. }
                    if contact.is(link.relay(), &by.who));
            if theirs {
                name.clone_into(&mut share.whom);
            }
        }
    }
}

#[cfg(test)]
#[path = "claims_tests.rs"]
mod tests;
