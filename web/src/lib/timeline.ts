// The arithmetic under the kit's Timeline: a window of time laid across a width, the ruler ticks
// that fit it without colliding, zooming and panning inside the whole, and where a row's line, bar
// and note land. No DOM and no React, so every rule here has a test.
import { duration } from "./format.ts";

export const SECOND = 1000;
export const MINUTE = 60 * SECOND;
export const HOUR = 60 * MINUTE;
export const DAY = 24 * HOUR;

/** A window of time, in milliseconds since the epoch. */
export interface TimeView {
  start: number;
  end: number;
}

/** What a bar's colour says: done, failed, needs a look, over without a result, or still going. */
export type TimelineTone = "ok" | "err" | "wait" | "idle" | "live";

/** One row: something that was asked for, may have waited, ran, and may have ended. */
export interface TimelineRow {
  key: string;
  name: string;
  href?: string;
  tone: TimelineTone;
  /** When it was asked for. The wait runs from here until it began. */
  queued?: number;
  /** When it began: the bar's left edge. Absent while it has not begun. */
  start?: number;
  /** When it ended. Absent while it is still going: its edge is then the present. */
  end?: number;
  /** Its state as a word, for the tooltip: "Running". */
  state: string;
  /** What it used, for the tooltip: "12.5 CU". */
  amount?: string;
  /** How the tooltip words the bar's length: "ran" for a job, "up" for a service. */
  verb?: string;
}

// ------------------------------------------------------------------------------------------ Rows

export interface RowSpans {
  /** Time spent waiting: the quiet line. */
  wait?: TimeView;
  /** Time spent running: the bar. */
  run?: TimeView;
  /** Still going, so its last edge is the present. */
  live: boolean;
}

/** A row's waiting and running time, with the present standing in for an end it does not have. */
export function spansOf(row: TimelineRow, now: number): RowSpans {
  const live = row.end === undefined;
  const last = row.end ?? now;
  const run = row.start !== undefined ? { start: row.start, end: Math.max(row.start, last) } : undefined;
  const waitEnd = row.start ?? last;
  const wait = row.queued !== undefined && waitEnd > row.queued ? { start: row.queued, end: waitEnd } : undefined;
  return { wait, run, live };
}

/** The first and last moment any row touches, or null when no row has a time. */
export function extentOf(rows: TimelineRow[], now: number): TimeView | null {
  let start = Infinity;
  let end = -Infinity;
  for (const row of rows) {
    const first = row.queued ?? row.start;
    if (first === undefined) {
      continue;
    }
    start = Math.min(start, first);
    end = Math.max(end, row.end ?? now, row.start ?? first);
  }
  return start <= end ? { start, end } : null;
}

/** The tooltip's facts after the name: the state, then how long it waited, how long it ran, what it used. */
export function factsOf(row: TimelineRow, now: number): string[] {
  const { wait, run } = spansOf(row, now);
  const out = [row.state];
  if (wait && wait.end - wait.start >= SECOND) {
    out.push(`waited ${duration((wait.end - wait.start) / 1000)}`);
  }
  if (run && run.end - run.start >= SECOND) {
    out.push(`${row.verb ?? "ran"} ${duration((run.end - run.start) / 1000)}`);
  }
  if (row.amount) {
    out.push(row.amount);
  }
  return out;
}

// ----------------------------------------------------------------------------------------- Scale

/** The plot is drawn at this width until it has been measured. */
export const NOMINAL_WIDTH = 720;
/** Room kept before the first moment and after the last, in pixels: the end's is the note beside a bar. */
const PAD_START = 12;
const PAD_END = 64;
/** A pipeline seconds old is not stretched across the whole plot: the window is at least this long. */
const MIN_FIT = 30 * SECOND;
/** Zooming in stops here, where the ruler counts single seconds. */
export const MIN_SPAN = 10 * SECOND;

export function xOf(t: number, view: TimeView, width: number): number {
  return ((t - view.start) / (view.end - view.start)) * width;
}

export function timeAt(x: number, view: TimeView, width: number): number {
  return view.start + (x / width) * (view.end - view.start);
}

/** The window that shows everything, with room at both ends. */
export function fitView(extent: TimeView, width: number): TimeView {
  const span = Math.max(extent.end - extent.start, MIN_FIT);
  const usable = Math.max(width - PAD_START - PAD_END, width / 2);
  const perPx = span / usable;
  const before = Math.min(PAD_START, (width - usable) / 2) * perPx;
  return { start: extent.start - before, end: extent.start - before + width * perPx };
}

