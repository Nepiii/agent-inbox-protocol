// Negative controls for scripts/provenance.mjs: each check must fail on a synthetic build
// that breaks it, and pass on a clean one. Run with: node --test scripts/provenance.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { checkFileSet, checkModules, packageOf } from './provenance.mjs';

const BUILD_ONLY = ['lightningcss', 'lightningcss-linux-x64-gnu', '@img/sharp-libvips-linux-x64'];
const clean = () => ({
  client: { env: 'client', outputs: [
    { file: '_astro/app.js', type: 'chunk', inputs: ['/w/site/src/lib/app.ts', '/w/site/node_modules/three/build/three.module.js'] },
  ] },
  prerender: { env: 'prerender', outputs: [
    { file: 'prerender-entry.mjs', type: 'chunk', inputs: ['/w/site/node_modules/astro/dist/runtime/server/index.js'] },
    { file: '_astro/Base.css', type: 'asset', inputs: ['/w/site/src/styles/global.css'] },
  ] },
});

test('packageOf reads plain and scoped names, nested installs included', () => {
  assert.equal(packageOf('/x/node_modules/three/build/a.js'), 'three');
  assert.equal(packageOf('/x/node_modules/@img/sharp-wasm32/lib/a.js'), '@img/sharp-wasm32');
  assert.equal(packageOf('/x/node_modules/a/node_modules/lightningcss/node/index.js'), 'lightningcss');
  assert.equal(packageOf('/x/site/src/lib/app.ts'), null);
});

test('a clean build passes', () => {
  assert.deepEqual(checkModules(clean(), BUILD_ONLY), []);
});

test('a build-only copyleft module in the browser bundle fails', () => {
  const p = clean();
  p.client.outputs[0].inputs.push('/w/site/node_modules/lightningcss/node/browserslistToTargets.js');
  assert.match(checkModules(p, BUILD_ONLY).join('\n'), /client: _astro\/app\.js contains lightningcss/);
});

test('a build-only copyleft asset source fails, also when transformed into CSS', () => {
  const p = clean();
  p.prerender.outputs[1].inputs.push('/w/site/node_modules/lightningcss/some.css');
  assert.match(checkModules(p, BUILD_ONLY).join('\n'), /prerender: _astro\/Base\.css contains lightningcss/);
});

test('sharp anywhere in the build fails', () => {
  for (const id of ['/w/site/node_modules/sharp/lib/index.js', '/w/site/node_modules/@img/sharp-linux-x64/lib/a.node']) {
    const p = clean();
    p.prerender.outputs[0].inputs.push(id);
    assert.match(checkModules(p, BUILD_ONLY).join('\n'), /sharp must not be part of the build/);
  }
});

test('missing provenance fails closed', () => {
  assert.match(checkModules({}, BUILD_ONLY).join('\n'), /no build provenance for the client build/);
  assert.match(checkModules({ client: clean().client }, BUILD_ONLY).join('\n'), /prerender/);
});

test('every dist file must be accounted for', () => {
  const p = clean();
  const pub = { 'favicon.svg': 'h1', 'og.png': 'h2' };
  const dist = { '_astro/app.js': 'x', '_astro/Base.css': 'y', 'favicon.svg': 'h1', 'og.png': 'h2',
                 'index.html': 'a', 'docs/limits/index.html': 'b', '404.html': 'c', 'sitemap-0.xml': 'd',
                 'sitemap-index.xml': 'e', 'rss.xml': 'f', 'robots.txt': 'g', 'llms.txt': 'h' };
  assert.deepEqual(checkFileSet(dist, p, pub), []);
  assert.match(checkFileSet({ ...dist, 'vendor/lightningcss.node': 'z' }, p, pub).join('\n'), /vendor\/lightningcss\.node is not accounted for/);
  assert.match(checkFileSet({ ...dist, '_astro/extra.js': 'z' }, p, pub).join('\n'), /_astro\/extra\.js is not accounted for/);
  assert.match(checkFileSet({ ...dist, 'og.png': 'changed' }, p, pub).join('\n'), /og\.png differs from public/);
});

