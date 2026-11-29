// Loaded with `node --import` around the Astro build. sharp (and its LGPL
// libvips binaries) is an optional Astro dependency that this site never uses:
// the passthrough image service is configured. The audited install does not
// install sharp or any @img package at all (npm_not_installed in
// scripts/dependency-policy.json), so the build has nothing to load. This guard
// is a second line: if anything asks for sharp by name, the build fails.
import { register, createRequire } from 'node:module';

const FORBIDDEN = request =>
  request === 'sharp' || request.startsWith('sharp/') || request.startsWith('@img/sharp');

register(new URL('./forbid-sharp-hooks.mjs', import.meta.url));

// CommonJS path: require('sharp') goes through Module._resolveFilename.
const Module = createRequire(import.meta.url)('module');
const original = Module._resolveFilename;
Module._resolveFilename = function (request, ...rest) {
  if (FORBIDDEN(request)) {
    throw new Error(`forbid-sharp: the build tried to load "${request}"; this site must not run sharp`);
  }
  return original.call(this, request, ...rest);
};
