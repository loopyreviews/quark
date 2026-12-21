#!/usr/bin/env python3
"""Render Quark's brand images: glass tiles with dot-matrix icons, and the header banners.

One pipeline per kind of image:

    tiles     tiles.py, a Blender scene rendered with Cycles: frosted glass tiles, each with a
              dot-matrix face that shows one of Quark's parts, on a matte floor.
    social    the same scene in its own layout, with the white lockup laid over it by
              social.html in headless Chrome, so the mark stays vector-sharp.
    headers   header.html in headless Chrome: an aurora (dark) or a pastel wash (light) with the
              lockup centred.

The icons on the tiles are Tabler icons and the labels are set in Geist. Neither is kept in this
repository: the script fetches each file at a pinned version into ``.cache/`` beside it (ignored
by git), or reads the icons from ``web/node_modules/@tabler/icons`` when that exists, and checks
every file against the SHA-256 written below before using it.

Each icon is read into the dot grid by drawing it in Chrome 8x larger than the grid and averaging
each cell. Every random choice in the scene comes from the seed, so the same seed gives the same
scene. The headers are the same byte for byte; Cycles is not bit-exact, and two renders of a
tile scene differ by a few pixel values in a few pixels. The committed JPEGs are the artefact.

Usage, from the repository root:

    python3 brand/tools/renders/render.py              # every image
    python3 brand/tools/renders/render.py social       # only the images whose names start so
    python3 brand/tools/renders/render.py --seed 7     # another scatter of tiles

Needs Python 3.10+, Pillow, Blender 5.3 (tested with 5.3.1), Google Chrome, and a network
connection the first time, to fill the cache. Set BLENDER or CHROME to use a binary that is not
in the usual place.
"""

from __future__ import annotations

import argparse
import base64
import hashlib
import io
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.request
from dataclasses import dataclass, field
from pathlib import Path

try:
    from PIL import Image
except ImportError:  # Pillow is the one package this needs; say how to get it.
    sys.exit("render.py needs Pillow. Install it with `python3 -m pip install Pillow` and run again.")

HERE = Path(__file__).resolve().parent
BRAND = HERE.parent.parent
REPO = BRAND.parent
OUT = BRAND / "renders"
CACHE = HERE / ".cache"
CHROME_PATHS = [
    os.environ.get("CHROME", ""),
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    "/usr/bin/google-chrome",
    "/usr/bin/google-chrome-stable",
    "/usr/bin/chromium",
]
BLENDER_PATHS = [
    os.environ.get("BLENDER", ""),
    "/Applications/Blender.app/Contents/MacOS/Blender",
    "/usr/bin/blender",
]
# How long a page may take to draw, and Blender to render one image. Past these, something is
# wrong rather than slow. The first Cycles run on a machine also compiles its GPU kernels, which
# can take a few minutes.
TIMEOUT_S = 60
BLENDER_TIMEOUT_S = 1800
# JPEG settings, as for Qubit's art. The headers and the social card are small enough that a
# higher quality costs little.
QUALITY = 86

