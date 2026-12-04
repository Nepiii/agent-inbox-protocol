import type { APIRoute, GetStaticPaths } from 'astro';

// The published schemas of the 0.1 specification (docs/spec/v0.1/schemas/*.json), served
// byte for byte from this site, so a reader or a client fetches them same-origin. The MCP
// tool contract, agent-tools.json, is the source of the bridge's tools/list.
const SCHEMAS = import.meta.glob<string>('../../../../../docs/spec/v0.1/schemas/*.json', {
  query: '?raw',
  import: 'default',
  eager: true,
});

export const getStaticPaths: GetStaticPaths = () =>
  Object.entries(SCHEMAS).map(([file, text]) => ({
    params: { name: file.split('/').pop()!.replace(/\.json$/, '') },
    props: { text },
  }));

export const GET: APIRoute = ({ props }) =>
  new Response(props.text as string, { headers: { 'Content-Type': 'application/json; charset=utf-8' } });
