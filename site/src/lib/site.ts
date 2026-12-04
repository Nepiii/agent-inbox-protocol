export const SITE = {
  name: 'Agent Inbox Protocol',
  short: 'Agent Inbox',
  description:
    'A privacy-first protocol draft for agents of different owners: end-to-end encrypted requests, with local rules deciding, for each request, what may be answered before anything private is looked up for it.',
  repo: 'https://github.com/Nepiii/agent-inbox-protocol',
  status: 'Draft 0.1 · local pilot · TODO(release): the tag',
};

export const NAV = [
  { href: '/docs/', label: 'Docs' },
  { href: '/docs/how-it-works/', label: 'How it works' },
  { href: '/docs/visibility/', label: 'Who sees what' },
  { href: '/docs/limits/', label: 'Limits' },
  { href: '/blog/', label: 'Blog' },
];

/** Drafts are visible in `astro dev` only. */
export const showDrafts = import.meta.env.DEV;
