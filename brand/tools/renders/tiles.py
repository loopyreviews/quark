"""Build and render the glass-tile scene in Blender, headless. Run by render.py, not by hand:

    blender -b --factory-startup --python tiles.py -- spec.json

The spec (JSON) says what to draw and where to write it:

    layout    wide | tall | social: the camera, the hero's place and the region kept clear
    theme     dark | light
    seed      every random choice comes from it
    width, height, out   the image in pixels, and where to write it (PNG)
    samples, percent     optional: fewer samples or a smaller size, for quick looks
    font      path to the label typeface (a TTF)
    grid      [columns, rows] of the dot grid on each tile's face
    parts     [{label, number, cov}], cov being the icon's coverage of each dot, row by row from
              the top, 0..1. The first part is Quark's star: the hero shows it.

Each tile is a thin slab of frosted glass: a rounded rectangle swept with one continuous rounded
edge, its face set very slightly into the top. On the face sits a grid of small beads; the beads
the icon covers are lit (dark theme) or inked (light theme). A fine light pipe runs along part of
the inner edge, with a tick at the middle of each side. The tiles lie on a matte floor under a
large soft light, seen from above with a long lens.
"""

from __future__ import annotations

import json
import math
import sys
import time

import bmesh
import bpy
from bpy_extras.object_utils import world_to_camera_view
from mathutils import Vector

SPEC = json.loads(open(sys.argv[sys.argv.index("--") + 1]).read())
DARK = SPEC["theme"] == "dark"
LAYOUT = SPEC["layout"]


class Rand:
    """A Lehmer (Park-Miller) generator: small, seeded and the same on every machine."""

    def __init__(self, seed: int):
        self.s = max(1, seed * 7919 % 2147483647)

    def __call__(self) -> float:
        self.s = self.s * 16807 % 2147483647
        return (self.s - 1) / 2147483646


rand = Rand(int(SPEC["seed"]))

# ---------------------------------------------------------------------------------------------
# The tile, in its own coordinates: x across, y away from the viewer, z up; the floor at z = 0.
TW, TD = 2.0, 1.52           # footprint
A, B = TW / 2, TD / 2        # half sizes
R = 0.50                     # corner radius of the footprint
TH = 0.30                    # height at the crest of the edge
EDGE = 0.13                  # radius of the rounded top edge
FACE_IN = 0.235              # where the face begins, measured in from the outer edge
DISH = 0.022                 # how far the face sits below the crest
FACE_Z = TH - DISH

GX, GY = SPEC["grid"]
FW, FH = 2 * (A - FACE_IN), 2 * (B - FACE_IN)
PITCH = min((FW - 0.05) / GX, (FH - 0.05) / GY)


def section() -> list[tuple[float, float]]:
    """The cross-section as (inset from the outer edge, height), from under the tile, out and up
    the wall, over the rounded edge and down into the face. Every join has a matching tangent, so
    the edge reads as one continuous curve."""
    pts: list[tuple[float, float]] = [(0.30, 0.0), (0.12, 0.0)]
    foot = 0.05
    for k in range(7):  # a small round where the wall meets the floor
        a = math.pi / 2 * k / 6
        pts.append((foot - foot * math.sin(a), foot - foot * math.cos(a)))
    wall_top = TH - EDGE
    for k in range(1, 5):
        pts.append((0.0, foot + (wall_top - foot) * k / 4))
    for k in range(1, 17):  # the rounded top edge, a quarter circle
        a = math.pi / 2 * k / 16
        pts.append((EDGE - EDGE * math.cos(a), wall_top + EDGE * math.sin(a)))
    for k in range(1, 11):  # an S-curve from the crest down into the face
        u = k / 10
        pts.append((EDGE + (FACE_IN - EDGE) * u, TH - DISH * (1 - math.cos(math.pi * u)) / 2))
    return pts


CORNER_STEPS = 14
SIDE_STEPS = 6


def ring(d: float) -> list[tuple[float, float, float, float]]:
    """Points around the footprint inset by d, with their outward normals: (x, y, nx, ny)."""
    out = []
    r = R - d
    corners = [(A - R, B - R, 0.0), (-(A - R), B - R, 90.0), (-(A - R), -(B - R), 180.0), (A - R, -(B - R), 270.0)]
    for idx, (cx, cy, start) in enumerate(corners):
        for k in range(CORNER_STEPS + 1):
            a = math.radians(start + 90.0 * k / CORNER_STEPS)
            out.append((cx + r * math.cos(a), cy + r * math.sin(a), math.cos(a), math.sin(a)))
        # the straight side to the next corner
        nx_, ny_ = out[-1][2], out[-1][3]
        ncx, ncy, nstart = corners[(idx + 1) % 4]
        a2 = math.radians(nstart)
        x1, y1 = out[-1][0], out[-1][1]
        x2, y2 = ncx + r * math.cos(a2), ncy + r * math.sin(a2)
        for k in range(1, SIDE_STEPS):
            t = k / SIDE_STEPS
            out.append((x1 + (x2 - x1) * t, y1 + (y2 - y1) * t, nx_, ny_))
    return out


