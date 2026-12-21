#!/usr/bin/env python3
"""Render Quark's brand images: glass tiles with dot-matrix icons, and the header banners.

The images are drawn by two pages in this directory and captured with headless Chrome, the way
Qubit makes its sign-in art:

    tiles.html   a three.js scene: thick frosted glass tiles, each with a dot-matrix screen that
                 shows one of Quark's icons, scattered on a matte floor. Parameters in the query
                 string: mode (dark|light), layout (wide|tall|social), seed, w, h.
    header.html  the header banners: an aurora (dark) or a pastel wash (light) with the lockup
                 centred. Parameters: mode, seed, w, h.

This script opens each page in headless Chrome at twice the CSS size, waits until the page says
it has finished drawing (it sets ``window.__render``), takes a screenshot over the DevTools
protocol and saves it as a progressive JPEG in ``brand/renders/``. Every random choice in the
pages comes from the seed, so running the script twice gives the same images.

Usage, from the repository root:

    python3 brand/tools/renders/render.py              # every image
    python3 brand/tools/renders/render.py social       # only the images whose names start so
    python3 brand/tools/renders/render.py --seed 7     # another scatter of tiles

Needs Python 3.10+, Pillow, Google Chrome, and a network connection: the pages load three.js
and the Geist font, pinned to exact versions, from cdn.jsdelivr.net.
"""

from __future__ import annotations

import argparse
import base64
import io
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
from dataclasses import dataclass
from pathlib import Path

try:
    from PIL import Image
except ImportError:  # Pillow is the one package this needs; say how to get it.
    sys.exit("render.py needs Pillow. Install it with `python3 -m pip install Pillow` and run again.")

HERE = Path(__file__).resolve().parent
OUT = HERE.parent.parent / "renders"
CHROME_PATHS = [
    os.environ.get("CHROME", ""),
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    "/usr/bin/google-chrome",
    "/usr/bin/google-chrome-stable",
    "/usr/bin/chromium",
]
# How long one page may take to draw. The tile scene needs a few seconds on a laptop GPU and
# about a minute on a software renderer; past this, something is wrong rather than slow.
TIMEOUT_S = 180
# JPEG settings, as for Qubit's art. The headers and the social card are small enough that a
# higher quality costs little.
QUALITY = 86


@dataclass(frozen=True)
class Shot:
    """One image: the page that draws it, its CSS size, and how it is saved."""

    name: str
    page: str
    params: dict[str, str]
    width: int
    height: int
    scale: int = 2  # device pixels per CSS pixel in the screenshot
    out_size: tuple[int, int] | None = None  # resample to this size (the social card)
    quality: int = QUALITY


SHOTS = [
    Shot("tiles-wide-dark", "tiles.html", {"mode": "dark", "layout": "wide"}, 1600, 900),
    Shot("tiles-wide-light", "tiles.html", {"mode": "light", "layout": "wide"}, 1600, 900),
    Shot("tiles-tall-dark", "tiles.html", {"mode": "dark", "layout": "tall"}, 760, 960),
    Shot("tiles-tall-light", "tiles.html", {"mode": "light", "layout": "tall"}, 760, 960),
    # Drawn at 2x and resampled to 1x, so the lockup's edges are antialiased from four samples.
    Shot("social", "tiles.html", {"mode": "dark", "layout": "social"}, 1200, 630,
         out_size=(1200, 630), quality=90),
    Shot("header-dark", "header.html", {"mode": "dark"}, 1120, 288, quality=88),
    Shot("header-light", "header.html", {"mode": "light"}, 1120, 288, quality=88),
]


class RenderError(Exception):
    """A render that could not finish, with a sentence that says what to do."""


def find_chrome() -> str:
    for path in CHROME_PATHS:
        if path and Path(path).is_file() and os.access(path, os.X_OK):
            return path
    found = shutil.which("google-chrome") or shutil.which("chromium")
    if found:
        return found
    raise RenderError(
        "Google Chrome was not found. Install it from https://www.google.com/chrome/ or set "
        "CHROME to the path of a Chrome or Chromium binary, then run this again."
    )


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


def capture(browser: Browser, session: str, shot: Shot, seed: int) -> Image.Image:
    params = dict(shot.params, seed=str(seed), w=str(shot.width), h=str(shot.height))
    query = "&".join(f"{k}={v}" for k, v in params.items())
    url = (HERE / shot.page).as_uri() + "?" + query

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
            "Check the network connection (the page loads three.js and a font from "
            "cdn.jsdelivr.net), then run this again."
        )

    res = browser.call("Page.captureScreenshot", {"format": "png", "fromSurface": True}, session)
    img = Image.open(io.BytesIO(base64.b64decode(res["data"]))).convert("RGB")
    want = (shot.width * shot.scale, shot.height * shot.scale)
    if img.size != want:
        raise RenderError(
            f"{shot.name}: the screenshot came back {img.size[0]} × {img.size[1]} instead of "
            f"{want[0]} × {want[1]}. Close other Chrome windows started by scripts and run again."
        )
    if shot.out_size:
        img = img.resize(shot.out_size, Image.LANCZOS)
    return img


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
        args.out.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(prefix="quark-renders-") as profile:
            browser = Browser(chrome, Path(profile))
            try:
                target = browser.call("Target.createTarget", {"url": "about:blank"})["targetId"]
                session = browser.call("Target.attachToTarget",
                                       {"targetId": target, "flatten": True})["sessionId"]
                for domain in ("Page", "Runtime", "Log"):
                    browser.call(f"{domain}.enable", {}, session)
                for shot in shots:
                    started = time.monotonic()
                    img = capture(browser, session, shot, args.seed)
                    dst = args.out / f"{shot.name}.jpg"
                    img.save(dst, "JPEG", quality=shot.quality, optimize=True, progressive=True)
                    kb = dst.stat().st_size / 1024
                    print(f"wrote {dst} ({img.size[0]} × {img.size[1]}, {kb:.0f} kB, "
                          f"{time.monotonic() - started:.1f} s)")
            finally:
                browser.close()
    except RenderError as err:
        print(f"render.py: {err}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
