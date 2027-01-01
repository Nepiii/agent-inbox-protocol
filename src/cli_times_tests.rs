//! What is said of a moment: its day, clock and offset from one conversion.

use super::*;

pub(crate) fn utc(text: &str) -> OffsetDateTime {
    OffsetDateTime::parse(text, &time::format_description::well_known::Rfc3339).unwrap()
}

/// Runs this very test again in a process of its own with that clock. True there.
pub(crate) fn on_clock(test: &str, tz: &str) -> bool {
    if std::env::var("TZ").as_deref() == Ok(tz) {
        return true;
    }
    let mut child = std::process::Command::new(std::env::current_exe().unwrap());
    child.args(["--exact", test]);
    let stdio = std::process::Stdio::piped;
    child.stdin(std::process::Stdio::null());
    child.stdout(stdio()).stderr(stdio());
    let out = crate::forkguard::output(child.env("TZ", tz)).unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && said.contains("1 passed"), "{said}");
    false
}

#[test]
fn a_day_east_of_utc_is_the_one_there() {
    if on_clock(
        "cli::times_tests::a_day_east_of_utc_is_the_one_there",
        TOKYO,
    ) {
        let (at, now) = (utc("2027-01-03T21:30:10Z"), utc("2026-12-27T12:00:00Z"));
        assert_eq!(local_exact(at, now), "4 January, 06:30:10 (UTC+09:00)");
        let unsettled = crate::share::opened::Unsettled {
            share: "one".into(),
            answer: "one".into(),
            project: "payments-api".into(),
            whom: "ana".into(),
            at: Some(at),
        };
        let text = crate::share::opened::never_known(&unsettled, local_hh_mm);
        assert!(text.contains(", 4 January at 06:30"), "{text}");
        let now = utc("2027-01-03T14:59:59Z");
        assert_eq!(local_exact(at, now), "tomorrow, 06:30:10 (UTC+09:00)");
        let now = utc("2027-01-03T15:00:00Z");
        assert_eq!(local_exact(at, now), "today, 06:30:10 (UTC+09:00)");
    }
}

pub(crate) const TOKYO: &str = "JST-9";
pub(crate) const PACIFIC: &str = "PST8PDT,M3.2.0,M11.1.0";

#[test]
fn a_day_west_of_utc_is_the_one_there() {
    if on_clock(
        "cli::times_tests::a_day_west_of_utc_is_the_one_there",
        PACIFIC,
    ) {
        let (at, now) = (utc("2027-01-03T02:12:45Z"), utc("2026-12-27T12:00:00Z"));
        assert_eq!(local_exact(at, now), "2 January, 18:12:45 (UTC-08:00)");
    }
}

/// Between the two the clock changes: each has the offset of its own moment, and the next day is
/// the next one also when this one has 23 or 25 hours.
#[test]
fn a_change_of_the_clock_moves_no_day() {
    if on_clock(
        "cli::times_tests::a_change_of_the_clock_moves_no_day",
        PACIFIC,
    ) {
        let now = utc("2027-03-13T20:00:00Z");
        let before = utc("2027-03-14T09:59:59Z");
        assert_eq!(local_exact(before, now), "tomorrow, 01:59:59 (UTC-08:00)");
        let after = utc("2027-03-14T10:00:00Z");
        assert_eq!(local_exact(after, now), "tomorrow, 03:00 (UTC-07:00)");
        // 23:30 before the short day: a day of 24 hours later is already the day after next.
        let now = utc("2027-03-14T07:30:00Z");
        assert_eq!(
            local_exact(utc("2027-03-15T06:00:00Z"), now),
            "tomorrow, 23:00 (UTC-07:00)"
        );
        assert_eq!(
            local_exact(utc("2027-03-15T07:10:00Z"), now),
            "15 March, 00:10 (UTC-07:00)"
        );
        // 00:30 on the long day: 24 hours later it is still that day.
        let now = utc("2027-11-07T07:30:00Z");
        assert_eq!(
            local_exact(utc("2027-11-08T07:30:00Z"), now),
            "today, 23:30 (UTC-08:00)"
        );
        assert_eq!(
            local_exact(utc("2027-11-08T08:30:00Z"), now),
            "tomorrow, 00:30 (UTC-08:00)"
        );
        // That day has 01:30 twice.
        for (at, zone) in [("08:30:05", "07"), ("09:30:05", "08")] {
            let at = utc(&format!("2027-11-07T{at}Z"));
            let want = format!("today, 01:30:05 (UTC-{zone}:00)");
            assert_eq!(local_exact(at, now), want);
        }
    }
}

#[test]
fn without_a_zone_it_is_utc() {
    if on_clock("cli::times_tests::without_a_zone_it_is_utc", "UTC0") {
        let at = utc("2027-01-03T21:30:10Z");
        assert_eq!(local_exact(at, at), "today, 21:30:10 (UTC)");
    }
}

#[test]
fn an_offset_is_said_with_its_minutes() {
    for (minutes, text) in [(0, "UTC"), (60, "UTC+01:00"), (-210, "UTC-03:30")] {
        assert_eq!(zone(minutes), text);
    }
}

/// The same moment for two people, near midnight for each: a sender's own screen has the
/// sender's clock and its offset, and what the other person gets is in UTC, the same from
/// anywhere.
fn an_end_near_midnight(at: &str, own: [&str; 2], sent: &str, copied: &str) {
    let at = utc(at);
    assert_eq!([local_end(at), local_end_at(at)], own);
    assert_eq!(utc_end(at), sent);
    assert_eq!(crate::share::reply::copied_on(at), copied);
}

#[test]
fn an_end_is_said_for_the_one_who_reads_it_in_tokyo() {
    if on_clock(
        "cli::times_tests::an_end_is_said_for_the_one_who_reads_it_in_tokyo",
        TOKYO,
    ) {
        let own = [
            "4 January, 00:30:10 (UTC+09:00)",
            "4 January at 00:30:10 (UTC+09:00)",
        ];
        let (sent, copied) = ("3 January, 15:30:10 UTC", "3 January (UTC)");
        an_end_near_midnight("2027-01-03T15:30:10Z", own, sent, copied);
        let own = [
            "4 January, 09:10 (UTC+09:00)",
            "4 January at 09:10 (UTC+09:00)",
        ];
        let (sent, copied) = ("4 January, 00:10 UTC", "4 January (UTC)");
        an_end_near_midnight("2027-01-04T00:10:00Z", own, sent, copied);
    }
}

#[test]
fn an_end_is_said_for_the_one_who_reads_it_in_the_west() {
    if on_clock(
        "cli::times_tests::an_end_is_said_for_the_one_who_reads_it_in_the_west",
        PACIFIC,
    ) {
        let own = [
            "3 January, 16:10 (UTC-08:00)",
            "3 January at 16:10 (UTC-08:00)",
        ];
        let (sent, copied) = ("4 January, 00:10 UTC", "4 January (UTC)");
        an_end_near_midnight("2027-01-04T00:10:00Z", own, sent, copied);
        let own = [
            "3 January, 23:59:59 (UTC-08:00)",
            "3 January at 23:59:59 (UTC-08:00)",
        ];
        let (sent, copied) = ("4 January, 07:59:59 UTC", "4 January (UTC)");
        an_end_near_midnight("2027-01-04T07:59:59Z", own, sent, copied);
    }
}
