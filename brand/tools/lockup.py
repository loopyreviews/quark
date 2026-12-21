#!/usr/bin/env python3
"""Compose Quark's lockup, touch icon and link-preview image.

Reads brand/quark-wordmark.svg (from wordmark.py) and the mark's grid (from
mark.py), and writes:

- brand/quark-lockup.svg: the mark and the wordmark side by side;
- brand/apple-touch-icon.png: the mark on the ground colour, 180 px;
- brand/og.png: the lockup on the ground colour, 1200 by 630 px.

    python brand/tools/lockup.py

Requirements: fonttools, skia-pathops and resvg-py (see brand/README.md).
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

try:
    import resvg_py
    from fontTools.pens.svgPathPen import SVGPathPen
    from fontTools.pens.transformPen import TransformPen
    from fontTools.svgLib.path import parse_path

    import mark
except ImportError as error:  # pragma: no cover - environment problem, not logic
    sys.exit(
        f"This script needs fonttools, skia-pathops and resvg-py ({error.name} is missing). "
        "Create a virtual environment and run: pip install fonttools skia-pathops resvg-py"
    )

BRAND = mark.BRAND

# The star stands exactly as tall as the word's ink, from the top of the k
# to the foot of the q, so its horizontal points land in the middle of the
# lower-case letters. The gap between them is four of the star's cells.
GAP_CELLS = 4

# The product's ground and ink (see taste/rex).
GROUND = "#ffffff"
INK = "#181d16"

TOUCH_SIZE = 180
# Five pixels a cell puts every edge of the 17 by 23 star on a whole pixel
# and leaves a little over 30 px of ground above and below the needles and
# about 47 px at the sides.
TOUCH_CELL = 5

OG_WIDTH, OG_HEIGHT = 1200, 630
# The lockup spans a little over half the card, so it survives the square
# crop some apps make from the centre of a preview image.
OG_LOCKUP_WIDTH = 680


class LockupError(RuntimeError):
    """An input file is missing or not in the form this script writes."""


def read_wordmark(path: Path) -> tuple[str, float, float, float, float]:
    """Return the wordmark's path data and its viewBox."""
    try:
        text = path.read_text()
    except FileNotFoundError:
        raise LockupError(
            f"There is no wordmark at {path}. Run brand/tools/wordmark.py with the font first."
        ) from None
    except OSError as error:
        raise LockupError(f"Could not read {path}: {error.strerror}.") from None
    box = re.search(r'viewBox="([^"]+)"', text)
    paths = re.findall(r'<path[^>]*\sd="([^"]+)"', text)
    if not box or len(paths) != 1:
        raise LockupError(
            f"{path} is not in the form wordmark.py writes (one viewBox and one path). "
            "Regenerate it with brand/tools/wordmark.py."
        )
    try:
        x, y, w, h = (float(v) for v in box.group(1).split())
    except ValueError:
        raise LockupError(f"The viewBox in {path} is not four numbers.") from None
    return paths[0], x, y, w, h


def moved(d: str, scale: float, dx: float, dy: float) -> str:
    """Path data re-drawn through a scale and a move, rounded like the sources."""
    pen = SVGPathPen(None, ntos=mark.number)
    parse_path(d, TransformPen(pen, (scale, 0, 0, scale, dx, dy)))
    return pen.getCommands()


def lockup_paths() -> tuple[list[str], float, float]:
    """Path data for the mark and the wordmark in lockup units, and its size."""
    d, x, y, w, h = read_wordmark(BRAND / "quark-wordmark.svg")
    cell = h / len(mark.MARK)
    mark_width = cell * len(mark.MARK[0])
    gap = cell * GAP_CELLS
    star = mark.path_data(mark.MARK, scale=cell)
    word = moved(d, 1.0, mark_width + gap - x, -y)
    return [star, word], mark_width + gap + w, h


def lockup_svg() -> str:
    """The lockup, one colour, sized by its viewBox."""
    paths, width, height = lockup_paths()
    body = "".join(f'<path d="{d}"/>' for d in paths)
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {mark.number(width)} '
        f'{mark.number(height)}" fill="currentColor" role="img" aria-label="Quark">{body}</svg>\n'
    )


def touch_icon_png() -> bytes:
    """The mark centred on the ground colour, every edge on a whole pixel."""
    width = len(mark.MARK[0]) * TOUCH_CELL
    height = len(mark.MARK) * TOUCH_CELL
    # Whole-pixel offsets: an odd remainder leaves the star half a pixel left
    # of or above centre rather than blurring every edge.
    left = (TOUCH_SIZE - width) // 2
    top = (TOUCH_SIZE - height) // 2
    star = mark.path_data(mark.MARK, scale=TOUCH_CELL, dx=left, dy=top)
    svg = (
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{TOUCH_SIZE}" height="{TOUCH_SIZE}" '
        f'viewBox="0 0 {TOUCH_SIZE} {TOUCH_SIZE}">'
        f'<rect width="{TOUCH_SIZE}" height="{TOUCH_SIZE}" fill="{GROUND}"/>'
        f'<path fill="{INK}" d="{star}"/></svg>'
    )
    return bytes(resvg_py.svg_to_bytes(svg_string=svg, width=TOUCH_SIZE, height=TOUCH_SIZE))


def og_png() -> bytes:
    """The lockup centred on a 1200 by 630 card in the product's ground and ink."""
    paths, width, height = lockup_paths()
    scale = OG_LOCKUP_WIDTH / width
    dx = (OG_WIDTH - width * scale) / 2
    dy = (OG_HEIGHT - height * scale) / 2
    body = "".join(f'<path d="{moved(d, scale, dx, dy)}"/>' for d in paths)
    svg = (
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{OG_WIDTH}" height="{OG_HEIGHT}" '
        f'viewBox="0 0 {OG_WIDTH} {OG_HEIGHT}"><rect width="{OG_WIDTH}" height="{OG_HEIGHT}" '
        f'fill="{GROUND}"/><g fill="{INK}">{body}</g></svg>'
    )
    return bytes(resvg_py.svg_to_bytes(svg_string=svg, width=OG_WIDTH, height=OG_HEIGHT))


def main() -> int:
    try:
        mark.check(mark.MARK, "mark")
        outputs = (
            ("quark-lockup.svg", lockup_svg().encode()),
            ("apple-touch-icon.png", touch_icon_png()),
            ("og.png", og_png()),
        )
    except (LockupError, mark.GridError) as error:
        print(error, file=sys.stderr)
        return 1
    except ValueError as error:  # resvg-py reports a render failure this way.
        print(f"Could not render the PNG images: {error}", file=sys.stderr)
        return 1
    for name, data in outputs:
        target = BRAND / name
        try:
            target.write_bytes(data)
        except OSError as error:
            print(f"Could not write {target}: {error.strerror}.", file=sys.stderr)
            return 1
        print(f"Wrote {target} ({len(data)} bytes).", file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main())
