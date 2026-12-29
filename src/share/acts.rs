//! What an owner can do with shares. Each act changes the record in memory; the caller
//! commits it whole before anything is told, and removes unneeded copies after that.

use std::path::Path;

use time::OffsetDateTime;

use super::attempt::Line;
use super::connect::Digits;
use super::link::Link;
use super::record::{
    same_project, Bound, Contact, End, Entered, Look, Lost, Owner, Refused, Seen, Share, Shares,
    Shown, Unused, Yes,
};
use super::talk::Agreed;
use crate::relay::Origin;

/// This inbox, as a link names it.
pub struct Me<'a> {
    pub inbox: &'a Path,
    pub user: &'a str,
    pub device: &'a str,
    pub key: &'a str,
    /// The account's master key; only acts that make a link need it.
    pub master: &'a str,
    /// Used only when the owner never gave a name: the first part of the account's.
    pub from: &'a str,
    /// The contacts there are now.
    pub contacts: &'a [Contact],
}

/// An owner's act. The relay is the one this session is on.
pub enum Act {
    /// What is shared now. Shares whose end has come end here.
    List,
    /// The owner's yes to exactly this copy.
    Share {
        agreed: Agreed,
        /// The contact whose name was on the screen, whole; `None` for somebody new.
        bound: Option<Box<Bound>>,
        relay: Origin,
    },
    /// With one person when `whom` is not given and there is only one.
    Stop {
        project: String,
        whom: Option<String>,
    },
    /// The same, and only what this inbox shares: never what that person shares with it.
    StopWith { project: String, whom: String },
    NewLink {
        project: String,
        whom: Option<String>,
        relay: Origin,
    },
    AddGuests {
        invites: Vec<String>,
        until: OffsetDateTime,
    },
    /// The name in links made from now on.
    Name(String),
    /// Before the message is shown: may it be? See [`Shares::ready`].
    Ready {
        revision: String,
        link: String,
        changed: bool,
    },
    /// The digits of a claimed link are to be asked for. The first time starts their 24 hours.
    Digits {
        project: String,
        whom: Option<String>,
    },
    /// Four digits, typed below that screen.
    Enter { shown: Box<Shown>, typed: Digits },
    /// The owner has seen this. See [`Shares::told`].
    Told(Vec<Seen>),
    /// The owner has seen that a link they used came to nothing: the request's ID.
    Heard(String),
    /// About a link this inbox was sent.
    Mine(super::attempt::Act),
    /// About the questions that wait for the owner.
    Question(super::opened::Act),
    /// Is any of this still there, before the window rings for it? Changes nothing.
    Still(Vec<super::bell::Arrival>),
}

impl Act {
    /// Whether it makes a link, which names this inbox's own keys.
    pub fn makes_link(&self) -> bool {
        matches!(self, Act::Share { .. } | Act::NewLink { .. })
    }
}

/// One share as the screens show it: no secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub project: String,
    pub folder: String,
    pub whom: String,
    pub until: OffsetDateTime,
    pub link: LinkState,
    /// The copy's own name: what tells two shares apart. Not shown.
    pub revision: String,
    pub ended: Option<End>,
    /// Why its last link is over, if the share goes on without one.
    pub lost: Option<Lost>,
    /// The ID of its link, or of the last one if that is over. Not shown.
    pub link_id: Option<String>,
    /// The questions that wait for the owner; and, of a share that ended, those that ended with
    /// it.
    pub waiting: usize,
    pub cut: usize,
    /// It ended while it was still connecting: its room is left, which the other person can see.
    pub leaves: bool,
    /// Answers that are saved until the two are connected.
    pub saved: usize,
}

/// How far the link of a share has come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkState {
    /// Not used; its end.
    Unused(OffsetDateTime),
    /// Used, and the digits are still to be typed: until when, once the owner was asked.
    Claimed(Option<OffsetDateTime>),
    /// The digits matched; the room for the two is not ready yet.
    Connecting,
    /// The room is ready: questions can be asked.
    Connected,
    /// It is over; the share goes on without one.
    None,
}

