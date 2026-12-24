//! How `ask <contact> <question>` is read at `inbox> `: the one grammar shared by the
//! command parser (`cli`) and paste provenance ([`crate::editor::paste_allowed`]), so
//! that both split a line into the same words and read the same words as options.
//!
//! - A line is split into words at whitespace (any character that is
//!   [`char::is_whitespace`], so U+3000 too, exactly as [`str::split_whitespace`] does).
//! - After the contact, `--type`, `--project` and `--minutes` are options wherever they
//!   stand, before or after question words; each takes the next word as its value. A
//!   word that starts with `--` before any question word, and is not an option, is a
//!   mistake ([`Part::Unknown`]); after a question word it is question text.
//! - Every other word is question text. Consecutive question words form a run, and a run
//!   is taken from the line as it is, from its first character to its last: whatever
//!   was typed between its words (U+3000, several spaces) is kept. The whitespace before
//!   the first word and after the last is left out, as are the options, their values
//!   and the whitespace around them. Runs that an option interrupts are joined with one
//!   space.
//! - Then a pair of `"` that opens and closes the whole question is dropped, when both
//!   were typed; a `"` anywhere else, one alone, or either of the pair pasted (then
//!   both stay), is text.

/// A byte range of the line.
pub(crate) type Span = (usize, usize);

/// The options of `ask`, each followed by its value.
pub(crate) const OPTIONS: [&str; 3] = ["--type", "--project", "--minutes"];

/// The words of `line` with their byte ranges, split as [`str::split_whitespace`] splits.
pub(crate) fn words(line: &str) -> Vec<Span> {
    let mut words = Vec::new();
    let mut start = None;
    for (i, c) in line.char_indices() {
        match (c.is_whitespace(), start) {
            (false, None) => start = Some(i),
            (true, Some(s)) => {
                words.push((s, i));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        words.push((s, line.len()));
    }
    words
}

/// One word, or an option with its value, after the contact.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    /// A word of the question.
    Text(Span),
    /// One of [`OPTIONS`] and its value (`None` at the end of the line).
    Option { name: Span, value: Option<Span> },
    /// A word starting with `--` before any question word that is not an option.
    Unknown(Span),
}

/// The words after the contact (`after`, from [`words`]) as `ask` reads them, in order.
pub(crate) fn parts(line: &str, after: &[Span]) -> Vec<Part> {
    let mut parts = Vec::new();
    let mut seen_text = false;
    let mut rest = after.iter().copied();
    while let Some(word) = rest.next() {
        let text = &line[word.0..word.1];
        if OPTIONS.contains(&text) {
            parts.push(Part::Option {
                name: word,
                value: rest.next(),
            });
        } else if text.starts_with("--") && !seen_text {
            parts.push(Part::Unknown(word));
        } else {
            seen_text = true;
            parts.push(Part::Text(word));
        }
    }
    parts
}

/// The question in a line's parts: its runs and, if it was quoted, where the two
/// dropped `"` are.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Question {
    /// Each run of consecutive question words, from its first byte to its last.
    pub runs: Vec<Span>,
    /// The byte offsets of the opening and closing `"` that are dropped (both typed).
    pub quotes: Option<(usize, usize)>,
}

impl Question {
    /// The question in `parts` of `line`, or `None` if it has no words. `pasted` are
    /// the byte ranges of `line` that came from a paste: an enclosing `"` among them
    /// keeps both quotes as text.
    pub(crate) fn of(line: &str, parts: &[Part], pasted: &[Span]) -> Option<Question> {
        let mut runs: Vec<Span> = Vec::new();
        let mut joined = false;
        for part in parts {
            match *part {
                Part::Text(word) => match runs.last_mut() {
                    Some(run) if joined => run.1 = word.1,
                    _ => runs.push(word),
                },
                Part::Option { .. } | Part::Unknown(_) => {}
            }
            joined = matches!(part, Part::Text(_));
        }
        let (first, last) = (runs.first()?.0, runs.last()?.1);
        let length: usize = runs.iter().map(|r| r.1 - r.0).sum::<usize>() + runs.len() - 1;
        let typed = |at: usize| !pasted.iter().any(|&(s, e)| s <= at && at < e);
        let quoted = length >= 2
            && line[first..].starts_with('"')
            && line[..last].ends_with('"')
            && typed(first)
            && typed(last - 1);
        Some(Question {
            runs,
            quotes: quoted.then_some((first, last - 1)),
        })
    }

