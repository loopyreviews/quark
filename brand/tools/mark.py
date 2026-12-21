#!/usr/bin/env python3
"""Generate Quark's mark, its icon and the favicon from the star's geometry.

The mark is a four-pointed star. Each side is one concave arc of a circle,
running from point to point, and each point is rounded off by a small arc
that meets the two sides without a corner. Two numbers describe it (see
WAIST and TIP below); change them and run this script:

    python brand/tools/mark.py

It writes brand/quark-mark.svg, brand/quark-mark-small.svg,
brand/quark-icon.svg and brand/favicon.svg. It needs nothing beyond the
Python standard library.

The star stands on its own: white on a dark ground, ink on a light one,
never on a tile. The tile is only the app icon, where a platform asks for a
square.
"""

from __future__ import annotations

import math
import sys
from pathlib import Path

BRAND = Path(__file__).resolve().parent.parent

# How near the sides come to the centre, as a share of the distance to a
# point, before the points are rounded. 0.473 gives sides that swing well in
# without making the points needles.
WAIST = 0.473

# The radius of the rounding at each point, in the same unit. It shortens a
# point by about six times its own size, so a little goes a long way.
TIP = 0.03

# The cut for small sizes (the favicon, 16 to 32 px): a fuller body and
# rounder points, the way type is drawn heavier for small sizes. Scaled down,
# the main drawing's points thin out to a pixel's worth of grey.
SMALL_WAIST = 0.5
SMALL_TIP = 0.045

# The mark's own box, and the small cut's. The points touch the box's edges.
MARK_BOX = 24
SMALL_BOX = 16

# The app icon: the star in white on a rounded tile of the product's night
# colour (the night band in web/src/ui/tokens.css). Only for places that need a
# square of their own; the star on its own takes the colour of the text around
# it and needs no tile on any ground.
ICON_BOX = 32
ICON_CORNER = 7.5
ICON_STAR = 10.5  # the star's radius on the tile, centre to point
NIGHT = "#10120f"
WHITE = "#ffffff"
# The product's ink: the star and the word on a light ground.
INK = "#181d16"

# The favicon: the small cut on its own, a hair inside its box so the points
# are not clipped when the browser rasterises it.
FAVICON_BOX = 16
FAVICON_STAR = 7.75


class GeometryError(ValueError):
    """The two numbers do not describe a drawable star."""


def number(value: float, digits: int = 3) -> str:
    """Format a coordinate with at most `digits` decimals and no trailing zeros."""
    text = f"{value:.{digits}f}".rstrip("0").rstrip(".")
    return "0" if text in ("-0", "") else text


def geometry(waist: float, tip: float) -> tuple[float, float, float, float]:
    """The star in a unit where its rounded points sit at distance 1.

    Returns the radius of a side's arc, the radius of a point's rounding, and
    the place (x, y) in the first quadrant where the right-hand point's
    rounding meets the side above it. The other seven joins are its mirror
    images.
    """
    if not 0 < waist < 1 / math.sqrt(2):
        raise GeometryError(
            f"A waist of {waist} cannot be drawn: it must be above 0 and below "
            f"{1 / math.sqrt(2):.3f}, where the sides would be straight."
        )
    if tip < 0:
        raise GeometryError(f"A tip radius of {tip} cannot be drawn: it must be 0 or more.")
    # With sharp points at distance 1, a side through (1, 0) and (0, 1) that
    # comes within `waist` of the centre is an arc of a circle centred at
    # (c, c) with radius rho.
    c = (1 - waist * waist) / (2 * (1 - waist * math.sqrt(2)))
    rho = math.sqrt(2 * c * c - 2 * c + 1)
    # The rounding at the right-hand point is a circle of radius `tip` on the
    # x axis that touches both neighbouring sides from inside the star.
    reach = (rho + tip) ** 2 - c * c
    if reach <= 0:
        raise GeometryError(
            f"A tip radius of {tip} is too large for a waist of {waist}: the rounding "
            "would swallow the point. Make it smaller."
        )
    centre = c - math.sqrt(reach)
    if centre <= 0:
        raise GeometryError(
            f"A tip radius of {tip} is too large for a waist of {waist}: the roundings "
            "would meet in the middle. Make it smaller."
        )
    share = rho / (rho + tip)
    join_x = c + share * (centre - c)
    join_y = c - share * c
    # Rescale so the rounded point, not the sharp one, sits at distance 1.
    extent = centre + tip
    return rho / extent, tip / extent, join_x / extent, join_y / extent


