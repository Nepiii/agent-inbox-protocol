use super::super::tests::{
    days, now, origin, owner, share, with_guests, yes, Place as Disk, KEY, MASTER,
};
use super::*;

const RELAY: &str = "https://relay.example.org";

fn device(name: &str, device: &str) -> Device {
    Device {
        user: format!("@{name}:relay.example.org"),
        device: device.into(),
        key: KEY.replace(
            "AAAA",
            if device.ends_with('2') {
                "BBBB"
            } else {
                "AAAA"
            },
        ),
        master: MASTER.into(),
    }
}

fn by(name: &str, dev: &str, attempt: char) -> Claimant {
    Claimant {
        who: device(name, dev),
        connect: attempt.to_string().repeat(32),
    }
}

fn contact(name: &str, account: &str, how: How) -> Contact {
    Contact {
        name: name.into(),
        relay: RELAY.into(),
        who: device(account, "DEV1"),
        how,
    }
}

fn digits(text: &str) -> Digits {
    Digits::read(text).unwrap()
}

/// A connect message for the link of that share.
fn request(shares: &Shares, at: usize, by: &Claimant, asked: bool) -> Envelope {
    let q = Question::ask("Can a refund be partial?", now()).unwrap();
    let link = shares.all()[at].any_link().unwrap();
    Envelope::connect(link, by, &digits("0482"), asked.then_some(&q)).unwrap()
}

fn claim(shares: &mut Shares, at: usize, by: &Claimant, contacts: &[Contact]) {
    let e = request(shares, at, by, true);
    assert_eq!(shares.take(&e, &by.who, contacts, now()), Taken::Claimed);
}

fn shown(shares: &mut Shares, at: usize, contacts: &[Contact], t: OffsetDateTime) -> Shown {
    let id = shares.all()[at].id().to_owned();
    match shares.look(&id, contacts, t) {
        Look::Digits(shown) => shown,
        other => panic!("{other:?}"),
    }
}

/// Stored and read again, as after a restart.
fn restarted(shares: &Shares) -> Shares {
    Shares::read(Some(&shares.bytes())).unwrap()
}

fn one(p: &Disk) -> Shares {
    let mut shares = with_guests(3);
    share(&mut shares, p, &p.staged(), "ana").unwrap();
    shares
}

fn stored(shares: &Shares) -> String {
    String::from_utf8(shares.bytes()).unwrap()
}

#[test]
fn the_digits_connect_one_person_once() {
    let p = Disk::new("claim-match");
    let mut shares = one(&p);
    let ana = by("ana", "DEV1", 'a');
    let first = request(&shares, 0, &ana, true);
    claim(&mut shares, 0, &ana, &[]);
    assert!(stored(&shares).contains("\"0482\""));
    // Neither a repeat, nor the same person's other attempt, nor somebody else changes it.
    let before = stored(&shares);
    let silence = |changed| Taken::Silence { changed };
    assert_eq!(shares.take(&first, &ana.who, &[], now()), silence(false));
    assert_eq!(stored(&shares), before);
    for other in [
        by("ana", "DEV1", 'b'),
        by("ana", "DEV2", 'a'),
        by("bo", "DEV1", 'a'),
    ] {
        let e = request(&shares, 0, &other, false);
        assert_eq!(shares.take(&e, &other.who, &[], now()), silence(true));
    }
    assert_eq!(shares.all()[0].others(), 3);
    assert_eq!(shares.waiting().len(), 1);

    let mut shares = restarted(&shares);
    let screen = shown(&mut shares, 0, &[], now());
    assert_eq!(
        (screen.typed.as_str(), screen.asked, screen.left),
        ("ana", true, 3)
    );
    assert_eq!(
        screen.place,
        Place {
            name: "ana".into(),
            known: false
        }
    );
    assert_eq!(screen.ends, now() + Duration::hours(24));
    let done = shares.enter(&p.inbox(), &screen, &digits("0482"), &[], &now);
    let Entered::Matched {
        by: who,
        place,
        question,
        late,
    } = done
    else {
        panic!("{done:?}");
    };
    assert_eq!(
        (who, place, late),
        (ana.clone(), screen.place.clone(), false)
    );
    assert_eq!(question.unwrap().text(), "Can a refund be partial?");
    assert!(
        // As a value of its own: a random ID may hold the same four digits.
        !stored(&shares).contains("\"0482\""),
        "digits are kept no longer"
    );

    // The same request goes on; another is refused; digits do nothing any more.
    let mut shares = restarted(&shares);
    let id = shares.all()[0].id().to_owned();
    assert_eq!(shares.take(&first, &ana.who, &[], now()), Taken::Again(id));
    let bo = by("bo", "DEV1", 'a');
    let e = request(&shares, 0, &bo, false);
    let Taken::Refuse(late) = shares.take(&e, &bo.who, &[], now()) else {
        panic!("not refused");
    };
    let (refusal, _) = shares.refusal(&late, now()).unwrap();
    let link = shares.all()[0].any_link().unwrap();
    assert!(refusal.proves(Kind::Refuse, link) && refusal.by() == bo);
    let again = shares.enter(&p.inbox(), &screen, &digits("0482"), &[], &now);
    assert_eq!(again, Entered::Moved(Look::Nothing));
    assert_eq!(shares.all()[0].used_by(), Some(&ana));
}

#[test]
fn only_a_proven_request_for_a_live_link_claims_it() {
    let p = Disk::new("claim-proof");
    let shares = one(&p);
    let ana = by("ana", "DEV1", 'a');
    let e = request(&shares, 0, &ana, true);
    let silent = |contacts: &[Contact], e: &Envelope, from: &Device, at| {
        let mut s = shares.clone();
        assert_eq!(
            s.take(e, from, contacts, at),
            Taken::Silence { changed: false }
        );
        assert!(s == shares);
    };
    // From another device than it names; for another inbox's link; too late; from an account
    // known by codes.
    silent(&[], &e, &device("ana", "DEV2"), now());
    silent(&[], &e, &device("bo", "DEV1"), now());
    let other = one(&p);
    silent(&[], &request(&other, 0, &ana, true), &ana.who, now());
    silent(&[], &e, &ana.who, days(7));
    silent(&[contact("sis", "ana", How::Coded)], &e, &ana.who, now());
    let mut stopped = shares.clone();
    stopped.stop("payments-api", "ana").unwrap();
    let silence = Taken::Silence { changed: false };
    assert_eq!(stopped.take(&e, &ana.who, &[], now()), silence);
}

