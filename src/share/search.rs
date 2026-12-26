//! Finding the passages of a snapshot that may answer a question: plain words, no model.
//!
//! The method is the one tested on 2026-12-25 against real questions about two public
//! projects (Decision 017, amendment 1): each file is cut into passages at its headings and,
//! in long sections, at a blank line; a passage is scored by BM25 over its words, its
//! heading's and its file's path; common English words are ignored and a few word endings
//! dropped. A heading with nothing under it, and a passage without a letter or digit, are no
//! passages; any other text is one, however short. What it finds is shown to the owner, who picks: nothing here decides or sends.

use std::collections::HashMap;

use super::snapshot::Snapshot;

/// Below a heading, a passage ends at the first blank line after this many characters.
const LONG: usize = 600;
/// A passage ends at the end of the line that takes it past this many characters, wherever
/// that is.
const LONGEST: usize = 1200;

/// Lines `first..=last` of file `entry`, and the heading they stand under (or none).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Passage {
    pub entry: u32,
    pub first: u32,
    pub last: u32,
    pub heading: String,
}

struct Counted {
    passage: Passage,
    words: HashMap<String, u32>,
    length: u32,
}

/// The passages of one snapshot, ready to be searched.
pub struct Index {
    passages: Vec<Counted>,
    /// In how many passages each word is.
    spread: HashMap<String, u32>,
    average: f64,
}

impl Index {
    pub fn new(snapshot: &Snapshot) -> Index {
        let mut passages = Vec::new();
        let mut spread: HashMap<String, u32> = HashMap::new();
        let mut total = 0u64;
        for file in snapshot.list() {
            let Ok(bytes) = (match file.lines {
                0 => continue,
                lines => snapshot.read(file.entry, 1, lines),
            }) else {
                continue;
            };
            let text = String::from_utf8_lossy(bytes);
            for (passage, body) in cut(file.entry, &text) {
                let mut words: HashMap<String, u32> = HashMap::new();
                let mut length = 0;
                for word in [passage.heading.as_str(), file.path.as_str(), body]
                    .into_iter()
                    .flat_map(words_of)
                {
                    *words.entry(word).or_default() += 1;
                    length += 1;
                }
                for word in words.keys() {
                    *spread.entry(word.clone()).or_default() += 1;
                }
                total += u64::from(length);
                passages.push(Counted {
                    passage,
                    words,
                    length,
                });
            }
        }
        let average = total as f64 / passages.len().max(1) as f64;
        Index {
            passages,
            spread,
            average,
        }
    }

    /// The passages that share a word with `question`, the best first, at most `most`. Equal
    /// ones keep the order of the manifest and the file.
    pub fn find(&self, question: &str, most: usize) -> Vec<Passage> {
        let mut asked: Vec<(String, u32)> = Vec::new();
        for word in words_of(question) {
            match asked.iter_mut().find(|(w, _)| *w == word) {
                Some((_, n)) => *n += 1,
                None => asked.push((word, 1)),
            }
        }
        let count = self.passages.len() as f64;
        let mut scored: Vec<(f64, usize)> = Vec::new();
        for (i, p) in self.passages.iter().enumerate() {
            let mut score = 0.0;
            for (word, times) in &asked {
                let Some(&here) = p.words.get(word) else {
                    continue;
                };
                let (here, spread) = (f64::from(here), f64::from(self.spread[word]));
                let rare = (1.0 + (count - spread + 0.5) / (spread + 0.5)).ln();
                let long = 0.25 + 0.75 * f64::from(p.length) / self.average;
                score += f64::from(*times) * rare * here * 2.2 / (here + 1.2 * long);
            }
            if score > 0.0 {
                scored.push((score, i));
            }
        }
        scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        scored
            .into_iter()
            .take(most)
            .map(|(_, i)| self.passages[i].passage.clone())
            .collect()
    }

    /// The number of passages.
    pub fn len(&self) -> usize {
        self.passages.len()
    }

    /// Whether there is nothing to find.
    pub fn is_empty(&self) -> bool {
        self.passages.is_empty()
    }
}

/// The passages of one file with their text, blank lines at either end left out.
fn cut(entry: u32, text: &str) -> Vec<(Passage, &str)> {
    let mut out = Vec::new();
    let mut heading = "";
    let mut headed = false;
    let mut fenced = false;
    // Where the open passage starts: byte offset and line number.
    let (mut from, mut line) = (0usize, 1u32);
    let mut characters = 0usize;
    // `headed`: the first line is the heading itself.
    let mut end = |from: usize, to: usize, line: u32, heading: &str, headed: bool| {
        let body = &text[from..to];
        let kept = body.trim();
        let under = match headed {
            true => kept.split_once('\n').map_or("", |(_, under)| under),
            false => kept,
        };
        if under.contains(char::is_alphanumeric) {
            let lead = &body[..body.len() - body.trim_start().len()];
            let first = line + lead.matches('\n').count() as u32;
            out.push((
                Passage {
                    entry,
                    first,
                    last: first + kept.matches('\n').count() as u32,
                    heading: heading.to_owned(),
                },
                kept,
            ));
        }
    };
    let (mut at, mut number) = (0usize, 1u32);
    for l in text.split_inclusive('\n') {
        if l.trim_start().starts_with("```") {
            fenced = !fenced;
        }
        if !fenced && is_heading(l) {
            end(from, at, line, heading, headed);
            (from, line, characters) = (at, number, 0);
            headed = true;
            heading = l.trim_matches(|c: char| c == '#' || c.is_whitespace());
        }
        at += l.len();
        number += 1;
        characters += l.chars().count();
        let pause = !fenced && l.trim().is_empty() && characters > LONG;
        if pause || characters > LONGEST {
            end(from, at, line, heading, headed);
            (from, line, characters) = (at, number, 0);
            headed = false;
        }
    }
    end(from, at, line, heading, headed);
    out
}

/// One to six `#` and a space.
fn is_heading(line: &str) -> bool {
    let rest = line.trim_start_matches('#');
    (1..=6).contains(&(line.len() - rest.len())) && rest.starts_with(' ')
}

const COMMON: [&str; 35] = [
    "a", "an", "the", "is", "are", "do", "does", "of", "to", "in", "on", "for", "and", "or", "i",
    "my", "it", "what", "how", "can", "when", "which", "who", "with", "be", "will", "if", "at",
    "from", "by", "that", "this", "not", "you", "your",
];

/// The words of a text as they are compared: lower case, letters and digits, common words
/// left out, a few English endings dropped.
fn words_of(text: &str) -> Vec<String> {
    let lower = text.to_lowercase();
    lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty() && !COMMON.contains(w))
        .map(|w| {
            for ending in ["ing", "ed", "es", "s"] {
                if let Some(stem) = w.strip_suffix(ending) {
                    if stem.chars().count() > 3 {
                        return stem.to_owned();
                    }
                }
            }
            w.to_owned()
        })
        .collect()
}

#[cfg(test)]
#[path = "search_tests.rs"]
mod tests;
