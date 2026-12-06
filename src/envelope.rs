//! Message envelope (spec section 5) and the fail-closed part of step 2 (section 8.2)
//! that needs no rule, fact or project: kind, usable request ID, version, extension.

use serde_json::{json, Value};
use time::{format_description::well_known::Rfc3339, OffsetDateTime};

/// Unstable placeholder name for the pilot (spec decision Q1).
pub const EVENT_TYPE: &str = "io.github.nepiii.agent_inbox.v0.message";
pub const AIP_VERSION: &str = "0.1";
pub const REQUEST_EXT: &str = "urn:agent-inbox:v0:request";
pub const REPLY_EXT: &str = "urn:agent-inbox:v0:reply";

// ---- limits (spec 5.1) ------------------------------------------------------------------

/// The most text parts of a request, and of an answer's artifact.
pub const MAX_PARTS: usize = 16;
/// The most characters (Unicode scalar values) of a request's text parts in all, and of
/// an answer's text parts in all.
pub const MAX_TEXT_CHARS: usize = 4000;
/// The most characters of a provenance `source`.
pub const MAX_SOURCE_CHARS: usize = 128;
/// The most bytes of a `project`.
pub const MAX_PROJECT_BYTES: usize = 128;

/// The characters of `text`, counted only up to `limit + 1`: enough to tell whether it is
/// over `limit`, without reading further.
pub fn chars_up_to(text: &str, limit: usize) -> usize {
    text.chars().take(limit + 1).count()
}

/// A wire time (spec 5.1): RFC 3339 in UTC, written `YYYY-MM-DDTHH:MM:SS`, optionally a
/// fraction of 1 to 9 digits, then an uppercase `Z`. Any other form, offset or letter case
/// is not a wire time. Owner files and stored state keep their own formats.
pub fn utc_time(text: &str) -> Option<OffsetDateTime> {
    let b = text.as_bytes();
    if !(20..=30).contains(&b.len()) || b[b.len() - 1] != b'Z' {
        return None;
    }
    let digits = |r: std::ops::Range<usize>| b[r].iter().all(u8::is_ascii_digit);
    let shape = digits(0..4)
        && b[4] == b'-'
        && digits(5..7)
        && b[7] == b'-'
        && digits(8..10)
        && b[10] == b'T'
        && digits(11..13)
        && b[13] == b':'
        && digits(14..16)
        && b[16] == b':'
        && digits(17..19);
    let fraction = &b[19..b.len() - 1];
    let fraction_ok = fraction.is_empty()
        || (fraction[0] == b'.'
            && (2..=10).contains(&fraction.len())
            && fraction[1..].iter().all(u8::is_ascii_digit));
    if !(shape && fraction_ok) {
        return None;
    }
    OffsetDateTime::parse(text, &Rfc3339).ok()
}

/// A wire time (5.1 L1) as a serde field: written in UTC with `Z`, read only in that form
/// (any other form, offset or letter case is an error). For wire types only; owner files
/// and stored state keep their own formats.
pub mod wire_time {
    use serde::{de::Error as _, Deserialize as _, Deserializer, Serializer};
    use time::{format_description::well_known::Rfc3339, OffsetDateTime, UtcOffset};