#[test]
fn three_wrong_entries_end_the_link_and_not_the_share() {
    let p = Disk::new("claim-tries");
    let mut shares = one(&p);
    let ana = by("ana", "DEV1", 'a');
    let e = request(&shares, 0, &ana, true);
    claim(&mut shares, 0, &ana, &[]);
    let secret = shares.all()[0].any_link().unwrap().secret().to_owned();
    let (id, until) = (shares.all()[0].id().to_owned(), shares.all()[0].until());
    let screen = shown(&mut shares, 0, &[], now());
    for left in [2, 1] {
        let done = shares.enter(&p.inbox(), &screen, &digits("0483"), &[], &now);
        assert_eq!(done, Entered::Wrong { left });
        shares = restarted(&shares);
        assert_eq!(shown(&mut shares, 0, &[], now()).left, left);
    }
    assert!(stored(&shares).contains("\"0482\""), "kept until then");
    let done = shares.enter(&p.inbox(), &screen, &digits("1482"), &[], &now);
    assert_eq!(done, Entered::Last);
    // Too late now, also with the right ones, and after a restart.
    let mut shares = restarted(&shares);
    let done = shares.enter(&p.inbox(), &screen, &digits("0482"), &[], &now);
    assert_eq!(done, Entered::Moved(Look::Nothing));
    let silence = Taken::Silence { changed: false };
    assert_eq!(shares.take(&e, &ana.who, &[], now()), silence);
    // Without the three random names, in which any four digits can come up by chance.
    let mut kept = stored(&shares);
    for random in [id.as_str(), e.link_id(), shares.all()[0].revision()] {
        assert!(kept.contains(random), "{random}");
        kept = kept.replace(random, "");
    }
    for gone in [secret.as_str(), "0482", "refund", "DEV1"] {
        assert!(!kept.contains(gone), "{gone}");
    }
    assert_eq!(shares.all()[0].lost(), Some(Lost::Tries));

    // The share waits for a new link, with its copy and its own end.
    shares.tidy(&p.inbox()).unwrap();
    assert_eq!(p.copies(), 1);
    let relay = origin();
    let mut new = shares.clone();
    let made = new
        .new_link_for(
            &p.inbox(),
            &[],
            &owner(&relay),
            "payments-api",
            "ana",
            days(1),
        )
        .unwrap();
    assert_eq!(
        (made.id(), made.until(), made.others()),
        (id.as_str(), until, 0)
    );
    let link = made.link().unwrap().clone();
    assert!(link.secret() != secret && link.id() != e.link_id());
    // A fresh invitation; the one before is not given out again.
    assert_eq!(new.guests_left(now()).0, 1);
    assert_eq!(new.take(&e, &ana.who, &[], days(1)), silence);

    // Stopped or over in the meantime: no link.
    let mut stopped = shares.clone();
    stopped.stop("payments-api", "ana").unwrap();
    for (mut s, at) in [(stopped, days(1)), (shares.clone(), until)] {
        let r = s.new_link_for(&p.inbox(), &[], &owner(&relay), "payments-api", "ana", at);
        assert!(matches!(r, Err(Refused::NoShare)));
    }
    // A changed copy: no link, and the share is over.
    p.alter(&shares.all()[0].revision.clone());
    let r = shares.new_link_for(
        &p.inbox(),
        &[],
        &owner(&relay),
        "payments-api",
        "ana",
        days(1),
    );
    assert!(matches!(r, Err(Refused::Altered)));
    assert_eq!(shares.all()[0].ended(), Some(End::Altered));
}

#[test]
fn the_time_for_the_digits_starts_when_they_are_first_asked_for() {
    let p = Disk::new("claim-time");
    let mut shares = one(&p);
    claim(&mut shares, 0, &by("ana", "DEV1", 'a'), &[]);
    // Days later: 24 hours from then. A second look moves nothing.
    let first = shown(&mut shares, 0, &[], days(3));
    assert_eq!(first.ends, days(4));
    let mut shares = restarted(&shares);
    let again = shown(&mut shares, 0, &[], days(4) - Duration::seconds(1));
    assert_eq!(again, first);
    let mut late = shares.clone();
    let done = late.enter(&p.inbox(), &first, &digits("0482"), &[], &|| days(4));
    assert_eq!(done, Entered::Moved(Look::Late));
    assert_eq!(late.late().count(), 1);
    // The share ends before the receipt for this notice: that end is still to be told.
    let notice = [Seen::Link(late.all()[0].link_id().unwrap().to_owned())];
    let mut over = late.clone();
    over.expire(days(30));
    over.told(&notice);
    assert_eq!((over.late().count(), over.untold().count()), (0, 1));
    late.told(&notice);
    assert_eq!(
        (late.late().count(), late.all()[0].lost()),
        (0, Some(Lost::Late))
    );

    // Never past the link's own end, also when nobody looked.
    let mut shares = one(&p);
    claim(&mut shares, 0, &by("ana", "DEV1", 'a'), &[]);
    let end = shares.all()[0].any_link().unwrap().until().unwrap();
    let mut close = shares.clone();
    assert_eq!(
        shown(&mut close, 0, &[], end - Duration::hours(1)).ends,
        end
    );
    assert!(shares.expire(end) && !shares.expire(end));
    assert_eq!(shares.all()[0].lost(), Some(Lost::Late));
    // A link nobody used: over without a word, the share goes on.
    let mut unused = one(&p);
    assert!(unused.expire(end));
    assert_eq!(
        (unused.all()[0].lost(), unused.late().count()),
        (Some(Lost::Unused), 0)
    );
    // A question whose own time passed is only counted; the person is connected all the same.
    let mut asked_early = one(&p);
    let ana = by("ana", "DEV1", 'a');
    let q = Question::ask("Can a refund be partial?", days(-6)).unwrap();
    let link = asked_early.all()[0].link().unwrap();
    let e = Envelope::connect(link, &ana, &digits("0482"), Some(&q)).unwrap();
    assert_eq!(asked_early.take(&e, &ana.who, &[], now()), Taken::Claimed);
    let screen = shown(&mut asked_early, 0, &[], days(1));
    let done = asked_early.enter(&p.inbox(), &screen, &digits("0482"), &[], &|| days(1));
    assert!(
        matches!(
            done,
            Entered::Matched {
                question: None,
                late: true,
                ..
            }
        ),
        "{done:?}"
    );
}

