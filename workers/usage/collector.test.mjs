// Tests of the usage collector (Decision 005, 3d and 4), with a fake D1 whose batch is a
// transaction: it applies every statement or none. Run: node --test workers/usage/collector.test.mjs
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";
import { buildAllowlist } from "./allowlist.mjs";
import {
  parseStrict, countersFor, allReportKeys, handleReport, countPage, canonicalPath, prune, period, Refused, MAX_BODY,
} from "./collector.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const spec = JSON.parse(readFileSync(join(here, "../../docs/spec/v0.1/usage-codes.json"), "utf8"));
const releases = JSON.parse(readFileSync(join(here, "versions.json"), "utf8"));
// The tests count a synthetic published release, 0.1.0; versions.json lists only real ones.
const allow = buildAllowlist(spec, { versions: ["0.1.0"] });
const NOW = new Date("2026-12-09T12:00:00Z");

class FakeD1 {
  constructor() { this.rows = new Map(); this.failAt = -1; this.batches = 0; }
  prepare(sql) {
    const db = this;
    return {
      bind: (...args) => ({ sql, args, run: async () => db.apply([{ sql, args }]) }),
    };
  }
  async batch(stmts) {
    this.batches++;
    const copy = new Map(this.rows);
    try {
      stmts.forEach((s, i) => { if (i === this.failAt) throw new Error("write failed"); this.exec(s); });
    } catch (e) {
      this.rows = copy; // a transaction: nothing applied
      throw e;
    }
  }
  async apply(stmts) { stmts.forEach((s) => this.exec(s)); }
  exec({ sql, args }) {
    if (sql.startsWith("INSERT INTO counters")) {
      const [source, per, key] = args;
      const k = `${source}|${per}|${key}`;
      this.rows.set(k, (this.rows.get(k) || 0) + 1);
    } else if (sql.startsWith("DELETE FROM counters WHERE period <")) {
      for (const k of [...this.rows.keys()]) if (k.split("|")[1] < args[0]) this.rows.delete(k);
    } else {
      throw new Error(`unexpected SQL: ${sql}`);
    }
  }
}

const GOOD = {
  format: "agent-inbox-usage-1", version: "0.1.0", platform: "macos-arm64",
  reached: ["setup", "paired"], errors: { "relay-unreachable": "1", "code-mismatch": "2-5" },
};

const ENV = (db) => ({ DB: db, REPORTS_HOST: "reports.example" });

function post(body, { headers = {}, method = "POST", path = "/v1", host = "reports.example" } = {}) {
  return new Request(`https://${host}${path}`, { method, body: method === "POST" ? body : undefined, headers });
}

test("a valid report counts once per allowed value, in one batch", async () => {
  const db = new FakeD1();
  const res = await handleReport(post(JSON.stringify(GOOD)), ENV(db), allow, NOW);
  assert.equal(res.status, 204);
  assert.equal(db.batches, 1);
  assert.deepEqual([...db.rows.keys()].sort(), [
    "reports|2026-12|error:code-mismatch:2-5", "reports|2026-12|error:relay-unreachable:1",
    "reports|2026-12|platform:macos-arm64", "reports|2026-12|step:paired", "reports|2026-12|step:setup",
    "reports|2026-12|submissions", "reports|2026-12|version:0.1.0",
  ]);
});

test("a failed write leaves no partial count", async () => {
  const db = new FakeD1();
  db.failAt = 3;
  const res = await handleReport(post(JSON.stringify(GOOD)), ENV(db), allow, NOW);
  assert.equal(res.status, 503);
  assert.equal(db.rows.size, 0);
});

