// The reports Worker (reports.agentinboxprotocol.com): Decision 005, section 3d. Not deployed:
// it runs only after the gate in docs/usage-collector-gate.md has passed.
import { handleReport, prune } from "./collector.mjs";
import allow from "./allowlist.json" with { type: "json" };

export default {
  fetch: (request, env) => handleReport(request, env, allow),
  scheduled: (event, env, ctx) => ctx.waitUntil(prune(env.DB)),
};