def tile_mesh() -> bpy.types.Mesh:
    bm = bmesh.new()
    rows = []
    for d, z in section():
        rows.append([bm.verts.new((x, y, z)) for x, y, _, _ in ring(d)])
    n = len(rows[0])
    for r0, r1 in zip(rows, rows[1:]):
        for i in range(n):
            f = bm.faces.new((r0[i], r0[(i + 1) % n], r1[(i + 1) % n], r1[i]))
            f.smooth = True
    bottom = bm.faces.new(list(reversed(rows[0])))
    bottom.smooth = False
    face = bm.faces.new(rows[-1])
    face.smooth = False
    face.material_index = 1
    bmesh.ops.recalc_face_normals(bm, faces=bm.faces[:])
    me = bpy.data.meshes.new("tile")
    bm.to_mesh(me)
    bm.free()
    return me


def point_on_ring(s: float, d: float) -> tuple[Vector, Vector]:
    """A point a fraction s of the way round the footprint inset by d (from the middle of the
    right side, anticlockwise), with its outward direction."""
    r = R - d
    sx, sy = 2 * (A - R), 2 * (B - R)
    arc = math.pi / 2 * r
    segs = [("side", sy / 2, (A - d, 0), (0, 1), (1, 0)),
            ("arc", arc, (A - R, B - R), 0),
            ("side", sx, (A - R, B - d), (-1, 0), (0, 1)),
            ("arc", arc, (-(A - R), B - R), 90),
            ("side", sy, (-(A - d), B - R), (0, -1), (-1, 0)),
            ("arc", arc, (-(A - R), -(B - R)), 180),
            ("side", sx, (-(A - R), -(B - d)), (1, 0), (0, -1)),
            ("arc", arc, (A - R, -(B - R)), 270),
            ("side", sy / 2, (A - d, -(B - R)), (0, 1), (1, 0))]
    total = sum(s_[1] for s_ in segs)
    t = (s % 1.0) * total
    for seg in segs:
        if t <= seg[1] or seg is segs[-1]:
            if seg[0] == "side":
                _, _, (x0, y0), (dx, dy), (nx_, ny_) = seg
                return Vector((x0 + dx * t, y0 + dy * t)), Vector((nx_, ny_))
            _, ln, (cx, cy), start = seg
            a = math.radians(start) + t / r
            return Vector((cx + r * math.cos(a), cy + r * math.sin(a))), Vector((math.cos(a), math.sin(a)))
        t -= seg[1]
    raise AssertionError


def height_at(d: float) -> float:
    """The height of the top surface at inset d."""
    best = None
    for (d0, z0), (d1, z1) in zip(section(), section()[1:]):
        if min(d0, d1) <= d <= max(d0, d1) and z0 > TH * 0.5 and z1 > TH * 0.5 and d0 != d1:
            best = z0 + (z1 - z0) * (d - d0) / (d1 - d0)
    return best if best is not None else FACE_Z


# ---------------------------------------------------------------------------------------------
# Materials.
def hexc(h: str, a: float = 1.0) -> tuple[float, float, float, float]:
    """An sRGB hex colour as linear RGBA."""
    def lin(c: float) -> float:
        return c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4
    h = h.lstrip("#")
    return (lin(int(h[0:2], 16) / 255), lin(int(h[2:4], 16) / 255), lin(int(h[4:6], 16) / 255), a)


def nodes_of(mat):
    mat.use_nodes = True
    nt = mat.node_tree
    for n in list(nt.nodes):
        nt.nodes.remove(n)
    out = nt.nodes.new("ShaderNodeOutputMaterial")
    return nt, out


def obj_attr(nt, name: str, socket: str = "Color"):
    n = nt.nodes.new("ShaderNodeAttribute")
    n.attribute_type = "OBJECT"
    n.attribute_name = name
    return n.outputs[socket]


def math_node(nt, op, a, b=None, clamp=False):
    n = nt.nodes.new("ShaderNodeMath")
    n.operation = op
    n.use_clamp = clamp
    if isinstance(a, (int, float)):
        n.inputs[0].default_value = a
    else:
        nt.links.new(a, n.inputs[0])
    if b is not None:
        if isinstance(b, (int, float)):
            n.inputs[1].default_value = b
        else:
            nt.links.new(b, n.inputs[1])
    return n.outputs[0]


