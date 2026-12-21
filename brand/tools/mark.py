#!/usr/bin/env python3
"""Generate Quark's mark and favicon from the pixel grids below.

The mark is a four-pointed star drawn on a pixel grid: long vertical points,
shorter horizontal ones, concave stepped sides, and a diamond window cut out
of its core so it reads as a faceted crystal rather than a flat star. The
grids are the source of truth; edit them and run this script:

    python brand/tools/mark.py

It writes brand/quark-mark.svg, brand/quark-mark-small.svg and
brand/favicon.svg. Requirements:
fonttools and skia-pathops (see brand/README.md).
"""

from __future__ import annotations

import sys
from pathlib import Path

try:
    import pathops
    from fontTools.pens.svgPathPen import SVGPathPen
    from fontTools.pens.transformPen import TransformPen
except ImportError as error:  # pragma: no cover - environment problem, not logic
    sys.exit(
        f"This script needs fonttools and skia-pathops ({error.name} is missing). "
        "Create a virtual environment and run: pip install fonttools skia-pathops"
    )

BRAND = Path(__file__).resolve().parent.parent

# The mark: 17 cells wide and 23 tall. "#" is ink, "." is paper. The centre
# column and row are a single cell, so every point ends in a one-cell tip.
# The vertical points are four cells of needle and three of shaft; the
# horizontal ones are shorter. Each diagonal side of the window is a
# staircase three cells across, about two cells thick: when the star stands
# as tall as the word, that is the stroke weight of the wordmark.
MARK = [
    "........#........",
    "........#........",
    "........#........",
    "........#........",
    ".......###.......",
    ".......###.......",
    ".......###.......",
    "......#####......",
    ".....###.###.....",
    "....###...###....",
    "...###.....###...",
    "#####.......#####",
    "...###.....###...",
    "....###...###....",
    ".....###.###.....",
    "......#####......",
    ".......###.......",
    ".......###.......",
    ".......###.......",
    "........#........",
    "........#........",
    "........#........",
    "........#........",
]

# The same star redrawn for 16 pixels, the way type is hinted for small
# sizes: the master scaled to 16 px puts its edges between pixels and blurs.
# This cut keeps the master's one-pixel tips, stepped sides and diamond
# window, with every edge on a whole pixel at 16, 32 and 48 px.
SMALL = [
    "......#......",
    "......#......",
    ".....###.....",
    ".....###.....",
    "....#####....",
    "...###.###...",
    "..###...###..",
    "####.....####",
    "..###...###..",
    "...###.###...",
    "....#####....",
    ".....###.....",
    ".....###.....",
    "......#......",
    "......#......",
]

# Where the small cut sits on the favicon's 16 by 16 canvas. A 13 by 15 star
# cannot be centred on whole pixels; it sits half a pixel left of and above
# centre, which keeps it crisp.
SMALL_CANVAS = 16
SMALL_OFFSET = (1, 0)

# The favicon's ink on light and dark browser chrome: the product's ink, and
# the ink of its dark bands.
INK_LIGHT = "#181d16"
INK_DARK = "#ececea"


class GridError(ValueError):
    """A grid is not a usable drawing: ragged rows, unknown characters or no ink."""


def check(grid: list[str], name: str) -> None:
    """Refuse grids that would silently draw something other than intended."""
    if not grid or not grid[0]:
        raise GridError(f"The {name} grid is empty; it needs at least one row of cells.")
    width = len(grid[0])
    for number, row in enumerate(grid, start=1):
        if len(row) != width:
            raise GridError(
                f"Row {number} of the {name} grid has {len(row)} cells but row 1 has {width}; "
                "every row must be the same width."
            )
        unknown = set(row) - {"#", "."}
        if unknown:
            raise GridError(
                f"Row {number} of the {name} grid uses {''.join(sorted(unknown))!r}; "
                "only '#' (ink) and '.' (paper) are allowed."
            )
    if not any("#" in row for row in grid):
        raise GridError(f"The {name} grid has no ink cells.")


def outline(grid: list[str]) -> pathops.Path:
    """Merge the ink cells into one outline, holes included, in cell units."""
    path = pathops.Path()
    pen = path.getPen()
    for y, row in enumerate(grid):
        for x, cell in enumerate(row):
            if cell == "#":
                pen.moveTo((x, y))
                pen.lineTo((x + 1, y))
                pen.lineTo((x + 1, y + 1))
                pen.lineTo((x, y + 1))
                pen.closePath()
    # The union removes the edges between neighbouring cells, leaving the
    # star's stepped silhouette and the window as a counter-wound hole.
    path.simplify(fix_winding=True, keep_starting_points=False)
    return path


def number(value: float) -> str:
    """Format a coordinate with at most one decimal and no trailing zeros."""
    text = f"{value:.1f}".rstrip("0").rstrip(".")
    return "0" if text in ("-0", "") else text


def path_data(
    grid: list[str], scale: float = 1.0, dx: float = 0.0, dy: float = 0.0
) -> str:
    """SVG path data for a grid, scaled and moved (used by the lockup too)."""
    pen = SVGPathPen(None, ntos=number)
    outline(grid).draw(TransformPen(pen, (scale, 0, 0, scale, dx, dy)))
    # A rectilinear outline needs no explicit closing segment before Z, and
    # H/V commands keep the file short.
    return pen.getCommands()


def mark_svg() -> str:
    """The mark on its own, sized by its viewBox, in the current text colour."""
    width, height = len(MARK[0]), len(MARK)
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {height}" '
        f'fill="currentColor" role="img" aria-label="Quark">'
        f'<path d="{path_data(MARK)}"/></svg>\n'
    )


def favicon_svg() -> str:
    """The small cut on a 16 px canvas, inked for light or dark browser chrome."""
    dx, dy = SMALL_OFFSET
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {SMALL_CANVAS} {SMALL_CANVAS}">'
        f"<style>path{{fill:{INK_LIGHT}}}"
        f"@media (prefers-color-scheme:dark){{path{{fill:{INK_DARK}}}}}</style>"
        f'<path d="{path_data(SMALL, dx=dx, dy=dy)}"/></svg>\n'
    )


def small_svg() -> str:
    """The small cut on its 16 px canvas in the current text colour, for UI use."""
    dx, dy = SMALL_OFFSET
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {SMALL_CANVAS} {SMALL_CANVAS}" '
        f'fill="currentColor" role="img" aria-label="Quark">'
        f'<path d="{path_data(SMALL, dx=dx, dy=dy)}"/></svg>\n'
    )


def main() -> int:
    try:
        check(MARK, "mark")
        check(SMALL, "small")
    except GridError as error:
        print(error, file=sys.stderr)
        return 1
    width, height = len(SMALL[0]), len(SMALL)
    if SMALL_OFFSET[0] + width > SMALL_CANVAS or SMALL_OFFSET[1] + height > SMALL_CANVAS:
        print(
            f"The small grid ({width} by {height}) at offset {SMALL_OFFSET} does not fit "
            f"the {SMALL_CANVAS} px favicon canvas; make it smaller or move it.",
            file=sys.stderr,
        )
        return 1

    outputs = (
        ("quark-mark.svg", mark_svg()),
        ("quark-mark-small.svg", small_svg()),
        ("favicon.svg", favicon_svg()),
    )
    for name, svg in outputs:
        target = BRAND / name
        try:
            target.write_text(svg)
        except OSError as error:
            print(f"Could not write {target}: {error.strerror}.", file=sys.stderr)
            return 1
        print(f"Wrote {target} ({len(svg)} bytes).", file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main())