test("refused bodies write nothing and echo nothing", async () => {
  const cases = {
    "not JSON": "hello",
    "a number": JSON.stringify({ ...GOOD, version: 1 }),
    "an extra key": JSON.stringify({ ...GOOD, name: "ana" }),
    "a missing key": JSON.stringify({ format: GOOD.format, version: "0.1.0", platform: "macos-arm64", reached: [] }),
    "a duplicate key": '{"format":"agent-inbox-usage-1","format":"agent-inbox-usage-1","version":"0.1.0","platform":"macos-arm64","reached":[],"errors":{}}',
    "a nested duplicate key": '{"format":"agent-inbox-usage-1","version":"0.1.0","platform":"macos-arm64","reached":[],"errors":{"other":"1","other":"1"}}',
    "an unknown platform": JSON.stringify({ ...GOOD, platform: "windows-x86_64" }),
    "an unknown step": JSON.stringify({ ...GOOD, reached: ["setup", "hacked"] }),
    "a repeated step": JSON.stringify({ ...GOOD, reached: ["setup", "setup"] }),
    "an unknown error code": JSON.stringify({ ...GOOD, errors: { "made-up": "1" } }),
    "an unknown bucket": JSON.stringify({ ...GOOD, errors: { other: "7" } }),
    "a malformed version": JSON.stringify({ ...GOOD, version: "1.2.3-ana" }),
    "a 17-character version": JSON.stringify({ ...GOOD, version: "1234567.123456.12" }),
    "a leading zero": JSON.stringify({ ...GOOD, version: "01.2.3" }),
    "trailing data": JSON.stringify(GOOD) + " {}",
    "true": "true",
  };
  for (const [name, body] of Object.entries(cases)) {
    const db = new FakeD1();
    const res = await handleReport(post(body), ENV(db), allow, NOW);
    assert.equal(res.status, 400, name);
    assert.equal(db.rows.size, 0, name);
    assert.doesNotMatch(await res.text(), /ana|hacked|made-up/, name);
  }
});

test("the streamed limit: exactly MAX_BODY bytes is read, one more is refused", async () => {
  const body = JSON.stringify(GOOD);
  const exact = body + " ".repeat(MAX_BODY - Buffer.byteLength(body));
  assert.equal(Buffer.byteLength(exact), MAX_BODY);
  let db = new FakeD1();
  assert.equal((await handleReport(post(exact), ENV(db), allow, NOW)).status, 204);
  db = new FakeD1();
  assert.equal((await handleReport(post(exact + " "), ENV(db), allow, NOW)).status, 400);
  assert.equal(db.rows.size, 0);
  // A false, small Content-Length changes nothing: no header is read.
  db = new FakeD1();
  const big = post(exact + " ".repeat(5000), { headers: { "content-length": "10" } });
  assert.equal((await handleReport(big, ENV(db), allow, NOW)).status, 400);
  assert.equal(db.rows.size, 0);
});

test("only the configured host: none, workers.dev or another route answers 404 and writes nothing", async () => {
  for (const [env, host] of [[{}, "reports.example"], [{ REPORTS_HOST: "reports.example" }, "aip-usage.example.workers.dev"],
                             [{ REPORTS_HOST: "reports.example" }, "abc123.aip-usage.example.workers.dev"]]) {
    const db = new FakeD1();
    const res = await handleReport(post(JSON.stringify(GOOD), { host }), { ...env, DB: db }, allow, NOW);
    assert.equal(res.status, 404, host);
    assert.equal(db.rows.size, 0, host);
  }
});

test("only POST /v1", async () => {
  const db = new FakeD1();
  assert.equal((await handleReport(post("", { method: "GET" }), ENV(db), allow, NOW)).status, 405);
  assert.equal((await handleReport(post(JSON.stringify(GOOD), { path: "/v2" }), ENV(db), allow, NOW)).status, 404);
  assert.equal(db.rows.size, 0);
});

test("a version outside the release list is counted as other, and not stored", async () => {
  const db = new FakeD1();
  await handleReport(post(JSON.stringify({ ...GOOD, version: "9.9.9" })), ENV(db), allow, NOW);
  assert.ok(db.rows.has("reports|2026-12|version:other"));
  assert.ok(![...db.rows.keys()].some((k) => k.includes("9.9.9")));
  for (const v of ["10000.0.0", "1234567.12345.12"]) {
    assert.equal(v.length <= 16, true);
    assert.ok(countersFor({ ...GOOD, version: v }, allow).includes("version:other"), v);
  }
  const dev = countersFor({ ...GOOD, version: "dev" }, allow);
  assert.ok(dev.includes("version:dev"));
});

test("no value can create a key outside the fixed set", () => {
  const fixed = new Set(allReportKeys(allow));
  const versions = ["0.1.0", "dev", "0.0.0", "12.3.4", "9999.9999.9999"];
  for (const version of versions) {
    for (const platform of allow.platforms) {
      const keys = countersFor({ ...GOOD, version, platform, reached: allow.steps,
        errors: Object.fromEntries(allow.errors.map((c, i) => [c, allow.buckets[i % 3]])) }, allow);
      for (const k of keys) assert.ok(fixed.has(k), k);
    }
  }
});