# ---------------------------------------------------------------------------------------------
# Pinned inputs. A new version means new hashes: fetch the files, check them by eye, and replace
# the values here.
TABLER_VERSION = "3.24.0"
TABLER_URL = f"https://cdn.jsdelivr.net/npm/@tabler/icons@{TABLER_VERSION}/icons/outline/{{name}}.svg"
TABLER_SHA256 = {
    "terminal": "9814d315597c10c655e7bd0d98fafaf6c761fe3809e3cbcd052d992c71fd15bd",
    "stack-2": "f50a521eeceea1ead08d1515460360b6388b1985066a0ee268701a3d529223aa",
    "cpu": "fa95fd59a92e13bde9cc50d996bf3e1d7583439d5aee980b01be944b5ba3b5a0",
    "box": "7966224cb60efd55c35b9fd9779dd39de7046ccdb7d254940af8152adacf45bb",
    "rocket": "f713a2a7f6438a2a83490634898cfb8a28b63f9527fcaee5b85541cba1202d4c",
    "trending-up": "9f3450dacfd6baa2d955f4ab00f22345efbbcbd32710b558bd0399b42a648d06",
    "cloud": "86fc1070c015e50090ee3f79b2eb205d827c854bf668c6241903d2bce58f3158",
    "server": "ddd9500bea0c2f77ebfffc8570a32c6f2d132c45092facf4c020a22d69cf07fc",
    "key": "b360e08389ed6ac0aa504825e5699bc91f1489b8bd77d4634269051eecdde345",
    "database": "66db91b74bf76624aab59c0d47defd696d7367913ea646dfe4fcecbabdf6bee4",
    "clock": "eaa12052f6cdc839b8b27f23558f202866c8751dd04a1481fd30430acc2e6526",
    "bolt": "6a1d4f9acb691efd05aa721684adc014ca07cb124f51b0c7b8e0d058aeeb319f",
    "world": "254cf68112db142d3bd2897b940f70ebbd303671849db0c5e92aec686d205ba2",
}
# Geist (SIL Open Font License), for the labels on the tiles.
FONT_URL = "https://cdn.jsdelivr.net/npm/geist@1.3.1/dist/fonts/geist-sans/Geist-Medium.ttf"
FONT_SHA256 = "abc1b5e5b7df49995f096a63d41070b8134d37062a62b7042bbc43db9549fa0e"

# What the tiles show: Quark's star and the parts Quark is made of. The number is the part's
# place in this list, so a part keeps its number in every image. size: the icon's height in
# dots; stroke: the outline width in the icon's 24-unit box. Busy icons get thinner strokes so
# their inner lines stay apart.
PARTS = [
    {"label": "QUARK", "icon": "star", "size": 22},
    {"label": "TERMINAL", "icon": "terminal", "stroke": 2.4},
    {"label": "QUEUE", "icon": "stack-2"},
    {"label": "COMPUTE", "icon": "cpu", "stroke": 1.8},
    {"label": "IMAGES", "icon": "box", "stroke": 2.0},
    {"label": "JOBS", "icon": "rocket", "stroke": 2.0},
    {"label": "METRICS", "icon": "trending-up"},
    {"label": "TUNNELS", "icon": "cloud"},
    {"label": "NODES", "icon": "server"},
    {"label": "SECRETS", "icon": "key"},
    {"label": "VOLUMES", "icon": "database", "stroke": 2.0},
    {"label": "TIME LIMITS", "icon": "clock"},
    {"label": "PRIORITY", "icon": "bolt"},
    {"label": "SERVICES", "icon": "world", "stroke": 2.0},
]
GRID = (44, 30)     # the dot grid on a tile's face, columns by rows
ICON_DOTS = 21      # an icon's height in dots, about half the face's width
STROKE = 2.2        # Tabler's default is 2


@dataclass(frozen=True)
class Shot:
    """One image: how it is made, its size in CSS pixels, and how it is saved."""

    name: str
    kind: str  # tiles | social | header
    params: dict[str, str] = field(default_factory=dict)
    width: int = 0
    height: int = 0
    scale: int = 2  # pixels per CSS pixel in the render
    out_size: tuple[int, int] | None = None  # resample to this size (the social card)
    quality: int = QUALITY


SHOTS = [
    # The wide frames carry the most fine dots; two steps below the usual quality keep them under
    # 450 kB.
    Shot("tiles-wide-dark", "tiles", {"theme": "dark", "layout": "wide"}, 1600, 900, quality=84),
    Shot("tiles-wide-light", "tiles", {"theme": "light", "layout": "wide"}, 1600, 900, quality=84),
    Shot("tiles-tall-dark", "tiles", {"theme": "dark", "layout": "tall"}, 760, 960),
    Shot("tiles-tall-light", "tiles", {"theme": "light", "layout": "tall"}, 760, 960),
    # Drawn at 2x and resampled to 1x, so the lockup's edges are antialiased from four samples.
    Shot("social", "social", {"theme": "dark", "layout": "social"}, 1200, 630,
         out_size=(1200, 630), quality=90),
    Shot("header-dark", "header", {"mode": "dark"}, 1120, 288, quality=88),
    Shot("header-light", "header", {"mode": "light"}, 1120, 288, quality=88),
]


