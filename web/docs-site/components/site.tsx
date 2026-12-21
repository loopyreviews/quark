// The docs' frame and pages, rendered to static HTML at build time. The frame is the dashboard's:
// a top bar on the ground with the lockup, the paper sidebar with one row per page, and the page
// on white beside it. No inline script anywhere: the theme is set before first paint by a small
// external script in the head, and everything interactive is wired up by one deferred bundle.
import type { ReactNode } from "react";
import type { Compiled, PageInfo, Picture as PictureData, TocItem } from "../lib/markdown.ts";
import { Icon } from "./icon.tsx";
import { CopyIcons, Picture, Prose } from "./prose.tsx";

export interface Shared {
  css: string;
  js: string;
  theme: string;
  font?: string;
  favicon: string;
  touchIcon: string;
  social: string;
  search: string;
  lockup: string;
  mark: string;
  repository: string;
  branch: string;
  groups: { title: string; pages: PageInfo[] }[];
}

function Head({ shared, title, description, markdown }: { shared: Shared; title: string; description: string; markdown?: string }) {
  return (
    <head>
      <meta charSet="utf-8" />
      <meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover" />
      <title>{title}</title>
      <meta name="description" content={description} />
      <meta name="color-scheme" content="light dark" />
      <meta name="theme-color" content="#ffffff" media="(prefers-color-scheme: light)" />
      <meta name="theme-color" content="#10120f" media="(prefers-color-scheme: dark)" />
      <meta property="og:type" content="article" />
      <meta property="og:title" content={title} />
      <meta property="og:description" content={description} />
      <meta property="og:image" content={shared.social} />
      <meta name="twitter:card" content="summary_large_image" />
      <link rel="icon" href={shared.favicon} type="image/svg+xml" />
      <link rel="apple-touch-icon" href={shared.touchIcon} />
      {markdown ? <link rel="alternate" type="text/markdown" href={markdown} /> : null}
      <script src={shared.theme} />
      {shared.font ? <link rel="preload" href={shared.font} as="font" type="font/woff2" crossOrigin="" /> : null}
      <link rel="stylesheet" href={shared.css} />
      <script src={shared.js} defer />
    </head>
  );
}

function Lockup({ shared }: { shared: Shared }) {
  return <span className="brand-art" dangerouslySetInnerHTML={{ __html: shared.lockup }} />;
}

function TopBar({ shared }: { shared: Shared }) {
  return (
    <header className="topbar">
      <button type="button" className="icon-btn menu-btn" aria-label="Menu" aria-expanded="false" aria-controls="sidebar" data-menu>
        <Icon name="menu-2" size={18} className="i-open" />
        <Icon name="x" size={18} className="i-close" />
      </button>
      <a className="brand" href="/docs" aria-label="Quark docs">
        <Lockup shared={shared} />
        <span className="brand-docs">Docs</span>
      </a>
      <div className="topbar-right">
        <button type="button" className="jump" data-search={shared.search} aria-label="Search" aria-keyshortcuts="Meta+K Control+K /">
          <Icon name="search" size={14} />
          <span className="jump-text">Search</span>
          <kbd className="kbd" data-kbd>
            ⌘K
          </kbd>
        </button>
        <a className="top-link" href="/">
          Dashboard
        </a>
        <button type="button" className="icon-btn theme-btn" aria-label="Switch theme" data-theme-toggle>
          <Icon name="moon" size={16} className="i-moon" />
          <Icon name="sun" size={16} className="i-sun" />
        </button>
      </div>
    </header>
  );
}

function Sidebar({ shared, current }: { shared: Shared; current?: string }) {
  return (
    <aside className="sidebar" id="sidebar" aria-label="Docs">
      <nav>
        {shared.groups.map((g) => (
          <div className="nav-group" key={g.title}>
            <h2 className="nav-group-title">{g.title}</h2>
            <ul className="nav-rows">
              {g.pages.map((p) => (
                <li key={p.href}>
                  <a className="nav-row" href={p.href} aria-current={p.href === current ? "page" : undefined}>
                    <Icon name={p.icon} size={15} />
                    <span className="nav-label">{p.label}</span>
                  </a>
                </li>
              ))}
            </ul>
          </div>
        ))}
      </nav>
    </aside>
  );
}

/** Icons the client bundle clones into the search results. */
function Templates() {
  return (
    <template id="docs-icons">
      <Icon name="file-text" size={15} className="i-page" />
      <Icon name="hash" size={15} className="i-section" />
    </template>
  );
}

