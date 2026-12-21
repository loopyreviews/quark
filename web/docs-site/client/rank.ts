// Ranking for the docs search, kept apart from the DOM so it can be tested. Every word of the
// query must appear somewhere in an entry (its page's title, group and description, its heading or
// its text); titles weigh most, then headings, then text. A page matches once as a page and once
// per section.

/** [href, title, label, group, description, sections: [id, heading, text][]] */
export type IndexPage = [string, string, string, string, string, [string, string, string][]];

export interface Hit {
  href: string;
  title: string;
  /** Where it is: the page for a section, the group for a page. */
  context: string;
  /** A piece of text around the first match, when the match is in the text. */
  snippet?: string;
  section: boolean;
  score: number;
}

export function words(query: string): string[] {
  return query
    .toLowerCase()
    .split(/[\s,.;:!?()[\]{}"'`]+/)
    .filter(Boolean)
    .map(stem);
}

/** A word over four letters without its plural or -y ending, so "priority" finds "priorities". */
export function stem(word: string): string {
  return word.length > 4 ? word.replace(/(ies|es|s|y)$/, "") : word;
}

function snippetOf(text: string, ws: string[]): string | undefined {
  const lower = text.toLowerCase();
  let at = -1;
  for (const w of ws) {
    const i = lower.indexOf(w);
    if (i >= 0 && (at < 0 || i < at)) {
      at = i;
    }
  }
  if (at < 0) {
    return undefined;
  }
  const start = Math.max(0, at - 40);
  const end = Math.min(text.length, at + 110);
  // Start and end on whole words.
  const from = start === 0 ? 0 : text.indexOf(" ", start) + 1 || start;
  const toSpace = text.lastIndexOf(" ", end);
  const to = end === text.length || toSpace <= from ? end : toSpace;
  return `${from > 0 ? "…" : ""}${text.slice(from, to).trim()}${to < text.length ? "…" : ""}`;
}

export function rank(index: IndexPage[], query: string, max = 12): Hit[] {
  const ws = words(query);
  if (ws.length === 0) {
    return [];
  }
  const hasAll = (s: string) => ws.every((w) => s.includes(w));
  const count = (s: string) => ws.filter((w) => s.includes(w)).length;
  const hits: Hit[] = [];
  for (const [href, title, label, group, description, sections] of index) {
    const name = `${title} ${label}`.toLowerCase();
    const pageText = `${name} ${group.toLowerCase()} ${description.toLowerCase()}`;
    if (hasAll(pageText)) {
      const score = 20 + count(name) * 8 + (name.startsWith(ws[0]) ? 10 : 0) + (hasAll(name) ? 10 : 0);
      hits.push({ href, title, context: group, section: false, score });
    }
    for (const [id, heading, text] of sections) {
      if (id === "") {
        continue;
      }
      const h = heading.toLowerCase();
      const t = text.toLowerCase();
      if (!hasAll(`${h} ${t} ${name}`)) {
        continue;
      }
      const inHeading = count(h);
      const inText = count(t);
      if (inHeading === 0 && inText === 0) {
        continue;
      }
      const score = inHeading * 6 + (hasAll(h) ? 6 : 0) + (h.startsWith(ws[0]) ? 3 : 0) + inText + (hasAll(t) ? 2 : 0);
      hits.push({
        href: `${href}#${id}`,
        title: heading,
        context: title,
        snippet: hasAll(h) ? undefined : snippetOf(text, ws),
        section: true,
        score,
      });
    }
    // The text before the first heading counts towards the page itself.
    const intro = sections.find((s) => s[0] === "");
    if (intro && !hasAll(pageText) && hasAll(`${pageText} ${intro[2].toLowerCase()}`)) {
      hits.push({ href, title, context: group, snippet: snippetOf(intro[2], ws), section: false, score: 4 + count(intro[2].toLowerCase()) });
    }
  }
  return hits.sort((a, b) => b.score - a.score || a.title.localeCompare(b.title)).slice(0, max);
}
