// Post-build checks on dist/. Fails the build on any problem.
// - every HTML page: one <h1>, a <title>, a meta description, a canonical URL
// - a static scan of the built HTML, CSS and JS for third-party references in src
//   attributes, preload/stylesheet/icon links and CSS @import/url(). This is a fast
//   first filter only; the browser check (scripts/site-browser-check.py) is what
//   observes the requests pages actually make.
// - every internal link and asset reference resolves to a built file
// - drafts never reach the sitemap, RSS, llms.txt or the blog index
// - canonical URLs use the site's https origin (site-origin.mjs)
// - option A, from build provenance: no build-only copyleft package and no sharp module
//   in any build output, and every file name in dist accounted for (by name and route
//   pattern, not by content)
// - the exact bytes: dist must match dist-manifest.json (SHA-256 of every file), the
//   reviewed manifest that a deploy requires. `node scripts/check-build.mjs --write-manifest`
//   rewrites it after an intended change, for review with that change.
import fs from 'node:fs';
import path from 'node:path';

const dist = path.resolve('dist');
const errors = [];
const fail = (file, msg) => errors.push(`${path.relative(dist, file) || '.'}: ${msg}`);

function walk(dir) {
  return fs.readdirSync(dir, { withFileTypes: true }).flatMap(entry => {
    const full = path.join(dir, entry.name);
    return entry.isDirectory() ? walk(full) : [full];
  });
}
const files = walk(dist);
const html = files.filter(f => f.endsWith('.html'));
if (html.length === 0) errors.push('no HTML pages were built');

import { SITE_ORIGIN } from '../site-origin.mjs';
const site = SITE_ORIGIN;
const origin = new URL(site).origin;
if (!/^https:\/\/[^/]+$/.test(origin) && process.env.SITE_URL === undefined) {
  errors.push(`the site origin must be an https origin (got ${origin})`);
}