/** A window moved back inside the whole, and no longer than it. */
export function clampView(view: TimeView, whole: TimeView): TimeView {
  const span = Math.min(view.end - view.start, whole.end - whole.start);
  const start = Math.min(Math.max(view.start, whole.start), whole.end - span);
  return { start, end: start + span };
}

/**
 * Zoom by `factor` (under 1 zooms in) keeping the moment `at` where it is on screen. Null means
 * the result is the whole again, and the caller goes back to fitting it.
 */
export function zoomView(view: TimeView, factor: number, at: number, whole: TimeView): TimeView | null {
  const span = view.end - view.start;
  const full = whole.end - whole.start;
  const next = Math.max(span * factor, Math.min(MIN_SPAN, full));
  if (next >= full * 0.999) {
    return null;
  }
  const start = at - ((at - view.start) / span) * next;
  return clampView({ start, end: start + next }, whole);
}

/** The window moved along by `by` milliseconds, stopping at the ends of the whole. */
export function panView(view: TimeView, by: number, whole: TimeView): TimeView {
  return clampView({ start: view.start + by, end: view.end + by }, whole);
}

// ----------------------------------------------------------------------------------------- Ticks

interface Every {
  /** Milliseconds within a local day, whole local days, or whole months. */
  unit: "ms" | "day" | "month";
  n: number;
}

export interface TickStep {
  /** The step's length. A month counts as 30 days here: this is only for choosing a step. */
  ms: number;
  every: Every;
  /** The unlabelled marks between two labels. */
  minor?: Every;
}

const ms = (n: number): Every => ({ unit: "ms", n });

/**
 * The steps a ruler can take, each with the smaller marks between its labels. They are the round
 * times of a clock and a calendar, and no step is much more than twice the one before it: where
 * one step's labels would touch, the next still puts a label on a plot as narrow as a phone's.
 */
export const TICK_STEPS: TickStep[] = [
  { ms: SECOND, every: ms(SECOND) },
  { ms: 2 * SECOND, every: ms(2 * SECOND), minor: ms(SECOND) },
  { ms: 5 * SECOND, every: ms(5 * SECOND), minor: ms(SECOND) },
  { ms: 10 * SECOND, every: ms(10 * SECOND), minor: ms(2 * SECOND) },
  { ms: 15 * SECOND, every: ms(15 * SECOND), minor: ms(5 * SECOND) },
  { ms: 30 * SECOND, every: ms(30 * SECOND), minor: ms(10 * SECOND) },
  { ms: MINUTE, every: ms(MINUTE), minor: ms(15 * SECOND) },
  { ms: 2 * MINUTE, every: ms(2 * MINUTE), minor: ms(30 * SECOND) },
  { ms: 5 * MINUTE, every: ms(5 * MINUTE), minor: ms(MINUTE) },
  { ms: 10 * MINUTE, every: ms(10 * MINUTE), minor: ms(2 * MINUTE) },
  { ms: 15 * MINUTE, every: ms(15 * MINUTE), minor: ms(5 * MINUTE) },
  { ms: 30 * MINUTE, every: ms(30 * MINUTE), minor: ms(10 * MINUTE) },
  { ms: HOUR, every: ms(HOUR), minor: ms(15 * MINUTE) },
  { ms: 2 * HOUR, every: ms(2 * HOUR), minor: ms(30 * MINUTE) },
  { ms: 3 * HOUR, every: ms(3 * HOUR), minor: ms(HOUR) },
  { ms: 6 * HOUR, every: ms(6 * HOUR), minor: ms(HOUR) },
  { ms: 12 * HOUR, every: ms(12 * HOUR), minor: ms(3 * HOUR) },
  { ms: DAY, every: { unit: "day", n: 1 }, minor: ms(6 * HOUR) },
  { ms: 2 * DAY, every: { unit: "day", n: 2 }, minor: ms(12 * HOUR) },
  { ms: 4 * DAY, every: { unit: "day", n: 4 }, minor: { unit: "day", n: 1 } },
  { ms: 7 * DAY, every: { unit: "day", n: 7 }, minor: { unit: "day", n: 1 } },
  { ms: 14 * DAY, every: { unit: "day", n: 14 }, minor: { unit: "day", n: 7 } },
  { ms: 30 * DAY, every: { unit: "month", n: 1 } },
  { ms: 60 * DAY, every: { unit: "month", n: 2 }, minor: { unit: "month", n: 1 } },
  { ms: 90 * DAY, every: { unit: "month", n: 3 }, minor: { unit: "month", n: 1 } },
  { ms: 180 * DAY, every: { unit: "month", n: 6 }, minor: { unit: "month", n: 1 } },
  { ms: 365 * DAY, every: { unit: "month", n: 12 }, minor: { unit: "month", n: 3 } },
];

