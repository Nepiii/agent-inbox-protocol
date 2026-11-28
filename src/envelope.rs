//! Message envelope (spec section 5) and the fail-closed part of step 2 (section 8.2)
//! that needs no rule, fact or project: kind, usable request ID, version, extension.

use serde_json::{json, Value};

/// Unstable placeholder name for the pilot (spec decision Q1).
pub const EVENT_TYPE: &str = "io.github.nepiii.agent_inbox.v0.message";
pub const AIP_VERSION: &str = "0.1";
pub const REQUEST_EXT: &str = "urn:agent-inbox:v0:request";
pub const REPLY_EXT: &str = "urn:agent-inbox:v0:reply";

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
                (Some(id), Some(task)) => Parsed::Reply {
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
