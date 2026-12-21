// Loaded blocking in the head, before the stylesheet, so a theme picked with the switch (here or
// in the dashboard: they share the `quark-theme` key) applies before the first paint. Pictures
// choose their dark source by the system's preference; when the switch has picked a theme, their
// sources are pointed at it as the parser adds them.
(() => {
  const root = document.documentElement;
  let forced: string | null = null;
  try {
    const v = localStorage.getItem("quark-theme");
    if (v === "light" || v === "dark") {
      forced = v;
      root.dataset.theme = v;
    }
  } catch {
    // Storage can be off; the system's theme then rules.
  }
  if (!forced) {
    return;
  }
  const media = forced === "dark" ? "all" : "not all";
  const fix = (node: Node) => {
    if (node instanceof HTMLSourceElement && node.hasAttribute("data-dark")) {
      node.media = media;
    }
  };
  const observer = new MutationObserver((records) => {
    for (const r of records) {
      r.addedNodes.forEach(fix);
    }
  });
  observer.observe(root, { childList: true, subtree: true });
  document.addEventListener("DOMContentLoaded", () => {
    observer.disconnect();
    document.querySelectorAll("source[data-dark]").forEach(fix);
  });
})();
