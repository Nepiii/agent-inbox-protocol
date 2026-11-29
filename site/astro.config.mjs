// @ts-check
import { defineConfig, passthroughImageService } from 'astro/config';
import sitemap from '@astrojs/sitemap';

// The public URL is set at deploy time. Local builds use localhost, and
// scripts/check-build.mjs refuses a production build without a real URL.
const site = process.env.SITE_URL || 'http://localhost:4321';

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