def mix_rgb(nt, fac, c1, c2, blend="MIX"):
    n = nt.nodes.new("ShaderNodeMix")
    n.data_type = "RGBA"
    n.blend_type = blend
    n.clamp_factor = True
    for sock, v in ((n.inputs[0], fac), (n.inputs[6], c1), (n.inputs[7], c2)):
        if isinstance(v, (int, float)):
            sock.default_value = v
        elif isinstance(v, tuple):
            sock.default_value = v
        else:
            nt.links.new(v, sock)
    return n.outputs[2]


def glass_colour(nt):
    """The tile's colour drift: three colours (object properties c1..c3) across the tile, along a
    direction and offset of its own (properties ang, off)."""
    tc = nt.nodes.new("ShaderNodeTexCoord")
    sep = nt.nodes.new("ShaderNodeSeparateXYZ")
    nt.links.new(tc.outputs["Object"], sep.inputs[0])
    ang = obj_attr(nt, "ang", "Fac")
    cx = math_node(nt, "MULTIPLY", sep.outputs[0], math_node(nt, "COSINE", ang))
    cy = math_node(nt, "MULTIPLY", sep.outputs[1], math_node(nt, "SINE", ang))
    along = math_node(nt, "ADD", cx, cy)
    t = math_node(nt, "ADD", math_node(nt, "MULTIPLY", along, 0.42), obj_attr(nt, "off", "Fac"))
    t1 = math_node(nt, "MULTIPLY", t, 2.0, clamp=True)
    t2 = math_node(nt, "SUBTRACT", math_node(nt, "MULTIPLY", t, 2.0), 1.0, clamp=True)
    m1 = mix_rgb(nt, t1, obj_attr(nt, "c1"), obj_attr(nt, "c2"))
    return mix_rgb(nt, t2, m1, obj_attr(nt, "c3")), t


def spectrum(nt, fac):
    """A soft pearly spectrum, pink to peach to green to cyan to blue to lilac and back."""
    ramp = nt.nodes.new("ShaderNodeValToRGB")
    els = ramp.color_ramp.elements
    stops = [(0.0, "#ff9ec4"), (0.18, "#ffc79a"), (0.36, "#b6f0a8"), (0.54, "#8fe6ea"),
             (0.72, "#94a8ff"), (0.88, "#d2a0ff"), (1.0, "#ff9ec4")]
    els[0].position, els[0].color = stops[0][0], hexc(stops[0][1])
    els[1].position, els[1].color = stops[-1][0], hexc(stops[-1][1])
    for p, c in stops[1:-1]:
        e = els.new(p)
        e.color = hexc(c)
    nt.links.new(fac, ramp.inputs[0])
    return ramp.outputs[0]


def glass_material() -> bpy.types.Material:
    mat = bpy.data.materials.new("glass")
    nt, out = nodes_of(mat)
    bsdf = nt.nodes.new("ShaderNodeBsdfPrincipled")
    col, t = glass_colour(nt)
    lw = nt.nodes.new("ShaderNodeLayerWeight")
    lw.inputs["Blend"].default_value = 0.35
    facing = lw.outputs["Facing"]
    # The spectrum runs round the edges, shifted along the tile so it is placed differently on
    # each one; it shows where the surface turns away from the eye.
    spec = spectrum(nt, math_node(nt, "FRACT", math_node(nt, "ADD", math_node(nt, "MULTIPLY", facing, 1.8), math_node(nt, "MULTIPLY", t, 0.8))))
    rim = math_node(nt, "POWER", facing, 0.8)
    edge = mix_rgb(nt, math_node(nt, "MULTIPLY", rim, 1.0), col, spec)
    # Milky where it faces the eye.
    milk = (0.86, 0.87, 0.88, 1.0) if not DARK else (0.62, 0.64, 0.66, 1.0)
    body = mix_rgb(nt, math_node(nt, "MULTIPLY", math_node(nt, "SUBTRACT", 1.0, rim), 0.18), edge, milk)
    nt.links.new(body, bsdf.inputs["Base Color"])
    # A faint glow of the spectrum along the edges, as light caught inside the glass.
    nt.links.new(spec, bsdf.inputs["Emission Color"])
    nt.links.new(math_node(nt, "MULTIPLY", math_node(nt, "POWER", facing, 1.8), 1.1), bsdf.inputs["Emission Strength"])
    bsdf.inputs["Roughness"].default_value = 0.24
    bsdf.inputs["IOR"].default_value = 1.46
    bsdf.inputs["Transmission Weight"].default_value = 0.55
    bsdf.inputs["Subsurface Weight"].default_value = 0.35
    bsdf.inputs["Subsurface Scale"].default_value = 0.08
    bsdf.inputs["Coat Weight"].default_value = 1.0
    bsdf.inputs["Coat Roughness"].default_value = 0.08
    bsdf.inputs["Coat IOR"].default_value = 1.5
    bsdf.inputs["Thin Film Thickness"].default_value = 520.0
    bsdf.inputs["Thin Film IOR"].default_value = 1.38
    nt.links.new(bsdf.outputs[0], out.inputs["Surface"])
    return mat


