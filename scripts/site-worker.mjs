// The Worker that serves the website on Cloudflare. All it does is hand each request to
// the static assets uploaded with it (scripts/site-deploy.py). Assets are matched first, so
// this code runs only for paths with no file; the assets configuration then answers with
// the site's 404 page. It adds no header, cookie or script.
export default {
  async fetch(request, env) {
    return env.ASSETS.fetch(request);
  },
};
