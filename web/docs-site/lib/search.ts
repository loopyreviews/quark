// The search index: every page's title, sidebar name, group and description, and its text cut at
// the h2 and h3 headings. The browser fetches it the first time search opens and searches it
// itself (client/search.ts); nothing leaves the page.
import type { Compiled, PageInfo } from "./markdown.ts";

/** One page: [href, title, label, group, description, sections]. Sections: [id, heading, text]. */
export type IndexPage = [string, string, string, string, string, [string, string, string][]];

export function buildIndex(order: PageInfo[], compiled: Map<string, Compiled>): IndexPage[] {
  return order.map((p) => {
    const doc = compiled.get(p.href);
    const sections = (doc?.sections ?? []).map((s): [string, string, string] => [s.id, s.heading, s.text]);
    return [p.href, p.title, p.label === p.title ? "" : p.label, p.group, p.description, sections];
  });
}
