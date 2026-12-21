// Tabler outline icons (MIT, the dashboard's set), read from the pinned package at build time and
// inlined, so they take the text colour and cost no request.
import { existsSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const DIR = fileURLToPath(new URL("../../node_modules/@tabler/icons/icons/outline/", import.meta.url));
const cache = new Map<string, string>();

export function iconExists(name: string): boolean {
  return /^[a-z0-9-]+$/.test(name) && existsSync(`${DIR}${name}.svg`);
}

/** The inner markup of an icon's <svg>, without Tabler's invisible bounding path. */
export function iconPaths(name: string): string {
  const known = cache.get(name);
  if (known !== undefined) {
    return known;
  }
  if (!iconExists(name)) {
    throw new Error(`No Tabler outline icon called ${JSON.stringify(name)}.`);
  }
  const inner = readFileSync(`${DIR}${name}.svg`, "utf8")
    .replace(/^[\s\S]*?<svg[^>]*>/, "")
    .replace(/<\/svg>\s*$/, "")
    .replace(/<path stroke="none" d="M0 0h24v24H0z" fill="none"\s*\/>/, "")
    .replace(/\s*\n\s*/g, "")
    .replace(/\s+\/>/g, "/>");
  cache.set(name, inner);
  return inner;
}

/** A whole <svg> for an icon, for the client bundle's templates. */
export function iconSvg(name: string, size = 16, stroke = 1.75): string {
  return `<svg class="icon" width="${size}" height="${size}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="${stroke}" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${iconPaths(name)}</svg>`;
}
