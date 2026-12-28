#!/usr/bin/env python3
"""The test vectors for a link's four messages (Decision 017, "First contact").

It shares no code with the program: it follows the decision's text, so the program's tests
compare two readings of it. All values are made up.

    python3 scripts/link-vectors.py            writes tests/vectors/link-messages-v1.json
    python3 scripts/link-vectors.py --check    exits 1 if the file is another one
"""

import base64
import hashlib
import hmac
import json
import pathlib
import sys

FILE = pathlib.Path(__file__).resolve().parent.parent / "tests/vectors/link-messages-v1.json"
LABELS = {k: "aip1/link/" + k for k in ("connect", "accept", "refuse", "room")}
FIELDS = ("relay", "owner", "owner_device", "owner_key", "owner_master", "link", "user",
          "device", "key", "master", "connect", "room", "digits", "question")
# Forms that were never released.
TWELVE = tuple(f for f in FIELDS if f not in ("owner_master", "master"))


def canonical(value):
    # RFC 8785, for the plain texts and small whole numbers used here.
    return json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":"))


def b64(raw, alphabet=base64.b64encode):
    return alphabet(raw).decode().rstrip("=")


def filled(byte, length=32):
    return bytes([byte]) * length


def part(text):
    raw = text.encode()
    return len(raw).to_bytes(4, "big") + raw


def mac_input(kind, message, fields=FIELDS, version=1, label=None):
    values = dict(message)
    if values["question"]:
        values["question"] = hashlib.sha256(values["question"].encode()).hexdigest()
    return part(label or LABELS[kind]) + bytes([version]) + b"".join(part(values[f]) for f in fields)


LINK = {
    "v": 1, "relay": "https://relay.example.org", "owner": "@sam:relay.example.org",
    "device": "SYNTHETICSAM", "key": b64(filled(1)), "master": b64(filled(3)),
    "link": "1" * 32,
    "secret": b64(filled(7), base64.urlsafe_b64encode), "invite": "",
    "until": "2030-03-17T17:46:40Z", "project": "payments-api", "from": "sam",
}
QUESTION = {"asked_at": "2030-03-10T17:46:40Z", "id": "3" * 32, "until": "2030-03-17T17:46:40Z",
            "text": "Can a refund be \"partial\"?\nAlso for día 2 😀?", "v": 1}


def message(kind, **changes):
    m = {"v": 1, "relay": LINK["relay"], "owner": LINK["owner"], "owner_device": LINK["device"],
         "owner_key": LINK["key"], "owner_master": LINK["master"], "link": LINK["link"],
         "user": "@ana:relay.example.org",
         "device": "SYNTHETICANA", "key": b64(filled(2)),
         "master": b64(filled(4)), "connect": "2" * 32,
         "room": "", "digits": "", "question": ""}
    if kind == "connect":
        m["digits"] = "0482"
    if kind == "room":
        m["room"] = "!synthetic:relay.example.org"
    m.update(changes)
    return m


def sealed(kind, m, **how):
    m["mac"] = b64(hmac.new(filled(7), mac_input(kind, m, **how), hashlib.sha256).digest(),
                   base64.urlsafe_b64encode)
    return m


