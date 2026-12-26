use super::*;
use serde_json::Value;

/// Made by scripts/link-vectors.py, which shares no code with this program.
const VECTORS: &str = include_str!("../../tests/vectors/link-messages-v1.json");

fn vectors() -> (Link, Value) {
    let all: Value = serde_json::from_str(VECTORS).unwrap();
    let object = serde_json_canonicalizer::to_vec(&all["link"]).unwrap();
    let text = format!("{}{}", link::PREFIX, encode_base64url(&object));
    (Link::read(&text, false).unwrap(), all)
}

fn kind(case: &Value) -> Kind {
    let of = |k: &&Kind| k.label().strip_prefix("aip1/link/") == case["kind"].as_str();
    *Kind::ALL.iter().find(of).unwrap()
}

fn text<'a>(case: &'a Value, member: &str) -> &'a str {
    case[member].as_str().unwrap()
}

fn right(kind: Kind, json: &str, link: &Link) -> bool {
    Envelope::read(kind, json).is_some_and(|e| e.proves(kind, link))
}

fn now() -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp(1_900_000_000).unwrap()
}

#[test]
fn the_shared_vectors_hold() {
    let (link, all) = vectors();
    let valid = all["valid"].as_array().unwrap();
    assert_eq!(valid.len(), 5);
    for case in valid {
        let (name, kind, json) = (text(case, "name"), kind(case), text(case, "message"));
        let e = Envelope::read(kind, json).unwrap_or_else(|| panic!("{name}"));
        assert_eq!(
            crate::relay::hex(&e.input(kind)),
            text(case, "input"),
            "{name}"
        );
        assert!(e.proves(kind, &link), "{name}");
        // Made here from the same values, it is the same text.
        let made = match kind {
            Kind::Connect => {
                Envelope::connect(&link, &e.by(), &e.digits().unwrap(), e.question().as_ref())
            }
            Kind::Accept | Kind::Refuse => Envelope::answer(&link, &e.by(), kind == Kind::Accept),
            Kind::Room => Envelope::room(&link, &e.by(), e.room_id()),
        };
        assert_eq!(made.unwrap().json(), json, "{name}");
        // And it is no other of the four.
        for other in Kind::ALL.into_iter().filter(|k| *k != kind) {
            assert!(!right(other, json, &link), "{name} as {}", other.label());
        }
    }
    let invalid = all["invalid"].as_array().unwrap();
    assert!(invalid.len() >= 41);
    for case in invalid {
        let json = text(case, "message");
        assert!(!right(kind(case), json, &link), "{}", text(case, "name"));
    }
}

#[test]
fn another_link_proves_nothing() {
    let (link, all) = vectors();
    let json = text(&all["valid"][0], "message");
    let mut other = all["link"].clone();
    other["secret"] = encode_base64url(&[8; 32]).into();
    let object = serde_json_canonicalizer::to_vec(&other).unwrap();
    let other = format!("{}{}", link::PREFIX, encode_base64url(&object));
    let other = Link::read(&other, false).unwrap();
    assert!(right(Kind::Connect, json, &link) && !right(Kind::Connect, json, &other));
    // A shortened proof is none.
    let mut e = Envelope::read(Kind::Connect, json).unwrap();
    for mac in ["", "AAAA", &e.mac.clone()[..42], "not base64url!"] {
        e.mac = mac.to_owned();
        assert!(!e.proves(Kind::Connect, &link), "{mac}");
    }
}

#[test]
fn digits_are_four_and_compared_whole() {
    for bad in ["", "482", "04820", " 482", "+482", "4 82", "04a2", "٤٨٢"] {
        assert!(Digits::read(bad).is_none(), "{bad}");
    }
    let zero = Digits::read("0007").unwrap();
    assert_eq!(zero.text(), "0007");
    assert!(zero.same(&Digits::read("0007").unwrap()));
    for other in ["1007", "0107", "0017", "0008"] {
        assert!(!zero.same(&Digits::read(other).unwrap()), "{other}");
    }
    let mut first = [0u32; 10];
    for _ in 0..2_000 {
        first[usize::from(Digits::draw().unwrap().0[0] - b'0')] += 1;
    }
    // About 200 each; outside this only by a chance of less than one in a billion.
    assert!(first.iter().all(|n| (100..320).contains(n)), "{first:?}");
}

#[test]
fn a_question_is_one_text_and_the_largest_one_fits() {
    let q = Question::ask("Can a refund be partial?\nAnd when?", now()).unwrap();
    assert_eq!(Question::read(&q.object()), Ok(q.clone()));
    assert_eq!(q.until() - q.asked_at(), Duration::days(7));
    let again = Question::ask(q.text(), now()).unwrap();
    assert_ne!(q.id(), again.id());
    let long = "a".repeat(MAX_TEXT + 1);
    for bad in ["", " \n ", "a\rb", "a\u{0}", "a\u{85}", &long] {
        assert!(Question::ask(bad, now()).is_err(), "{bad:?}");
    }
    let (link, all) = vectors();
    let first = Envelope::read(Kind::Connect, text(&all["valid"][1], "message")).unwrap();
    // The most bytes: four in every character, or two in the object and four in the message.
    for c in ["😀", "\n", "\"", "\\"] {
        let words = format!("a{}", c.repeat(MAX_TEXT - 1));
        let q = Question::ask(&words, now()).unwrap();
        assert!(
            q.object().len() <= MAX_QUESTION,
            "{c:?}: {}",
            q.object().len()
        );
        let digits = Digits::draw().unwrap();
        let e = Envelope::connect(&link, &first.by(), &digits, Some(&q)).unwrap();
        assert!(right(Kind::Connect, &e.json(), &link), "{c:?}");
        assert_eq!(e.question(), Some(q));
        assert!(e.digits().unwrap().same(&digits));
    }
}

#[test]
fn nothing_here_prints_what_is_secret() {
    let (_, all) = vectors();
    let e = Envelope::read(Kind::Connect, text(&all["valid"][0], "message")).unwrap();
    let said = format!("{e:?} {:?} {:?}", e.digits(), e.question());
    assert!(!said.contains("0482") && !said.contains("refund"), "{said}");
    assert_eq!(said.matches("not shown").count(), 3);
}