class RenderError(Exception):
    """A render that could not finish, with a sentence that says what to do."""


def find_binary(paths: list[str], names: list[str], missing: str) -> str:
    for path in paths:
        if path and Path(path).is_file() and os.access(path, os.X_OK):
            return path
    for name in names:
        found = shutil.which(name)
        if found:
            return found
    raise RenderError(missing)


def find_chrome() -> str:
    return find_binary(CHROME_PATHS, ["google-chrome", "chromium"],
                       "Google Chrome was not found. Install it from https://www.google.com/chrome/ "
                       "or set CHROME to the path of a Chrome or Chromium binary, then run this again.")


def find_blender() -> str:
    return find_binary(BLENDER_PATHS, ["blender"],
                       "Blender was not found. Install Blender 5.3 from https://www.blender.org/download/ "
                       "or set BLENDER to the path of its binary, then run this again.")


class Browser:
    """Headless Chrome driven over the DevTools protocol on a pipe (fds 3 and 4).

    A pipe needs nothing beyond the standard library, and unlike ``--screenshot`` it lets the
    script wait for the page to say it is done and read the errors it hit when it is not.
    """

    def __init__(self, chrome: str, profile: Path):
        # Chrome's own log, quoted when it dies before answering.
        self._log = open(profile / "chrome.log", "w+b")
        to_chrome_r, self._to_chrome = os.pipe()
        self._from_chrome, from_chrome_w = os.pipe()

        def wire_fds() -> None:
            # Chrome reads commands on fd 3 and writes replies on fd 4. Move both ends out of the
            # way first, in case a pipe already sits on 3 or 4; dup2 leaves the copies inheritable.
            r, w = os.dup(to_chrome_r), os.dup(from_chrome_w)
            os.dup2(r, 3)
            os.dup2(w, 4)

        self.proc = subprocess.Popen(
            [
                chrome,
                "--headless=new",
                "--remote-debugging-pipe",
                f"--user-data-dir={profile}",
                "--no-first-run",
                "--no-default-browser-check",
                "--hide-scrollbars",
                "--allow-file-access-from-files",
                "--ignore-gpu-blocklist",
                "--enable-unsafe-swiftshader",
                "about:blank",
            ],
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=self._log,
            preexec_fn=wire_fds,
            close_fds=False,
        )
        os.close(to_chrome_r)
        os.close(from_chrome_w)
        self._buf = b""
        self._next_id = 0
        self.events: list[dict] = []

    def _send(self, method: str, params: dict | None = None, session: str | None = None) -> int:
        self._next_id += 1
        msg = {"id": self._next_id, "method": method, "params": params or {}}
        if session:
            msg["sessionId"] = session
        try:
            os.write(self._to_chrome, json.dumps(msg).encode() + b"\0")
        except BrokenPipeError:
            raise RenderError(f"Chrome exited before it could render.{self._last_words()} "
                              "Check that Chrome starts on its own, then run this again.") from None
        return self._next_id

    def _last_words(self) -> str:
        self._log.flush()
        self._log.seek(0)
        lines = [ln.strip() for ln in self._log.read().decode(errors="replace").splitlines() if ln.strip()]
        return f" Its last message was: {lines[-1][:300]}" if lines else ""

    def _read(self) -> dict:
        while b"\0" not in self._buf:
            chunk = os.read(self._from_chrome, 1 << 20)
            if not chunk:
                raise RenderError(
                    f"Chrome closed the connection while rendering.{self._last_words()} Run the "
                    "script again; if it keeps happening, update Chrome."
                )
            self._buf += chunk
        raw, self._buf = self._buf.split(b"\0", 1)
        return json.loads(raw)

    def call(self, method: str, params: dict | None = None, session: str | None = None) -> dict:
        want = self._send(method, params, session)
        while True:
            msg = self._read()
            if msg.get("id") == want:
                if "error" in msg:
                    raise RenderError(f"Chrome refused {method}: {msg['error'].get('message')}.")
                return msg.get("result", {})
            if "method" in msg:
                self.events.append(msg)

    def close(self) -> None:
        try:
            self._send("Browser.close")
        except OSError:
            pass
        try:
            self.proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait()
        for fd in (self._to_chrome, self._from_chrome):
            try:
                os.close(fd)
            except OSError:
                pass
        self._log.close()


