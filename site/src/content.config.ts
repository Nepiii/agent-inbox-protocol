import { defineCollection, z } from 'astro:content';
import { glob } from 'astro/loaders';
import { guideLoader } from './lib/guide-loader';

// The plain-language guide lives in the repository (docs/guide) and is reviewed
// there. The site renders it as-is, so the site says exactly what the guide says.
const docs = defineCollection({
  loader: guideLoader(),
});

const blog = defineCollection({
  loader: glob({ pattern: '*.md', base: './src/content/blog' }),
  schema: z.object({
    title: z.string().max(70),
    description: z.string().min(50).max(160),
    pubDate: z.coerce.date(),
    updatedDate: z.coerce.date().optional(),
    cover: z.string().regex(/^\/images\/blog\/[a-z0-9-]+\.(webp|png|jpg)$/),
    coverAlt: z.string().min(10),
    tags: z.array(z.string()).default([]),
    // Every post starts as a draft. A draft is built for local review only and
    // never appears in production pages, the sitemap, RSS or llms.txt.
    draft: z.boolean().default(true),
  }),
});

export const collections = { docs, blog };