#[test]
fn the_place_is_by_account_device_and_key() {
    let p = Disk::new("claim-place");
    let linked = |name: &str, account: &str| contact(name, account, How::Linked);
    let (ana, ben) = (linked("ana", "ana"), linked("ben", "ben"));
    let new = |name: &str| {
        Ok(Place {
            name: name.into(),
            known: false,
        })
    };
    let under = |name: &str| {
        Ok(Place {
            name: name.into(),
            known: true,
        })
    };
    let same = by("ana", "DEV1", 'a');
    let device2 = by("ana", "DEV2", 'a');
    let cleo = by("cleo", "DEV1", 'a');
    let ended = contact("ana", "ana", How::Ended { by_owner: false });
    type Want = Result<Place, Misfit>;
    let table: Vec<(&str, Vec<Contact>, &Claimant, Want)> = vec![
        // The typed name is a contact's.
        ("ana", vec![ana.clone(), ben.clone()], &same, under("ana")),
        (
            "ana",
            vec![ana.clone()],
            &cleo,
            Err(Misfit::Account("ana".into())),
        ),
        (
            "ana",
            vec![ana.clone()],
            &device2,
            Err(Misfit::Device("ana".into())),
        ),
        (
            "ben",
            vec![ana.clone(), ben.clone()],
            &same,
            Err(Misfit::Theirs("ana".into())),
        ),
        (
            "ana",
            vec![ended.clone()],
            &same,
            Err(Misfit::Device("ana".into())),
        ),
        // It is free.
        ("ana-m", vec![ana.clone()], &same, under("ana")),
        (
            "ana-m",
            vec![ana.clone()],
            &device2,
            Err(Misfit::Device("ana".into())),
        ),
        ("cleo", vec![ana.clone(), ben.clone()], &cleo, new("cleo")),
        (
            "dora",
            vec![ended],
            &same,
            Err(Misfit::Device("ana".into())),
        ),
        (
            "dora",
            vec![ana.clone(), linked("ana-2", "ana")],
            &same,
            Err(Misfit::Device("ana".into())),
        ),
    ];
    for (typed, contacts, who, want) in table {
        let mut shares = with_guests(1);
        share(&mut shares, &p, &p.staged(), typed).unwrap();
        claim(&mut shares, 0, who, &contacts);
        let id = shares.all()[0].id().to_owned();
        let what = format!("{typed} used by {}", who.who.user);
        match (shares.look(&id, &contacts, now()), want) {
            (Look::Digits(s), Ok(place)) => assert_eq!(s.place, place, "{what}"),
            (Look::Misfit { typed: t, why }, Err(want)) => {
                assert_eq!((t.as_str(), why), (typed, want), "{what}");
                assert_eq!(shares.all()[0].lost(), Some(Lost::Misfit), "{what}");
                assert_eq!(shares.look(&id, &contacts, now()), Look::Nothing);
            }
            (got, want) => panic!("{what}: {got:?}, not {want:?}"),
        }
    }
}

/// Each of a contact's four pins alone: the claim is no longer hers.
#[test]
fn every_pin_counts_on_its_own() {
    let p = Disk::new("claim-pins");
    let ana = contact("ana", "ana", How::Linked);
    let other = |key: &str| key.replacen("AAAA", "BBBB", 1).replacen("IIII", "JJJJ", 1);
    let who = &ana.who;
    for (what, claimant) in [
        (
            "device",
            Device {
                device: "OTHER".into(),
                ..who.clone()
            },
        ),
        (
            "key",
            Device {
                key: other(&who.key),
                ..who.clone()
            },
        ),
        (
            "master",
            Device {
                master: other(&who.master),
                ..who.clone()
            },
        ),
    ] {
        for typed in ["ana", "ana-m"] {
            let mut shares = with_guests(1);
            share(&mut shares, &p, &p.staged(), typed).unwrap();
            let by = Claimant {
                who: claimant.clone(),
                connect: "a".repeat(32),
            };
            claim(&mut shares, 0, &by, std::slice::from_ref(&ana));
            let id = shares.all()[0].id().to_owned();
            let look = shares.look(&id, std::slice::from_ref(&ana), now());
            let why = Misfit::Device("ana".into());
            let typed = typed.to_owned();
            assert_eq!(look, Look::Misfit { typed, why }, "{what}");
        }
        // And a request is only taken from the very device it names.
        let mut shares = one(&p);
        let e = request(&shares, 0, &by("ana", "DEV1", 'a'), false);
        let taken = shares.take(&e, &claimant, &[], now());
        assert_eq!(taken, Taken::Silence { changed: false }, "{what}");
    }
}