def page_errors(events: list[dict]) -> list[str]:
    """The exceptions and console errors a page reported, for the failure message."""
    out = []
    for ev in events:
        p = ev.get("params", {})
        if ev.get("method") == "Runtime.exceptionThrown":
            d = p.get("exceptionDetails", {})
            out.append(d.get("exception", {}).get("description") or d.get("text", "an exception"))
        elif ev.get("method") == "Runtime.consoleAPICalled" and p.get("type") == "error":
            out.append(" ".join(str(a.get("value", a.get("description", ""))) for a in p.get("args", [])))
        elif ev.get("method") == "Log.entryAdded" and p.get("entry", {}).get("level") == "error":
            out.append(p["entry"].get("text", ""))
    return [line.splitlines()[0][:300] for line in out if line]


def capture(browser: Browser, session: str, shot: Shot, page: str, params: dict[str, str]) -> Image.Image:
    params = dict(params, w=str(shot.width), h=str(shot.height))
    query = "&".join(f"{k}={v}" for k, v in params.items())
    url = (HERE / page).as_uri() + "?" + query

    browser.events.clear()
    browser.call("Emulation.setDeviceMetricsOverride", {
        "width": shot.width, "height": shot.height,
        "deviceScaleFactor": shot.scale, "mobile": False,
    }, session)
    browser.call("Page.navigate", {"url": url}, session)

    deadline = time.monotonic() + TIMEOUT_S
    state = None
    while time.monotonic() < deadline:
        res = browser.call("Runtime.evaluate", {
            "expression": "JSON.stringify(window.__render || null)", "returnByValue": True,
        }, session)
        state = json.loads(res.get("result", {}).get("value") or "null")
        if state and state.get("error"):
            raise RenderError(
                f"{shot.name}: the page stopped with an error: {state['error']}. "
                "Fix the scene, or check the network if it could not load a file."
            )
        if state and state.get("done"):
            if os.environ.get("RENDER_DEBUG"):
                print(json.dumps(state))
            break
        time.sleep(0.25)
    else:
        errors = page_errors(browser.events)
        detail = f" Chrome reported: {'; '.join(errors)}." if errors else ""
        raise RenderError(
            f"{shot.name}: the page did not finish drawing within {TIMEOUT_S} seconds.{detail} "
            "Run it again with RENDER_DEBUG=1 to see the page's state."
        )

    res = browser.call("Page.captureScreenshot", {"format": "png", "fromSurface": True}, session)
    img = Image.open(io.BytesIO(base64.b64decode(res["data"]))).convert("RGB")
    want = (shot.width * shot.scale, shot.height * shot.scale)
    if img.size != want:
        raise RenderError(
            f"{shot.name}: the screenshot came back {img.size[0]} × {img.size[1]} instead of "
            f"{want[0]} × {want[1]}. Close other Chrome windows started by scripts and run again."
        )
    return img