def face_material() -> bpy.types.Material:
    """The face: the tile's colour, deeper and frosted, so the dots read on it."""
    mat = bpy.data.materials.new("face")
    nt, out = nodes_of(mat)
    bsdf = nt.nodes.new("ShaderNodeBsdfPrincipled")
    col, _ = glass_colour(nt)
    if DARK:
        tint = mix_rgb(nt, 0.5, col, (0.018, 0.019, 0.024, 1.0))
    else:
        tint = mix_rgb(nt, 0.25, col, (0.55, 0.57, 0.58, 1.0))
    nt.links.new(tint, bsdf.inputs["Base Color"])
    bsdf.inputs["Roughness"].default_value = 0.5
    bsdf.inputs["Coat Weight"].default_value = 0.5
    bsdf.inputs["Coat Roughness"].default_value = 0.2
    nt.links.new(bsdf.outputs[0], out.inputs["Surface"])
    return mat


def bead_material(kind: str) -> bpy.types.Material:
    mat = bpy.data.materials.new(f"bead-{kind}")
    nt, out = nodes_of(mat)
    bsdf = nt.nodes.new("ShaderNodeBsdfPrincipled")
    if kind == "off":
        # Unlit: small glossy beads a little darker (dark theme) or paler (light theme) than the face.
        c = (0.30, 0.31, 0.31, 1.0) if DARK else (0.80, 0.81, 0.81, 1.0)
        bsdf.inputs["Base Color"].default_value = c
        bsdf.inputs["Roughness"].default_value = 0.18
        bsdf.inputs["Coat Weight"].default_value = 0.5
    elif DARK:
        # Lit: warm white light.
        strength = 5.0 if kind == "on" else 1.6
        bsdf.inputs["Base Color"].default_value = (1, 1, 1, 1)
        bsdf.inputs["Emission Color"].default_value = hexc("#fff8ec")
        bsdf.inputs["Emission Strength"].default_value = strength
    else:
        # Light theme: the icon in ink, glossy, so it reads at a glance on a pale face.
        c = hexc("#181d16") if kind == "on" else hexc("#5a6058")
        bsdf.inputs["Base Color"].default_value = c
        bsdf.inputs["Roughness"].default_value = 0.22
        bsdf.inputs["Coat Weight"].default_value = 0.6
    nt.links.new(bsdf.outputs[0], out.inputs["Surface"])
    return mat


def emit_material(name: str, colour, strength: float) -> bpy.types.Material:
    mat = bpy.data.materials.new(name)
    nt, out = nodes_of(mat)
    em = nt.nodes.new("ShaderNodeEmission")
    em.inputs[0].default_value = colour
    em.inputs[1].default_value = strength
    nt.links.new(em.outputs[0], out.inputs["Surface"])
    return mat


def ink_material(name: str, colour) -> bpy.types.Material:
    mat = bpy.data.materials.new(name)
    nt, out = nodes_of(mat)
    bsdf = nt.nodes.new("ShaderNodeBsdfPrincipled")
    bsdf.inputs["Base Color"].default_value = colour
    bsdf.inputs["Roughness"].default_value = 0.5
    nt.links.new(bsdf.outputs[0], out.inputs["Surface"])
    return mat


# ---------------------------------------------------------------------------------------------
# Scene.
for o in list(bpy.data.objects):
    bpy.data.objects.remove(o)
scene = bpy.context.scene
scene.render.engine = "CYCLES"

W_PX, H_PX = int(SPEC["width"]), int(SPEC["height"])
scene.render.resolution_x, scene.render.resolution_y = W_PX, H_PX
scene.render.resolution_percentage = int(SPEC.get("percent", 100))

CAMERAS = {
    # (vertical field of view, camera height, distance back, look-at point)
    "wide": (20.0, 15.6, 8.0, (0.4, 0.3, 0.0)),
    "tall": (29.0, 15.0, 7.6, (0.0, 0.2, 0.0)),
    "social": (21.0, 15.6, 8.0, (0.0, 0.3, 0.0)),
}
fov, cam_h, cam_back, look = CAMERAS[LAYOUT]
cam_data = bpy.data.cameras.new("cam")
cam_data.sensor_fit = "VERTICAL"
cam_data.angle_y = math.radians(fov)
cam = bpy.data.objects.new("cam", cam_data)
scene.collection.objects.link(cam)
scene.camera = cam
cam.location = (look[0], look[1] - cam_back, cam_h)
direction = Vector(look) - cam.location
cam.rotation_euler = direction.to_track_quat("-Z", "Y").to_euler()
bpy.context.view_layer.update()


def to_screen(p) -> tuple[float, float]:
    v = world_to_camera_view(scene, cam, Vector(p))
    return 2 * v.x - 1, 2 * v.y - 1


