// The usage collector of Decision 005 (docs/decisions/005-usage-reports.md), sections 3d and 4.
//
// - Reports: `POST /v1` on reports.agentinboxprotocol.com. A body of at most MAX_BODY bytes,
//   parsed by a strict parser (one object; strings, arrays of strings and one object of
//   strings only; no duplicate key at any level), then checked against the allowlist before
//   any write. A valid report adds 1 to the period's submission total and to each of its
//   allowed counters, in ONE D1 batch (a transaction): all or nothing. No report is stored,
//   and no combination of values. A refused body gets a 400 with a fixed text and writes
//   nothing.
// - Site counts: countPage() adds 1 to one page counter for the month, from a fixed table of
//   canonical paths ("other" for anything else).
// - Retention: prune() deletes counters 24 months after their period ends.
//
// There is no logging anywhere in this file: no console call, no request field kept. The
// Worker reads no IP address and no header. Whatever Cloudflare
// itself processes or logs is outside this code: see the gate (docs/usage-collector-gate.md).

export const FORMAT = "agent-inbox-usage-1";
export const MAX_BODY = 2048;
export const VERSION_RE = /^(?:(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)|dev)$/;
export const MAX_VERSION = 16;
const KEYS = ["format", "version", "platform", "reached", "errors"];

export class Refused extends Error {}

/** A strict JSON parser for the report's shape only: objects, arrays and strings. Numbers,
 *  booleans, null, duplicate keys and anything after the value are refused. */
export function parseStrict(text) {
  let i = 0;
  const ws = () => { while (i < text.length && " \t\n\r".includes(text[i])) i++; };
  const fail = () => { throw new Refused("malformed"); };
  function string() {
    if (text[i] !== '"') fail();
    i++;
    let out = "";
    for (;;) {
      if (i >= text.length) fail();
      const c = text[i++];
      if (c === '"') return out;
      if (c < " ") fail();
      if (c !== "\\") { out += c; continue; }
      const e = text[i++];
      const simple = { '"': '"', "\\": "\\", "/": "/", b: "\b", f: "\f", n: "\n", r: "\r", t: "\t" };
      if (e in simple) { out += simple[e]; continue; }
      if (e !== "u" || !/^[0-9a-fA-F]{4}$/.test(text.slice(i, i + 4))) fail();
      out += String.fromCharCode(parseInt(text.slice(i, i + 4), 16));
      i += 4;
    }
  }
  function value(depth) {
    if (depth > 3) fail();
    ws();
    if (text[i] === '"') return string();
    if (text[i] === "[") {
      i++; ws();
      const arr = [];
      if (text[i] === "]") { i++; return arr; }
      for (;;) {
        arr.push(value(depth + 1)); ws();
        if (text[i] === ",") { i++; continue; }
        if (text[i] === "]") { i++; return arr; }
        fail();
      }
    }
    if (text[i] === "{") {
      i++; ws();
      const obj = Object.create(null);
      if (text[i] === "}") { i++; return obj; }
      for (;;) {
        ws();
        const k = string();
        if (Object.prototype.hasOwnProperty.call(obj, k)) fail();
        ws();
        if (text[i++] !== ":") fail();
        obj[k] = value(depth + 1); ws();
        if (text[i] === ",") { i++; continue; }
        if (text[i] === "}") { i++; return obj; }
        fail();
      }
    }
    fail();
  }
  const v = value(0);
  ws();
  if (i !== text.length) fail();
  return v;
}

const isObject = (v) => v !== null && typeof v === "object" && !Array.isArray(v);

/** The counter keys one report adds 1 to, or Refused. `allow` = {versions, platforms, steps,
 *  errors, buckets}: fixed lists. No value outside them creates a key. */
