//! What is shared, with whom and until when, and the relay invitations not used yet
//! (Decision 017, layer 1, and amendment 1). One value in the encrypted store: a change is one
//! commit, and a change that is not committed did not happen.
//!
//! It holds secrets (links, invitations): nothing here prints them. Functions that change it
//! work on a copy the caller commits; the folders of copies follow the record, never the other
//! way round:
//!
//! - **sharing:** the copy is on the disk first, then the record names it. A stop between the
//!   two leaves a copy that nothing names, which [`Shares::tidy`] removes.
//! - **ending:** the record says so first, its link gone, then the copy is removed.

use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};
use time::{Duration, OffsetDateTime};

use super::connect::{Claimant, Device, Question};
use super::copy;
use super::link::{Link, Making};
use super::setup::Setup;
use super::snapshot::Snapshot;
use super::waiting::{self, Took, Waiting};
use crate::relay::Origin;

mod claims;

pub use claims::{
    Contact, Entered, How, Late, Look, Lost, Misfit, Place, Shown, Taken, DIGITS_LAST, TRIES,
};

/// How long a link can be used to connect, unless its invitation ends sooner.
pub const LINK_DAYS: i64 = 7;
/// How long a share lasts.
pub const SHARE_DAYS: i64 = 30;
/// The most unused invitations, and the most shares, kept at once.
pub const MOST: usize = 100;

/// One unused relay invitation for a guest's account, and its end at the relay.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Guest {
    invite: String,
    #[serde(with = "time::serde::rfc3339")]
    until: OffsetDateTime,
}

/// An invitation that is in a link, or was: its SHA-256, and its end.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Given {
    digest: String,
    #[serde(with = "time::serde::rfc3339")]
    until: OffsetDateTime,
}

/// Unused invitations: how many, when the first of them ends, and whether all end then.
pub type Unused = (usize, Option<OffsetDateTime>, bool);

/// The connected contact a share was made for, as pinned when its link was made. Kept apart
/// from the name, which the owner may change, or give to somebody else later.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bound {
    pub relay: String,
    pub user: String,
    pub device: String,
    /// The whole key, never a shortened one.
    pub key: String,
    /// The account's master key, whole.
    pub master: String,
}

impl Bound {
    /// This contact as the inbox has it now.
    pub fn to(contact: &Contact) -> Bound {
        let who = contact.who.clone();
        Bound {
            relay: contact.relay.clone(),
            user: who.user,
            device: who.device,
            key: who.key,
            master: who.master,
        }
    }

    fn device(&self) -> Device {
        Device {
            user: self.user.clone(),
            device: self.device.clone(),
            key: self.key.clone(),
            master: self.master.clone(),
        }
    }
}

/// Why a share ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum End {
    /// The owner stopped it.
    Stopped,
    /// Its end has come.
    Expired,
    /// The copy on the disk was no longer the one the owner said yes to.
    Altered,
    /// The owner ended the contact.
    Revoked,
    /// The contact's pinned device or key was no longer the one that was connected.
    Changed,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
enum State {
    /// A link nobody has used.
    Live { link: Box<Link> },
    /// Somebody used the link; the owner has not typed the digits.
    Claimed {
        link: Box<Link>,
        claim: Box<claims::Claim>,
    },
    /// The digits matched. The link stays, to know the same request again and refuse others.
    Used {
        link: Box<Link>,
        by: Claimant,
        /// The room for the two, as far as it is made.
        setup: Setup,
    },
    /// The share goes on without a link that works, until the owner makes a new one.
    Unlinked {
        why: Lost,
        /// The ID of the link that is over: which one the owner is told of.
        link: String,
        told: bool,
    },
    Ended {
        why: End,
        told: bool,
        /// Its room is left: the other person can see that.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        left: bool,
    },
}

/// The room of a share that ended while the two were still being connected, or that its owner
/// stopped later. This account leaves exactly this one, and makes, joins or looks for none to do
/// so. Written with the end itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Leave {
    /// Whose room it is: the account that made it.
    pub user: String,
    pub share: String,
    pub operation: String,
    pub room: String,
    /// The share's end. From then on nobody waits for it, and it is not tried any more.
    #[serde(with = "time::serde::rfc3339")]
    pub until: OffsetDateTime,
}

