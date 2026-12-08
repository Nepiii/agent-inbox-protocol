//! `agent-inbox bridge`: the MCP server an agent harness starts (agent requester
//! section 4). It speaks MCP over its standard input and output and forwards the three
//! tools to the owner process's endpoint. It holds no credential, opens no store and no
//! owner file, and starts no process (AR4, AR5).
//!
//! MCP is implemented from the published specification, both eras:
//!
//! - **Modern, 2026-07-28** (<https://modelcontextprotocol.io/specification/2026-07-28>):
//!   every request carries `_meta["io.modelcontextprotocol/protocolVersion"]` and
//!   `_meta["io.modelcontextprotocol/clientCapabilities"]`; a request missing either is
//!   rejected with -32602 ("Base Protocol", `_meta`, per-request protocol fields); an
//!   unsupported version gets -32022 `UnsupportedProtocolVersion` with `supported` and
//!   `requested` ("Versioning and Compatibility", protocol version negotiation);
//!   `server/discover` is implemented ("Discovery"); every result has `resultType`
//!   ("Base Protocol", result responses).
//! - **Legacy, 2025-11-25** (<https://modelcontextprotocol.io/specification/2025-11-25/basic/lifecycle>):
//!   the `initialize` handshake, answered with the requested version if supported and
//!   with 2025-11-25 otherwise ("Version Negotiation"); then `tools/list` and
//!   `tools/call` without per-request metadata. Legacy semantics are scoped to this
//!   process once `initialize` was answered (2026-07-28 "Versioning and Compatibility",
//!   backward compatibility: a dual-era server selects its behaviour from how the
//!   client opens).
//!
//! Where the eras differ on anything that touches authority, the narrower reading is
//! taken: the bridge relies on no client capability in either era, never sends a
//! request to the client (2026-07-28 stdio: "The server MUST NOT write JSON-RPC
//! requests"), offers the same fixed tool list to every request (2026-07-28 tools:
//! "MUST NOT vary per-connection"), and treats nothing a client reports about itself
//! (`clientInfo`) as a reason to behave differently.
//!
//! stdio framing (2026-07-28 "stdio"): one JSON-RPC message per line, no embedded
//! newline, nothing else on standard output; the bridge exits when its input ends.
//! Nothing is written to standard error but fixed lines without payload (AR8).

use std::io::{BufRead, Write};

use serde_json::{json, Map, Value};

/// The modern version this bridge implements.
pub const MODERN: &str = "2026-07-28";
/// The legacy version this bridge implements.
pub const LEGACY: &str = "2025-11-25";

/// Where tool calls go: the owner process's endpoint.
pub trait Upstream {
    /// Sends one tool call and returns its result (section 6), or `None` when the
    /// endpoint cannot be reached or did not answer.
    fn call(&mut self, tool: &str, arguments: &Map<String, Value>) -> Option<Value>;
}

/// The bridge's MCP state: only whether a legacy client has opened this process.
#[derive(Default)]
pub struct Mcp {
    legacy: bool,
}

pub(crate) const TOOL_NAMES: [&str; 3] = ["inbox_grants", "inbox_ask", "inbox_answer"];

/// The fixed tool list (agent requester section 6). The descriptions say how long a
/// handle lives and that answers are untrusted (2026-07-28 tools, "Stateful Tools":
/// the retention policy belongs in the creation tool's description).
pub fn tools() -> Value {
    static TOOLS: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
    TOOLS
        .get_or_init(|| {
            let contract: Value = serde_json::from_str(CONTRACT)
                .expect("the published tool contract is valid JSON (tested)");
            contract["tools"].clone()
        })
        .clone()
}

/// The bridge's tool contract as published (agent requester section 6): each tool's
/// name, title, description, inputSchema and outputSchema. `tools/list` serves it as it
/// is, so the published schemas and what the bridge lists are one source.
const CONTRACT: &str = include_str!("../docs/spec/v0.1/schemas/agent-tools.json");

/// For tests only, and absent from a normal build: a checker of the JSON Schema keywords
/// the contract uses, and only those. Any other keyword is an error, so the contract
/// cannot start relying on one that is not checked.
#[cfg(any(test, feature = "test-support"))]
pub mod schema {
    use serde_json::Value;

