//! The window's bell (Decision 017, "The bell"): when the one byte is written, and where.
//! Synthetic names.

use std::time::Duration;

use super::*;
use crate::share::acts::{Act, Done, LinkNews};
use crate::share::bell::{self, Arrival, AGAIN, QUIET};
use crate::share::opened::{Key, Waits};
use tokio::io::{AsyncWriteExt as _, BufReader, DuplexStream};

type Window = Terminal<BufReader<DuplexStream>, Vec<u8>>;

/// A window that rings, and what types in it.
fn window() -> (Window, DuplexStream) {
    let (typing, input) = tokio::io::duplex(1024);
    let mut t = Terminal::new(BufReader::new(input), Vec::new());
    t.bell_rings = |_| true;
    t.bell_shared = || false;
    // As after the offer. Its own tests start without.
    t.bell_offered = true;
    (t, typing)
}

/// A window that showed no offer yet; `shared`: others may have it open.
fn new_window(shared: bool) -> (Window, DuplexStream) {
    let (mut t, typing) = window();
    t.bell_offered = false;
    t.bell_shared = if shared { || true } else { || false };
    (t, typing)
}

fn question(n: usize) -> LinkNews {
    LinkNews::Asked(Waits {
        key: key(n),
        project: "payments-api".into(),
        whom: "ana".into(),
        ends: OffsetDateTime::now_utc() + time::Duration::days(3),
        text: "Can a refund be partial?".into(),
        connecting: false,
    })
}

fn key(n: usize) -> Key {
    Key {
        share: "synthetic".into(),
        question: format!("q{n}"),
    }
}

fn rings(t: &Window) -> usize {
    t.out.iter().filter(|b| **b == 7).count()
}

fn said(t: &Window) -> String {
    String::from_utf8(t.out.clone()).unwrap()
}

/// What the window asks for within `time`, if anything.
async fn asks(t: &mut Window, time: Duration) -> Option<Vec<Arrival>> {
    let command = tokio::time::timeout(time, t.next()).await.ok()?;
    let Some(Command::Share(act)) = command else {
        panic!("another command");
    };
    let Act::Still(came) = *act else {
        panic!("another act");
    };
    Some(came)
}

const TICK: Duration = Duration::from_millis(2);

#[tokio::test(start_paused = true)]
async fn a_window_rings_once_for_a_burst_and_only_after_the_command() {
    let (mut t, mut typing) = window();
    t.link_news(question(0));
    assert!(asks(&mut t, 2 * AGAIN).await.is_none());
    assert_eq!(rings(&t), 0);

    typing.write_all(b"bell on\n").await.unwrap();
    assert!(asks(&mut t, TICK).await.is_none());
    assert!(said(&t).contains(bell::ON));
    assert_eq!(rings(&t), 1);

    t.link_news(question(1));
    assert!(asks(&mut t, QUIET / 2).await.is_none());
    t.link_news(question(2));
    assert!(asks(&mut t, QUIET / 2 - 2 * TICK).await.is_none());
    let came = asks(&mut t, 4 * TICK).await.unwrap();
    assert_eq!(came, [Arrival::Asked(key(1)), Arrival::Asked(key(2))]);
    // Not before the records said that something is still there.
    assert_eq!(rings(&t), 1);
    t.shared(Done::Still(true));
    assert_eq!(rings(&t), 2);
    // Nothing on the hour by itself.
    t.link_news(question(3));
    assert!(asks(&mut t, AGAIN + TICK).await.is_none());
    t.link_news(question(4));
    let came = asks(&mut t, QUIET + TICK).await.unwrap();
    assert_eq!(came, [Arrival::Asked(key(4))]);
    // Nothing is left of it: no ring.
    t.shared(Done::Still(false));
    assert_eq!(rings(&t), 2);
}

#[tokio::test(start_paused = true)]
async fn something_typed_or_off_ends_the_wait() {
    for typed in ["\n", "nonsense\n", "bell off\n"] {
        let (mut t, mut typing) = window();
        typing.write_all(b"bell on\n").await.unwrap();
        assert!(asks(&mut t, TICK).await.is_none());
        t.link_news(question(1));
        assert!(asks(&mut t, QUIET / 2).await.is_none());
        typing.write_all(typed.as_bytes()).await.unwrap();
        assert!(asks(&mut t, 2 * QUIET).await.is_none(), "{typed:?}");
        t.link_news(question(2));
        let again = asks(&mut t, 2 * QUIET).await.is_some();
        assert_eq!(again, typed != "bell off\n");
        assert_eq!(rings(&t), 1);
    }
}

