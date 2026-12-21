import { describe, expect, it } from "vitest";
import { parseAfter, parseEnv, toSpec } from "../pages/NewJob.tsx";
import { niceScale } from "../ui/charts.tsx";
import { copyable, tokenizeJson } from "../ui/CodeBlock.tsx";
import { score } from "../ui/CommandPalette.tsx";
import { meterGeometry } from "../ui/Meter.tsx";
import { appendCapped } from "./logs.ts";
import { parseCpu, parseDuration, parseMemory } from "./quantity.ts";
import { joinWords, splitWords } from "./shell.ts";
import { imageError, nameError, newPasswordError, usernameError } from "./validation.ts";

describe("quantities", () => {
  it("reads CPU as the server does", () => {
    expect(parseCpu("2")).toEqual({ ok: true, value: 2000 });
    expect(parseCpu("0.5")).toEqual({ ok: true, value: 500 });
    expect(parseCpu("250m")).toEqual({ ok: true, value: 250 });
    expect(parseCpu("lots").ok).toBe(false);
    expect(parseCpu("").ok).toBe(false);
  });

  it("reads memory and refuses a bare number", () => {
    expect(parseMemory("16Gi")).toEqual({ ok: true, value: 16 * 1024 });
    expect(parseMemory("512Mi")).toEqual({ ok: true, value: 512 });
    const bare = parseMemory("16");
    expect(bare.ok).toBe(false);
    expect(!bare.ok && bare.error).toMatch(/no unit/);
  });

  it("reads durations", () => {
    expect(parseDuration("90m")).toEqual({ ok: true, value: 5400 });
    expect(parseDuration("1h30m")).toEqual({ ok: true, value: 5400 });
    expect(parseDuration("soon").ok).toBe(false);
  });
});

describe("command lines", () => {
  it("splits like a shell and joins back", () => {
    expect(splitWords(`python train.py --name "big run" 'a b' c\\ d`)).toEqual({ ok: true, words: ["python", "train.py", "--name", "big run", "a b", "c d"] });
    expect(splitWords(`echo "open`)).toEqual({ ok: false, error: "Close the double quote." });
    const words = ["sh", "-c", "echo 'hi there'"];
    const again = splitWords(joinWords(words));
    expect(again).toEqual({ ok: true, words });
  });
});

describe("validation", () => {
  it("mirrors the server's rules", () => {
    expect(usernameError("ada")).toBeNull();
    expect(usernameError("Ada")).not.toBeNull();
    expect(usernameError("admin")).not.toBeNull();
    expect(nameError("Name", "train-resnet")).toBeNull();
    expect(nameError("Name", "Train ResNet")).not.toBeNull();
    expect(imageError("registry.example.com/ada/trainer:1.4")).toBeNull();
    expect(imageError("ada trainer")).not.toBeNull();
    expect(newPasswordError("short")).not.toBeNull();
    expect(newPasswordError("long-enough-password")).toBeNull();
  });
});

describe("the submit form's request", () => {
  const base = { name: "train", image: "ada/train:1", command: "python train.py", cpu: "2", memory: "4Gi", gpu: "0", workers: "1", max_runtime: "", priority: "normal" as const, retries: "0", env: "", after: "", volumes: [] };

  it("builds the spec, leaving out what is unset", () => {
    expect(toSpec(base)).toEqual({ name: "train", image: "ada/train:1", command: ["python", "train.py"], resources: { cpu: "2", memory: "4Gi", gpu: 0 }, workers: 1, priority: "normal" });
    const full = toSpec({ ...base, max_runtime: "6h", retries: "2", env: "A=1\n# note\nB=x=y", after: "j-1, j-2" });
    expect(full?.max_runtime).toBe("6h");
    expect(full?.retries).toBe(2);
    expect(full?.env).toEqual({ A: "1", B: "x=y" });
    expect(full?.after).toEqual(["j-1", "j-2"]);
  });

  it("sends what is mounted, with a size only for a volume that is to be made", () => {
    const spec = toSpec({
      ...base,
      volumes: [
        { id: "a", name: "datasets", path: " /data ", size: "", read_only: true, fresh: false },
        { id: "b", name: "checkpoints", path: "/ckpt", size: "20Gi", read_only: false, fresh: true },
      ],
    });
    expect(spec?.volumes).toEqual([
      { name: "datasets", path: "/data", read_only: true },
      { name: "checkpoints", path: "/ckpt", size: "20Gi" },
    ]);
  });

  it("refuses a form with a wrong field", () => {
    expect(toSpec({ ...base, memory: "4" })).toBeNull();
    expect(toSpec({ ...base, command: `"open` })).toBeNull();
  });

  it("reads environment lines with errors that say which line", () => {
    expect(parseEnv("NOEQUALS")).toEqual({ ok: false, error: "Line 1 needs the form NAME=value." });
    expect(parseEnv("A=1\nA=2")).toEqual({ ok: false, error: "A is set more than once." });
    expect(parseEnv("\n9X=1").ok).toBe(false);
    expect(parseAfter(" a  b,c ")).toEqual(["a", "b", "c"]);
  });
});

describe("kit helpers", () => {
  it("scales a meter past its limit and marks the limit", () => {
    const under = meterGeometry([{ label: "Used", value: 50, color: "" }], 100);
    expect(under).toMatchObject({ shares: [0.5], tick: null, over: false });
    const over = meterGeometry([{ label: "Used", value: 120, color: "" }, { label: "Reserved", value: 30, color: "" }], 100);
    expect(over.shares).toEqual([0.8, 0.2]);
    expect(over.tick).toBeCloseTo(2 / 3);
    expect(over.over).toBe(true);
  });

  it("rounds chart axes", () => {
    expect(niceScale(247)).toEqual({ max: 300, ticks: [0, 100, 200, 300] });
    expect(niceScale(0).max).toBe(1);
    expect(niceScale(9).ticks).toEqual([0, 2.5, 5, 7.5, 10]);
  });

  it("colours JSON and copies shell without prompts", () => {
    const kinds = tokenizeJson('{"a": 1, "b": [true, "x"]}').map((t) => t.kind);
    expect(kinds).toEqual(["punct", "key", "punct", "text", "num", "punct", "text", "key", "punct", "text", "punct", "lit", "punct", "text", "str", "punct", "punct"]);
    expect(copyable("$ quark login\n$ quark run", "shell")).toBe("quark login\nquark run");
  });

  it("ranks palette commands", () => {
    const c = { title: "New job", group: "Actions", keywords: "submit run" };
    expect(score(c, "new")).toBe(4);
    expect(score(c, "job")).toBe(3);
    expect(score(c, "submit")).toBe(1);
    expect(score(c, "zebra")).toBe(0);
  });

  it("keeps the newest log lines past the cap", () => {
    expect(appendCapped(["a"], ["b"], 5, 3)).toEqual({ lines: ["a", "b"], trimmed: false });
    expect(appendCapped(["a", "b", "c", "d"], ["e", "f"], 5, 3)).toEqual({ lines: ["d", "e", "f"], trimmed: true });
  });
});
