// The command palette (⌘K): go anywhere, run an action, or find a job by name. Static commands
// filter as you type; `search` adds results the server finds, with the previous request
// cancelled on every keystroke.
import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { isAbort } from "../api/client.ts";
import { Kbd } from "./controls.tsx";
import { Icon, type IconName } from "./icons/Icon.tsx";

export interface Command {
  id: string;
  title: string;
  sub?: ReactNode;
  group: string;
  icon: IconName;
  /** Extra words it answers to. */
  keywords?: string;
  shortcut?: string[];
  run: () => void;
}

/** Ranks a command for a query: 0 hides it, higher is better. Exported for tests. */
export function score(c: Pick<Command, "title" | "keywords" | "group">, query: string): number {
  const q = query.trim().toLowerCase();
  if (!q) {
    return 1;
  }
  const title = c.title.toLowerCase();
  if (title.startsWith(q)) {
    return 4;
  }
  if (title.split(/\s+/).some((w) => w.startsWith(q))) {
    return 3;
  }
  if (title.includes(q)) {
    return 2;
  }
  const hay = `${c.keywords ?? ""} ${c.group}`.toLowerCase();
  return q.split(/\s+/).every((w) => hay.includes(w) || title.includes(w)) ? 1 : 0;
}

export function CommandPalette({
  open,
  onClose,
  commands,
  search,
}: {
  open: boolean;
  onClose: () => void;
  commands: Command[];
  search?: (query: string, signal: AbortSignal) => Promise<Command[]>;
}) {
  const [query, setQuery] = useState("");
  const [active, setActive] = useState(0);
  const [found, setFound] = useState<Command[]>([]);
  const [shown, setShown] = useState(false);
  const input = useRef<HTMLInputElement>(null);
  const list = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) {
      setShown(false);
      return;
    }
    setQuery("");
    setActive(0);
    setFound([]);
    const prev = document.activeElement as HTMLElement | null;
    const raf = requestAnimationFrame(() => {
      setShown(true);
      input.current?.focus();
    });
    return () => {
      cancelAnimationFrame(raf);
      prev?.focus?.({ preventScroll: true });
    };
  }, [open]);

  useEffect(() => {
    const q = query.trim();
    if (!open || !search || q.length < 2) {
      setFound([]);
      return;
    }
    const ctl = new AbortController();
    const t = window.setTimeout(() => {
      search(q, ctl.signal).then(
        (r) => setFound(r),
        (e) => {
          // A failed lookup leaves the static commands; the palette is not the place for errors.
          if (!isAbort(e)) {
            setFound([]);
          }
        },
      );
    }, 150);
    return () => {
      window.clearTimeout(t);
      ctl.abort();
    };
  }, [query, open, search]);

  const results = useMemo(() => {
    const ranked = commands
      .map((c) => ({ c, s: score(c, query) }))
      .filter((r) => r.s > 0)
      .sort((a, b) => b.s - a.s)
      .map((r) => r.c);
    const all = [...ranked, ...found];
    // Group in first-seen order, keeping each group's ranking.
    const groups: string[] = [];
    for (const c of all) {
      if (!groups.includes(c.group)) {
        groups.push(c.group);
      }
    }
    return groups.flatMap((g) => all.filter((c) => c.group === g));
  }, [commands, found, query]);

  useEffect(() => setActive(0), [query, found]);

  useEffect(() => {
    list.current?.querySelector<HTMLElement>(`[data-index="${active}"]`)?.scrollIntoView({ block: "nearest" });
  }, [active]);

  if (!open) {
    return null;
  }

  const run = (c: Command | undefined) => {
    if (c) {
      onClose();
      c.run();
    }
  };

  let lastGroup = "";
  return createPortal(
    <div className={`palette-backdrop ${shown ? "is-shown" : ""}`} onPointerDown={(e) => e.target === e.currentTarget && onClose()}>
      <div
        className="palette"
        role="dialog"
        aria-modal="true"
        aria-label="Command palette"
        onKeyDown={(e) => {
          if (e.key === "Escape") {
            e.stopPropagation();
            onClose();
          } else if (e.key === "ArrowDown" || (e.key === "n" && e.ctrlKey)) {
            e.preventDefault();
            setActive((a) => Math.min(results.length - 1, a + 1));
          } else if (e.key === "ArrowUp" || (e.key === "p" && e.ctrlKey)) {
            e.preventDefault();
            setActive((a) => Math.max(0, a - 1));
          } else if (e.key === "Enter") {
            e.preventDefault();
            run(results[active]);
          } else if (e.key === "Tab") {
            e.preventDefault();
          }
        }}
      >
        <div className="palette-field">
          <Icon name="search" size={16} className="soft" />
          <input
            ref={input}
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="Go to a page, run an action or find a job"
            aria-label="Search commands"
            role="combobox"
            aria-expanded="true"
            aria-controls="palette-list"
            aria-activedescendant={results[active] ? `palette-${results[active].id}` : undefined}
            spellCheck={false}
            autoComplete="off"
          />
        </div>
        <div className="palette-list" id="palette-list" role="listbox" ref={list}>
          {results.length === 0 ? <div className="palette-empty">Nothing matches “{query.trim()}”.</div> : null}
          {results.map((c, i) => {
            const head = c.group !== lastGroup ? c.group : null;
            lastGroup = c.group;
            return (
              <div key={c.id}>
                {head ? <div className="palette-group">{head}</div> : null}
                <button
                  type="button"
                  id={`palette-${c.id}`}
                  data-index={i}
                  role="option"
                  aria-selected={i === active}
                  tabIndex={-1}
                  className={`palette-item ${i === active ? "is-active" : ""}`}
                  onPointerMove={() => i !== active && setActive(i)}
                  onClick={() => run(c)}
                >
                  <Icon name={c.icon} size={15} />
                  <span>{c.title}</span>
                  {c.sub ? <span className="palette-item-sub">{c.sub}</span> : null}
                  {c.shortcut ? (
                    <span className="palette-item-end">
                      {c.shortcut.map((k) => (
                        <Kbd key={k}>{k}</Kbd>
                      ))}
                    </span>
                  ) : null}
                </button>
              </div>
            );
          })}
        </div>
        <div className="palette-foot">
          <span>
            <Kbd>↑</Kbd>
            <Kbd>↓</Kbd> Move
          </span>
          <span>
            <Kbd>↵</Kbd> Open
          </span>
          <span>
            <Kbd>esc</Kbd> Close
          </span>
        </div>
      </div>
    </div>,
    document.body,
  );
}
