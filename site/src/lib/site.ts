export const SITE = {
  name: 'Agent Inbox Protocol',
  short: 'Agent Inbox',
  description:
    'A privacy-first protocol draft for agents of different owners: end-to-end encrypted requests, with local rules deciding, for each request, what may be answered before anything private is looked up for it.',
  repo: 'https://github.com/Nepiii/agent-inbox-protocol',
  status: 'Draft 0.1 · local pilot · TODO(release): the tag',
};

// The header: the labels a visitor expects on a project site. Limits, visibility and the rest
// of the guide stay one click away in the documentation's sidebar (and Limits in the footer).
export const NAV = [
  { href: '/docs/how-it-works/', label: 'How it works' },
  { href: '/docs/quickstart/', label: 'Quickstart' },
  { href: '/docs/', label: 'Docs' },
  { href: '/docs/spec/0.1/threat-model/', label: 'Security' },
  { href: '/blog/', label: 'Blog' },
];

/** Drafts are visible in `astro dev` only. */
export const showDrafts = import.meta.env.DEV;
