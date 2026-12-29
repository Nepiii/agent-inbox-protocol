//! Making the room for two people who are connected by a link: one operation for each match,
//! recorded step by step, resumed after a stop and never repeated (Decision 017).

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use time::{Duration, OffsetDateTime};

/// How long a room is looked for whose creation got no clear answer.
pub const SEARCH: Duration = Duration::hours(24);

/// How far the room is. Each step is written before what follows it is done.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Step {
    /// The relay was never asked to make it.
    NotSent {},
    /// The relay may have been asked. It is never asked again: only a room that carries the
    /// operation's ID is looked for.
    InFlight {
        #[serde(with = "time::serde::rfc3339")]
        since: OffsetDateTime,
    },
    Created {
        room: String,
    },
    Invited {
        room: String,
    },
    Announced {
        room: String,
    },
    /// The other person's device is in the room, and its key is known: connected.
    Ready {
        room: String,
    },
}

impl Step {
    pub fn room(&self) -> Option<&str> {
        match self {
            Step::NotSent {} | Step::InFlight { .. } => None,
            Step::Created { room }
            | Step::Invited { room }
            | Step::Announced { room }
            | Step::Ready { room } => Some(room),
        }
    }

    fn rank(&self) -> u8 {
        match self {
            Step::NotSent {} => 0,
            Step::InFlight { .. } => 1,
            Step::Created { .. } => 2,
            Step::Invited { .. } => 3,
            Step::Announced { .. } => 4,
            Step::Ready { .. } => 5,
        }
    }
}

/// One operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Setup {
    /// In the room's creation content, where the relay can read it: a hash, so that it names
    /// neither the link nor the attempt.
    operation: String,
    step: Step,
}

impl Setup {
    pub fn new(link: &str, connect: &str) -> Setup {
        let mut hash = Sha256::new();
        for part in ["aip1/link/operation", link, connect] {
            hash.update((part.len() as u64).to_be_bytes());
            hash.update(part.as_bytes());
        }
        let operation = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
        Setup {
            operation,
            step: Step::NotSent {},
        }
    }

    pub fn operation(&self) -> &str {
        &self.operation
    }

    pub fn step(&self) -> &Step {
        &self.step
    }

    pub fn ready(&self) -> bool {
        matches!(self.step, Step::Ready { .. })
    }

    /// Goes exactly one step on, in the same room. Anything else changes nothing.
    pub fn advance(&mut self, to: Step) -> bool {
        let same = self.step.room().is_none() || self.step.room() == to.room();
        let next = to.rank() == self.step.rank() + 1;
        if same && next {
            self.step = to;
        }
        same && next
    }

    /// The mark was written and the request then not made, in this same run: it may be made later.
    pub fn not_asked(&mut self) -> bool {
        let marked = matches!(self.step, Step::InFlight { .. });
        if marked {
            self.step = Step::NotSent {};
        }
        marked
    }

    /// Until when the room is looked for, while the relay's answer is unknown.
    pub fn looks_until(&self) -> Option<OffsetDateTime> {
        match self.step {
            Step::InFlight { since } => Some(since + SEARCH),
            _ => None,
        }
    }

    /// The room was looked for long enough: the relay's answer stays unknown.
    pub fn given_up(&self, now: OffsetDateTime) -> bool {
        matches!(self.step, Step::InFlight { since } if now >= since + SEARCH)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at() -> OffsetDateTime {
        OffsetDateTime::from_unix_timestamp(1_900_000_000).unwrap()
    }

    fn room(r: &str) -> String {
        format!("!{r}:relay.example")
    }

    #[test]
    fn it_goes_one_step_at_a_time_and_never_back() {
        let steps = [
            Step::NotSent {},
            Step::InFlight { since: at() },
            Step::Created { room: room("a") },
            Step::Invited { room: room("a") },
            Step::Announced { room: room("a") },
            Step::Ready { room: room("a") },
        ];
        for from in 0..steps.len() {
            for (to, step) in steps.iter().enumerate() {
                let mut setup = Setup::new("l", "c");
                setup.step = steps[from].clone();
                assert_eq!(setup.advance(step.clone()), to == from + 1, "{from} {to}");
                let expected = if to == from + 1 { to } else { from };
                assert_eq!(setup.step, steps[expected]);
            }
        }
    }

    #[test]
    fn a_recorded_room_is_never_changed_for_another() {
        let mut setup = Setup::new("l", "c");
        assert!(setup.advance(Step::InFlight { since: at() }));
        assert!(setup.advance(Step::Created { room: room("a") }));
        assert!(!setup.advance(Step::Invited { room: room("b") }));
        assert_eq!(setup.step().room(), Some(&*room("a")));
    }

    #[test]
    fn only_a_creation_without_an_answer_is_given_up_after_a_day() {
        let mut setup = Setup::new("l", "c");
        let late = at() + Duration::days(9);
        assert!(!setup.given_up(late));
        setup.advance(Step::InFlight { since: at() });
        assert!(!setup.given_up(at() + SEARCH - Duration::seconds(1)));
        assert!(setup.given_up(at() + SEARCH));
        setup.advance(Step::Created { room: room("a") });
        assert!(!setup.given_up(late));
    }

    #[test]
    fn the_operation_belongs_to_one_attempt_and_names_nothing() {
        let id = |l, c| Setup::new(l, c).operation().to_owned();
        assert_eq!(id("link", "one"), id("link", "one"));
        assert_ne!(id("link", "one"), id("link", "two"));
        assert_ne!(id("ab", "c"), id("a", "bc"));
        assert!(id("link", "one").len() == 64 && !id("link", "one").contains("link"));
    }

    #[test]
    fn a_step_reads_back_as_it_was_written() {
        let mut setup = Setup::new("l", "c");
        for step in [
            Step::InFlight { since: at() },
            Step::Created { room: room("a") },
        ] {
            let json = serde_json::to_string(&setup).unwrap();
            assert_eq!(serde_json::from_str::<Setup>(&json).unwrap(), setup);
            assert!(setup.advance(step));
        }
    }
}