def to_floor(nx: float, ny: float, z: float = TH) -> Vector | None:
    frame = cam.data.view_frame(scene=scene)  # top-right, bottom-right, bottom-left, top-left
    tr, br, bl, tl = [cam.matrix_world @ v for v in frame]
    u, v = (nx + 1) / 2, (ny + 1) / 2
    p = bl.lerp(br, u).lerp(tl.lerp(tr, u), v)
    o = cam.matrix_world.translation
    d = p - o
    if abs(d.z) < 1e-9:
        return None
    t = (z - o.z) / d.z
    return o + d * t if t > 0 else None


KEEP_OUT = {
    # The lower left stays clear floor, for a headline.
    "wide": lambda x, y: ((x + 1.05) / 0.98) ** 2 + ((y + 1.1) / 1.05) ** 2 < 1 or (x < -0.38 and y < -0.12),
    "tall": lambda x, y: False,
    # A band behind the lockup, so the mark is never crossed by a bright face.
    "social": lambda x, y: (x / 0.62) ** 2 + (y / 0.36) ** 2 < 1,
}[LAYOUT]
HERO = {"wide": (0.30, 0.05, -0.22), "tall": (0.05, -0.1, 0.18), "social": (0.68, 0.48, -0.3)}[LAYOUT]
HERO_SCALE = 1.15
GAP = 0.22


def corners(x, y, yaw, pad, k=1.0):
    c, s = math.cos(yaw), math.sin(yaw)
    a, b = A * k + pad, B * k + pad
    return [(x + u * c - v * s, y + u * s + v * c) for u, v in ((-a, -b), (a, -b), (a, b), (-a, b))]


def overlaps(p, q) -> bool:
    P, Q = corners(*p[:3], GAP / 2, p[3]), corners(*q[:3], GAP / 2, q[3])
    for poly in (P, Q):
        for i in range(4):
            (x1, y1), (x2, y2) = poly[i], poly[(i + 1) % 4]
            ax, ay = y1 - y2, x2 - x1
            pa = [x * ax + y * ay for x, y in P]
            qa = [x * ax + y * ay for x, y in Q]
            if max(pa) < min(qa) or max(qa) < min(pa):
                return False
    return True


placed: list[tuple[float, float, float, float]] = []


def try_place(x, y, yaw, k=1.0) -> bool:
    cand = (x, y, yaw, k)
    if any(overlaps(p, cand) for p in placed):
        return False
    pts = [to_screen((cx, cy, TH)) for cx, cy in corners(x, y, yaw, 0, k)]
    if any(KEEP_OUT(sx, sy) for sx, sy in pts):
        return False
    inside = sum(1 for sx, sy in pts if abs(sx) < 1 and abs(sy) < 1)
    mx, my = to_screen((x, y, TH))
    if inside == 0 and (abs(mx) > 1 or abs(my) > 1):
        return False
    placed.append(cand)
    return True


p = to_floor(HERO[0], HERO[1])
try_place(p.x, p.y, HERO[2], HERO_SCALE)
for _ in range(3000):
    if len(placed) >= 60:
        break
    p = to_floor(-1.35 + rand() * 2.7, -1.4 + rand() * 2.8)
    if p is not None:
        try_place(p.x, p.y, (rand() - 0.5) * 1.3)
for _ in range(6000):
    if len(placed) >= 60:
        break
    base = placed[int(rand() * len(placed))]
    ang, r = rand() * math.pi * 2, 2.05 + rand() * 0.6
    try_place(base[0] + math.cos(ang) * r, base[1] + math.sin(ang) * r * 0.85, (rand() - 0.5) * 1.3)

# Parts: the hero is the star, and up to two more stars spread through the frame; the tiles
# nearest the middle of the frame take the other parts first.
PARTS = SPEC["parts"]
dist = lambda a, b: math.hypot(a[0] - b[0], a[1] - b[1])  # noqa: E731
order = sorted(range(1, len(placed)), key=lambda i: dist(placed[i], placed[0]))
spacing = 3.2 if LAYOUT == "tall" else 4.2
stars = [0]
for i in order:
    if len(stars) >= 3:
        break
    sx, sy = to_screen((placed[i][0], placed[i][1], TH))
    if abs(sx) > 0.85 or abs(sy) > 0.85:
        continue
    if all(dist(placed[s], placed[i]) > spacing for s in stars):
        stars.append(i)
others = PARTS[1:]
cursor = int(rand() * len(others))
by_prominence = sorted((i for i in range(len(placed)) if i not in stars),
                       key=lambda i: math.hypot(*to_screen((placed[i][0], placed[i][1], TH))))
part_of = {i: PARTS[0] for i in stars}
for i in by_prominence:
    part_of[i] = others[cursor % len(others)]
    cursor += 1

