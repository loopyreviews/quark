import { describe, expect, it } from "vitest";
import {
  DAY,
  HOUR,
  LABEL_INSET,
  MINUTE,
  MIN_BAR,
  MIN_SPAN,
  SECOND,
  boxOf,
  clampView,
  extentOf,
  factsOf,
  fitView,
  instants,
  layoutRow,
  panView,
  spansOf,
  textWidth,
  tickStep,
  ticksOf,
  timeAt,
  xOf,
  zoomView,
  type TimelineRow,
} from "./timeline.ts";

// Local times, so the tests read the same in any zone.
const at = (h: number, m = 0, s = 0, day = 20) => new Date(2026, 11, day, h, m, s).getTime();
const NOW = at(14, 30);
const row = (over: Partial<TimelineRow>): TimelineRow => ({ key: "k", name: "train", tone: "ok", state: "Succeeded", ...over });

describe("spansOf", () => {
  it("draws only a wait, up to the present, for something still queued", () => {
    const s = spansOf(row({ queued: at(14) }), NOW);
    expect(s).toEqual({ wait: { start: at(14), end: NOW }, run: undefined, live: true });
  });

  it("ends the wait where the run begins and the run at the present while it goes", () => {
    const s = spansOf(row({ queued: at(14), start: at(14, 4) }), NOW);
    expect(s.wait).toEqual({ start: at(14), end: at(14, 4) });
    expect(s.run).toEqual({ start: at(14, 4), end: NOW });
    expect(s.live).toBe(true);
  });

  it("stops at the end once there is one", () => {
    const s = spansOf(row({ queued: at(14), start: at(14, 4), end: at(14, 20) }), NOW);
    expect(s.run).toEqual({ start: at(14, 4), end: at(14, 20) });
    expect(s.live).toBe(false);
  });

  it("has no run for something that ended without starting", () => {
    const s = spansOf(row({ queued: at(14), end: at(14, 20) }), NOW);
    expect(s).toEqual({ wait: { start: at(14), end: at(14, 20) }, run: undefined, live: false });
  });

  it("has no wait when it began the moment it was asked for", () => {
    expect(spansOf(row({ queued: at(14), start: at(14), end: at(14, 5) }), NOW).wait).toBeUndefined();
  });
});

describe("extentOf", () => {
  it("runs from the first moment to the last, with the present for what is still going", () => {
    const rows = [row({ start: at(14, 2), end: at(14, 10) }), row({ queued: at(14), start: at(14, 5) })];
    expect(extentOf(rows, NOW)).toEqual({ start: at(14), end: NOW });
  });

  it("stops at the last end when nothing is going", () => {
    const rows = [row({ start: at(9), end: at(10) }), row({ queued: at(9), start: at(10), end: at(11, 30) })];
    expect(extentOf(rows, NOW)).toEqual({ start: at(9), end: at(11, 30) });
  });

  it("is null when no row has a time", () => {
    expect(extentOf([], NOW)).toBeNull();
    expect(extentOf([row({})], NOW)).toBeNull();
  });
});

describe("factsOf", () => {
  it("says the state, the wait, the run and what it used", () => {
    expect(factsOf(row({ queued: at(14), start: at(14, 1), end: at(14, 3), amount: "0.25 CU" }), NOW)).toEqual(["Succeeded", "waited 1m", "ran 2m", "0.25 CU"]);
  });

  it("counts a running thing up to the present, in its own verb", () => {
    expect(factsOf(row({ start: at(13, 48), state: "Running", verb: "up", amount: "3 CU" }), NOW)).toEqual(["Running", "up 42m", "3 CU"]);
  });

  it("leaves out a wait or a run of no length", () => {
    expect(factsOf(row({ queued: at(14), start: at(14), end: at(14), state: "Cancelled" }), NOW)).toEqual(["Cancelled"]);
  });
});

