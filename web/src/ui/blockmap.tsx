// Lanes of blocks to pick from, each block as wide as what it holds on one scale for the whole
// map: a person's volumes, say, by the node each lives on. A block is a toggle and the chosen ones
// are ink. The smallest keep a width their name still fits in, so the map reads as a chart of
// sizes and still works as a picker; every block says its exact figure under its name.
import { useId, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { Icon } from "./icons/Icon.tsx";
import { Tooltip } from "./overlay.tsx";
import "./blockmap.css";

export interface MapBlock {
  /** Its own in the whole map, not only in its lane. */
  key: string;
  label: string;
  /** The figure under the name, like "500 GiB". */
  figure?: string;
  /** What sizes the block, in a unit the whole map shares. */
  weight: number;
  selected?: boolean;
  /** Why it can't be picked. The block is dimmed and says this as its hint. */
  off?: string;
  /** More about it, on hover and on keyboard focus. A name too long for its block shows there too. */
  hint?: ReactNode;
}

export interface MapLane {
  key: string;
  label: string;
  blocks: MapBlock[];
}

/** The narrowest a block gets, and the surface gap between two. */
export const BLOCK_MIN = 76;
export const BLOCK_GAP = 3;

const laneWidth = (weights: number[], scale: number, min: number, gap: number) => weights.reduce((sum, w) => sum + Math.max(min, w * scale), 0) + gap * Math.max(0, weights.length - 1);

/**
 * Pixels per unit of weight: the largest scale at which every lane still fits in `width`, with
 * no block under `min`. A lane too crowded to fit even at that minimum wraps instead and does
 * not hold the others back. Exported for tests.
 */
export function blockScale(lanes: number[][], width: number, min = BLOCK_MIN, gap = BLOCK_GAP): number {
  const fitting = lanes.filter((ws) => ws.length > 0 && laneWidth(ws, 0, min, gap) <= width);
  const top = Math.max(0, ...fitting.flat());
  if (!(width > 0) || !(top > 0)) {
    return 0;
  }
  const fits = (scale: number) => fitting.every((ws) => laneWidth(ws, scale, min, gap) <= width + 0.01);
  // One block alone never grows past its lane.
  let hi = width / top;
  if (fits(hi)) {
    return hi;
  }
  let lo = 0;
  for (let i = 0; i < 40; i++) {
    const mid = (lo + hi) / 2;
    if (fits(mid)) {
      lo = mid;
    } else {
      hi = mid;
    }
  }
  return lo;
}

/** A block's width at a scale, to the half pixel. Exported for tests. */
export function blockWidth(weight: number, scale: number, min = BLOCK_MIN): number {
  return Math.max(min, Math.floor(weight * scale * 2) / 2);
}

export function BlockMap({ lanes, onToggle, label }: { lanes: MapLane[]; onToggle: (key: string) => void; label: string }) {
  const track = useRef<HTMLDivElement>(null);
  const id = useId();
  const [width, setWidth] = useState(0);
  // Blocks whose name does not fit: their hint leads with the whole name. Looked at as the pointer
  // or the keyboard arrives, when the block has the width it settled at.
  const [cut, setCut] = useState<ReadonlySet<string>>(new Set());
  const look = (key: string, el: HTMLElement) => {
    const name = el.querySelector<HTMLElement>(".block-name");
    const is = !!name && name.scrollWidth > name.clientWidth;
    setCut((s) => {
      if (s.has(key) === is) {
        return s;
      }
      const next = new Set(s);
      if (is) {
        next.add(key);
      } else {
        next.delete(key);
      }
      return next;
    });
  };
  // One block with a figure gives every block the figure's line, so names sit at one height.
  const figures = lanes.some((l) => l.blocks.some((b) => b.figure));
  const any = lanes.length > 0;
  useLayoutEffect(() => {
    const el = track.current;
    if (!el) {
      return;
    }
    setWidth(el.clientWidth);
    const ro = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(() => setWidth(el.clientWidth));
    ro?.observe(el);
    return () => ro?.disconnect();
  }, [any]);
  const scale = blockScale(
    lanes.map((l) => l.blocks.map((b) => b.weight)),
    width,
  );
  return (
    <div className={`blockmap ${figures ? "has-figures" : ""}`} role="group" aria-label={label}>
      {lanes.map((lane, i) => (
        <div className="blockmap-lane" key={lane.key} role="group" aria-label={lane.label}>
          <span className="blockmap-label" aria-hidden="true">
            {lane.label}
          </span>
          <div className="blockmap-track" ref={i === 0 ? track : undefined}>
            {lane.blocks.map((b, j) => {
              // Why it can't be picked is read out with the block, not left to the hover hint alone.
              const why = b.off ? `${id}-${i}-${j}` : undefined;
              const button = (
                <button
                  type="button"
                  className={`block ${b.off ? "is-off" : ""}`}
                  aria-pressed={!!b.selected}
                  aria-disabled={b.off ? true : undefined}
                  aria-label={b.figure ? `${b.label}, ${b.figure}` : b.label}
                  aria-describedby={why}
                  onPointerEnter={(e) => look(b.key, e.currentTarget)}
                  onFocus={(e) => look(b.key, e.currentTarget)}
                  onClick={() => {
                    if (!b.off) {
                      onToggle(b.key);
                    }
                  }}
                >
                  <span className="block-name">{b.label}</span>
                  {figures ? <span className="block-figure">{b.figure ?? "\u00a0"}</span> : null}
                  {b.selected ? <Icon name="check" size={12} stroke={2.4} className="block-check" /> : null}
                  {b.off ? (
                    <span id={why} className="sr-only">
                      {b.off}
                    </span>
                  ) : null}
                </button>
              );
              // Until the lane is measured the blocks share it by weight, as flex items.
              const style = width > 0 ? { width: blockWidth(b.weight, scale) } : { flex: `${Math.max(b.weight, 0.0001)} 1 ${BLOCK_MIN}px` };
              const more = b.off ?? b.hint;
              const hint = !cut.has(b.key) ? more : more ? (
                <>
                  {b.label}
                  <br />
                  {more}
                </>
              ) : (
                b.label
              );
              // Always in the hint's wrapper, which stays quiet with nothing to say: a block must
              // not be made anew, and lose the focus, when its hint comes or goes.
              return (
                <Tooltip key={b.key} label={hint ?? null} className="block-slot" style={style}>
                  {button}
                </Tooltip>
              );
            })}
          </div>
        </div>
      ))}
    </div>
  );
}
