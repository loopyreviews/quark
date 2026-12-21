// Whether a styled scrollbar takes room beside the content. It does in a desktop browser. On a
// phone or a tablet the browser knows `::-webkit-scrollbar` but draws its own bar over the
// content, which no `@supports` can tell apart, so it is measured once at the start.

/** Marks the document with `data-scroll-lane` when scrollbars take room. */
export function markScrollLane(doc: Document = document): void {
  const probe = doc.createElement("div");
  probe.className = "palette-list";
  probe.style.cssText = "position:absolute;visibility:hidden;width:60px;height:60px;overflow-y:scroll";
  doc.body.append(probe);
  doc.documentElement.toggleAttribute("data-scroll-lane", probe.offsetWidth > probe.clientWidth);
  probe.remove();
}
