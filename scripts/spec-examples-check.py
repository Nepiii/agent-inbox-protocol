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


def canonical(obj):
    # Equals RFC 8785 (JCS) for these examples: string and object values only.
    return json.dumps(obj, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode()


versions = sorted(p for p in root.iterdir() if p.is_dir())
check(versions, "no spec version found")
for v in versions:
    ex = {p.stem: json.loads(p.read_text()) for p in sorted((v / "examples").glob("*.json"))}
    for name in ("invite", "acceptance", "fact", "rules", "request", "reply", "refusal",
                 "approval-record", "relay-view", "alert"):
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

for e in errors:
    print(f"spec examples: {e}", file=sys.stderr)
if not errors:
    print(f"spec examples: {len(versions)} version(s) consistent")
sys.exit(1 if errors else 0)
