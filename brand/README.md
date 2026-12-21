# Quark brand

Quark's name is set in a joined script, and its mark is a four-pointed star with rounded
points. Both take the colour of the text around them: white on the product's night colour,
`#10120f`, and the product's ink, `#181d16`, on a light ground. Nothing in the brand is
coloured.

| File | What it is |
|---|---|
| `quark-wordmark.svg` | The word `quark` in Macintosh Skeletal Filled, as one merged outline. |
| `quark-mark.svg` | The star on a 24 × 24 box, its points touching the edges. Use it from 24 px up. |
| `quark-mark-small.svg` | The star cut for small sizes, on a 16 × 16 box: a fuller body and rounder points. Use it below 24 px. |
| `quark-icon.svg` | The white star on a rounded night tile: the app icon, for a place that needs a square of its own. |
| `quark-lockup.svg` | The star and the wordmark side by side: the main logo. |
| `favicon.svg` | The icon with the small cut of the star, for 16 to 32 px. |
| `apple-touch-icon.png` | 180 px: the white star on the night colour. The system rounds the corners. |
| `og.png` | 1200 × 630: the white lockup on the night colour, for link previews. |
| `tools/wordmark.py` | Regenerates the wordmark from the font file. |
| `tools/mark.py` | Generates the star, the icon and the favicon from two numbers. |
| `tools/lockup.py` | Composes the lockup, touch icon and preview image from the wordmark and the star. |

The star, the small cut, the lockup and the wordmark fill with `currentColor`, so they take
the text colour of the surface they sit on: white on night, ink on a light ground.

```html
<span style="color: #fff; background: #10120f"><!-- quark-lockup.svg, inlined --></span>
<span style="color: #181d16; background: #fff"><!-- quark-lockup.svg, inlined --></span>
<img src="/brand/quark-icon.svg" alt="Quark" style="height: 32px">
<link rel="icon" href="/brand/favicon.svg" type="image/svg+xml">
<link rel="apple-touch-icon" href="/brand/apple-touch-icon.png">
<meta property="og:image" content="/brand/og.png">
```

Inline those four SVGs, or use them as a CSS mask: an `<img>` cannot inherit `currentColor` and
draws them in black. The icon and the favicon carry their own colours and work as an `<img>`.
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

**The icon** is the star at about two thirds of a night tile whose corners are rounded by
just under a quarter of its side.

## Colour

The star and the word are white (`#ffffff`) on night (`#10120f`) and ink (`#181d16`) on a
light ground: one colour for both, with nothing around them. The tile belongs to the app icon.
Do not put it around the star to make a logo for a light ground. Do not tint the star or the
word, and do not set them on a colour or a photograph they are hard to read against.

## Clear space and minimum size

- **Clear space**: keep a quarter of the star's height clear on every side of the star, the
  icon and the lockup. For a lockup 28 px tall that is 5 px.
- **Minimum size**: the lockup and the wordmark at 24 px tall (the whole ink, descender to
  ascender). Below that the joins fill in. The star at 12 px, as `quark-mark-small.svg`; the
  icon and the favicon at 16 px. Use `quark-mark.svg` from 24 px up.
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
