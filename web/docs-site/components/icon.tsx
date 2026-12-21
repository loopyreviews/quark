// An inlined Tabler icon in the text colour, as the dashboard draws them.
import { iconPaths } from "../lib/icons.ts";

export function Icon({ name, size = 16, stroke = 1.75, className }: { name: string; size?: number; stroke?: number; className?: string }) {
  return (
    <svg
      className={className ? `icon ${className}` : "icon"}
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={stroke}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      dangerouslySetInnerHTML={{ __html: iconPaths(name) }}
    />
  );
}
