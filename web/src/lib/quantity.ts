// CPU, memory and duration quantities, read exactly as the server reads them
// (crates/quark-model/src/resources.rs), so the browser refuses what the server would refuse and
// says it the same way. Each parser returns the value or an error sentence.

export type Parsed<T> = { ok: true; value: T } | { ok: false; error: string };

const ok = <T>(value: T): Parsed<T> => ({ ok: true, value });
const fail = <T>(error: string): Parsed<T> => ({ ok: false, error });

const U32_MAX = 4_294_967_295;

/** Millicores from "2", "0.5" or "500m". */
export function parseCpu(raw: string): Parsed<number> {
  const s = raw.trim();
  const bad = (why: string) => fail<number>(`CPU "${raw}" ${why}.`);
  if (!s) {
    return bad("is empty; use cores like 2 or 0.5, or millicores like 500m");
  }
  if (s.endsWith("m")) {
    const m = s.slice(0, -1);
    if (!/^\d+$/.test(m) || Number(m) > U32_MAX) {
      return bad("is not a whole number of millicores, like 500m");
    }
    return ok(Number(m));
  }
  if (!/^(\d+\.?\d*|\.\d+)$/.test(s)) {
    return bad("is not a number of cores (2, 0.5) or millicores (500m)");
  }
  const millis = Math.round(Number(s) * 1000);
  if (millis > U32_MAX) {
    return bad("is too large");
  }
  return ok(millis);
}

const KI = 1024;
const UNITS: Record<string, number> = {
  Ki: KI,
  Mi: KI ** 2,
  Gi: KI ** 3,
  Ti: KI ** 4,
  k: 1e3,
  K: 1e3,
  M: 1e6,
  G: 1e9,
  T: 1e12,
  MiB: KI ** 2,
  mib: KI ** 2,
  mi: KI ** 2,
  MB: KI ** 2,
  mb: KI ** 2,
  GiB: KI ** 3,
  gib: KI ** 3,
  gi: KI ** 3,
  GB: KI ** 3,
  gb: KI ** 3,
  g: KI ** 3,
};

/** Mebibytes from "512Mi", "8Gi" and the other spellings the server accepts. Rounds up. */
export function parseMemory(raw: string): Parsed<number> {
  const s = raw.trim();
  const bad = (why: string) => fail<number>(`Memory "${raw}" ${why}.`);
  if (!s) {
    return bad("is empty; use a size like 512Mi or 8Gi");
  }
  const split = s.search(/[^\d.]/);
  const number = split === -1 ? s : s.slice(0, split);
  const suffix = (split === -1 ? "" : s.slice(split)).trim();
  if (!/^(\d+\.?\d*|\.\d+)$/.test(number)) {
    return bad("is not a size like 512Mi or 8Gi");
  }
  const value = Number(number);
  let bytes: number;
  if (!suffix) {
    // A bare number is bytes, as in Kubernetes, and almost always a mistake in a spec.
    if (value > 0 && value < KI * KI) {
      return bad("has no unit and would be read as bytes; write 8Gi or 512Mi");
    }
    bytes = value;
  } else if (suffix in UNITS) {
    bytes = value * UNITS[suffix];
  } else {
    return bad("has an unknown unit; use Mi or Gi");
  }
  if (bytes > 1e18) {
    return bad("is too large");
  }
  return ok(Math.ceil(Math.ceil(bytes) / (KI * KI)));
}

const DURATION_UNITS: Record<string, number> = { s: 1, m: 60, h: 3600, d: 86_400, w: 604_800 };

/** Seconds from 90, "90s", "15m", "2h", "1d" or "1h30m". */
export function parseDuration(raw: string): Parsed<number> {
  const s = raw.trim();
  const bad = (why: string) => fail<number>(`Duration "${raw}" ${why}.`);
  if (!s) {
    return bad("is empty; use a duration like 30m, 2h or 1h30m");
  }
  if (/^\d+$/.test(s)) {
    return ok(Number(s));
  }
  let total = 0;
  let digits = "";
  let seenUnit = false;
  for (const c of s) {
    if (c >= "0" && c <= "9") {
      digits += c;
      continue;
    }
    if (c === " ") {
      continue;
    }
    const size = DURATION_UNITS[c];
    if (!size || !digits) {
      return bad("is not a duration like 30m, 2h or 1h30m");
    }
    total += Number(digits) * size;
    digits = "";
    seenUnit = true;
  }
  if (digits || !seenUnit) {
    return bad("is not a duration like 30m, 2h or 1h30m");
  }
  if (!Number.isSafeInteger(total)) {
    return bad("is too long");
  }
  return ok(total);
}

/** The canonical CPU string the server writes back: "2" or "1500m". */
export function formatCpuMillis(m: number): string {
  return m % 1000 === 0 ? String(m / 1000) : `${m}m`;
}

/** The canonical memory string: "8Gi" or "512Mi". */
export function formatMemoryMib(mib: number): string {
  return mib !== 0 && mib % 1024 === 0 ? `${mib / 1024}Gi` : `${mib}Mi`;
}

/** Cores as a number from a quantity the server sent ("1500m" → 1.5). Zero if unreadable. */
export function cores(q: string): number {
  const p = parseCpu(q);
  return p.ok ? p.value / 1000 : 0;
}

/** GiB as a number from a memory quantity ("512Mi" → 0.5). Zero if unreadable. */
export function gib(q: string): number {
  const p = parseMemory(q);
  return p.ok ? p.value / 1024 : 0;
}