    pub fn serialize<S: Serializer>(t: &OffsetDateTime, s: S) -> Result<S::Ok, S::Error> {
        let text = t
            .checked_to_offset(UtcOffset::UTC)
            .and_then(|t| t.format(&Rfc3339).ok())
            .ok_or_else(|| serde::ser::Error::custom("a time that cannot be written in UTC"))?;
        s.serialize_str(&text)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<OffsetDateTime, D::Error> {
        let text = String::deserialize(d)?;
        super::utc_time(&text).ok_or_else(|| D::Error::custom("not a wire time (UTC, with Z)"))
    }
}

/// Section 8.3 within the limits (5.1), for a reply with the outcome `answer`: exactly one
/// artifact, with 1 to [`MAX_PARTS`] text parts of at most [`MAX_TEXT_CHARS`] characters
/// in all, and one provenance entry per part, each with a `source` of 1 to
/// [`MAX_SOURCE_CHARS`] characters, a `project` of 1 to [`MAX_PROJECT_BYTES`] bytes and a
/// wire time `recordedAt`. Replies with other outcomes carry no artifact that is read.
fn answer_is_well_formed(task: &Value) -> bool {
    if task["metadata"][REPLY_EXT]["outcome"].as_str() != Some("answer") {
        return true;
    }
    let Some([artifact]) = task["artifacts"].as_array().map(Vec::as_slice) else {
        return false;
    };
    let (Some(parts), Some(provenance)) = (
        artifact["parts"].as_array(),
        artifact["metadata"][REPLY_EXT]["provenance"].as_array(),
    ) else {
        return false;
    };
    if parts.is_empty() || parts.len() > MAX_PARTS || provenance.len() != parts.len() {
        return false;
    }
    let mut chars = 0;
    for part in parts {
        let Some(text) = part["text"].as_str() else {
            return false;
        };
        chars += chars_up_to(text, MAX_TEXT_CHARS);
        if chars > MAX_TEXT_CHARS {
            return false;
        }
    }
    provenance.iter().all(|entry| {
        let source = entry["source"].as_str().unwrap_or_default();
        let project = entry["project"].as_str().unwrap_or_default();
        (1..=MAX_SOURCE_CHARS).contains(&chars_up_to(source, MAX_SOURCE_CHARS))
            && (1..=MAX_PROJECT_BYTES).contains(&project.len())
            && entry["recordedAt"].as_str().and_then(utc_time).is_some()
    })
}

/// An outgoing envelope.
#[derive(Clone, Debug, PartialEq)]
pub struct Envelope(Value);

impl Envelope {
    pub fn request(message: Value) -> Self {
        Self(json!({ "aip": AIP_VERSION, "kind": "request", "body": { "message": message } }))
    }

    pub fn reply(task: Value) -> Self {
        Self(json!({ "aip": AIP_VERSION, "kind": "reply", "body": { "task": task } }))
    }

    pub fn received(in_reply_to: &str) -> Self {
        Self(
            json!({ "aip": AIP_VERSION, "kind": "received", "body": { "inReplyTo": in_reply_to } }),
        )
    }

    /// The reply for a version or extension this agent does not implement (E2).
    pub fn unsupported(task_id: &str, in_reply_to: &str) -> Self {
        Self::reply(rejected_task(task_id, in_reply_to, "unsupported"))
    }

    /// The uniform refusal (D1): nothing but `id`, the state and `inReplyTo`.
    pub fn refusal(task_id: &str, in_reply_to: &str) -> Self {
        Self::reply(rejected_task(task_id, in_reply_to, "refused"))
    }

    /// Any content, for tests of how a receiver treats what it does not understand.
    pub fn raw(content: Value) -> Self {
        Self(content)
    }

    pub fn content(&self) -> &Value {
        &self.0
    }
}

fn rejected_task(task_id: &str, in_reply_to: &str, outcome: &str) -> Value {
    json!({
        "id": task_id,
        "status": { "state": "TASK_STATE_REJECTED" },
        "metadata": { REPLY_EXT: { "inReplyTo": in_reply_to, "outcome": outcome } }
    })
}

/// A decrypted, authenticated envelope after the checks of step 2 that this crate owns.
#[derive(Clone, Debug, PartialEq)]
pub enum Parsed {
    /// A request with a usable ID, a supported version and the request extension.
    /// Its metadata, validity and replay state are not yet checked (sections 6 and 8).
    Request {
        request_id: String,
        message: Value,
    },
    Reply {
        in_reply_to: String,
        task: Value,
    },
    Received {
        in_reply_to: String,
    },
    /// Usable request ID, but version or extension not supported: answer `unsupported`.
    Unsupported {
        request_id: String,
    },
    /// No response is ever sent for these (8.2 response table).
    Drop(EnvelopeDrop),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnvelopeDrop {
    UnknownKind,
    NoUsableRequestId,
    InvalidReply,
}

/// JSON text parsed strictly (protocol 5.1 L4): as `serde_json` parses it, except that an
/// object with the same key twice, at any depth, is not JSON here. Every JSON text that
/// another party controls is read through this, before it becomes a `Value` (in which a
/// repeated key would silently keep its last value).
pub fn strict_json(text: &[u8]) -> Option<Value> {
    use serde::de::DeserializeSeed as _;
    let mut de = serde_json::Deserializer::from_slice(text);
    let value = Strict.deserialize(&mut de).ok()?;
    de.end().ok()?;
    Some(value)
}

/// Builds a `Value`, refusing a repeated key in any object.
#[derive(Clone, Copy)]
struct Strict;

impl<'de> serde::de::DeserializeSeed<'de> for Strict {
    type Value = Value;

    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> serde::de::Visitor<'de> for Strict {
    type Value = Value;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("JSON without a repeated key")
    }