/// What the owner was shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Seen {
    /// The share with this copy ended, and how.
    End(String, End),
    /// The link with this ID is over; the share goes on.
    Link(String),
    /// The share with this copy takes no new questions.
    Closed(String),
}

/// One share: a copy, for one person.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Share {
    /// Its own for good: 32 lower-case hex digits. Other records name a share by this only.
    id: String,
    project: String,
    /// The folder the copy was made from: what tells two projects apart. Only on this
    /// computer; the link has the name alone.
    folder: String,
    whom: String,
    /// None: for somebody new.
    bound: Option<Bound>,
    revision: String,
    digest: String,
    #[serde(with = "time::serde::rfc3339")]
    made: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    until: OffsetDateTime,
    /// How often somebody else tried its link while it was in use.
    others: u32,
    /// What came through it, from the match on: the first question too.
    #[serde(default, skip_serializing_if = "Waiting::is_empty")]
    waiting: Waiting,
    state: State,
}

impl Share {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn project(&self) -> &str {
        &self.project
    }

    pub fn folder(&self) -> &str {
        &self.folder
    }

    /// The owner's own name for the person it is for, in the form of a contact's name
    /// ([`crate::names`]). Until the link is used it is only what the owner typed.
    pub fn whom(&self) -> &str {
        &self.whom
    }

    pub fn until(&self) -> OffsetDateTime {
        self.until
    }

    /// The copy it is about: its own, and never another share's.
    pub fn revision(&self) -> &str {
        &self.revision
    }

    /// The contact its link is for; `None` is somebody new.
    pub fn copy_digest(&self) -> &str {
        &self.digest
    }

    /// When the copy was made.
    pub fn made(&self) -> OffsetDateTime {
        self.made
    }

    pub fn bound(&self) -> Option<&Bound> {
        self.bound.as_ref()
    }

    /// The link while nobody has used it. A secret.
    pub fn link(&self) -> Option<&Link> {
        match &self.state {
            State::Live { link } => Some(link),
            _ => None,
        }
    }

    /// The link while its secret is kept: to check what comes by it. A secret.
    pub fn any_link(&self) -> Option<&Link> {
        match &self.state {
            State::Live { link } | State::Claimed { link, .. } | State::Used { link, .. } => {
                Some(link)
            }
            State::Unlinked { .. } | State::Ended { .. } => None,
        }
    }

    /// Whether somebody used the link and the digits are still to be typed.
    pub fn claimed(&self) -> bool {
        matches!(self.state, State::Claimed { .. })
    }

    /// Until when the digits work; `None` before the owner was first asked for them.
    pub fn digits_until(&self) -> Option<OffsetDateTime> {
        match &self.state {
            State::Claimed { claim, .. } => claim.ends,
            _ => None,
        }
    }

    /// Whether somebody used its link and the digits can still be typed.
    pub fn waits_for_digits(&self, now: OffsetDateTime) -> bool {
        self.claimed() && self.digits_until().is_none_or(|until| until > now)
    }

    /// Who is connected by this share.
    pub fn used_by(&self) -> Option<&Claimant> {
        match &self.state {
            State::Used { by, .. } => Some(by),
            _ => None,
        }
    }

    /// How far the room for the two is, once the digits matched.
    pub fn setup(&self) -> Option<&Setup> {
        match &self.state {
            State::Used { setup, .. } => Some(setup),
            _ => None,
        }
    }

    /// The ID of its link, or of its last one if that is over.
    pub(crate) fn link_id(&self) -> Option<&str> {
        match &self.state {
            State::Unlinked { link, .. } => Some(link),
            _ => self.any_link().map(Link::id),
        }
    }

    /// Why its last link is over, while the share goes on without one.
    pub fn lost(&self) -> Option<Lost> {
        match self.state {
            State::Unlinked { why, .. } => Some(why),
            _ => None,
        }
    }

    /// How often somebody else tried the link while it was in use.
    pub fn others(&self) -> u32 {
        self.others
    }

    /// The questions of this share, and what became of them.
    pub fn waiting(&self) -> &Waiting {
        &self.waiting
    }

