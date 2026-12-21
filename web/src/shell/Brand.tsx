// The brand artwork, inlined from `brand/` at the repository root (see brand/README.md). The
// lockup and the star fill with `currentColor`, so they take the colour of the text around them:
// the product's ink on a light ground and near-white on the dark theme's night. That is why they
// are inlined: an <img> can't inherit `currentColor` and would draw them black. The night tile
// (`quark-icon.svg`) is the app icon only, used for the favicon and touch icon in index.html; it
// is never the logo's form on a light ground.
import lockupSvg from "../../../brand/quark-lockup.svg?raw";
import markSvg from "../../../brand/quark-mark.svg?raw";
import markSmallSvg from "../../../brand/quark-mark-small.svg?raw";

// The artwork names itself ("Quark"); where it sits inside a labelled link that would be read twice.
const silent = (svg: string) => svg.replace(/\srole="img"/, ' aria-hidden="true"').replace(/\saria-label="[^"]*"/, "");

const LOCKUP = silent(lockupSvg);
const MARK = silent(markSvg);
const MARK_SMALL = silent(markSmallSvg);

/** Below this the lockup's joins fill in (brand/README.md, minimum size). */
const LOCKUP_MIN = 24;
/** The large cut of the star is drawn for this size and up; the small cut below it. */
const MARK_LARGE_FROM = 24;
const MARK_MIN = 12;

/**
 * The main logo: the lockup as drawn in `brand/quark-lockup.svg`, `height` tall (24 px at the
 * least), in the colour of the surrounding text.
 */
export function Logo({ height = LOCKUP_MIN }: { height?: number }) {
  return <span className="brand-art" style={{ height: Math.max(LOCKUP_MIN, height) }} dangerouslySetInnerHTML={{ __html: LOCKUP }} />;
}

/**
 * The star alone, `size` px tall, in the colour of the surrounding text. Any size from 12 px;
 * below 24 px it uses the small cut, which is drawn fuller so it holds up small.
 */
export function Mark({ size }: { size: number }) {
  const s = Math.max(MARK_MIN, size);
  return <span className="brand-art" style={{ height: s }} dangerouslySetInnerHTML={{ __html: s < MARK_LARGE_FROM ? MARK_SMALL : MARK }} />;
}