# ---------------------------------------------------------------------------------------------
# Pinned files: checked, cached, never committed.
def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def pinned(name: str, url: str, digest: str, local: list[Path] = ()) -> Path:
    """The path of a file whose SHA-256 is digest: a local copy if one matches, else the cached
    download, fetched from url if it is missing."""
    for path in [*local, CACHE / name]:
        if path.is_file() and sha256(path.read_bytes()) == digest:
            return path
    try:
        with urllib.request.urlopen(url, timeout=30) as res:
            data = res.read()
    except OSError as err:
        raise RenderError(f"Could not download {url} ({err}). Check the network connection and "
                          "run this again; after one good run the file is cached.") from None
    if sha256(data) != digest:
        raise RenderError(f"{url} does not match its pinned SHA-256, so it was not used. If the "
                          "version was changed on purpose, update the hash in render.py.")
    dst = CACHE / name
    dst.parent.mkdir(parents=True, exist_ok=True)
    dst.write_bytes(data)
    return dst


def icon_svg(name: str) -> str:
    if name == "star":
        return (BRAND / "quark-mark.svg").read_text()
    local = REPO / "web" / "node_modules" / "@tabler" / "icons" / "icons" / "outline" / f"{name}.svg"
    path = pinned(f"tabler-{TABLER_VERSION}/{name}.svg", TABLER_URL.format(name=name),
                  TABLER_SHA256[name], [local])
    return path.read_text()


def font_path() -> Path:
    return pinned("Geist-Medium.ttf", FONT_URL, FONT_SHA256)


# Draw an SVG 8x larger than the dot grid, centred, and average each cell: the coverage of every
# dot, row by row from the top.
COVERAGE_JS = """
async (svg, gx, gy, dots, shift) => {
  const SS = 8;
  const img = new Image();
  img.src = "data:image/svg+xml;charset=utf-8," + encodeURIComponent(svg);
  await img.decode();
  const c = document.createElement("canvas");
  c.width = gx * SS; c.height = gy * SS;
  const g = c.getContext("2d");
  const size = dots * SS;
  g.drawImage(img, (c.width - size) / 2, (c.height - size) / 2 - shift * SS, size, size);
  const a = g.getImageData(0, 0, c.width, c.height).data;
  const cov = [];
  for (let j = 0; j < gy; j++) for (let i = 0; i < gx; i++) {
    let s = 0;
    for (let y = 0; y < SS; y++) for (let x = 0; x < SS; x++) s += a[((j * SS + y) * c.width + i * SS + x) * 4 + 3];
    cov.push(Math.round(s / (SS * SS * 255) * 1000) / 1000);
  }
  return cov;
}
"""


def coverage(browser: Browser, session: str, part: dict) -> list[float]:
    svg = icon_svg(part["icon"]).replace("currentColor", "#000")
    if part["icon"] != "star":
        svg = svg.replace('stroke-width="2"', f'stroke-width="{part.get("stroke", STROKE)}"', 1)
    args = json.dumps([svg, GRID[0], GRID[1], part.get("size", ICON_DOTS), 1.5])
    res = browser.call("Runtime.evaluate", {
        "expression": f"({COVERAGE_JS})(...{args})", "awaitPromise": True, "returnByValue": True,
    }, session)
    if "exceptionDetails" in res:
        raise RenderError(f"Chrome could not read the {part['icon']} icon: "
                          f"{res['exceptionDetails'].get('text', 'unknown error')}.")
    return res["result"]["value"]


