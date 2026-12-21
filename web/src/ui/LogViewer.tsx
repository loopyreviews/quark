// The log viewer: a night pane that draws only the lines in view (a job can print millions), keeps
// to the tail while you are at the bottom, offers a jump back when you scroll away, searches with
// Enter and Shift+Enter (n and N once the log has focus), draws ANSI colours, and copies or
// downloads the plain text.
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { parseAnsi, type AnsiSpan } from "./ansi.ts";
import { copyText } from "./controls.tsx";
import { Icon } from "./icons/Icon.tsx";
import { Tooltip } from "./overlay.tsx";

export const LOG_ROW = 20;
const OVERSCAN = 12;
const MAX_MATCHES = 10_000;

/** The rows to draw for a scroll position: everything in view plus a margin either side. */
export function visibleRange(scrollTop: number, viewport: number, count: number, row = LOG_ROW, overscan = OVERSCAN): [number, number] {
  const first = Math.max(0, Math.floor(scrollTop / row) - overscan);
  const last = Math.min(count, Math.ceil((scrollTop + viewport) / row) + overscan);
  return [first, Math.max(first, last)];
}

interface Parsed {
  raw: string;
  /** A prefix the server added: the time with `timestamps=true`, the worker with several workers. */
  prefix: string;
  spans: AnsiSpan[];
  text: string;
  /** Written by Quark (`[quark] …`), not by the workload: drawn in the soft ink. */
  quark: boolean;
}

const TIME = /^(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?(?:Z|[+-]\d\d:\d\d))\s/;
// A job's worker (`[w1]`) or a service's replica (`[r0]`).
const WORKER = /^(\[[wr]\d+\])\s/;
// A line Quark wrote into the stream (waiting for the container, a new attempt), not the workload.
const QUARK_LINE = /^\[quark\]\s/;

/**
 * Splits the server's prefixes off a line. The server writes the worker first and the time after
 * it (`[w1] 2026-12-20T09:00:00Z text`); the time is shown first either way, so a column of
 * lines reads the same with one worker or several. Exported for tests.
 */
export function splitPrefix(raw: string): { prefix: string; rest: string } {
  let rest = raw;
  let time = "";
  let worker = "";
  for (let i = 0; i < 2; i++) {
    const w = worker ? null : WORKER.exec(rest);
    if (w) {
      worker = w[1];
      rest = rest.slice(w[0].length);
      continue;
    }
    const t = time ? null : TIME.exec(rest);
    if (!t) {
      break;
    }
    const d = new Date(t[1]);
    time = Number.isNaN(d.getTime()) ? t[1] : d.toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit", second: "2-digit", hour12: false });
    rest = rest.slice(t[0].length);
  }
  return { prefix: [time, worker].filter(Boolean).join(" "), rest };
}

/**
 * Parses lines incrementally: logs only grow at the end, so a new array that shares the old one's
 * lines reuses their parse and carries the ANSI state on from the last of them.
 */
function useParsed(lines: string[]): Parsed[] {
  const cache = useRef<{ parsed: Parsed[]; state: ReturnType<typeof parseAnsi>["state"] }>({ parsed: [], state: {} });
  return useMemo(() => {
    const c = cache.current;
    const n = c.parsed.length;
    const appended = n > 0 && lines.length >= n && lines[n - 1] === c.parsed[n - 1].raw && lines[0] === c.parsed[0].raw;
    if (!appended) {
      c.parsed = [];
      c.state = {};
    }
    const out = appended ? c.parsed.slice() : [];
    let state = appended ? c.state : {};
    for (let i = out.length; i < lines.length; i++) {
      const { prefix, rest } = splitPrefix(lines[i]);
      const r = parseAnsi(rest, state);
      state = r.state;
      out.push({ raw: lines[i], prefix, spans: r.spans, text: r.spans.map((s) => s.text).join(""), quark: QUARK_LINE.test(rest) });
    }
    c.parsed = out;
    c.state = state;
    return out;
  }, [lines]);
}

export interface Match {
  line: number;
  start: number;
  end: number;
}

/** Every case-insensitive occurrence of `query`, in order, up to a cap. Exported for tests. */
export function findMatches(texts: string[], query: string, cap = MAX_MATCHES): Match[] {
  const q = query.toLowerCase();
  const out: Match[] = [];
  if (!q) {
    return out;
  }
  for (let line = 0; line < texts.length && out.length < cap; line++) {
    const t = texts[line].toLowerCase();
    for (let at = t.indexOf(q); at !== -1 && out.length < cap; at = t.indexOf(q, at + q.length)) {
      out.push({ line, start: at, end: at + q.length });
    }
  }
  return out;
}

function spanStyle(s: AnsiSpan): CSSProperties | undefined {
  if (!s.fg && !s.bg) {
    return undefined;
  }
  return { color: s.fg, background: s.bg };
}

