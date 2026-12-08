//! A small seeded mutation generator for the parsers of input that another party controls
//! (#49 step 1). No dependency: a xorshift generator, JSON mutations from a valid seed,
//! and byte-level mutations of text. Deterministic for a seed; the number of cases per
//! target is `AGENT_INBOX_MUTATION_ITERS` (default 300), so a longer local run is one
//! variable away. Included with `#[path]` by the integration tests and, for the parsers
//! that are private, by the crate's own unit tests.

// Each includer uses part of it.
#![allow(dead_code)]

use serde_json::{json, Map, Value};

/// xorshift64*: enough to spread cases, and the same cases for the same seed.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed.max(1))
    }

    pub fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// 0 to `n - 1`.
    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }

    pub fn chance(&mut self, one_in: usize) -> bool {
        self.below(one_in) == 0
    }
}

/// The number of cases per target.
pub fn iterations() -> usize {
    std::env::var("AGENT_INBOX_MUTATION_ITERS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(300)
}

/// A value of an awkward kind: wrong types, extremes, long and odd strings, deep nesting.
pub fn awkward(rng: &mut Rng) -> Value {
    match rng.below(16) {
        0 => Value::Null,
        1 => json!(true),
        2 => json!(0),
        3 => json!(-1),
        4 => json!(i64::MAX),
        5 => json!(u64::MAX),
        6 => json!(f64::MAX),
        7 => json!(""),
        8 => json!("x".repeat(1 + rng.below(70_000))),
        9 => json!("\u{1b}[2J\u{202e}\u{0}\u{7f}é𝄞"),
        10 => json!("2030-02-12T10:00:00+01:00"),
        11 => json!([]),
        12 => json!({}),
        13 => {
            // Deeper than serde_json's 128 levels when serialized and parsed again.
            let mut v = json!(1);
            for _ in 0..(100 + rng.below(100)) {
                v = json!([v]);
            }
            v
        }
        14 => json!(vec![json!({ "text": "x" }); rng.below(40)]),
        _ => json!("ROLE_AGENT"),
    }
}

/// Every path to a value inside `v` (object keys and array indices), the root included.
fn paths(v: &Value, here: &mut Vec<PathPart>, out: &mut Vec<Vec<PathPart>>) {
    out.push(here.clone());
    match v {
        Value::Object(map) => {
            for (k, child) in map {
                here.push(PathPart::Key(k.clone()));
                paths(child, here, out);
                here.pop();
            }
        }
        Value::Array(items) => {
            for (i, child) in items.iter().enumerate() {
                here.push(PathPart::Index(i));
                paths(child, here, out);
                here.pop();
            }
        }
        _ => {}
    }
}

#[derive(Clone)]
enum PathPart {
    Key(String),
    Index(usize),
}

fn at<'a>(v: &'a mut Value, path: &[PathPart]) -> &'a mut Value {
    let mut cur = v;
    for part in path {
        cur = match part {
            PathPart::Key(k) => cur.get_mut(k.as_str()).unwrap(),
            PathPart::Index(i) => cur.get_mut(*i).unwrap(),
        };
    }
    cur
}

/// One to three mutations of a valid `seed`: a value replaced by an awkward one, a key
/// removed, an unknown key added, a key's case changed, an array emptied or its item
/// repeated many times.
pub fn mutate_value(rng: &mut Rng, seed: &Value) -> Value {
    let mut v = seed.clone();
    for _ in 0..(1 + rng.below(3)) {
        let mut all = Vec::new();
        paths(&v, &mut Vec::new(), &mut all);
        let path = all[rng.below(all.len())].clone();
        let target = at(&mut v, &path);
        match rng.below(6) {
            0 | 1 => *target = awkward(rng),
            2 => {
                if let Value::Object(map) = target {
                    if let Some(k) = map.keys().nth(rng.below(map.len())).cloned() {
                        map.remove(&k);
                    }
                }
            }
            3 => {
                if let Value::Object(map) = target {
                    map.insert(format!("extra{}", rng.below(9)), awkward(rng));
                }
            }
            4 => {
                if let Value::Object(map) = target {
                    if let Some(k) = map.keys().nth(rng.below(map.len())).cloned() {
                        let value = map.remove(&k).unwrap();
                        map.insert(k.to_uppercase(), value);
                    }
                }
            }
            _ => {
                if let Value::Array(items) = target {
                    if items.is_empty() || rng.chance(3) {
                        items.clear();
                    } else {
                        let item = items[rng.below(items.len())].clone();
                        let more = 1 + rng.below(40);
                        items.extend(std::iter::repeat_n(item, more));
                    }
                }
            }
        }
    }
    v
}

/// Byte mutations of `text`: cut short, a byte flipped, bytes inserted (invalid UTF-8,
/// NUL, newline), or a run repeated.
pub fn mutate_bytes(rng: &mut Rng, text: &[u8]) -> Vec<u8> {
    let mut b = text.to_vec();
    if b.is_empty() {
        return vec![0xff];
    }
    match rng.below(5) {
        0 => b.truncate(rng.below(b.len())),
        1 => {
            let i = rng.below(b.len());
            b[i] ^= 1 << rng.below(8);
        }
        2 => {
            let i = rng.below(b.len() + 1);
            let junk: &[u8] = [&b"\xff\xfe"[..], b"\0", b"\n", b"\"", b"}"][rng.below(5)];
            b.splice(i..i, junk.iter().copied());
        }
        3 => {
            let i = rng.below(b.len());
            let j = (i + 1 + rng.below(16)).min(b.len());
            let run = b[i..j].to_vec();
            for _ in 0..rng.below(200) {
                b.splice(j..j, run.iter().copied());
            }
        }
        _ => b.reverse(),
    }
    b
}

/// Runs `case` for every mutant; a panic or a case slower than `bound` fails the target,
/// naming the seed and case number so that it can be run again alone.
pub fn each_case(
    target: &str,
    seed: u64,
    bound: std::time::Duration,
    mut case: impl FnMut(&mut Rng, usize),
) {
    let mut rng = Rng::new(seed);
    for n in 0..iterations() {
        let start = std::time::Instant::now();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| case(&mut rng, n)));
        assert!(result.is_ok(), "{target}: case {n} (seed {seed}) panicked");
        assert!(
            start.elapsed() < bound,
            "{target}: case {n} (seed {seed}) took {:?}",
            start.elapsed()
        );
    }
}

/// A JSON object of at most `n` keys, for seeds built in code.
pub fn object(pairs: &[(&str, Value)]) -> Value {
    Value::Object(
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect::<Map<_, _>>(),
    )
}