    /// It ended while it was still connecting, or its owner stopped it, and its room is left.
    pub fn leaves_room(&self) -> bool {
        matches!(self.state, State::Ended { left: true, .. })
    }

    pub fn ended(&self) -> Option<End> {
        match self.state {
            State::Ended { why, .. } => Some(why),
            _ => None,
        }
    }

    fn is(&self, project: &str, whom: &str) -> bool {
        same_project(&self.project, project) && self.whom == whom
    }
}

/// Whether two names are the same project's: capital letters make no difference.
pub fn same_project(one: &str, other: &str) -> bool {
    one.to_lowercase() == other.to_lowercase()
}

/// Why something was not done. Nothing changed then.
#[derive(Debug, thiserror::Error)]
pub enum Refused {
    #[error("this is already shared with that person")]
    Already,
    #[error("another folder is shared under that name")]
    OtherFolder,
    #[error("there is no such share, or it has ended")]
    NoShare,
    #[error("no guest invitation is left")]
    NoInvitation,
    #[error("these invitations have expired")]
    Expired,
    #[error("the yes was for another copy")]
    OtherCopy,
    #[error("the copy on the disk is not the one that was shown")]
    Altered,
    /// Nothing ended for it.
    #[error("the copy on the disk could not be read now")]
    Unread,
    #[error("that person is connected to it already")]
    Connected,
    #[error("the contact is not the one the share was made for any more")]
    Changed,
    #[error("the name does not mean the person it meant when that was asked")]
    Person,
    #[error("the end on the screen has passed")]
    Passed,
    #[error("the link is over, or is not the last one that was made")]
    Over,
    #[error("more than {MOST}")]
    TooMany,
    #[error("a name or an invitation is not in the expected form")]
    Form,
    #[error("the link could not be made: {0}")]
    Link(io::Error),
}

/// Who shares, from where: the same for every link of an inbox.
pub struct Owner<'a> {
    pub relay: &'a Origin,
    pub user: &'a str,
    pub device: &'a str,
    pub key: &'a str,
    /// The account's master key.
    pub master: &'a str,
    /// What the owner calls themself in the link.
    pub from: &'a str,
    /// Whether a relay on this machine is allowed.
    pub development: bool,
}

/// What the owner said yes to.
pub struct Yes<'a> {
    pub project: &'a str,
    pub folder: &'a str,
    pub whom: &'a str,
    /// The contact it is, if they are connected by a link already. Their link carries no
    /// invitation, so it never makes a second account.
    pub bound: Option<Bound>,
    pub revision: &'a str,
    /// The digest of the copy the screen showed.
    pub digest: &'a str,
    /// The end the screen showed: however long the yes took, the share lasts no longer.
    pub until: OffsetDateTime,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shares {
    v: u8,
    /// The name the people it is shared with know the owner by, as the owner gave it with
    /// the first share.
    from: Option<String>,
    guests: Vec<Guest>,
    /// The invitations that were put in a link, until their end: known again if the same
    /// block is added once more, and not kept themselves.
    given: Vec<Given>,
    shares: Vec<Share>,
    /// What became of the questions of ended shares whose name another share has now.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    past: Vec<Past>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    leaves: Vec<Leave>,
}

/// An ended share that gave its place to another of the same name: no text, and nothing that
/// share could use. It is known by its own ID until its last question is forgotten.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Past {
    id: String,
    project: String,
    whom: String,
    waiting: Waiting,
}

impl Default for Shares {
    fn default() -> Self {
        Shares {
            v: 1,
            from: None,
            guests: Vec::new(),
            given: Vec::new(),
            shares: Vec::new(),
            past: Vec::new(),
            leaves: Vec::new(),
        }
    }
}

impl std::fmt::Debug for Shares {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (guests, shares) = (self.guests.len(), self.shares.len());
        write!(
            f,
            "Shares({guests} invitations, {shares} shares, not shown)"
        )
    }
}

