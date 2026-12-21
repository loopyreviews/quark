#!/usr/bin/env python3
"""Compose Quark's lockup, touch icon and link-preview image.

Reads brand/quark-wordmark.svg (from wordmark.py) and the star's geometry
(from mark.py), and writes:

- brand/quark-lockup.svg: the star and the wordmark side by side;
- brand/apple-touch-icon.png: the white star on the night colour, 180 px;
- brand/og.png: the white lockup on the night colour, 1200 by 630 px.

    python brand/tools/lockup.py

Requirements: fonttools and resvg-py (see brand/README.md).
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
        f"This script needs fonttools and resvg-py ({error.name} is missing). "
        "Create a virtual environment and run: pip install fonttools resvg-py"
    )

BRAND = mark.BRAND

# The word's ink runs from the top of the k to the foot of the q, and its
# lower-case letters sit in the middle of that: the ascender above them and
# the descender below are the same height. The star is centred on that
# middle, so its side points land half way up the lower-case letters, and it
# stands 240/337 of the ink's height: taller than the lower-case letters,
# shorter than the k.
STAR_SHARE = 240 / 337.2
# The gap between the star and the word, as a share of the star's height.
GAP_SHARE = 52 / 240

# The touch icon and the preview card are dark: the white star and lockup on
# the product's night colour (see taste/rex).
NIGHT = mark.NIGHT
WHITE = mark.WHITE

TOUCH_SIZE = 180
# The star's radius on the touch icon: two thirds of the way to the edge,
# so the points clear the rounded corners the system crops to.
TOUCH_STAR = 60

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
    pen = SVGPathPen(None, ntos=lambda value: mark.number(value, 1))
    parse_path(d, TransformPen(pen, (scale, 0, 0, scale, dx, dy)))
    return pen.getCommands()


def lockup_paths(digits: int = 1) -> tuple[list[str], float, float]:
    """Path data for the star and the wordmark in lockup units, and its size."""
    d, x, y, w, h = read_wordmark(BRAND / "quark-wordmark.svg")
    star_height = h * STAR_SHARE
    radius = star_height / 2
    gap = star_height * GAP_SHARE
    star = mark.path_data(radius, radius, h / 2, digits=digits)
    word = moved(d, 1.0, star_height + gap - x, -y)
    return [star, word], star_height + gap + w, h


def lockup_svg() -> str:
    """The lockup, one colour, sized by its viewBox."""
    paths, width, height = lockup_paths()
    body = "".join(f'<path d="{d}"/>' for d in paths)
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {mark.number(width, 1)} '
        f'{mark.number(height, 1)}" fill="currentColor" role="img" aria-label="Quark">{body}</svg>\n'
    )


def touch_icon_png() -> bytes:
    """The white star centred on the night colour. The system rounds the corners."""
    half = TOUCH_SIZE / 2
    svg = (
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{TOUCH_SIZE}" height="{TOUCH_SIZE}" '
        f'viewBox="0 0 {TOUCH_SIZE} {TOUCH_SIZE}">'
        f'<rect width="{TOUCH_SIZE}" height="{TOUCH_SIZE}" fill="{NIGHT}"/>'
        f'<path fill="{WHITE}" d="{mark.path_data(TOUCH_STAR, half, half)}"/></svg>'
    )
    return bytes(resvg_py.svg_to_bytes(svg_string=svg, width=TOUCH_SIZE, height=TOUCH_SIZE))


def og_png() -> bytes:
    """The white lockup centred on a 1200 by 630 card in the night colour."""
    paths, width, height = lockup_paths(digits=3)
    scale = OG_LOCKUP_WIDTH / width
    dx = (OG_WIDTH - width * scale) / 2
    dy = (OG_HEIGHT - height * scale) / 2
    svg = (
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{OG_WIDTH}" height="{OG_HEIGHT}" '
        f'viewBox="0 0 {OG_WIDTH} {OG_HEIGHT}"><rect width="{OG_WIDTH}" height="{OG_HEIGHT}" '
        f'fill="{NIGHT}"/><g fill="{WHITE}" transform="translate({mark.number(dx)} {mark.number(dy)}) '
        f'scale({mark.number(scale, 5)})">'
        + "".join(f'<path d="{d}"/>' for d in paths)
        + "</g></svg>"
    )
    return bytes(resvg_py.svg_to_bytes(svg_string=svg, width=OG_WIDTH, height=OG_HEIGHT))


def main() -> int:
    try:
        outputs = (
            ("quark-lockup.svg", lockup_svg().encode()),
            ("apple-touch-icon.png", touch_icon_png()),
            ("og.png", og_png()),
        )
    except (LockupError, mark.GeometryError) as error:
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
