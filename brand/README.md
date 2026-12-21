# Quark brand

Quark's name is set in a joined script, and its mark is a four-pointed star with rounded
points. Both take the colour of the text around them, with nothing around them: white on the
product's night colour, `#10120f`, and the product's ink, `#181d16`, on a light ground.
Nothing in the brand is coloured.

| File | What it is |
|---|---|
| `quark-wordmark.svg` | The word `quark` in Macintosh Skeletal Filled, as one merged outline. |
| `quark-mark.svg` | The star on a 24 × 24 box, its points touching the edges. Use it from 24 px up. |
| `quark-mark-small.svg` | The star cut for small sizes, on a 16 × 16 box: a fuller body and rounder points. Use it below 24 px. |
| `quark-icon.svg` | The white star on a rounded night tile: the app icon, for a place that needs a square of its own. Never the mark on a page. |
| `quark-lockup.svg` | The star and the wordmark side by side: the main logo. |
| `favicon.svg` | The small cut of the star on its own, for 16 to 32 px: ink in a light theme, white in a dark one. |
| `apple-touch-icon.png` | 180 px: the white star on the night colour. The system rounds the corners. |
| `og.png` | 1200 × 630: the white lockup on the night colour: the plain link preview, for a place where the render in `renders/social.jpg` is too much. |
| `tools/wordmark.py` | Regenerates the wordmark from the font file. |
| `tools/mark.py` | Generates the star, the icon and the favicon from two numbers. |
| `tools/lockup.py` | Composes the lockup, touch icon and preview image from the wordmark and the star. |

The star, the small cut, the lockup and the wordmark fill with `currentColor`, so they take
the text colour of the surface they sit on: white on night, ink on a light ground.

```html
<span style="color: #fff; background: #10120f"><!-- quark-lockup.svg, inlined --></span>
<span style="color: #181d16; background: #f2f2f1"><!-- quark-lockup.svg, inlined --></span>
<link rel="icon" href="/brand/favicon.svg" type="image/svg+xml">
<link rel="apple-touch-icon" href="/brand/apple-touch-icon.png">
<meta property="og:image" content="/brand/social.jpg"><!-- renders/social.jpg -->
```

Inline those four SVGs, or use them as a CSS mask: an `<img>` cannot inherit `currentColor` and
draws them in black. The favicon sets its own colour from the browser's theme, and the app icon
carries its own; both work as an `<img>`.
The SVGs are sized by `viewBox` alone. Set a height (or a width) and the other side follows.

## The design

**The wordmark** is shaped by HarfBuzz with the font's own contextual joins, trimmed letter
forms, cursive attachment and kerning, so the letters join and space exactly as the type
designer made them. Nothing is respaced by hand. The overlapping join pieces are merged into
one outline so no seams show when it is rasterised. The font has four forms of `q`. The brand
uses the one with a plain descender: Apple's default `q` and the low-loop `q` both read as a
`g` at small sizes, and the crossed `q` blurs at its crossbar below 32 px.

**The star** has four equal points. Each side is a single arc of a circle that swings in
towards the centre, coming within 47% of the way from the centre to a point, and each point is
rounded by a small arc that meets both sides without a corner. It is one solid shape: no
facets, no gaps, no window. The small cut widens the waist to 50% and rounds the points
further, the way type is drawn heavier for small sizes.

**The lockup** centres the star on the middle of the lower-case letters, so its side points
land half way up them, and makes it 240/337 of the height of the word's ink (the top of the
`k` to the foot of the `q`): taller than the lower-case letters, shorter than the `k`. The gap
between star and word is a little over a fifth of the star's height.

**The app icon** is the star at about two thirds of a night tile whose corners are rounded by
just under a quarter of its side. It exists for app stores, home screens and other places that
crop to a square; on a page the star stands on its own.

## Colour

The star and the word are white (`#ffffff`) on night (`#10120f`) and ink (`#181d16`) on a
light ground: one colour for both, with nothing around them. The tile belongs to the app icon.
Do not put it around the star to make a logo for a light ground. Do not tint the star or the
word, and do not set them on a colour or a photograph they are hard to read against.

## Clear space and minimum size

- **Clear space**: keep a quarter of the star's height clear on every side of the star, the
  app icon and the lockup. For a lockup 28 px tall that is 5 px.
- **Minimum size**: the lockup and the wordmark at 24 px tall (the whole ink, descender to
  ascender). Below that the joins fill in. The star at 12 px, as `quark-mark-small.svg`; the
  app icon and the favicon at 16 px. Use `quark-mark.svg` from 24 px up.
- Do not stretch, outline, rotate, split into parts or add effects. Do not sharpen the points.
  Do not set the word in the font live: the outlines are the wordmark.

