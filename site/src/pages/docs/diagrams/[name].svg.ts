import type { APIRoute, GetStaticPaths } from 'astro';

// The guide's diagrams (docs/guide/diagrams/*.svg), served unchanged from this site so the docs
// pages load no image from elsewhere. Read by the bundler at build time.
const DIAGRAMS = import.meta.glob<string>('../../../../../docs/guide/diagrams/*.svg', {
  query: '?raw',
  import: 'default',
  eager: true,
});

export const getStaticPaths: GetStaticPaths = () =>
  Object.entries(DIAGRAMS).map(([file, svg]) => ({
    params: { name: file.split('/').pop()!.replace(/\.svg$/, '') },
    props: { svg },
  }));

export const GET: APIRoute = ({ props }) =>
  new Response(props.svg as string, { headers: { 'Content-Type': 'image/svg+xml; charset=utf-8' } });