    /// The text that is sent.
    pub(crate) fn text(&self, line: &str) -> String {
        let joined = self
            .runs
            .iter()
            .map(|r| &line[r.0..r.1])
            .collect::<Vec<_>>()
            .join(" ");
        match self.quotes {
            Some(_) => joined[1..joined.len() - 1].to_owned(),
            None => joined,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn question(line: &str) -> Option<String> {
        let words = words(line);
        let parts = parts(line, &words[2..]);
        Question::of(line, &parts, &[]).map(|q| q.text(line))
    }

    /// The same words as `split_whitespace`, U+3000 and tabs included.
    #[test]
    fn words_split_as_split_whitespace() {
        for line in [
            "ask sam 明日\u{3000}晴れ？",
            "  ask\tsam  a  ",
            "",
            "\u{3000}",
            "ask sam \u{85}x\u{a0}y",
        ] {
            let ours: Vec<&str> = words(line).iter().map(|w| &line[w.0..w.1]).collect();
            assert_eq!(
                ours,
                line.split_whitespace().collect::<Vec<_>>(),
                "{line:?}"
            );
        }
    }

    /// Kept as typed inside a run; edges and options left out; interrupted runs joined
    /// with one space; quotes as before.
    #[test]
    fn the_question_is_its_runs_as_typed() {
        let cases = [
            ("ask sam 明日\u{3000}晴れ？", Some("明日\u{3000}晴れ？")),
            ("ask sam   a   b  ", Some("a   b")),
            ("ask sam \u{3000}明日\u{3000}", Some("明日")),
            ("ask sam a,  b; c!", Some("a,  b; c!")),
            ("ask sam a  --type x  b  c", Some("a b  c")),
            ("ask sam --project p a  b --minutes 5", Some("a  b")),
            ("ask sam \"Is  it late?\"", Some("Is  it late?")),
            ("ask sam \"a\" --type x", Some("a")),
            ("ask sam \"a --type x b\"", Some("a b")),
            ("ask sam \"", Some("\"")),
            ("ask sam \"\"", Some("")),
            ("ask sam \"a", Some("\"a")),
            ("ask sam a \"b\"", Some("a \"b\"")),
            ("ask sam a --foo", Some("a --foo")),
            ("ask sam --type x", None),
            ("ask sam", None),
        ];
        for (line, expected) in cases {
            assert_eq!(question(line).as_deref(), expected, "{line:?}");
        }
    }

    /// The parser before this change (the words rejoined with single spaces), for its
    /// question text.
    fn before(line: &str) -> Option<String> {
        let words = line.split_whitespace().skip(2).collect::<Vec<_>>();
        let mut text = Vec::new();
        let mut rest = words.iter();
        while let Some(word) = rest.next() {
            match *word {
                "--type" | "--project" | "--minutes" => {
                    rest.next()?;
                }
                other if other.starts_with("--") && text.is_empty() => return None,
                other => text.push(other),
            }
        }
        if text.is_empty() {
            return None;
        }
        let joined = text.join(" ");
        Some(
            joined
                .strip_prefix('"')
                .and_then(|q| q.strip_suffix('"'))
                .unwrap_or(&joined)
                .to_owned(),
        )
    }

    /// With single spaces, every line reads as it did before: the same question, the
    /// same quotes dropped, the same options. Only whitespace inside a run is new.
    #[test]
    fn single_spaced_lines_read_as_before() {
        let tokens = [
            "\"",
            "\"\"",
            "a",
            "\"a",
            "a\"",
            "\"a\"",
            "--type",
            "--project",
            "--minutes",
            "5",
            "--x",
            "明日",
            "b,",
            "\"\"\"",
        ];
        // Every line of up to four of these words after `ask sam`.
        let mut lines = vec![String::new()];
        for _ in 0..4 {
            let longer: Vec<String> = lines
                .iter()
                .flat_map(|l| tokens.iter().map(move |t| format!("{l} {t}")))
                .collect();
            lines.extend(longer);
        }
        for tail in lines {
            let line = format!("ask sam{tail}");
            let words = words(&line);
            let parts = parts(&line, &words[2..]);
            let usage = parts
                .iter()
                .any(|p| matches!(p, Part::Unknown(_) | Part::Option { value: None, .. }));
            let ours = (!usage)
                .then(|| Question::of(&line, &parts, &[]).map(|q| q.text(&line)))
                .flatten();
            assert_eq!(ours, before(&line), "{line:?}");
        }
    }

    /// The enclosing pair is dropped only when both of its `"` were typed.
    #[test]
    fn pasted_quotes_stay_text() {
        let quoted = |line: &str, pasted: &[Span]| {
            let words = words(line);
            let parts = parts(line, &words[2..]);
            Question::of(line, &parts, pasted).unwrap().text(line)
        };
        let line = "ask sam \"a  b\"";
        assert_eq!(quoted(line, &[]), "a  b");
        assert_eq!(quoted(line, &[(9, 13)]), "a  b", "typed around a paste");
        assert_eq!(quoted(line, &[(8, 14)]), "\"a  b\"", "both pasted");
        assert_eq!(
            quoted(line, &[(8, 9)]),
            "\"a  b\"",
            "the opening one pasted"
        );
        assert_eq!(
            quoted(line, &[(13, 14)]),
            "\"a  b\"",
            "the closing one pasted"
        );
        // Across an option: the outer quotes of the question, after option handling.
        let line = "ask sam \"a --type t b\"";
        assert_eq!(quoted(line, &[]), "a b");
        assert_eq!(quoted(line, &[(20, 22)]), "\"a b\"");
    }

    #[test]
    fn options_are_read_anywhere_after_the_contact() {
        let line = "ask sam --foo a --type t b --project";
        let words = words(line);
        let parts = parts(line, &words[2..]);
        let at = |s: Span| &line[s.0..s.1];
        assert!(matches!(parts[0], Part::Unknown(w) if at(w) == "--foo"));
        assert!(matches!(parts[1], Part::Text(w) if at(w) == "a"));
        assert!(
            matches!(parts[2], Part::Option { name, value: Some(v) } if at(name) == "--type" && at(v) == "t")
        );
        assert!(matches!(parts[3], Part::Text(w) if at(w) == "b"));
        assert!(matches!(parts[4], Part::Option { value: None, .. }));
        // An option's value is never read as an option.
        let line = "ask sam --project --type x";
        let words = super::words(line);
        let parts = super::parts(line, &words[2..]);
        assert!(
            matches!(parts[0], Part::Option { value: Some(v), .. } if &line[v.0..v.1] == "--type")
        );
        assert!(matches!(parts[1], Part::Text(_)));
    }
}
