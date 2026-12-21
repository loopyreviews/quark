#!/usr/bin/env python3
"""Regenerate Quark's wordmark from the Macintosh Skeletal Filled font.

The word is shaped with HarfBuzz, so the font's own contextual joins, trimmed
letter forms and kerning are applied exactly as a browser would apply them.
The outlines are then read with fontTools and merged into one clean outline
with skia-pathops, so the overlapping join glyphs leave no seams when the SVG
is rasterised at small sizes.

The font file is not part of the repository (its licence does not allow
redistribution), so its path is given on the command line:

    python brand/tools/wordmark.py /path/to/MacintoshSkeletalFilled.otf

Requirements: fonttools, uharfbuzz and skia-pathops (see brand/README.md).
"""

from __future__ import annotations

import argparse
import sys
from pathlib import Path

try:
    import pathops
    import uharfbuzz as hb
    from fontTools.pens.svgPathPen import SVGPathPen
    from fontTools.pens.transformPen import TransformPen
    from fontTools.ttLib import TTFont
except ImportError as error:  # pragma: no cover - environment problem, not logic
    sys.exit(
        f"This script needs fonttools, uharfbuzz and skia-pathops ({error.name} is missing). "
        "Create a virtual environment and run: pip install fonttools uharfbuzz skia-pathops"
    )

WORD = "quark"

# The font keeps four forms of q and selects them by language (its `locl`
# feature), so a form is chosen by shaping under the language that asks for
# it. That way the joins on either side of the q are the font's own.
#
# The brand uses "noloop". Apple's default q closes its tail in a loop and
# the low-loop form drops it further; at small sizes both read as a g. The
# crossed q is unambiguous but its bar clots below 32 px. The plain
# descender reads as a q at every size and is the most constructed of the
# four, which suits the pixel-built star beside it.
Q_FORMS = {
    "default": "en",  # Apple's q: the tail closes in a loop.
    "crossed": "es",  # The tail crosses the stem.
    "noloop": "nl",  # A straight descender with no loop.
    "lowloop": "ro",  # The loop sits low on the descender.
}

# The joins live under contextual alternates and ligatures; kerning and
# cursive attachment place the letters. All of them are on by default in
# HarfBuzz, but naming them keeps the result independent of that default.
FEATURES = {"calt": True, "liga": True, "rlig": True, "kern": True, "curs": True}

# Font units per SVG unit. The font has 3000 units per em; dividing by ten and
# keeping one decimal keeps a third of a font unit of precision with short
# numbers.
SCALE = 10
PAD = 0  # The viewBox is the ink's bounding box; clear space is the user's.


def number(value: float) -> str:
    """Format a coordinate with at most one decimal and no trailing zeros."""
    text = f"{value:.1f}".rstrip("0").rstrip(".")
    return "0" if text in ("-0", "") else text


def shape(font_path: Path, q_form: str) -> tuple[list[tuple[str, int, int]], TTFont]:
    """Shape the word and return (glyph name, x, y) for each glyph, in font units."""
    blob = hb.Blob.from_file_path(str(font_path))
    font = hb.Font(hb.Face(blob))
    buf = hb.Buffer()
    buf.add_str(WORD)
    buf.direction = "ltr"
    buf.script = "Latn"
    buf.language = Q_FORMS[q_form]
    hb.shape(font, buf, FEATURES)

    tt = TTFont(str(font_path))
    order = tt.getGlyphOrder()
    placed = []
    x = 0
    for info, pos in zip(buf.glyph_infos, buf.glyph_positions):
        placed.append((order[info.codepoint], x + pos.x_offset, pos.y_offset))
        x += pos.x_advance
    return placed, tt


def outline(placed: list[tuple[str, int, int]], tt: TTFont) -> pathops.Path:
    """Draw the placed glyphs into one path and merge overlapping contours."""
    glyphs = tt.getGlyphSet()
    path = pathops.Path()
    pen = path.getPen(glyphSet=glyphs)
    for name, x, y in placed:
        glyphs[name].draw(TransformPen(pen, (1, 0, 0, 1, x, y)))
    # Union with nonzero winding: the bridges between letters overlap the
    # letters they join, and the merged outline has no internal edges.
    path.simplify(fix_winding=True, keep_starting_points=False)
    return path


def to_svg(path: pathops.Path) -> str:
    """Write the outline as a one-colour SVG, y flipped and scaled to SVG units."""
    xmin, ymin, xmax, ymax = path.bounds
    # Font y grows upwards and SVG y downwards: flip, scale, and move the
    # ink's top-left corner to the origin.
    transform = (1 / SCALE, 0, 0, -1 / SCALE, -xmin / SCALE + PAD, ymax / SCALE + PAD)
    pen = SVGPathPen(None, ntos=number)
    path.draw(TransformPen(pen, transform))
    width = number((xmax - xmin) / SCALE + 2 * PAD)
    height = number((ymax - ymin) / SCALE + 2 * PAD)
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {height}" '
        f'fill="currentColor" role="img" aria-label="Quark">'
        f'<path d="{pen.getCommands()}"/></svg>\n'
    )


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("font", type=Path, help="path to MacintoshSkeletalFilled.otf")
    parser.add_argument(
        "-o",
        "--out",
        type=Path,
        default=Path(__file__).resolve().parent.parent / "quark-wordmark.svg",
        help="where to write the SVG (default: brand/quark-wordmark.svg)",
    )
    parser.add_argument(
        "--q",
        choices=sorted(Q_FORMS),
        default="noloop",
        help="which of the font's four forms of q to use (default: noloop, the brand's choice)",
    )
    parser.add_argument("-v", "--verbose", action="store_true", help="print the shaped glyphs")
    args = parser.parse_args()

    if not args.font.is_file():
        print(
            f"No font file at {args.font}. Pass the path to MacintoshSkeletalFilled.otf; "
            "brand/README.md says where the font comes from.",
            file=sys.stderr,
        )
        return 1

    try:
        placed, tt = shape(args.font, args.q)
    except Exception as error:  # HarfBuzz and fontTools raise many types for a bad file.
        print(f"Could not read {args.font} as a font: {error}", file=sys.stderr)
        return 1

    family = (tt["name"].getDebugName(1) if "name" in tt else None) or "an unnamed font"
    if family != "Macintosh Skeletal Filled":
        # Any font with a q, u, a, r and k would shape; refuse rather than
        # quietly write a wordmark in the wrong typeface. The variable
        # version of the family is refused too: its default instance has
        # overlapping strokes rather than the static font's blended joins.
        print(
            f"{args.font} is {family}, not Macintosh Skeletal Filled. "
            "Pass the path to MacintoshSkeletalFilled.otf.",
            file=sys.stderr,
        )
        return 1

    missing = [name for name, _, _ in placed if name == ".notdef"]
    if missing:
        print(
            f"{args.font} has no glyphs for some letters of '{WORD}'. "
            "Check that it is Macintosh Skeletal Filled.",
            file=sys.stderr,
        )
        return 1

    if args.verbose:
        for name, x, y in placed:
            print(f"{name:24} x={x:6} y={y:6}", file=sys.stderr)

    svg = to_svg(outline(placed, tt))
    try:
        args.out.write_text(svg)
    except OSError as error:
        print(f"Could not write {args.out}: {error.strerror}.", file=sys.stderr)
        return 1
    print(f"Wrote {args.out} ({len(svg)} bytes).", file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main())
