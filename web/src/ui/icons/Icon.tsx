// Line icons from Tabler (see paths.ts), inlined so they take the text colour. The stroke is thin,
// close to the canvas's 1px line glyphs at the sizes the app uses.
import { PATHS, type IconName } from "./paths.ts";

export type { IconName };

export function Icon({ name, size = 14, stroke = 1.75, className }: { name: IconName; size?: number; stroke?: number; className?: string }) {
  return (
    <span className={className ? `icon ${className}` : "icon"} style={{ width: size, height: size }} aria-hidden="true">
      <svg
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        strokeWidth={stroke}
        strokeLinecap="round"
        strokeLinejoin="round"
        dangerouslySetInnerHTML={{ __html: PATHS[name] }}
      />
    </span>
  );
}
