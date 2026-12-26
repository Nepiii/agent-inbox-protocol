use std::path::PathBuf;

use super::super::choose::Choice;
use super::super::copy::{stage, Staged, SHARES};
use super::*;

pub(super) struct Place(PathBuf);

impl Place {
    pub(super) fn new(name: &str) -> Place {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/tmp")
            .join(format!("record-{name}-{}", std::process::id()));
        std::fs::create_dir_all(root.join("project")).unwrap();
        std::fs::create_dir_all(root.join("inbox")).unwrap();
        std::fs::write(root.join("project/README.md"), "Synthetic text.\n").unwrap();
        let place = Place(root);
        copy::sweep(&place.inbox(), &[]).unwrap();
        place
    }

    pub(super) fn inbox(&self) -> PathBuf {
        self.0.join("inbox")
    }

    pub(super) fn staged(&self) -> Staged {
        stage(
            &self.0.join("project"),
            &Choice::ReadmeAndDocs,
            &self.inbox(),
        )
        .unwrap()
    }

    pub(super) fn copies(&self) -> usize {
        std::fs::read_dir(self.inbox().join(SHARES))
            .unwrap()
            .count()
    }

    pub(super) fn alter(&self, revision: &str) {
        use std::os::unix::fs::PermissionsExt;
        let file = self
            .inbox()
            .join(SHARES)
            .join(revision)
            .join("files/README.md");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::write(&file, "Another text....\n").unwrap();
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = copy::sweep(&self.inbox(), &[]);
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(super) fn now() -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp(1_900_000_000).unwrap()
}

pub(super) fn days(n: i64) -> OffsetDateTime {
    now() + Duration::days(n)
}

pub(super) fn origin() -> Origin {
    Origin::parse("https://relay.example.org").unwrap()
}

pub(super) const KEY: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
pub(super) const MASTER: &str = "IIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIII";

pub(super) fn owner(relay: &Origin) -> Owner<'_> {
    Owner {
        relay,
        user: "@sam:relay.example.org",
        device: "SYNTHETICDEV",
        key: KEY,
        master: MASTER,
        from: "sam",
        development: false,
    }
}

pub(super) fn yes<'a>(staged: &'a Staged, whom: &'a str) -> Yes<'a> {
    Yes {
        project: "payments-api",
        folder: "/synthetic/payments-api",
        whom,
        bound: None,
        revision: &staged.revision,
        digest: staged.snapshot.digest(),
        until: days(30),
    }
}

