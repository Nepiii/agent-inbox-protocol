// Content loader for the repository's documentation (the files listed in docs-map.ts).
// The site renders those files as-is, so it says exactly what the reviewed files say. Only
// relative links change: links between listed files become site routes, diagrams in
// docs/guide/diagrams/ and the schemas in docs/spec/v0.1/schemas/ are served by the site
// itself (/docs/diagrams/, /schemas/0.1/), and links to other
// repository files (decisions, examples, source) point to GitHub.
import fs from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import type { Loader } from 'astro/loaders';
import { DOC_PAGES, routeFor } from './docs-map';

export const REPO_URL = 'https://github.com/Nepiii/agent-inbox-protocol';
const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../../..');
const routes = new Map(DOC_PAGES.map(p => [path.join(repoRoot, p.file), routeFor(p.id)]));
const diagramsDir = path.join(repoRoot, 'docs/guide/diagrams');
const schemasDir = path.join(repoRoot, 'docs/spec/v0.1/schemas');

/** The content-collection id of a page ('index' for the overview, whose slug is empty). */
export const entryId = (id: string) => id || 'index';

export function rewriteLink(url: string, fromFile: string): string {
  if (/^[a-z][a-z0-9+.-]*:/i.test(url) || url.startsWith('#') || url.startsWith('/')) return url;
  const [target, hash] = url.split('#');
  const anchor = hash ? `#${hash}` : '';
  const absolute = path.resolve(path.dirname(fromFile), target);
  const route = routes.get(absolute);
  if (route) return route + anchor;
  if (path.dirname(absolute) === diagramsDir && /^[a-z0-9-]+\.svg$/.test(path.basename(absolute))) {
    return `/docs/diagrams/${path.basename(absolute)}`;
  }
  if (path.dirname(absolute) === schemasDir && /^[a-z0-9-]+\.json$/.test(path.basename(absolute))) {
    return `/schemas/0.1/${path.basename(absolute)}${anchor}`;
  }
  const rel = path.relative(repoRoot, absolute);
  if (rel.startsWith('..')) return url;
  const kind = target.endsWith('/') ? 'tree' : 'blob';
  return `${REPO_URL}/${kind}/main/${rel.split(path.sep).join('/')}${anchor}`;
}

/** Rewrites inline Markdown links and images, `[text](target)` and `![alt](target)`; the
 * documentation uses no other link form. */
export function rewriteLinks(markdown: string, fromFile: string): string {
  return markdown.replace(/(\]\()([^)\s]+)(\))/g, (_, open, target, close) => open + rewriteLink(target, fromFile) + close);
}

export function guideLoader(): Loader {
  return {
    name: 'docs-loader',
    async load({ store, renderMarkdown, generateDigest, watcher }) {
      const sync = async () => {
        store.clear();
        for (const page of DOC_PAGES) {
          const filePath = path.join(repoRoot, page.file);
          const raw = await fs.readFile(filePath, 'utf8');
          const body = rewriteLinks(raw, filePath);
          store.set({
            id: entryId(page.id),
            data: {},
            body,
            filePath: path.relative(process.cwd(), filePath),
            digest: generateDigest(body),
            rendered: await renderMarkdown(body, { fileURL: pathToFileURL(filePath) }),
          });
        }
      };
      await sync();
      for (const page of DOC_PAGES) watcher?.add(path.join(repoRoot, page.file));
      watcher?.on('change', file => { if (routes.has(file)) void sync(); });
    },
  };
}