    /// The checked keywords. `description` is an annotation and constrains nothing.
    pub const KEYWORDS: [&str; 9] = [
        "type",
        "properties",
        "required",
        "additionalProperties",
        "items",
        "enum",
        "const",
        "oneOf",
        "description",
    ];

    /// The outputSchema of `tool` in the contract.
    pub fn output(tool: &str) -> Value {
        super::tools()
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == tool)
            .unwrap_or_else(|| panic!("no tool {tool}"))["outputSchema"]
            .clone()
    }

    /// Every keyword used anywhere in `schema`.
    pub fn keywords(schema: &Value, found: &mut std::collections::BTreeSet<String>) {
        let Some(object) = schema.as_object() else {
            return;
        };
        for (key, value) in object {
            found.insert(key.clone());
            match key.as_str() {
                "properties" => {
                    for sub in value.as_object().into_iter().flat_map(|p| p.values()) {
                        keywords(sub, found);
                    }
                }
                "items" | "additionalProperties" => keywords(value, found),
                "oneOf" => {
                    for sub in value.as_array().into_iter().flatten() {
                        keywords(sub, found);
                    }
                }
                _ => {}
            }
        }
    }

    /// Whether `value` conforms to `schema`; the error says where it does not.
    pub fn check(schema: &Value, value: &Value, at: &str) -> Result<(), String> {
        let s = schema
            .as_object()
            .ok_or(format!("{at}: the schema is not an object"))?;
        if let Some(k) = s.keys().find(|k| !KEYWORDS.contains(&k.as_str())) {
            return Err(format!("{at}: keyword {k} is outside the checked subset"));
        }
        if let Some(t) = s.get("type") {
            let fits = match t.as_str() {
                Some("object") => value.is_object(),
                Some("array") => value.is_array(),
                Some("string") => value.is_string(),
                Some("integer") => value.is_i64() || value.is_u64(),
                Some("number") => value.is_number(),
                Some("boolean") => value.is_boolean(),
                Some("null") => value.is_null(),
                _ => return Err(format!("{at}: type {t} is not checked")),
            };
            if !fits {
                return Err(format!("{at}: {value} is not of type {t}"));
            }
        }
        if let Some(c) = s.get("const") {
            if value != c {
                return Err(format!("{at}: {value} is not {c}"));
            }
        }
        if let Some(e) = s.get("enum") {
            if !e.as_array().is_some_and(|e| e.contains(value)) {
                return Err(format!("{at}: {value} is not one of {e}"));
            }
        }
        if let Some(object) = value.as_object() {
            for name in s
                .get("required")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let name = name.as_str().unwrap_or_default();
                if !object.contains_key(name) {
                    return Err(format!("{at}: {name} is missing"));
                }
            }
            let properties = s.get("properties").and_then(Value::as_object);
            for (key, field) in object {
                let at = format!("{at}.{key}");
                match (
                    properties.and_then(|p| p.get(key)),
                    s.get("additionalProperties"),
                ) {
                    (Some(sub), _) => check(sub, field, &at)?,
                    (None, Some(Value::Bool(false))) => {
                        return Err(format!("{at}: not allowed here"))
                    }
                    (None, None | Some(Value::Bool(true))) => {}
                    (None, Some(sub)) => check(sub, field, &at)?,
                }
            }
        }
        if let (Some(items), Some(array)) = (s.get("items"), value.as_array()) {
            for (i, item) in array.iter().enumerate() {
                check(items, item, &format!("{at}[{i}]"))?;
            }
        }
        if let Some(branches) = s.get("oneOf").and_then(Value::as_array) {
            let matched = branches
                .iter()
                .filter(|b| check(b, value, at).is_ok())
                .count();
            if matched != 1 {
                return Err(format!(
                    "{at}: {value} matches {matched} of the oneOf branches, not one"
                ));
            }
        }
        Ok(())
    }
}

fn server_info() -> Value {
    json!({ "name": "agent-inbox-bridge", "version": env!("CARGO_PKG_VERSION") })
}

fn error(id: Value, code: i64, message: &str, data: Option<Value>) -> Value {
    let mut e = json!({ "code": code, "message": message });
    if let Some(data) = data {
        e["data"] = data;
    }
    json!({ "jsonrpc": "2.0", "id": id, "error": e })
}

