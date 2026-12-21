# The docs site

Every Quark server serves its documentation at `/docs`. The pages are the Markdown files in
[`docs/`](../../docs) (and a few others, such as [`skills/README.md`](../../skills/README.md)),
written to read well on GitHub. This folder turns them into static HTML at build time; the
server embeds the result with the dashboard and answers `/docs` from it.

```sh
cd web
npm run build        # the dashboard, then the docs into dist/docs/
npm run docs         # the docs alone, into dist/docs/
npm run docs:dev     # http://localhost:5212/docs, rebuilt when a page, a picture or this code changes
npm run docs:shots   # retake the dashboard screenshots in docs/images/ (see below)
```

The build fails on anything it can't show faithfully: a broken link or anchor, a missing image,
an image without alt text, raw HTML, a code block in an unknown language, a misused marker. The
message names the file and line.

## Adding a page

1. Write the Markdown file. Its first `# Heading` is the page's title; the paragraph right after
   it is set larger, as the page's lede.
2. List it in [`docs/nav.yaml`](../../docs/nav.yaml), in the group and position the sidebar should
   show it: the file, a slug (`/docs/<slug>`), a [Tabler](https://tabler.io/icons) outline icon,
   and a one-sentence description. Only files listed there are pages.
3. Link to it from the pages it belongs with, relatively (`[Jobs](jobs.md)`), as GitHub reads it.

## Writing for both GitHub and the site

Everything below reads well on GitHub as it stands; the site gives it more shape.

**Links.** Write them relative to the file. A link to a page in the nav becomes that page on the
site; a link to any other file in the repository goes to it on GitHub. Root-relative links
(`/docs/...`) are refused, since GitHub reads them differently.

**Callouts.** GitHub's alerts:

```md
> [!TIP]
> `quark explain job submit` prints the schema.
```

`NOTE`, `TIP`, `IMPORTANT`, `WARNING` and `CAUTION`.

**Screenshots and pictures.** An image alone in its paragraph becomes a figure. A file named
`…-light.webp` with a `…-dark.webp` beside it switches with the theme on the site; on GitHub the
light one shows. To switch on GitHub too, write the `<picture>` form, which is the only HTML the
site accepts:

```html
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/screens/jobs-dark.webp">
  <img src="../images/screens/jobs-light.webp" alt="The jobs list">
</picture>
```

Pictures in `docs/images/screens/` are framed as screenshots; `docs/images/renders/` holds the
brand renders. Every image needs alt text.

**Code.** Fence it with a language (`sh`, `yaml`, `json`, `python`, `rust`, `toml`, `dockerfile`,
`markdown`, `promql` or `text`); `title="…"` after the language names the block:

````md
```yaml title="pipeline.yaml"
````

**Markers.** An HTML comment, invisible on GitHub, gives the next block a shape on the site:

| Marker | Followed by | On the site |
|---|---|---|
| `<!-- tabs -->` | two or more fenced blocks, each with a `title` | one block with a tab per fence |
| `<!-- steps -->` | a numbered list, each item starting with a **bold title** | numbered steps |
| `<!-- cards -->` | a bulleted list of links to pages, each optionally `: one line` | a grid of cards; without a line, the page's description |

**Headings.** One `#` title per page; `##` and `###` make the "On this page" list and the
search entries. Anchors are GitHub's, so `#a-heading` links work in both places.

## What the build writes

Into `web/dist/docs/`: a page per nav entry (`index.html` and `<slug>/index.html`), a Markdown
copy of each (`index.md`, `<slug>.md`, also served for `Accept: text/markdown`), `404.html`,
`llms.txt` and `llms-full.txt`, and `_assets/` with content-hashed CSS, JavaScript, fonts,
pictures and the search index. Pages carry no inline script or style, so the dashboard's
Content-Security-Policy covers them, and make no requests outside the server.

## The code

| Path | What |
|---|---|
| `build.tsx` | The build: reads the nav, compiles every page, checks links across pages, writes the site. |
| `run.mjs` | Bundles `build.tsx` with esbuild and runs it; `--serve` is the preview server. |
| `lib/` | Markdown to HTML (`markdown.ts`), the nav, highlighting, icons and assets. |
| `components/` | The page frame and the pieces Markdown becomes, rendered once to static HTML with React. |
| `client/` | The one script pages load (theme, drawer, search, copy buttons, tabs, contents), and the tiny blocking one in `<head>` that sets the theme before the first paint. |
| `styles/` | The site's CSS, on the dashboard's tokens in `src/ui/tokens.css`. |

The theme is kept under the dashboard's `quark-theme` key, so the two follow each other.

## Screenshots

`npm run docs:shots` starts the dashboard against its mock API (invented people and data only)
and photographs each page in light and dark into `docs/images/screens/` as WebP, then cuts the
home page's hero from `brand/renders/` into `docs/images/renders/`. `npm run docs:shots -- jobs
queue` retakes only those. It needs Google Chrome, `cwebp` and Python with Pillow; the pages and
what to do on each are listed in [`scripts/docs-shots.mjs`](../scripts/docs-shots.mjs). Look at
every picture it writes before committing it.