# Colour drifts, three colours that run across a tile. Pearly, not saturated.
GLASS = {
    "dawn":   ("#ff8a7a", "#ffb08a", "#ff9ec0"),
    "meadow": ("#a8e070", "#6fd89a", "#5cc8c0"),
    "lagoon": ("#52d2c0", "#6aa8f6", "#8f8cf4"),
    "orchid": ("#a088ff", "#d68ae6", "#f49ac8"),
    "ember":  ("#ff7a70", "#ff8f80", "#ff9ca8"),
    "iris":   ("#7c92ff", "#9a86f6", "#c080f0"),
    "lime":   ("#d2e86c", "#a6e07c", "#7ed6a4"),
    "mint":   ("#9ee8c8", "#88dcd6", "#b2e6a6"),
    "pearl":  ("#cdd4d1", "#bccad6", "#dacddc"),
    "smoke":  ("#9eaaa4", "#94a3a2", "#aca4b2"),
}
GLASS_ORDER = ["meadow", "lagoon", "orchid", "pearl", "lime", "iris", "smoke", "ember", "mint"]
glass_cursor = int(rand() * len(GLASS_ORDER))

mat_glass, mat_face = glass_material(), face_material()
mat_off, mat_on, mat_dim = bead_material("off"), bead_material("on"), bead_material("dim")
mat_pipe = emit_material("pipe", hexc("#fffaf0"), 9.0 if DARK else 3.0)
mat_label = ink_material("label", (0.75, 0.77, 0.76, 1.0) if DARK else hexc("#181d16"))
TILE_ME = tile_mesh()
TILE_ME.materials.append(mat_glass)
TILE_ME.materials.append(mat_face)


def bead_mesh(name: str, r: float, h: float) -> bpy.types.Mesh:
    bm = bmesh.new()
    bmesh.ops.create_uvsphere(bm, u_segments=12, v_segments=6, radius=1.0)
    for v in bm.verts:
        v.co = Vector((v.co.x * r, v.co.y * r, max(v.co.z, -0.2) * h))
    for f in bm.faces:
        f.smooth = True
    me = bpy.data.meshes.new(name)
    bm.to_mesh(me)
    bm.free()
    return me


BEAD_OFF = bead_mesh("bead-off", PITCH * 0.25, PITCH * 0.16)
BEAD_ON = bead_mesh("bead-on", PITCH * 0.34, PITCH * 0.20)
BEAD_OFF.materials.append(mat_off)
BEAD_ON.materials.append(mat_on)
FONT = bpy.data.fonts.load(SPEC["font"])


def inside_face(x: float, y: float, margin: float) -> bool:
    a, b, r = A - FACE_IN - margin, B - FACE_IN - margin, R - FACE_IN - margin
    qx, qy = abs(x) - (a - r), abs(y) - (b - r)
    return math.hypot(max(qx, 0), max(qy, 0)) + min(max(qx, qy), 0) - r <= 0


def link(o, parent=None):
    scene.collection.objects.link(o)
    if parent is not None:
        o.parent = parent
    return o


def text(body: str, size: float, parent, x: float, y: float, align: str):
    cu = bpy.data.curves.new("label", "FONT")
    cu.body = body
    cu.font = FONT
    cu.size = size
    cu.space_character = 1.18
    cu.align_x = align
    cu.materials.append(mat_label)
    o = link(bpy.data.objects.new("label", cu), parent)
    o.location = (x, y, FACE_Z + 0.0006)
    return o


def pipe(parent, s0: float, s1: float, d: float):
    """A light pipe along the inner edge, from s0 to s1 of the way round."""
    cu = bpy.data.curves.new("pipe", "CURVE")
    cu.dimensions = "3D"
    cu.bevel_depth = 0.0075
    cu.bevel_resolution = 2
    cu.use_fill_caps = True
    sp = cu.splines.new("POLY")
    n = max(8, int((s1 - s0) * 160))
    sp.points.add(n - 1)
    z = height_at(d) + 0.004
    for k in range(n):
        q, _ = point_on_ring(s0 + (s1 - s0) * k / (n - 1), d)
        sp.points[k].co = (q.x, q.y, z, 1)
    cu.materials.append(mat_pipe)
    return link(bpy.data.objects.new("pipe", cu), parent)


def tick(parent, s: float):
    """A short tick across the edge at s of the way round."""
    cu = bpy.data.curves.new("tick", "CURVE")
    cu.dimensions = "3D"
    cu.bevel_depth = 0.0075
    cu.bevel_resolution = 2
    cu.use_fill_caps = True
    sp = cu.splines.new("POLY")
    sp.points.add(1)
    for k, d in enumerate((0.125, 0.17)):
        q, _ = point_on_ring(s, d)
        sp.points[k].co = (q.x, q.y, height_at(d) + 0.004, 1)
    cu.materials.append(mat_pipe)
    return link(bpy.data.objects.new("tick", cu), parent)


