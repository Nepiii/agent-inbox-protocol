// The reports Worker (reports.agentinboxprotocol.com): Decision 005, section 3d. Not deployed:
// it runs only after the gate in docs/usage-collector-gate.md has passed.
import { handleReport, prune } from "./collector.mjs";
import { buildAllowlist } from "./allowlist.mjs";
import spec from "../../docs/spec/v0.1/usage-codes.json" with { type: "json" };
import releases from "./versions.json" with { type: "json" };

// Built once, when the Worker loads; a malformed source stops it loading.
const allow = buildAllowlist(spec, releases);

export default {
  fetch: (request, env) => handleReport(request, env, allow),
  scheduled: (event, env, ctx) => ctx.waitUntil(prune(env.DB)),
};
