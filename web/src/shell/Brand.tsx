// The brand artwork, inlined from `brand/` at the repository root (see brand/README.md). The star
// is always white: on a night surface it is drawn straight on it, and on a light ground it stands
// on its night tile (`quark-icon.svg`) with the word beside it in the product's ink. It is never
// drawn in ink. The lockup, wordmark and star fill with `currentColor`, which is why they are
// inlined: an <img> can't inherit it and would draw them black.
import iconSvg from "../../../brand/quark-icon.svg?raw";
import lockupSvg from "../../../brand/quark-lockup.svg?raw";
import markSvg from "../../../brand/quark-mark.svg?raw";
import markSmallSvg from "../../../brand/quark-mark-small.svg?raw";
import wordmarkSvg from "../../../brand/quark-wordmark.svg?raw";

// The artwork names itself ("Quark"); where it sits inside a labelled link that would be read twice.
const silent = (svg: string) => svg.replace(/\srole="img"/, ' aria-hidden="true"').replace(/\saria-label="[^"]*"/, "");

const ICON = silent(iconSvg);
const LOCKUP = silent(lockupSvg);
const MARK = silent(markSvg);
const MARK_SMALL = silent(markSmallSvg);
const WORDMARK = silent(wordmarkSvg);

/** Below this the lockup's and the wordmark's joins fill in (brand/README.md, minimum size). */
const WORD_MIN = 24;
/** The large cut of the star is drawn for this size and up; the small cut below it. */
const MARK_LARGE_FROM = 24;
const MARK_MIN = 12;
const ICON_MIN = 16;

/**
 * The main logo, `height` tall (the word's ink, 24 px at the least). It follows the theme: on the
 * night ground of the dark theme it is the white lockup; on a light ground it is the icon, the
 * white star on its night tile, with the wordmark beside it in ink. Both are rendered and CSS
 * shows the one that fits, so the logo never flashes the wrong form while the theme settles.
 */
export function Logo({ height = WORD_MIN }: { height?: number }) {
  const h = Math.max(WORD_MIN, height);
  return (
    <span className="logo" style={{ height: h, ["--logo-h" as string]: `${h}px` }}>
      <span className="logo-light">
        <span className="brand-art logo-icon" dangerouslySetInnerHTML={{ __html: ICON }} />
        <span className="brand-art logo-word" dangerouslySetInnerHTML={{ __html: WORDMARK }} />
      </span>
      <span className="brand-art logo-night" dangerouslySetInnerHTML={{ __html: LOCKUP }} />
    </span>
  );
}

/**
 * The star alone, in white, `size` px tall: for night surfaces only. Any size from 12 px; below
 * 24 px it uses the small cut, which is drawn fuller so it holds up small.
 */
export function Mark({ size }: { size: number }) {
  const s = Math.max(MARK_MIN, size);
  return <span className="brand-art mark" style={{ height: s }} dangerouslySetInnerHTML={{ __html: s < MARK_LARGE_FROM ? MARK_SMALL : MARK }} />;
}

/** The app icon: the white star on its rounded night tile, for any ground. 16 px at the least. */
export function BrandIcon({ size }: { size: number }) {
  return <span className="brand-art" style={{ height: Math.max(ICON_MIN, size) }} dangerouslySetInnerHTML={{ __html: ICON }} />;
}
