// Build provenance: which source modules went into which output file, per Vite
// environment ("client" is what the browser downloads; "prerender" runs only at build
// time to render the pages). Recorded on every build and checked afterwards, so that the
// release conditions rest on what the bundler actually used, not on file names.
import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';

export const PROVENANCE_DIR = '.provenance';

/** Vite plugin: writes .provenance/<environment>.json with every output and its inputs. */
export function provenancePlugin(root) {
  const dir = path.join(root, PROVENANCE_DIR);
  fs.rmSync(dir, { recursive: true, force: true });
  return {
    name: 'aip-provenance',
    generateBundle(_options, bundle) {
      const env = this.environment?.name ?? 'unknown';
      const outputs = Object.values(bundle).map(item => ({
        file: item.fileName,
        type: item.type,
        // a chunk lists the modules bundled into it; an asset lists the files it came from
        inputs: item.type === 'chunk' ? Object.keys(item.modules) : [...(item.originalFileNames ?? [])],
      }));
      fs.mkdirSync(dir, { recursive: true });
      fs.writeFileSync(path.join(dir, `${env}.json`), JSON.stringify({ env, outputs }, null, 1));
    },
  };
}

/** The npm package a module id or source path comes from, or null. */
export function packageOf(id) {
  const i = id.lastIndexOf('node_modules/');
  if (i < 0) return null;
  const parts = id.slice(i + 'node_modules/'.length).split('/');
  return parts[0].startsWith('@') ? `${parts[0]}/${parts[1]}` : parts[0];
}

/**
 * Release conditions for build-only packages (option A) and sharp:
 * - no module or asset source from a build-only copyleft package in any output that is
 *   shipped (client) or used to render pages (prerender);
 * - no module from sharp or @img/* anywhere in the build.
 * Returns a list of problems; empty means the condition holds.
 */
export function checkModules(provenance, buildOnlyPackages) {
  const problems = [];
  const forbidden = new Set(buildOnlyPackages);
  const requiredEnvs = ['client', 'prerender'];
  for (const env of requiredEnvs) {
    if (!provenance[env]) problems.push(`no build provenance for the ${env} build`);
  }
  for (const [env, record] of Object.entries(provenance)) {
    for (const output of record.outputs) {
      for (const input of output.inputs) {
        const pkg = packageOf(input);
        if (!pkg) continue;
        if (forbidden.has(pkg)) problems.push(`${env}: ${output.file} contains ${pkg} (build-only copyleft package)`);
        if (pkg === 'sharp' || pkg.startsWith('@img/')) problems.push(`${env}: ${output.file} contains ${pkg} (sharp must not be part of the build)`);
      }
    }
  }
  return problems;
}

const PAGE_OUTPUT = /(^|\/)index\.html$|^404\.html$|^sitemap-[a-z0-9-]+\.xml$|^(rss\.xml|robots\.txt|llms\.txt|llms-full\.txt|docs\/search\.json)$|^docs\/diagrams\/[a-z0-9-]+\.svg$/;

/**
 * Every file in dist must be accounted for: a client output of the bundler, a byte-for-byte
 * copy of a file in public/, a byte-for-byte copy of a published repository source listed in
 * src/lib/published-schemas.json (`publishedFiles`: dist path to the source's hash), or a
 * page or route rendered by the site's own code. Anything else (for example a package asset
 * copied in by some other route, or an unlisted schema) is a problem.
 */
export function checkFileSet(distFiles, provenance, publicFiles, publishedFiles = {}) {
  const emitted = new Set((provenance.client?.outputs ?? []).map(o => o.file));
  // CSS that Astro extracts during the prerender build is shipped under _astro/
  for (const o of provenance.prerender?.outputs ?? []) if (o.type === 'asset' && o.file.startsWith('_astro/')) emitted.add(o.file);
  const problems = [];
  for (const [rel, hash] of Object.entries(distFiles)) {
    // The published schemas' namespace is reserved, and checked before any other
    // attribution: a file there must be listed, and be its reviewed source byte for byte.
    if (rel.startsWith('schemas/') || publishedFiles[rel] !== undefined) {
      if (publishedFiles[rel] === undefined) problems.push(`${rel} is in the reserved schemas/ namespace but is not a listed published file`);
      else if (publishedFiles[rel] !== hash) problems.push(`${rel} differs from its published source`);
      continue;
    }
    if (emitted.has(rel)) continue;
    if (publicFiles[rel] !== undefined) {
      if (publicFiles[rel] !== hash) problems.push(`${rel} differs from public/${rel}`);
      continue;
    }
    if (PAGE_OUTPUT.test(rel)) continue;
    problems.push(`${rel} is not accounted for (not a bundler output, a public/ file or a rendered page)`);
  }
  for (const rel of Object.keys(publishedFiles)) {
    if (distFiles[rel] === undefined) problems.push(`${rel} is listed as published but was not built`);
  }
  return problems;
}

/** The published repository sources (src/lib/published-schemas.json): dist path to the
 * SHA-256 of its source file, read from the repository (`repoRoot`). */
export function publishedHashes(siteRoot, repoRoot) {
  const list = JSON.parse(fs.readFileSync(path.join(siteRoot, 'src', 'lib', 'published-schemas.json'), 'utf8'));
  const out = {};
  for (const [rel, source] of Object.entries(list)) {
    out[rel] = crypto.createHash('sha256').update(fs.readFileSync(path.join(repoRoot, source))).digest('hex');
  }
  return out;
}

export function hashTree(dir) {
  const out = {};
  const walk = d => {
    for (const e of fs.readdirSync(d, { withFileTypes: true })) {
      const full = path.join(d, e.name);
      if (e.isDirectory()) walk(full);
      else out[path.relative(dir, full).split(path.sep).join('/')] =
        crypto.createHash('sha256').update(fs.readFileSync(full)).digest('hex');
    }
  };
  if (fs.existsSync(dir)) walk(dir);
  return out;
}

export function readProvenance(root) {
  const dir = path.join(root, PROVENANCE_DIR);
  const out = {};
  if (!fs.existsSync(dir)) return out;
  for (const name of fs.readdirSync(dir)) {
    const record = JSON.parse(fs.readFileSync(path.join(dir, name), 'utf8'));
    out[record.env] = record;
  }
  return out;
}