#[test]
fn a_link_for_a_contact_fits_only_that_contact() {
    let p = Disk::new("claim-bound");
    let staged = p.staged();
    let digest = staged.snapshot.digest();
    let ana = contact("ana", "ana", How::Linked);
    let bound = Bound {
        relay: RELAY.into(),
        user: ana.who.user.clone(),
        device: ana.who.device.clone(),
        key: ana.who.key.clone(),
        master: ana.who.master.clone(),
    };
    let relay = origin();
    let agreed = Yes {
        bound: Some(bound),
        ..yes(&staged, "ana")
    };
    let mut shares = Shares::default();
    shares
        .share(&p.inbox(), &owner(&relay), &agreed, digest, now())
        .unwrap();
    // Renamed since, and the old name given to somebody else: the pins decide.
    let anna = Contact {
        name: "anna".into(),
        ..ana.clone()
    };
    let taken = contact("ana", "cleo", How::Linked);
    let contacts = [taken, anna.clone()];
    let mut good = shares.clone();
    good.rename(&anna, "anna");
    claim(&mut good, 0, &by("ana", "DEV1", 'a'), &contacts);
    let screen = shown(&mut good, 0, &contacts, now());
    assert_eq!(
        screen.place,
        Place {
            name: "anna".into(),
            known: true
        }
    );
    let mut wrong = shares.clone();
    claim(&mut wrong, 0, &by("cleo", "DEV1", 'a'), &contacts);
    let id = wrong.all()[0].id().to_owned();
    let look = wrong.look(&id, &contacts, now());
    let theirs = Misfit::Theirs("ana".into());
    assert_eq!(
        look,
        Look::Misfit {
            typed: "ana".into(),
            why: theirs
        }
    );

    // Another device or key since then: no new link, and nothing else changes.
    let moved = Contact {
        who: device("ana", "DEV2"),
        ..ana.clone()
    };
    let gone = Contact {
        how: How::Ended { by_owner: false },
        ..ana
    };
    for contacts in [vec![], vec![moved], vec![gone]] {
        let before = shares.clone();
        let r = shares.new_link_for(
            &p.inbox(),
            &contacts,
            &owner(&relay),
            "payments-api",
            "ana",
            now(),
        );
        assert!(matches!(r, Err(Refused::Changed)));
        assert!(shares == before);
    }
}

#[test]
fn what_changed_while_the_owner_typed_is_shown_again_and_uses_no_try() {
    let p = Disk::new("claim-moved");
    let ana = contact("ana", "ana", How::Linked);
    // Two links for one new person, both used before either is matched.
    let mut shares = with_guests(3);
    for (project, folder) in [
        ("payments-api", "/synthetic/a"),
        ("design-notes", "/synthetic/b"),
    ] {
        let staged = p.staged();
        let relay = origin();
        let agreed = Yes {
            project,
            folder,
            ..yes(&staged, "ana")
        };
        let digest = staged.snapshot.digest();
        shares
            .share(&p.inbox(), &owner(&relay), &agreed, digest, now())
            .unwrap();
    }
    for at in [0, 1] {
        claim(&mut shares, at, &by("ana", "DEV1", 'a'), &[]);
    }
    let first = shown(&mut shares, 0, &[], now());
    let second = shown(&mut shares, 1, &[], now());
    // Digits are for the claim on the screen only: a wrong one costs the other no try.
    let done = shares.enter(&p.inbox(), &first, &digits("9999"), &[], &now);
    assert_eq!(done, Entered::Wrong { left: 2 });
    let done = shares.enter(&p.inbox(), &first, &digits("0482"), &[], &now);
    assert!(matches!(done, Entered::Matched { .. }), "{done:?}");
    // Ana is a contact now, so the second goes under her: shown first, no try used.
    let contacts = [ana];
    let typed = digits("0482");
    let done = shares.enter(&p.inbox(), &second, &typed, &contacts, &|| days(0));
    let Entered::Moved(Look::Digits(now_shown)) = done else {
        panic!("{done:?}");
    };
    assert_eq!((now_shown.left, now_shown.ends), (3, second.ends));
    assert!(now_shown.place.known);
    let done = shares.enter(&p.inbox(), &now_shown, &typed, &contacts, &now);
    assert!(matches!(done, Entered::Matched { .. }), "{done:?}");

    // A third link, typed for another name, for a project she has.
    share(&mut shares, &p, &p.staged(), "ana-m").unwrap_err();
    let staged = p.staged();
    let relay = origin();
    let agreed = Yes {
        folder: "/synthetic/a",
        ..yes(&staged, "ana-m")
    };
    let digest = staged.snapshot.digest();
    shares
        .share(&p.inbox(), &owner(&relay), &agreed, digest, now())
        .unwrap();
    claim(&mut shares, 2, &by("ana", "DEV1", 'c'), &contacts);
    let id = shares.all()[2].id().to_owned();
    let look = shares.look(&id, &contacts, now());
    let why = Misfit::Has("ana".into());
    assert_eq!(
        look,
        Look::Misfit {
            typed: "ana-m".into(),
            why
        }
    );
    assert_eq!(
        shares
            .all()
            .iter()
            .filter(|s| s.used_by().is_some())
            .count(),
        2
    );

    // The contact ends: everything of hers with it, in one change.
    let ended = shares.end_contact(&contacts[0], End::Revoked);
    assert_eq!(ended, ["payments-api", "design-notes"]);
    assert_eq!(shares.all()[2].ended(), None);
    shares.tidy(&p.inbox()).unwrap();
    assert_eq!((p.copies(), shares.untold().count()), (1, 0));
}

#[test]
fn a_copy_that_was_changed_connects_nobody() {
    let p = Disk::new("claim-altered");
    let mut shares = one(&p);
    claim(&mut shares, 0, &by("ana", "DEV1", 'a'), &[]);
    let screen = shown(&mut shares, 0, &[], now());
    p.alter(&shares.all()[0].revision.clone());
    let done = shares.enter(&p.inbox(), &screen, &digits("0482"), &[], &now);
    assert_eq!(done, Entered::Altered);
    assert_eq!(shares.all()[0].ended(), Some(End::Altered));
    // One that ends while a claim waits is over for good.
    let mut shares = one(&p);
    claim(&mut shares, 0, &by("ana", "DEV1", 'a'), &[]);
    let screen = shown(&mut shares, 0, &[], now());
    shares.stop("payments-api", "ana").unwrap();
    let done = shares.enter(&p.inbox(), &screen, &digits("0482"), &[], &now);
    assert_eq!(done, Entered::Moved(Look::Nothing));
}

