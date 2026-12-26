use std::path::PathBuf;

use time::Duration;

use super::super::choose::Choice;
use super::super::copy::{self, SHARES};
use super::*;

struct Place(PathBuf);

impl Place {
    fn new(name: &str) -> Place {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/tmp")
            .join(format!("acts-{name}-{}", std::process::id()));
        std::fs::create_dir_all(root.join("project")).unwrap();
        std::fs::create_dir_all(root.join("inbox")).unwrap();
        std::fs::write(root.join("project/README.md"), "Synthetic text.\n").unwrap();
        let place = Place(root);
        copy::sweep(&place.inbox(), &[]).unwrap();
        place
    }

    fn inbox(&self) -> PathBuf {
        self.0.join("inbox")
    }

    fn act(&self, shares: &mut Shares, a: Act, at: OffsetDateTime) -> Done {
        let inbox = self.inbox();
        let me = Me {
            inbox: &inbox,
            user: "@sam:relay.example.org",
            device: "SYNTHETICDEV",
            key: &"A".repeat(43),
            master: &"I".repeat(43),
            from: "sam",
            contacts: &[],
        };
        let done = act(shares, &me, a, at);
        shares.tidy(&inbox).unwrap();
        done
    }

    fn agreed(&self, project: &str, whom: &str) -> Act {
        let from = self.0.join("project");
        let staged = copy::stage(&from, &Choice::ReadmeAndDocs, &self.inbox()).unwrap();
        Act::Share {
            agreed: Agreed {
                project: project.into(),
                folder: format!("/synthetic/{project}"),
                whom: whom.into(),
                from: "Sam R".into(),
                connected: false,
                digest: staged.snapshot.digest().to_owned(),
                revision: staged.revision,
                until: now() + Duration::days(30),
            },
            bound: None,
            relay: relay(),
        }
    }

