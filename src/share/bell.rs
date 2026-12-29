//! When an open window rings its terminal's bell (Decision 017, "The bell"). Off until its
//! owner types `bell on`, for this window only, and nothing of it is saved. The window shows
//! [`OFFER`] before it can be turned on.
//!
//! The first arrival starts one minute; what comes meanwhile moves nothing. Something typed in
//! the window ends that wait: a line that was finished with Return, or a paste that was asked
//! for and has ended. Keys of an unfinished line do not. After a ring there is no other until something was typed, or
//! something new comes more than an hour later. Pure: the window asks whether what arrived is
//! still there, and writes the one byte.

use std::time::Duration;
use tokio::time::Instant;

use super::acts::LinkNews;
use super::asking::Stands;
use super::opened::Key;

/// How long nobody typed before it rings.
pub const QUIET: Duration = Duration::from_secs(60);
/// How long after a ring something new may ring again, though nobody typed.
pub const AGAIN: Duration = Duration::from_secs(60 * 60);
/// Only so many arrivals of one minute are looked at once more. If all of them are over by then
/// and only later ones still wait, it does not ring.
const MOST: usize = 32;

/// The exact words of the offer.
pub const OFFER: &str =
    "To try the bell and turn it on for this window, type bell on. It rings once\n\
     now and later for new activity. Your terminal may make a sound or show an\n\
     alert that others can notice. To stop it, type bell off.";
/// Above them, only when somebody typed `bell on` and gets the offer first.
pub const FIRST: &str =
    "The bell is still off. Please read this first, then type bell on once more:";
/// Added to them over ssh and in tmux or screen.
pub const SHARED: &str =
    "This window is remote or can be shared: others who have it open may be\nalerted, too.";
pub const IS_OFF: &str = "The bell is off in this window. To turn it on:  bell on";
pub const IS_ON: &str = "The bell is on in this window. To turn it off:  bell off";
pub const ON: &str = "The bell is on for this window, until you close it or type:  bell off\n\
     It was just tried. If you noticed nothing, look in this window now and then.";
pub const OFF: &str = "The bell is off in this window.";
pub const NOWHERE: &str = "The bell works only in an open window.";

/// Something that came and may ring: only what names it here, never a text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Arrival {
    /// A link of this copy was used; its digits wait to be typed.
    Used {
        revision: String,
    },
    /// The room of a share of this inbox's is ready.
    Connected {
        project: String,
        whom: String,
    },
    /// This inbox is connected to somebody's project.
    Joined {
        project: String,
        name: String,
    },
    Asked(Key),
    /// To a question of this inbox's own. It is on the screen; `id`: the request's.
    Answered {
        id: String,
    },
}

/// What this news is for the bell. Whatever is not one of the four kinds never rings.
pub fn arrival(news: &LinkNews) -> Option<Arrival> {
    match news {
        LinkNews::Used {
            row,
            opening: false,
        } => Some(Arrival::Used {
            revision: row.revision.clone(),
        }),
        LinkNews::Connected { project, name, .. } => Some(Arrival::Connected {
            project: project.clone(),
            whom: name.clone(),
        }),
        LinkNews::Joined { project, name, .. } => Some(Arrival::Joined {
            project: project.clone(),
            name: name.clone(),
        }),
        LinkNews::Asked(waits) => Some(Arrival::Asked(waits.key.clone())),
        LinkNews::Tells(tells)
            if tells.came.is_some() && matches!(tells.what, Stands::Answered | Stands::Late) =>
        {
            Some(Arrival::Answered {
                id: tells.id.clone(),
            })
        }
        _ => None,
    }
}

#[derive(Debug, Default)]
pub struct Bell {
    on: bool,
    /// What came in the minute that runs, and its end.
    came: Vec<Arrival>,
    due: Option<Instant>,
    /// The last ring, if nothing was typed since.
    rang: Option<Instant>,
}

impl Bell {
    pub fn is_on(&self) -> bool {
        self.on
    }

    pub fn turn_on(&mut self) {
        *self = Bell {
            on: true,
            ..Bell::default()
        };
    }

    pub fn turn_off(&mut self) {
        *self = Bell::default();
    }

    /// The owner typed something in this window.
    pub fn typed(&mut self) {
        (self.came, self.due, self.rang) = (Vec::new(), None, None);
    }

    pub fn arrived(&mut self, what: Arrival, now: Instant) {
        if !self.on {
            return;
        }
        if self.due.is_none() {
            if self.rang.is_some_and(|at| now - at <= AGAIN) {
                return;
            }
            self.due = Some(now + QUIET);
        }
        if self.came.len() < MOST {
            self.came.push(what);
        }
    }

    /// When the minute that runs is over.
    pub fn due(&self) -> Option<Instant> {
        self.due
    }

    /// The minute is over: what came in it, to be looked at once more.
    pub fn over(&mut self) -> Vec<Arrival> {
        self.due = None;
        std::mem::take(&mut self.came)
    }

    /// It rings now, or was to and could not: that was the one for all of them. False if it was
    /// turned off meanwhile.
    pub fn ring(&mut self, now: Instant) -> bool {
        if self.on {
            self.rang = Some(now);
        }
        self.on
    }
}

#[cfg(test)]
#[path = "bell_tests.rs"]
mod tests;
