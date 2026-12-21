# Quark brand

Quark's name is set in a joined script, and its mark is a crystal star drawn on a pixel
grid. Both are one colour: every SVG fills with `currentColor`, so the artwork takes the
colour of the text around it. Emphasis comes from ink level, never from colour.

| File | What it is |
|---|---|
| `quark-wordmark.svg` | The word `quark` in Macintosh Skeletal Filled, as one merged outline. |
| `quark-mark.svg` | The star, on its 17 × 23 grid. Use it at 46 px tall and above. |
| `quark-mark-small.svg` | The star redrawn for small sizes on a 16 × 16 canvas. Use it at exactly 16, 32 or 48 px. |
| `quark-lockup.svg` | The mark and the wordmark side by side: the main logo. |
| `favicon.svg` | The small mark with its own colours: ink `#181d16` on light browser chrome, `#ececea` on dark (`prefers-color-scheme`). |
| `apple-touch-icon.png` | 180 px: the mark in ink on the white ground, every edge on a whole pixel. |
| `og.png` | 1200 × 630: the lockup in ink on white, for link previews. |
| `tools/wordmark.py` | Regenerates the wordmark from the font file. |
| `tools/mark.py` | Generates both marks and the favicon from the pixel grids it holds as data. |
| `tools/lockup.py` | Composes the lockup, touch icon and preview image from the wordmark and the mark. |

The SVGs are sized by `viewBox` alone. Set a height (or a width) in CSS and the other side
follows:

```html
<img src="/brand/quark-lockup.svg" alt="Quark" style="height: 28px">
<link rel="icon" href="/brand/favicon.svg" type="image/svg+xml">
<link rel="apple-touch-icon" href="/brand/apple-touch-icon.png">
<meta property="og:image" content="/brand/og.png">
```

To colour the artwork, set `color` on it or on its parent. Inline the SVG, or use it as a CSS
mask, if it has to follow the page's text colour. An `<img>` cannot inherit `currentColor` and
draws in black.

## The design

**The wordmark** is shaped by HarfBuzz with the font's own contextual joins, trimmed letter
forms, cursive attachment and kerning, so the letters join and space exactly as the type
designer made them. Nothing is respaced by hand. The overlapping join pieces are merged into
one outline so no seams show when it is rasterised. The font has four forms of `q`. The brand
uses the one with a plain descender: Apple's default `q` and the low-loop `q` both read as a
`g` at small sizes, and the crossed `q` blurs at its crossbar below 32 px.

**The mark** is a four-pointed star in the spirit of the nether star. Its vertical points
are long needles and its horizontal points are shorter. Its sides are concave staircases, and
a diamond window cut from the core makes it read as a cut crystal rather than a flat star. The
window's rim is about two cells thick, the stroke weight of the wordmark when the star
stands as tall as the word, so the ring reads as one more stroke of the script.

**The lockup** stands the star exactly as tall as the word's ink, from the top of the `k` to
the foot of the `q`. That puts the star's horizontal points in the middle of the lower-case
letters. The gap between star and word is four of the star's cells.

## Clear space and minimum size

- **Clear space**: keep four of the star's cells clear on every side: 4/23 of the mark's
  height, which is also the gap inside the lockup. For a lockup 28 px tall that is about
  5 px; for a mark 46 px tall, 8 px.
- **Minimum size**: the lockup and the wordmark at 24 px tall (the whole ink, descender to
  ascender). Below that the joins fill in. The mark at 16 px, as `quark-mark-small.svg` or
  `favicon.svg`. Use `quark-mark.svg` from 46 px up (two pixels a cell); it is sharpest at
  multiples of 23 px. Between 16 and 46 px use the small mark at 16, 32 or 48 px rather than
  scaling either drawing to an odd size.
- Do not stretch, outline, rotate, recolour in parts or add effects. Do not set the word in
  the font live: the outlines are the wordmark.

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
form of `q`. Pass `-v` to list the glyphs HarfBuzz chose. To change the star, edit the
`MARK` and `SMALL` grids in `tools/mark.py` (`#` is ink, `.` is paper) and run `mark.py`
and `lockup.py`. Keep the two drawings in step. The output is deterministic, so a
regenerated file that differs from the committed one means an input changed.

## The typeface

Macintosh Skeletal Filled is an unofficial filled rebuild of Apple's "Macintosh Skeletal"
hello-screen handwriting, published on GitHub as *Macintosh-Skeletal-Filled*. Its licence
allows personal, non-commercial use only and forbids redistribution, so the font file is not
in this repository (`brand/.gitignore` keeps font files out). The repository holds only the
outlines of the one word.
