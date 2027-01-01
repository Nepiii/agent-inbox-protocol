use super::*;

struct Place(PathBuf);

impl Place {
    fn new(name: &str) -> Place {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/tmp")
            .join(format!("talk-{name}-{}", std::process::id()));
        std::fs::create_dir_all(root.join("payments-api/docs/api")).unwrap();
        std::fs::create_dir_all(root.join("inbox")).unwrap();
        let place = Place(root);
        copy::sweep(&place.inbox(), &[]).unwrap();
        for (path, text) in [
            ("README.md", "Synthetic.\n"),
            ("docs/setup.md", "Synthetic setup.\n"),
            ("docs/api/refunds.md", "Synthetic refunds.\n"),
            (".env", "SYNTHETIC=1\n"),
        ] {
            std::fs::write(place.project().join(path), text).unwrap();
        }
        place
    }

    fn project(&self) -> PathBuf {
        self.0.join("payments-api")
    }

    fn inbox(&self) -> PathBuf {
        self.0.join("inbox")
    }

    fn copies(&self) -> usize {
        std::fs::read_dir(self.inbox().join(copy::SHARES)).map_or(0, |d| d.count())
    }

    fn start(&self) -> (Talk, String) {
        self.begin(false)
    }

    fn begin(&self, own_terminal: bool) -> (Talk, String) {
        let until = OffsetDateTime::from_unix_timestamp(1_900_000_000).unwrap();
        let (project, inbox) = (self.project(), self.inbox());
        let begun = match own_terminal {
            true => Talk::begin(&project, &inbox, until, &nobody(), true),
            false => Talk::start(&project, &inbox, until, &nobody()),
        };
        match begun {
            (Some(talk), Next::Ask(text)) => (talk, text),
            (_, other) => panic!("{other:?}"),
        }
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = copy::sweep(&self.inbox(), &[]);
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const WHO: &str = "Who is it for? A short name you choose, like ana. (Return = stop)  ";

/// An inbox that shares nothing and knows nobody, but for these answers.
struct Inbox(fn(&str) -> Whom, Option<&'static str>);

impl Known for Inbox {
    fn other_folder(&self, project: &str) -> Option<String> {
        let other = self
            .1
            .filter(|_| project.eq_ignore_ascii_case("payments-api"));
        other.map(str::to_owned)
    }

    fn invitations(&self) -> usize {
        1
    }

    fn from(&self) -> (String, bool) {
        ("sam".into(), true)
    }

    fn whom(&self, project: &str, name: &str) -> Whom {
        assert_eq!(project, "payments-api");
        self.0(name)
    }

    fn both(&self, _: &str, name: &str) -> bool {
        name.starts_with("both")
    }
}

fn nobody() -> Inbox {
    Inbox(|_| Whom::New, None)
}

/// The answers in order, each to a question; what the last one led to.
fn say(talk: &mut Talk, lines: &[&str]) -> Next {
    let (last, first) = lines.split_last().unwrap();
    for line in first {
        let next = talk.answer(line, &nobody());
        assert!(
            matches!(next, Next::Ask(_) | Next::Confirm(_)),
            "{line}: {next:?}"
        );
    }
    talk.answer(last, &nobody())
}

fn text(next: Next) -> String {
    let text = match next {
        Next::Ask(text) | Next::Confirm(text) | Next::Over(text) => text,
        Next::Agreed(_) => panic!("a yes"),
    };
    for line in text.lines().filter(|l| !l.contains("target/tmp")) {
        assert!(line.chars().count() <= WIDTH, "too wide: {line}");
    }
    text
}

#[test]
fn a_yes_names_the_copy_whose_list_was_shown() {
    let p = Place::new("yes");
    let (mut talk, first) = p.start();
    text(Next::Ask(first.clone()));
    assert!(first.contains("1  README and docs      3 files"), "{first}");
    assert_eq!(text(say(&mut talk, &[""])), WHO);
    let screen = text(say(&mut talk, &["ana"]));
    let until = format!("by itself on {}, or", crate::cli::local_end_at(talk.until));
    for part in [
        "README.md",
        "docs/\n    setup.md",
        "docs/api/\n    refunds.md",
        "these 3 files",
    ] {
        assert!(screen.contains(part), "{part}: {screen}");
    }
    assert!(
        screen.contains(&until) && !screen.contains(".env"),
        "{screen}"
    );
    let digest = talk.staged.as_ref().unwrap().snapshot.digest().to_owned();
    let Next::Agreed(yes) = talk.answer("y", &nobody()) else {
        panic!("no yes");
    };
    assert_eq!(
        (yes.project.as_str(), yes.whom.as_str()),
        ("payments-api", "ana")
    );
    assert!(yes.digest == digest && !yes.connected);
    // The end is the one on the screen, not one counted from the yes.
    assert_eq!(crate::share::talk::day(yes.until), "17 March");
    drop(talk);
    assert!(copy::open(&p.inbox(), &yes.revision, &yes.digest).is_ok());
}

#[test]
fn whatever_is_not_a_yes_shares_nothing_and_leaves_no_copy() {
    let p = Place::new("no");
    for last in ["n", "Y", "yes", "y y", "ana"] {
        let (mut talk, _) = p.start();
        // A slip asks again, and only then Return is the no.
        let again = say(&mut talk, &["1", "ana", last]);
        assert!(matches!(again, Next::Confirm(_)), "{last}");
        let end = text(talk.answer("", &nobody()));
        assert_eq!(
            (end.as_str(), p.copies()),
            ("Nothing was shared.", 0),
            "{last}"
        );
        // It is over: a later y finds no copy to agree to.
        assert!(!matches!(talk.answer("y", &nobody()), Next::Agreed(_)));
    }
    for lines in [&["", ""][..], &["2", ""][..]] {
        let (mut talk, _) = p.start();
        assert!(matches!(say(&mut talk, lines), Next::Over(_)));
        assert_eq!(p.copies(), 0);
    }
    // Left in the middle.
    let (mut talk, _) = p.start();
    say(&mut talk, &["", "ana"]);
    assert_eq!(p.copies(), 1);
    drop(talk);
    assert_eq!(p.copies(), 0);
}

#[test]
fn files_chosen_by_name_are_exactly_those() {
    let p = Place::new("names");
    let (mut talk, _) = p.start();
    assert!(text(say(&mut talk, &["2", "docs/setup.md"])).contains("  1 file. The next one"));
    // One wrong name does not lose the others, and says what is wrong at once.
    for (name, why) in [
        (".env", "hidden files are never shared"),
        ("docs/setpu.md", "there is no such file"),
        ("docs", "it is a folder. Name the files in it"),
    ] {
        let wrong = text(talk.answer(name, &nobody()));
        assert!(wrong.contains(&format!("{name}: {why}")), "{wrong}");
        assert!(wrong.contains("The others are kept.\n  1 file."), "{wrong}");
        assert_eq!(p.copies(), 0);
    }
    let screen = text(say(&mut talk, &["./docs/setup.md", "", "ana"]));
    assert!(
        screen.contains("setup.md") && screen.contains("this file"),
        "{screen}"
    );
    assert!(!screen.contains("README") && !screen.contains("refunds"));
    // Without a README and docs, the names are asked for at once.
    for path in ["README.md", "docs/setup.md", "docs/api/refunds.md"] {
        std::fs::remove_file(p.project().join(path)).unwrap();
    }
    std::fs::write(p.project().join("notes.txt"), "Synthetic notes.\n").unwrap();
    drop(talk);
    let (mut talk, first) = p.start();
    assert!(first.contains("There is no README"), "{first}");
    assert!(text(say(&mut talk, &["notes.txt", "", "ana"])).contains("notes.txt"));
}

#[test]
fn a_file_with_another_name_is_said_before_the_name_is_asked() {
    let p = Place::new("links");
    std::fs::hard_link(p.project().join("README.md"), p.0.join("elsewhere.md")).unwrap();
    let (mut talk, _) = p.start();
    let one = text(say(&mut talk, &["1"]));
    assert!(one.contains("copied this file") && one.contains("name for it:\n  README.md\n"));
    assert!(one.contains("include it.") && !one.contains("Who is it for"));
    // Only Return goes on; c starts again.
    assert!(!text(say(&mut talk, &["ana"])).contains("Who is it for"));
    assert!(text(say(&mut talk, &["c"])).contains("What may they ask about?"));
    std::fs::hard_link(p.project().join("docs/setup.md"), p.0.join("too.md")).unwrap();
    assert!(text(say(&mut talk, &["2"])).contains("one on each line"));
    let two = text(say(&mut talk, &["README.md", "docs/setup.md", ""]));
    assert!(
        two.contains("copied these files") && two.contains("name for:\n"),
        "{two}"
    );
    assert!(two.contains("  README.md\n  docs/setup.md\n") && two.contains("include them."));
    assert_eq!(text(say(&mut talk, &[""])), WHO);
}

#[test]
fn a_name_decides_whether_it_goes_on() {
    let p = Place::new("whom");
    let who = Inbox(
        |name| match name {
            "linked" | "both" => Whom::Linked { sharing: true },
            "again" => Whom::Linked { sharing: false },
            "both-shared" => Whom::Shared(OffsetDateTime::UNIX_EPOCH),
            "ended" => Whom::Ended { by_owner: true },
            "moved" => Whom::Ended { by_owner: false },
            "coded" => Whom::Coded,
            "shared" => Whom::Shared(OffsetDateTime::UNIX_EPOCH),
            _ => Whom::New,
        },
        None,
    );
    let (mut talk, _) = p.start();
    say(&mut talk, &["1"]);
    let again = text(talk.answer("Ana", &who));
    assert!(again.starts_with("A name starts with") && again.ends_with(WHO));
    let screen = text(talk.answer("linked", &who));
    assert!(screen.contains("linked is already connected."), "{screen}");
    assert!(matches!(
        talk.answer("y", &who),
        Next::Agreed(Agreed {
            connected: true,
            ..
        })
    ));
    // What the screen before the yes says of the two, and the line that ends the share.
    for (name, adds, stop) in [
        (
            "linked",
            "adds payments-api beside what you share now.\n",
            "stop payments-api linked\n",
        ),
        (
            "again",
            "again is already connected. This adds payments-api.\n",
            "stop payments-api again\n",
        ),
        (
            "both",
            "adds payments-api beside what you share now.\n",
            "stop payments-api with both\n",
        ),
    ] {
        let (mut talk, _) = p.start();
        say(&mut talk, &["1"]);
        let screen = text(talk.answer(name, &who));
        assert!(screen.contains(adds) && screen.contains(stop), "{screen}");
        talk.answer("", &who);
    }
    // A name that is still taken: free it, but not after a changed device or key.
    let (mut talk, _) = p.start();
    say(&mut talk, &["1"]);
    let taken = text(talk.answer("ended", &who));
    assert!(
        taken.contains("Type another name, or free it first:  retire ended\n"),
        "{taken}"
    );
    let taken = text(talk.answer("moved", &who));
    assert!(taken.contains("still taken.\nType another name.\n") && !taken.contains("retire"));
    talk.answer("", &who);
    let kept = p.copies();
    for (name, words) in [
        (
            "both-shared",
            "To end it:        stop payments-api with both-shared\n",
        ),
        ("coded", "No share was created."),
        ("shared", "stop payments-api shared"),
    ] {
        let (mut talk, _) = p.start();
        say(&mut talk, &["1"]);
        assert!(text(talk.answer(name, &who)).contains(words));
        assert_eq!(p.copies(), kept);
    }
}

#[test]
fn a_long_list_is_shown_whole_before_the_question() {
    let p = Place::new("long");
    for i in 0..200 {
        let name = format!("docs/a-rather-long-synthetic-name-for-one-file-{i:03}.md");
        std::fs::write(p.project().join(name), "x\n").unwrap();
    }
    let (mut talk, _) = p.start();
    let mut screen = text(say(&mut talk, &["1", "ana"]));
    let mut pages = 1;
    while screen.ends_with("[Return = more] ") {
        // A y on the way is no answer to the question at the end.
        screen.push_str(&text(talk.answer("y", &nobody())));
        pages += 1;
    }
    assert!(pages > 2 && screen.contains("Share it?"));
    for i in 0..200 {
        assert!(screen.contains(&format!("one-file-{i:03}.md")), "{i}");
    }
}

#[test]
fn a_folder_name_becomes_one_word() {
    for (folder, name) in [
        ("payments-api", Some("payments-api")),
        ("My  Project (2)", Some("My-Project-2")),
        ("notes_1.0", Some("notes_1-0")),
        ("...", None),
        ("(!)", None),
        ("проект", None),
        ("a\u{202e}b", Some("a-b")),
    ] {
        assert_eq!(project_name(folder).as_deref(), name, "{folder}");
    }
}

/// The project and the folder a screen begins with, on one line or on two.
fn first_line(screen: &str) -> (String, String) {
    let (project, rest) = screen
        .strip_prefix("Share ")
        .unwrap()
        .split_once(' ')
        .unwrap();
    let from = rest.trim_start().strip_prefix("from").unwrap().trim_start();
    let project = project.trim_end_matches(',');
    (project.into(), from.lines().next().unwrap().into())
}

#[test]
fn the_title_is_on_one_line_up_to_the_width() {
    let long = |n: usize| format!("/{}", "a".repeat(n - "Share notes      from /".len()));
    let one = title("notes", &long(WIDTH));
    assert_eq!(one, format!("Share notes      from {}\n", long(WIDTH)));
    assert_eq!(one.lines().next().unwrap().len(), 80);
    let two = title("notes", &long(WIDTH + 1));
    assert_eq!(two, format!("Share notes, from\n  {}\n", long(WIDTH + 1)));
    assert_eq!(first_line(&one), ("notes".into(), long(WIDTH)));
    assert_eq!(first_line(&two), ("notes".into(), long(WIDTH + 1)));
}

#[test]
fn the_name_is_asked_only_when_the_folder_s_does_not_do() {
    let p = Place::new("name");
    let until = OffsetDateTime::UNIX_EPOCH;
    let begin = |folder: &str, inbox: &Inbox| {
        std::fs::create_dir_all(p.0.join(folder)).unwrap();
        std::fs::write(p.0.join(folder).join("README.md"), "Synthetic.\n").unwrap();
        let (talk, next) = Talk::start(&p.0.join(folder), &p.inbox(), until, inbox);
        (talk.unwrap(), text(next))
    };
    // The title is on one line or on two, by how long the folder's path is on this machine.
    let titled = |project: &str, folder: &str| {
        let from = p.0.join(folder).to_str().unwrap().to_owned();
        (project.to_owned(), from)
    };
    let (mut talk, first) = begin("My Project", &nobody());
    assert!(
        first.contains("will see this name:  My-Project\n"),
        "{first}"
    );
    assert!(text(talk.answer("two words", &nobody())).starts_with("Use letters a-z"));
    // After a refused name, Return no longer stands for the first suggestion.
    assert!(matches!(talk.answer("", &nobody()), Next::Over(_)));
    let (mut talk, _) = begin("My Project", &nobody());
    assert_eq!(
        first_line(&text(talk.answer("", &nobody()))),
        titled("My-Project", "My Project")
    );
    let (mut talk, first) = begin("(!)", &nobody());
    assert!(
        first.starts_with("This project needs a short name"),
        "{first}"
    );
    assert_eq!(
        first_line(&text(talk.answer("notes", &nobody()))),
        titled("notes", "(!)")
    );
    // Another folder has the name: nothing is copied before there is a name of its own.
    drop(talk);
    let kept = p.copies();
    let taken = Inbox(|_| Whom::New, Some("/synthetic/old/payments-api"));
    let (mut talk, first) = begin("payments-api", &taken);
    assert!(first.contains("another folder as payments-api:\n  /synthetic/old/payments-api\n"));
    assert_eq!(p.copies(), kept);
    assert!(text(talk.answer("Payments-API", &taken)).contains("another folder"));
    assert_eq!(
        first_line(&text(talk.answer("payments-new", &taken))),
        titled("payments-new", "payments-api")
    );
}

#[test]
fn a_new_person_needs_an_invitation_and_the_owner_a_name() {
    struct First(usize);
    impl Known for First {
        fn other_folder(&self, _: &str) -> Option<String> {
            None
        }
        fn whom(&self, _: &str, name: &str) -> Whom {
            match name {
                "linked" => Whom::Linked { sharing: true },
                _ => Whom::New,
            }
        }
        fn both(&self, _: &str, _: &str) -> bool {
            false
        }
        fn invitations(&self) -> usize {
            self.0
        }
        fn from(&self) -> (String, bool) {
            ("k3v9x2".into(), false)
        }
    }
    let p = Place::new("first");
    let (mut talk, _) = p.start();
    say(&mut talk, &["1"]);
    let over = text(talk.answer("ana", &First(0)));
    assert!(
        over.contains("ana needs an invitation to your relay"),
        "{over}"
    );
    assert_eq!(p.copies(), 0);
    // Somebody connected needs none.
    let (mut talk, _) = p.start();
    say(&mut talk, &["1"]);
    assert!(text(talk.answer("linked", &First(0))).contains("[Return = k3v9x2]"));
    let (mut talk, _) = p.start();
    say(&mut talk, &["1"]);
    text(talk.answer("ana", &First(1)));
    assert!(text(talk.answer(&"x".repeat(65), &First(1))).contains("up to 64 ordinary"));
    assert!(text(talk.answer("Sam\u{202e}R", &First(1))).contains("ordinary"));
    let screen = text(talk.answer("Sam R", &First(1)));
    assert!(
        screen.contains("ana will see: payments-api, shared by Sam R"),
        "{screen}"
    );
    assert!(screen.contains("stop payments-api ana"), "{screen}");
    assert!(matches!(talk.answer("y", &First(1)), Next::Agreed(a) if a.from == "Sam R"));
}

/// The agreed lines for what choice 1 does not take, word for word.
#[test]
fn the_files_beside_the_docs_are_told_on_the_first_screen() {
    let said = |count: usize, names: &[&str]| {
        let names = names.iter().map(|n| n.to_string()).collect();
        outside(&copy::Beside { count, names })
    };
    const HOW: &str = "To choose files by name, use 2. Name every file you want,\nincluding the README if you want it.\n";
    let long = format!("{}.md", "n".repeat(60));
    assert_eq!(said(0, &[]), "");
    for (count, names, what) in [
        (1, &["seeds.md"][..], "seeds.md"),
        (3, &["a.md", "b c.md", "d.md"], "a.md, b c.md, d.md"),
        (4, &["a.md", "b.md", "d.md"], "4 files, like a.md"),
        (14, &["seeds.md"], "14 files, like seeds.md"),
        // One of them is not clear in a list, or too long for the line.
        (2, &["seeds.md"], "2 files"),
        (1, &[], "1 file"),
        (5, &[], "5 files"),
        (2, &["a.md", &long], "2 files"),
        (4, &[&long], "4 files"),
    ] {
        let line = format!("Outside choice 1 in this folder: {what}.\n{HOW}");
        assert_eq!(said(count, names), line);
    }

    let p = Place::new("beside");
    let (_, before) = p.begin(true);
    assert!(!before.contains("Outside choice 1"), "{before}");
    assert_eq!(p.start().1, before);
    std::fs::write(p.project().join("seeds.md"), "Seeds.").unwrap();
    // Whoever starts it otherwise gets the text as it was, at every step.
    let (mut public, first) = p.start();
    assert_eq!(first, before);
    for answer in ["2", "README.md", "", "ana"] {
        let next = format!("{:?}", public.answer(answer, &nobody()));
        assert!(
            !next.contains("seeds") && !next.contains("Outside"),
            "{next}"
        );
    }
    let (mut talk, first) = p.begin(true);
    let line = "choose files by name\nOutside choice 1 in this folder: seeds.md.\nTo choose";
    assert!(first.contains(line), "{first}");
    // Nothing else of what is asked and shown knows of it.
    let list = text(say(&mut talk, &["", "ana"]));
    assert!(
        list.contains("these 3 files") && !list.contains("seeds"),
        "{list}"
    );
}
