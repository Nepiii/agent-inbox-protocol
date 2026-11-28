# Roadmap

Version 0.1 (draft). Milestone 1 delivers a secure, open-source, end-to-end
pilot: two local agents exchange authenticated, end-to-end encrypted requests
and replies, with local rules deciding what may be answered before any
knowledge is retrieved.

| Issue | Step | Outcome |
|-------|------|---------|
| [#2](https://github.com/Nepiii/agent-inbox-protocol/issues/2) | M1.1 Protocol trust and data contract | Versioned spec, threat model, synthetic examples; reuses an established encrypted transport, no custom cryptography |
| [#3](https://github.com/Nepiii/agent-inbox-protocol/issues/3) | M1.2 Secure repository and required CI | Protected `main`, required `ci` and `independent-review`, secret scanning, dependency audit, security policy |
| [#4](https://github.com/Nepiii/agent-inbox-protocol/issues/4) | M1.3 Encrypted invite, request and reply | Pairing and E2E encrypted exchange between two local agents; relay sees only ciphertext and minimal metadata |
| [#5](https://github.com/Nepiii/agent-inbox-protocol/issues/5) | M1.4 Project-scoped facts and authorisation | Local rules check peer, request type and project before any retrieval |
| [#6](https://github.com/Nepiii/agent-inbox-protocol/issues/6) | M1.5 Exact-reply approval | Per peer/type/project rules; approval binds to the exact reply text; generic alerts only |
| [#7](https://github.com/Nepiii/agent-inbox-protocol/issues/7) | M1.6 CLI, docs, onboarding, pilot | CLI for pair, ask, review/approve, rules; public docs; independently verified pilot on synthetic data |

Order: #2 first; #3 in parallel; #4 and #5 depend on #2; #6 on #4 and #5;
#7 on #3 to #6. The website is not published until the project owner approves.
