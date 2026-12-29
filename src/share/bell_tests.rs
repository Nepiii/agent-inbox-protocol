use super::*;

fn asked(n: usize) -> Arrival {
    Arrival::Asked(Key {
        share: "s".into(),
        question: format!("q{n}"),
    })
}

fn on() -> (Bell, Instant) {
    let mut bell = Bell::default();
    bell.turn_on();
    (bell, Instant::now())
}

const TICK: Duration = Duration::from_nanos(1);

#[test]
fn it_is_off_until_it_is_turned_on() {
    let (mut bell, now) = (Bell::default(), Instant::now());
    bell.arrived(asked(1), now);
    assert!(!bell.is_on() && bell.due().is_none() && !bell.ring(now));
    // What came before it was turned on is not made up for.
    bell.turn_on();
    assert!(bell.is_on() && bell.due().is_none() && bell.over().is_empty());
}

#[test]
fn a_burst_keeps_its_first_minute_and_rings_once() {
    let (mut bell, now) = on();
    for n in 0..10 {
        bell.arrived(asked(n), now + Duration::from_secs(5 * n as u64));
        assert_eq!(bell.due(), Some(now + QUIET));
    }
    assert_eq!(bell.over().len(), 10);
    assert!(bell.ring(now + QUIET));
    bell.arrived(asked(11), now + QUIET + TICK);
    assert!(bell.due().is_none() && bell.over().is_empty());
}

#[test]
fn something_typed_ends_the_wait_and_allows_the_next() {
    let (mut bell, now) = on();
    bell.arrived(asked(1), now);
    bell.typed();
    assert!(bell.due().is_none() && bell.over().is_empty());
    bell.arrived(asked(2), now + TICK);
    assert_eq!(bell.due(), Some(now + TICK + QUIET));
    bell.over();
    bell.ring(now + QUIET);
    bell.typed();
    bell.arrived(asked(3), now + QUIET);
    assert_eq!(bell.due(), Some(now + QUIET + QUIET));
}

#[test]
fn without_typing_only_something_new_after_more_than_an_hour_rings_again() {
    let (mut bell, now) = on();
    bell.arrived(asked(1), now);
    bell.over();
    bell.ring(now);
    bell.arrived(asked(2), now + AGAIN);
    // An hour by itself does nothing, and what came within it is not kept for later.
    assert!(bell.due().is_none());
    let later = now + AGAIN + TICK;
    bell.arrived(asked(3), later);
    assert_eq!(bell.due(), Some(later + QUIET));
    assert_eq!(bell.over(), [asked(3)]);
}

#[test]
fn nothing_left_of_it_uses_up_no_ring() {
    let (mut bell, now) = on();
    bell.arrived(asked(1), now);
    // Looked at, and gone: the window doesn't ring.
    bell.over();
    bell.arrived(asked(2), now + QUIET);
    assert_eq!(bell.due(), Some(now + QUIET + QUIET));
}

#[test]
fn off_ends_what_waits_even_between_the_look_and_the_ring() {
    let (mut bell, now) = on();
    bell.arrived(asked(1), now);
    bell.turn_off();
    assert!(bell.due().is_none() && bell.over().is_empty());
    bell.turn_on();
    bell.arrived(asked(1), now);
    bell.over();
    bell.turn_off();
    assert!(!bell.ring(now));
}