impl Shares {
    /// Reads the stored value; `None` is an inbox that never shared. A value this program does
    /// not understand is an error, never taken for an empty one.
    pub fn read(stored: Option<&[u8]>) -> Result<Shares, &'static str> {
        let Some(bytes) = stored else {
            return Ok(Shares::default());
        };
        match serde_json::from_slice::<Shares>(bytes) {
            Ok(shares) if shares.v == 1 => Ok(shares),
            _ => Err("the record of what is shared cannot be read by this version"),
        }
    }

    /// The value to store.
    pub fn bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("the record is plain data")
    }

    /// The owner gave another name; links made from now on carry it.
    pub fn set_from(&mut self, name: &str) -> Result<(), Refused> {
        if !super::link::name_fits(name) {
            return Err(Refused::Form);
        }
        self.from = Some(name.to_owned());
        Ok(())
    }

    pub fn from(&self) -> Option<&str> {
        self.from.as_deref()
    }

    pub fn all(&self) -> &[Share] {
        &self.shares
    }

    /// The invitations not given out and not over at `now`. The relay may have cancelled
    /// some: it does not say.
    pub fn guests_left(&self, now: OffsetDateTime) -> Unused {
        let ends = self.guests.iter().map(|g| g.until).filter(|u| *u > now);
        let first = ends.clone().min();
        let same = ends.clone().all(|u| Some(u) == first);
        (ends.count(), first, same)
    }

    /// Adds a batch of invitations the relay's operator gave, all with one end. One that is
    /// here already is not added twice, and keeps the end it was first added with; one that
    /// was put in a link is known again until that end. Says how many are new.
    pub fn add_guests(
        &mut self,
        invites: &[&str],
        until: OffsetDateTime,
        now: OffsetDateTime,
    ) -> Result<usize, Refused> {
        // Now, at the commit: the block may have waited since it was read.
        if until <= now {
            return Err(Refused::Expired);
        }
        let mut next = self.clone();
        // What is over takes no place from what is new.
        next.guests.retain(|g| g.until > now);
        next.given.retain(|g| g.until > now);
        let before = next.guests.len();
        for invite in invites {
            if !super::link::invitation_fits(invite) {
                return Err(Refused::Form);
            }
            let digest = invite_digest(invite);
            if next.guests.iter().any(|g| g.invite == *invite)
                || next.given.iter().any(|g| g.digest == digest)
            {
                continue;
            }
            next.guests.push(Guest {
                invite: (*invite).to_owned(),
                until,
            });
        }
        if next.guests.len() > MOST {
            return Err(Refused::TooMany);
        }
        let new = next.guests.len() - before;
        *self = next;
        Ok(new)
    }

    /// Shares the copy the owner said yes to. The copy is read back from the disk and checked,
    /// whole, against the digest of the yes; `shown` is the digest of the copy that is waiting
    /// for a yes now, so that a yes to an earlier screen does nothing. Uses one invitation,
    /// except for a contact who is connected already.
    pub fn share(
        &mut self,
        inbox: &Path,
        owner: &Owner<'_>,
        yes: &Yes<'_>,
        shown: &str,
        now: OffsetDateTime,
    ) -> Result<&Share, Refused> {
        if yes.digest != shown {
            return Err(Refused::OtherCopy);
        }
        let until = whole(yes.until);
        if until <= now {
            return Err(Refused::Passed);
        }
        if until > whole(now + Duration::days(SHARE_DAYS)) {
            return Err(Refused::Form);
        }
        crate::names::check(yes.whom).map_err(|_| Refused::Form)?;
        if self.other_folder(yes.project, yes.folder).is_some() {
            return Err(Refused::OtherFolder);
        }
        if self.live(yes.project, yes.whom).is_some() {
            return Err(Refused::Already);
        }
        copy::open(inbox, yes.revision, yes.digest).map_err(|e| match e.unread() {
            true => Refused::Unread,
            false => Refused::Altered,
        })?;
        let mut next = self.clone();
        next.from = Some(owner.from.to_owned());
        // An ended share of the same name gives its place to the new one.
        next.replace(yes.project, yes.whom, None);
        if next.shares.len() >= MOST {
            return Err(Refused::TooMany);
        }
        let link = next.new_link(owner, yes.project, yes.bound.is_some(), until, now)?;
        next.shares.push(Share {
            id: super::connect::random_id().map_err(Refused::Link)?,
            project: yes.project.to_owned(),
            folder: yes.folder.to_owned(),
            whom: yes.whom.to_owned(),
            bound: yes.bound.clone(),
            revision: yes.revision.to_owned(),
            digest: yes.digest.to_owned(),
            made: whole(now),
            until,
            others: 0,
            waiting: Waiting::default(),
            state: State::Live {
                link: Box::new(link),
            },
        });
        *self = next;
        Ok(self.shares.last().expect("just added"))
    }

    /// A new link for a share nobody is connected by yet: for the same person, the same copy
    /// and the same end, whatever became of the link before, which is dead from then on.
    /// Everything the owner's yes was about is checked again. Uses one invitation, except for
    /// a contact who is connected already. A copy that was changed ends the share; one that
    /// can't be read now makes no link, and nothing ends.
    pub fn new_link_for(
        &mut self,
        inbox: &Path,
        contacts: &[Contact],
        owner: &Owner<'_>,
        project: &str,
        whom: &str,
        now: OffsetDateTime,
    ) -> Result<&Share, Refused> {
        let at = self.live(project, whom).ok_or(Refused::NoShare)?;
        if self.shares[at].until <= now {
            return Err(Refused::NoShare);
        }
        let share = &self.shares[at];
        if share.used_by().is_some() {
            return Err(Refused::Connected);
        }
        if let Some(bound) = &share.bound {
            let fits = |c: &Contact| {
                c.how == How::Linked && c.relay == bound.relay && c.who == bound.device()
            };
            if !contacts.iter().any(fits) {
                return Err(Refused::Changed);
            }
        }
        self.verified(inbox, at)?;
        let mut next = self.clone();
        let (reuse, until) = (next.shares[at].bound.is_some(), next.shares[at].until);
        let link = next.new_link(owner, project, reuse, until, now)?;
        next.shares[at].others = 0;
        next.shares[at].state = State::Live {
            link: Box::new(link),
        };
        *self = next;
        Ok(&self.shares[at])
    }

    /// A new link: with the invitation that ends first and is not over, taken out; or with
    /// none, for a contact who is connected already.
    fn new_link(
        &mut self,
        owner: &Owner<'_>,
        project: &str,
        connected: bool,
        share_until: OffsetDateTime,
        now: OffsetDateTime,
    ) -> Result<Link, Refused> {
        self.guests.retain(|g| g.until > now);
        let first = (0..self.guests.len()).min_by_key(|&i| self.guests[i].until);
        let guest = match first {
            _ if connected => None,
            Some(first) => {
                let guest = self.guests.remove(first);
                self.given.retain(|g| g.until > now);
                self.given.push(Given {
                    digest: invite_digest(&guest.invite),
                    until: guest.until,
                });
                Some(guest)
            }
            None => return Err(Refused::NoInvitation),
        };
        let until = (now + Duration::days(LINK_DAYS)).min(share_until);
        let until = guest.as_ref().map_or(until, |g| until.min(g.until));
        let making = Making {
            relay: owner.relay,
            owner: owner.user,
            device: owner.device,
            key: owner.key,
            master: owner.master,
            invite: guest.as_ref().map(|g| g.invite.as_str()),
            until: whole(until),
            project,
            from: owner.from,
        };
        Link::make(making, owner.development).map_err(Refused::Link)
    }

    /// Whether the message with this link may be shown now: the share lasts, the link is its
    /// last one and not over, and the copy is the one the owner said yes to. `changed`: a
    /// reader of the copy found it changed, so it is over even if it reads well again.
    pub fn ready(
        &mut self,
        inbox: &Path,
        revision: &str,
        link: &str,
        changed: bool,
        now: OffsetDateTime,
    ) -> Result<(), Refused> {
        let at = self.shares.iter().position(|s| s.revision == revision);
        let at = at.ok_or(Refused::Over)?;
        match self.shares[at].ended() {
            Some(End::Altered) => return Err(Refused::Altered),
            Some(_) => return Err(Refused::Over),
            None => {}
        }
        if changed {
            self.end(at, End::Altered);
            return Err(Refused::Altered);
        }
        self.verified(inbox, at)?;
        let last = self.shares[at].link().filter(|l| l.id() == link);
        let lasts = |t: OffsetDateTime| t > now;
        if last.and_then(Link::until).is_some_and(lasts) && lasts(self.shares[at].until) {
            Ok(())
        } else {
            Err(Refused::Over)
        }
    }

    /// The other folder that is shared under this name now, if there is one.
    pub fn other_folder(&self, project: &str, folder: &str) -> Option<&str> {
        let mut live = self.shares.iter().filter(|s| s.ended().is_none());
        live.find(|s| same_project(&s.project, project) && s.folder != folder)
            .map(Share::folder)
    }

    fn live(&self, project: &str, whom: &str) -> Option<usize> {
        self.shares
            .iter()
            .position(|s| s.is(project, whom) && s.ended().is_none())
    }

    /// Ends a share: its link, with the secret, is gone from the record. The copy is removed
    /// by [`Shares::tidy`], after this is committed.
    pub fn stop(&mut self, project: &str, whom: &str) -> Result<(), Refused> {
        let at = self.live(project, whom).ok_or(Refused::NoShare)?;
        self.end(at, End::Stopped);
        Ok(())
    }

    /// Takes the ended shares of this name away, but for `new`. What became of their questions
    /// stays, under their own IDs.
    fn replace(&mut self, project: &str, whom: &str, new: Option<&str>) {
        let goes = |s: &Share| {
            s.ended().is_some() && s.is(project, whom) && new.is_none_or(|new| s.id != new)
        };
        for share in self.shares.iter().filter(|s| goes(s)) {
            if share.waiting.knows_any() {
                self.past.push(Past {
                    id: share.id.clone(),
                    project: share.project.clone(),
                    whom: share.whom.clone(),
                    waiting: share.waiting.clone(),
                });
            }
        }
        self.shares.retain(|s| !goes(s));
    }

    /// Forgets what is over in replaced shares. Whether anything was.
    fn tidy_past(&mut self, now: OffsetDateTime) -> bool {
        let mut changed = false;
        for past in &mut self.past {
            changed |= past.waiting.tidy(now);
        }
        self.past.retain(|p| p.waiting.knows_any());
        changed
    }

    /// The questions of each share that is or was here, by its ID, with its project and person.
    pub fn questions(&self) -> impl Iterator<Item = (&str, &str, &str, &Waiting)> {
        let now = self.shares.iter();
        let now = now.map(|s| (&*s.id, &*s.project, &*s.whom, &s.waiting));
        let past = self.past.iter();
        now.chain(past.map(|p| (&*p.id, &*p.project, &*p.whom, &p.waiting)))
    }

    /// What may have been sent was found at the relay. `share`: the very one it was sent for,
    /// also when it is over or replaced.
    pub fn found(&mut self, share: &str, answer: &str) -> bool {
        let here = self.shares.iter_mut().map(|s| (&s.id, &mut s.waiting));
        let past = self.past.iter_mut().map(|p| (&p.id, &mut p.waiting));
        let mut of = here.chain(past).filter(|(id, _)| *id == share);
        of.any(|(_, waiting)| waiting.confirm(answer))
    }

    /// The owner was told that nobody will find out about this answer, also of a share that is
    /// over or replaced.
    pub fn answer_given_up(&mut self, share: &str, answer: &str) -> bool {
        let here = self.shares.iter_mut().map(|s| (&s.id, &mut s.waiting));
        let past = self.past.iter_mut().map(|p| (&p.id, &mut p.waiting));
        let mut of = here.chain(past).filter(|(id, _)| *id == share);
        of.any(|(_, waiting)| waiting.give_up(answer))
    }

    fn end(&mut self, at: usize, why: End) {
        // Who stopped it knows; the other ends are told to the owner once.
        let told = why == End::Stopped;
        let share = &mut self.shares[at];
        share.waiting.end();
        // At its end the other side's own time is over as well. Of two who are connected, only
        // the owner's own stop is shown to the other one: no other end says so to them.
        let leaves = |ready: bool| why == End::Stopped || (!ready && why != End::Expired);
        let leave = match &share.state {
            State::Used { link, setup, .. } if leaves(setup.ready()) => {
                setup.step().room().map(|room| Leave {
                    user: link.owner().to_owned(),
                    share: share.id.clone(),
                    operation: setup.operation().to_owned(),
                    room: room.to_owned(),
                    until: share.until,
                })
            }
            _ => None,
        };
        let left = leave.is_some();
        share.state = State::Ended { why, told, left };
        self.leaves.extend(leave);
    }

    /// The rooms that are still to be left.
    pub fn leaves(&self) -> &[Leave] {
        &self.leaves
    }

    /// This one is left, or is not to be any more.
    pub fn left(&mut self, leave: &Leave) -> bool {
        let before = self.leaves.len();
        self.leaves.retain(|l| l != leave);
        self.leaves.len() != before
    }

    /// Whether a share that has not ended has this room.
    pub fn has_room(&self, room: &str) -> bool {
        let live = self.shares.iter().filter(|s| s.ended().is_none());
        let mut rooms = live.filter_map(|s| s.setup()?.step().room());
        rooms.any(|r| r == room)
    }

    /// Ends every share whose end has come, and every link and claim that is over.
    /// Says whether any did.
    pub fn expire(&mut self, now: OffsetDateTime) -> bool {
        let over: Vec<usize> = (0..self.shares.len())
            .filter(|&i| self.shares[i].ended().is_none() && self.shares[i].until <= now)
            .collect();
        over.iter().for_each(|&i| self.end(i, End::Expired));
        let mut tidied = false;
        for share in &mut self.shares {
            tidied |= share.waiting.tidy(now);
        }
        tidied |= self.tidy_past(now);
        self.expire_links(now) || !over.is_empty() || tidied
    }

    /// What was asked through one share, to decide about it: `None` if nobody is connected to it
    /// or it has ended.
    pub fn waiting_of(&mut self, share: &str) -> Option<&mut Waiting> {
        let live = |s: &&mut Share| s.id == share && s.used_by().is_some();
        self.shares.iter_mut().find(live).map(|s| &mut s.waiting)
    }

    /// At an opening, before the relay is asked: an answer that was being handed over when the
    /// inbox stopped may have left. Whether there was one.
    pub fn reopened(&mut self) -> bool {
        let mut changed = false;
        for share in &mut self.shares {
            changed |= share.waiting.reopened();
        }
        changed
    }

    /// Ends what somebody connected asked and whose time is over: single questions, and those of
    /// a share whose end has come. Links and claims stay as they are.
    pub fn end_questions(&mut self, now: OffsetDateTime) -> bool {
        let before = self.clone();
        for at in 0..self.shares.len() {
            let share = &self.shares[at];
            if share.used_by().is_some() && share.ended().is_none() && share.until <= now {
                self.end(at, End::Expired);
            }
            self.shares[at].waiting.tidy(now);
        }
        self.tidy_past(now);
        *self != before
    }

    /// When [`Shares::end_questions`] has something to do next.
    pub fn next_end(&self) -> Option<OffsetDateTime> {
        let live = |s: &&Share| s.used_by().is_some() && s.ended().is_none();
        let ends = |s: &Share| s.waiting.next_end().map_or(s.until, |q| q.min(s.until));
        self.shares.iter().filter(live).map(ends).min()
    }

    /// Shares that take no new questions, which the owner has not been told.
    pub fn closing(&self) -> impl Iterator<Item = &Share> {
        let live = |s: &&Share| s.ended().is_none() && s.waiting.closing();
        self.shares.iter().filter(live)
    }

    /// The step before the relay was asked for a room, again: only while it is certain that it
    /// was not asked.
    pub fn not_asked(&mut self, share: &str, operation: &str) -> bool {
        self.shares.iter_mut().any(|s| match &mut s.state {
            State::Used { setup, .. } => {
                s.id == share && setup.operation() == operation && setup.not_asked()
            }
            _ => false,
        })
    }

    /// Takes in what came through `room`, from the person this share is connected to.
    /// `None`: there is no such share now, or that is not its room, and nothing changed.
    pub fn take_question(
        &mut self,
        share: &str,
        room: &str,
        question: Option<&Question>,
        place: waiting::Place<'_>,
        now: OffsetDateTime,
    ) -> Option<Took> {
        let its_room = |s: &Share| match s.setup().map(|setup| setup.step()) {
            Some(super::setup::Step::Ready { room: its }) => its == room,
            _ => false,
        };
        let used =
            |s: &&mut Share| s.id == share && s.used_by().is_some() && s.until > now && its_room(s);
        let share = self.shares.iter_mut().find(used)?;
        Some(share.waiting.take(question, Some(place), now))
    }

    /// The copy of a live share, checked whole against the digest of the yes. One that does
    /// not match ends the share here; the caller commits that and tells the owner. One that can't
    /// be read now ends nothing.
    pub fn open(&mut self, inbox: &Path, project: &str, whom: &str) -> Result<Snapshot, Refused> {
        let at = self.live(project, whom).ok_or(Refused::NoShare)?;
        self.verified(inbox, at)
    }

    /// Its copy was found changed: the share ends, as when [`Shares::open`] finds it.
    pub fn altered(&mut self, share: &str) {
        let of = |s: &Share| s.id == share && s.ended().is_none();
        if let Some(at) = self.shares.iter().position(of) {
            self.end(at, End::Altered);
        }
    }

    /// [`Shares::open`] by the share's own ID.
    pub fn copy_of(&mut self, inbox: &Path, share: &str) -> Result<Snapshot, Refused> {
        let of = |s: &Share| s.id == share && s.ended().is_none();
        let at = self.shares.iter().position(of).ok_or(Refused::NoShare)?;
        self.verified(inbox, at)
    }

    fn verified(&mut self, inbox: &Path, at: usize) -> Result<Snapshot, Refused> {
        let share = &self.shares[at];
        match copy::open(inbox, &share.revision, &share.digest) {
            Ok(snapshot) => Ok(snapshot),
            Err(e) if e.unread() => Err(Refused::Unread),
            Err(_) => {
                self.end(at, End::Altered);
                Err(Refused::Altered)
            }
        }
    }

    /// The ended shares the owner has not been told of.
    pub fn untold(&self) -> impl Iterator<Item = &Share> {
        self.shares
            .iter()
            .filter(|s| matches!(s.state, State::Ended { told: false, .. }))
    }

    /// The shares whose digits' time passed without the owner, and who has not been told.
    pub fn late(&self) -> impl Iterator<Item = &Share> {
        self.shares
            .iter()
            .filter(|s| matches!(s.state, State::Unlinked { told: false, .. }))
    }

    /// The owner was shown these. What happened since is still to be told, also to the same
    /// share, and also of the next link that ended the same way.
    pub fn told(&mut self, shown: &[Seen]) {
        for share in &mut self.shares {
            if shown.contains(&Seen::Closed(share.revision.clone())) {
                share.waiting.told();
            }
            let now = match &share.state {
                State::Ended { why, .. } => Seen::End(share.revision.clone(), *why),
                State::Unlinked { link, .. } => Seen::Link(link.clone()),
                _ => continue,
            };
            if !shown.contains(&now) {
                continue;
            }
            if let State::Ended { told, .. } | State::Unlinked { told, .. } = &mut share.state {
                *told = true;
            }
        }
    }

    /// Removes every copy the record has no use for: those of ended shares (an altered one
    /// once the owner has been told), and those no share names. Only after a commit, with the
    /// record as committed, and while no copy waits for a yes.
    pub fn tidy(&self, inbox: &Path) -> io::Result<()> {
        let keep: Vec<&str> = self
            .shares
            .iter()
            .filter(|s| match s.state {
                State::Ended { why, told, .. } => why == End::Altered && !told,
                // Without a link, too: the owner's yes to these files stands.
                _ => true,
            })
            .map(|s| s.revision.as_str())
            .collect();
        copy::sweep(inbox, &keep)
    }
}

fn invite_digest(invite: &str) -> String {
    super::snapshot::manifest_digest(invite.as_bytes())
}

/// Whole seconds: what a link and the record can write.
fn whole(t: OffsetDateTime) -> OffsetDateTime {
    t.to_offset(time::UtcOffset::UTC)
        .replace_nanosecond(0)
        .unwrap_or(t)
}

#[cfg(test)]
#[path = "record_tests.rs"]
mod tests;
