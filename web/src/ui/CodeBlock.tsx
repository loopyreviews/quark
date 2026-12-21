// A code block on the night pane with a Copy button that turns green. JSON gets a small tokenizer
// (keys, strings, numbers, literals); shell gets a prompt that is drawn but never copied. Nothing
// heavier is needed for the specs and commands the dashboard shows.
import { useState, type ReactNode } from "react";
import { copyText } from "./controls.tsx";
import { Icon } from "./icons/Icon.tsx";

export type CodeLang = "json" | "shell" | "text";

export interface Token {
  kind: "key" | "str" | "num" | "lit" | "punct" | "text";
  text: string;
}

const JSON_TOKEN = /("(?:[^"\\]|\\.)*")(\s*:)?|(-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?)|\b(true|false|null)\b|([{}[\],:])/g;

/** Splits JSON text into coloured tokens; whitespace and anything unexpected pass through as text. */
export function tokenizeJson(src: string): Token[] {
  const out: Token[] = [];
  let last = 0;
  JSON_TOKEN.lastIndex = 0;
  for (let m = JSON_TOKEN.exec(src); m; m = JSON_TOKEN.exec(src)) {
    if (m.index > last) {
      out.push({ kind: "text", text: src.slice(last, m.index) });
    }
    if (m[1] !== undefined) {
      if (m[2] !== undefined) {
        out.push({ kind: "key", text: m[1] }, { kind: "punct", text: m[2] });
      } else {
        out.push({ kind: "str", text: m[1] });
      }
    } else if (m[3] !== undefined) {
      out.push({ kind: "num", text: m[3] });
    } else if (m[4] !== undefined) {
      out.push({ kind: "lit", text: m[4] });
    } else {
      out.push({ kind: "punct", text: m[5] });
    }
    last = m.index + m[0].length;
  }
  if (last < src.length) {
    out.push({ kind: "text", text: src.slice(last) });
  }
  return out;
}

function render(code: string, lang: CodeLang): ReactNode {
  if (lang === "json") {
    return tokenizeJson(code).map((t, i) => (t.kind === "text" ? t.text : <span key={i} className={`tok-${t.kind}`}>{t.text}</span>));
  }
  if (lang === "shell") {
    return code.split("\n").map((line, i, all) => (
      <span key={i}>
        {line.startsWith("$ ") ? (
          <>
            <span className="tok-prompt">$ </span>
            {line.slice(2)}
          </>
        ) : (
          line
        )}
        {i < all.length - 1 ? "\n" : null}
      </span>
    ));
  }
  return code;
}

/** What Copy puts on the clipboard: the code without shell prompts. */
export function copyable(code: string, lang: CodeLang): string {
  return lang === "shell" ? code.replace(/^\$ /gm, "") : code;
}

export function CodeBlock({ code, lang = "text", copy = true, wrap, label, maxHeight }: { code: string; lang?: CodeLang; copy?: boolean; wrap?: boolean; label?: string; maxHeight?: number }) {
  const [done, setDone] = useState(false);
  return (
    <div className={`code ${wrap ? "is-wrap" : ""} ${copy ? "has-copy" : ""}`}>
      <pre className="mono" aria-label={label} style={maxHeight ? { maxHeight } : undefined} tabIndex={0}>
        <code>{render(code, lang)}</code>
      </pre>
      {copy ? (
        <button
          type="button"
          className={`night-btn code-copy ${done ? "is-done" : ""}`}
          aria-label={done ? "Copied" : "Copy"}
          onClick={async () => {
            await copyText(copyable(code, lang));
            setDone(true);
            window.setTimeout(() => setDone(false), 1600);
          }}
        >
          <Icon name={done ? "check" : "copy"} size={13} />
        </button>
      ) : null}
    </div>
  );
}
