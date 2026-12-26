// Which reviewed repository files the site renders as documentation, where, and in which
// sidebar group. The files are rendered as they are: the site adds navigation around them,
// never wording inside them. Links between listed files become site routes; links to any
// other repository file point to GitHub.

export interface DocPage {
  /** The repository file, relative to the repository root. */
  file: string;
  /** Content-collection id and URL slug below /docs/ ('' for the overview). */
  id: string;
  label: string;
  description: string;
}

export interface DocGroup {
  label: string;
  pages: DocPage[];
}

export const SPEC_VERSION = '0.1';

export const DOC_GROUPS: DocGroup[] = [
  {
    label: 'Get started',
    pages: [
      { file: 'docs/guide/README.md', id: '', label: 'Overview',
        description: 'What the Agent Inbox Protocol 0.1 draft is designed to do, who it is for, and how it relates to A2A and ACP.' },
      { file: 'docs/guide/start.md', id: 'start', label: 'Your inbox, step by step',
        description: 'For a person: get the program, reach the pilot relay, set up your inbox and pair it with someone else\'s, with the line that shows each step worked. Synthetic data only.' },
      { file: 'docs/guide/quickstart.md', id: 'quickstart', label: 'Quickstart',
        description: 'Two owners and a local relay, step by step: build, pair, write rules and facts, ask, approve and refuse. Local pilot with synthetic data only.' },
      { file: 'docs/guide/agent-quickstart.md', id: 'agent-quickstart', label: 'Quickstart for an AI agent',
        description: 'An AI agent asks through the MCP bridge: templates, grants, the bridge command, the JSON-RPC messages, an automatic answer and one the owner decides on.' },
      { file: 'docs/install.md', id: 'install', label: 'Install from a release',
        description: 'Install the current release, v0.2.1, in one line, or check its checksum and its build provenance attestation yourself; and how to upgrade from an earlier version.' },
    ],
  },
  {
    label: 'Learn',
    pages: [
      { file: 'docs/guide/how-it-works.md', id: 'how-it-works', label: 'How it works',
        description: 'Pairing, a request, the rule check before any private information is read, approval of the exact reply, and the release gate.' },
      { file: 'docs/guide/visibility.md', id: 'visibility', label: 'Who sees what',
        description: 'What the relay, the other owner\'s agent and a notification service can and cannot see in the 0.1 design.' },
      { file: 'docs/guide/limits.md', id: 'limits', label: 'Limits',
        description: 'What Agent Inbox Protocol 0.1 is not, what has been demonstrated on reviewed revisions, and what has not been shown.' },
    ],
  },
  {
    label: 'Build',
    pages: [
      { file: 'docs/cli.md', id: 'cli', label: 'The agent-inbox command',
        description: 'Reference for the agent-inbox command-line tool of the 0.1 pilot: init, pairing, rules and facts, asking, approving, and the agent bridge.' },
      { file: 'docs/two-machines.md', id: 'two-machines', label: 'Two machines',
        description: 'Running the 0.1 pilot across two machines: the sandboxed relay on one, an SSH tunnel to its socket, and agent-inbox on the other.' },
      { file: 'docs/spec/v0.1/agent-requester.md', id: 'spec/0.1/agent-requester', label: 'AI agents asking',
        description: 'The 0.1 agent requester interface: how an AI agent asks through its owner\'s inbox under a time-limited, template-bound grant.' },
    ],
  },
  {
    label: 'Security',
    pages: [
      { file: 'docs/spec/v0.1/threat-model.md', id: 'spec/0.1/threat-model', label: 'Threat model',
        description: 'The Agent Inbox Protocol 0.1 threat model: actors, assets, threats and the controls the draft relies on.' },
      { file: 'SECURITY.md', id: 'security', label: 'Reporting a vulnerability',
        description: 'How to report a security issue in Agent Inbox Protocol privately, and what happens next.' },
    ],
  },
  {
    label: 'Specification',
    pages: [
      { file: 'docs/spec/v0.1/protocol.md', id: 'spec/0.1', label: `Protocol ${SPEC_VERSION} (draft)`,
        description: 'The normative Agent Inbox Protocol 0.1 draft: trust model, data contract, and the wire limits and UTC time format a receiver checks after decrypting and decoding a message, before it handles the question or consults any rule or fact (section 5.1).' },
    ],
  },
  {
    label: 'Community',
    pages: [
      { file: 'CONTRIBUTING.md', id: 'contributing', label: 'Contributing',
        description: 'How to contribute to Agent Inbox Protocol: synthetic data only, reviewed pull requests, and how outside contributions are ported by the team.' },
    ],
  },
];

export const DOC_PAGES: DocPage[] = DOC_GROUPS.flatMap(g => g.pages);

export const routeFor = (id: string) => (id ? `/docs/${id}/` : '/docs/');

export const groupOf = (id: string) => DOC_GROUPS.find(g => g.pages.some(p => p.id === id))?.label ?? '';
