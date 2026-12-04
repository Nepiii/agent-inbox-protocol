import type { APIRoute, GetStaticPaths } from 'astro';

import PUBLISHED from '../../../lib/published-schemas.json';

// The schemas listed in src/lib/published-schemas.json, and only those, served byte for byte
// from their reviewed repository sources so a reader or a client fetches them same-origin.
// The build's file-set check compares each served file with its source. The MCP tool
// contract, agent-tools.json, is intended to become the source of the bridge's tools/list.
const SOURCES = import.meta.glob<string>('../../../../../docs/spec/v0.1/schemas/*.json', {
  query: '?raw',
  import: 'default',
  eager: true,
});

export const getStaticPaths: GetStaticPaths = () =>
  Object.entries(PUBLISHED as Record<string, string>)
    .filter(([served]) => served.startsWith('schemas/0.1/'))
    .map(([served, source]) => {
      const text = SOURCES[`../../../../../${source}`];
      if (text === undefined) throw new Error(`published schema ${served}: no source at ${source}`);
      return { params: { name: served.slice('schemas/0.1/'.length).replace(/\.json$/, '') }, props: { text } };
    });

export const GET: APIRoute = ({ props }) =>
  new Response(props.text as string, { headers: { 'Content-Type': 'application/json; charset=utf-8' } });
