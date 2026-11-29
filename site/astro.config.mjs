// @ts-check
import { defineConfig, passthroughImageService } from 'astro/config';
import sitemap from '@astrojs/sitemap';

import { SITE_ORIGIN } from './site-origin.mjs';

const site = SITE_ORIGIN;

export default defineConfig({
  site,
  output: 'static',
  trailingSlash: 'always',
  // No runtime or build-time image processing: images are committed as files.
  image: { service: passthroughImageService() },
  integrations: [
    sitemap({
      filter: page => !new URL(page).pathname.startsWith('/404'),
    }),
  ],
});
