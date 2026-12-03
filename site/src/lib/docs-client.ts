// Documentation pages: local search and copy buttons. Same-origin only: the search index is
// /docs/search.json, built from the reviewed files at build time; nothing leaves the site.
// Without JavaScript the search box stays hidden and the pages work as plain documents.
// /docs/#q=words opens a page with that search already run; the words stay in the fragment, so
// they are never sent to the server or in a referrer.

interface Section { title: string; heading: string; url: string; text: string }

let index: Section[] | null = null;
const MAX_RESULTS = 8;

async function loadIndex(): Promise<Section[]> {
  if (!index) {
    const response = await fetch('/docs/search.json', { credentials: 'omit', redirect: 'error', referrerPolicy: 'no-referrer' });
    index = response.ok ? ((await response.json()) as Section[]) : [];
  }
  return index;
}

function score(section: Section, words: string[]): number {
  const title = section.title.toLowerCase();
  const heading = section.heading.toLowerCase();
  const text = section.text.toLowerCase();
  let total = 0;
  for (const word of words) {
    if (!text.includes(word) && !heading.includes(word) && !title.includes(word)) return 0;
    total += (title.includes(word) ? 6 : 0) + (heading.includes(word) ? 4 : 0) + (text.includes(word) ? 1 : 0);
  }
  return total;
}

function snippet(text: string, word: string): string {
  const at = text.toLowerCase().indexOf(word);
  const start = Math.max(0, at - 50);
  return (start > 0 ? '… ' : '') + text.slice(start, start + 140) + (start + 140 < text.length ? ' …' : '');
}

function setupSearch(root: HTMLElement) {
  const input = root.querySelector('input');
  const results = root.querySelector('.results');
  if (!input || !results) return;
  root.hidden = false;
  const render = async () => {
    const words = input.value.toLowerCase().split(/\s+/).filter(w => w.length > 1);
    results.replaceChildren();
    if (!words.length) return;
    const found = (await loadIndex())
      .map(s => ({ s, n: score(s, words) }))
      .filter(r => r.n > 0)
      .sort((a, b) => b.n - a.n)
      .slice(0, MAX_RESULTS);
    if (!found.length) {
      const li = document.createElement('li');
      li.className = 'none';
      li.textContent = 'No match in the documentation.';
      results.append(li);
      return;
    }
    for (const { s } of found) {
      const li = document.createElement('li');
      const a = document.createElement('a');
      a.href = s.url;
      const strong = document.createElement('strong');
      strong.textContent = s.heading && s.heading !== s.title ? `${s.title} › ${s.heading}` : s.title;
      const small = document.createElement('span');
      small.textContent = snippet(s.text, words[0]);
      a.append(strong, small);
      li.append(a);
      results.append(li);
    }
  };
  const query = new URLSearchParams(window.location.hash.slice(1)).get('q');
  if (query) { input.value = query.slice(0, 100); void render(); }
  input.addEventListener('focus', () => { void loadIndex(); }, { once: true });
  input.addEventListener('input', () => { void render(); });
  input.addEventListener('keydown', event => {
    if (event.key === 'Escape') { input.value = ''; results.replaceChildren(); }
    if (event.key === 'Enter') {
      const first = results.querySelector('a');
      if (first) window.location.href = first.href;
    }
  });
}

function setupCopy() {
  for (const pre of document.querySelectorAll<HTMLPreElement>('.doc pre')) {
    const code = pre.querySelector('code');
    if (!code) continue;          // only code blocks; never the button's own label
    const button = document.createElement('button');
    button.type = 'button';
    button.className = 'copy';
    button.textContent = 'Copy';
    button.addEventListener('click', async () => {
      try {
        await navigator.clipboard.writeText(code.textContent ?? '');
        button.textContent = 'Copied';
      } catch {
        button.textContent = 'Select and copy';
      }
      setTimeout(() => { button.textContent = 'Copy'; }, 1600);
    });
    pre.classList.add('has-copy');
    pre.append(button);
  }
}

const search = document.querySelector<HTMLElement>('[data-docs-search]');
if (search) setupSearch(search);
setupCopy();
