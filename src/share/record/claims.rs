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
    /// Ended; the name is taken until it is retired. `by_owner`: known to be the owner's own
    /// decision, and not another device or key.
    Ended { by_owner: bool },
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
    /// Another request for a link that is used: the one fixed refusal is due. What is sent is
    /// what [`Shares::refusal`] says when it can leave.
    Refuse(Box<Late>),
}

/// A request that came too late, and what it was too late for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Late {
    share: String,
    link: String,
    /// The request that was accepted.
    accepted: Claimant,
    /// The one that came too late.
    by: Claimant,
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
    /// The copy could not be read now. Nobody is connected, no try was used, the claim waits.
    Unread,
}

impl Contact {
    fn is(&self, relay: &str, who: &Device) -> bool {
        self.relay == relay && self.who == *who
    }
}

impl Share {
    /// Its link, whatever became of it, while anything sent with it may be answered. Past
    /// that a room that is being made goes on, but nothing more is said to a request.
    pub(super) fn open_link(&self, now: OffsetDateTime) -> Option<&Link> {
        let link = self.any_link()?;
        (self.until > now && link.until().is_some_and(|u| u > now)).then_some(link)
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
        let holds = |s: &Share| {
            s.open_link(now)
                .is_some_and(|l| l.id() == envelope.link_id())
        };
        let Some(at) = self.shares.iter().position(holds) else {
            return silence;
        };
        let share = &mut self.shares[at];
        let link = share.any_link().expect("just found").clone();
        if !envelope.proves(Kind::Connect, &link) || by.who != *sender {
            return silence;
        }
        match &mut share.state {
            State::Live { .. } => {
                let coded = |c: &Contact| c.who.user == by.who.user && c.how == How::Coded;
                let Some(digits) = envelope.digits() else {
                    return silence;
                };
                if contacts.iter().any(coded) {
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
            State::Used { by: used, .. } => {
                share.others = share.others.saturating_add(1);
                Taken::Refuse(Box::new(Late {
                    share: share.id.clone(),
                    link: link.id().to_owned(),
                    accepted: used.clone(),
                    by,
                }))
            }
            State::Unlinked { .. } | State::Ended { .. } => silence,
        }
    }

    /// The refusal for a request that came too late, and until when it may leave. `None` if it
    /// is not due any more: the share is over or its time is, the link is another one or its
    /// time is over, or the request that was accepted is not the one it was.
    pub fn refusal(&self, late: &Late, now: OffsetDateTime) -> Option<(Envelope, OffsetDateTime)> {
        let share = self.shares.iter().find(|s| s.id == late.share)?;
        let State::Used { by, .. } = &share.state else {
            return None;
        };
        let link = share.open_link(now).filter(|l| l.id() == late.link)?;
        if *by != late.accepted || *by == late.by {
            return None;
        }
        let refusal = Envelope::answer(link, &late.by, false).ok()?;
        Some((refusal, link.until()?.min(share.until)))
    }

    /// Whether anyone can come by a link now: only then are strangers' messages looked at.
    /// Nobody new comes by a link whose room is ready.
    pub fn listening(&self, now: OffsetDateTime) -> bool {
        let ready = |s: &Share| s.setup().is_some_and(Setup::ready);
        let open = |s: &Share| s.open_link(now).is_some() && !ready(s);
        self.shares.iter().any(open)
    }

    /// The end of the link this request was made with, if its secret is kept here and it is
    /// not over. It says nothing yet about the account and device the request names.
    pub fn knows(&self, envelope: &Envelope, now: OffsetDateTime) -> Option<OffsetDateTime> {
        let mut open = self.shares.iter().filter_map(|s| s.open_link(now));
        let link = open.find(|l| l.id() == envelope.link_id())?;
        link.until()
            .filter(|_| envelope.proves(Kind::Connect, link))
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
                    told: false,
                    ..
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
    /// share is over at `now` or the step does not follow.
    pub fn step(&mut self, share: &str, operation: &str, to: Step, now: OffsetDateTime) -> bool {
        self.shares.iter_mut().any(|s| match &mut s.state {
            State::Used { setup, .. }
                if s.id == share
                    && setup.operation() == operation
                    && s.until > now
                    // A room that was found too late is nobody's, however long the look took.
                    && !setup.given_up(now) =>
            {
                let went = setup.advance(to.clone());
                if let (true, Step::Ready { room }) = (went, &to) {
                    s.waiting.bind(operation, room, now);
                }
                went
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

    /// Whether the attempt that is shown can still be compared at `now`.
    pub fn waits(&mut self, shown: &Shown, now: OffsetDateTime) -> bool {
        self.expire(now);
        self.claimant(shown).is_some()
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
    /// says is told only after the change is committed. `clock` is read again once the copy
    /// was: a time that passed meanwhile has passed.
    pub fn enter(
        &mut self,
        inbox: &Path,
        shown: &Shown,
        typed: &Digits,
        contacts: &[Contact],
        clock: &dyn Fn() -> OffsetDateTime,
    ) -> Entered {
        let same = |look: &Look| matches!(look, Look::Digits(l) if l.connect == shown.connect && l.place == shown.place);
        let look = self.look(&shown.share, contacts, clock());
        if !same(&look) {
            return Entered::Moved(look);
        }
        let at = self.shares.iter().position(|s| s.id == shown.share);
        let at = at.expect("just looked at");
        let share = &mut self.shares[at];
        let State::Claimed { claim, .. } = &mut share.state else {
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
        match self.verified(inbox, at) {
            Ok(_) => {}
            Err(Refused::Unread) => return Entered::Unread,
            Err(_) => return Entered::Altered,
        }
        let now = clock();
        let look = self.look(&shown.share, contacts, now);
        if !same(&look) {
            return Entered::Moved(look);
        }
        let share = &mut self.shares[at];
        let State::Claimed { link, claim } = &share.state else {
            return Entered::Moved(Look::Nothing);
        };
        let by = claim.by.clone();
        let asked = claim
            .question
            .as_deref()
            .and_then(|q| Question::read(q).ok());
        let late = asked.as_ref().is_some_and(|q| q.until() <= now);
        let question = asked.clone().filter(|_| !late);
        share.state = State::Used {
            setup: Setup::new(link.id(), &by.connect),
            link: link.clone(),
            by: by.clone(),
        };
        if let Some(asked) = &asked {
            // With the match, in one commit. One that ended meanwhile is only counted.
            share.waiting.take(Some(asked), None, now);
        }
        share.whom.clone_from(&shown.place.name);
        // An ended share of that project and person gives its place to this one.
        let (id, project) = (share.id.clone(), share.project.clone());
        self.replace(&project, &shown.place.name, Some(&id));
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
        let link = self.shares[at].any_link().map(|l| l.id().to_owned());
        let link = link.unwrap_or_default();
        self.shares[at].waiting.end();
        self.shares[at].state = State::Unlinked { why, link, told };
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
                // An owner who ended the contact reads it in the answer. A device that changed
                // is still to be told, also after a stop before the window could say it.
                if let State::Ended { told, .. } = &mut self.shares[at].state {
                    *told = why == End::Revoked;
                }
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
