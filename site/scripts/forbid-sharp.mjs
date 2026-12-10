// Loaded with `node --import` around the Astro build. sharp (and its LGPL
// libvips binaries) is an optional Astro dependency that this site never uses:
// the passthrough image service is configured. The audited install does not
// install sharp or any @img package at all (npm_not_installed in
// scripts/dependency-policy.json), so the build has nothing to load. This guard
// is a second line: if anything asks for sharp by name, the build fails.
//
// svgo (with css-select and css-what) is in the lock because astro depends on it, but astro
// loads it only for the opt-in SVG optimiser (svgoOptimizer), which this site never
// configures: the SVGs are read raw. The same guard fails the build if anything loads them.
import { register, createRequire } from 'node:module';

const FORBIDDEN = request =>
  request === 'sharp' || request.startsWith('sharp/') || request.startsWith('@img/sharp') ||
  ['svgo', 'css-select', 'css-what'].some(n => request === n || request.startsWith(`${n}/`));

register(new URL('./forbid-sharp-hooks.mjs', import.meta.url));

// CommonJS path: require('sharp') goes through Module._resolveFilename.
const Module = createRequire(import.meta.url)('module');
const original = Module._resolveFilename;
Module._resolveFilename = function (request, ...rest) {
  if (FORBIDDEN(request)) {
    throw new Error(`forbid-sharp: the build tried to load "${request}"; this site must not run it`);
  }
  return original.call(this, request, ...rest);
};