/// What happened to a link without the owner doing anything just then.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkNews {
    /// Somebody used it; its digits can be typed. `opening`: it waited while the inbox was
    /// closed.
    Used { row: Row, opening: bool },
    /// The room is ready. `known`: the contact was connected before, by another share.
    Connected {
        project: String,
        name: String,
        known: bool,
        /// What was asked with the request, and can be opened from now on.
        waits: Option<super::opened::Waits>,
    },
    /// The link ended, and the share goes on without one.
    Over(Row),
    /// The other side: this inbox used a link, and its owner's inbox accepted it.
    Accepted { project: String, from: String },
    /// This inbox is in the room: it is connected to the project. `known`: its owner was a
    /// contact before.
    Joined {
        project: String,
        name: String,
        known: bool,
        /// A question went along.
        asks: bool,
    },
    /// A question came, and waits for the owner.
    Asked(super::opened::Waits),
    /// Whether this answer left stays unknown.
    Unsettled(super::opened::Unsettled),
    /// How a question of this inbox's own stands now, or its answer.
    Tells(Box<super::asked::Tells>),
    /// What became of an answer after the turn of the owner's yes.
    Answered(Box<super::opened::Said>),
    /// The share takes no new questions: more were sent than it can keep apart.
    Closed(Row),
    /// The relay has the request now, which it did not at once: the digits can be sent.
    Sent(Line),
    /// A link this inbox used came to nothing.
    NotConnected(super::attempt::Row),
    /// All shares with this contact ended.
    Ended {
        name: String,
        projects: Vec<String>,
        why: End,
        /// The copies of the ended shares, of whose end the owner is still to be told.
        revisions: Vec<String>,
    },
}

impl Row {
    pub(crate) fn of(share: &Share) -> Row {
        Row {
            project: share.project().to_owned(),
            folder: share.folder().to_owned(),
            whom: share.whom().to_owned(),
            until: share.until(),
            link: match share.link().and_then(Link::until) {
                Some(until) => LinkState::Unused(until),
                None if share.claimed() => LinkState::Claimed(share.digits_until()),
                None if share.setup().is_some_and(|s| s.ready()) => LinkState::Connected,
                None if share.used_by().is_some() => LinkState::Connecting,
                None => LinkState::None,
            },
            revision: share.revision().to_owned(),
            ended: share.ended(),
            lost: share.lost(),
            link_id: share.link_id().map(str::to_owned),
            waiting: share.waiting().questions().count(),
            saved: share.waiting().saved(),
            leaves: share.leaves_room(),
            cut: match share.ended() {
                Some(_) => share.waiting().cut_short(OffsetDateTime::now_utc()),
                None => 0,
            },
        }
    }

    /// What the owner has seen once this row's end, or its link's, was written.
    pub fn notice(&self) -> Option<Seen> {
        match self.ended {
            Some(why) => Some(Seen::End(self.revision.clone(), why)),
            None => self.link_id.clone().map(Seen::Link),
        }
    }
}