## Regenerating

The tools need Python 3.10 or later and four packages, pinned in `tools/requirements.txt`.
Install them into a virtual environment, not globally:

```sh
python3 -m venv .venv-brand
.venv-brand/bin/pip install -r brand/tools/requirements.txt

# The wordmark needs the font file (see below); the other two steps do not.
.venv-brand/bin/python brand/tools/wordmark.py /path/to/MacintoshSkeletalFilled.otf
.venv-brand/bin/python brand/tools/mark.py
.venv-brand/bin/python brand/tools/lockup.py
```

Run `lockup.py` last, because it reads the other two. `wordmark.py --q` picks a different
form of `q`. Pass `-v` to list the glyphs HarfBuzz chose. To change the star, edit `WAIST`
and `TIP` (and `SMALL_WAIST` and `SMALL_TIP` for the small cut) in `tools/mark.py`, then run
`mark.py` and `lockup.py`. The output is deterministic, so a regenerated file that differs
from the committed one means an input changed.

## The typeface

Macintosh Skeletal Filled is an unofficial filled rebuild of Apple's "Macintosh Skeletal"
hello-screen handwriting, published on GitHub as *Macintosh-Skeletal-Filled*. Its licence
allows personal, non-commercial use only and forbids redistribution, so the font file is not
in this repository (`brand/.gitignore` keeps font files out). The repository holds only the
outlines of the one word.

## Renders

Photographic art for pages and mail: frosted glass tiles, each with a dot-matrix face showing
the Quark star or one of the parts Quark is made of, and two header banners. There is one
pipeline per kind of image, all in `tools/renders/`:

- The tiles are a Blender scene, `tiles.py`, built from code and rendered with Cycles. No
  `.blend` file is kept.
- The social card is the same scene in its own layout, with the white lockup laid over it by
  `social.html` in headless Chrome, so the mark stays vector-sharp.
- The headers are `header.html`, captured with headless Chrome.

The images are saved as progressive JPEGs in `renders/`.

| File | Size (px) | What it is for |
|---|---|---|
| `renders/tiles-wide-dark.jpg`, `-light.jpg` | 3200 × 1800 (1600 × 900 at 2x) | A wide hero: tiles gathered to the right and top, clear floor at the lower left for a headline. |
| `renders/tiles-tall-dark.jpg`, `-light.jpg` | 1520 × 1920 (760 × 960 at 2x) | The art panel of the sign-in page: tiles across the whole frame. |
| `renders/social.jpg` | 1200 × 630 | Link previews: the tiles behind, the white lockup in front. It holds up at 600 px wide. |
| `renders/header-dark.jpg` | 2240 × 576 (1120 × 288 at 2x) | Mail header on dark: an aurora with a few stars, the white lockup centred. |
| `renders/header-light.jpg` | 2240 × 576 (1120 × 288 at 2x) | Mail header on light: a pastel wash, the lockup in ink centred. |

The floor of the dark renders is near night (`#10120f`) and of the light ones a warm grey near
`#f2f2f1`. The colour lives in the glass. On dark the icon is lit; on light it is set in ink
(`#181d16`), like the star everywhere else on light. The star is `quark-mark.svg`.

The tile icons are [Tabler Icons](https://tabler.io/icons) 3.24.0 (MIT) and the labels are set
in Geist 1.3.1 (SIL Open Font License). Neither is kept in this repository. The script reads
the icons from `web/node_modules/@tabler/icons` when that exists, and otherwise fetches both
from cdn.jsdelivr.net into `tools/renders/.cache/`, which git ignores. Every file is checked
against a SHA-256 pinned in `render.py` before it is used.

Regenerate them all with one command from the repository root:

```sh
python3 brand/tools/renders/render.py
```

It needs Python 3.10 or later with Pillow, Blender 5.3 (tested with 5.3.1), Google Chrome, and
a network connection the first time, to fill the cache. On an Apple M5 Max, with Cycles on the
GPU, the whole set takes about two and a half minutes. The first run on a machine takes a few
minutes more while Cycles compiles its GPU kernels. Without a GPU, Cycles renders the same scene
on the CPU, much more slowly.

Pass names to render only some (`render.py social header`), and `--seed N` for another scatter
of tiles. The same seed always gives the same scene: the same tiles, places, colours and icons.
The headers come out byte for byte the same. Cycles does not: two runs differ by a few pixel
values in a few pixels, and a render on another machine, GPU or driver may differ by a little
more. So the committed JPEGs are the artefact; regenerate them only to change them. `BLENDER=/path/to/blender` and
`CHROME=/path/to/chrome` point the script at other binaries.