/// The copy can't be read at that moment: nothing is decided by it, and later all goes on.
#[test]
fn a_copy_that_can_not_be_read_now_connects_nobody_and_ends_nothing() {
    use crate::share::fs::faults::while_failing;
    let p = Disk::new("claim-unread");
    let mut shares = one(&p);
    let (revision, link) = {
        let share = &shares.all()[0];
        (
            share.revision().to_owned(),
            share.link().unwrap().id().to_owned(),
        )
    };
    let left = shares.guests_left(now()).0;
    let relay = origin();
    let before = shares.clone();
    while_failing(libc::EMFILE, || {
        let r = shares.open(&p.inbox(), "payments-api", "ana");
        assert!(matches!(r, Err(Refused::Unread)));
        let r = shares.ready(&p.inbox(), &revision, &link, false, now());
        assert!(matches!(r, Err(Refused::Unread)));
        let me = owner(&relay);
        let r = shares.new_link_for(&p.inbox(), &[], &me, "payments-api", "ana", now());
        assert!(matches!(r, Err(Refused::Unread)));
    });
    assert!(shares == before && shares.guests_left(now()).0 == left);
    let r = shares.ready(&p.inbox(), &revision, &link, false, now());
    assert!(r.is_ok());

    claim(&mut shares, 0, &by("ana", "DEV1", 'a'), &[]);
    let screen = shown(&mut shares, 0, &[], now());
    let before = shares.clone();
    let done = while_failing(libc::EIO, || {
        shares.enter(&p.inbox(), &screen, &digits("0482"), &[], &now)
    });
    assert_eq!(done, Entered::Unread);
    assert!(shares == before, "no try, and the claim waits");
    let done = shares.enter(&p.inbox(), &screen, &digits("0482"), &[], &now);
    assert!(matches!(done, Entered::Matched { .. }));
}

/// A share whose digits matched, with a question that came along.
fn matched(name: &str) -> (Disk, Shares) {
    let p = Disk::new(name);
    let mut shares = one(&p);
    let ana = by("ana", "DEV1", 'b');
    let e = request(&shares, 0, &ana, true);
    assert_eq!(shares.take(&e, &ana.who, &[], now()), Taken::Claimed);
    let screen = shown(&mut shares, 0, &[], now());
    let done = shares.enter(&p.inbox(), &screen, &digits("0482"), &[], &now);
    assert!(matches!(done, Entered::Matched { .. }), "{done:?}");
    (p, shares)
}

#[test]
fn a_room_is_made_step_by_step_across_restarts_and_only_for_its_own_attempt() {
    let (_p, shares) = matched("steps");
    let mut shares = restarted(&shares);
    let one = shares.connecting().next().unwrap();
    let (id, operation) = (
        one.id().to_owned(),
        one.setup().unwrap().operation().to_owned(),
    );
    let since = now();
    assert!(!shares.step(&id, "another", Step::InFlight { since }, now()));
    assert!(!shares.step("another", &operation, Step::InFlight { since }, now()));
    let room = "!synthetic:relay.example".to_owned();
    for step in [
        Step::InFlight { since },
        Step::Created { room: room.clone() },
        Step::Invited { room: room.clone() },
        Step::Announced { room: room.clone() },
        Step::Ready { room },
    ] {
        assert_eq!(shares.connecting().count(), 1);
        assert!(shares.step(&id, &operation, step.clone(), now()));
        shares = restarted(&shares);
        assert_eq!(shares.all()[0].setup().unwrap().step(), &step);
    }
    assert_eq!(shares.connecting().count(), 0);
}

#[test]
fn a_room_that_never_shows_itself_ends_the_link_and_not_the_share() {
    let (_p, mut shares) = matched("lost-room");
    let one = shares.connecting().next().unwrap();
    let (id, operation) = (
        one.id().to_owned(),
        one.setup().unwrap().operation().to_owned(),
    );
    assert!(shares.step(&id, &operation, Step::InFlight { since: now() }, now()));
    assert!(!shares.give_up(now() + Duration::hours(23)));
    assert!(shares.give_up(now() + Duration::hours(24)));
    let one = &shares.all()[0];
    assert!(one.any_link().is_none() && one.used_by().is_none() && one.ended().is_none());
    assert_eq!(one.lost(), Some(Lost::Room));
    assert!(!stored(&shares).contains("refund"), "the question is gone");
    // The room that appears after all is nobody's.
    let room = "!late:relay.example".to_owned();
    assert!(!shares.step(&id, &operation, Step::Created { room }, now()));
}

/// A refusal that waited is judged again when it can leave: it is for that share, that link and
/// that accepted request, and only while all three stand.
#[test]
fn a_refusal_that_waited_is_due_only_while_nothing_has_changed() {
    let (p, mut shares) = matched("late-refusal");
    let bo = by("bo", "DEV1", 'b');
    let e = request(&shares, 0, &bo, false);
    let Taken::Refuse(late) = shares.take(&e, &bo.who, &[], now()) else {
        panic!("not refused");
    };
    let others = shares.all()[0].others();
    let shares = restarted(&shares);
    let share = &shares.all()[0];
    let end = share.any_link().unwrap().until().unwrap();
    let (refusal, until) = shares.refusal(&late, now()).unwrap();
    assert!(refusal.proves(Kind::Refuse, share.any_link().unwrap()) && refusal.by() == bo);
    assert_eq!(
        (until, shares.all()[0].others()),
        (end.min(share.until()), others)
    );
    // Up to the last moment, and not at it; and with whichever of the two ends first.
    let just = Duration::nanoseconds(1);
    assert!(shares.refusal(&late, until - just).is_some());
    assert!(shares.refusal(&late, until).is_none());
    let mut short = shares.clone();
    short.shares[0].until = now() + Duration::hours(1);
    let (_, sooner) = short.refusal(&late, now()).unwrap();
    assert_eq!(sooner, now() + Duration::hours(1));
    assert!(short.refusal(&late, sooner).is_none());

    let gone = |what: &str, change: &dyn Fn(&mut Shares)| {
        let mut other = shares.clone();
        change(&mut other);
        assert!(other.refusal(&late, now()).is_none(), "{what}");
    };
    gone("stopped", &|s| s.stop("payments-api", "ana").unwrap());
    gone("ended, revoked", &|s| s.end(0, End::Revoked));
    gone("ended, another device", &|s| s.end(0, End::Changed));
    gone("the link given up", &|s| s.unlink(0, Lost::Room));
    gone("another link in its place", &|s| {
        s.unlink(0, Lost::Room);
        let relay = origin();
        let made = s.new_link_for(
            &p.inbox(),
            &[],
            &owner(&relay),
            "payments-api",
            "ana",
            now(),
        );
        made.unwrap();
        // And that one used by the same person.
        let ana = by("ana", "DEV1", 'a');
        claim(s, 0, &ana, &[]);
        let screen = shown(s, 0, &[], now());
        let done = s.enter(&p.inbox(), &screen, &digits("0482"), &[], &now);
        assert!(matches!(done, Entered::Matched { .. }));
    });
    let accept = |s: &mut Shares, who: Claimant| {
        let State::Used { by, .. } = &mut s.shares[0].state else {
            panic!("not used");
        };
        *by = who;
    };
    gone("another accepted request", &|s| {
        accept(s, by("ana", "DEV1", 'c'));
    });
    gone("the late one is the accepted one", &|s| {
        accept(s, bo.clone())
    });
    gone("another share", &|s| s.shares[0].id = "0".repeat(32));
}