test('a published schema is served only if listed, and only as its reviewed source', () => {
  const p = clean();
  const dist = { 'index.html': 'a', 'schemas/0.1/agent-tools.json': 'S' };
  const listed = { 'schemas/0.1/agent-tools.json': 'S' };
  assert.deepEqual(checkFileSet(dist, p, {}, listed), []);
  assert.match(checkFileSet({ ...dist, 'schemas/0.1/unreviewed.json': 'U' }, p, {}, listed).join('\n'),
               /schemas\/0\.1\/unreviewed\.json is in the reserved schemas\/ namespace but is not a listed published file/);
  // No other attribution can stand in for the published-source check.
  assert.match(checkFileSet({ ...dist, 'schemas/0.1/unreviewed.json': 'U' }, p, { 'schemas/0.1/unreviewed.json': 'U' }, listed).join('\n'),
               /unreviewed\.json is in the reserved schemas\/ namespace/);
  assert.match(checkFileSet({ ...dist, 'schemas/0.1/agent-tools.json': 'other' }, p, { 'schemas/0.1/agent-tools.json': 'other' }, listed).join('\n'),
               /agent-tools\.json differs from its published source/);
  const bundled = { ...p, client: { ...p.client, outputs: [...(p.client?.outputs ?? []), { file: 'schemas/0.1/agent-tools.json', inputs: [] }] } };
  assert.match(checkFileSet({ ...dist, 'schemas/0.1/agent-tools.json': 'other' }, bundled, {}, listed).join('\n'),
               /agent-tools\.json differs from its published source/);
  assert.match(checkFileSet({ ...dist, 'schemas/0.1/agent-tools.json': 'other' }, p, {}, listed).join('\n'),
               /agent-tools\.json differs from its published source/);
  assert.match(checkFileSet({ 'index.html': 'a' }, p, {}, listed).join('\n'),
               /agent-tools\.json is listed as published but was not built/);
});

test('sharp and its @img packages are not installed: nothing in the build can load them', async () => {
  const fs = await import('node:fs');
  const site = new URL('..', import.meta.url).pathname;
  // the audited install (scripts/dependency_audit.py --install-npm) withholds them
  const found = [];
  const walk = dir => {
    if (!fs.existsSync(dir)) return;
    for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
      if (!e.isDirectory() || e.name.startsWith('.')) continue;
      const scoped = e.name.startsWith('@') ? fs.readdirSync(`${dir}/${e.name}`).map(n => `${e.name}/${n}`) : [e.name];
      for (const name of scoped) {
        if (name === 'sharp' || name.startsWith('@img/')) found.push(`${dir}/${name}`);
        walk(`${dir}/${name}/node_modules`);
      }
    }
  };
  walk(`${site}node_modules`);
  assert.deepEqual(found, []);
  const { spawnSync } = await import('node:child_process');
  const resolve = spawnSync(process.execPath, ['-e', "require.resolve('sharp')"], { cwd: site, encoding: 'utf8' });
  assert.notEqual(resolve.status, 0);
  assert.match(resolve.stderr, /Cannot find module 'sharp'/);
  // control: the same lookup finds a package that is installed, so the failure above is absence
  const control = spawnSync(process.execPath, ['-e', "require.resolve('three')"], { cwd: site, encoding: 'utf8' });
  assert.equal(control.status, 0, control.stderr);
});

