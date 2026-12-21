// Splitting a command line typed in a form into the argument list a spec wants, the way a POSIX
// shell would for the simple cases people type: spaces separate words, single quotes keep
// everything literal, double quotes keep spaces and allow \" and \\, a backslash escapes the
// next character outside quotes. No variables, globs or pipes: the job runs the words as given.

export type Split = { ok: true; words: string[] } | { ok: false; error: string };

export function splitWords(input: string): Split {
  const words: string[] = [];
  let cur = "";
  let inWord = false;
  let quote: "'" | '"' | null = null;
  for (let i = 0; i < input.length; i++) {
    const c = input[i];
    if (quote === "'") {
      if (c === "'") {
        quote = null;
      } else {
        cur += c;
      }
      continue;
    }
    if (quote === '"') {
      if (c === '"') {
        quote = null;
      } else if (c === "\\" && (input[i + 1] === '"' || input[i + 1] === "\\")) {
        cur += input[++i];
      } else {
        cur += c;
      }
      continue;
    }
    if (c === "'" || c === '"') {
      quote = c;
      inWord = true;
    } else if (c === "\\") {
      if (i + 1 < input.length) {
        cur += input[++i];
        inWord = true;
      }
    } else if (/\s/.test(c)) {
      if (inWord) {
        words.push(cur);
        cur = "";
        inWord = false;
      }
    } else {
      cur += c;
      inWord = true;
    }
  }
  if (quote) {
    return { ok: false, error: `Close the ${quote === "'" ? "single" : "double"} quote.` };
  }
  if (inWord) {
    words.push(cur);
  }
  return { ok: true, words };
}

/** Joins words back into a line that `splitWords` reads as the same list. */
export function joinWords(words: string[]): string {
  return words.map((w) => (w && /^[A-Za-z0-9_@%+=:,./-]+$/.test(w) ? w : `'${w.replace(/'/g, `'\\''`)}'`)).join(" ");
}