def vectors():
    good, bad = [], []

    def valid(name, kind, m):
        good.append({"name": name, "kind": kind, "message": canonical(sealed(kind, m)),
                     "input": mac_input(kind, m).hex()})

    def invalid(name, kind, m):
        bad.append({"name": name, "kind": kind,
                    "message": m if isinstance(m, str) else canonical(m)})

    question = canonical(QUESTION)
    valid("a request with a first question", "connect", message("connect", question=question))
    valid("a request without one", "connect", message("connect"))
    for kind in ("accept", "refuse", "room"):
        valid(kind, kind, message(kind))

    # Changed after the proof was made: each field alone.
    other = {"relay": "https://other.example.org", "owner": "@bo:relay.example.org",
             "owner_device": "OTHER", "owner_key": b64(filled(9)),
             "owner_master": b64(filled(9)), "link": "4" * 32,
             "user": "@bo:relay.example.org", "device": "OTHER", "key": b64(filled(9)),
             "master": b64(filled(9)), "connect": "4" * 32, "digits": "0483", "question": ""}
    for field, value in other.items():
        m = sealed("connect", message("connect", question=question))
        m[field] = value
        invalid("changed: " + field, "connect", m)
    # A right proof by somebody who has the link, over names that are not this link's.
    for field in ("relay", "owner", "owner_device", "owner_key", "owner_master", "link"):
        invalid("made for another " + field, "connect",
                sealed("connect", message("connect", **{field: other[field]})))
    m = sealed("connect", message("connect"))
    m["question"] = question
    invalid("a question added", "connect", m)
    m = sealed("room", message("room"))
    m["room"] = "!other:relay.example.org"
    invalid("another room", "room", m)
    for kind, used in (("accept", "refuse"), ("refuse", "accept")):
        invalid("the %s used as %s" % (kind, used), used, sealed(kind, message(kind)))

    # Another encoding under the right key.
    m = message("connect")
    invalid("ten fields", "connect", sealed("connect", m, fields=TWELVE[:10]))
    invalid("twelve fields", "connect", sealed("connect", message("connect"), fields=TWELVE))
    turned = FIELDS[:3] + ("owner_master", "owner_key") + FIELDS[5:]
    invalid("the owner's two keys in the other order", "connect",
            sealed("connect", message("connect"), fields=turned))
    for field in ("owner_master", "master", "key"):
        short = message("connect", **{field: b64(filled(4))[:-1]})
        invalid("a shortened " + field, "connect", sealed("connect", short))
        m = sealed("connect", message("connect"))
        del m[field]
        invalid("without " + field, "connect", m)
    turned = ("owner",) + ("relay",) + FIELDS[2:]
    invalid("two fields in another order", "connect", sealed("connect", message("connect"), fields=turned))
    invalid("version 2 in the proof", "connect", sealed("connect", message("connect"), version=2))
    invalid("another label", "connect", sealed("connect", message("connect"), label="aip1/link/other"))
    m = message("connect", device="SYNTHETICANAX")
    sealed("connect", m)
    m["device"], m["connect"] = "SYNTHETICANA", "2" * 32
    invalid("the end of one field moved", "connect", m)

    # A right proof over a form that is not allowed.
    invalid("an accept with digits", "accept", sealed("accept", message("accept", digits="0482")))
    invalid("a request with a room", "connect", sealed("connect", message("connect", room="!s:relay.example.org")))
    invalid("a room without its ID", "room", sealed("room", message("room", room="")))
    for digits in ("", "482", "04820", "04a2", "٠٤٨٢"):
        invalid("digits: %r" % digits, "connect", sealed("connect", message("connect", digits=digits)))
    invalid("version 2", "connect", dict(sealed("connect", message("connect")), v=2))
    invalid("one member more", "connect", dict(sealed("connect", message("connect")), more=1))
    m = sealed("connect", message("connect"))
    del m["room"]
    invalid("one member less", "connect", m)
    text = canonical(sealed("connect", message("connect")))
    invalid("a member twice", "connect", text[:-1] + ',"digits":"0482"}')

    def asked(name, text):
        invalid("question: " + name, "connect", sealed("connect", message("connect", question=text)))

    asked("not canonical", json.dumps(QUESTION, ensure_ascii=False))
    asked("another order", '{"v":1,' + question[1:].replace(',"v":1}', "}"))
    asked("a member twice", question[:-1] + ',"v":1}')
    asked("one member more", canonical(dict(QUESTION, more=1)))
    asked("a day longer", canonical(dict(QUESTION, until="2030-03-18T17:46:40Z")))
    asked("parts of a second", canonical(dict(QUESTION, asked_at="2030-03-10T17:46:40.0Z")))
    asked("another type", canonical(dict(QUESTION, v="1")))
    asked("a control character", canonical(dict(QUESTION, text="a\tb")))
    asked("no text", canonical(dict(QUESTION, text="")))
    asked("2,001 characters", canonical(dict(QUESTION, text="a" * 2001)))
    asked("an ID in capitals", canonical(dict(QUESTION, id="A" * 32)))
    return {"about": "Made by scripts/link-vectors.py. Every value is made up.",
            "link": LINK, "valid": good, "invalid": bad}


def main():
    text = json.dumps(vectors(), ensure_ascii=False, indent=1) + "\n"
    if sys.argv[1:] == ["--check"]:
        if not FILE.exists() or FILE.read_text(encoding="utf-8") != text:
            sys.exit("%s is not what this program makes" % FILE)
    elif sys.argv[1:]:
        sys.exit(__doc__)
    else:
        FILE.parent.mkdir(exist_ok=True)
        FILE.write_text(text, encoding="utf-8")


if __name__ == "__main__":
    main()
