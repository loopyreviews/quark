import { describe, expect, it } from "vitest";
import { CROP_MAX_ZOOM, baseScale, clampView, cropRect, initialView, zoomAbout } from "./AvatarCrop.tsx";

const stage = 300;
const wide = { w: 1200, h: 600 };
const tall = { w: 400, h: 1000 };

/** The picture covers the stage: no empty edge anywhere. */
function covers(v: { zoom: number; x: number; y: number }, img: { w: number; h: number }) {
  const s = baseScale(img, stage) * v.zoom;
  return v.x <= 1e-9 && v.y <= 1e-9 && v.x + img.w * s >= stage - 1e-9 && v.y + img.h * s >= stage - 1e-9;
}

describe("crop geometry", () => {
  it("starts centred with the short side filling the stage", () => {
    const v = initialView(wide, stage);
    expect(v.zoom).toBe(1);
    expect(v.y).toBe(0);
    expect(v.x).toBe(-150);
    const r = cropRect(v, wide, stage);
    expect(r.sx).toBeCloseTo(300);
    expect(r.sy).toBeCloseTo(0);
    expect(r.side).toBeCloseTo(600);

    const t = cropRect(initialView(tall, stage), tall, stage);
    expect(t.sx).toBeCloseTo(0);
    expect(t.sy).toBeCloseTo(300);
    expect(t.side).toBeCloseTo(400);
  });

  it("never lets the picture leave an edge of the stage uncovered", () => {
    for (const v of [
      { zoom: 1, x: 50, y: 50 },
      { zoom: 1, x: -10_000, y: -10_000 },
      { zoom: 0.2, x: 0, y: 0 },
      { zoom: 9, x: -400, y: 20 },
    ]) {
      const c = clampView(v, wide, stage);
      expect(c.zoom).toBeGreaterThanOrEqual(1);
      expect(c.zoom).toBeLessThanOrEqual(CROP_MAX_ZOOM);
      expect(covers(c, wide)).toBe(true);
    }
  });

  it("zooms about a point, keeping what is under it in place", () => {
    const v = initialView(wide, stage);
    const z = zoomAbout(v, 2, 150, 150, wide, stage);
    expect(z.zoom).toBe(2);
    // The source pixel under the stage centre is the same before and after.
    const before = cropRect(v, wide, stage);
    const after = cropRect(z, wide, stage);
    expect(before.sx + before.side / 2).toBeCloseTo(after.sx + after.side / 2);
    expect(before.sy + before.side / 2).toBeCloseTo(after.sy + after.side / 2);
    expect(after.side).toBeCloseTo(300);
    // Zooming back out returns to the start.
    const back = zoomAbout(z, 1, 150, 150, wide, stage);
    expect(back.x).toBeCloseTo(v.x);
    expect(back.y).toBeCloseTo(v.y);
  });

  it("keeps the crop inside the picture at every zoom and position", () => {
    for (const z of [1, 1.5, 2.5, CROP_MAX_ZOOM]) {
      for (const [x, y] of [
        [0, 0],
        [-5000, -5000],
        [-123, -45],
      ]) {
        const r = cropRect(clampView({ zoom: z, x, y }, tall, stage), tall, stage);
        expect(r.sx).toBeGreaterThanOrEqual(-1e-9);
        expect(r.sy).toBeGreaterThanOrEqual(-1e-9);
        expect(r.sx + r.side).toBeLessThanOrEqual(tall.w + 1e-9);
        expect(r.sy + r.side).toBeLessThanOrEqual(tall.h + 1e-9);
      }
    }
  });
});
