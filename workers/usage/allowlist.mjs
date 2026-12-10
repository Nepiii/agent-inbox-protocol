// The collector's allowlist, built from the one source of truth: build-protocol's
// docs/spec/v0.1/usage-codes.json (the program prints and counts exactly these codes, steps,
// platforms and buckets), plus the release versions in versions.json. There is no copy to
// drift: the Worker imports both files and builds the list when it loads, and a malformed
// or mismatched source stops it loading rather than counting against a wrong list.
import { FORMAT } from "./collector.mjs";

const NAME = /^[a-z0-9]+(-[a-z0-9]+)*$/;
const PLATFORM = /^[a-z0-9]+(-[a-z0-9_]+)*$/;
const VERSION = /^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$/;

function list(values, what, valid) {
  if (!Array.isArray(values) || values.length === 0) throw new Error(`usage codes: ${what} must be a non-empty list`);
  if (new Set(values).size !== values.length) throw new Error(`usage codes: ${what} repeats a value`);
  for (const v of values) {
    if (typeof v !== "string" || !valid.test(v)) throw new Error(`usage codes: ${what} holds a malformed value`);
  }
  return [...values];
}

/** { format, versions, platforms, steps, errors, buckets } from the spec file and versions.json. */
export function buildAllowlist(spec, releases) {
  if (!spec || typeof spec !== "object") throw new Error("usage codes: not an object");
  if (spec.format !== FORMAT) throw new Error(`usage codes: format is not ${FORMAT}`);
  const keys = Object.keys(spec).sort().join(",");
  if (keys !== "buckets,errors,format,platforms,steps") throw new Error("usage codes: unexpected keys");
  const entries = (values, key, what) => {
    if (!Array.isArray(values)) throw new Error(`usage codes: ${what} must be a list`);
    return values.map((e) => {
      if (!e || typeof e !== "object" || typeof e.meaning !== "string" || !e.meaning.trim()) {
        throw new Error(`usage codes: each of ${what} needs a meaning`);
      }
      return e[key];
    });
  };
  if (!releases || typeof releases !== "object" || !Array.isArray(releases.versions)) {
    throw new Error("versions.json: versions must be a list");
  }
  const versions = releases.versions;
  if (new Set(versions).size !== versions.length
      || !versions.every((v) => typeof v === "string" && VERSION.test(v) && v.length <= 16)) {
    throw new Error("versions.json: versions must be distinct plain releases (x.y.z, at most 16 characters)");
  }
  return {
    format: FORMAT,
    versions: [...versions],
    platforms: list(spec.platforms, "platforms", PLATFORM),
    steps: list(entries(spec.steps, "step", "steps"), "steps", NAME),
    errors: list(entries(spec.errors, "code", "errors"), "errors", NAME),
    buckets: list(spec.buckets, "buckets", /^(1|2-5|6\+)$/),
  };
}