pub(super) fn with_guests(n: usize) -> Shares {
    let names: Vec<String> = (0..n).map(|i| format!("synthetic-{i}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut shares = Shares::default();
    assert_eq!(shares.add_guests(&names, days(30), now()).unwrap(), n);
    shares
}

pub(super) fn share(
    shares: &mut Shares,
    p: &Place,
    staged: &Staged,
    whom: &str,
) -> Result<(), Refused> {
    let relay = origin();
    let digest = staged.snapshot.digest();
    let done = shares.share(
        &p.inbox(),
        &owner(&relay),
        &yes(staged, whom),
        digest,
        now(),
    );
    done.map(|_| ())
}

#[test]
fn a_yes_shares_exactly_that_copy_and_uses_one_invitation() {
    let p = Place::new("yes");
    let staged = p.staged();
    let mut shares = with_guests(2);
    share(&mut shares, &p, &staged, "ana").unwrap();
    assert_eq!(shares.guests_left(now()), (1, Some(days(30)), true));
    let one = &shares.all()[0];
    let link = one.link().unwrap();
    assert_eq!(
        (one.project(), one.whom(), one.until()),
        ("payments-api", "ana", days(30))
    );
    assert_eq!(
        (link.project(), link.from(), link.until()),
        ("payments-api", "sam", Some(days(7)))
    );
    assert_eq!(Link::read(&link.text(), false).as_ref(), Ok(link));
    // It survives being stored, and is printed nowhere.
    let bytes = shares.bytes();
    assert!(Shares::read(Some(&bytes)).unwrap() == shares);
    assert!(!format!("{shares:?}").contains(link.secret()));
    // The copy is kept, and is what the yes named.
    shares.tidy(&p.inbox()).unwrap();
    let open = shares.open(&p.inbox(), "payments-api", "ana").unwrap();
    assert_eq!(open.digest(), staged.snapshot.digest());
    // The same again is refused; for somebody else it is a share of its own.
    assert!(matches!(
        share(&mut shares, &p, &staged, "ana"),
        Err(Refused::Already)
    ));
    let other = p.staged();
    share(&mut shares, &p, &other, "bo").unwrap();
    assert_eq!(shares.guests_left(now()), (0, None, true));
}

#[test]
fn a_refusal_changes_nothing() {
    let p = Place::new("refused");
    let relay = origin();
    let (first, second) = (p.staged(), {
        std::fs::write(p.0.join("project/README.md"), "Newer text.\n").unwrap();
        p.staged()
    });
    let mut shares = with_guests(1);
    let before = shares.clone();
    // A yes to a screen that is no longer the one shown.
    let old = yes(&first, "ana");
    let r = shares.share(
        &p.inbox(),
        &owner(&relay),
        &old,
        second.snapshot.digest(),
        now(),
    );
    assert!(matches!(r, Err(Refused::OtherCopy)));
    // The right digest with another copy's folder.
    let mixed = Yes {
        revision: &first.revision,
        ..yes(&second, "ana")
    };
    let r = shares.share(
        &p.inbox(),
        &owner(&relay),
        &mixed,
        second.snapshot.digest(),
        now(),
    );
    assert!(matches!(r, Err(Refused::Altered)));
    // The copy altered between the screen and the yes.
    p.alter(&second.revision);
    assert!(matches!(
        share(&mut shares, &p, &second, "ana"),
        Err(Refused::Altered)
    ));
    // A name the link cannot carry.
    let long = "x".repeat(65);
    let bad = Yes {
        project: &long,
        ..yes(&first, "ana")
    };
    let r = shares.share(
        &p.inbox(),
        &owner(&relay),
        &bad,
        first.snapshot.digest(),
        now(),
    );
    assert!(matches!(r, Err(Refused::Link(_))), "{:?}", r.err());
    // A person's name follows the rule for contacts, so `Ana` is no second `ana`.
    for bad in ["Ana", "", "an a", "pairing-1"] {
        assert!(matches!(
            share(&mut shares, &p, &first, bad),
            Err(Refused::Form)
        ));
    }
    assert!(shares == before);
    // No invitation, or only one that is over.
    let mut none = Shares::default();
    assert!(matches!(
        share(&mut none, &p, &first, "ana"),
        Err(Refused::NoInvitation)
    ));
    let old = none.add_guests(&["synthetic-old"], days(0), now());
    assert!(matches!(old, Err(Refused::Expired)));
    none.add_guests(&["synthetic-old"], days(0), days(-1))
        .unwrap();
    assert_eq!(none.guests_left(now()).0, 0);
    assert!(matches!(
        share(&mut none, &p, &first, "ana"),
        Err(Refused::NoInvitation)
    ));
    for bad in ["", "a b", "a/b", long.as_str()] {
        assert!(matches!(
            shares.add_guests(&["good", bad], days(1), now()),
            Err(Refused::Form)
        ));
    }
    assert!(shares == before);
}

#[test]
fn a_name_is_one_folder_s_and_capital_letters_make_no_difference() {
    let p = Place::new("folders");
    let relay = origin();
    let staged = p.staged();
    let digest = staged.snapshot.digest();
    let mut shares = with_guests(3);
    share(&mut shares, &p, &staged, "ana").unwrap();
    let mut try_as = |project, folder, whom| {
        let yes = Yes {
            project,
            folder,
            ..yes(&staged, whom)
        };
        let r = shares.share(&p.inbox(), &owner(&relay), &yes, digest, now());
        r.map(|_| ())
    };
    let here = "/synthetic/payments-api";
    let r = try_as("Payments-API", here, "ana");
    assert!(matches!(r, Err(Refused::Already)));
    let r = try_as("Payments-API", "/synthetic/old/payments-api", "bo");
    assert!(matches!(r, Err(Refused::OtherFolder)));
    try_as("payments-api", here, "bo").unwrap();
    shares.stop("PAYMENTS-API", "ana").unwrap();
    shares.stop("payments-api", "bo").unwrap();
    // The name is free again when nothing is shared under it.
    assert!(shares.other_folder("payments-api", "/elsewhere").is_none());
}

#[test]
fn a_new_link_replaces_the_old_one() {
    let p = Place::new("new-link");
    let relay = origin();
    let staged = p.staged();
    let mut shares = with_guests(1);
    // The one that ends first is used first, and the link ends with it.
    shares
        .add_guests(&["synthetic-short"], days(2), now())
        .unwrap();
    share(&mut shares, &p, &staged, "ana").unwrap();
    let old = shares.all()[0].link().unwrap().clone();
    assert_eq!(
        (old.invite(), old.until()),
        (Some("synthetic-short"), Some(days(2)))
    );
    // An invitation that is in a link is not taken in again.
    assert_eq!(
        shares
            .add_guests(&["synthetic-short"], days(2), now())
            .unwrap(),
        0
    );
    // Not even after its share has ended; and what is kept of it is not the invitation.
    let mut over = shares.clone();
    over.stop("payments-api", "ana").unwrap();
    assert_eq!(
        over.add_guests(&["synthetic-short"], days(2), now())
            .unwrap(),
        0
    );
    assert!(!String::from_utf8(over.bytes())
        .unwrap()
        .contains("synthetic-short"));
    // Two different ends: the first is said, and that they differ.
    over.add_guests(&["synthetic-later"], days(40), now())
        .unwrap();
    assert_eq!(over.guests_left(now()), (2, Some(days(30)), false));
    // Three days before the share's end, the link cannot outlive it.
    let new = shares
        .new_link_for(
            &p.inbox(),
            &[],
            &owner(&relay),
            "payments-api",
            "ana",
            days(27),
        )
        .unwrap();
    let new = new.link().unwrap().clone();
    assert_eq!(new.until(), Some(days(30)));
    assert!(new.id() != old.id() && new.secret() != old.secret());
    assert_eq!(shares.all().len(), 1);
    let text = String::from_utf8(shares.bytes()).unwrap();
    assert!(!text.contains(old.secret()) && !text.contains(old.invite().unwrap()));
    let r = shares.new_link_for(
        &p.inbox(),
        &[],
        &owner(&relay),
        "payments-api",
        "ana",
        days(27),
    );
    assert!(matches!(r, Err(Refused::NoInvitation)));
    assert_eq!(shares.all()[0].link(), Some(&new));
    let r = shares.new_link_for(&p.inbox(), &[], &owner(&relay), "payments-api", "bo", now());
    assert!(matches!(r, Err(Refused::NoShare)));
}

#[test]
fn an_ended_share_keeps_neither_its_secret_nor_its_copy() {
    let p = Place::new("ended");
    let mut shares = with_guests(4);
    for whom in ["stopped", "over", "altered"] {
        share(&mut shares, &p, &p.staged(), whom).unwrap();
    }
    // A copy that no share names: a stop between the copy and the commit.
    p.staged();
    assert_eq!(p.copies(), 4);
    shares.tidy(&p.inbox()).unwrap();
    assert_eq!(p.copies(), 3);

    shares.stop("payments-api", "stopped").unwrap();
    assert!(matches!(
        shares.stop("payments-api", "stopped"),
        Err(Refused::NoShare)
    ));
    assert_eq!(shares.untold().count(), 0);
    shares.tidy(&p.inbox()).unwrap();
    assert_eq!(p.copies(), 2);

    // The altered copy gives nothing, ends the share, and stays until the owner knows.
    p.alter(&shares.all()[2].revision.clone());
    let r = shares.open(&p.inbox(), "payments-api", "altered");
    assert!(matches!(r, Err(Refused::Altered)));
    let r = shares.open(&p.inbox(), "payments-api", "altered");
    assert!(matches!(r, Err(Refused::NoShare)));

    // Its unused link is over before, and with it nothing else.
    assert!(shares.expire(days(30) - Duration::seconds(1)));
    let over = |s: &&Share| s.whom() == "over" && s.ended().is_none();
    let over = shares.all().iter().find(over).unwrap();
    assert_eq!(over.lost(), Some(Lost::Unused));
    assert_eq!(shares.untold().count(), 1);
    assert!(shares.expire(days(30)) && !shares.expire(days(30)));
    let untold: Vec<_> = shares.untold().map(|s| (s.whom(), s.ended())).collect();
    assert_eq!(
        untold,
        [
            ("over", Some(End::Expired)),
            ("altered", Some(End::Altered))
        ]
    );
    shares.tidy(&p.inbox()).unwrap();
    assert_eq!(p.copies(), 1);
    // Only the ones that were shown count as told: the altered copy of the other stays.
    let shown = |shares: &Shares, whom: &str| {
        let of = shares.all().iter().find(|s| s.whom() == whom);
        let of = of.unwrap();
        vec![Seen::End(of.revision().to_owned(), of.ended().unwrap())]
    };
    let over = shown(&shares, "over");
    shares.told(&over);
    shares.tidy(&p.inbox()).unwrap();
    let untold: Vec<_> = shares.untold().map(Share::whom).collect();
    assert_eq!((p.copies(), untold), (1, vec!["altered"]));
    let altered = shown(&shares, "altered");
    shares.told(&altered);
    shares.tidy(&p.inbox()).unwrap();
    assert_eq!((p.copies(), shares.untold().count()), (0, 0));
    assert!(shares.all().iter().all(|s| s.link().is_none()));
    assert!(!String::from_utf8(shares.bytes())
        .unwrap()
        .contains("secret"));
    // The same project can be shared with that person again.
    share(&mut shares, &p, &p.staged(), "stopped").unwrap();
    assert_eq!(shares.all().len(), 3);
}

#[test]
fn a_record_from_another_version_is_not_taken_for_an_empty_one() {
    assert!(Shares::read(None).unwrap() == Shares::default());
    for other in [
        "",
        "{}",
        r#"{"v":2,"from":null,"guests":[],"given":[],"shares":[]}"#,
        r#"{"v":1,"from":null,"guests":[],"given":[],"shares":[],"more":1}"#,
    ] {
        assert!(Shares::read(Some(other.as_bytes())).is_err(), "{other}");
    }
    let names: Vec<String> = (0..=MOST).map(|i| format!("g{i}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut shares = Shares::default();
    assert!(matches!(
        shares.add_guests(&names, days(1), now()),
        Err(Refused::TooMany)
    ));
    assert_eq!(shares.guests_left(now()).0, 0);
}

#[test]
fn a_connected_contact_gets_a_link_without_an_invitation() {
    let p = Place::new("connected");
    let relay = origin();
    let staged = p.staged();
    let digest = staged.snapshot.digest();
    let bound = Bound {
        relay: "https://relay.example.org".into(),
        user: "@synthetic:relay.example.org".into(),
        device: "SYNTHETICANA".into(),
        key: KEY.into(),
        master: MASTER.into(),
    };
    let contacts = [Contact {
        name: "ana".into(),
        relay: bound.relay.clone(),
        who: bound.device(),
        how: How::Linked,
    }];
    let connected = Yes {
        bound: Some(bound.clone()),
        ..yes(&staged, "ana")
    };
    // None is needed, and one that is there is not used.
    for (mut shares, left) in [(Shares::default(), 0), (with_guests(1), 1)] {
        let made = shares
            .share(&p.inbox(), &owner(&relay), &connected, digest, now())
            .unwrap();
        let link = made.link().unwrap().clone();
        assert_eq!((link.invite(), link.until()), (None, Some(days(7))));
        let new = shares
            .new_link_for(
                &p.inbox(),
                &contacts,
                &owner(&relay),
                "payments-api",
                "ana",
                now(),
            )
            .unwrap();
        assert!(new.link().unwrap().invite().is_none() && new.link() != Some(&link));
        // Whom it is for outlives being stored; a share for a new person says so.
        let mut stored = Shares::read(Some(&shares.bytes())).unwrap();
        assert!(stored.all()[0].bound() == Some(&bound));
        stored
            .add_guests(&["synthetic-bo"], days(9), now())
            .unwrap();
        share(&mut stored, &p, &staged, "bo").unwrap();
        assert!(stored.all()[1].bound().is_none());
        assert_eq!(shares.guests_left(now()).0, left);
    }
}

#[test]
fn expired_invitations_take_no_place_and_no_end_is_moved() {
    let names: Vec<String> = (0..2 * MOST).map(|i| format!("synthetic-{i}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let (old, new) = names.split_at(MOST);
    let mut shares = Shares::default();
    assert_eq!(shares.add_guests(old, days(1), now()).unwrap(), MOST);
    // Full of ones that can be used: one more is too many, and nothing changes.
    let before = shares.clone();
    let r = shares.add_guests(&new[..1], days(9), now());
    assert!(matches!(r, Err(Refused::TooMany)) && shares == before);
    // A block that was read in time and is committed at its end adds nothing.
    let r = shares.add_guests(new, days(1), days(1));
    assert!(matches!(r, Err(Refused::Expired)) && shares == before);
    // Full of expired ones: a whole new block fits, and counts as new.
    assert_eq!(shares.add_guests(new, days(9), days(1)).unwrap(), MOST);
    assert_eq!(shares.guests_left(days(1)), (MOST, Some(days(9)), true));

    // Partly known: only the others are new, and the known keep their end.
    let mut shares = Shares::default();
    shares.add_guests(&old[..3], days(2), now()).unwrap();
    assert_eq!(shares.add_guests(&old[1..5], days(8), now()).unwrap(), 2);
    assert_eq!(shares.guests_left(now()), (5, Some(days(2)), false));
    assert_eq!(shares.guests_left(days(3)), (2, Some(days(8)), true));
}

#[test]
fn a_share_ends_when_the_screen_said_however_long_the_yes_took() {
    let p = Place::new("shown-end");
    let relay = origin();
    let mut shares = with_guests(1);
    let staged = p.staged();
    // The screen said thirty days; the yes comes after midnight, or days later.
    let shown = yes(&staged, "ana");
    let commit = |shares: &mut Shares, at| {
        let digest = staged.snapshot.digest();
        let done = shares.share(&p.inbox(), &owner(&relay), &shown, digest, at);
        done.map(Share::until)
    };
    for late in [Duration::hours(23), Duration::days(12)] {
        let mut one = shares.clone();
        assert_eq!(commit(&mut one, now() + late).unwrap(), days(30));
    }
    // That end has passed: nothing is shared, and no invitation is used.
    let before = shares.clone();
    let done = commit(&mut shares, days(30));
    assert!(matches!(done, Err(Refused::Passed)));
    // Nor longer than thirty days from the yes.
    let done = commit(&mut shares, days(-1));
    assert!(matches!(done, Err(Refused::Form)));
    assert!(shares == before);
}

#[test]
fn a_changed_copy_gets_no_new_link_and_costs_no_invitation() {
    let p = Place::new("reissue");
    let relay = origin();
    let mut shares = with_guests(3);
    share(&mut shares, &p, &p.staged(), "ana").unwrap();
    share(&mut shares, &p, &p.staged(), "bo").unwrap();
    p.alter(shares.all()[0].revision());
    let left = shares.guests_left(now());
    let new = |shares: &mut Shares, whom| {
        let new = shares.new_link_for(&p.inbox(), &[], &owner(&relay), "payments-api", whom, now());
        new.map(|_| ())
    };
    assert!(matches!(new(&mut shares, "ana"), Err(Refused::Altered)));
    let one = &shares.all()[0];
    assert_eq!((one.ended(), one.link()), (Some(End::Altered), None));
    assert_eq!(shares.guests_left(now()), left);
    // For good, also after a restart; and the other share goes on.
    let mut shares = Shares::read(Some(&shares.bytes())).unwrap();
    assert!(matches!(new(&mut shares, "ana"), Err(Refused::NoShare)));
    assert_eq!(shares.untold().count(), 1);
    new(&mut shares, "bo").unwrap();
}

#[test]
fn a_link_is_shown_only_while_it_can_be_used() {
    let p = Place::new("ready");
    let relay = origin();
    let mut shares = with_guests(2);
    share(&mut shares, &p, &p.staged(), "ana").unwrap();
    let revision = shares.all()[0].revision().to_owned();
    let id = shares.all()[0].link().unwrap().id().to_owned();
    let ready = |shares: &mut Shares, id: &str, changed, at| {
        shares.ready(&p.inbox(), &revision, id, changed, at)
    };
    ready(&mut shares, &id, false, now()).unwrap();
    let last = days(7) - Duration::seconds(1);
    ready(&mut shares, &id, false, last).unwrap();
    // The link's last day passed while the question was open.
    let r = ready(&mut shares, &id, false, days(7));
    assert!(matches!(r, Err(Refused::Over)));
    // Another link took its place; or the share was stopped.
    let mut other = shares.clone();
    other
        .new_link_for(
            &p.inbox(),
            &[],
            &owner(&relay),
            "payments-api",
            "ana",
            now(),
        )
        .unwrap();
    let r = ready(&mut other, &id, false, now());
    assert!(matches!(r, Err(Refused::Over)));
    let mut other = shares.clone();
    other.stop("payments-api", "ana").unwrap();
    let r = ready(&mut other, &id, false, now());
    assert!(matches!(r, Err(Refused::Over)));
    // A reader found the copy changed: that ends it, even if it reads well again.
    let mut other = shares.clone();
    for changed in [true, false] {
        let r = ready(&mut other, &id, changed, now());
        assert!(matches!(r, Err(Refused::Altered)));
        assert_eq!(other.all()[0].ended(), Some(End::Altered));
    }
    p.alter(&revision);
    let r = ready(&mut shares, &id, false, now());
    assert!(matches!(r, Err(Refused::Altered)));
    assert_eq!(shares.untold().count(), 1);
}

#[test]
fn a_link_that_would_be_too_long_is_refused_and_costs_no_invitation() {
    let p = Place::new("too-long");
    let long = [
        "r".repeat(63),
        "e".repeat(63),
        "l".repeat(63),
        "a".repeat(40),
    ]
    .join(".");
    let relay = Origin::parse(&format!("https://{long}:8448")).unwrap();
    let user = format!("@s:{long}:8448");
    let (device, name) = ("D".repeat(64), "\u{e9}".repeat(64));
    let long = Owner {
        user: &user,
        device: &device,
        from: &name,
        ..owner(&relay)
    };
    // Each part is one the forms allow; together they are more than a link may hold.
    let mut shares = Shares::default();
    let (one, two) = ("i".repeat(64), "j".repeat(64));
    shares.add_guests(&[&one], days(30), now()).unwrap();
    let project = "\u{e9}".repeat(64);
    let staged = p.staged();
    let before = shares.clone();
    let digest = staged.snapshot.digest();
    let yes = Yes {
        project: &project,
        ..yes(&staged, "ana")
    };
    let r = shares.share(&p.inbox(), &long, &yes, digest, now());
    assert!(matches!(r, Err(Refused::Link(_))), "{:?}", r.err());
    assert!(shares == before);
    // Nor for a new link: the old one stays, and so does the invitation.
    let short = owner(&relay);
    let user = format!("@s:{}", user.split_once(':').unwrap().1);
    let short = Owner {
        user: &user,
        ..short
    };
    shares
        .share(&p.inbox(), &short, &yes, digest, now())
        .unwrap();
    shares.add_guests(&[&two], days(30), now()).unwrap();
    let before = shares.clone();
    let r = shares.new_link_for(&p.inbox(), &[], &long, &project, "ana", now());
    assert!(matches!(r, Err(Refused::Link(_))), "{:?}", r.err());
    assert!(shares == before);
}