export function countersFor(report, allow) {
  if (!isObject(report)) throw new Refused("not an object");
  const keys = Object.keys(report);
  if (keys.length !== KEYS.length || !KEYS.every((k) => keys.includes(k))) throw new Refused("keys");
  const { format, version, platform, reached, errors } = report;
  if (format !== FORMAT) throw new Refused("format");
  if (typeof version !== "string" || version.length > MAX_VERSION || !VERSION_RE.test(version)) throw new Refused("version");
  if (typeof platform !== "string" || !allow.platforms.includes(platform)) throw new Refused("platform");
  if (!Array.isArray(reached) || reached.length > allow.steps.length
      || !reached.every((s) => typeof s === "string" && allow.steps.includes(s))
      || new Set(reached).size !== reached.length) throw new Refused("reached");
  if (!isObject(errors)) throw new Refused("errors");
  const errs = Object.entries(errors);
  if (errs.length > allow.errors.length
      || !errs.every(([c, b]) => allow.errors.includes(c) && typeof b === "string" && allow.buckets.includes(b))) {
    throw new Refused("errors");
  }
  const v = version === "dev" ? "dev" : (allow.versions.includes(version) ? version : "other");
  return ["submissions", `version:${v}`, `platform:${platform}`,
    ...reached.map((s) => `step:${s}`), ...errs.map(([c, b]) => `error:${c}:${b}`)];
}

/** Every key a period can ever have, for reports: the fixed, predeclared set. */
export function allReportKeys(allow) {
  return ["submissions", ...[...allow.versions, "dev", "other"].map((v) => `version:${v}`),
    ...allow.platforms.map((p) => `platform:${p}`), ...allow.steps.map((s) => `step:${s}`),
    ...allow.errors.flatMap((c) => allow.buckets.map((b) => `error:${c}:${b}`))];
}

export const period = (now) => now.toISOString().slice(0, 7);

const UPSERT = "INSERT INTO counters (source, period, key, n) VALUES (?1, ?2, ?3, 1) "
  + "ON CONFLICT (source, period, key) DO UPDATE SET n = n + 1";

/** Adds 1 to each key, in one batch: D1 runs a batch as one transaction. */
export async function increment(db, source, per, keys) {
  await db.batch(keys.map((k) => db.prepare(UPSERT).bind(source, per, k)));
}

// The body is read as a stream and cut at MAX_BODY + 1 bytes. No header is read, Content-Length
// included: Decision 005 3d says the Worker reads none.
async function readBounded(request) {
  if (!request.body) throw new Refused("empty");
  const reader = request.body.getReader();
  const chunks = [];
  let size = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    size += value.byteLength;
    if (size > MAX_BODY) { await reader.cancel(); throw new Refused("too large"); }
    chunks.push(value);
  }
  const bytes = new Uint8Array(size);
  let at = 0;
  for (const c of chunks) { bytes.set(c, at); at += c.byteLength; }
  return new TextDecoder("utf-8", { fatal: true }).decode(bytes);
}

const text = (status, body) => new Response(body, { status, headers: { "content-type": "text/plain; charset=utf-8" } });

/** The reports endpoint. It answers only on the host it is configured for (env.REPORTS_HOST,
 *  read from the request's URL, not from a header): with none configured, or on any other host
 *  (workers.dev, a preview URL, another route), it answers 404 and writes nothing. */
export async function handleReport(request, env, allow, now = new Date()) {
  const url = new URL(request.url);
  if (!env.REPORTS_HOST || url.hostname !== env.REPORTS_HOST) return text(404, "not found\n");
  if (url.pathname !== "/v1") return text(404, "not found\n");
  if (request.method !== "POST") return text(405, "POST only\n");
  let keys;
  try {
    keys = countersFor(parseStrict(await readBounded(request)), allow);
  } catch {
    return text(400, "refused: not a version 1 usage report\n");
  }
  try {
    await increment(env.DB, "reports", period(now), keys);
  } catch {
    return text(503, "not counted; try again later\n");
  }
  return new Response(null, { status: 204 });
}

/** A page's canonical path: "/docs/start/" for "/docs/start/index.html" or "/docs/start". */
export function canonicalPath(pathname) {
  let p = pathname.replace(/index\.html$/, "");
  if (!p.endsWith("/") && !/\.[a-z0-9]+$/i.test(p)) p += "/";
  return p;
}

/** One site page view: +1 to that page's counter for the month, or to "other". */
export async function countPage(db, pathname, pages, now = new Date()) {
  const p = canonicalPath(pathname);
  await increment(db, "site", period(now), [`page:${pages.includes(p) ? p : "other"}`]);
}

/** Deletes counters 24 months after their period ends. */
export async function prune(db, now = new Date()) {
  const cut = new Date(Date.UTC(now.getUTCFullYear(), now.getUTCMonth() - 24, 1));
  await db.prepare("DELETE FROM counters WHERE period < ?1").bind(period(cut)).run();
}
