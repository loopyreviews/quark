// Keyboard conventions, from Qubit: ⌘K (Ctrl K) opens the palette anywhere; `/` focuses the page's
// search field (or opens the palette when the page has none); `g` then a letter goes to a page;
// `c` creates (a new job). Single keys never fire while typing in a field or with a dialog open.
import { useEffect, useRef } from "react";
import { navigate } from "../router.ts";

/** True when a key press belongs to whatever has focus, not to the page. */
export function typingIn(target: EventTarget | null): boolean {
  const el = target as HTMLElement | null;
  if (!el || !el.closest) {
    return false;
  }
  return !!el.closest("input, textarea, select, [contenteditable=''], [contenteditable='true'], [role=log], .menu, [role=dialog]");
}

const CHORD_MS = 1200;

export function useShortcuts({ palette, chords, create }: { palette: () => void; chords: Record<string, string>; create: () => void }) {
  const pending = useRef<number | null>(null);
  const handlers = useRef({ palette, chords, create });
  handlers.current = { palette, chords, create };

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const h = handlers.current;
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        h.palette();
        return;
      }
      if (e.metaKey || e.ctrlKey || e.altKey || e.defaultPrevented || typingIn(e.target) || document.body.classList.contains("has-modal")) {
        return;
      }
      if (pending.current !== null && Date.now() - pending.current < CHORD_MS) {
        pending.current = null;
        const href = h.chords[e.key];
        if (href) {
          e.preventDefault();
          navigate(href);
        }
        return;
      }
      pending.current = null;
      if (e.key === "g") {
        pending.current = Date.now();
      } else if (e.key === "/") {
        e.preventDefault();
        const field = document.querySelector<HTMLInputElement>("[data-page-search] input, input[data-page-search]");
        if (field) {
          field.focus();
          field.select();
        } else {
          h.palette();
        }
      } else if (e.key === "c") {
        e.preventDefault();
        h.create();
      }
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, []);
}