/// What an act did.
#[derive(Debug)]
pub enum Done {
    /// Whether any of what was asked about is still there.
    Still(bool),
    List {
        live: Vec<Row>,
        /// Ended without the owner, and not told yet.
        ended: Vec<Row>,
        unused: Unused,
        /// The name the owner gave with an earlier share.
        from: Option<String>,
        /// The contacts there are now.
        contacts: Vec<Contact>,
        /// What others share with this inbox; the agent adds it, from the other record.
        mine: Vec<Line>,
    },
    /// A share or a new link, with the link. A secret.
    Link {
        row: Row,
        link: Box<Link>,
        /// It took the place of another link, which works no longer.
        again: bool,
        /// If it holds an invitation: how many are still unused.
        left: Option<usize>,
    },
    Stopped {
        row: Row,
        /// Who still has this project.
        still: Vec<String>,
    },
    /// The digits of several links are waited for: nothing changed.
    WhichDigits(Vec<Row>),
    /// The project is shared with several people and none was named: nothing changed.
    Which {
        rows: Vec<Row>,
        /// A new link was asked for; otherwise an end.
        link: bool,
    },
    Guests {
        new: usize,
        /// How many of the block were here before.
        known: usize,
        unused: Unused,
    },
    /// No link: the contact it was for has another device or key.
    OtherDevice(Row),
    /// Somebody used the link: the question for the digits, or why there is none.
    Look(Box<Asked>, Look),
    /// What the digits did.
    Entered(Box<Asked>, Entered),
    /// The relay could not say now whether the claim still stands. No try was used.
    Unsure(Box<Shown>),
    /// The message with the link may be shown.
    Ready,
    /// The copy was changed: the share has ended, and nothing of it is shown. `made`: it had
    /// a new link by then.
    Altered {
        row: Row,
        made: bool,
    },
    /// The copy could not be read now, so there is no link, or with `made` no message to show
    /// for the link there is. Nothing ended. `guest`: a new link takes an invitation.
    Unread {
        row: Row,
        made: bool,
        guest: bool,
    },
    /// The end on the screen had passed by the yes: nothing was shared.
    Passed {
        folder: String,
    },
    /// Taken; links made from now on carry it.
    Name(String),
    Told,
    /// About a link this inbox was sent.
    Mine(Box<super::attempt::Done>),
    /// About the questions that wait for the owner.
    Question(super::opened::Done),
    /// Shared by this inbox and with it: which one is meant? Nothing changed.
    WhichWay {
        rows: Vec<Row>,
        mine: Vec<Line>,
    },
    /// Nothing changed.
    Refused(Refused),
}

/// The share a digits screen is about, and what the contact it would go to has already.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    pub row: Row,
    pub has: Vec<String>,
}

/// Whether another link for this share takes an invitation: not for a contact who is connected.
fn takes_invitation(shares: &Shares, row: &Row) -> bool {
    let this = |s: &&Share| s.revision() == row.revision;
    shares
        .all()
        .iter()
        .find(this)
        .is_some_and(|s| s.bound().is_none())
}

/// The projects this contact is connected to by a link.
fn has(shares: &Shares, name: &str) -> Vec<String> {
    let of = |s: &&Share| s.ended().is_none() && s.used_by().is_some() && s.whom() == name;
    let all = shares.all().iter().filter(of);
    all.map(|s| s.project().to_owned()).collect()
}

pub(crate) fn asked(shares: &Shares, row: Row, look: &Look) -> Box<Asked> {
    let name = match look {
        Look::Digits(shown) => &shown.place.name,
        Look::Misfit { why, .. } => why.name(),
        Look::Late | Look::Nothing => &row.whom,
    };
    let has = has(shares, name);
    Box::new(Asked { row, has })
}

/// Whether this name still means exactly this contact, connected by a link; or, without one,
/// nobody yet.
fn still_means(contacts: &[Contact], whom: &str, bound: Option<&Bound>) -> bool {
    use super::record::How;
    let mut named = contacts.iter().filter(|c| c.name == whom);
    let Some(bound) = bound else {
        return named.next().is_none();
    };
    let mut live = named.filter(|c| !matches!(c.how, How::Ended { .. }));
    let one = live.next();
    let same = |c: &Contact| c.how == How::Linked && Bound::to(c) == *bound;
    one.is_some_and(same) && live.next().is_none()
}

