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
    // Nothing worth showing, and nothing at all.
    assert!(spans("# Title\n").is_empty() && spans("").is_empty());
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