    fn copies(&self) -> usize {
        std::fs::read_dir(self.inbox().join(SHARES))
            .unwrap()
            .count()
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = copy::sweep(&self.inbox(), &[]);
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn relay() -> Origin {
    Origin::parse("https://relay.example.org").unwrap()
}

fn now() -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp(1_900_000_000).unwrap()
}

fn guests(n: usize) -> Act {
    Act::AddGuests {
        invites: (0..n).map(|i| format!("synthetic-{i}")).collect(),
        until: now() + Duration::days(30),
    }
}

fn stop(project: &str, whom: Option<&str>) -> Act {
    Act::Stop {
        project: project.into(),
        whom: whom.map(str::to_owned),
    }
}

#[test]
fn one_word_is_enough_until_two_people_have_the_project() {
    let p = Place::new("words");
    let mut shares = Shares::default();
    let done = p.act(&mut shares, guests(4), now());
    assert!(matches!(
        done,
        Done::Guests {
            new: 4,
            known: 0,
            unused: (4, Some(_), true)
        }
    ));
    for whom in ["ana", "bo"] {
        let a = p.agreed("api", whom);
        let done = p.act(&mut shares, a, now());
        assert!(matches!(done, Done::Link { row, .. } if row.whom == whom));
    }
    // Two: nothing changes, and both are named.
    let before = shares.clone();
    let new_link = |whom: Option<&str>| Act::NewLink {
        project: "API".into(),
        whom: whom.map(str::to_owned),
        relay: relay(),
    };
    for a in [stop("API", None), new_link(None)] {
        let Done::Which { rows, .. } = p.act(&mut shares, a, now()) else {
            panic!("one was taken");
        };
        let names: Vec<_> = rows.iter().map(|r| r.whom.as_str()).collect();
        assert_eq!(names, ["ana", "bo"]);
        assert!(shares == before);
    }
    let done = p.act(&mut shares, stop("api", Some("ana")), now());
    assert!(matches!(done, Done::Stopped { still, .. } if still == ["bo"]));
    assert_eq!(p.copies(), 1);
    // One again: its name is not needed.
    let done = p.act(&mut shares, new_link(None), now());
    let left = Some(shares.guests_left(now()).0);
    assert!(matches!(done, Done::Link { row, left: l, .. } if row.whom == "bo" && l == left));
    let done = p.act(&mut shares, stop("Api", None), now());
    assert!(matches!(done, Done::Stopped { still, .. } if still.is_empty()));
    let done = p.act(&mut shares, stop("api", None), now());
    assert!(matches!(done, Done::Refused(Refused::NoShare)));
    assert_eq!(p.copies(), 0);
}

#[test]
fn a_share_past_its_last_day_is_over_whatever_is_asked() {
    let p = Place::new("over");
    let mut shares = Shares::default();
    p.act(&mut shares, guests(2), now());
    let a = p.agreed("api", "ana");
    p.act(&mut shares, a, now());
    let later = now() + Duration::days(31);
    let done = p.act(&mut shares, stop("api", None), later);
    assert!(matches!(done, Done::Refused(Refused::NoShare)));
    assert_eq!(p.copies(), 0);
    // It is listed as ended until the owner was told, and then no more.
    for ends in [1, 0] {
        let Done::List { live, ended, .. } = p.act(&mut shares, Act::List, later) else {
            panic!("no list");
        };
        assert_eq!((live.len(), ended.len()), (0, ends));
        assert!(ended.iter().all(|r| r.ended == Some(End::Expired)));
        let shown = ended.into_iter().map(|r| (r.revision, r.ended)).collect();
        p.act(&mut shares, Act::Told(shown), later);
    }
}

#[test]
fn a_connected_contact_without_their_pins_is_refused() {
    let p = Place::new("pins");
    let mut shares = Shares::default();
    p.act(&mut shares, guests(1), now());
    let Act::Share {
        mut agreed, relay, ..
    } = p.agreed("api", "ana")
    else {
        unreachable!()
    };
    agreed.connected = true;
    let before = shares.clone();
    let a = Act::Share {
        agreed,
        bound: None,
        relay,
    };
    assert!(matches!(
        p.act(&mut shares, a, now()),
        Done::Refused(Refused::Form)
    ));
    assert!(shares == before);
    // The refused copy goes with the next tidying.
    assert_eq!(p.copies(), 0);
}

#[test]
fn an_end_after_the_list_was_shown_is_still_to_be_told() {
    let p = Place::new("between");
    let mut shares = Shares::default();
    p.act(&mut shares, guests(2), now());
    let a = p.agreed("api", "ana");
    p.act(&mut shares, a, now());
    // Bo's was agreed a day later, and ends a day later.
    let day = Duration::days(1);
    let Act::Share {
        mut agreed,
        bound,
        relay,
    } = p.agreed("api", "bo")
    else {
        unreachable!()
    };
    agreed.until += day;
    let a = Act::Share {
        agreed,
        bound,
        relay,
    };
    p.act(&mut shares, a, now() + day);
    let end = now() + Duration::days(30);
    let ended = |shares: &mut Shares, at| {
        let Done::List { ended, .. } = p.act(shares, Act::List, at) else {
            panic!("no list");
        };
        let who = ended.iter().map(|r| r.whom.clone()).collect::<Vec<_>>();
        let shown = ended
            .into_iter()
            .map(|r| (r.revision, r.ended))
            .collect::<Vec<_>>();
        (who, shown)
    };
    let (who, shown) = ended(&mut shares, end);
    assert_eq!(who, ["ana"]);
    // Bo's ends before the receipt for ana's arrives.
    p.act(&mut shares, Act::Told(shown), end + day);
    assert_eq!(ended(&mut shares, end + day).0, ["bo"]);
}

#[test]
fn a_yes_after_the_end_on_the_screen_shares_nothing_and_says_so() {
    let p = Place::new("passed");
    let mut shares = Shares::default();
    p.act(&mut shares, guests(1), now());
    let a = p.agreed("api", "ana");
    let before = shares.clone();
    let done = p.act(&mut shares, a, now() + Duration::days(30));
    assert_eq!(
        crate::share::words::done(&done),
        "Nothing was shared: the last day on that screen has passed.\n\
         To share it with a new last day:  share /synthetic/api"
    );
    assert!(shares == before);
    assert_eq!(p.copies(), 0);
}