def build_tile(i: int, x: float, y: float, yaw: float, k: float, part: dict, glass: str):
    root = link(bpy.data.objects.new(f"tile-{i}", None))
    # A little tilt, resting on one edge.
    tilt_x, tilt_y = (rand() - 0.5) * 0.07, (rand() - 0.5) * 0.07
    lift = (abs(math.sin(tilt_x)) * B + abs(math.sin(tilt_y)) * A) * k
    root.location = (x, y, lift)
    root.rotation_euler = (tilt_x, tilt_y, yaw)
    root.scale = (k, k, k)
    body = link(bpy.data.objects.new(f"glass-{i}", TILE_ME), root)
    c1, c2, c3 = (hexc(c)[:3] for c in GLASS[glass])
    body["c1"], body["c2"], body["c3"] = c1, c2, c3
    body["ang"] = rand() * math.pi * 2
    body["off"] = 0.5 + (rand() - 0.5) * 0.5

    # The label (lower left) and number (lower right), and the dots, kept off the text.
    size = 0.064
    lx = -(A - FACE_IN) + 0.11
    ly = -(B - FACE_IN) + 0.055
    label = text(part["label"], size, root, lx, ly, "LEFT")
    number = text(part["number"], size, root, (A - FACE_IN) - 0.11, ly, "RIGHT")
    bpy.context.view_layer.update()
    lw = label.dimensions.x

    cov = part["cov"]
    pts = {"off": [], "on": [], "dim": []}
    for j in range(GY):
        for c in range(GX):
            px = (c - (GX - 1) / 2) * PITCH
            py = ((GY - 1) / 2 - j) * PITCH
            if not inside_face(px, py, 0.012):
                continue
            if py < ly + size + 0.03 and (px < lx + lw + 0.04 or px > (A - FACE_IN) - 0.11 - size * 1.6 - 0.04):
                continue
            v = cov[j * GX + c]
            kind = "on" if v > 0.45 else "dim" if v > 0.25 else "off"
            pts[kind].append((px, py, FACE_Z))
    for kind, verts in pts.items():
        if not verts:
            continue
        me = bpy.data.meshes.new(f"dots-{kind}")
        me.from_pydata(verts, [], [])
        holder = link(bpy.data.objects.new(f"dots-{kind}-{i}", me), root)
        holder.instance_type = "VERTS"
        bead = link(bpy.data.objects.new(f"bead-{kind}-{i}", BEAD_OFF if kind == "off" else BEAD_ON), holder)
        if kind == "dim":
            bead.material_slots[0].link = "OBJECT"
            bead.material_slots[0].material = mat_dim

    # The light pipe: one run round a corner, and a shorter one on the far side, placed per tile.
    s = rand()
    run = 0.16 + rand() * 0.08
    d = 0.165
    pipe(root, s, s + run, d)
    pipe(root, s + 0.5 + rand() * 0.05, s + 0.5 + 0.06 + rand() * 0.05, d)
    for q in (0.0, 0.25, 0.5, 0.75):  # middles of the sides, in point_on_ring's measure
        tick(root, mid_side(q))
    return root


def mid_side(q: float) -> float:
    """point_on_ring's fraction for the middle of the right, top, left and bottom sides."""
    sx, sy = 2 * (A - R), 2 * (B - R)
    arc = math.pi / 2 * (R - 0.14)
    total = 2 * sx + 2 * sy + 4 * arc
    mids = [0.0, sy / 2 + arc + sx / 2, sy / 2 + arc + sx + arc + sy / 2, sy / 2 + arc + sx + arc + sy + arc + sx / 2]
    return mids[int(round(q * 4)) % 4] / total


# Glass: the hero is dawn; the rest take the palettes in turn, most visible first, so the tiles
# in view all differ before any palette repeats.
glass_of = {0: "dawn"}
for n, i in enumerate([s_ for s_ in stars if s_ != 0] + by_prominence):
    glass_of[i] = GLASS_ORDER[(glass_cursor + n) % len(GLASS_ORDER)]

for i, (x, y, yaw, k) in enumerate(placed):
    glass = glass_of[i]
    build_tile(i, x, y, yaw, k, part_of[i], glass)

# Floor.
fl_me = bpy.data.meshes.new("floor")
fl_me.from_pydata([(-80, -80, 0), (80, -80, 0), (80, 80, 0), (-80, 80, 0)], [], [(0, 1, 2, 3)])
floor = link(bpy.data.objects.new("floor", fl_me))
fmat = bpy.data.materials.new("floor")
nt, out = nodes_of(fmat)
fb = nt.nodes.new("ShaderNodeBsdfPrincipled")
fb.inputs["Base Color"].default_value = hexc("#0a0b09") if DARK else hexc("#efeeeb")
fb.inputs["Roughness"].default_value = 0.9
# Hardly any sheen: a matte floor, so its tone is its colour and the light, not the lamps' reflection.
fb.inputs["Specular IOR Level"].default_value = 0.08
nt.links.new(fb.outputs[0], out.inputs["Surface"])
fl_me.materials.append(fmat)

