import type { APIRoute } from 'astro';
import { DOC_GROUPS, routeFor } from '../lib/docs-map';
import { SITE } from '../lib/site';

// Every documentation page as Markdown, in one file for language-model readers: the Markdown
// source of each page in DOC_GROUPS (the reviewed files the HTML pages render), trailing
// whitespace trimmed, with its group, its page on this site and its source path.
// Read at build time by the bundler, so the paths hold wherever the built page runs.
const SOURCES = import.meta.glob<string>(['../../../docs/**/*.md', '../../../*.md'], {
  query: '?raw',
  import: 'default',
  eager: true,
});

export const GET: APIRoute = ({ site }) => {
  const parts = [
    `# ${SITE.name}: full documentation`,
    '',
    `> ${SITE.description} Status: ${SITE.status}.`,
    '',
    `Each section below is the Markdown source of one page of the documentation, a reviewed file of the repository (${SITE.repo}), with trailing whitespace trimmed. Its relative links resolve from that file's path in the repository (named in the line above each section), not from this URL: for working links, use the page on this site or the file in the repository.`,
  ];
  for (const group of DOC_GROUPS) {
    for (const page of group.pages) {
      const text = SOURCES[`../../../${page.file}`];
      if (text === undefined) throw new Error(`llms-full.txt: no source for ${page.file}`);
      parts.push('', '---', '', `<!-- ${group.label} / ${page.label} · ${new URL(routeFor(page.id), site).href} · source: ${page.file} -->`, '', text.trimEnd());
    }
  }
  return new Response(parts.join('\n') + '\n', { headers: { 'Content-Type': 'text/plain; charset=utf-8' } });
};