function spanClass(s: AnsiSpan): string | undefined {
  const c = [s.bold && "ansi-bold", s.dim && "ansi-dim", s.italic && "ansi-italic", s.underline && "ansi-underline"].filter(Boolean).join(" ");
  return c || undefined;
}

/** Draws a line's spans with the search hits marked; `current` is the hit the search is on. */
function LineText({ spans, hits, current }: { spans: AnsiSpan[]; hits: Match[]; current: Match | null }) {
  if (!hits.length) {
    return (
      <>
        {spans.map((s, i) => (
          <span key={i} className={spanClass(s)} style={spanStyle(s)}>
            {s.text}
          </span>
        ))}
      </>
    );
  }
  const out: ReactNode[] = [];
  let pos = 0;
  let k = 0;
  for (const s of spans) {
    const from = pos;
    const to = pos + s.text.length;
    let cut = from;
    for (const h of hits) {
      if (h.end <= from || h.start >= to) {
        continue;
      }
      const a = Math.max(h.start, from);
      const b = Math.min(h.end, to);
      if (a > cut) {
        out.push(
          <span key={k++} className={spanClass(s)} style={spanStyle(s)}>
            {s.text.slice(cut - from, a - from)}
          </span>,
        );
      }
      out.push(
        <mark key={k++} className={`log-mark ${current && h.start === current.start && h.line === current.line ? "is-current" : ""}`}>
          {s.text.slice(a - from, b - from)}
        </mark>,
      );
      cut = b;
    }
    if (cut < to) {
      out.push(
        <span key={k++} className={spanClass(s)} style={spanStyle(s)}>
          {s.text.slice(cut - from)}
        </span>,
      );
    }
    pos = to;
  }
  return <>{out}</>;
}

export interface LogViewerProps {
  lines: string[];
  /** Read out as the region's name, and used for the download's file name. */
  name: string;
  /** What the stream is doing, at the bar's right ("Following", "Ended"). */
  status?: ReactNode;
  /** Controls of the caller's own (attempt or worker pickers), in the bar. */
  controls?: ReactNode;
  height?: number;
  /** Shown when there are no lines. */
  empty?: string;
}

