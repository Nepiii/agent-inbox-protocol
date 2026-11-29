import rss from '@astrojs/rss';
import { publishedPosts } from '../lib/blog';
import { SITE } from '../lib/site';

export async function GET(context) {
  const posts = (await publishedPosts()).filter(post => !post.data.draft);
  return rss({
    title: `${SITE.name} blog`,
    description: SITE.description,
    site: context.site,
    items: posts.map(post => ({
      title: post.data.title,
      description: post.data.description,
      pubDate: post.data.pubDate,
      link: `/blog/${post.id}/`,
    })),
  });
}