test('the build guard refuses by resolved identity, before the module runs', async () => {
  const { spawnSync } = await import('node:child_process');
  const { mkdtempSync, mkdirSync, writeFileSync, symlinkSync, existsSync, rmSync } = await import('node:fs');
  const { tmpdir } = await import('node:os');
  const { join } = await import('node:path');
  const guard = new URL('./forbid-sharp.mjs', import.meta.url).pathname;
  const root = mkdtempSync(join(tmpdir(), 'aip-guard-'));
  try {
    // Inert fixture packages: each writes a marker file if it is ever run.
    const pkg = (dir, name) => {
      mkdirSync(dir, { recursive: true });
      writeFileSync(join(dir, 'package.json'), JSON.stringify({ name, version: '1.0.0', main: 'index.js' }));
      writeFileSync(join(dir, 'index.js'), `require('node:fs').writeFileSync(${JSON.stringify(join(root, 'ran-'))} + ${JSON.stringify(name.replace('/', '_'))}, 'x');\n`);
    };
    pkg(join(root, 'node_modules', 'aliased'), 'css-what');                 // an alias: another folder name
    pkg(join(root, 'node_modules', 'svgo'), 'innocent');                    // the folder, by a relative path
    pkg(join(root, 'vendor', 'css-select'), 'css-select');                  // reached through a link
    symlinkSync(join(root, 'vendor', 'css-select'), join(root, 'node_modules', 'linked'));
    pkg(join(root, 'node_modules', 'aliased-too'), 'domutils');             // the same three ways, for domutils
    pkg(join(root, 'node_modules', 'domutils'), 'innocent-utils');
    pkg(join(root, 'vendor', 'linked-utils'), 'domutils');
    symlinkSync(join(root, 'vendor', 'linked-utils'), join(root, 'node_modules', 'linked-too'));
    pkg(join(root, 'node_modules', '@img', 'sharp-x'), 'innocent-too');     // a scoped folder
    pkg(join(root, 'node_modules', 'harmless'), 'harmless');                // the control
    const cases = [['aliased', 'css-what'], ['./node_modules/svgo/index.js', 'svgo'], ['linked', 'css-select'],
                   ['aliased-too', 'domutils'], ['./node_modules/domutils/index.js', 'domutils'], ['linked-too', 'domutils'],
                   ['./node_modules/@img/sharp-x/index.js', '@img/sharp-x']];
    for (const [request, identity] of cases) {
      for (const code of [`require(${JSON.stringify(request)})`,
                          `import(${JSON.stringify(request)}).then(() => process.exit(0), e => { console.error(e.message); process.exit(1); })`]) {
        const run = spawnSync(process.execPath, ['--import', guard, '-e', code], { cwd: root, encoding: 'utf8' });
        assert.notEqual(run.status, 0, code);
        assert.match(run.stderr, new RegExp(`forbid-sharp: the build tried to load "${request.replace(/[./]/g, '\\$&')}", which is ${identity.replace('/', '\\/')}`), code);
      }
    }
    assert.deepEqual(['css-what', 'innocent', 'css-select', 'domutils', 'innocent-utils', 'innocent-too'].filter(n => existsSync(join(root, `ran-${n}`))), [],
      'a refused fixture ran');
    // control: an ordinary package still loads, by require and by import, under the guard
    for (const code of ["require('harmless')", "import('harmless').then(() => process.exit(0), e => { console.error(e.message); process.exit(1); })"]) {
      rmSync(join(root, 'ran-harmless'), { force: true });
      const ok = spawnSync(process.execPath, ['--import', guard, '-e', code], { cwd: root, encoding: 'utf8' });
      assert.equal(ok.status, 0, ok.stderr);
      assert.ok(existsSync(join(root, 'ran-harmless')), code);
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('the build guard, a second line, refuses sharp and svgo\'s chain by require and by import', async () => {
  const { spawnSync } = await import('node:child_process');
  const guard = new URL('./forbid-sharp.mjs', import.meta.url).pathname;
  // svgo, css-select, css-what and domutils are in the lock (astro depends on svgo) but never loaded:
  // the site configures no SVG optimiser.
  for (const name of ['sharp', 'svgo', 'css-select', 'css-what', 'css-what/package.json', 'domutils', 'domutils/package.json']) {
    for (const code of [`require('${name}')`, `import('${name}').then(() => process.exit(0), e => { console.error(e.message); process.exit(1); })`]) {
      const run = spawnSync(process.execPath, ['--import', guard, '-e', code], { cwd: new URL('..', import.meta.url).pathname, encoding: 'utf8' });
      assert.notEqual(run.status, 0, code);
      assert.match(run.stderr, new RegExp(`forbid-sharp: the build tried to load "${name}"`), code);
    }
  }
  // control: the guard lets an installed package load
  const ok = spawnSync(process.execPath, ['--import', guard, '-e', "require('three')"], { cwd: new URL('..', import.meta.url).pathname, encoding: 'utf8' });
  assert.equal(ok.status, 0, ok.stderr);
});