describe("the scale", () => {
  const view = { start: at(14), end: at(15) };

  it("maps a time to a pixel and back", () => {
    expect(xOf(at(14, 30), view, 600)).toBe(300);
    expect(timeAt(300, view, 600)).toBe(at(14, 30));
    expect(timeAt(xOf(at(14, 12, 7), view, 913), view, 913)).toBeCloseTo(at(14, 12, 7), 6);
  });

  it("fits the whole with room before it and room for a note after it", () => {
    const extent = { start: at(14), end: at(15) };
    const fit = fitView(extent, 1000);
    expect(xOf(extent.start, fit, 1000)).toBeCloseTo(12, 6);
    expect(xOf(extent.end, fit, 1000)).toBeCloseTo(1000 - 64, 6);
  });

  it("does not stretch a few seconds across the plot", () => {
    const fit = fitView({ start: at(14), end: at(14, 0, 2) }, 1000);
    expect(fit.end - fit.start).toBeGreaterThan(30 * SECOND);
    expect(xOf(at(14, 0, 2), fit, 1000)).toBeLessThan(100);
  });

  it("still leaves room on a very narrow plot", () => {
    const extent = { start: at(14), end: at(15) };
    const fit = fitView(extent, 100);
    expect(xOf(extent.start, fit, 100)).toBeGreaterThan(0);
    expect(xOf(extent.end, fit, 100)).toBeLessThan(100);
  });
});

describe("zoomView", () => {
  const whole = { start: at(14), end: at(15) };

  it("keeps the moment under the pointer where it is", () => {
    const anchor = at(14, 45);
    const before = xOf(anchor, whole, 800);
    const zoomed = zoomView(whole, 0.5, anchor, whole)!;
    expect(zoomed.end - zoomed.start).toBe(30 * MINUTE);
    expect(xOf(anchor, zoomed, 800)).toBeCloseTo(before, 6);
  });

  it("goes back to the whole when zoomed out as far as it goes", () => {
    const zoomed = zoomView(whole, 0.5, at(14, 30), whole)!;
    expect(zoomView(zoomed, 2, at(14, 30), whole)).toBeNull();
    expect(zoomView(whole, 2, at(14, 30), whole)).toBeNull();
  });

  it("stays inside the whole when zooming out near an end", () => {
    const near = { start: at(14, 50), end: at(15) };
    const out = zoomView(near, 3, at(14, 59), whole)!;
    expect(out.end).toBe(whole.end);
    expect(out.end - out.start).toBe(30 * MINUTE);
  });

  it("stops zooming in where the ruler counts single seconds", () => {
    let v = whole;
    for (let i = 0; i < 30; i++) {
      v = zoomView(v, 0.5, at(14, 30), whole) ?? v;
    }
    expect(v.end - v.start).toBe(MIN_SPAN);
  });
});

describe("panView and clampView", () => {
  const whole = { start: at(14), end: at(15) };
  const view = { start: at(14, 20), end: at(14, 30) };

  it("moves the window by a length of time", () => {
    expect(panView(view, 5 * MINUTE, whole)).toEqual({ start: at(14, 25), end: at(14, 35) });
  });

  it("stops at either end of the whole and keeps its length", () => {
    expect(panView(view, HOUR, whole)).toEqual({ start: at(14, 50), end: at(15) });
    expect(panView(view, -HOUR, whole)).toEqual({ start: at(14), end: at(14, 10) });
  });

  it("shrinks a window longer than the whole to the whole", () => {
    expect(clampView({ start: at(13), end: at(16) }, whole)).toEqual(whole);
  });
});

describe("tickStep", () => {
  const step = (span: number, width: number) => tickStep(span, width).ms;

  it("takes the smallest step whose labels have room", () => {
    expect(step(10 * SECOND, 1000)).toBe(SECOND);
    expect(step(60 * SECOND, 1000)).toBe(10 * SECOND);
    expect(step(13 * MINUTE, 1000)).toBe(2 * MINUTE);
    expect(step(44 * MINUTE, 1000)).toBe(5 * MINUTE);
    expect(step(HOUR, 1000)).toBe(10 * MINUTE);
    expect(step(3 * HOUR, 1000)).toBe(30 * MINUTE);
    expect(step(9 * HOUR, 1000)).toBe(HOUR);
    expect(step(15 * HOUR, 1000)).toBe(2 * HOUR);
    expect(step(26 * HOUR, 1000)).toBe(3 * HOUR);
    expect(step(3 * DAY, 1000)).toBe(12 * HOUR);
    expect(step(8 * DAY, 1000)).toBe(DAY);
    expect(step(15 * DAY, 1000)).toBe(2 * DAY);
    expect(step(30 * DAY, 1000)).toBe(4 * DAY);
    expect(step(50 * DAY, 1000)).toBe(7 * DAY);
    expect(step(200 * DAY, 1000)).toBe(30 * DAY);
  });

  it("takes a bigger step on a narrow plot", () => {
    expect(step(44 * MINUTE, 230)).toBe(10 * MINUTE);
    expect(step(3 * HOUR, 230)).toBe(HOUR);
    expect(step(26 * HOUR, 230)).toBe(6 * HOUR);
  });

  it("counts in years past the ladder", () => {
    expect(step(30 * 365 * DAY, 1000)).toBeGreaterThan(365 * DAY);
  });
});

