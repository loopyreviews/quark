// The sidebar file, docs/nav.yaml: the groups and pages in order, and the list of pages that
// exist. A page's title is its Markdown file's first `# ` heading; everything else about it (its
// URL, sidebar name, icon and description) lives here, so the Markdown stays plain for GitHub.
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { parse } from "yaml";

export interface NavPageSpec {
  /** The Markdown file, relative to the repository root. */
  file: string;
  /** "" for the home page (`/docs`), otherwise `/docs/<slug>`. */
  slug: string;
  /** The sidebar's name for the page, when shorter than its title. */
  label?: string;
  /** A Tabler outline icon. */
  icon: string;
  /** One sentence: the page's meta description, its search entry, llms.txt and its cards. */
  description: string;
}

export interface NavGroupSpec {
  title: string;
  pages: NavPageSpec[];
}

export interface Nav {
  /** The repository's web address; links to files that are not pages go there. */
  repository: string;
  /** The branch those links point at. */
  branch: string;
  groups: NavGroupSpec[];
}

const SLUG = /^(|[a-z0-9]+(?:-[a-z0-9]+)*(?:\/[a-z0-9]+(?:-[a-z0-9]+)*)*)$/;
/** Paths the site itself uses under /docs; a page can't take them. */
const RESERVED = new Set(["_assets", "404", "index", "llms", "llms-full"]);

function fail(message: string): never {
  throw new Error(`docs/nav.yaml: ${message}`);
}

export function loadNav(root: string, iconExists: (name: string) => boolean): Nav {
  const file = join(root, "docs/nav.yaml");
  const raw = parse(readFileSync(file, "utf8")) as Partial<Nav> | null;
  if (!raw || typeof raw !== "object") {
    fail("expected a mapping with `repository` and `groups`.");
  }
  if (typeof raw.repository !== "string" || !/^https:\/\/[^/]+\/.+/.test(raw.repository)) {
    fail("`repository` must be the repository's https address.");
  }
  if (!Array.isArray(raw.groups) || raw.groups.length === 0) {
    fail("`groups` must list at least one group.");
  }
  const slugs = new Set<string>();
  const files = new Set<string>();
  for (const g of raw.groups) {
    if (!g || typeof g.title !== "string" || !Array.isArray(g.pages) || g.pages.length === 0) {
      fail("every group needs a `title` and at least one page.");
    }
    for (const p of g.pages) {
      const where = `page ${JSON.stringify(p?.file ?? "?")} in ${JSON.stringify(g.title)}`;
      if (!p || typeof p.file !== "string" || !p.file.endsWith(".md")) {
        fail(`${where}: \`file\` must be a Markdown file relative to the repository root.`);
      }
      if (!existsSync(join(root, p.file))) {
        fail(`${where}: ${p.file} does not exist.`);
      }
      if (typeof p.slug !== "string" || !SLUG.test(p.slug) || RESERVED.has(p.slug.split("/")[0])) {
        fail(`${where}: \`slug\` must be "" or lowercase words joined by hyphens, and not one the site uses.`);
      }
      if (slugs.has(p.slug)) {
        fail(`${where}: the slug ${JSON.stringify(p.slug)} is taken by another page.`);
      }
      if (files.has(p.file)) {
        fail(`${where}: the file is listed twice.`);
      }
      if (typeof p.icon !== "string" || !iconExists(p.icon)) {
        fail(`${where}: \`icon\` ${JSON.stringify(p.icon)} is not a Tabler outline icon.`);
      }
      if (typeof p.description !== "string" || p.description.trim() === "") {
        fail(`${where}: \`description\` is required.`);
      }
      if (p.label !== undefined && typeof p.label !== "string") {
        fail(`${where}: \`label\` must be text.`);
      }
      slugs.add(p.slug);
      files.add(p.file);
    }
  }
  if (!slugs.has("")) {
    fail('one page must have the slug "" (the home page).');
  }
  return { repository: raw.repository.replace(/\/+$/, ""), branch: typeof raw.branch === "string" ? raw.branch : "main", groups: raw.groups };
}

/** A page's address on the site. */
export function href(slug: string): string {
  return slug === "" ? "/docs" : `/docs/${slug}`;
}