/** The room one label and the gap after it take: a tenth of the plot, between these. */
const LABEL_GAP_MIN = 48;
const LABEL_GAP_MAX = 96;
/** The least clear space between the end of one label and the next tick. */
const LABEL_CLEAR = 10;
/** A ruler label starts this far right of its tick. */
export const LABEL_INSET = 6;
const LABEL_PX = 11;

/** The step before one on the ladder, or null at its foot and past its top. */
function prevStep(step: TickStep): TickStep | null {
  const i = TICK_STEPS.findIndex((s) => s.ms === step.ms);
  return i > 0 ? TICK_STEPS[i - 1] : null;
}

/** The step after one, up the ladder and then in doubling years. */
function nextStep(step: TickStep): TickStep {
  const i = TICK_STEPS.findIndex((s) => s.ms === step.ms);
  if (i >= 0 && i < TICK_STEPS.length - 1) {
    return TICK_STEPS[i + 1];
  }
  const years = Math.max(2, Math.round((step.ms * 2) / (365 * DAY)));
  return { ms: years * 365 * DAY, every: { unit: "month", n: 12 * years }, minor: { unit: "month", n: 12 } };
}

/**
 * The smallest step that leaves each label its room across `width` pixels of `span` milliseconds.
 * `ticksOf` starts here and steps up while any two of the labels it writes would still touch.
 */
export function tickStep(span: number, width: number): TickStep {
  const gap = Math.min(LABEL_GAP_MAX, Math.max(LABEL_GAP_MIN, width / 10));
  let step = TICK_STEPS[0];
  while ((step.ms / span) * width < gap) {
    step = nextStep(step);
  }
  return step;
}

const midnight = (t: number) => {
  const d = new Date(t);
  return new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
};
const nextDay = (t: number) => {
  const d = new Date(t);
  return new Date(d.getFullYear(), d.getMonth(), d.getDate() + 1).getTime();
};
/** Days since a Monday long ago, counted on the local calendar. */
const dayNumber = (t: number) => Math.floor((t - new Date(t).getTimezoneOffset() * MINUTE) / DAY) + 3;

/**
 * Every moment in the window that a step lands on, by the local clock: steps inside a day count
 * from its midnight, so an hourly tick is on the hour in any zone and starts over after a
 * daylight-saving change.
 */
export function instants(every: Every, from: number, to: number): number[] {
  const out: number[] = [];
  if (!(to >= from) || every.n <= 0) {
    return out;
  }
  if (every.unit === "month") {
    const d = new Date(from);
    let y = d.getFullYear();
    let m = d.getMonth();
    for (;;) {
      const t = new Date(y, m, 1).getTime();
      if (t > to) {
        break;
      }
      if (t >= from && (y * 12 + m) % every.n === 0) {
        out.push(t);
      }
      m += 1;
      if (m === 12) {
        m = 0;
        y += 1;
      }
    }
    return out;
  }
  for (let day = midnight(from); day <= to; day = nextDay(day)) {
    if (every.unit === "day") {
      if (day >= from && dayNumber(day) % every.n === 0) {
        out.push(day);
      }
      continue;
    }
    const next = nextDay(day);
    for (let t = day + Math.max(0, Math.ceil((from - day) / every.n)) * every.n; t < next && t <= to; t += every.n) {
      out.push(t);
    }
  }
  return out;
}

export interface Tick {
  t: number;
  x: number;
  /** The clock time, or the date when the step is a day or more. Empty when it would not fit. */
  label: string;
  /** The date, on the first label of a day the window runs into: said once, where it changes. */
  date?: string;
}

export interface Ticks {
  step: TickStep;
  major: Tick[];
  /** Where the unlabelled marks sit, in pixels. */
  minor: number[];
  /**
   * The day the window opens on, for the ruler's corner: "Dec 20". Empty when that is today, and
   * when the labels are dates themselves.
   */
  day: string;
}

const two = (n: number) => String(n).padStart(2, "0");
const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const clockOf = (d: Date, seconds: boolean) => `${two(d.getHours())}:${two(d.getMinutes())}${seconds ? `:${two(d.getSeconds())}` : ""}`;
const dayOf = (d: Date) => `${MONTHS[d.getMonth()]} ${d.getDate()}`;
const dayKey = (d: Date) => `${d.getFullYear()}-${d.getMonth()}-${d.getDate()}`;