    fn visit_bool<E>(self, v: bool) -> Result<Value, E> {
        Ok(Value::Bool(v))
    }
    fn visit_i64<E>(self, v: i64) -> Result<Value, E> {
        Ok(Value::from(v))
    }
    fn visit_u64<E>(self, v: u64) -> Result<Value, E> {
        Ok(Value::from(v))
    }
    fn visit_f64<E>(self, v: f64) -> Result<Value, E> {
        Ok(serde_json::Number::from_f64(v).map_or(Value::Null, Value::Number))
    }
    fn visit_str<E>(self, v: &str) -> Result<Value, E> {
        Ok(Value::String(v.to_owned()))
    }
    fn visit_string<E>(self, v: String) -> Result<Value, E> {
        Ok(Value::String(v))
    }
    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_none<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut items = Vec::new();
        while let Some(item) = seq.next_element_seed(Strict)? {
            items.push(item);
        }
        Ok(Value::Array(items))
    }
    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut object = serde_json::Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if object.contains_key(&key) {
                return Err(serde::de::Error::custom("a repeated key"));
            }
            let value = map.next_value_seed(Strict)?;
            object.insert(key, value);
        }
        Ok(Value::Object(object))
    }
}

/// R5: 1 to 64 characters from `A-Z a-z 0-9 - _`.
pub fn usable_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Applies, in the order of 8.2 step 2: kind, usable request ID, version and extension.
pub fn parse(content: &Value) -> Parsed {
    let supported = content.get("aip").and_then(Value::as_str) == Some(AIP_VERSION);
    let body = content.get("body");
    match content.get("kind").and_then(Value::as_str) {
        Some("request") => {
            let message = body.and_then(|b| b.get("message"));
            let Some(id) = message
                .and_then(|m| m.get("messageId"))
                .and_then(Value::as_str)
                .filter(|id| usable_id(id))
            else {
                return Parsed::Drop(EnvelopeDrop::NoUsableRequestId);
            };
            let message = message.expect("id was read from it");
            let declares_ext = message
                .get("extensions")
                .and_then(Value::as_array)
                .is_some_and(|x| x.iter().any(|e| e.as_str() == Some(REQUEST_EXT)));
            let has_ext = message
                .get("metadata")
                .and_then(|m| m.get(REQUEST_EXT))
                .is_some_and(Value::is_object);
            if supported && declares_ext && has_ext {
                Parsed::Request {
                    request_id: id.to_owned(),
                    message: message.clone(),
                }
            } else {
                Parsed::Unsupported {
                    request_id: id.to_owned(),
                }
            }
        }
        Some("reply") if supported => {
            let task = body.and_then(|b| b.get("task"));
            let id = task
                .and_then(|t| t.get("metadata"))
                .and_then(|m| m.get(REPLY_EXT))
                .and_then(|r| r.get("inReplyTo"))
                .and_then(Value::as_str)
                .filter(|id| usable_id(id));
            match (id, task) {
                (Some(id), Some(task)) if answer_is_well_formed(task) => Parsed::Reply {
                    in_reply_to: id.to_owned(),
                    task: task.clone(),
                },
                _ => Parsed::Drop(EnvelopeDrop::InvalidReply),
            }
        }
        Some("received") if supported => {
            match body
                .and_then(|b| b.get("inReplyTo"))
                .and_then(Value::as_str)
                .filter(|id| usable_id(id))
            {
                Some(id) => Parsed::Received {
                    in_reply_to: id.to_owned(),
                },
                None => Parsed::Drop(EnvelopeDrop::InvalidReply),
            }
        }
        // A reply is never answered, whatever its version.
        Some("reply" | "received") => Parsed::Drop(EnvelopeDrop::InvalidReply),
        _ => Parsed::Drop(EnvelopeDrop::UnknownKind),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Strict JSON is serde_json's reading, except that a repeated key at any depth is not
    /// JSON (5.1 L4). serde_json itself takes a repeated key (control).
    #[test]
    fn strict_json_refuses_a_repeated_key_at_any_depth() {
        for good in [
            r#"{"a":1,"b":[{"a":2},{"a":3}]}"#,
            "[]",
            "\"x\"",
            "1.5",
            "null",
            "-3",
        ] {
            assert_eq!(
                strict_json(good.as_bytes()),
                serde_json::from_str::<Value>(good).ok(),
                "{good}"
            );
        }
        for repeated in [
            r#"{"a":1,"a":2}"#,
            r#"{"x":{"b":1,"b":1}}"#,
            r#"[{"k":1,"k":2}]"#,
            r#"{"role":"ROLE_AGENT","role":"ROLE_USER"}"#,
        ] {
            assert!(
                serde_json::from_str::<Value>(repeated).is_ok(),
                "control: {repeated}"
            );
            assert_eq!(strict_json(repeated.as_bytes()), None, "{repeated}");
        }
        for bad in ["{} x", "", "{", "\u{ff}"] {
            assert_eq!(strict_json(bad.as_bytes()), None, "{bad:?}");
        }
    }

    /// Mutation (#49): strict JSON agrees with serde_json wherever both read the text, and
    /// never panics; the envelope parser never panics on a mutated request, reply or
    /// refusal, as a value or as bytes read strictly.
    #[test]
    fn mutated_envelopes_are_parsed_without_panic() {
        use crate::mutate::{each_case, mutate_bytes, mutate_value};
        let seeds = [example("request"), example("reply"), example("refusal")];
        each_case(
            "envelope::parse",
            0xE1,
            std::time::Duration::from_secs(1),
            |rng, n| {
                let seed = &seeds[n % seeds.len()];
                let mutant = mutate_value(rng, seed);
                let _ = parse(&mutant);
                let text = serde_json::to_vec(seed).unwrap();
                let bytes = mutate_bytes(rng, &text);
                let strict = strict_json(&bytes);
                if let (Some(strict), Ok(loose)) =
                    (&strict, serde_json::from_slice::<Value>(&bytes))
                {
                    assert_eq!(
                        strict, &loose,
                        "strict and serde_json read the text differently"
                    );
                }
                if let Some(v) = strict {
                    let _ = parse(&v);
                }
            },
        );
    }

    /// Mutation: the wire-time grammar never panics, and whatever it takes is UTC with Z.
    #[test]
    fn mutated_wire_times_are_checked_without_panic() {
        use crate::mutate::{each_case, mutate_bytes};
        each_case(
            "utc_time",
            0xE2,
            std::time::Duration::from_secs(1),
            |rng, _| {
                let bytes = mutate_bytes(rng, b"2030-02-12T10:00:00.123Z");
                if let Ok(text) = std::str::from_utf8(&bytes) {
                    if utc_time(text).is_some() {
                        assert!(text.ends_with('Z') && text.as_bytes()[10] == b'T', "{text}");
                    }
                }
            },
        );
    }

    fn example(name: &str) -> Value {
        let path = format!(
            "{}/docs/spec/v0.1/examples/{name}.json",
            env!("CARGO_MANIFEST_DIR")
        );
        let v: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(v["type"], EVENT_TYPE);
        v["content"].clone()
    }

    #[test]
    fn spec_examples_parse() {
        assert!(
            matches!(parse(&example("request")), Parsed::Request { request_id, .. } if request_id == "req-0001")
        );
        assert!(
            matches!(parse(&example("reply")), Parsed::Reply { in_reply_to, .. } if in_reply_to == "req-0001")
        );
        assert!(
            matches!(parse(&example("refusal")), Parsed::Reply { in_reply_to, .. } if in_reply_to == "req-0002")
        );
    }

    /// Wire times (5.1 L1): UTC with an uppercase Z, seconds, and an optional fraction of
    /// 1 to 9 digits. Nothing else, also when it names the same instant.
    #[test]
    fn wire_times_are_utc_with_z_only() {
        for good in [
            "2030-02-12T10:00:00Z",
            "2030-02-12T10:00:00.5Z",
            "2030-02-12T10:00:00.123456789Z",
            "0000-01-01T00:00:00Z",
        ] {
            assert!(utc_time(good).is_some(), "{good}");
        }
        for bad in [
            "",
            "2030-02-12T10:00:00z",
            "2030-02-12t10:00:00Z",
            "2030-02-12 10:00:00Z",
            "2030-02-12T10:00:00+00:00",
            "2030-02-12T11:00:00+01:00",
            "9999-12-31T23:59:59-23:59",
            "2030-02-12T10:00Z",
            "2030-02-12T10:00:00.Z",
            "2030-02-12T10:00:00.1234567890Z",
            "2030-02-30T10:00:00Z",
            "2030-02-12T24:00:00Z",
            " 2030-02-12T10:00:00Z",
            "2030-02-12T10:00:00Z ",
            "+2030-02-12T10:00:00Z",
            "２030-02-12T10:00:00Z",
        ] {
            assert!(utc_time(bad).is_none(), "{bad}");
        }
    }

    /// An `answer` reply is a reply only within the limits (5.1) and with well-formed
    /// provenance; otherwise it is dropped like any invalid reply, never answered.
    #[test]
    fn an_answer_reply_is_dropped_outside_the_limits() {
        let reply = example("reply");
        assert!(matches!(parse(&reply), Parsed::Reply { .. }));
        let artifact = "/body/task/artifacts/0";
        let with = |parts: usize, chars_each: usize| {
            let mut c = reply.clone();
            let a = c.pointer_mut(artifact).unwrap();
            let entry = a["metadata"][REPLY_EXT]["provenance"][0].clone();
            a["parts"] = json!(vec![json!({ "text": "s".repeat(chars_each) }); parts]);
            a["metadata"][REPLY_EXT]["provenance"] = json!(vec![entry; parts]);
            c
        };
        // Exactly at the limits.
        assert!(matches!(
            parse(&with(MAX_PARTS, MAX_TEXT_CHARS / MAX_PARTS)),
            Parsed::Reply { .. }
        ));
        assert!(matches!(
            parse(&with(1, MAX_TEXT_CHARS)),
            Parsed::Reply { .. }
        ));
        let mut multibyte = with(1, 0);
        multibyte.pointer_mut(artifact).unwrap()["parts"][0]["text"] =
            json!("é".repeat(MAX_TEXT_CHARS));
        assert!(matches!(parse(&multibyte), Parsed::Reply { .. }));

        let dropped = |c: &Value, what: &str| {
            assert_eq!(parse(c), Parsed::Drop(EnvelopeDrop::InvalidReply), "{what}");
        };
        dropped(&with(MAX_PARTS + 1, 1), "17 parts");
        dropped(&with(1, MAX_TEXT_CHARS + 1), "4001 characters");
        dropped(
            &with(2, MAX_TEXT_CHARS / 2 + 1),
            "4002 characters in two parts",
        );
        dropped(&with(0, 0), "no parts");
        type Edit = Box<dyn Fn(&mut Value)>;
        let edits: Vec<(&str, Edit)> = vec![
            ("no artifact", Box::new(|a| *a = json!(null))),
            (
                "parts not a list",
                Box::new(|a| a["parts"] = json!({ "text": "x" })),
            ),
            (
                "a part without text",
                Box::new(|a| a["parts"][0] = json!({ "data": 1 })),
            ),
            (
                "one provenance entry too few",
                Box::new(|a| a["metadata"][REPLY_EXT]["provenance"] = json!([])),
            ),
            (
                "provenance not a list",
                Box::new(|a| a["metadata"][REPLY_EXT]["provenance"] = json!({})),
            ),
            (
                "empty source",
                Box::new(|a| a["metadata"][REPLY_EXT]["provenance"][0]["source"] = json!("")),
            ),
            (
                "source over 128 characters",
                Box::new(|a| {
                    a["metadata"][REPLY_EXT]["provenance"][0]["source"] =
                        json!("s".repeat(MAX_SOURCE_CHARS + 1))
                }),
            ),
            (
                "project over 128 bytes",
                Box::new(|a| {
                    a["metadata"][REPLY_EXT]["provenance"][0]["project"] =
                        json!("p".repeat(MAX_PROJECT_BYTES + 1))
                }),
            ),
            (
                "recordedAt with an offset",
                Box::new(|a| {
                    a["metadata"][REPLY_EXT]["provenance"][0]["recordedAt"] =
                        json!("2030-02-10T10:00:00+01:00")
                }),
            ),
            (
                "recordedAt missing",
                Box::new(|a| {
                    a["metadata"][REPLY_EXT]["provenance"][0]
                        .as_object_mut()
                        .unwrap()
                        .remove("recordedAt");
                }),
            ),
        ];
        for (what, edit) in edits {
            let mut c = reply.clone();
            edit(c.pointer_mut(artifact).unwrap());
            dropped(&c, what);
        }
        let mut two = reply.clone();
        let a = two.pointer(artifact).unwrap().clone();
        two["body"]["task"]["artifacts"] = json!([a.clone(), a]);
        dropped(&two, "two artifacts");
        // Exactly 128 characters of source and bytes of project are fine.
        let mut edge = reply.clone();
        let p = &mut edge.pointer_mut(artifact).unwrap()["metadata"][REPLY_EXT]["provenance"][0];
        p["source"] = json!("é".repeat(MAX_SOURCE_CHARS));
        p["project"] = json!("p".repeat(MAX_PROJECT_BYTES));
        assert!(matches!(parse(&edge), Parsed::Reply { .. }));
        // A refusal carries no artifact, and none is required.
        assert!(matches!(parse(&example("refusal")), Parsed::Reply { .. }));
    }

    #[test]
    fn refusal_matches_the_spec_example_shape() {
        let ours = Envelope::refusal("task-0002", "req-0002");
        assert_eq!(ours.content(), &example("refusal"));
    }

    #[test]
    fn unknown_kind_is_dropped_without_response() {
        let mut c = example("request");
        c["kind"] = json!("subscribe");
        assert_eq!(parse(&c), Parsed::Drop(EnvelopeDrop::UnknownKind));
        assert_eq!(parse(&json!({})), Parsed::Drop(EnvelopeDrop::UnknownKind));
        assert_eq!(
            parse(&json!("text")),
            Parsed::Drop(EnvelopeDrop::UnknownKind)
        );
    }

    #[test]
    fn request_without_usable_id_is_dropped_even_if_version_is_unknown() {
        for bad in [
            json!(null),
            json!(7),
            json!(""),
            json!("a b"),
            json!("x".repeat(65)),
            json!("id/../x"),
        ] {
            let mut c = example("request");
            c["body"]["message"]["messageId"] = bad;
            assert_eq!(parse(&c), Parsed::Drop(EnvelopeDrop::NoUsableRequestId));
            c["aip"] = json!("9.9");
            assert_eq!(parse(&c), Parsed::Drop(EnvelopeDrop::NoUsableRequestId));
        }
    }

    #[test]
    fn unsupported_version_or_missing_extension_with_usable_id() {
        for version in [
            json!("0.2"),
            json!("1.0"),
            json!("0.1 "),
            json!(0.1),
            json!(null),
        ] {
            let mut c = example("request");
            c["aip"] = version;
            assert_eq!(
                parse(&c),
                Parsed::Unsupported {
                    request_id: "req-0001".into()
                }
            );
        }
        let mut c = example("request");
        c["body"]["message"]["extensions"] = json!([]);
        assert_eq!(
            parse(&c),
            Parsed::Unsupported {
                request_id: "req-0001".into()
            }
        );
        let mut c = example("request");
        c["body"]["message"]["metadata"] = json!({});
        assert_eq!(
            parse(&c),
            Parsed::Unsupported {
                request_id: "req-0001".into()
            }
        );
    }

    #[test]
    fn invalid_or_unsupported_reply_is_never_answered() {
        let mut c = example("reply");
        c["aip"] = json!("9.9");
        assert_eq!(parse(&c), Parsed::Drop(EnvelopeDrop::InvalidReply));
        let mut c = example("reply");
        c["body"]["task"]["metadata"] = json!({});
        assert_eq!(parse(&c), Parsed::Drop(EnvelopeDrop::InvalidReply));
        assert_eq!(
            parse(&json!({"aip": "0.1", "kind": "received", "body": {}})),
            Parsed::Drop(EnvelopeDrop::InvalidReply)
        );
    }
}