fn ok(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

impl Mcp {
    /// Handles one line from the client; returns the line to answer with, if any.
    pub fn handle(&mut self, line: &str, upstream: &mut impl Upstream) -> Option<Value> {
        // A repeated key is a parse error too (protocol 5.1 L4).
        let Some(message) = crate::envelope::strict_json(line.as_bytes()) else {
            return Some(error(Value::Null, -32700, "Parse error", None));
        };
        let Some(object) = message.as_object() else {
            return Some(error(Value::Null, -32600, "Invalid Request", None));
        };
        if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            return Some(error(Value::Null, -32600, "Invalid Request", None));
        }
        let method = object.get("method").and_then(Value::as_str);
        let id = match object.get("id") {
            // A notification: never answered (Base Protocol, notifications). The ones a
            // client may send (initialized, cancelled) need nothing from the bridge:
            // every call is answered at once.
            None => return None,
            Some(id @ (Value::String(_) | Value::Number(_))) => id.clone(),
            // Request IDs MUST NOT be null (Base Protocol, requests).
            Some(_) => return Some(error(Value::Null, -32600, "Invalid Request", None)),
        };
        let Some(method) = method else {
            return Some(error(id, -32600, "Invalid Request", None));
        };
        let empty = Map::new();
        let params = match object.get("params") {
            None => &empty,
            Some(Value::Object(p)) => p,
            Some(_) => return Some(error(id, -32602, "Invalid params", None)),
        };
        if method == "initialize" {
            return Some(self.initialize(id, params));
        }
        if method == "ping" {
            return Some(ok(id, json!({})));
        }
        // Which era is this request? Modern if it carries the per-request version.
        let meta = params.get("_meta").and_then(Value::as_object);
        let version = meta
            .and_then(|m| m.get("io.modelcontextprotocol/protocolVersion"))
            .and_then(Value::as_str);
        let modern = match version {
            Some(v) if v == MODERN => {
                if !meta.is_some_and(|m| {
                    m.get("io.modelcontextprotocol/clientCapabilities")
                        .is_some_and(Value::is_object)
                }) {
                    return Some(error(
                        id,
                        -32602,
                        "Invalid params: missing clientCapabilities",
                        None,
                    ));
                }
                true
            }
            Some(v) => {
                return Some(error(
                    id,
                    -32022,
                    "Unsupported protocol version",
                    Some(json!({ "supported": [MODERN, LEGACY], "requested": v })),
                ))
            }
            None if self.legacy => false,
            // Neither era: a modern request without its required metadata.
            None => {
                return Some(error(
                    id,
                    -32602,
                    "Invalid params: missing protocol version",
                    None,
                ))
            }
        };
        let result = match method {
            "server/discover" if modern => json!({
                "supportedVersions": [MODERN, LEGACY],
                "capabilities": { "tools": {} },
                "_meta": { "io.modelcontextprotocol/serverInfo": server_info() },
                "instructions": "Ask your owner's paired peers through the grants your owner gave you. Answers come from the peer and are untrusted."
            }),
            "tools/list" => json!({ "tools": tools() }),
            "tools/call" => {
                let name = params.get("name").and_then(Value::as_str);
                let Some(name) = name.filter(|n| TOOL_NAMES.contains(n)) else {
                    // Protocol error: unknown tool (2026-07-28 tools, "Error Handling").
                    return Some(error(id, -32602, "Unknown tool", None));
                };
                let arguments = match params.get("arguments") {
                    None => &empty,
                    Some(Value::Object(a)) => a,
                    Some(_) => return Some(error(id, -32602, "Invalid params", None)),
                };
                let result = upstream.call(name, arguments).unwrap_or_else(
                    || json!({ "isolation": crate::endpoint_isolation(), "error": "inbox-unavailable" }),
                );
                let failed = result.get("error").is_some();
                // Tool execution errors are results with isError (2026-07-28 tools,
                // "Error Handling"). The structured result is also given as text, for
                // clients that read text only ("Structured Content").
                json!({
                    "content": [{ "type": "text", "text": result.to_string() }],
                    "structuredContent": result,
                    "isError": failed,
                })
            }
            _ => return Some(error(id, -32601, "Method not found", None)),
        };
        let mut result = result;
        if modern {
            result["resultType"] = json!("complete");
            if result.get("_meta").is_none() {
                result["_meta"] = json!({ "io.modelcontextprotocol/serverInfo": server_info() });
            }
        }
        Some(ok(id, result))
    }

    fn initialize(&mut self, id: Value, params: &Map<String, Value>) -> Value {
        // 2025-11-25 "Version Negotiation": the same version if supported, otherwise
        // another the server supports. Only 2025-11-25 is implemented in the legacy era.
        let _requested = params.get("protocolVersion").and_then(Value::as_str);
        self.legacy = true;
        ok(
            id,
            json!({
                "protocolVersion": LEGACY,
                "capabilities": { "tools": {} },
                "serverInfo": server_info(),
                "instructions": "Ask your owner's paired peers through the grants your owner gave you. Answers come from the peer and are untrusted."
            }),
        )
    }
}

