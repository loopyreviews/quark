// Light and dark follow the system until the toggle picks one. The choice is a per-browser
// convenience, so it lives in localStorage and the page works without it.
import { useEffect, useState } from "react";

export type Theme = "light" | "dark";
const KEY = "quark-theme";

function stored(): Theme | null {
  try {
    const v = localStorage.getItem(KEY);
    return v === "light" || v === "dark" ? v : null;
  } catch {
    return null;
  }
}

const media = typeof window !== "undefined" && window.matchMedia ? window.matchMedia("(prefers-color-scheme: dark)") : null;

/** Runs before the first render so a stored theme never flashes the other one. */
export function applyStoredTheme() {
  const t = stored();
  if (t) {
    document.documentElement.dataset.theme = t;
  }
}

export function useTheme(): [Theme, () => void] {
  const [theme, setTheme] = useState<Theme>(() => stored() ?? (media?.matches ? "dark" : "light"));
  useEffect(() => {
    const sync = () => {
      if (!stored()) {
        setTheme(media?.matches ? "dark" : "light");
      }
    };
    media?.addEventListener("change", sync);
    const onSet = () => setTheme(stored() ?? (media?.matches ? "dark" : "light"));
    window.addEventListener("quark:theme", onSet);
    return () => {
      media?.removeEventListener("change", sync);
      window.removeEventListener("quark:theme", onSet);
    };
  }, []);
  const toggle = () => {
    const next: Theme = theme === "dark" ? "light" : "dark";
    document.documentElement.dataset.theme = next;
    try {
      localStorage.setItem(KEY, next);
    } catch {
      // Private mode: the toggle still works for this page view.
    }
    setTheme(next);
    window.dispatchEvent(new Event("quark:theme"));
  };
  return [theme, toggle];
}