export function LogViewer({ lines, name, status, controls, height = 460, empty = "Nothing has been written yet." }: LogViewerProps) {
  const parsed = useParsed(lines);
  const scroller = useRef<HTMLDivElement>(null);
  const search = useRef<HTMLInputElement>(null);
  const [scrollTop, setScrollTop] = useState(0);
  const [viewport, setViewport] = useState(height);
  const [stick, setStick] = useState(true);
  const [unseen, setUnseen] = useState(0);
  const [query, setQuery] = useState("");
  const [index, setIndex] = useState(0);
  const [copied, setCopied] = useState(false);
  const seen = useRef(lines.length);

  const texts = useMemo(() => parsed.map((p) => p.text), [parsed]);
  const matches = useMemo(() => findMatches(texts, query), [texts, query]);
  const current = matches.length ? matches[Math.min(index, matches.length - 1)] : null;
  const hasPrefix = parsed.some((p) => p.prefix);
  const prefixWidth = hasPrefix ? Math.max(...parsed.slice(0, 200).map((p) => p.prefix.length)) : 0;

  useLayoutEffect(() => {
    const el = scroller.current;
    if (!el) {
      return;
    }
    setViewport(el.clientHeight);
    const ro = new ResizeObserver(() => setViewport(el.clientHeight));
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  // Keep to the tail while stuck to it; otherwise count what arrived below.
  useLayoutEffect(() => {
    const el = scroller.current;
    const grew = lines.length - seen.current;
    seen.current = lines.length;
    if (!el) {
      return;
    }
    if (stick) {
      el.scrollTop = el.scrollHeight;
      setUnseen(0);
    } else if (grew > 0) {
      setUnseen((u) => u + grew);
    } else if (grew < 0) {
      setUnseen(0);
    }
  }, [lines.length, stick]);

  const onScroll = () => {
    const el = scroller.current;
    if (!el) {
      return;
    }
    setScrollTop(el.scrollTop);
    const atBottom = el.scrollHeight - el.scrollTop - el.clientHeight < LOG_ROW;
    setStick(atBottom);
    if (atBottom) {
      setUnseen(0);
    }
  };

  const toEnd = () => {
    const el = scroller.current;
    if (el) {
      el.scrollTop = el.scrollHeight;
    }
    setStick(true);
    setUnseen(0);
  };

  const go = useCallback(
    (d: number) => {
      if (!matches.length) {
        return;
      }
      setIndex((i) => (Math.min(i, matches.length - 1) + d + matches.length) % matches.length);
    },
    [matches.length],
  );

  // Bring the current hit into view, centred, and stop following so it stays there.
  useEffect(() => {
    const el = scroller.current;
    if (!current || !el) {
      return;
    }
    const top = current.line * LOG_ROW;
    if (top < el.scrollTop || top + LOG_ROW > el.scrollTop + el.clientHeight) {
      setStick(false);
      el.scrollTop = Math.max(0, top - el.clientHeight / 2);
    }
  }, [current]);

  useEffect(() => setIndex(0), [query]);

  const copy = async () => {
    await copyText(texts.join("\n"));
    setCopied(true);
    window.setTimeout(() => setCopied(false), 1600);
  };
  const download = () => {
    const blob = new Blob([parsed.map((p) => (p.prefix ? `${p.prefix} ${p.text}` : p.text)).join("\n") + "\n"], { type: "text/plain" });
    const a = document.createElement("a");
    a.href = URL.createObjectURL(blob);
    a.download = `${name}.log`;
    a.click();
    window.setTimeout(() => URL.revokeObjectURL(a.href), 1000);
  };

  const [first, last] = visibleRange(scrollTop, viewport, parsed.length);
  const hitsByLine = useMemo(() => {
    const m = new Map<number, Match[]>();
    for (const h of matches) {
      if (h.line >= first && h.line < last) {
        const list = m.get(h.line) ?? [];
        list.push(h);
        m.set(h.line, list);
      }
    }
    return m;
  }, [matches, first, last]);
  const gutter = Math.max(4, String(parsed.length).length) * 7.3 + 22;

  return (
    <section className="log" aria-label={`${name} logs`}>
      <div className="log-bar">
        <label className="log-search">
          <Icon name="search" size={13} />
          <input
            ref={search}
            type="search"
            value={query}
            placeholder="Search logs"
            aria-label="Search logs"
            spellCheck={false}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                go(e.shiftKey ? -1 : 1);
              } else if (e.key === "Escape" && query) {
                e.stopPropagation();
                setQuery("");
              }
            }}
          />
        </label>
        {query ? (
          <>
            <span className="log-count" aria-live="polite">
              {matches.length ? `${Math.min(index, matches.length - 1) + 1} of ${matches.length >= MAX_MATCHES ? `${MAX_MATCHES}+` : matches.length}` : "No matches"}
            </span>
            <button type="button" className="night-btn" aria-label="Previous match" disabled={!matches.length} onClick={() => go(-1)}>
              <Icon name="arrow-up" size={13} />
            </button>
            <button type="button" className="night-btn" aria-label="Next match" disabled={!matches.length} onClick={() => go(1)}>
              <Icon name="arrow-down" size={13} />
            </button>
          </>
        ) : null}
        <div className="log-bar-end">
          {controls}
          {status ? <span className="log-status">{status}</span> : null}
          <Tooltip label={copied ? "Copied" : "Copy all"}>
            <button type="button" className={`night-btn ${copied ? "is-done" : ""}`} aria-label="Copy all lines" disabled={!parsed.length} onClick={copy}>
              <Icon name={copied ? "check" : "copy"} size={13} />
            </button>
          </Tooltip>
          <Tooltip label="Download">
            <button type="button" className="night-btn" aria-label="Download logs" disabled={!parsed.length} onClick={download}>
              <Icon name="download" size={13} />
            </button>
          </Tooltip>
        </div>
      </div>
      <div
        ref={scroller}
        className="log-scroll"
        style={{ height }}
        tabIndex={0}
        role="log"
        aria-label={`${name} output`}
        onScroll={onScroll}
        onKeyDown={(e) => {
          if (e.target !== e.currentTarget || e.metaKey || e.ctrlKey || e.altKey) {
            return;
          }
          if (e.key === "n" || e.key === "N") {
            e.preventDefault();
            go(e.key === "N" ? -1 : 1);
          } else if (e.key === "/") {
            e.preventDefault();
            search.current?.focus();
          } else if (e.key === "End") {
            e.preventDefault();
            toEnd();
          }
        }}
      >
        {parsed.length === 0 ? (
          <div className="log-empty">{empty}</div>
        ) : (
          <div className="log-lines" style={{ height: parsed.length * LOG_ROW + 8, paddingTop: 4 }}>
            {parsed.slice(first, last).map((p, k) => {
              const i = first + k;
              return (
                <div key={i} className={`log-line ${current?.line === i ? "is-current" : ""} ${p.quark ? "is-quark" : ""}`} style={{ top: i * LOG_ROW + 4 }}>
                  <span className="log-gutter" style={{ width: gutter }}>
                    {i + 1}
                  </span>
                  <span className="log-text">
                    {hasPrefix ? (
                      <span className="log-time" style={{ display: "inline-block", minWidth: `${prefixWidth + 1}ch` }}>
                        {p.prefix}
                      </span>
                    ) : null}
                    <LineText spans={p.spans} hits={hitsByLine.get(i) ?? []} current={current} />
                  </span>
                </div>
              );
            })}
          </div>
        )}
      </div>
      {!stick && parsed.length > 0 ? (
        <button type="button" className="log-jump" onClick={toEnd}>
          <Icon name="arrow-bar-to-down" size={13} />
          {unseen > 0 ? `${unseen.toLocaleString()} new ${unseen === 1 ? "line" : "lines"}` : "Jump to end"}
        </button>
      ) : null}
    </section>
  );
}
