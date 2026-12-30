use super::super::snapshot::{hex, manifest_bytes, manifest_digest, ManifestEntry};
use super::*;
use sha2::{Digest, Sha256};

/// A snapshot of these synthetic files, sorted by their path already.
fn snapshot(name: &str, files: &[(&str, &str)]) -> Snapshot {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/tmp")
        .join(format!("search-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut entries = Vec::new();
    for (path, text) in files {
        let full = dir.join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(&full, text).unwrap();
        entries.push(ManifestEntry {
            path: path.to_string(),
            size: text.len() as u64,
            sha256: hex(&Sha256::digest(text.as_bytes()).into()),
        });
    }
    let manifest = manifest_bytes(&entries);
    let loaded = Snapshot::load(&dir, &manifest, &manifest_digest(&manifest)).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    loaded
}

fn spans(text: &str) -> Vec<(u32, u32, String)> {
    let all = cut(0, text).into_iter();
    all.map(|(p, _)| (p.first, p.last, p.heading)).collect()
}

const REFUNDS: &str = "# Refunds\n\nA refund is paid within 14 synthetic days.\n\n\
    ## Asking\nWrite to the synthetic desk and give the order number.\n";

#[test]
fn a_passage_is_a_section_with_its_lines() {
    let expected = [(1, 3, "Refunds".to_owned()), (5, 6, "Asking".to_owned())];
    assert_eq!(spans(REFUNDS), expected);
    // A `#` inside a code block is a comment, not a heading; seven are none either.
    let code =
        "# Setup of the synthetic tool\n```\n# a comment, long enough to count\n```\n####### x\n";
    assert_eq!(
        spans(code),
        [(1, 5, "Setup of the synthetic tool".to_owned())]
    );
    // A heading alone, a rule, blank lines, nothing: no passage.
    for none in [
        "# Title\n",
        "# One\n\n## Two\n\n",
        "---\n\n***\n",
        "\n \n",
        "",
    ] {
        assert!(spans(none).is_empty(), "{none:?}");
    }
}

/// However short, text is an answer: it is found, with its exact lines.
#[test]
fn a_short_answer_is_found() {
    let hours = "# Hours\nOpen Monday.\n\n## Price\n5\n";
    let expected = [(1, 2, "Hours".to_owned()), (4, 5, "Price".to_owned())];
    assert_eq!(spans(hours), expected);
    assert_eq!(spans("Open Monday."), [(1, 1, String::new())]);
    let long = format!(
        "# Hours\n{}\nOpen Monday.\n",
        "Synthetic filling.\n".repeat(40)
    );
    assert_eq!(
        spans(&long),
        [(1, 41, "Hours".to_owned()), (43, 43, "Hours".to_owned())]
    );
    // After a cut the first line is text again, also where it looks like a heading in code.
    let code = format!("```\n{}# last\n", "synthetic filling\n".repeat(67));
    assert_eq!(spans(&code).last().unwrap().1, 69, "{:?}", spans(&code));

    let files = [
        ("a.txt", "Open Monday."),
        ("b.md", hours),
        ("c.md", long.as_str()),
    ];
    let s = snapshot("short", &files);
    let index = Index::new(&s);
    let found = index.find("Which day are you open? Monday?", 5);
    let mut got: Vec<_> = found.iter().map(|p| (p.entry, p.first, p.last)).collect();
    got.sort_unstable();
    assert_eq!(got, [(0, 1, 1), (1, 1, 2), (2, 43, 43)]);
    assert_eq!(s.read(0, 1, 1).unwrap(), b"Open Monday.");
    assert_eq!(s.read(2, 43, 43).unwrap(), b"Open Monday.\n");
}

#[test]
fn long_sections_are_cut_and_no_line_is_lost() {
    let line = "Synthetic words fill this line of the section up.\n";
    // Paragraphs: cut at the first blank line past 600 characters.
    let paragraph = format!("{}\n", line.repeat(5));
    let got = spans(&paragraph.repeat(6));
    assert_eq!(
        got.iter().map(|s| (s.0, s.1)).collect::<Vec<_>>(),
        [(1, 17), (19, 35)]
    );
    // No blank line, or an unclosed code block: cut all the same.
    for start in ["", "```\n"] {
        let text = format!("{start}{}", line.repeat(100));
        let got = spans(&text);
        assert!(got.len() >= 4, "{got:?}");
        assert_eq!(got[0].0, 1);
        assert_eq!(got.last().unwrap().1 as usize, text.lines().count());
        assert!(got.windows(2).all(|w| w[0].1 + 1 == w[1].0), "{got:?}");
    }
}

#[test]
fn the_passages_that_share_words_come_first() {
    let other = "# Shipping\nParcels travel three synthetic days with the usual carrier.\n";
    let s = snapshot(
        "order",
        &[("docs/refunds.md", REFUNDS), ("docs/shipping.md", other)],
    );
    let index = Index::new(&s);
    assert_eq!(index.len(), 3);
    let found = index.find("How do I ask for my refunds?", 5);
    assert_eq!((found[0].entry, found[0].first), (0, 1), "{found:?}");
    assert!(found.iter().all(|p| p.entry == 0), "{found:?}");
    // The exact lines are what the snapshot gives for the span.
    let bytes = s.read(0, found[0].first, found[0].last).unwrap();
    assert_eq!(
        bytes,
        &REFUNDS.as_bytes()[..REFUNDS.find("\n\n##").unwrap() + 1]
    );
    // Case and endings do not matter; the heading and the file's name count.
    assert_eq!(index.find("SHIPPED parcel", 1)[0].entry, 1);
    assert_eq!(index.find("synthetic", 2).len(), 2);
    assert_eq!(index.find("synthetic", 9).len(), 3);
    for nothing in ["", "how do you do this", "zebra", "?!"] {
        assert!(index.find(nothing, 5).is_empty(), "{nothing:?}");
    }
    let empty = snapshot("empty", &[("a.md", "")]);
    let index = Index::new(&empty);
    assert!(index.is_empty() && index.find("anything", 5).is_empty());
}

#[test]
fn words_are_compared_without_their_endings() {
    assert_eq!(
        words_of("The Installing of INSTALLED installs"),
        ["install"; 3]
    );
    // A short word keeps its ending.
    assert_eq!(words_of("uses used bus"), ["uses", "used", "bus"]);
    assert_eq!(words_of("poetry.lock día"), ["poetry", "lock", "día"]);
}