/**
 * A width for ruler and note text in Geist, from its measured advances: tabular digits, a narrow
 * colon and space, a wide m. It runs within a pixel or two of the browser, on the wide side.
 */
export function textWidth(text: string, px: number): number {
  let em = 0;
  for (const ch of text) {
    em += ch >= "0" && ch <= "9" ? 0.6 : ch === " " ? 0.25 : ch === ":" ? 0.3 : ch === "," || ch === "." ? 0.26 : "mwMW".includes(ch) ? 0.88 : ch >= "A" && ch <= "Z" ? 0.68 : 0.59;
  }
  return em * px;
}

const labelOf = (tick: Tick) => (tick.date && tick.label ? `${tick.date} ${tick.label}` : tick.date || tick.label);

/** The labelled ticks one step makes in a window, each with its text. */
function majorTicks(step: TickStep, view: TimeView, width: number, now: number): Tick[] {
  const seconds = step.ms < MINUTE;
  // The corner has said which day the window opens on; a label says the date when it changes.
  let day = dayKey(new Date(view.start));
  let year = new Date(now).getFullYear();
  const major: Tick[] = [];
  for (const t of instants(step.every, view.start, view.end)) {
    const d = new Date(t);
    const tick: Tick = { t, x: xOf(t, view, width), label: "" };
    if (step.every.unit === "month") {
      // Months and years: the year is said where it changes.
      const y = d.getFullYear();
      tick.label = step.every.n % 12 === 0 ? String(y) : y === year ? MONTHS[d.getMonth()] : `${MONTHS[d.getMonth()]} ${y}`;
      year = y;
    } else if (step.every.unit === "day") {
      const y = d.getFullYear();
      tick.label = y === year ? dayOf(d) : `${dayOf(d)}, ${y}`;
      year = y;
    } else {
      const key = dayKey(d);
      const atMidnight = d.getHours() === 0 && d.getMinutes() === 0 && d.getSeconds() === 0;
      if (key !== day) {
        tick.date = dayOf(d);
        day = key;
      }
      // Midnight is the date alone: "Dec 21", not "Dec 21 00:00".
      tick.label = tick.date && atMidnight ? "" : clockOf(d, seconds);
    }
    major.push(tick);
  }
  return major;
}

/**
 * The ruler for a window: labelled ticks spaced so no label reaches the next, and the marks
 * between. Labels are local clock time. The date is said once where it changes, on the tick that
 * begins a day; the day the window opens on is `day`, for the ruler's corner, unless it is today.
 */
export function ticksOf(view: TimeView, width: number, now: number): Ticks {
  const span = view.end - view.start;
  let step = tickStep(span, width);
  let major = majorTicks(step, view, width, now);
  const touching = (ticks: Tick[]) => ticks.some((t, i) => i + 1 < ticks.length && t.x + LABEL_INSET + textWidth(labelOf(t), LABEL_PX) + LABEL_CLEAR > ticks[i + 1].x);
  while (touching(major)) {
    step = nextStep(step);
    major = majorTicks(step, view, width, now);
  }
  // A scale is read off two labels or more. Where this step would put fewer than three across,
  // the finer one is taken instead when its labels still clear each other, tighter than they
  // would otherwise sit.
  const finer = (step.ms / span) * width > width / 3 ? prevStep(step) : null;
  if (finer) {
    const dense = majorTicks(finer, view, width, now);
    if (!touching(dense)) {
      step = finer;
      major = dense;
    }
  }
  for (const tick of major) {
    // A label that would run past the plot's edge is left out; its tick stays.
    if (tick.x + LABEL_INSET + textWidth(labelOf(tick), LABEL_PX) > width) {
      tick.label = "";
      tick.date = undefined;
    }
  }
  const labelled = new Set(major.map((m) => m.t));
  const minor = step.minor
    ? instants(step.minor, view.start, view.end)
        .filter((t) => !labelled.has(t))
        .map((t) => xOf(t, view, width))
    : [];
  const first = new Date(view.start);
  const today = new Date(now);
  const day = step.every.unit !== "ms" || dayKey(first) === dayKey(today) ? "" : first.getFullYear() === today.getFullYear() ? dayOf(first) : `${dayOf(first)}, ${first.getFullYear()}`;
  return { step, major, minor, day };
}