describe("instants", () => {
  it("lands on the local clock's round times", () => {
    expect(instants({ unit: "ms", n: HOUR }, at(10, 7), at(12, 40))).toEqual([at(11), at(12)]);
    expect(instants({ unit: "ms", n: 15 * MINUTE }, at(10, 7), at(10, 50))).toEqual([at(10, 15), at(10, 30), at(10, 45)]);
    expect(instants({ unit: "ms", n: 5 * SECOND }, at(10, 0, 3), at(10, 0, 16))).toEqual([at(10, 0, 5), at(10, 0, 10), at(10, 0, 15)]);
  });

  it("includes both ends of the window", () => {
    expect(instants({ unit: "ms", n: HOUR }, at(10), at(12))).toEqual([at(10), at(11), at(12)]);
  });

  it("starts over at each local midnight", () => {
    expect(instants({ unit: "ms", n: 6 * HOUR }, at(20), at(7, 0, 0, 21))).toEqual([at(0, 0, 0, 21), at(6, 0, 0, 21)]);
  });

  it("steps whole days at local midnight, and weeks on Mondays", () => {
    expect(instants({ unit: "day", n: 1 }, at(10, 0, 0, 20), at(10, 0, 0, 22))).toEqual([at(0, 0, 0, 21), at(0, 0, 0, 22)]);
    const mondays = instants({ unit: "day", n: 7 }, at(0, 0, 0, 1), at(0, 0, 0, 31));
    expect(mondays.map((t) => new Date(t).getDay())).toEqual([1, 1, 1, 1]);
    expect(mondays.map((t) => new Date(t).getDate())).toEqual([7, 14, 21, 28]);
    // Every other week is every other Monday.
    const fortnights = instants({ unit: "day", n: 14 }, at(0, 0, 0, 1), at(0, 0, 0, 31));
    expect(fortnights).toHaveLength(2);
    expect(mondays).toEqual(expect.arrayContaining(fortnights));
    expect(new Date(fortnights[1]).getDate() - new Date(fortnights[0]).getDate()).toBe(14);
    // Every other day, and every fourth, keep their count across a month's end.
    const alternate = instants({ unit: "day", n: 2 }, at(0, 0, 0, 27), new Date(2027, 0, 4).getTime());
    expect(alternate.map((t) => new Date(t).getDate())).toEqual([28, 30, 1, 3]);
  });

  it("steps months on the first, and quarters on the quarter's", () => {
    const firsts = instants({ unit: "month", n: 1 }, new Date(2026, 9, 15).getTime(), new Date(2027, 1, 2).getTime());
    expect(firsts.map((t) => `${new Date(t).getFullYear()}-${new Date(t).getMonth() + 1}-${new Date(t).getDate()}`)).toEqual(["2026-11-1", "2026-12-1", "2027-1-1", "2027-2-1"]);
    const quarters = instants({ unit: "month", n: 3 }, new Date(2026, 0, 1).getTime(), new Date(2026, 11, 31).getTime());
    expect(quarters.map((t) => new Date(t).getMonth())).toEqual([0, 3, 6, 9]);
    const halves = instants({ unit: "month", n: 6 }, new Date(2026, 0, 1).getTime(), new Date(2027, 0, 31).getTime());
    expect(halves.map((t) => new Date(t).getMonth())).toEqual([0, 6, 0]);
  });
});

