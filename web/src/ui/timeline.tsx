// A timeline of things that ran: one row each, a quiet line while it waited and a bar while it
// ran, under a ruler of clock time. It opens showing everything; the buttons, ctrl or cmd with the
// wheel, and a pinch zoom it, and a drag or a sideways scroll moves it. A plain vertical scroll is
// left to the page. The arithmetic is in lib/timeline.ts.
import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type KeyboardEvent, type PointerEvent as ReactPointerEvent } from "react";
import {
  LABEL_INSET,
  MIN_SPAN,
  NOMINAL_WIDTH,
  clampView,
  extentOf,
  factsOf,
  fitView,
  layoutRow,
  panView,
  ticksOf,
  timeAt,
  xOf,
  zoomView,
  type Tick,
  type TimeView,
  type TimelineRow,
} from "../lib/timeline.ts";
import { linkClick } from "../router.ts";
import { Icon } from "./icons/Icon.tsx";
import { Tooltip } from "./overlay.tsx";
import { Bone, Card, Section } from "./page.tsx";
import { useNow } from "./RelativeTime.tsx";
import "./timeline.css";

export type { TimelineRow, TimelineTone } from "../lib/timeline.ts";

/** Past this many rows the ruler is repeated under the last one, where the top one has scrolled away. */
const SECOND_RULER = 12;
/** A press that travels less than this is a click, not a drag. */
const DRAG_START = 4;

const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));

function useWidth<T extends HTMLElement>(): [React.RefObject<T | null>, number] {
  const ref = useRef<T>(null);
  const [w, setW] = useState(0);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) {
      return;
    }
    setW(el.clientWidth);
    const ro = new ResizeObserver(() => setW(el.clientWidth));
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  return [ref, w];
}

function Ruler({ major, minor, day, foot }: { major: Tick[]; minor: number[]; day: string; foot?: boolean }) {
  return (
    <div className={`tl-ruler ${foot ? "is-foot" : ""}`} aria-hidden="true">
      {/* The day the ruler opens on, when it is not today; a tick says the date where it changes. */}
      <span className="tl-corner">{day}</span>
      <div className="tl-scale">
        {minor.map((x) => (
          <span key={x} className="tl-tick is-minor" style={{ left: x }} />
        ))}
        {major.map((t) => (
          <span key={t.t} className="tl-tick" style={{ left: t.x }}>
            {t.date || t.label ? (
              <span className="tl-tick-label" style={{ left: LABEL_INSET }}>
                {t.date ? <span className="tl-tick-date">{t.date}</span> : null}
                {t.date && t.label ? " " : null}
                {t.label}
              </span>
            ) : null}
          </span>
        ))}
      </div>
    </div>
  );
}

function RowView({ row, now, view, width, present }: { row: TimelineRow; now: number; view: TimeView; width: number; present: number | null }) {
  const id = useId();
  const facts = factsOf(row, now);
  const tip = (
    <span className="tl-tip">
      <span className="tl-tip-name">{row.name}</span>
      <span className="tl-tip-facts">{facts.join(" · ")}</span>
    </span>
  );
  const { wait, bar, dot, edge, note, hit } = layoutRow(row, now, view, width, present);
  const marks = hit ? (
    <>
      {wait ? <span className={`tl-wait ${wait.cutStart ? "is-cut" : ""}`} style={{ left: wait.x - hit.x, width: wait.w }} /> : null}
      {bar ? <span className={`tl-bar is-${row.tone} ${edge ? "is-edge" : ""}`} style={{ left: bar.x - hit.x, width: bar.w }} /> : null}
      {dot !== null ? <span className="tl-dot" style={{ left: dot - hit.x }} /> : null}
    </>
  ) : null;
  const href = row.href;
  return (
    <li className="tl-row">
      <div className="tl-label">
        <Tooltip label={tip}>
          {href ? (
            <a className="tl-name" href={href} aria-describedby={id} onClick={(e) => linkClick(e, href)}>
              {row.name}
            </a>
          ) : (
            <span className="tl-name" aria-describedby={id}>
              {row.name}
            </span>
          )}
        </Tooltip>
        <span id={id} className="sr-only">
          {facts.join(", ")}
        </span>
      </div>
      <div className="tl-track">
        {hit ? (
          <div className="tl-hit" style={{ left: hit.x, width: hit.w }}>
            <Tooltip label={tip}>
              {href ? (
                // The name beside it is the row's one stop for the keyboard and for a screen reader.
                <a className="tl-marks" href={href} tabIndex={-1} aria-hidden="true" draggable={false} onClick={(e) => linkClick(e, href)}>
                  {marks}
                </a>
              ) : (
                <span className="tl-marks">{marks}</span>
              )}
            </Tooltip>
          </div>
        ) : null}
        {note ? (
          <span className={`tl-note is-${note.side} ${note.side === "inside" ? `on-${row.tone}` : ""}`} style={{ left: note.x }} aria-hidden="true">
            {note.text}
          </span>
        ) : null}
      </div>
    </li>
  );
}