/// `clock` gives the time now; what takes long reads it again.
pub fn act(shares: &mut Shares, me: &Me<'_>, act: Act, clock: &dyn Fn() -> OffsetDateTime) -> Done {
    let now = clock();
    // Whatever is asked: a share whose end has come is over.
    shares.expire(now);
    match act {
        Act::List => Done::List {
            live: rows(shares, |s| s.ended().is_none()),
            ended: shares.untold().map(Row::of).collect(),
            unused: shares.guests_left(now),
            from: shares.from().map(str::to_owned),
            contacts: me.contacts.to_vec(),
            mine: Vec::new(),
        },
        Act::Share {
            agreed,
            bound,
            relay,
        } => {
            // A contact who is connected gets a link without an invitation, and only then.
            if agreed.connected != bound.is_some() {
                return Done::Refused(Refused::Form);
            }
            // The yes was for this person. If the name means another one now, or none, or
            // somebody new has become a contact, it is no yes to that.
            if !still_means(me.contacts, &agreed.whom, bound.as_deref()) {
                return Done::Refused(Refused::Person);
            }
            let yes = Yes {
                project: &agreed.project,
                folder: &agreed.folder,
                whom: &agreed.whom,
                bound: bound.map(|b| *b),
                revision: &agreed.revision,
                digest: &agreed.digest,
                until: agreed.until,
            };
            let owner = me.on(&relay, &agreed.from);
            let made = shares.share(me.inbox, &owner, &yes, &agreed.digest, now);
            if matches!(made, Err(Refused::Passed)) {
                return Done::Passed {
                    folder: agreed.folder,
                };
            }
            let made = made.map(Row::of);
            linked(shares, made, false, now)
        }
        Act::StopWith { project, whom } => {
            let whom = Some(whom);
            self::act(shares, me, Act::Stop { project, whom }, clock)
        }
        Act::Stop { project, whom } => {
            let row = match one(shares, &project, whom.as_deref(), false) {
                Ok(row) => row,
                Err(done) => return *done,
            };
            if let Err(why) = shares.stop(&row.project, &row.whom) {
                return Done::Refused(why);
            }
            let row = after(shares, row);
            let still = |s: &Share| s.ended().is_none() && same_project(s.project(), &project);
            let still = rows(shares, still).into_iter().map(|r| r.whom).collect();
            Done::Stopped { row, still }
        }
        Act::NewLink {
            project,
            whom,
            relay,
        } => {
            let row = match one(shares, &project, whom.as_deref(), true) {
                Ok(row) => row,
                Err(done) => return *done,
            };
            let from = shares.from().unwrap_or(me.from).to_owned();
            let owner = me.on(&relay, &from);
            let made = shares
                .new_link_for(me.inbox, me.contacts, &owner, &row.project, &row.whom, now)
                .map(Row::of);
            if matches!(made, Err(Refused::Altered)) {
                let row = after(shares, row);
                return Done::Altered { row, made: false };
            }
            if matches!(made, Err(Refused::Unread)) {
                let guest = takes_invitation(shares, &row);
                return Done::Unread {
                    row,
                    made: false,
                    guest,
                };
            }
            if matches!(made, Err(Refused::Changed)) {
                return Done::OtherDevice(row);
            }
            linked(shares, made, true, now)
        }
        Act::AddGuests { invites, until } => {
            let mut invites: Vec<&str> = invites.iter().map(String::as_str).collect();
            invites.sort_unstable();
            invites.dedup();
            match shares.add_guests(&invites, until, now) {
                Ok(new) => Done::Guests {
                    new,
                    known: invites.len() - new,
                    unused: shares.guests_left(now),
                },
                Err(why) => Done::Refused(why),
            }
        }
        Act::Name(name) => match shares.set_from(&name) {
            Ok(()) => Done::Name(name),
            Err(why) => Done::Refused(why),
        },
        Act::Ready {
            revision,
            link,
            changed,
        } => {
            let mut row = rows(shares, |s| s.revision() == revision);
            match (
                shares.ready(me.inbox, &revision, &link, changed, now),
                row.pop(),
            ) {
                (Ok(()), _) => Done::Ready,
                (Err(Refused::Altered), Some(row)) => Done::Altered { row, made: true },
                (Err(Refused::Unread), Some(row)) => {
                    let guest = takes_invitation(shares, &row);
                    Done::Unread {
                        row,
                        made: true,
                        guest,
                    }
                }
                (Err(why), _) => Done::Refused(why),
            }
        }
        Act::Digits { project, whom } => {
            let named = |s: &Share| {
                same_project(s.project(), &project)
                    && whom.as_deref().is_none_or(|w| w == s.whom())
                    && s.ended().is_none()
            };
            // Of several, the ones that wait for digits are meant.
            let waiting = |s: &Share| named(s) && s.claimed();
            let some = shares.all().iter().any(waiting);
            let mut found: Vec<(String, Row)> = shares
                .all()
                .iter()
                .filter(|s| if some { waiting(s) } else { named(s) })
                .map(|s| (s.id().to_owned(), Row::of(s)))
                .collect();
            if found.len() > 1 {
                return Done::WhichDigits(found.into_iter().map(|(_, row)| row).collect());
            }
            let Some((id, row)) = found.pop() else {
                return Done::Refused(Refused::NoShare);
            };
            let look = shares.look(&id, me.contacts, now);
            Done::Look(asked(shares, row, &look), look)
        }
        Act::Enter { shown, typed } => {
            let mut row = rows(shares, |s| s.id() == shown.share);
            let Some(row) = row.pop() else {
                return Done::Refused(Refused::Over);
            };
            let entered = shares.enter(me.inbox, &shown, &typed, me.contacts, clock);
            let look = match &entered {
                Entered::Moved(look) => look.clone(),
                _ => Look::Digits((*shown).clone()),
            };
            Done::Entered(asked(shares, row, &look), entered)
        }
        // Of the other record; the agent has done it.
        Act::Heard(_) | Act::Mine(_) | Act::Still(_) => Done::Told,
        Act::Question(act) => Done::Question(super::opened::act(shares, me, act, now)),
        Act::Told(shown) => {
            shares.told(&shown);
            Done::Told
        }
    }
}

