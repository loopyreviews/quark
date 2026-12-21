// Code highlighting at build time with shiki's grammars. Code sits on the night band in both
// themes (as in the dashboard), so there is one palette; a token carries a one-letter class for
// what it is (comment, string, option…) rather than a colour, and styles/code.css colours the
// classes. The page ships no highlighter.
import type { Element, ElementContent } from "hast";
import { createHighlighter, type BundledLanguage, type Highlighter } from "shiki";

const LANGS: Record<string, BundledLanguage | "text"> = {
  sh: "bash",
  bash: "bash",
  shell: "bash",
  console: "bash",
  zsh: "bash",
  yaml: "yaml",
  yml: "yaml",
  json: "json",
  python: "python",
  py: "python",
  markdown: "markdown",
  md: "markdown",
  rust: "rust",
  toml: "toml",
  dockerfile: "dockerfile",
  promql: "text",
};

let highlighter: Promise<Highlighter> | undefined;

function get(): Promise<Highlighter> {
  highlighter ??= createHighlighter({
    themes: ["github-dark-default"],
    langs: ["bash", "yaml", "json", "python", "markdown", "rust", "toml", "dockerfile"],
  });
  return highlighter;
}

/** Scope prefixes, innermost first wins, to the class that colours them. */
const RULES: [string, string | null][] = [
  ["comment", "c"],
  ["punctuation.definition.comment", "c"],
  // Bare words on a command line and plain YAML values stay in the text colour.
  ["string.unquoted", null],
  ["string", "s"],
  ["punctuation.definition.string", "s"],
  ["constant.numeric", "n"],
  ["constant.language", "l"],
  ["constant.other.option", "o"],
  ["entity.name.tag", "t"],
  ["support.type.property-name", "t"],
  ["entity.name.command", "f"],
  ["entity.name.function", "f"],
  ["support.function", "f"],
  ["variable.other.normal", "v"],
  ["variable.parameter", "v"],
  ["keyword", "k"],
  ["storage", "k"],
];

function classify(scopes: string[]): string | null {
  for (let i = scopes.length - 1; i >= 0; i--) {
    const s = scopes[i];
    for (const [prefix, cls] of RULES) {
      if (s === prefix || s.startsWith(`${prefix}.`)) {
        return cls;
      }
    }
  }
  return null;
}

export function knownLanguage(lang: string): boolean {
  return lang === "" || lang === "text" || lang in LANGS;
}

/** The code as lines of hast: `<span class="line">` per line, tokens as classed spans. */
export async function highlight(code: string, lang: string): Promise<ElementContent[]> {
  const grammar = LANGS[lang];
  const plain = (text: string): ElementContent[] => (text ? [{ type: "text", value: text }] : []);
  let lines: ElementContent[][];
  if (!grammar || grammar === "text") {
    lines = code.split("\n").map(plain);
  } else {
    const h = await get();
    const { tokens } = h.codeToTokens(code, { lang: grammar, theme: "github-dark-default", includeExplanation: true });
    lines = tokens.map((line) => {
      const out: { cls: string | null; text: string }[] = [];
      for (const token of line) {
        const scopes = token.explanation?.[0]?.scopes.map((s) => s.scopeName) ?? [];
        const cls = token.content.trim() === "" ? null : classify(scopes);
        const last = out[out.length - 1];
        if (last && last.cls === cls) {
          last.text += token.content;
        } else {
          out.push({ cls, text: token.content });
        }
      }
      return out.map(({ cls, text }): ElementContent =>
        cls ? ({ type: "element", tagName: "span", properties: { className: [cls] }, children: [{ type: "text", value: text }] } as Element) : { type: "text", value: text },
      );
    });
  }
  const children: ElementContent[] = [];
  lines.forEach((tokens, i) => {
    children.push({ type: "element", tagName: "span", properties: { className: ["line"] }, children: tokens });
    if (i < lines.length - 1) {
      children.push({ type: "text", value: "\n" });
    }
  });
  return children;
}
