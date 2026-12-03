// @ts-check
import { fileURLToPath } from 'node:url';
import { defineConfig, passthroughImageService } from 'astro/config';
import sitemap from '@astrojs/sitemap';

import { SITE_ORIGIN } from './site-origin.mjs';
import { provenancePlugin } from './scripts/provenance.mjs';

const site = SITE_ORIGIN;

export default defineConfig({
  site,
  output: 'static',
  // Records which modules went into which output, for scripts/check-build.mjs.
  // assetsInlineLimit 0: every client script is its own same-origin file, never inlined into a
  // page, so the Content-Security-Policy (script-src 'self', site/headers) allows it.
  vite: {
    plugins: [provenancePlugin(fileURLToPath(new URL('.', import.meta.url)))],
    build: { assetsInlineLimit: 0 },
  },
  trailingSlash: 'always',
  // No runtime or build-time image processing: images are committed as files.
  image: { service: passthroughImageService() },
  integrations: [
    sitemap({
      filter: page => !new URL(page).pathname.startsWith('/404'),
    }),
  ],
});