export interface TimelineProps {
  /** The section's heading. */
  title?: string;
  /** What the picture is of, for a screen reader: "Jobs and services over time". */
  label: string;
  rows: TimelineRow[];
}

export function Timeline({ title = "Timeline", label, rows }: TimelineProps) {
  const live = rows.some((r) => r.end === undefined && (r.start !== undefined || r.queued !== undefined));
  // Once a second while anything is still going, so its edge keeps up with the clock.
  const now = useNow(live);
  const [plot, measured] = useWidth<HTMLDivElement>();
  const width = measured || NOMINAL_WIDTH;
  const [zoom, setZoom] = useState<TimeView | null>(null);
  const [dragging, setDragging] = useState(false);

  const extent = useMemo(() => extentOf(rows, now), [rows, now]);
  const whole = useMemo(() => (extent ? fitView(extent, width) : null), [extent, width]);
  const view = whole ? (zoom ? clampView(zoom, whole) : whole) : null;
  const zoomed = !!zoom && !!whole;

  // The handlers below outlive a render; they read the newest window from here.
  const latest = useRef({ whole, width });
  latest.current = { whole, width };

  /** Applies a change to the window as it is now. Null means "show everything". */
  const change = (fn: (view: TimeView, whole: TimeView) => TimeView | null) => {
    setZoom((z) => {
      const w = latest.current.whole;
      return w ? fn(z ? clampView(z, w) : w, w) : z;
    });
  };
  const zoomAround = (factor: number, x: number) => change((v, w) => zoomView(v, factor, timeAt(x, v, latest.current.width), w));
  const zoomStep = (factor: number) => zoomAround(factor, latest.current.width / 2);
  const panPixels = (dx: number) =>
    change((v, w) => {
      if (v.end - v.start >= (w.end - w.start) * 0.999) {
        return null;
      }
      return panView(v, (dx / latest.current.width) * (v.end - v.start), w);
    });

  const grid = useRef<HTMLDivElement>(null);
  const isZoomed = useRef(zoomed);
  isZoomed.current = zoomed;

  // The wheel: ctrl or cmd (which is also what a trackpad pinch sends) zooms about the pointer, a
  // sideways scroll pans, and a plain vertical scroll is the page's. Registered by hand because
  // React's wheel listener is passive and could not keep the browser from zooming the page.
  useEffect(() => {
    const el = grid.current;
    if (!el) {
      return;
    }
    const onWheel = (e: WheelEvent) => {
      const rect = plot.current?.getBoundingClientRect();
      if (!rect || !rect.width) {
        return;
      }
      const unit = e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? rect.width : 1;
      if (e.ctrlKey || e.metaKey) {
        e.preventDefault();
        zoomAround(Math.exp(clamp(e.deltaY * unit, -40, 40) * 0.0125), clamp(e.clientX - rect.left, 0, rect.width));
        return;
      }
      // Shift turns a mouse wheel sideways; some browsers leave that to us.
      const sideways = e.shiftKey && !e.deltaX;
      const dx = (sideways ? e.deltaY : e.deltaX) * unit;
      const dy = sideways ? 0 : e.deltaY * unit;
      if (!isZoomed.current || Math.abs(dx) <= Math.abs(dy)) {
        return;
      }
      e.preventDefault();
      panPixels(dx);
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
    // The handlers read refs, so one registration serves every render.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // A drag pans; two fingers pinch. The listeners sit on the window for the length of the gesture,
  // so a link under the pointer still gets its click when nothing moved.
  const gesture = useRef<{ points: Map<number, { x: number; y: number }>; from: number; moved: boolean; stop: () => void } | null>(null);
  const swallowClick = useRef(false);
  useEffect(() => () => gesture.current?.stop(), []);

  const onPointerDown = (e: ReactPointerEvent) => {
    if (e.pointerType === "mouse" && e.button !== 0) {
      return;
    }
    const rect = plot.current?.getBoundingClientRect();
    if (!rect || e.clientX < rect.left || e.clientX > rect.right) {
      return;
    }
    let g = gesture.current;
    if (!g) {
      const points = new Map<number, { x: number; y: number }>();
      const move = (ev: PointerEvent) => {
        const cur = gesture.current;
        const p = points.get(ev.pointerId);
        const box = plot.current?.getBoundingClientRect();
        if (!cur || !p || !box) {
          return;
        }
        if (points.size === 1) {
          if (!cur.moved && Math.abs(ev.clientX - cur.from) < DRAG_START) {
            return;
          }
          if (!cur.moved) {
            cur.moved = true;
            setDragging(true);
          }
          panPixels(p.x - ev.clientX);
          points.set(ev.pointerId, { x: ev.clientX, y: ev.clientY });
          return;
        }
        // Two fingers: the distance between them is the zoom, about the point midway.
        const other = [...points.entries()].find(([k]) => k !== ev.pointerId)?.[1];
        if (!other) {
          return;
        }
        const before = Math.hypot(p.x - other.x, p.y - other.y);
        const after = Math.hypot(ev.clientX - other.x, ev.clientY - other.y);
        points.set(ev.pointerId, { x: ev.clientX, y: ev.clientY });
        if (before > 0 && after > 0) {
          cur.moved = true;
          zoomAround(before / after, clamp((ev.clientX + other.x) / 2 - box.left, 0, box.width));
        }
      };
      const up = (ev: PointerEvent) => {
        points.delete(ev.pointerId);
        if (!points.size) {
          gesture.current?.stop();
        }
      };
      const stop = () => {
        window.removeEventListener("pointermove", move);
        window.removeEventListener("pointerup", up);
        window.removeEventListener("pointercancel", up);
        // The click that ends a drag is not a click on what it ended over.
        swallowClick.current = !!gesture.current?.moved;
        window.setTimeout(() => (swallowClick.current = false), 0);
        gesture.current = null;
        setDragging(false);
      };
      window.addEventListener("pointermove", move);
      window.addEventListener("pointerup", up);
      window.addEventListener("pointercancel", up);
      g = gesture.current = { points, from: e.clientX, moved: false, stop };
    }
    g.points.set(e.pointerId, { x: e.clientX, y: e.clientY });
  };

  // From a focused row: plus and minus zoom, 0 fits, and the arrows move a zoomed window.
  const onKeyDown = (e: KeyboardEvent) => {
    if (e.metaKey || e.ctrlKey || e.altKey) {
      return;
    }
    if (e.key === "+" || e.key === "=") {
      zoomStep(0.5);
    } else if (e.key === "-" || e.key === "_") {
      zoomStep(2);
    } else if (e.key === "0") {
      setZoom(null);
    } else if (zoomed && (e.key === "ArrowLeft" || e.key === "ArrowRight")) {
      panPixels((e.key === "ArrowLeft" ? -1 : 1) * (latest.current.width / 5));
    } else {
      return;
    }
    e.preventDefault();
  };

  const canZoomIn = !!view && !!whole && view.end - view.start > Math.min(MIN_SPAN, whole.end - whole.start) * 1.001;
  // One pill in three parts, a hairline between them.
  const controls = (
    <div className="tl-zoom" role="group" aria-label="Zoom">
      <Tooltip label="Zoom out">
        <button type="button" className="tl-zoom-part is-first" aria-label="Zoom out" disabled={!zoomed} onClick={() => zoomStep(2)}>
          <Icon name="minus" size={12} />
        </button>
      </Tooltip>
      <Tooltip label="Zoom in">
        <button type="button" className="tl-zoom-part" aria-label="Zoom in" disabled={!canZoomIn} onClick={() => zoomStep(0.5)}>
          <Icon name="plus" size={12} />
        </button>
      </Tooltip>
      <button type="button" className="tl-zoom-part is-last" disabled={!zoomed} onClick={() => setZoom(null)}>
        Fit
      </button>
    </div>
  );

  const ticks = view ? ticksOf(view, width, now) : null;
  // The line of the present, drawn while anything is still going and the window holds it.
  const edge = view && live ? xOf(now, view, width) : null;
  const present = edge !== null && edge >= 0 && edge <= width ? edge : null;
  const foot = rows.length > SECOND_RULER;
  return (
    <Section title={title} action={view ? controls : undefined}>
      <Card>
        <figure className="tl" aria-label={label} onKeyDown={onKeyDown}>
          <div
            ref={grid}
            className={`tl-grid ${zoomed ? "is-zoomed" : ""} ${dragging ? "is-dragging" : ""}`}
            onPointerDown={onPointerDown}
            onClickCapture={(e) => {
              if (swallowClick.current) {
                swallowClick.current = false;
                e.preventDefault();
                e.stopPropagation();
              }
            }}
          >
            <div ref={plot} className="tl-plot" aria-hidden="true">
              {ticks?.major.map((t) => (
                <span key={t.t} className="tl-gridline" style={{ left: t.x }} />
              ))}
              {present !== null ? <span className="tl-now" style={{ left: present }} /> : null}
            </div>
            {ticks ? <Ruler major={ticks.major} minor={ticks.minor} day={ticks.day} /> : null}
            <ol className="tl-rows">{view ? rows.map((r) => <RowView key={r.key} row={r} now={now} view={view} width={width} present={present} />) : null}</ol>
            {ticks && foot ? <Ruler major={ticks.major} minor={ticks.minor} day={ticks.day} foot /> : null}
          </div>
        </figure>
      </Card>
    </Section>
  );
}

/** The timeline's shape while its page loads: the heading, a ruler and a few rows with bars. */
export function TimelineSkeleton({ title = "Timeline", rows = 4 }: { title?: string; rows?: number }) {
  return (
    <Section title={title}>
      <Card>
        <div className="tl" aria-busy="true" aria-label="Loading">
          <div className="tl-grid">
            <div className="tl-ruler">
              <span className="tl-corner" />
              <div className="tl-scale is-bones">
                {[0, 1, 2, 3].map((i) => (
                  <Bone key={i} w={34} h={9} />
                ))}
              </div>
            </div>
            <div className="tl-rows">
              {Array.from({ length: rows }, (_, i) => (
                <div key={i} className="tl-row">
                  <div className="tl-label">
                    <Bone w={48 + ((i * 23) % 40)} h={11} />
                  </div>
                  <div className="tl-track">
                    <Bone round h={16} w={`${[62, 18, 44, 30][i % 4]}%`} style={{ "--tl-at": `${[2, 4, 24, 40][i % 4]}%` } as CSSProperties} />
                  </div>
                </div>
              ))}
            </div>
          </div>
        </div>
      </Card>
    </Section>
  );
}