#[test]
fn a_share_that_is_stopped_while_it_connects_takes_no_further_step() {
    let (_p, mut shares) = matched("stopped");
    let one = shares.connecting().next().unwrap();
    let (id, operation) = (
        one.id().to_owned(),
        one.setup().unwrap().operation().to_owned(),
    );
    shares.end(0, End::Stopped);
    assert!(!shares.step(&id, &operation, Step::InFlight { since: now() }, now()));
    assert_eq!(shares.connecting().count(), 0);
}

/// The link that somebody else may have used is replaced, and the share stays.
#[test]
fn a_new_link_takes_the_place_of_one_that_waits_for_its_digits() {
    let p = Disk::new("replaced");
    let mut shares = one(&p);
    let eve = by("eve", "DEV1", 'c');
    let old = request(&shares, 0, &eve, true);
    assert_eq!(shares.take(&old, &eve.who, &[], now()), Taken::Claimed);
    let screen = shown(&mut shares, 0, &[], now());
    let relay = origin();
    let whom = "ana";
    let made = shares.new_link_for(&p.inbox(), &[], &owner(&relay), "payments-api", whom, now());
    made.unwrap();
    assert!(shares.waiting().is_empty());
    let silence = Taken::Silence { changed: false };
    assert_eq!(shares.take(&old, &eve.who, &[], now()), silence);
    let done = shares.enter(&p.inbox(), &screen, &digits("0482"), &[], &now);
    assert_eq!(done, Entered::Moved(Look::Nothing));
}

/// The digits' time passes while the copy is read: the right digits come too late.
#[test]
fn a_time_that_passes_while_the_copy_is_read_has_passed() {
    let p = Disk::new("slow-copy");
    let mut shares = one(&p);
    let ana = by("ana", "DEV1", 'a');
    claim(&mut shares, 0, &ana, &[]);
    let screen = shown(&mut shares, 0, &[], now());
    let asked = std::cell::Cell::new(0);
    let clock = || {
        asked.set(asked.get() + 1);
        if asked.get() == 1 {
            screen.ends - Duration::seconds(1)
        } else {
            screen.ends
        }
    };
    let done = shares.enter(&p.inbox(), &screen, &digits("0482"), &[], &clock);
    assert_eq!((done, asked.get()), (Entered::Moved(Look::Late), 2));
    assert!(shares.all()[0].used_by().is_none());
}

/// Past its `until` a used link answers nobody, whatever else is shared; the room that is
/// being made goes on while the share does.
#[test]
fn a_used_link_past_its_time_answers_nobody_and_its_room_goes_on() {
    let p = Disk::new("past");
    let mut shares = one(&p);
    let ana = by("ana", "DEV1", 'a');
    let again = request(&shares, 0, &ana, true);
    claim(&mut shares, 0, &ana, &[]);
    let screen = shown(&mut shares, 0, &[], now());
    let done = shares.enter(&p.inbox(), &screen, &digits("0482"), &[], &now);
    assert!(matches!(done, Entered::Matched { .. }));
    let eve = by("eve", "DEV1", 'e');
    let other = request(&shares, 0, &eve, false);
    let end = shares.all()[0].any_link().unwrap().until().unwrap();
    let last = shares.all()[0].until();
    assert!(end < last, "the share goes on after the link");
    let before = end - Duration::seconds(1);
    assert!(shares.listening(before));
    assert_eq!(shares.knows(&again, before), Some(end));
    let took = shares.clone().take(&again, &ana.who, &[], before);
    assert!(matches!(took, Taken::Again(_)));
    // Another share, whose link is still good, changes nothing about this one.
    for more in [false, true] {
        if more {
            share(&mut shares, &p, &p.staged(), "bo").unwrap();
        }
        assert_eq!(shares.knows(&again, end), None);
        let stored = shares.bytes();
        for (e, who) in [(&again, &ana.who), (&other, &eve.who)] {
            let silence = Taken::Silence { changed: false };
            assert_eq!(shares.take(e, who, &[], end), silence);
        }
        assert_eq!(shares.bytes(), stored);
    }
    let id = shares.all()[0].id().to_owned();
    let operation = shares.all()[0].setup().unwrap().operation().to_owned();
    let to = Step::InFlight { since: now() };
    assert!(!shares.step(&id, &operation, to.clone(), last));
    assert!(shares.step(&id, &operation, to, end));
}

