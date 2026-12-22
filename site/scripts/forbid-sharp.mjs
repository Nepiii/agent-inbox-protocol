// Loaded with `node --import` around the Astro build. sharp (and its LGPL
// libvips binaries) is an optional Astro dependency that this site never uses:
// the passthrough image service is configured. The audited install does not
// install sharp or any @img package at all (npm_not_installed in
// scripts/dependency-policy.json), so the build has nothing to load. This guard
// is a second line: if anything asks for sharp by name, the build fails.
//
// svgo (with css-select, css-what and domutils) is in the lock because astro depends on it, but astro
// loads it only for the opt-in SVG optimiser (svgoOptimizer), which this site never
// configures: the SVGs are read raw. The same guard fails the build if anything loads them.
//
// Each module is checked twice before it runs: by the name asked for, and by what that name
// resolved to on disk (its real path's node_modules folders and its nearest package.json's
// name), so a link or an alias under another name is refused too (forbid-identity.mjs).
import { register, createRequire } from 'node:module';
import { forbiddenRequest, forbiddenTarget, refusal } from './forbid-identity.mjs';

register(new URL('./forbid-sharp-hooks.mjs', import.meta.url));

// CommonJS path: require() resolves through Module._resolveFilename before loading.
const Module = createRequire(import.meta.url)('module');
const original = Module._resolveFilename;
Module._resolveFilename = function (request, ...rest) {
  if (forbiddenRequest(request)) throw refusal(request);
  const filename = original.call(this, request, ...rest);
  const pkg = forbiddenTarget(filename);
  if (pkg) throw refusal(request, pkg);
  return filename;
};
