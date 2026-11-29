// Content loader for the repository's plain-language guide (docs/guide).
// The site renders those files as-is, so it says exactly what the reviewed guide
// says. Only relative links change: links between guide pages become site
// routes, and links to other repository files (spec, threat model, decisions,
// SECURITY.md) point to GitHub.
import fs from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import type { Loader } from 'astro/loaders';

export const REPO_URL = 'https://github.com/Nepiii/agent-inbox-protocol';
const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../../..');
const guideDir = path.join(repoRoot, 'docs/guide');

const idFor = (file: string) => {
  const name = path.basename(file, '.md');
  return name === 'README' ? 'readme' : name;
};
const routeFor = (id: string) => (id === 'readme' ? '/docs/' : `/docs/${id}/`);

export function rewriteLink(url: string, fromFile: string): string {
  if (/^[a-z][a-z0-9+.-]*:/i.test(url) || url.startsWith('#') || url.startsWith('/')) return url;
  const [target, hash] = url.split('#');
  const anchor = hash ? `#${hash}` : '';
  const absolute = path.resolve(path.dirname(fromFile), target);
  if (path.dirname(absolute) === guideDir && absolute.endsWith('.md')) return routeFor(idFor(absolute)) + anchor;
  const rel = path.relative(repoRoot, absolute);
  if (rel.startsWith('..')) return url;
  const kind = target.endsWith('/') ? 'tree' : 'blob';
  return `${REPO_URL}/${kind}/main/${rel.split(path.sep).join('/')}${anchor}`;
}

/** Rewrites inline Markdown links `[text](target)`; the guide uses no other link form. */
export function rewriteLinks(markdown: string, fromFile: string): string {
  return markdown.replace(/(\]\()([^)\s]+)(\))/g, (_, open, target, close) => open + rewriteLink(target, fromFile) + close);
}

export function guideLoader(): Loader {
  return {
    name: 'guide-loader',
    async load({ store, renderMarkdown, generateDigest, watcher }) {
      const sync = async () => {
        store.clear();
        const files = (await fs.readdir(guideDir)).filter(f => f.endsWith('.md')).sort();
        for (const name of files) {
          const filePath = path.join(guideDir, name);
          const raw = await fs.readFile(filePath, 'utf8');
          const body = rewriteLinks(raw, filePath);
          store.set({
            id: idFor(filePath),
            data: {},
            body,
            filePath: path.relative(process.cwd(), filePath),
            digest: generateDigest(body),
            rendered: await renderMarkdown(body, { fileURL: pathToFileURL(filePath) }),
          });
        }
      };
      await sync();
      watcher?.add(guideDir);
      watcher?.on('change', file => { if (file.startsWith(guideDir)) void sync(); });
    },
  };
}