# Light: one large soft key from up and to the left, behind the tiles, for wide contact shadows
# and the bright edge along the far side; two long strips for highlights on the rounded edges.
# One scale for every lamp, per theme: the light floor lands near #f0efec, the dark one near #131412.
LIGHT = 0.8 if DARK else 0.21


def area(name, loc, size, energy, shape="DISK", size_y=None):
    ld = bpy.data.lights.new(name, "AREA")
    ld.shape = shape
    ld.size = size
    if size_y is not None:
        ld.size_y = size_y
    ld.energy = energy * LIGHT
    o = link(bpy.data.objects.new(name, ld))
    o.location = loc
    o.rotation_euler = (Vector((look[0], look[1], 0)) - Vector(loc)).to_track_quat("-Z", "Y").to_euler()
    return o


key = area("key", (-7.0, 9.0, 16.0), 12.0, 5000.0 if DARK else 16000.0)
# The key lights the tiles and floor but is not mirrored in the glass: its reflection would ring
# the whole inner edge and crowd out the light pipe.
key.visible_glossy = False
area("strip-far", (2.0, 22.0, 9.0), 30.0, 5000.0 if DARK else 3000.0, "RECTANGLE", 0.6)
area("strip-left", (-18.0, 2.0, 8.0), 24.0, 900.0 if DARK else 800.0, "RECTANGLE", 0.5)
area("fill", (6.0, -14.0, 14.0), 14.0, 500.0 if DARK else 4000.0)

world = bpy.data.worlds.new("world")
scene.world = world
world.use_nodes = True
bg = world.node_tree.nodes["Background"]
bg.inputs[0].default_value = (0.01, 0.0105, 0.01, 1) if DARK else (0.2, 0.2, 0.195, 1)
bg.inputs[1].default_value = 1.0

# Depth of field: sharp on the hero, soft a few tiles away.
hero = Vector((placed[0][0], placed[0][1], TH))
cam_data.dof.use_dof = True
cam_data.dof.focus_distance = (hero - cam.location).length
cam_data.dof.aperture_fstop = 2.2

# Render settings.
cy = scene.cycles
prefs = bpy.context.preferences.addons["cycles"].preferences
try:
    prefs.compute_device_type = "METAL"
    prefs.get_devices()
    for dev in prefs.devices:
        dev.use = dev.type == "METAL"
    cy.device = "GPU"
except Exception:  # no Metal: the CPU renders the same scene, slower
    cy.device = "CPU"
cy.samples = int(SPEC.get("samples", 256))
cy.use_adaptive_sampling = True
cy.adaptive_threshold = 0.01
cy.seed = 1
cy.use_denoising = True
try:
    cy.denoiser = "OPENIMAGEDENOISE"
except TypeError:
    pass
cy.max_bounces = 16
cy.transmission_bounces = 12
cy.glossy_bounces = 6
cy.diffuse_bounces = 3
cy.transparent_max_bounces = 8
cy.caustics_reflective = False
cy.caustics_refractive = False
cy.sample_clamp_indirect = 4.0
# Standard, not AgX: AgX greys the pastel glass. Only the lit dots and pipes go past white, and
# they should.
scene.view_settings.view_transform = "Standard"
scene.view_settings.look = "None"
scene.view_settings.exposure = 0.0
scene.render.film_transparent = False

# A little bloom on the lit dots and pipes.
comp = bpy.data.node_groups.new("comp", "CompositorNodeTree")
comp.interface.new_socket("Image", in_out="OUTPUT", socket_type="NodeSocketColor")
rl = comp.nodes.new("CompositorNodeRLayers")
gout = comp.nodes.new("NodeGroupOutput")
glare = comp.nodes.new("CompositorNodeGlare")
glare.inputs["Type"].default_value = "Bloom"
glare.inputs["Quality"].default_value = "High"
glare.inputs["Threshold"].default_value = 2.5 if DARK else 4.0
glare.inputs["Strength"].default_value = 0.22 if DARK else 0.1
glare.inputs["Size"].default_value = 0.22
comp.links.new(rl.outputs["Image"], glare.inputs["Image"])
comp.links.new(glare.outputs["Image"], gout.inputs[0])
scene.compositing_node_group = comp

scene.render.image_settings.file_format = "PNG"
scene.render.image_settings.color_mode = "RGB"
scene.render.image_settings.color_depth = "8"
scene.render.filepath = SPEC["out"]
t0 = time.time()
bpy.ops.render.render(write_still=True)
print(f"QUARK-RENDER tiles={len(placed)} stars={len(stars)} seconds={time.time() - t0:.1f}")