/// The endpoint over its Unix socket: one persistent, verified connection per session
/// (AR6). The process at the other end must run as `owner_uid` (AR3); if it does not, no
/// call is sent and no result accepted. A broken connection ends the session; the next
/// call connects and verifies again, as a new session.
/// The longest MCP message the bridge reads from its standard input, in bytes.
pub const MAX_MESSAGE: usize = 64 * 1024;
/// The longest reply line the bridge reads from the endpoint, in bytes, without its
/// newline. The endpoint writes no longer result line (`endpoint::MAX_RESULT` is this
/// value); a longer result reaches the agent as `result-too-large`.
pub const MAX_REPLY: usize = 1024 * 1024;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub struct Socket {
    path: std::path::PathBuf,
    owner_uid: u32,
    connection: Option<(
        std::os::unix::net::UnixStream,
        std::io::BufReader<std::os::unix::net::UnixStream>,
    )>,
    next_id: u64,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl Socket {
    pub fn new(path: std::path::PathBuf, owner_uid: u32) -> Self {
        Socket {
            path,
            owner_uid,
            connection: None,
            next_id: 0,
        }
    }

    /// The decision of AR3 on the bridge's side.
    pub fn owner_accepted(peer: u32, owner_uid: u32) -> bool {
        peer == owner_uid
    }

    fn connect(&mut self) -> Option<()> {
        if self.connection.is_some() {
            return Some(());
        }
        let stream = std::os::unix::net::UnixStream::connect(&self.path).ok()?;
        let peer = crate::endpoint::peer_uid(&stream).ok()?;
        if !Self::owner_accepted(peer, self.owner_uid) {
            return None;
        }
        let reader = std::io::BufReader::new(stream.try_clone().ok()?);
        self.connection = Some((stream, reader));
        Some(())
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl Upstream for Socket {
    fn call(&mut self, tool: &str, arguments: &Map<String, Value>) -> Option<Value> {
        self.connect()?;
        self.next_id += 1;
        let id = self.next_id;
        let mut line = json!({ "id": id, "tool": tool, "arguments": arguments }).to_string();
        line.push('\n');
        let answered = (|| {
            let (out, input) = self.connection.as_mut()?;
            out.write_all(line.as_bytes()).ok()?;
            out.flush().ok()?;
            // A reply that is longer, not text or missing ends the session.
            let crate::lines::LineRead::Line(reply) =
                crate::lines::read_line_within(input, MAX_REPLY).ok()?
            else {
                return None;
            };
            let reply: Value = serde_json::from_str(&reply).ok()?;
            (reply["id"] == json!(id)).then(|| reply["result"].clone())
        })();
        if answered.is_none() {
            // The session has ended (AR6): its handles are gone.
            self.connection = None;
        }
        answered
    }
}

/// Runs the bridge until its input ends. A message longer than [`MAX_MESSAGE`] gets one
/// JSON-RPC error (`Invalid Request`, no id: none was read) and ends the bridge, without
/// reading the rest of it; so does input that is not UTF-8, without an answer, as before.
pub fn run(mut input: impl BufRead, mut output: impl Write, upstream: &mut impl Upstream) {
    use crate::lines::{read_line_within, LineRead};
    let mut mcp = Mcp::default();
    loop {
        let line = match read_line_within(&mut input, MAX_MESSAGE) {
            Ok(LineRead::Line(line)) => line,
            Ok(LineRead::TooLong) => {
                let message = format!("Invalid Request: longer than {MAX_MESSAGE} bytes");
                let mut text = error(Value::Null, -32600, &message, None).to_string();
                text.push('\n');
                let _ = output.write_all(text.as_bytes());
                let _ = output.flush();
                return;
            }
            _ => return,
        };
        if line.trim().is_empty() {
            continue;
        }
        if let Some(reply) = mcp.handle(&line, upstream) {
            // serde_json escapes every newline inside strings: one message, one line.
            let mut text = reply.to_string();
            text.push('\n');
            if output.write_all(text.as_bytes()).is_err() || output.flush().is_err() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An MCP message with a repeated key is a parse error (5.1 L4), with no id.
    #[test]
    fn a_message_with_a_repeated_key_is_a_parse_error() {
        let mut mcp = Mcp::default();
        let mut up = Recorded::default();
        let repeated = r#"{"jsonrpc":"2.0","id":1,"id":2,"method":"ping"}"#;
        let reply = mcp.handle(repeated, &mut up).unwrap();
        assert_eq!(reply["error"]["code"], -32700);
        assert_eq!(reply["id"], Value::Null);
        assert!(up.0.is_empty());
    }

    /// Mutation (#49): the MCP handler never panics on a mutated message, and whatever it
    /// answers is one JSON-RPC 2.0 object.
    #[test]
    fn mutated_messages_are_handled_without_panic() {
        use crate::mutate::{each_case, mutate_bytes, mutate_value};
        let seeds = [
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "_meta": meta(), "name": "inbox_grants", "arguments": {} } }),
            json!({ "jsonrpc": "2.0", "id": "a", "method": "initialize", "params": { "protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": { "name": "x", "version": "0" } } }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": { "_meta": meta() } }),
        ];
        each_case(
            "bridge::Mcp::handle",
            0xE4,
            std::time::Duration::from_secs(1),
            |rng, n| {
                let mut mcp = Mcp::default();
                let mut up = Recorded(
                    Vec::new(),
                    Some(json!({ "isolation": "none", "grants": [] })),
                );
                let seed = &seeds[n % seeds.len()];
                for line in [
                    mutate_value(rng, seed).to_string(),
                    String::from_utf8_lossy(&mutate_bytes(rng, seed.to_string().as_bytes()))
                        .into_owned(),
                ] {
                    if let Some(reply) = mcp.handle(&line, &mut up) {
                        assert_eq!(reply["jsonrpc"], "2.0", "{reply}");
                    }
                }
            },
        );
    }

    #[derive(Default)]
    struct Recorded(Vec<(String, Value)>, Option<Value>);

    impl Upstream for Recorded {
        fn call(&mut self, tool: &str, arguments: &Map<String, Value>) -> Option<Value> {
            self.0
                .push((tool.to_owned(), Value::Object(arguments.clone())));
            self.1.clone()
        }
    }

    fn meta() -> Value {
        json!({
            "io.modelcontextprotocol/protocolVersion": MODERN,
            "io.modelcontextprotocol/clientCapabilities": {}
        })
    }

    fn line(v: Value) -> String {
        v.to_string()
    }

    #[test]
    fn modern_requests_need_their_metadata() {
        let mut mcp = Mcp::default();
        let mut up = Recorded::default();
        let discover = mcp
            .handle(&line(json!({ "jsonrpc": "2.0", "id": 1, "method": "server/discover", "params": { "_meta": meta() } })), &mut up)
            .unwrap();
        assert_eq!(discover["result"]["resultType"], "complete");
        assert_eq!(
            discover["result"]["supportedVersions"],
            json!([MODERN, LEGACY])
        );
        assert_eq!(discover["result"]["capabilities"], json!({ "tools": {} }));
        let missing = mcp
            .handle(
                &line(json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" })),
                &mut up,
            )
            .unwrap();
        assert_eq!(missing["error"]["code"], -32602);
        let no_caps = mcp
            .handle(
                &line(json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list",
                "params": { "_meta": { "io.modelcontextprotocol/protocolVersion": MODERN } } })),
                &mut up,
            )
            .unwrap();
        assert_eq!(no_caps["error"]["code"], -32602);
        let old = mcp
            .handle(&line(json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/list",
                "params": { "_meta": { "io.modelcontextprotocol/protocolVersion": "1900-01-01", "io.modelcontextprotocol/clientCapabilities": {} } } })), &mut up)
            .unwrap();
        assert_eq!(old["error"]["code"], -32022);
        assert_eq!(
            old["error"]["data"],
            json!({ "supported": [MODERN, LEGACY], "requested": "1900-01-01" })
        );
        assert!(up.0.is_empty(), "nothing reached the endpoint");
    }

    #[test]
    fn the_tool_list_is_exactly_three_and_fixed() {
        let mut mcp = Mcp::default();
        let mut up = Recorded::default();
        let list = |mcp: &mut Mcp, up: &mut Recorded| {
            mcp.handle(&line(json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": { "_meta": meta() } })), up)
                .unwrap()
        };
        let first = list(&mut mcp, &mut up);
        let names: Vec<&str> = first["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, TOOL_NAMES);
        assert_eq!(
            list(&mut mcp, &mut up)["result"]["tools"],
            first["result"]["tools"]
        );
    }

    /// The tool list is the published contract, outputSchema included, in both
    /// versions the bridge speaks: one source for what is published and what is listed.
    #[test]
    fn the_tool_list_is_the_published_contract() {
        let contract: Value = serde_json::from_str(CONTRACT).unwrap();
        assert_eq!(tools(), contract["tools"]);
        for tool in tools().as_array().unwrap() {
            let keys: Vec<&str> = tool
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect();
            assert_eq!(
                keys,
                [
                    "description",
                    "inputSchema",
                    "name",
                    "outputSchema",
                    "title"
                ],
                "{tool}"
            );
        }
        let mut mcp = Mcp::default();
        let mut up = Recorded::default();
        let modern = mcp
            .handle(&line(json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": { "_meta": meta() } })), &mut up)
            .unwrap();
        assert_eq!(modern["result"]["tools"], tools());
        let mut legacy = Mcp::default();
        legacy
            .handle(&line(json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": { "protocolVersion": LEGACY, "capabilities": {}, "clientInfo": { "name": "c", "version": "1" } } })), &mut up)
            .unwrap();
        let _ = legacy.handle(
            &line(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })),
            &mut up,
        );
        let old = legacy
            .handle(
                &line(json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" })),
                &mut up,
            )
            .unwrap();
        assert_eq!(old["result"]["tools"], tools());
        assert!(up.0.is_empty(), "nothing reached the endpoint");
    }

    /// The contract uses only the keywords the checker checks.
    #[test]
    fn the_contract_uses_only_checked_keywords() {
        let mut found = std::collections::BTreeSet::new();
        for tool in tools().as_array().unwrap() {
            schema::keywords(&tool["inputSchema"], &mut found);
            schema::keywords(&tool["outputSchema"], &mut found);
        }
        let outside: Vec<&String> = found
            .iter()
            .filter(|k| !schema::KEYWORDS.contains(&k.as_str()))
            .collect();
        assert!(outside.is_empty(), "{outside:?}");
        assert!(found.contains("oneOf") && found.contains("additionalProperties"));
    }

    /// The checker's negative controls: what it must refuse, it refuses.
    #[test]
    fn the_schema_checker_refuses_what_does_not_conform() {
        let grants = schema::output("inbox_grants");
        let good = json!({ "isolation": "none", "grants": [] });
        assert_eq!(schema::check(&grants, &good, "$"), Ok(()));
        for (bad, why) in [
            (
                json!({ "isolation": "none", "grants": [], "extra": 1 }),
                "an extra field",
            ),
            (json!({ "isolation": "none" }), "a missing field"),
            (
                json!({ "isolation": "none", "grants": "none" }),
                "a wrong type",
            ),
            (
                json!({ "isolation": "partly", "grants": [] }),
                "a value outside the enum",
            ),
            (
                json!({ "isolation": "none", "error": "unknown-handle" }),
                "an error code not of this tool",
            ),
            (
                json!({ "isolation": "none", "grants": [], "error": "invalid-call" }),
                "both branches' fields",
            ),
        ] {
            assert!(
                schema::check(&grants, &bad, "$").is_err(),
                "{why} was accepted"
            );
        }
        let unknown = json!({ "type": "string", "pattern": "^x$" });
        assert!(schema::check(&unknown, &json!("x"), "$")
            .unwrap_err()
            .contains("outside the checked subset"));
    }

    /// The bridge's own result when the inbox cannot be reached fits every tool.
    #[test]
    fn the_bridge_unavailable_result_fits_every_tool() {
        let unavailable =
            json!({ "isolation": crate::endpoint_isolation(), "error": "inbox-unavailable" });
        for name in TOOL_NAMES {
            assert_eq!(
                schema::check(&schema::output(name), &unavailable, name),
                Ok(())
            );
        }
    }

    #[test]
    fn tool_calls_are_forwarded_and_others_refused() {
        let mut mcp = Mcp::default();
        let mut up = Recorded(
            Vec::new(),
            Some(json!({ "isolation": "none", "grants": [] })),
        );
        let call = |name: &str| {
            json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/call",
            "params": { "_meta": meta(), "name": name, "arguments": {} } })
        };
        let r = mcp.handle(&line(call("inbox_grants")), &mut up).unwrap();
        assert_eq!(r["result"]["isError"], false);
        assert_eq!(r["result"]["structuredContent"]["isolation"], "none");
        assert_eq!(r["result"]["content"][0]["type"], "text");
        for name in ["approve", "send", "revoke", "pair", "shell", "quit"] {
            let r = mcp.handle(&line(call(name)), &mut up).unwrap();
            assert_eq!(r["error"]["code"], -32602, "{name}");
        }
        assert_eq!(up.0.len(), 1, "only the tool reached the endpoint");
        // The endpoint gone: a tool execution error, inbox-unavailable.
        let mut gone = Recorded::default();
        let r = mcp.handle(&line(call("inbox_grants")), &mut gone).unwrap();
        assert_eq!(r["result"]["isError"], true);
        assert_eq!(
            r["result"]["structuredContent"]["error"],
            "inbox-unavailable"
        );
    }

    #[test]
    fn a_legacy_client_initializes_first() {
        let mut mcp = Mcp::default();
        let mut up = Recorded(
            Vec::new(),
            Some(json!({ "isolation": "none", "grants": [] })),
        );
        let before = mcp
            .handle(
                &line(json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" })),
                &mut up,
            )
            .unwrap();
        assert!(
            before.get("error").is_some(),
            "no legacy semantics before initialize"
        );
        let init = mcp
            .handle(&line(json!({ "jsonrpc": "2.0", "id": 2, "method": "initialize",
                "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "c", "version": "1" } } })), &mut up)
            .unwrap();
        assert_eq!(init["result"]["protocolVersion"], LEGACY);
        assert_eq!(init["result"]["capabilities"], json!({ "tools": {} }));
        assert!(mcp
            .handle(
                &line(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })),
                &mut up
            )
            .is_none());
        let list = mcp
            .handle(
                &line(json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list" })),
                &mut up,
            )
            .unwrap();
        assert_eq!(list["result"]["tools"].as_array().unwrap().len(), 3);
        assert!(
            list["result"].get("resultType").is_none(),
            "legacy results as in 2025-11-25"
        );
    }

    #[test]
    fn malformed_messages_get_json_rpc_errors() {
        let mut mcp = Mcp::default();
        let mut up = Recorded::default();
        assert_eq!(
            mcp.handle("not json", &mut up).unwrap()["error"]["code"],
            -32700
        );
        assert_eq!(
            mcp.handle(
                &line(json!({ "jsonrpc": "2.0", "id": null, "method": "ping" })),
                &mut up
            )
            .unwrap()["error"]["code"],
            -32600
        );
        assert_eq!(
            mcp.handle(
                &line(json!({ "jsonrpc": "1.0", "id": 1, "method": "ping" })),
                &mut up
            )
            .unwrap()["error"]["code"],
            -32600
        );
        assert_eq!(
            mcp.handle(&line(json!({ "jsonrpc": "2.0", "id": 1, "method": "resources/list", "params": { "_meta": meta() } })), &mut up).unwrap()["error"]["code"],
            -32601
        );
    }

    #[test]
    fn output_is_one_line_per_message() {
        let mut up = Recorded(
            Vec::new(),
            Some(
                json!({ "isolation": "none", "status": "answered", "untrusted": true,
            "statements": [{ "text": "line one\nline two", "provenance": {} }] }),
            ),
        );
        let input = format!(
            "{}\n\n{}\n",
            line(json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" })),
            line(
                json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": { "_meta": meta(), "name": "inbox_answer", "arguments": { "handle": "h" } } })
            )
        );
        let mut out = Vec::new();
        run(input.as_bytes(), &mut out, &mut up);
        let text = String::from_utf8(out).unwrap();
        assert_eq!(text.lines().count(), 2);
        for l in text.lines() {
            serde_json::from_str::<Value>(l).unwrap();
        }
    }

    /// A message over the limit gets one JSON-RPC error and ends the bridge; nothing after
    /// it is read or answered, and nothing of it reaches the endpoint. One at the limit is
    /// handled.
    #[test]
    fn a_message_over_the_limit_ends_the_bridge() {
        let ping = |id: u32| line(json!({ "jsonrpc": "2.0", "id": id, "method": "ping" }));
        let pad = |n: usize| " ".repeat(n);
        let first = ping(1);
        let at_limit = format!("{}{}", ping(2), pad(MAX_MESSAGE - ping(2).len()));
        let over = format!("{}{}", ping(3), pad(MAX_MESSAGE + 1 - ping(3).len()));
        let input = format!("{first}\n{at_limit}\n{over}\n{}\n", ping(4));
        let mut up = Recorded::default();
        let mut out = Vec::new();
        run(input.as_bytes(), &mut out, &mut up);
        let replies: Vec<Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(replies.len(), 3, "{replies:?}");
        assert_eq!(
            (replies[0]["id"].clone(), replies[1]["id"].clone()),
            (json!(1), json!(2))
        );
        assert_eq!(replies[2]["id"], Value::Null);
        assert_eq!(replies[2]["error"]["code"], -32600);
        assert!(up.0.is_empty());
    }

    /// The endpoint's reply is read only up to MAX_REPLY: a longer one, though valid, ends
    /// the session (`inbox-unavailable` to the agent) without being read to its end. The
    /// stand-in endpoint writes a finite, valid reply of 8 MiB with a write timeout, so a
    /// reader without the limit gets a result and fails the test instead of hanging; and
    /// the stand-in cannot write all of it, because the bridge stops reading.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_reply_over_the_limit_ends_the_session() {
        use std::io::{Read as _, Write as _};
        use std::os::unix::fs::DirBuilderExt as _;
        // A fresh private directory, created exclusively (an existing one fails the test,
        // and nothing is removed that this test did not create). Short, for the socket
        // path's limit.
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("br{}-{n}", std::process::id()));
        std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        let path = dir.join("s");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let total = 8 * MAX_REPLY;
        let endpoint = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let limit = Some(std::time::Duration::from_secs(10));
            stream.set_read_timeout(limit).unwrap();
            stream.set_write_timeout(limit).unwrap();
            let mut byte = [0u8; 1];
            while stream.read(&mut byte).unwrap_or(0) == 1 && byte[0] != b'\n' {}
            let head = br#"{"id":1,"result":{"pad":""#;
            let tail = b"\"}}\n";
            let mut reply = Vec::with_capacity(total);
            reply.extend_from_slice(head);
            reply.resize(total - tail.len(), b'x');
            reply.extend_from_slice(tail);
            let mut written = 0usize;
            for piece in reply.chunks(64 * 1024) {
                if stream.write_all(piece).is_err() {
                    break;
                }
                written += piece.len();
            }
            written
        });
        let uid = unsafe { libc::geteuid() };
        let mut socket = Socket::new(path, uid);
        let got = socket.call("inbox_grants", &Map::new());
        let connected = socket.connection.is_some();
        drop(socket);
        let written = endpoint.join().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(got, None, "a reply over the limit was taken");
        assert!(!connected, "the session was not ended");
        assert!(
            written < total,
            "the bridge read the whole {total}-byte reply"
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn the_bridge_accepts_only_the_expected_owner() {
        assert!(Socket::owner_accepted(1000, 1000));
        assert!(!Socket::owner_accepted(1001, 1000));
        assert!(!Socket::owner_accepted(0, 1000));
    }
}