/// Output of the inbox's own is nothing that was typed.
#[tokio::test(start_paused = true)]
async fn what_the_window_says_does_not_end_the_wait() {
    let (mut t, mut typing) = window();
    typing.write_all(b"bell on\n").await.unwrap();
    assert!(asks(&mut t, TICK).await.is_none());
    t.link_news(question(1));
    assert!(asks(&mut t, QUIET / 2).await.is_none());
    t.say("* something else");
    assert!(asks(&mut t, QUIET / 2 + TICK).await.is_some());
}

/// Without a live terminal of its own there is no bell, no offer, and no byte, also if the
/// terminal went to the background since.
#[tokio::test(start_paused = true)]
async fn nothing_but_a_live_terminal_is_rung() {
    let (mut t, mut typing) = new_window(true);
    t.bell_rings = |_| false;
    t.offer_bell();
    typing.write_all(b"bell on\n").await.unwrap();
    assert!(asks(&mut t, TICK).await.is_none());
    assert!(said(&t).contains(bell::NOWHERE) && !said(&t).contains(bell::OFFER));
    t.link_news(question(1));
    assert!(asks(&mut t, 2 * QUIET).await.is_none());

    // That was no offer: there is one now, and only then the bell.
    t.bell_rings = |_| true;
    assert!(!t.bell_offered);
    typing.write_all(b"bell on\nbell on\n").await.unwrap();
    assert!(asks(&mut t, TICK).await.is_none());
    t.link_news(question(2));
    assert!(asks(&mut t, 2 * QUIET).await.is_some());
    t.bell_rings = |_| false;
    t.shared(Done::Still(true));
    assert_eq!(rings(&t), 1);
    assert!(!is_live_terminal(None));
    let file = std::fs::File::open("/dev/null").unwrap();
    use std::os::fd::AsRawFd as _;
    assert!(!is_live_terminal(Some(file.as_raw_fd())));
}

/// The machine's input can't turn it on, and its output never gets the byte.
#[tokio::test(start_paused = true)]
async fn machine_input_turns_nothing_on() {
    let (mut t, _typing) = window();
    t = t.with_machine_input(&b"bell on\n"[..], std::io::sink());
    t.link_news(question(1));
    assert!(asks(&mut t, 2 * QUIET).await.is_none());
    assert!(!t.bell.is_on());
    assert_eq!(rings(&t), 0);
}

#[test]
fn help_shows_what_is_typed() {
    let help = run_help();
    let lines = "\n  bell on                       ring in this window when something waits\
                 \n  bell off                      ring no more in this window\n";
    assert!(help.contains(lines), "{help}");
}

/// However the window was opened, the first `bell on` of a window that did not show the offer
/// shows all of it and rings nothing. The second is the yes.
#[tokio::test(start_paused = true)]
async fn it_is_turned_on_only_after_the_whole_offer() {
    for shared in [false, true] {
        // Never shared anything; opened again with a share; a link was just used.
        for (asked, shares, at_once) in [
            (false, false, false),
            (false, true, false),
            (true, true, true),
        ] {
            let (t, mut typing) = new_window(shared);
            let mut t = t.with_bell(asked, shares);
            assert!(asks(&mut t, TICK).await.is_none());
            let seen = |t: &Window| {
                let said = said(t);
                assert_eq!(
                    said.contains(bell::SHARED),
                    said.contains(bell::OFFER) && shared
                );
                said.matches(bell::OFFER).count()
            };
            assert_eq!(seen(&t), usize::from(at_once));
            assert!(!said(&t).contains(bell::FIRST));
            let off = shares && !at_once;
            assert_eq!(said(&t).contains(bell::IS_OFF), off);
            if !at_once {
                typing.write_all(b"bell on\n").await.unwrap();
                assert!(asks(&mut t, TICK).await.is_none());
                assert_eq!(seen(&t), 1);
                let both = format!("\n{}\n\n{}", bell::FIRST, bell::OFFER);
                assert!(said(&t).contains(&both), "{}", said(&t));
                assert!(!t.bell.is_on() && !said(&t).contains(bell::ON));
                t.link_news(question(1));
                assert!(asks(&mut t, 2 * QUIET).await.is_none());
            }
            assert_eq!(rings(&t), 0, "before the choice");
            typing.write_all(b"bell on\n").await.unwrap();
            assert!(asks(&mut t, TICK).await.is_none());
            assert!(t.bell.is_on() && said(&t).contains(bell::ON));
            assert_eq!((seen(&t), rings(&t)), (1, 1));
            // Once in a window, also after it was off.
            typing.write_all(b"bell off\nbell on\n").await.unwrap();
            assert!(asks(&mut t, TICK).await.is_none());
            assert_eq!((seen(&t), rings(&t)), (1, 2));
        }
    }
}