describe("ticksOf", () => {
  const labels = (view: { start: number; end: number }, width: number, now = NOW) => ticksOf(view, width, now).major.map((t) => [t.date, t.label].filter(Boolean).join(" "));

  it("labels with the local clock, and no date for today", () => {
    expect(labels({ start: at(13, 58), end: at(14, 44) }, 1000)).toEqual(["14:00", "14:05", "14:10", "14:15", "14:20", "14:25", "14:30", "14:35", "14:40"]);
  });

  it("shows seconds when the step is under a minute", () => {
    expect(labels({ start: at(14, 0, 2), end: at(14, 0, 58) }, 1000)).toEqual(["14:00:10", "14:00:20", "14:00:30", "14:00:40", "14:00:50"]);
  });

  it("names the day the window opens on apart from the labels, unless it is today", () => {
    const yesterday = { start: at(13, 58, 0, 19), end: at(14, 44, 0, 19) };
    expect(ticksOf(yesterday, 1000, NOW).day).toBe("Dec 19");
    expect(labels(yesterday, 1000).slice(0, 3)).toEqual(["14:00", "14:05", "14:10"]);
    expect(ticksOf({ start: at(13, 58), end: at(14, 44) }, 1000, NOW).day).toBe("");
    // Another year says so.
    const lastYear = { start: new Date(2025, 11, 19, 13, 58).getTime(), end: new Date(2025, 11, 19, 14, 44).getTime() };
    expect(ticksOf(lastYear, 1000, NOW).day).toBe("Dec 19, 2025");
    // Labels that are dates need no day beside them.
    expect(ticksOf({ start: at(0, 0, 0, 14), end: at(23, 0, 0, 18) }, 320, NOW).day).toBe("");
  });

  it("says the date where the day changes, alone at midnight", () => {
    // Into today from yesterday: today's date is said too, because the ruler began on another day.
    const overnight = { start: at(19, 30, 0, 19), end: at(4, 30, 0, 20) };
    expect(labels(overnight, 1000)).toEqual(["20:00", "21:00", "22:00", "23:00", "Dec 20", "01:00", "02:00", "03:00", "04:00"]);
    expect(ticksOf(overnight, 1000, NOW).day).toBe("Dec 19");
    const intoTomorrow = { start: at(19, 30), end: at(4, 30, 0, 21) };
    expect(labels(intoTomorrow, 1000)).toEqual(["20:00", "21:00", "22:00", "23:00", "Dec 21", "01:00", "02:00", "03:00", "04:00"]);
    expect(ticksOf(intoTomorrow, 1000, NOW).day).toBe("");
    // Twice a day, noon keeps its time and midnight is the date.
    const days = { start: at(6, 0, 0, 14), end: at(20, 0, 0, 18) };
    expect(labels(days, 600)).toEqual(["12:00", "Dec 15", "12:00", "Dec 16", "12:00", "Dec 17", "12:00", "Dec 18", "12:00"]);
    expect(ticksOf(days, 600, NOW).day).toBe("Dec 14");
  });

  it("labels days with the date and months with their name", () => {
    expect(labels({ start: at(0, 0, 0, 14), end: at(23, 0, 0, 18) }, 320)).toEqual(["Dec 14", "Dec 15", "Dec 16", "Dec 17", "Dec 18"]);
    const year = { start: new Date(2026, 5, 20).getTime(), end: new Date(2027, 1, 10).getTime() };
    expect(labels(year, 800)).toEqual(["Jul", "Aug", "Sep", "Oct", "Nov", "Dec", "Jan 2027", "Feb"]);
  });

  it("never lets a label reach the next tick, at any zoom or width", () => {
    const starts = [at(13, 58, 0, 19), at(23, 40, 0, 19), at(9, 12, 31)];
    const spans = [10 * SECOND, 47 * SECOND, 3 * MINUTE, 44 * MINUTE, 2 * HOUR, 5 * HOUR + 12 * MINUTE, 26 * HOUR, 3 * DAY, 20 * DAY, 100 * DAY, 3 * 365 * DAY];
    for (const start of starts) {
      for (const span of spans) {
        for (const width of [180, 230, 420, 950, 1400]) {
          const { major } = ticksOf({ start, end: start + span }, width, NOW);
          for (let i = 0; i + 1 < major.length; i++) {
            const text = [major[i].date, major[i].label].filter(Boolean).join(" ");
            expect(major[i].x + LABEL_INSET + textWidth(text, 11), `${text} at ${width}px over ${span}ms`).toBeLessThan(major[i + 1].x);
          }
        }
      }
    }
  });

  it("takes the finer step where the comfortable one would leave under three labels, if they fit", () => {
    // A phone's plot: an hour is a pixel short of its usual room, and three hours would label once.
    const narrow = { start: at(10), end: at(14, 47) };
    expect(ticksOf(narrow, 225, NOW).step.ms).toBe(HOUR);
    expect(labels(narrow, 225)).toEqual(["10:00", "11:00", "12:00", "13:00", "14:00"]);
    // Where the finer labels would touch, the step stays, however few it leaves.
    const short = { start: at(14, 0, 30), end: at(14, 5, 50) };
    expect(ticksOf(short, 225, NOW).step.ms).toBe(2 * MINUTE);
    expect(labels(short, 225)).toEqual(["14:02", "14:04"]);
    // With room for three or more, the comfortable step is the one.
    expect(ticksOf({ start: at(13, 58), end: at(14, 44) }, 1000, NOW).step.ms).toBe(5 * MINUTE);
  });

  it("labels a phone's plot whatever the length of the window", () => {
    // Five days from a Tuesday have no Monday in them: a ruler that went from days to weeks said nothing.
    const fiveDays = { start: at(8, 0, 0, 15), end: at(8, 0, 0, 20) };
    expect(ticksOf(fiveDays, 230, NOW).step.ms).toBe(2 * DAY);
    // The tick at Dec 20 is too near the edge for its label.
    expect(labels(fiveDays, 230)).toEqual(["Dec 16", "Dec 18", ""]);
    // Most of a working day: every other hour, where every third left two labels.
    expect(labels({ start: at(8, 30), end: at(15, 10) }, 225)).toEqual(["10:00", "12:00", "14:00"]);
    for (const width of [200, 230, 300]) {
      for (let span = 10 * SECOND; span < 2 * 365 * DAY; span *= 1.07) {
        for (const back of [0, 0.21, 0.43, 0.67, 0.89]) {
          const end = NOW - back * Math.min(span, 40 * DAY);
          const { major } = ticksOf({ start: end - span, end }, width, NOW);
          expect(major.filter((t) => t.label || t.date).length, `${width}px over ${span}ms`).toBeGreaterThan(0);
        }
      }
    }
  });

  it("drops a label that would run past the right edge and keeps its tick", () => {
    const { major } = ticksOf({ start: at(13, 58), end: at(14, 41) }, 1000, NOW);
    const last = major[major.length - 1];
    expect(last.t).toBe(at(14, 40));
    expect(last.label).toBe("");
    expect(major[major.length - 2].label).toBe("14:35");
  });

  it("marks the smaller step between labels, never on one", () => {
    const view = { start: at(13, 58), end: at(14, 44) };
    const { major, minor } = ticksOf(view, 1000, NOW);
    expect(minor).toHaveLength(46 - major.length + 1);
    for (const m of major) {
      expect(minor).not.toContain(m.x);
    }
  });
});

