import type { APIRoute } from 'astro';
import { publishedPosts } from '../lib/blog';
import { SITE } from '../lib/site';

// A plain index for language-model readers (llmstxt.org format).
export const GET: APIRoute = async ({ site }) => {
  const url = (path: string) => new URL(path, site).href;
  const posts = (await publishedPosts()).filter(post => !post.data.draft);
  const lines = [
    `# ${SITE.name}`,
    '',
    `> ${SITE.description} Status: ${SITE.status}.`,
    '',
    '## Guide',
    `- [Overview](${url('/docs/')}): what the 0.1 draft is designed to do and for whom`,
    `- [How it works](${url('/docs/how-it-works/')}): pairing, requests, rule check before retrieval, approval, release gate`,
    `- [Who sees what](${url('/docs/visibility/')}): relay, peer and notification service`,
    `- [Limits](${url('/docs/limits/')}): what exists, what has been shown and what has not`,
    '',
    '## Source',
    `- [Specification 0.1](${SITE.repo}/blob/main/docs/spec/v0.1/protocol.md)`,
    `- [Threat model](${SITE.repo}/blob/main/docs/spec/v0.1/threat-model.md)`,
    `- [Repository](${SITE.repo})`,
  ];
  if (posts.length) {
    lines.push('', '## Blog', ...posts.map(p => `- [${p.data.title}](${url(`/blog/${p.id}/`)}): ${p.data.description}`));
  }
  return new Response(lines.join('\n') + '\n', { headers: { 'Content-Type': 'text/plain; charset=utf-8' } });
};