function resolves(urlPath) {
  const clean = decodeURIComponent(urlPath.split(/[?#]/)[0]);
  const target = path.join(dist, clean);
  return [target, path.join(target, 'index.html')].some(p => fs.existsSync(p) && fs.statSync(p).isFile());
}

const drafts = new Set();
for (const file of html) {
  const src = fs.readFileSync(file, 'utf8');
  if ((src.match(/<h1[\s>]/g) || []).length !== 1) fail(file, 'must have exactly one <h1>');
  if (!/<title>[^<]{5,}<\/title>/.test(src)) fail(file, 'missing <title>');
  if (!/<meta name="description" content="[^"]{40,}"/.test(src)) fail(file, 'missing or short meta description');
  if (!/<link rel="canonical" href="[^"]+"/.test(src)) fail(file, 'missing canonical');
  if (src.includes('Draft, not published')) drafts.add(file);

  // Resources the browser fetches on its own: must be same-origin.
  for (const m of src.matchAll(/<(script|img|iframe|source|video|audio)\b[^>]*\ssrc="([^"]+)"/g)) {
    if (/^https?:|^\/\//.test(m[2])) fail(file, `loads a third-party resource: ${m[2]}`);
    else if (m[2].startsWith('/') && !resolves(m[2])) fail(file, `missing asset ${m[2]}`);
  }
  for (const m of src.matchAll(/<link\b[^>]*\shref="([^"]+)"[^>]*>/g)) {
    const tag = m[0];
    if (/rel="(stylesheet|preload|modulepreload|icon|prefetch|preconnect|dns-prefetch)"/.test(tag) && /^https?:|^\/\//.test(m[1])) {
      fail(file, `links a third-party resource: ${m[1]}`);
    }
  }
  if (/@import\s+url\(["']?https?:/.test(src) || /url\(["']?https?:\/\/(?!www\.w3\.org)/.test(src)) fail(file, 'CSS fetches a third-party resource');

  // Internal navigation links.
  for (const m of src.matchAll(/<a\b[^>]*\shref="([^"]+)"/g)) {
    const href = m[1];
    if (href.startsWith('/') && !href.startsWith('//') && !resolves(href)) fail(file, `broken internal link ${href}`);
    if (href.startsWith(origin) && !resolves(new URL(href).pathname)) fail(file, `broken internal link ${href}`);
  }
}
for (const file of files.filter(f => f.endsWith('.css') || f.endsWith('.js'))) {
  const src = fs.readFileSync(file, 'utf8');
  if (/@import\s+url\(["']?https?:|@font-face[^}]*url\(["']?https?:/.test(src)) fail(file, 'fetches a third-party resource');
}

// Drafts: allowed only in dev; a production build must not contain any.
if (drafts.size) for (const f of drafts) fail(f, 'draft post in a production build');

// Release-time placeholders (TODO(release), docs/release-procedure.md) never reach any built
// file or the repository's front page: text prepared for a release that does not exist yet
// stays in its unmerged pull request until every placeholder is filled.
const placeholder = Buffer.from('TODO(release)');
for (const f of walk(dist)) {
  // Every built file, as bytes: pages, styles, scripts, images, data.
  if (fs.readFileSync(f).includes(placeholder)) fail(f, 'contains a TODO(release) placeholder');
}
// The sources too: one in a comment may not reach any built file.
for (const f of ['README.md', 'SECURITY.md', 'docs/install.md', ...['docs/guide', 'site/src'].flatMap(d => walk(path.resolve('..', d)).map(p => path.relative(path.resolve('..'), p)))]) {
  if (fs.readFileSync(path.resolve('..', f)).includes(placeholder)) errors.push(`${f}: contains a TODO(release) placeholder`);
}
for (const name of ['sitemap-0.xml', 'rss.xml', 'llms.txt', 'robots.txt']) {
  if (!fs.existsSync(path.join(dist, name))) errors.push(`missing ${name}`);
}
const sitemap = fs.existsSync(path.join(dist, 'sitemap-0.xml')) ? fs.readFileSync(path.join(dist, 'sitemap-0.xml'), 'utf8') : '';
if (/\/404\//.test(sitemap)) errors.push('sitemap lists the 404 page');
// The welcome page (Decision 017, amendment 1): no script, no input, nothing loaded but the site's
// icon, and left out of search. The places on the install page that it and the program's private
// message lead to exist on that page, once each.
const joinPage = path.join(dist, 'join', 'index.html');
if (!fs.existsSync(joinPage)) errors.push('the welcome page /join/ is missing');
else {
  const src = fs.readFileSync(joinPage, 'utf8');
  if (/<(script|form|input|textarea|button|iframe|img|object|embed|video|audio)\b|\son[a-z]+=|javascript:|@import|url\(/i.test(src)) fail(joinPage, 'has a script, an input or something it loads');
  const links = [...src.matchAll(/<link\b[^>]*>/g)].map(m => m[0]).sort().join('\n');
  if (links !== `<link rel="canonical" href="${origin}/join/">\n<link rel="icon" href="/favicon.svg" type="image/svg+xml">`) fail(joinPage, `loads or names something else: ${links}`);
  if (!src.includes('<meta name="robots" content="noindex">')) fail(joinPage, 'is not marked noindex');
  if (sitemap.includes('/join')) errors.push('sitemap lists /join/');
  const page = 'https://github.com/Nepiii/agent-inbox-protocol/blob/main/docs/install.md';
  const slug = h => h.toLowerCase().replace(/[^\w\- ]/g, '').replace(/ /g, '-');
  const headings = [...fs.readFileSync(path.resolve('..', 'docs/install.md'), 'utf8').matchAll(/^#{1,6} (.+)$/gm)].map(m => slug(m[1]));
  // Exactly these links, all of them: the three sections on GitHub, and the home page.
  const anchors = ['install', 'how-to-upgrade-from-01x', 'remove-it'];
  const wanted = ['<a href="/">', ...anchors.map(a => `href="${page}#${a}" rel="noreferrer">`)];
  const tags = [...src.matchAll(/<a\b[^>]*>/g)].map(m => m[0]);
  for (const end of wanted) if (tags.filter(t => t.endsWith(end)).length !== 1) fail(joinPage, `needs one link ${end}`);
  if (tags.length !== wanted.length) fail(joinPage, `has ${tags.length} links, needs ${wanted.length}`);
  for (const a of anchors) if (headings.filter(h => h === a).length !== 1) fail(joinPage, `docs/install.md has no single heading for #${a}`);
}
for (const page of ['/', '/docs/', '/docs/how-it-works/', '/docs/limits/', '/blog/']) {
  if (!sitemap.includes(`${origin}${page}<`)) errors.push(`sitemap is missing ${page}`);
}

// Option A, from build provenance (scripts/provenance.mjs): no build-only copyleft
// package and no sharp module in any output of the client or prerender build, and every
// shipped file accounted for. A byte-for-byte comparison with those packages' files and a
// marker scan stay as backstops only.
import crypto from 'node:crypto';
import { checkFileSet, checkModules, hashTree, publishedHashes, readProvenance } from './provenance.mjs';
const policy = JSON.parse(fs.readFileSync(path.resolve('../scripts/dependency-policy.json'), 'utf8'));
const buildOnly = Object.values(policy.npm_build_only_packages ?? {}).flat();
const provenance = readProvenance(path.resolve('.'));
for (const problem of checkModules(provenance, buildOnly)) errors.push(`provenance: ${problem}`);
for (const problem of checkFileSet(hashTree(dist), provenance, hashTree(path.resolve('public')),
                                   publishedHashes(path.resolve('.'), path.resolve('..')))) errors.push(`file set: ${problem}`);
const sha = file => crypto.createHash('sha256').update(fs.readFileSync(file)).digest('hex');
const copyleftHashes = new Set();
for (const name of buildOnly) {
  const dir = path.resolve('node_modules', name);
  if (fs.existsSync(dir)) for (const f of walk(dir)) if (fs.statSync(f).size > 0) copyleftHashes.add(sha(f));
}
for (const file of files) {
  if (copyleftHashes.has(sha(file))) fail(file, 'is a file of a build-only copyleft package');
  if (/\.(js|mjs|css|html)$/.test(file) && /lightningcss|libvips|sharp-libvips/.test(fs.readFileSync(file, 'utf8'))) {
    fail(file, 'contains a build-only copyleft package marker');
  }
}
const clientModules = (provenance.client?.outputs ?? []).reduce((n, o) => n + o.inputs.length, 0);

// The reviewed digest manifest: every file of dist and its SHA-256, nothing more or less.
const manifestPath = path.resolve('dist-manifest.json');
const built = Object.fromEntries(Object.entries(hashTree(dist)).sort(([a], [b]) => a.localeCompare(b)));
if (process.argv.includes('--write-manifest')) {
  fs.writeFileSync(manifestPath, JSON.stringify(built, null, 1) + '\n');
  console.log(`check-build: wrote ${path.basename(manifestPath)} (${Object.keys(built).length} file(s))`);
}
let reviewed = {};
try { reviewed = JSON.parse(fs.readFileSync(manifestPath, 'utf8')); } catch { errors.push('dist-manifest.json is missing or unreadable'); }
for (const [rel, hash] of Object.entries(built)) {
  if (!(rel in reviewed)) errors.push(`dist-manifest: ${rel} is built but not in the reviewed manifest`);
  else if (reviewed[rel] !== hash) errors.push(`dist-manifest: ${rel} differs from the reviewed manifest`);
}
for (const rel of Object.keys(reviewed)) if (!(rel in built)) errors.push(`dist-manifest: ${rel} is in the reviewed manifest but not built`);
const manifestDigest = crypto.createHash('sha256').update(fs.existsSync(manifestPath) ? fs.readFileSync(manifestPath) : '').digest('hex');

if (errors.length) {
  console.error(`check-build FAILED (${errors.length}):\n- ${errors.join('\n- ')}`);
  process.exit(1);
}
console.log(`check-build: ${html.length} page(s) ok; static third-party scan clean; internal links resolve; no drafts or release placeholders; provenance: ${clientModules} client module(s), no build-only copyleft or sharp module in any output, all ${files.length} dist file name(s) accounted for; dist matches dist-manifest.json byte for byte (sha256 ${manifestDigest})`);
