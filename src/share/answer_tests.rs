use super::*;

const QUESTION: &str = "0123456789abcdef0123456789abcdef";
const COPIED: &str = "2026-12-27T14:32:00Z";

fn quote(path: &str, first: u32, last: u32, text: &str) -> Quote {
    Quote {
        first,
        last,
        path: path.into(),
        text: text.into(),
    }
}

fn quotes(passages: Vec<Quote>) -> Says {
    Says::Quote {
        copied: COPIED.into(),
        passages,
    }
}

fn line(text: &str) -> Says {
    Says::Line { text: text.into() }
}

#[test]
fn each_kind_is_one_text_and_reads_back_as_it_was() {
    let passage = quote(
        "docs/refunds.md",
        12,
        13,
        "A refund\tcan be partial.\r\nYes.\n",
    );
    let all = [
        (quotes(vec![passage.clone()]), "quote"),
        (line("Ask me next week."), "line"),
        (Says::NothingShared {}, "nothing-shared"),
        (Says::NoAnswer {}, "no-answer"),
    ];
    for (says, kind) in all {
        let answer = Answer::new(QUESTION, says.clone()).unwrap();
        let object = answer.object();
        assert!(object.contains(&format!("\"kind\":\"{kind}\"")), "{object}");
        let read = Answer::read(&object).unwrap();
        assert!(read == answer && *read.says() == says);
        assert_eq!(read.question(), QUESTION);
        // Another decision, with the same words, is another answer.
        assert_ne!(Answer::new(QUESTION, says).unwrap().id(), answer.id());
        assert!(!format!("{answer:?} {:?}", answer.says()).contains("refund"));
    }
    // The form itself, so that no later change of the code changes it unseen.
    let object = Answer {
        id: "f".repeat(32),
        question: QUESTION.into(),
        says: quotes(vec![passage]),
        v: 1,
    }
    .object();
    assert_eq!(
        object,
        format!(
            r#"{{"id":"{}","question":"{QUESTION}","says":{{"copied":"{COPIED}","kind":"quote","passages":[{{"first":12,"last":13,"path":"docs/refunds.md","text":"A refund\tcan be partial.\r\nYes.\n"}}]}},"v":1}}"#,
            "f".repeat(32)
        )
    );
}

#[test]
fn what_does_not_fit_is_neither_made_nor_read() {
    let long = "a".repeat(MOST_LINE + 1);
    let many = vec![quote("a.md", 1, 1, "a\n"); MOST_PASSAGES + 1];
    let much = vec![quote("a.md", 1, 1, &"a".repeat(MOST_CHARS / 2 + 1)); 2];
    let bad = [
        line(""),
        line("  "),
        line("a\nb"),
        line("a\u{2028}b"),
        line("a\u{1b}[2J"),
        line(&long),
        quotes(vec![]),
        quotes(many),
        quotes(much),
        quotes(vec![quote("../a.md", 1, 1, "a\n")]),
        quotes(vec![quote("/a.md", 1, 1, "a\n")]),
        quotes(vec![quote("a.md", 0, 0, "a\n")]),
        quotes(vec![quote("a.md", 2, 1, "a\n")]),
        // The lines it names are not as many as it holds.
        quotes(vec![quote("a.md", 1, 1, "")]),
        quotes(vec![quote("a.md", 1, 1, "a\nb\n")]),
        quotes(vec![quote("a.md", 1, 2, "a\n")]),
        quotes(vec![quote("a.md", 1, u32::MAX, "a\n")]),
        Says::Quote {
            copied: "2026-12-27".into(),
            passages: vec![quote("a.md", 1, 1, "a\n")],
        },
    ];
    for (i, says) in bad.into_iter().enumerate() {
        assert!(Answer::new(QUESTION, says.clone()).is_err(), "{i}");
        let sent = Answer {
            id: "f".repeat(32),
            question: QUESTION.into(),
            says,
            v: 1,
        };
        assert!(Answer::read(&sent.object()).is_err(), "{i}");
    }
    // A file's last line may have no line feed; a line may be as long as is allowed.
    assert!(Answer::new(QUESTION, quotes(vec![quote("a.md", 3, 4, "a\nb")])).is_ok());
    assert!(Answer::new(QUESTION, line(&"é".repeat(MOST_LINE))).is_ok());
    assert!(Answer::new("not-an-id", Says::NoAnswer {}).is_err());
}

#[test]
fn two_kinds_at_once_and_unknown_members_are_refused() {
    let id = "f".repeat(32);
    let with = |says: &str, rest: &str| {
        format!(r#"{{"id":"{id}","question":"{QUESTION}","says":{says},"v":1{rest}}}"#)
    };
    let plain = r#"{"kind":"no-answer"}"#;
    assert!(Answer::read(&with(plain, "")).is_ok());
    for bad in [
        with(plain, r#","x":1"#),
        with(r#"{"kind":"no-answer","text":"a"}"#, ""),
        with(r#"{"kind":"nothing-shared","reason":"a"}"#, ""),
        with(r#"{"kind":"line","passages":[],"text":"a"}"#, ""),
        with(
            r#"{"copied":"2026-12-27T14:32:00Z","kind":"line","text":"a"}"#,
            "",
        ),
        with(r#"{"kind":"line","kind":"no-answer","text":"a"}"#, ""),
        with(r#"{"kind":"another"}"#, ""),
        with(r#"{ "kind":"no-answer"}"#, ""),
        with(plain, "").replace("\"v\":1", "\"v\":2"),
        with(plain, "") + " ",
        String::new(),
    ] {
        assert!(Answer::read(&bad).is_err(), "{bad}");
    }
}

/// The most an answer can be, for characters of every length: it stays below its limit, or it
/// is refused when it is made, and never cut.
#[test]
fn the_largest_answer_fits_one_event_or_is_not_made() {
    for (c, fits) in [("a", true), ("😀", true), ("\"", true), ("\u{1}", false)] {
        let says = quotes(vec![quote("a.md", 1, 1, &c.repeat(MOST_CHARS))]);
        match Answer::new(QUESTION, says) {
            Ok(answer) => assert!(fits && answer.object().len() <= MOST_BYTES, "{c:?}"),
            Err(_) => assert!(!fits, "{c:?}"),
        }
    }
    // Encrypted it is in base64, beside some hundred bytes of keys and names.
    const { assert!(MOST_BYTES / 3 * 4 + 4096 < 65_536) };
}

#[test]
fn not_taken_names_the_question_and_nothing_else() {
    let not = NotTaken::new(QUESTION).unwrap();
    assert_eq!(
        not.object(),
        format!(r#"{{"question":"{QUESTION}","v":1}}"#)
    );
    assert_eq!(NotTaken::read(&not.object()).unwrap(), not);
    assert!(NotTaken::new("x").is_err());
    for bad in [
        format!(r#"{{"question":"{QUESTION}","reason":"day","v":1}}"#),
        format!(r#"{{"question":"{QUESTION}","v":2}}"#),
        format!(r#"{{"v":1,"question":"{QUESTION}"}}"#),
    ] {
        assert!(NotTaken::read(&bad).is_err(), "{bad}");
    }
}
