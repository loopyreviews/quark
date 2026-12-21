// The brand artwork, inlined so `currentColor` follows the theme (an <img> would draw it black in
// dark mode). The files live in `brand/` at the repository root; see brand/README.md for sizes.
import lockupSvg from "../../../brand/quark-lockup.svg?raw";
import markSvg from "../../../brand/quark-mark.svg?raw";
import markSmallSvg from "../../../brand/quark-mark-small.svg?raw";

// The artwork names itself ("Quark"); where it sits inside a labelled link that would be read twice.
const silent = (svg: string) => svg.replace(/\srole="img"/, ' aria-hidden="true"').replace(/\saria-label="[^"]*"/, "");

const LOCKUP = silent(lockupSvg);
const MARK = silent(markSvg);
const MARK_SMALL = silent(markSmallSvg);

/** The main logo: star and wordmark. 24px tall at the least, where the joins still read. */
export function Lockup({ height = 24 }: { height?: number }) {
  return <span className="lockup" style={{ height: Math.max(24, height) }} dangerouslySetInnerHTML={{ __html: LOCKUP }} />;
}

/**
 * The star alone. The small drawing is made for exactly 16, 32 or 48 px; the large one from 46 px
 * up. Other sizes snap to the nearest size the drawings are made for.
 */
export function Mark({ size }: { size: 16 | 32 | 46 | 48 | 69 | 92 }) {
  const small = size === 16 || size === 32 || size === 48;
  return <span className="mark" style={{ height: size }} dangerouslySetInnerHTML={{ __html: small ? MARK_SMALL : MARK }} />;
}
