// The Worker that serves the website on Cloudflare. All it does is hand each request to
// the static assets uploaded with it (scripts/site-deploy.py). Assets are matched first, so
// this code runs only for paths with no file. One kind of path is answered with a file of
// another name: a release's installer, /install-v<version>, is the file install-v<version>.txt
// (Decision 016: the address has no extension; a file needs one to have a content type). For
// every other path the assets configuration answers with the site's 404 page. It adds no
// header, cookie or script.
const INSTALLER = /^\/install-v\d+\.\d+\.\d+$/;

export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    if (!INSTALLER.test(url.pathname)) return env.ASSETS.fetch(request);
    url.pathname += '.txt';
    return env.ASSETS.fetch(new Request(url, request));
  },
};