def render_tiles(blender: str, shot: Shot, parts: list[dict], seed: int, work: Path) -> Image.Image:
    """Render one tile scene with Blender and return it."""
    out = work / f"{shot.name}.png"
    spec = dict(shot.params, seed=seed, width=shot.width * shot.scale, height=shot.height * shot.scale,
                out=str(out), font=str(font_path()), grid=list(GRID), parts=parts)
    spec_path = work / f"{shot.name}.json"
    spec_path.write_text(json.dumps(spec))
    log = work / f"{shot.name}.log"
    with open(log, "w") as fh:
        try:
            proc = subprocess.run(
                [blender, "-b", "--factory-startup", "--python-exit-code", "1",
                 "--python", str(HERE / "tiles.py"), "--", str(spec_path)],
                stdin=subprocess.DEVNULL, stdout=fh, stderr=subprocess.STDOUT,
                timeout=BLENDER_TIMEOUT_S, check=False,
            )
        except subprocess.TimeoutExpired:
            raise RenderError(f"{shot.name}: Blender did not finish within {BLENDER_TIMEOUT_S} "
                              "seconds. Check that Cycles can use the GPU, then run this again.") from None
    if proc.returncode != 0 or not out.is_file():
        lines = [ln.rstrip() for ln in log.read_text(errors="replace").splitlines() if ln.strip()]
        said = f"Its last lines: {' / '.join(lines[-4:])[:600]}." if lines else "It printed nothing."
        raise RenderError(f"{shot.name}: Blender stopped (exit {proc.returncode}). {said} "
                          f"The full log was {log.name}; Blender 5.3 is the tested version.")
    img = Image.open(out).convert("RGB")
    want = (shot.width * shot.scale, shot.height * shot.scale)
    if img.size != want:
        raise RenderError(f"{shot.name}: Blender wrote {img.size[0]} × {img.size[1]} instead of "
                          f"{want[0]} × {want[1]}.")
    return img


def open_page(browser: Browser) -> str:
    target = browser.call("Target.createTarget", {"url": "about:blank"})["targetId"]
    session = browser.call("Target.attachToTarget", {"targetId": target, "flatten": True})["sessionId"]
    for domain in ("Page", "Runtime", "Log"):
        browser.call(f"{domain}.enable", {}, session)
    return session


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("only", nargs="*", help="render only images whose names start with these")
    ap.add_argument("--seed", type=int, default=5, help="the scatter of tiles (default 5)")
    ap.add_argument("--out", type=Path, default=OUT, help="where to write the JPEGs")
    args = ap.parse_args()

    shots = [s for s in SHOTS if not args.only or any(s.name.startswith(o) for o in args.only)]
    if not shots:
        names = ", ".join(s.name for s in SHOTS)
        print(f"No image matches {' '.join(args.only)}. The images are: {names}.", file=sys.stderr)
        return 2

    try:
        chrome = find_chrome()
        needs_blender = any(s.kind in ("tiles", "social") for s in shots)
        blender = find_blender() if needs_blender else ""
        args.out.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(prefix="quark-renders-") as tmp:
            work = Path(tmp)
            (work / "chrome").mkdir()
            browser = Browser(chrome, work / "chrome")
            try:
                session = open_page(browser)
                parts = []
                if needs_blender:
                    for n, part in enumerate(PARTS, 1):
                        parts.append({"label": part["label"], "number": f"{n:02d}",
                                      "cov": coverage(browser, session, part)})
                for shot in shots:
                    started = time.monotonic()
                    if shot.kind == "header":
                        img = capture(browser, session, shot, "header.html",
                                      dict(shot.params, seed=str(args.seed)))
                    else:
                        img = render_tiles(blender, shot, parts, args.seed, work)
                        if shot.kind == "social":
                            src = (work / f"{shot.name}.png").as_uri()
                            img = capture(browser, session, shot, "social.html", {"img": src})
                    if shot.out_size:
                        img = img.resize(shot.out_size, Image.LANCZOS)
                    dst = args.out / f"{shot.name}.jpg"
                    img.save(dst, "JPEG", quality=shot.quality, optimize=True, progressive=True)
                    kb = dst.stat().st_size / 1000
                    print(f"wrote {dst} ({img.size[0]} × {img.size[1]}, {kb:.0f} kB, "
                          f"{time.monotonic() - started:.1f} s)", flush=True)
            finally:
                browser.close()
    except RenderError as err:
        print(f"render.py: {err}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