function Frame({ shared, current, children, wide }: { shared: Shared; current?: string; children: ReactNode; wide?: boolean }) {
  return (
    <body className={wide ? "is-wide" : undefined}>
      <a className="skip" href="#content">
        Skip to content
      </a>
      <TopBar shared={shared} />
      <div className="frame">
        <Sidebar shared={shared} current={current} />
        <div className="scrim" data-scrim hidden />
        {children}
      </div>
      <Templates />
    </body>
  );
}

function Toc({ items, edit }: { items: TocItem[]; edit: string }) {
  return (
    <aside className="toc-col">
      {items.length > 1 ? (
        <nav className="toc" aria-label="On this page" data-toc>
          <p className="toc-title">On this page</p>
          <ul>
            {items.map((item) => (
              <li key={item.id} className={item.depth === 3 ? "toc-sub" : undefined}>
                <a href={`#${item.id}`}>{item.text}</a>
              </li>
            ))}
          </ul>
        </nav>
      ) : null}
      <a className="toc-edit" href={edit} rel="noopener">
        <Icon name="pencil" size={14} />
        Edit on GitHub
      </a>
    </aside>
  );
}

function Pager({ prev, next }: { prev?: PageInfo; next?: PageInfo }) {
  if (!prev && !next) {
    return null;
  }
  return (
    <nav className="pager" aria-label="Pages">
      {prev ? (
        <a className="pager-link pager-prev" href={prev.href} rel="prev">
          <Icon name="arrow-left" size={16} />
          <span>{prev.label}</span>
        </a>
      ) : (
        <span />
      )}
      {next ? (
        <a className="pager-link pager-next" href={next.href} rel="next">
          <span>{next.label}</span>
          <Icon name="arrow-right" size={16} />
        </a>
      ) : null}
    </nav>
  );
}

function CopyPage({ href }: { href: string }) {
  return (
    <button type="button" className="copy-page" data-copy-page={href} aria-label="Copy page as Markdown">
      <CopyIcons />
      <span>Copy page</span>
    </button>
  );
}

export function DocPage({ shared, page, doc, prev, next }: { shared: Shared; page: PageInfo; doc: Compiled; prev?: PageInfo; next?: PageInfo }) {
  const md = `${page.href === "/docs" ? "/docs/index" : page.href}.md`;
  const edit = `${shared.repository}/blob/${shared.branch}/${page.file}`;
  return (
    <html lang="en">
      <Head shared={shared} title={`${page.title} · Quark docs`} description={page.description} markdown={md} />
      <Frame shared={shared} current={page.href}>
        <main className="main" id="content">
          <article className="doc">
            <header className="doc-head">
              <h1>{page.title}</h1>
              <CopyPage href={md} />
            </header>
            <div className="prose">
              <Prose tree={doc.hast} />
            </div>
            <Pager prev={prev} next={next} />
          </article>
        </main>
        <Toc items={doc.toc} edit={edit} />
      </Frame>
    </html>
  );
}

export function HomePage({ shared, page, doc, next }: { shared: Shared; page: PageInfo; doc: Compiled; next?: PageInfo }) {
  return (
    <html lang="en">
      <Head shared={shared} title="Quark docs" description={page.description} markdown="/docs/index.md" />
      <Frame shared={shared} current={page.href} wide>
        <main className="main" id="content">
          <article className="doc doc-home">
            <header className="home-hero">
              {doc.hero ? <Picture pic={doc.hero as PictureData} eager className="home-art" /> : null}
              <h1>{page.title}</h1>
            </header>
            <div className="prose">
              <Prose tree={doc.hast} />
            </div>
            <Pager next={next} />
          </article>
        </main>
      </Frame>
    </html>
  );
}

export function NotFoundPage({ shared }: { shared: Shared }) {
  return (
    <html lang="en">
      <Head shared={shared} title="Page not found · Quark docs" description="This page is not in the docs." />
      <Frame shared={shared} wide>
        <main className="main" id="content">
          <div className="missing">
            <span className="brand-art missing-mark" aria-hidden="true" dangerouslySetInnerHTML={{ __html: shared.mark }} />
            <h1>Page not found</h1>
            <p>This page isn’t in the docs. It may have moved.</p>
            <a className="btn-primary" href="/docs">
              Docs home
            </a>
          </div>
        </main>
      </Frame>
    </html>
  );
}
