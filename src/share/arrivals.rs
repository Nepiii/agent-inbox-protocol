//! How many direct messages from people who are no contact are looked at (Decision 017,
//! "Connecting"): each costs a question to the relay before it can be opened. The count is
//! kept in memory, so a restart begins a new hour.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

const HOUR: Duration = Duration::from_secs(3600);
/// The most from one account, and from all, in any hour.
pub const EACH: usize = 10;
pub const ALL: usize = 100;

#[derive(Debug, Default)]
pub struct Arrivals(VecDeque<(Instant, String)>);

impl Arrivals {
    /// Whether one more from `user` is looked at. It counts if so.
    pub fn admit(&mut self, user: &str, now: Instant) -> bool {
        let old = |at: &Instant| now.duration_since(*at) >= HOUR;
        while self.0.front().is_some_and(|(at, _)| old(at)) {
            self.0.pop_front();
        }
        let same = self.0.iter().filter(|(_, u)| u == user).count();
        if self.0.len() >= ALL || same >= EACH {
            return false;
        }
        self.0.push_back((now, user.to_owned()));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ten_from_one_and_a_hundred_from_all_in_an_hour() {
        let start = Instant::now();
        let mut a = Arrivals::default();
        for _ in 0..EACH {
            assert!(a.admit("@ana:relay.test", start));
        }
        assert!(!a.admit("@ana:relay.test", start));
        // One account's noise takes no more than its own part.
        for i in EACH..ALL {
            assert!(a.admit(&format!("@s{i}:relay.test"), start), "{i}");
        }
        assert!(!a.admit("@bo:relay.test", start));
        // What was refused is not counted, and an hour later there is room again.
        let last = start + HOUR - Duration::from_secs(1);
        assert!(!a.admit("@bo:relay.test", last));
        assert!(a.admit("@bo:relay.test", start + HOUR));
        assert_eq!(a.0.len(), 1);
    }
}