test("the parser refuses what JSON.parse would accept loosely", () => {
  for (const t of ['{"a":1}', '{"a":null}', '{"a":true}', '{"a":"\\x"}', '{"a":"b"', "[[[[[]]]]]", '{"a":"b"}x']) {
    assert.throws(() => parseStrict(t), Refused, t);
  }
  // Objects have no prototype (so "__proto__" is an ordinary key): compare their contents.
  assert.equal(JSON.stringify(parseStrict(' {"a":["b","c"],"d":{"e":"f"}} ')), '{"a":["b","c"],"d":{"e":"f"}}');
  assert.equal(Object.getPrototypeOf(parseStrict('{"__proto__":"x"}')), null);
});

test("the collector reads no header at all", async () => {
  const seen = [];
  const req = post(JSON.stringify(GOOD), { headers: { "x-forwarded-for": "192.0.2.1", "cf-connecting-ip": "192.0.2.1" } });
  const headers = req.headers;
  const spy = new Proxy(req, {
    get(target, prop) {
      if (prop === "headers") return { get: (n) => { seen.push(n.toLowerCase()); return headers.get(n); } };
      const v = Reflect.get(target, prop);
      return typeof v === "function" ? v.bind(target) : v;
    },
  });
  const db = new FakeD1();
  assert.equal((await handleReport(spy, ENV(db), allow, NOW)).status, 204);
  assert.deepEqual(seen, []);
});

test("the code writes no log", () => {
  for (const f of ["collector.mjs", "reports-worker.mjs"]) {
    assert.doesNotMatch(readFileSync(join(here, f), "utf8"), /console\.|\.log\(/, f);
  }
});

test("site counts: one page counter, canonical paths, other for the rest", async () => {
  const db = new FakeD1();
  const pages = ["/", "/docs/start/"];
  await countPage(db, "/docs/start/index.html", pages, NOW);
  await countPage(db, "/docs/start", pages, NOW);
  await countPage(db, "/wp-login.php", pages, NOW);
  assert.equal(db.rows.get("site|2026-12|page:/docs/start/"), 2);
  assert.equal(db.rows.get("site|2026-12|page:other"), 1);
  assert.equal(canonicalPath("/"), "/");
});

test("counters are pruned 24 months after their period", async () => {
  const db = new FakeD1();
  db.rows.set("reports|2024-11|submissions", 3);
  db.rows.set("reports|2024-12|submissions", 4);
  db.rows.set("site|2026-12|page:/", 9);
  await prune(db, NOW);
  assert.deepEqual([...db.rows.keys()].sort(), ["reports|2024-12|submissions", "site|2026-12|page:/"]);
  assert.equal(period(NOW), "2026-12");
});

test("the allowlist is build-protocol's list itself, with nothing added or dropped", () => {
  const real = buildAllowlist(spec, releases);
  assert.deepEqual(real.errors, spec.errors.map((e) => e.code));
  assert.deepEqual(real.steps, spec.steps.map((e) => e.step));
  assert.deepEqual(real.platforms, spec.platforms);
  assert.deepEqual(real.buckets, spec.buckets);
  assert.equal(real.format, spec.format);
  // versions.json: published releases only, each a plain x.y.z.
  for (const v of real.versions) assert.match(v, /^\d+\.\d+\.\d+$/);
});

test("a malformed or mismatched source stops the Worker loading", () => {
  const bad = {
    "another format": { ...spec, format: "agent-inbox-usage-2" },
    "an extra key": { ...spec, extra: [] },
    "a repeated code": { ...spec, errors: [...spec.errors, spec.errors[0]] },
    "a code with odd characters": { ...spec, errors: [{ code: "Relay Down", meaning: "x" }] },
    "a code without a meaning": { ...spec, errors: [{ code: "relay-down" }] },
    "no steps": { ...spec, steps: [] },
    "another bucket": { ...spec, buckets: ["1", "2-9"] },
  };
  for (const [name, s] of Object.entries(bad)) {
    assert.throws(() => buildAllowlist(s, releases), /usage codes/, name);
  }
  for (const versions of [["0.1"], ["v0.1.0"], ["0.1.0", "0.1.0"], [1], ["0.1.0-rc.1"]]) {
    assert.throws(() => buildAllowlist(spec, { versions }), /versions\.json/, JSON.stringify(versions));
  }
});
