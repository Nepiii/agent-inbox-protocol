#!/usr/bin/env python3
"""Checks the synthetic examples of the versioned spec against the claims the spec makes.

Proves only that the examples are consistent with the written contract. It proves
nothing about an implementation (none exists yet).
"""
import hashlib
from datetime import datetime, timedelta
import json
import pathlib
import re
import sys

root = pathlib.Path(__file__).resolve().parent.parent / "docs" / "spec"
errors = []


def check(cond, msg):
    if not cond:
        errors.append(msg)


# The JSON Schema keywords the published tool schemas may use (schemas/agent-tools.json),
# and the shape each keyword's value must have. The bridge's own checker supports exactly
# these, so a schema using anything else, or a malformed value, is refused.
SCHEMA_TYPES = {"object", "array", "string", "integer", "boolean"}
SCHEMA_KEYWORDS = {"type", "properties", "required", "additionalProperties", "items", "enum", "const", "oneOf",
                   "description"}  # description: an annotation only, with no effect on conformance


def schema_problems(schema, where):
    """Unsupported keywords and malformed keyword values, anywhere in the schema."""
    if not isinstance(schema, dict):
        return [f"{where}: not a schema object"]
    found = [f"{where}: unsupported keyword {k!r}" for k in schema if k not in SCHEMA_KEYWORDS]
    if "description" in schema and not (isinstance(schema["description"], str) and schema["description"]):
        found.append(f"{where}: description must be a non-empty string")
    if "type" in schema and schema["type"] not in SCHEMA_TYPES:
        found.append(f"{where}: type must be one of {sorted(SCHEMA_TYPES)}")
    if "properties" in schema:
        if not isinstance(schema["properties"], dict):
            found.append(f"{where}: properties must be an object")
        else:
            for k, sub in schema["properties"].items():
                found += schema_problems(sub, f"{where}.properties.{k}")
    if "required" in schema:
        req = schema["required"]
        if not (isinstance(req, list) and all(isinstance(r, str) for r in req) and len(set(req)) == len(req)):
            found.append(f"{where}: required must be a list of distinct names")
        elif isinstance(schema.get("properties"), dict) and not set(req) <= set(schema["properties"]):
            found.append(f"{where}: required names a property it does not define")
    if "additionalProperties" in schema:
        extra = schema["additionalProperties"]
        if isinstance(extra, dict):
            found += schema_problems(extra, f"{where}.additionalProperties")
        elif extra is not False and extra is not True:
            found.append(f"{where}: additionalProperties must be true, false or a schema")
    if "items" in schema:
        found += schema_problems(schema["items"], f"{where}.items")
    if "enum" in schema:
        if not (isinstance(schema["enum"], list) and schema["enum"]
                and all(isinstance(e, str) for e in schema["enum"]) and len(set(schema["enum"])) == len(schema["enum"])):
            found.append(f"{where}: enum must be a non-empty list of distinct strings")
    if "const" in schema and not isinstance(schema["const"], (str, bool)):
        found.append(f"{where}: const must be a string or a boolean")
    if "oneOf" in schema:
        if not (isinstance(schema["oneOf"], list) and schema["oneOf"]):
            found.append(f"{where}: oneOf must be a non-empty list")
        else:
            for i, sub in enumerate(schema["oneOf"]):
                found += schema_problems(sub, f"{where}.oneOf[{i}]")
    return found


def same(a, b):
    """JSON equality: a boolean never equals a number (in Python, True == 1)."""
    return type(a) is type(b) and a == b


def conforms(schema, value):
    """Whether value conforms to a schema that passed schema_problems (oneOf: exactly one)."""
    t = schema.get("type")
    kinds = {"object": dict, "array": list, "string": str, "boolean": bool}
    if t == "integer" and not (isinstance(value, int) and not isinstance(value, bool)):
        return False
    if t in kinds and not (type(value) is kinds[t]):
        return False
    if "const" in schema and not same(value, schema["const"]):
        return False
    if "enum" in schema and not any(same(value, e) for e in schema["enum"]):
        return False
    if isinstance(value, dict):
        if any(k not in value for k in schema.get("required", [])):
            return False
        props, extra = schema.get("properties", {}), schema.get("additionalProperties", True)
        for k, v in value.items():
            if k in props:
                if not conforms(props[k], v):
                    return False
            elif extra is False or (isinstance(extra, dict) and not conforms(extra, v)):
                return False
    if isinstance(value, list) and "items" in schema:
        if not all(conforms(schema["items"], v) for v in value):
            return False
    if "oneOf" in schema and sum(conforms(s, value) for s in schema["oneOf"]) != 1:
        return False
    return True