/// Two links of one share end the same way: the receipt for the first says nothing of the
/// second, which is still to be told.
#[test]
fn a_receipt_is_for_one_link() {
    let p = Disk::new("receipt");
    let mut shares = one(&p);
    let relay = origin();
    let mut seen = Vec::new();
    for at in [0, 2] {
        if at > 0 {
            let who = owner(&relay);
            let made = shares.new_link_for(&p.inbox(), &[], &who, "payments-api", "ana", days(at));
            made.unwrap();
        }
        let ana = by("ana", "DEV1", 'a');
        let e = request(&shares, 0, &ana, false);
        assert_eq!(shares.take(&e, &ana.who, &[], days(at)), Taken::Claimed);
        shown(&mut shares, 0, &[], days(at));
        shares.expire(days(at + 1));
        assert_eq!(shares.all()[0].lost(), Some(Lost::Late));
        shares.told(&seen);
        assert_eq!(shares.late().count(), 1, "day {at}");
        seen.push(Seen::Link(shares.all()[0].link_id().unwrap().to_owned()));
    }
    let mut shares = restarted(&shares);
    shares.told(&seen);
    assert_eq!(shares.late().count(), 0);
}

/// The first question is kept with the match, and what comes later beside it, until the share
/// ends: then no text stays.
#[test]
fn questions_wait_with_their_share_and_end_with_it() {
    use super::super::super::waiting::{Place, Took};
    let place = |index| Place {
        session: "synthetic-session",
        index,
    };
    let (p, shares) = matched("waiting");
    let mut shares = restarted(&shares);
    let id = shares.all()[0].id().to_owned();
    let first = shares.all()[0].waiting().questions().next().unwrap();
    assert_eq!(first.text(), "Can a refund be partial?");
    // Nothing comes through a room before it is this share's.
    const ROOM: &str = "!synthetic:relay.example";
    let early = shares.clone();
    assert_eq!(
        shares.take_question(&id, ROOM, Some(&first), place(0), now()),
        None
    );
    assert!(shares == early);
    let operation = shares.all()[0].setup().unwrap().operation().to_owned();
    let room = || ROOM.to_owned();
    for step in [
        Step::InFlight { since: now() },
        Step::Created { room: room() },
        Step::Invited { room: room() },
        Step::Announced { room: room() },
        Step::Ready { room: room() },
    ] {
        assert!(shares.step(&id, &operation, step, now()));
    }
    // The first one again, now through the room.
    let took = shares.take_question(&id, ROOM, Some(&first), place(0), now());
    assert_eq!(took, Some(Took::Again));
    let more = Question::ask("Can a refund be split?", now()).unwrap();
    let took = shares.take_question(&id, ROOM, Some(&more), place(1), now());
    assert_eq!(took, Some(Took::Waiting));
    assert_eq!(restarted(&shares).all()[0].waiting().unresolved(), 2);

    let before = shares.clone();
    let strange = shares.take_question("another", ROOM, Some(&more), place(2), now());
    assert!(strange.is_none() && shares == before);
    let elsewhere = shares.take_question(&id, "!other:relay.example", Some(&more), place(2), now());
    assert!(elsewhere.is_none() && shares == before);

    // Each way it can end.
    type End = fn(&mut Shares);
    let ends: [(&str, End); 3] = [
        ("stopped", |s| s.stop("payments-api", "ana").unwrap()),
        ("last day", |s| {
            let until = s.all()[0].until();
            assert!(s.expire(until));
        }),
        ("no room", |s| {
            let one = s.connecting().next().unwrap();
            let operation = one.setup().unwrap().operation().to_owned();
            let id = one.id().to_owned();
            assert!(s.step(&id, &operation, Step::InFlight { since: now() }, now()));
            assert!(s.give_up(now() + Duration::hours(24)));
        }),
    ];
    for (how, end) in ends {
        let mut over = if how == "no room" {
            early.clone()
        } else {
            shares.clone()
        };
        end(&mut over);
        assert_eq!(over.all()[0].waiting().unresolved(), 0, "{how}");
        assert!(!stored(&over).contains("refund"), "{how}");
        let took = over.take_question(&id, ROOM, Some(&more), place(3), now());
        assert_eq!(took, None, "{how}");
    }
    drop(p);
}

/// Shared again under the same name, at once or by a link for another name that turned out to be
/// the same person: what may have been sent through the old share is known under its own ID, for
/// as long as its question, and the new share has nothing of it.
#[test]
fn what_became_of_an_answer_outlives_a_new_share_of_that_name() {
    use super::super::super::answer::Says;
    use super::super::super::decided::{Became, Bound, Handing};
    let (p, mut shares) = matched("reshared");
    let old = shares.all()[0].clone();
    let question = old.waiting().questions().next().unwrap();
    let who = old.used_by().unwrap().who.clone();
    let bound = Bound {
        to: who.clone(),
        room: "!synthetic:relay.example".into(),
        revision: old.revision().into(),
        copy: "0".repeat(64),
    };
    let text = "Partly, by hand.".into();
    let waiting = shares.waiting_of(old.id()).unwrap();
    let decided = waiting.decide(question.id(), Says::Line { text }, bound, now());
    let answer = decided.unwrap();
    let handing = Handing {
        room: "!synthetic:relay.example.org".into(),
        transaction: "synthetic".into(),
        event: "1".repeat(64),
    };
    assert!(waiting.hand(&answer, handing, now()));
    shares.stop("payments-api", "ana").unwrap();

    let same_name = {
        let mut shares = shares.clone();
        share(&mut shares, &p, &p.staged(), "ana").unwrap();
        shares
    };
    let alias = {
        let mut shares = shares;
        share(&mut shares, &p, &p.staged(), "annie").unwrap();
        assert_eq!(shares.all().len(), 2);
        let contacts = [contact("ana", "ana", How::Linked)];
        let again = by("ana", "DEV1", 'c');
        let e = request(&shares, 1, &again, false);
        assert_eq!(shares.take(&e, &who, &contacts, now()), Taken::Claimed);
        let screen = shown(&mut shares, 1, &contacts, now());
        let done = shares.enter(&p.inbox(), &screen, &digits("0482"), &contacts, &now);
        assert!(matches!(done, Entered::Matched { .. }), "{done:?}");
        shares
    };
    for shares in [same_name, alias] {
        let mut shares = restarted(&shares);
        let new = shares.all()[0].clone();
        assert!(shares.all().len() == 1 && new.whom() == "ana" && new.id() != old.id());
        assert!(!new.waiting().knows_any());
        let became = |shares: &Shares| {
            let mut all = shares.questions();
            let (_, project, whom, waiting) = all.find(|(id, ..)| *id == old.id())?;
            assert_eq!((project, whom), ("payments-api", "ana"));
            let became = waiting.decided().next()?.0.became();
            Some(became)
        };
        assert_eq!(became(&shares), Some(Became::Unknown));
        assert!(!stored(&shares).contains("refund") && !stored(&shares).contains("Partly"));
        let before = shares.clone();
        assert!(!shares.found(new.id(), &answer) && shares == before);
        assert!(shares.found(old.id(), &answer) && !shares.found(old.id(), &answer));
        assert_eq!(became(&restarted(&shares)), Some(Became::Confirmed));
        let last = question.until() + Duration::days(30);
        shares.end_questions(last - Duration::nanoseconds(1));
        assert!(became(&shares).is_some());
        assert!(shares.end_questions(last) && became(&shares).is_none());
    }
}

