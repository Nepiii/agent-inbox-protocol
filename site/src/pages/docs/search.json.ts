import type { APIRoute } from 'astro';
import { getCollection } from 'astro:content';
import { DOC_PAGES, routeFor } from '../../lib/docs-map';
import { entryId } from '../../lib/guide-loader';

// The documentation search index, built from the reviewed files at build time and served
// from this site (lib/docs-client.ts fetches it; nothing is sent anywhere). One entry per
// section: the page title, the h2/h3 heading, its anchor, and the section's plain text.
const MAX_TEXT = 1200;

const decode = (s: string) =>
  s.replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&quot;/g, '"').replace(/&#39;|&#x27;/g, "'").replace(/&amp;/g, '&');
const plain = (html: string) => decode(html.replace(/<[^>]+>/g, ' ')).replace(/\s+/g, ' ').trim();

export const GET: APIRoute = async () => {
  const entries = new Map((await getCollection('docs')).map(e => [e.id, e]));
  const sections: { title: string; heading: string; url: string; text: string }[] = [];
  for (const page of DOC_PAGES) {
    const html = entries.get(entryId(page.id))?.rendered?.html ?? '';
    const title = plain(html.match(/<h1[^>]*>([\s\S]*?)<\/h1>/)?.[1] ?? page.label);
    const parts = html.split(/(?=<h[23][^>]*\sid="[^"]+"[^>]*>)/);
    for (const part of parts) {
      const head = part.match(/^<h[23][^>]*\sid="([^"]+)"[^>]*>([\s\S]*?)<\/h[23]>/);
      const body = head ? part.slice(head[0].length) : part.replace(/<h1[^>]*>[\s\S]*?<\/h1>/, '');
      const text = plain(body).slice(0, MAX_TEXT);
      if (!text && !head) continue;
      sections.push({
        title,
        heading: head ? plain(head[2]) : '',
        url: routeFor(page.id) + (head ? `#${head[1]}` : ''),
        text,
      });
    }
  }
  return new Response(JSON.stringify(sections), { headers: { 'Content-Type': 'application/json' } });
};