# Results the contract must accept or refuse, whatever the examples hold: the error branches
# (only inbox_ask's invalid-input may name an input, and need not).
CONTRACT_CASES = [
    ("inbox_ask", {"isolation": "none", "error": "invalid-input", "input": "item"}, True),
    ("inbox_ask", {"isolation": "none", "error": "invalid-input"}, True),
    ("inbox_ask", {"isolation": "none", "error": "not-permitted"}, True),
    ("inbox_ask", {"isolation": "none", "error": "not-permitted", "input": "item"}, False),
    ("inbox_answer", {"isolation": "none", "error": "unknown-handle"}, True),
    ("inbox_answer", {"isolation": "none", "error": "not-permitted"}, True),
    ("inbox_grants", {"isolation": "none", "error": "not-permitted"}, True),
    ("inbox_grants", {"isolation": "none", "error": "unknown-handle"}, False),
    ("inbox_answer", {"isolation": "none", "error": "invalid-input", "input": "item"}, False),
    ("inbox_grants", {"isolation": "none", "error": "inbox-unavailable", "input": "item"}, False),
    ("inbox_answer", {"isolation": "none", "status": "answered", "untrusted": 1, "statements": []}, False),
]


def canonical(obj):
    # Equals RFC 8785 (JCS) for these examples: string and object values only.
    return json.dumps(obj, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode()


versions = sorted(p for p in root.iterdir() if p.is_dir())
check(versions, "no spec version found")
for v in versions:
    ex = {p.stem: json.loads(p.read_text()) for p in sorted((v / "examples").glob("*.json"))}
    for name in ("invite", "acceptance", "fact", "rules", "request", "reply", "refusal",
                 "approval-record", "relay-view", "alert", "templates", "agent-tools"):
        check(name in ex, f"{v.name}: missing example {name}.json")
    if errors:
        continue

    req = ex["request"]["content"]["body"]["message"]
    ext = req["metadata"]["urn:agent-inbox:v0:request"]
    check("urn:agent-inbox:v0:request" in req["extensions"], "request: extension not declared")
    check(set(ext) == {"type", "project", "createdAt", "expiresAt"}, "request: unexpected fields")
    check("from" not in json.dumps(ex["request"]), "request: carries a self-asserted sender")

    check(re.fullmatch(r"[A-Za-z0-9_-]{1,64}", req["messageId"]), "request: unusable request ID")
    created, expires = (datetime.fromisoformat(ext[k].replace("Z", "+00:00"))
                        for k in ("createdAt", "expiresAt"))
    check(timedelta(0) < expires - created <= timedelta(days=7), "request: validity out of bounds")

    task = ex["reply"]["content"]["body"]["task"]
    art = task["artifacts"][0]
    check("artifactId" in art, "reply: artifactId missing")
    prov = art["metadata"]["urn:agent-inbox:v0:reply"]["provenance"]
    check(prov and all({"source", "project", "recordedAt"} <= set(p) for p in prov),
          "reply: incomplete provenance")
    check(all(p["project"] == ext["project"] for p in prov), "reply: provenance outside project")
    check(task["metadata"]["urn:agent-inbox:v0:reply"]["inReplyTo"] == req["messageId"],
          "reply: inReplyTo does not match the request")

    # Approval binds to the exact reply: digest matches, and one changed character breaks it.
    rec = ex["approval-record"]
    check(rec["replySha256"] == hashlib.sha256(canonical(task)).hexdigest(),
          "approval-record: digest does not match reply")
    edited = json.loads(json.dumps(task))
    edited["artifacts"][0]["parts"][0]["text"] += "!"
    check(rec["replySha256"] != hashlib.sha256(canonical(edited)).hexdigest(),
          "approval-record: digest unchanged after an edit")

    # Refusal discloses nothing beyond the fixed shape.
    ref = ex["refusal"]["content"]["body"]["task"]
    check(set(ref) == {"id", "status", "metadata"}, "refusal: extra fields")
    check(ref["metadata"] == {"urn:agent-inbox:v0:reply": {
        "inReplyTo": ref["metadata"]["urn:agent-inbox:v0:reply"]["inReplyTo"],
        "outcome": "refused"}}, "refusal: not the uniform shape")

    # Relay view and alert contain nothing from the plaintext.
    secret_words = [ext["project"], ext["type"], req["messageId"], req["parts"][0]["text"],
                    art["parts"][0]["text"], prov[0]["source"], "agent_inbox", "urn:agent-inbox"]
    for name in ("relay-view", "alert"):
        blob = json.dumps(ex[name])
        for w in secret_words:
            check(w not in blob, f"{name}: contains plaintext {w!r}")
    check(ex["relay-view"]["type"] == "m.room.encrypted", "relay-view: wrong event type")
    check(set(ex["alert"]) == {"aip", "kind", "text"}, "alert: extra fields")

    check(all(r["decision"] in ("auto", "needs-approval", "refuse") for r in ex["rules"]),
          "rules: unknown decision")
    check(all({"project", "provenance"} <= set(f) for f in [ex["fact"]]), "fact: no scope/provenance")
    registered = {"fact.lookup", "billing.question", "activity.query"}
    answers = ex["fact"].get("answers")
    answers_ok = (isinstance(answers, list) and len(answers) > 0
                  and all(isinstance(a, str) and a in registered for a in answers))
    check(answers_ok, "fact: answers must be a non-empty list of registered request types")
    check(answers_ok and ext["type"] in answers,
          "fact: example fact does not answer the example request's type")

    # Agent requester interface (agent-requester.md): templates, grants, tool results.
    if "templates" in ex or "agent-tools" in ex:
        check({"templates", "agent-tools"} <= set(ex),
              "agent requester: templates.json and agent-tools.json come together")
    if {"templates", "agent-tools"} <= set(ex):
        kinds = {"choice", "date", "integer", "reference"}
        templates = {}
        for t in ex["templates"]:
            tid = t.get("id", "")
            templates[tid] = t
            check(re.fullmatch(r"[A-Za-z0-9_-]{1,64}", tid), f"template {tid!r}: unusable ID")
            check(set(t) == {"id", "type", "project", "text", "inputs", "validMinutes"},
                  f"template {tid}: unexpected fields")
            check(t.get("type") in registered, f"template {tid}: unregistered type")
            check(1 <= t.get("validMinutes", 0) <= 10080, f"template {tid}: validity out of bounds")
            placeholders = re.findall(r"\{([^{}]*)\}", t.get("text", ""))
            check(sorted(placeholders) == sorted(set(placeholders)) == sorted(t.get("inputs", {})),
                  f"template {tid}: placeholders and inputs differ (T2)")
            for name, spec in t.get("inputs", {}).items():
                check(spec.get("kind") in kinds, f"template {tid}: input {name} has no allowed kind (T1)")
                if spec.get("kind") == "reference":
                    check(1 <= spec.get("maxLength", 0) <= 64, f"template {tid}: reference too long")

        tools = ex["agent-tools"]
        for tool in ("inbox_grants", "inbox_ask", "inbox_answer"):
            check(tools[tool]["result"].get("isolation") in ("isolated", "none"),
                  f"{tool}: result does not state the isolation")
        check(set(tools) == {"inbox_grants", "inbox_ask", "inbox_answer"},
              "agent tools: exactly three tools")

        when = lambda s: datetime.fromisoformat(s.replace("Z", "+00:00"))
        grant = tools["inbox_grants"]["result"]["grants"][0]
        check(set(grant) == {"grant", "peer", "type", "project", "purpose", "templates",
                             "asksLeft", "expiresAt"}, "grant: unexpected fields")
        check(timedelta(0) < when(grant["expiresAt"]) - when(tools["inbox_grants"]["grantCreatedAt"])
              <= timedelta(hours=24), "grant: longer than 24 hours (G2)")
        check(0 <= grant["asksLeft"] <= tools["inbox_grants"]["maxAsks"] <= 50, "grant: asks out of bounds")
        for gt in grant["templates"]:
            t = templates.get(gt["id"])
            check(t is not None, f"grant: unknown template {gt['id']}")
            if t:
                check((t["type"], t["project"]) == (grant["type"], grant["project"]),
                      f"grant: template {gt['id']} has another type or project")
                check(gt["text"] == t["text"] and gt["inputs"] == t["inputs"],
                      f"grant: template {gt['id']} differs from templates.json")

        ask = tools["inbox_ask"]
        t = templates.get(ask["input"]["template"])
        check(ask["input"]["grant"] == grant["grant"], "ask: not under the listed grant")
        check(t is not None and t["id"] in [g["id"] for g in grant["templates"]],
              "ask: template not in the grant")
        if t:
            for name, value in ask["input"]["inputs"].items():
                spec = t["inputs"].get(name, {})
                check(spec.get("kind") != "choice" or value in spec.get("values", []),
                      f"ask: input {name} is not one of its choices")
            rendered = re.sub(r"\{([^{}]*)\}", lambda m: ask["input"]["inputs"][m.group(1)], t["text"])
            check(rendered == ask["questionSentToPeer"], "ask: question is not the filled-in template")
            check(when(ask["result"]["expiresAt"])
                  == min(when(ask["askedAt"]) + timedelta(minutes=t["validMinutes"]),
                         when(grant["expiresAt"])),
                  "ask: expiry is not the template's validity cut short to the grant's end (G3)")
        check(grant["purpose"] not in ask["questionSentToPeer"], "ask: purpose reaches the peer")
        check(set(ask["result"]) == {"isolation", "handle", "expiresAt"},
              "ask: result reveals more than the handle")
        check(ask["input"]["grant"] != ask["result"]["handle"], "ask: handle equals the grant ID")

        ans = tools["inbox_answer"]
        check(ans["input"]["handle"] == ask["result"]["handle"], "answer: not the ask's handle")
        res = ans["result"]
        check(set(res) == {"isolation", "status", "untrusted", "statements"} and res["untrusted"] is True,
              "answer: fields beyond text and provenance, or not marked untrusted (H4)")
        for s in res["statements"]:
            check(set(s) == {"text", "provenance"} and isinstance(s["text"], str)
                  and set(s["provenance"]) == {"source", "project", "recordedAt"}
                  and all(isinstance(v, str) for v in s["provenance"].values()),
                  "answer: a statement is not plain text and provenance (H4)")
            check(s["provenance"]["project"] == grant["project"], "answer: provenance outside the project")

    # The published tool contract (schemas/agent-tools.json): required wherever the agent
    # requester examples are. Exactly the three tools, each once and in full; only the
    # supported schema keywords, well formed; the examples and the contract cases conform.
    # Required, as the agent requester examples are (see the list above).
    contract = v / "schemas" / "agent-tools.json"
    published, unusable = {}, []
    unread = object()  # not the JSON value null, which is an ordinary malformed file
    try:
        wrapper = json.loads(contract.read_text())
    except (OSError, ValueError) as exc:
        wrapper = unread
        unusable.append(f"tool schemas: {contract.name} missing or not JSON ({exc.__class__.__name__})")
    if wrapper is not unread:
        tool_list = wrapper.get("tools") if isinstance(wrapper, dict) else None
        if not isinstance(wrapper, dict) or set(wrapper) != {"tools"} or not isinstance(tool_list, list):
            unusable.append("tool schemas: the file must be an object holding only a tools list")
        else:
            fields = {"name", "title", "description", "inputSchema", "outputSchema"}
            for i, t in enumerate(tool_list):
                if not (isinstance(t, dict) and set(t) == fields
                        and all(isinstance(t[k], str) for k in ("name", "title", "description"))):
                    unusable.append(f"tool schemas: tools[{i}] must have exactly {sorted(fields)}")
                    continue
                if t["name"] in published:
                    unusable.append(f"tool schemas: {t['name']} is listed twice")
                published[t["name"]] = t
                for part in ("inputSchema", "outputSchema"):
                    unusable += schema_problems(t[part], f"tool schemas: {t['name']}.{part}")
            if len(tool_list) != 3 or set(published) != {"inbox_grants", "inbox_ask", "inbox_answer"}:
                unusable.append("tool schemas: exactly the three tools, each once")
    for problem in unusable:
        check(False, problem)
    if not unusable:
        tools = ex["agent-tools"]
        for name in ("inbox_ask", "inbox_answer"):
            check(conforms(published[name]["inputSchema"], tools[name]["input"]),
                  f"tool schemas: the {name} example input does not conform")
        check(conforms(published["inbox_grants"]["inputSchema"], {}),
              "tool schemas: inbox_grants does not accept no input")
        for name in published:
            check(conforms(published[name]["outputSchema"], tools[name]["result"]),
                  f"tool schemas: the {name} example result does not conform")
        for name, value, accepted in CONTRACT_CASES:
            check(conforms(published[name]["outputSchema"], value) == accepted,
                  f"tool schemas: {name} {'refuses' if accepted else 'accepts'} {json.dumps(value)}")

for e in errors:
    print(f"spec examples: {e}", file=sys.stderr)
if not errors:
    print(f"spec examples: {len(versions)} version(s) consistent")
sys.exit(1 if errors else 0)
