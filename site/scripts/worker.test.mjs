// The site's Worker (scripts/site-worker.mjs) and the installers it serves (public/install-v*.txt).
// Run with: node --test scripts/worker.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import worker from '../../scripts/site-worker.mjs';

const ORIGIN = 'https://agentinboxprotocol.com';
// Stands in for the uploaded assets: says which request reached them.
const ask = async (path, init) => {
  let seen;
  const answer = await worker.fetch(new Request(ORIGIN + path, init), {
    ASSETS: { fetch: async (request) => { seen = request; return new Response('from the assets'); } },
  });
  assert.equal(await answer.text(), 'from the assets');
  return seen;
};

test("a release's installer is answered with its .txt file, method and query kept", async () => {
  assert.equal((await ask('/install-v0.2.0')).url, `${ORIGIN}/install-v0.2.0.txt`);
  assert.equal((await ask('/install-v0.2.0', { method: 'HEAD' })).method, 'HEAD');
  assert.equal((await ask('/install-v10.20.30?x=1')).url, `${ORIGIN}/install-v10.20.30.txt?x=1`);
});

test('every other path reaches the assets as it was asked', async () => {
  for (const path of ['/nothing-here/', '/install-', '/install-v0.2', '/install-v0.2.0/', '/install-v0.2.0.txt',
    '/install-v0.2.0-rc.1', '/x/install-v0.2.0', '/install-v0.2.0%0A', '/INSTALL-v0.2.0', '//example.org/install-v0.2.0x']) {
    const request = new Request(ORIGIN + path);
    let seen;
    await worker.fetch(request, { ASSETS: { fetch: async (r) => { seen = r; return new Response(''); } } });
    assert.equal(seen, request, path);
  }
});

test('each installer is its own release\'s, filled in, and is not the template', () => {
  const files = readdirSync(new URL('../public/', import.meta.url)).filter((name) => name.startsWith('install-'));
  assert.ok(files.length > 0);
  for (const name of files) {
    const tag = /^install-(v\d+\.\d+\.\d+)\.txt$/.exec(name)?.[1];
    assert.ok(tag, `${name}: not install-v<version>.txt, so the Worker would not serve it`);
    const text = readFileSync(new URL(`../public/${name}`, import.meta.url), 'utf8');
    assert.equal(/^TAG='(.*)'$/m.exec(text)?.[1], tag, `${name}: its TAG line`);
    assert.match(text, /^COMMIT='(?!0{40})[0-9a-f]{40}'$/m, `${name}: its COMMIT line`);
  }
});