describe("boxOf", () => {
  const view = { start: at(14), end: at(15) };

  it("places a span on the plot", () => {
    expect(boxOf({ start: at(14, 15), end: at(14, 45) }, view, 600)).toEqual({ x: 150, w: 300, cutStart: false, cutEnd: false });
  });

  it("is null when none of it is in the window", () => {
    expect(boxOf({ start: at(13), end: at(13, 30) }, view, 600)).toBeNull();
    expect(boxOf({ start: at(15, 10), end: at(16) }, view, 600)).toBeNull();
  });

  it("keeps a short span wide enough to see", () => {
    expect(boxOf({ start: at(14, 30), end: at(14, 30, 2) }, view, 600, MIN_BAR)).toEqual({ x: 300, w: MIN_BAR, cutStart: false, cutEnd: false });
  });

  it("cuts a span that leaves the window, a little past the edge", () => {
    const cut = boxOf({ start: at(13), end: at(16) }, view, 600)!;
    expect(cut.cutStart && cut.cutEnd).toBe(true);
    expect(cut.x).toBeLessThan(0);
    expect(cut.x + cut.w).toBeGreaterThan(600);
    expect(cut.w).toBeLessThan(700);
  });
});

describe("layoutRow", () => {
  const view = { start: at(14), end: at(15) };
  const W = 600;

  it("draws the wait as a line up to the bar, and the bar's length beside it", () => {
    const l = layoutRow(row({ queued: at(14, 6), start: at(14, 12), end: at(14, 30) }), NOW, view, W);
    expect(l.wait).toMatchObject({ x: 60, w: 60 });
    expect(l.bar).toMatchObject({ x: 120, w: 180 });
    expect(l.note).toMatchObject({ text: "18m", side: "after" });
    expect(l.note!.x).toBeGreaterThan(300);
    expect(l.edge).toBe(false);
    expect(l.dot).toBeNull();
    expect(l.hit).toEqual({ x: 60, w: 240 });
  });

  it("squares the end of a bar that is still going", () => {
    const l = layoutRow(row({ start: at(14, 12), tone: "live" }), at(14, 30), view, W);
    expect(l.edge).toBe(true);
    expect(l.bar).toMatchObject({ x: 120, w: 180 });
  });

  it("moves a note that would sit across the line of the present just past it", () => {
    // Ended at 14:28, the present drawn at 14:30: twenty pixels on, in the middle of the note.
    const ended = row({ start: at(14, 6), end: at(14, 28) });
    const plain = layoutRow(ended, at(14, 30), view, W);
    expect(plain.note).toMatchObject({ text: "22m", side: "after" });
    expect(plain.note!.x).toBeCloseTo(280 + 7, 5);
    const past = layoutRow(ended, at(14, 30), view, W, 300);
    expect(past.note).toMatchObject({ text: "22m", side: "after" });
    expect(past.note!.x).toBeCloseTo(300 + 7, 5);
    // It is where the note of something still going sits, so the two line up.
    const going = layoutRow(row({ start: at(14, 6), tone: "live" }), at(14, 30), view, W, 300);
    expect(going.note!.x).toBeCloseTo(past.note!.x, 5);
    // Well short of the line, a note stays beside its bar.
    const early = layoutRow(row({ start: at(14, 6), end: at(14, 20) }), at(14, 30), view, W, 300);
    expect(early.note!.x).toBeCloseTo(200 + 7, 5);
    // With no room past the line it stays too.
    const edge = layoutRow(row({ start: at(14, 6), end: at(14, 56) }), at(14, 58), view, W, 580);
    expect(edge.note).toMatchObject({ text: "50m", side: "after" });
    expect(edge.note!.x).toBeCloseTo(560 + 7, 5);
  });

  it("puts the note inside the bar's end when there is no room after it", () => {
    const l = layoutRow(row({ start: at(14, 6), end: at(14, 59) }), NOW, view, W);
    expect(l.note!.side).toBe("inside");
    expect(l.note!.x + textWidth("53m", 11.5)).toBeLessThan(590);
    expect(l.note!.x).toBeGreaterThan(60);
  });

  it("puts it before the bar when it fits nowhere else, and leaves it out when it fits nowhere", () => {
    const tail = layoutRow(row({ start: at(14, 58), end: at(14, 59, 30) }), NOW, view, W);
    expect(tail.note).toMatchObject({ text: "1m 30s", side: "before" });
    expect(tail.note!.x + textWidth("1m 30s", 11.5)).toBeLessThan(580);
    const narrow = layoutRow(row({ start: at(14, 58), end: at(14, 59, 30) }), NOW, { start: at(14, 57, 30), end: at(15) }, 40);
    expect(narrow.note).toBeNull();
  });

  it("keeps a two-second bar wide enough to see and to point at", () => {
    const l = layoutRow(row({ start: at(14, 30), end: at(14, 30, 2) }), NOW, view, W);
    expect(l.bar!.w).toBe(MIN_BAR);
    expect(l.hit!.w).toBe(14);
    expect(l.hit!.x).toBe(300 - 4);
    expect(l.note).toMatchObject({ text: "2s", side: "after" });
  });

  it("marks where something ended without running", () => {
    const l = layoutRow(row({ queued: at(14, 6), end: at(14, 30), tone: "idle" }), NOW, view, W);
    expect(l.bar).toBeNull();
    expect(l.wait).toMatchObject({ x: 60, w: 240 });
    expect(l.dot).toBe(300);
    expect(l.note).toBeNull();
  });

  it("draws only the wait, up to the present, for something still queued", () => {
    const l = layoutRow(row({ queued: at(14, 6) }), at(14, 30), view, W);
    expect(l.wait).toMatchObject({ x: 60, w: 240 });
    expect(l.bar).toBeNull();
    expect(l.dot).toBeNull();
  });

  it("draws nothing for a row that is out of the window", () => {
    const l = layoutRow(row({ queued: at(12), start: at(12, 5), end: at(13) }), NOW, view, W);
    expect(l).toMatchObject({ wait: null, bar: null, dot: null, note: null, hit: null });
  });

  it("writes no note for a bar of no length", () => {
    expect(layoutRow(row({ start: at(14, 30), end: at(14, 30) }), NOW, view, W).note).toBeNull();
  });
});
