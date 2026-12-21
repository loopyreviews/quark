// Pasted manifests. The server takes JSON; people paste YAML (JSON is YAML too). The parser is
// loaded only when the apply page needs it. Each violation's path (`jobs[1].resources.cpu`) is
// traced back through the parsed document to the line it is about, so the page can draw the
// problem under that line.
import type { Manifest } from "../api/resource-types.ts";

type YamlModule = typeof import("yaml");

let loading: Promise<YamlModule> | null = null;
export function loadYaml(): Promise<YamlModule> {
  loading ??= import("yaml");
  return loading;
}

/** `jobs[1].resources.cpu` → `["jobs", 1, "resources", "cpu"]`. */
export function splitPath(path: string): (string | number)[] {
  const out: (string | number)[] = [];
  for (const part of path.split(".")) {
    const m = /^([^[\]]*)((?:\[\d+\])*)$/.exec(part);
    if (!m) {
      out.push(part);
      continue;
    }
    if (m[1]) {
      out.push(m[1]);
    }
    for (const idx of m[2].matchAll(/\[(\d+)\]/g)) {
      out.push(Number(idx[1]));
    }
  }
  return out.filter((p) => p !== "");
}

export interface ParsedManifest {
  manifest: Manifest;
  /** The 1-based line a violation path points at; the nearest parent that exists, or null. */
  lineOf: (path: string) => number | null;
}

export type ParseResult = { ok: true; value: ParsedManifest } | { ok: false; error: string; line: number | null };

export async function parseManifest(text: string): Promise<ParseResult> {
  const YAML = await loadYaml();
  return parseWith(YAML, text);
}

/** Exported for tests, which load the module themselves. */
export function parseWith(YAML: YamlModule, text: string): ParseResult {
  if (!text.trim()) {
    return { ok: false, error: "Paste a manifest first.", line: null };
  }
  const counter = new YAML.LineCounter();
  const doc = YAML.parseDocument(text, { lineCounter: counter, prettyErrors: false, uniqueKeys: true });
  if (doc.errors.length) {
    const e = doc.errors[0];
    const line = e.pos ? counter.linePos(e.pos[0]).line : null;
    return { ok: false, error: firstSentence(e.message), line };
  }
  const value = doc.toJS({ maxAliasCount: 50 }) as unknown;
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    return { ok: false, error: "A manifest is a map with pipeline, jobs and services at the top.", line: 1 };
  }
  const lineAt = (offset: number | undefined) => (offset === undefined ? null : counter.linePos(offset).line);
  const lineOf = (path: string): number | null => {
    let node: unknown = doc.contents;
    let line: number | null = null;
    for (const seg of splitPath(path)) {
      if (YAML.isMap(node)) {
        const pair = node.items.find((p) => (YAML.isScalar(p.key) ? p.key.value : p.key) === seg);
        if (!pair) {
          break;
        }
        line = lineAt(YAML.isNode(pair.key) ? pair.key.range?.[0] : undefined) ?? line;
        node = pair.value;
      } else if (YAML.isSeq(node) && typeof seg === "number") {
        const item = node.items[seg];
        if (!item) {
          break;
        }
        line = lineAt(YAML.isNode(item) ? item.range?.[0] : undefined) ?? line;
        node = item;
      } else {
        break;
      }
    }
    return line;
  };
  return { ok: true, value: { manifest: value as Manifest, lineOf } };
}

function firstSentence(message: string): string {
  const line = message.split("\n")[0].replace(/ at line \d+, column \d+:?$/, "");
  return line.endsWith(".") ? line : `${line}.`;
}

/** A path as a person reads it: `services[0].expose.access.secret` → `services › model-api › expose.access.secret`. */
export function readablePath(path: string, m: Manifest): string {
  const parts = splitPath(path);
  if ((parts[0] === "jobs" || parts[0] === "services" || parts[0] === "dashboards" || parts[0] === "controls") && typeof parts[1] === "number") {
    const list = (m as Record<string, { name?: string }[] | undefined>)[parts[0]];
    const name = list?.[parts[1]]?.name;
    const rest = path.replace(/^[a-z]+\[\d+\]\.?/, "");
    return [name ?? `${parts[0]}[${parts[1]}]`, rest].filter(Boolean).join(" · ");
  }
  return path;
}
