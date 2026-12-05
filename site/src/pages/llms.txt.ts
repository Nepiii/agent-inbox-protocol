import type { APIRoute } from 'astro';
import { publishedPosts } from '../lib/blog';
import { SITE } from '../lib/site';
import { DOC_GROUPS, routeFor } from '../lib/docs-map';

// A plain index for language-model readers (llmstxt.org format).
export const GET: APIRoute = async ({ site }) => {
  const url = (path: string) => new URL(path, site).href;
  const posts = (await publishedPosts()).filter(post => !post.data.draft);
  const lines = [
    `# ${SITE.name}`,
    '',
    `> ${SITE.description} Status: ${SITE.status}.`,
    '',
    ...DOC_GROUPS.flatMap(g => ['## ' + g.label, ...g.pages.map(p => `- [${p.label}](${url(routeFor(p.id))}): ${p.description}`), '']),
    '## Schemas',
    `- [MCP tools of the agent inbox bridge](${url('/schemas/0.1/agent-tools.json')}): the three tools' input and result JSON Schemas (inbox_grants, inbox_ask, inbox_answer), as an MCP tools/list result`,
    '',
    '## Platforms',
    `- Not released yet. The release workflow's dry runs build and test the program for Linux x86_64 (glibc 2.35 or newer, and static with musl), Linux 64-bit Arm (aarch64, glibc 2.35 or newer) and macOS 14 or later on Apple silicon (the owner's commands and the agent bridge). The local test relay runs on Linux only. Details: [Install from a release](${url(routeFor('install'))}).`,
    '',
    '## Full text',
    `- [All documentation as Markdown](${url('/llms-full.txt')}): the Markdown source of every page above in one file (relative links resolve from each file's path in the repository)`,
    '',
    '## Source',
    `- [Repository](${SITE.repo}): every page above is rendered unchanged from a reviewed file there`,
  ];
  if (posts.length) {
    lines.push('', '## Blog', ...posts.map(p => `- [${p.data.title}](${url(`/blog/${p.id}/`)}): ${p.data.description}`));
  }
  return new Response(lines.join('\n') + '\n', { headers: { 'Content-Type': 'text/plain; charset=utf-8' } });
};