/// An offer that still waits to be shown at the opening was not seen.
#[tokio::test]
async fn an_offer_that_waits_to_be_shown_does_not_count() {
    let (t, _typing) = new_window(true);
    let mut t = t.with_bell(true, true);
    t.bell_command(true);
    assert!(!t.bell.is_on() && rings(&t) == 0);
    t.bell_opening();
    assert_eq!(said(&t).matches(bell::OFFER).count(), 1);
    t.bell_command(true);
    assert!(t.bell.is_on() && rings(&t) == 1);
}

/// An output that fails once: in the middle of the line about others, or when the whole offer
/// is written and has to leave.
struct Failing {
    kept: Vec<u8>,
    at_flush: bool,
    failed: bool,
}

impl std::io::Write for Failing {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.kept.extend_from_slice(buf);
        let half = &bell::SHARED.as_bytes()[..bell::SHARED.len() / 2];
        let at = self.kept.windows(half.len()).position(|w| w == half);
        match at {
            Some(at) if !self.failed && !self.at_flush => {
                self.failed = true;
                self.kept.truncate(at + half.len());
                Err(std::io::ErrorKind::Other.into())
            }
            _ => Ok(buf.len()),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let whole = String::from_utf8_lossy(&self.kept).contains(bell::SHARED);
        if self.at_flush && whole && !self.failed {
            self.failed = true;
            return Err(std::io::ErrorKind::Other.into());
        }
        Ok(())
    }
}

/// An offer that did not reach the window in full was not shown, wherever it began: the next
/// `bell on` shows all of it and rings nothing, and only the one after turns the bell on.
#[tokio::test]
async fn an_offer_that_did_not_reach_the_window_does_not_count() {
    for at_flush in [false, true] {
        for typed in [false, true] {
            let out = Failing {
                kept: Vec::new(),
                at_flush,
                failed: false,
            };
            let mut t = Terminal::new(tokio::io::empty(), out);
            t.bell_rings = |_| true;
            t.bell_shared = || true;
            if typed {
                t.bell_command(true);
            } else {
                t = t.with_bell(true, true);
                t.bell_opening();
            }
            assert!(t.out.failed);
            assert!(!t.bell_offered && !t.bell.is_on());

            let before = t.out.kept.len();
            t.bell_command(true);
            let again = String::from_utf8(t.out.kept[before..].to_vec()).unwrap();
            let whole = format!("{}\n{}", bell::OFFER, bell::SHARED);
            assert!(again.contains(whole.trim_end()), "{again}");
            assert!(!t.bell.is_on() && !t.out.kept.contains(&7));

            t.bell_command(true);
            assert!(t.bell.is_on());
            assert_eq!(t.out.kept.iter().filter(|b| **b == 7).count(), 1);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn it_is_offered_once_where_the_waiting_begins() {
    let (mut t, _typing) = new_window(true);
    t.offer_bell();
    t.offer_bell();
    assert_eq!(said(&t).matches(bell::OFFER).count(), 1);
    assert_eq!(said(&t).matches(bell::SHARED).count(), 1);
    assert!(!said(&t).contains(bell::FIRST) && bell::FIRST.len() <= 80);
    for line in said(&t).lines() {
        assert!(line.chars().count() <= 80, "{line}");
    }
}