// ---------------------------------------------------------------------------------------- Layout

/** A span on the plot, in pixels from its left edge. */
export interface Box {
  x: number;
  w: number;
  /** It began before the window, or ends after it. */
  cutStart: boolean;
  cutEnd: boolean;
}

/** A bar this short is still drawn this wide, so it can be seen and hovered. */
export const MIN_BAR = 6;
/** The pointer's target is never narrower than this. */
const MIN_HIT = 14;
/** A cut bar runs this far past the edge, so its round end is out of sight and the cut is square. */
const BLEED = 24;
const NOTE_PX = 11.5;
const NOTE_GAP = 7;
const NOTE_PAD = 8;
/** The clear space a note keeps on either side of itself: the patch it stands on. */
const NOTE_CLEAR = 3;

/** Where a span lands on the plot, clipped to it, or null when none of it is in the window. */
export function boxOf(span: TimeView, view: TimeView, width: number, min = 0): Box | null {
  const a = xOf(span.start, view, width);
  const b = Math.max(xOf(span.end, view, width), a + min);
  if (b <= 0 || a >= width) {
    return null;
  }
  const x = Math.max(a, -BLEED);
  return { x, w: Math.min(b, width + BLEED) - x, cutStart: a < 0, cutEnd: b > width };
}

export interface RowLayout {
  /** The quiet line of the wait. */
  wait: Box | null;
  /** The bar. */
  bar: Box | null;
  /** The end of something that ended without running: a dot at this x. */
  dot: number | null;
  /** The bar's right end is the present. */
  edge: boolean;
  /** How long it ran, beside the bar where there is room: after it, inside its end, or before it. */
  note: { text: string; x: number; side: "after" | "inside" | "before" } | null;
  /** Everything drawn for the row, for the pointer. Null when it is all out of the window. */
  hit: { x: number; w: number } | null;
}

/**
 * One row's geometry in a window `width` pixels wide. `present` is where the line of the present
 * is drawn, when it is: a note keeps clear of it.
 */
export function layoutRow(row: TimelineRow, now: number, view: TimeView, width: number, present: number | null = null): RowLayout {
  const { wait, run, live } = spansOf(row, now);
  const bar = run ? boxOf(run, view, width, MIN_BAR) : null;
  const line = wait ? boxOf(wait, view, width) : null;
  const waitBox = line && line.w >= 2 ? line : null;
  const dotX = !run && !live && row.end !== undefined ? xOf(row.end, view, width) : null;
  const dot = dotX !== null && dotX >= 0 && dotX <= width ? dotX : null;

  let note: RowLayout["note"] = null;
  if (run && bar && run.end - run.start >= SECOND) {
    const text = duration((run.end - run.start) / 1000);
    const w = textWidth(text, NOTE_PX);
    const left = Math.max(0, bar.x);
    const right = Math.min(width, bar.x + bar.w);
    const first = waitBox ? Math.min(waitBox.x, bar.x) : bar.x;
    if (!bar.cutEnd && right + NOTE_GAP + w <= width) {
      let x = right + NOTE_GAP;
      // Something that ended a moment ago: its note would sit across the line of the present, so
      // it goes just past the line instead, in step with the notes of what is still going.
      const across = present !== null && x - NOTE_CLEAR <= present + 1 && x + w + NOTE_CLEAR >= present;
      if (across && present + NOTE_GAP + w <= width) {
        x = present + NOTE_GAP;
      }
      note = { text, x, side: "after" };
    } else if (right - left >= w + 2 * NOTE_PAD) {
      note = { text, x: right - NOTE_PAD - w, side: "inside" };
    } else if (first - NOTE_GAP - w >= 0) {
      note = { text, x: first - NOTE_GAP - w, side: "before" };
    }
  }

  const xs: number[] = [];
  for (const b of [waitBox, bar]) {
    if (b) {
      xs.push(Math.max(0, b.x), Math.min(width, b.x + b.w));
    }
  }
  if (dot !== null) {
    xs.push(dot - 4, dot + 4);
  }
  let hit: RowLayout["hit"] = null;
  if (xs.length) {
    const from = Math.min(...xs);
    const w = Math.max(...xs) - from;
    // A sliver is widened about its middle, so the pointer can find it.
    hit = w >= MIN_HIT ? { x: from, w } : { x: from - (MIN_HIT - w) / 2, w: MIN_HIT };
  }
  return { wait: waitBox, bar, dot, edge: live && !!bar && !bar.cutEnd, note, hit };
}
