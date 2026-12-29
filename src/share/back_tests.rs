use super::*;

fn back(says: Says) -> Back {
    Back {
        key: Key {
            share: "s".into(),
            question: "q".into(),
        },
        answer: "a".into(),
        project: "payments-api".into(),
        whom: "ana".into(),
        question: "Can a refund be partial?".into(),
        says: Some(says),
        from: "sam".into(),
        ends: OffsetDateTime::UNIX_EPOCH + time::Duration::days(21_000),
    }
}

fn line(text: &str) -> Back {
    back(Says::Line { text: text.into() })
}

/// Whatever is left out of the list is marked, also of a single line.
#[test]
fn the_list_marks_what_it_leaves_out() {
    let long = "word ".repeat(40);
    let none = back(Says::NoAnswer {});
    let text = which(&[line("Not yet."), line(long.trim()), none]);
    let want = "3 answers wait to be sent:\n  1  to ana, about payments-api\n     ana asked:\n     \
                | Can a refund be partial?\n     Your answer:\n     | Not yet.\n     (1 more line)\n";
    assert!(text.starts_with(want), "{text}");
    assert!(text.contains("word\n     (cut; 1 more line)\n"), "{text}");
    let want = "     Your answer. If it is sent, ana sees:\n     sam sent no answer to this one.\n\
                Which one do you want to look at? [number / Return = keep all] ";
    assert!(text.ends_with(want), "{text}");
    assert!(text.lines().all(|l| l.chars().count() <= 80), "{text}");
}

#[test]
fn the_whole_answer_stands_before_the_yes() {
    let want = "Your answer to ana, about payments-api, waits to be sent.\nana asked:\n   \
                | Can a refund be partial?\nYour answer:\n   | Not yet.\n   Written by you, outside \
                the shared files.\nIf you take it back, it is deleted here, and the question waits \
                for you again.\nTake back this answer? [y = yes / Return = keep] ";
    assert_eq!(ask(&line("Not yet.")), want);
    let long = "word ".repeat(40);
    assert!(ask(&line(long.trim())).contains(&format!("   | {}\n", long.trim())));
}