/// Its own time ends a question, and not the share.
#[test]
fn a_question_ends_by_itself_and_its_text_goes() {
    let (_p, mut shares) = matched("question-end");
    let first = shares.all()[0].waiting().questions().next().unwrap();
    assert!(!shares.expire(first.until() - Duration::nanoseconds(1)));
    assert!(shares.expire(first.until()) && !shares.expire(first.until()));
    let one = &shares.all()[0];
    assert!(one.ended().is_none() && one.used_by().is_some());
    assert_eq!(one.waiting().counts(), (1, 0, 0));
    assert!(!stored(&shares).contains("refund"));
}

/// A room found at the 24 hours is not taken, one tick before it is. Found in time but ready only
/// after the time that belongs to a saved answer: connected, and that answer is withdrawn.
#[test]
fn a_room_in_time_and_one_too_late() {
    use crate::share::{answer::Says, decided::Became, decided::Bound};
    let (_p, mut shares) = matched("room-times");
    let one = shares.connecting().next().unwrap();
    let id = one.id().to_owned();
    let operation = one.setup().unwrap().operation().to_owned();
    let question = one.waiting().questions().next().unwrap();
    let bound = Bound {
        to: one.used_by().unwrap().who.clone(),
        room: String::new(),
        revision: one.revision().to_owned(),
        copy: one.copy_digest().to_owned(),
    };
    let room = "!synthetic:relay.example".to_owned();
    let (end, tick) = (now() + Duration::hours(24), Duration::nanoseconds(1));
    assert!(shares.step(&id, &operation, Step::InFlight { since: now() }, now()));
    let says = Says::Line {
        text: "Partly.".into(),
    };
    let waiting = shares.waiting_of(&id).unwrap();
    waiting
        .save(question.id(), says, bound, &operation, end, now())
        .unwrap();
    let shares = restarted(&shares);
    let mut late = shares.clone();
    assert!(!late.step(&id, &operation, Step::Created { room: room.clone() }, end));
    assert!(late == shares, "nothing changed");
    for (at, became) in [(end - tick, Became::Ready), (end, Became::Withdrawn)] {
        let mut shares = shares.clone();
        for step in [
            Step::Created { room: room.clone() },
            Step::Invited { room: room.clone() },
            Step::Announced { room: room.clone() },
        ] {
            assert!(shares.step(&id, &operation, step, end - tick));
        }
        let mut shares = restarted(&shares);
        assert!(shares.step(&id, &operation, Step::Ready { room: room.clone() }, at));
        let share = &shares.all()[0];
        assert_eq!(share.waiting().decided().next().unwrap().0.became(), became);
    }
}

/// Only a room that is known is left, and it is written down with the end itself. Of two who are
/// connected, only at the owner's own stop. At the end the other side's time is over too.
#[test]
fn an_end_while_connecting_writes_down_the_room_to_leave() {
    let (_p, mut shares) = matched("leaves");
    let one = shares.connecting().next().unwrap();
    let (id, operation) = (
        one.id().to_owned(),
        one.setup().unwrap().operation().to_owned(),
    );
    let who = one.used_by().unwrap().who.clone();
    let relay = one.any_link().unwrap().relay().to_owned();
    let (project, whom) = (one.project().to_owned(), one.whom().to_owned());
    let until = one.until();
    let room = || "!synthetic:relay.example".to_owned();
    let steps = [
        (Step::InFlight { since: now() }, false),
        (Step::Created { room: room() }, true),
        (Step::Invited { room: room() }, true),
        (Step::Announced { room: room() }, true),
        (Step::Ready { room: room() }, true),
    ];
    for (step, leaves) in steps {
        let ready = matches!(step, Step::Ready { .. });
        assert!(shares.step(&id, &operation, step.clone(), now()));
        let mut stopped = shares.clone();
        stopped.stop(&project, &whom).unwrap();
        let mut revoked = shares.clone();
        let contact = Contact {
            name: whom.clone(),
            relay: relay.clone(),
            who: who.clone(),
            how: How::Linked,
        };
        assert_eq!(revoked.end_contact(&contact, End::Revoked).len(), 1);
        for (ended, leaves) in [(stopped, leaves), (revoked, leaves && !ready)] {
            let mut ended = restarted(&ended);
            assert_eq!(ended.all()[0].leaves_room(), leaves, "{step:?}");
            let owed = ended.leaves().to_vec();
            assert_eq!(owed.len(), usize::from(leaves), "{step:?}");
            for leave in owed {
                assert_eq!((leave.room.clone(), leave.until), (room(), until));
                assert!(!ended.has_room(&leave.room));
                assert!(ended.left(&leave) && !ended.left(&leave));
            }
        }
        let mut expired = shares.clone();
        assert!(expired.expire(until));
        assert!(expired.leaves().is_empty() && !expired.all()[0].leaves_room());
    }
}
