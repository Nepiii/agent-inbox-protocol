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
  // Code blocks: Astro's default theme, with its comment grey (#6A737D, 3.05:1 on the site's code
  // background) made lighter (#9AA5B1, 6.3:1) for WCAG AA; scripts/site-browser-check.py checks it.
  markdown: {
    shikiConfig: {
      theme: 'github-dark',
      transformers: [{
        name: 'aip-comment-contrast',
        span(node) {
          const style = node.properties?.style;
          if (typeof style === 'string') node.properties.style = style.replace(/#6A737D/gi, '#9AA5B1');
        },
      }],
    },
  },
  // No runtime or build-time image processing: images are committed as files.
  image: { service: passthroughImageService() },
  integrations: [
    sitemap({
      // /join/ is for a person who was sent a link: it asks search engines to leave it out.
      filter: page => !['/404', '/join'].some(p => new URL(page).pathname.startsWith(p)),
    }),
  ],
});