impl Me<'_> {
    fn on<'b>(&'b self, relay: &'b Origin, from: &'b str) -> Owner<'b> {
        Owner {
            relay,
            user: self.user,
            device: self.device,
            key: self.key,
            master: self.master,
            from,
            // A link that names a relay on this machine is only made on such a relay.
            development: !relay.https,
        }
    }
}

fn linked(shares: &Shares, made: Result<Row, Refused>, again: bool, now: OffsetDateTime) -> Done {
    let row = match made {
        Ok(row) => row,
        Err(why) => return Done::Refused(why),
    };
    let mut all = shares.all().iter();
    let live =
        |s: &&Share| s.ended().is_none() && s.project() == row.project && s.whom() == row.whom;
    match all.find(live).and_then(Share::link) {
        Some(link) => Done::Link {
            left: link.invite().is_some().then(|| shares.guests_left(now).0),
            link: Box::new(link.clone()),
            row,
            again,
        },
        None => Done::Refused(Refused::NoShare),
    }
}

fn rows(shares: &Shares, which: impl Fn(&Share) -> bool) -> Vec<Row> {
    let all = shares.all().iter();
    all.filter(|s| which(s)).map(Row::of).collect()
}

/// The live share that is meant: by both names, or by the project alone if one person has it.
/// The share as it was before its end, which is what the screen speaks of, with the number of
/// questions that ended with it.
pub(super) fn after(shares: &Shares, row: Row) -> Row {
    let now = rows(shares, |s| s.revision() == row.revision).pop();
    let cut = now.as_ref().map_or(0, |now| now.cut);
    let leaves = now.is_some_and(|now| now.leaves);
    Row { cut, leaves, ..row }
}

fn one(shares: &Shares, project: &str, whom: Option<&str>, link: bool) -> Result<Row, Box<Done>> {
    let mut found = rows(shares, |s| {
        s.ended().is_none()
            && same_project(s.project(), project)
            && whom.is_none_or(|w| w == s.whom())
            // Who is connected needs no link, unless that is the one that was named.
            && !(link && whom.is_none() && s.used_by().is_some())
    });
    match found.len() {
        0 => Err(Box::new(Done::Refused(Refused::NoShare))),
        1 => Ok(found.remove(0)),
        _ => Err(Box::new(Done::Which { rows: found, link })),
    }
}

#[cfg(test)]
#[path = "acts_tests.rs"]
mod tests;