def path_data(
    radius: float,
    cx: float,
    cy: float,
    *,
    small: bool = False,
    digits: int = 3,
) -> str:
    """SVG path data for the star, `radius` from centre to point, centred at (cx, cy)."""
    side, tip, jx, jy = geometry(SMALL_WAIST if small else WAIST, SMALL_TIP if small else TIP)

    def at(x: float, y: float) -> str:
        # The geometry has y pointing up; SVG has it pointing down.
        return f"{number(cx + x * radius, digits)} {number(cy - y * radius, digits)}"

    side_r = number(side * radius, digits)
    tip_r = number(tip * radius, digits)
    # Clockwise on screen from the top point's right-hand join: a side to the
    # next point, then round that point, four times.
    legs = (
        ((jx, jy), (jx, -jy)),
        ((jy, -jx), (-jy, -jx)),
        ((-jx, -jy), (-jx, jy)),
        ((-jy, jx), (jy, jx)),
    )
    commands = [f"M{at(jy, jx)}"]
    for side_end, tip_end in legs:
        # Sweep 0 bows the side towards the centre; sweep 1 turns the point outwards.
        commands.append(f"A{side_r} {side_r} 0 0 0 {at(*side_end)}")
        if tip > 0:
            commands.append(f"A{tip_r} {tip_r} 0 0 1 {at(*tip_end)}")
    return "".join(commands) + "Z"


def mark_svg() -> str:
    """The star on its own, sized by its viewBox, in the current text colour."""
    half = MARK_BOX / 2
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {MARK_BOX} {MARK_BOX}" '
        f'fill="currentColor" role="img" aria-label="Quark">'
        f'<path d="{path_data(half, half, half)}"/></svg>\n'
    )


def small_svg() -> str:
    """The small cut, in the current text colour, for 16 to 32 px."""
    half = SMALL_BOX / 2
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {SMALL_BOX} {SMALL_BOX}" '
        f'fill="currentColor" role="img" aria-label="Quark">'
        f'<path d="{path_data(half, half, half, small=True)}"/></svg>\n'
    )


def icon_svg() -> str:
    """The app icon: the white star on its night tile."""
    half = ICON_BOX / 2
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {ICON_BOX} {ICON_BOX}" role="img" aria-label="Quark">'
        f'<rect width="{ICON_BOX}" height="{ICON_BOX}" rx="{number(ICON_CORNER)}" fill="{NIGHT}"/>'
        f'<path fill="{WHITE}" d="{path_data(ICON_STAR, half, half)}"/></svg>\n'
    )


def favicon_svg() -> str:
    """The small cut on its own: ink in a light theme, white in a dark one.

    Browsers that read SVG favicons apply the media query, so the star follows
    the tab strip's theme instead of sitting on a tile.
    """
    half = FAVICON_BOX / 2
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {FAVICON_BOX} {FAVICON_BOX}">'
        f"<style>path{{fill:{INK}}}@media (prefers-color-scheme:dark){{path{{fill:{WHITE}}}}}</style>"
        f'<path d="{path_data(FAVICON_STAR, half, half, small=True)}"/></svg>\n'
    )


def main() -> int:
    try:
        outputs = (
            ("quark-mark.svg", mark_svg()),
            ("quark-mark-small.svg", small_svg()),
            ("quark-icon.svg", icon_svg()),
            ("favicon.svg", favicon_svg()),
        )
    except GeometryError as error:
        print(error, file=sys.stderr)
        return 1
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
