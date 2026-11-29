// Loaded with `node --import` around the Astro build. sharp (and its LGPL
// libvips binaries) is an optional Astro dependency that this site never uses:
// the passthrough image service is configured. If anything resolves it during
// the build, the build fails, so "installed but never executed" is checked on
// every build, not assumed.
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
