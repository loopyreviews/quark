// A small ANSI SGR parser for job logs. Programs colour their output with escape codes; the log
// viewer draws those colours and strips every other control sequence (cursor moves, title sets),
// which mean nothing in a scrolled log.

/** A run of text with one style. Colours are CSS colour strings. */
export interface AnsiSpan {
  text: string;
  fg?: string;
  bg?: string;
  bold?: boolean;
  dim?: boolean;
  italic?: boolean;
  underline?: boolean;
}

// The 16 basic colours, lifted for the night pane: the terminal defaults (pure #00f blue) are
// unreadable on a near-black ground.
const BASIC = [
  "#6f746c", // black: drawn as the faint ink, or it would vanish
  "#ec776b",
  "#9fd27a",
  "#f1bd50",
  "#6aa6f0",
  "#c59af0",
  "#6cc8f5",
  "#d6d6d3",
  "#989997", // bright black
  "#ff9a8f",
  "#b8e597",
  "#ffd47a",
  "#94c0ff",
  "#dab8ff",
  "#93dcff",
  "#ffffff",
];

function xterm256(n: number): string | undefined {
  if (n < 0 || n > 255) {
    return undefined;
  }
  if (n < 16) {
    return BASIC[n];
  }
  if (n >= 232) {
    const v = 8 + (n - 232) * 10;
    return `rgb(${v},${v},${v})`;
  }
  const i = n - 16;
  const level = (c: number) => (c === 0 ? 0 : 55 + c * 40);
  return `rgb(${level(Math.floor(i / 36))},${level(Math.floor(i / 6) % 6)},${level(i % 6)})`;
}

type Style = Omit<AnsiSpan, "text">;

/** Reads an extended colour (`38;5;n` or `38;2;r;g;b`) starting at `codes[i]`; returns the colour and the next index. */
function extended(codes: number[], i: number): [string | undefined, number] {
  const mode = codes[i + 1];
  if (mode === 5) {
    return [xterm256(codes[i + 2] ?? -1), i + 3];
  }
  if (mode === 2) {
    const [r, g, b] = [codes[i + 2], codes[i + 3], codes[i + 4]];
    if ([r, g, b].every((c) => c !== undefined && c >= 0 && c <= 255)) {
      return [`rgb(${r},${g},${b})`, i + 5];
    }
    return [undefined, i + 5];
  }
  return [undefined, i + 1];
}

function apply(style: Style, params: string): Style {
  const codes = params === "" ? [0] : params.split(";").map((p) => (p === "" ? 0 : Number(p)));
  let s = { ...style };
  for (let i = 0; i < codes.length; ) {
    const c = codes[i];
    if (c === 0) {
      s = {};
    } else if (c === 1) {
      s.bold = true;
    } else if (c === 2) {
      s.dim = true;
    } else if (c === 3) {
      s.italic = true;
    } else if (c === 4) {
      s.underline = true;
    } else if (c === 22) {
      s.bold = false;
      s.dim = false;
    } else if (c === 23) {
      s.italic = false;
    } else if (c === 24) {
      s.underline = false;
    } else if (c >= 30 && c <= 37) {
      s.fg = BASIC[c - 30];
    } else if (c >= 90 && c <= 97) {
      s.fg = BASIC[c - 90 + 8];
    } else if (c === 39) {
      s.fg = undefined;
    } else if (c >= 40 && c <= 47) {
      s.bg = BASIC[c - 40];
    } else if (c >= 100 && c <= 107) {
      s.bg = BASIC[c - 100 + 8];
    } else if (c === 49) {
      s.bg = undefined;
    } else if (c === 38 || c === 48) {
      const [color, next] = extended(codes, i);
      if (c === 38) {
        s.fg = color;
      } else {
        s.bg = color;
      }
      i = next;
      continue;
    }
    i += 1;
  }
  return s;
}

// CSI sequences (ESC [ params final), OSC sequences (ESC ] ... BEL or ST), and lone two-byte escapes.
// eslint-disable-next-line no-control-regex
const ESCAPE = /\x1b\[([0-9;?]*)([@-~])|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b[@-Z\\-_]/g;

/**
 * Splits one log line into styled spans. `state` carries the style across lines, because a program
 * may set a colour on one line and reset it several lines later; pass the returned state to the
 * next call.
 */
export function parseAnsi(line: string, state: Style = {}): { spans: AnsiSpan[]; state: Style } {
  // A carriage return redraws the line (progress bars): only what comes after the last one shows.
  const cr = line.lastIndexOf("\r");
  const input = cr >= 0 && cr < line.length - 1 ? line.slice(cr + 1) : line.replace(/\r$/, "");
  const spans: AnsiSpan[] = [];
  let style = state;
  let last = 0;
  const push = (text: string) => {
    if (!text) {
      return;
    }
    const prev = spans[spans.length - 1];
    if (prev && sameStyle(prev, style)) {
      prev.text += text;
    } else {
      spans.push({ text, ...clean(style) });
    }
  };
  ESCAPE.lastIndex = 0;
  for (let m = ESCAPE.exec(input); m; m = ESCAPE.exec(input)) {
    push(input.slice(last, m.index));
    if (m[2] === "m") {
      style = apply(style, m[1]);
    }
    last = m.index + m[0].length;
  }
  // Other control characters (bell, backspace) would draw as boxes.
  // eslint-disable-next-line no-control-regex
  push(input.slice(last).replace(/[\x00-\x08\x0b-\x1f\x7f]/g, ""));
  return { spans, state: style };
}

function clean(s: Style): Style {
  const out: Style = {};
  for (const k of Object.keys(s) as (keyof Style)[]) {
    if (s[k]) {
      (out as Record<string, unknown>)[k] = s[k];
    }
  }
  return out;
}

function sameStyle(a: Style, b: Style): boolean {
  const x = clean(a);
  const y = clean(b);
  return x.fg === y.fg && x.bg === y.bg && !!x.bold === !!y.bold && !!x.dim === !!y.dim && !!x.italic === !!y.italic && !!x.underline === !!y.underline;
}

/** The line's text without any escape codes: what search matches and what Copy puts on the clipboard. */
export function stripAnsi(line: string): string {
  return parseAnsi(line).spans.map((s) => s.text).join("");
}
