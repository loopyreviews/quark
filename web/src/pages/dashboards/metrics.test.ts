import { describe, expect, it } from "vitest";
import { alignSeries, chartSpan, formatValue, grafanaQuery, lastKnownQuery, lastValue, latestIn, rangeWindow, runOf, runWindow, seriesName, wholeQuery } from "./metrics.ts";

describe("formatValue", () => {
  it("writes each unit", () => {
    expect(formatValue(1234, "short")).toBe("1.23K");
    expect(formatValue(12, "short")).toBe("12");
    expect(formatValue(0.256, "percentunit")).toBe("25.6%");
    expect(formatValue(42, "percent")).toBe("42%");
    expect(formatValue(3 * 1024 ** 3, "bytes")).toBe("3 GiB");
    expect(formatValue(1500, "decbytes")).toBe("1.5 kB");
    expect(formatValue(2048, "Bps")).toBe("2 KiB/s");
    expect(formatValue(0.25, "s")).toBe("250 ms");
    expect(formatValue(90, "s")).toBe("1.5 min");
    expect(formatValue(250, "ms")).toBe("250 ms");
    expect(formatValue(1, "cores")).toBe("1 core");
    expect(formatValue(2.5, "cores")).toBe("2.5 cores");
    expect(formatValue(1200, "reqps")).toBe("1.2K req/s");
    expect(formatValue(3.5, "reqps")).toBe("3.5 req/s");
    expect(formatValue(0.1234567, "none")).toBe("0.123457");
  });

  it("copes with odd values and unknown units", () => {
    expect(formatValue(NaN, "s")).toBe("–");
    expect(formatValue(Infinity)).toBe("∞");
    expect(formatValue(-2048, "bytes")).toBe("-2 KiB");
    expect(formatValue(7, "furlongs")).toBe("7");
  });
});

describe("seriesName", () => {
  it("fills a legend template", () => {
    expect(seriesName({ worker: "0", pod: "p" }, "worker {{worker}}")).toBe("worker 0");
    expect(seriesName({ worker: "0" }, "{{ worker }}/{{missing}}")).toBe("0/");
  });

  it("writes labels as a selector without a template", () => {
    expect(seriesName({ __name__: "up", job: "quark", a: "1" })).toBe('up{a="1", job="quark"}');
    expect(seriesName({ job: "quark" })).toBe('{job="quark"}');
    expect(seriesName({ __name__: "up" })).toBe("up");
    expect(seriesName({})).toBe("value");
  });
});

describe("alignSeries", () => {
  it("lays points on the grid and leaves the steps without one empty", () => {
    const s = [{ labels: {}, points: [[100, 1], [130, 3], [999, 9]] as [number, number][] }];
    expect(alignSeries(s, 100, 130, 10)).toEqual([[1, null, null, 3]]);
    // A zero that was measured is a reading, not a gap.
    expect(alignSeries([{ labels: {}, points: [[110, 0]] }], 100, 120, 10)).toEqual([[null, 0, null]]);
  });

  it("takes the last point", () => {
    expect(lastValue({ labels: {}, points: [[1, 2], [2, 5]] })).toBe(5);
    expect(Number.isNaN(lastValue({ labels: {}, points: [] }))).toBe(true);
  });
});

describe("rangeWindow", () => {
  it("rounds to the step", () => {
    const w = rangeWindow("1h", 1_000_007_000);
    expect(w.step).toBe(15);
    expect(w.end % 15).toBe(0);
    expect(w.end - w.start).toBe(3600);
    expect(rangeWindow("7d", 0).step).toBe(2520);
  });

  it("spans half the row by default", () => {
    expect(chartSpan()).toBe(12);
    expect(chartSpan(24)).toBe(24);
    expect(chartSpan(40)).toBe(12);
  });
});

describe("lastKnownQuery", () => {
  it("reads a bare selector straight from its samples", () => {
    expect(lastKnownQuery('eval_accuracy{quark_pipeline="$pipeline"}', 3600)).toBe('last_over_time(eval_accuracy{quark_pipeline="$pipeline"}[3600s])');
    expect(lastKnownQuery(" train_step ", 90.2)).toBe("last_over_time(train_step[91s])");
    expect(lastKnownQuery('{quark_id="$job"}', 5)).toBe('last_over_time({quark_id="$job"}[15s])');
  });

  it("evaluates anything else along the span", () => {
    expect(lastKnownQuery('rate(pod_cpu_usage_seconds_total{quark_id="$job"}[5m])', 600)).toBe('last_over_time((rate(pod_cpu_usage_seconds_total{quark_id="$job"}[5m]))[600s:15s])');
    // Coarser across a long range, so a month is still a few thousand evaluations.
    expect(lastKnownQuery("sum(up)", 30 * 86_400)).toBe("last_over_time((sum(up))[2592000s:900s])");
    // A selector with a modifier, or a brace inside a value, is not taken for a bare one.
    expect(lastKnownQuery("up offset 5m", 60)).toBe("last_over_time((up offset 5m)[60s:15s])");
    expect(lastKnownQuery('up{a="}"}', 60)).toBe('last_over_time((up{a="}"})[60s:15s])');
  });
});

describe("wholeQuery", () => {
  it("reads a bare selector's last values from its samples", () => {
    expect(wholeQuery('train_step{quark_pipeline="$pipeline"}', 600)).toBe('last_over_time(train_step{quark_pipeline="$pipeline"}[600s])');
  });

  it("joins anything else as it is now with what it last was", () => {
    expect(wholeQuery("sum by (pod) (rate(x[1m]))", 600)).toBe("(sum by (pod) (rate(x[1m]))) or last_over_time((sum by (pod) (rate(x[1m])))[600s:15s])");
  });
});

describe("latestIn", () => {
  const KNOWN = "last_over_time(train_step[600s])";
  // A server that answers each query with the series it is given, or refuses it.
  const server = (answers: Record<string, string[] | Error>) => {
    const asked: string[] = [];
    const ask = async (query: string) => {
      asked.push(query);
      const a = answers[query];
      if (a instanceof Error) {
        throw a;
      }
      return { series: a ?? [] };
    };
    return { asked, ask };
  };
  const refused = new Error("not a set of series");
  const unreadable = (e: unknown) => e === refused;

  it("reads a run as a whole: every series' last value in it", async () => {
    const s = server({ train_step: ["running"], [KNOWN]: ["over", "running"] });
    expect(await latestIn(s.ask, "train_step", 600, true, unreadable)).toEqual({ series: ["over", "running"] });
    expect(s.asked).toEqual([KNOWN]);
  });

  it("reads any other window at its end, and back into it only when nothing reports", async () => {
    const live = server({ train_step: ["running"], [KNOWN]: ["over", "running"] });
    expect(await latestIn(live.ask, "train_step", 600, false, unreadable)).toEqual({ series: ["running"] });
    expect(live.asked).toEqual(["train_step"]);
    const over = server({ [KNOWN]: ["over"] });
    expect(await latestIn(over.ask, "train_step", 600, false, unreadable)).toEqual({ series: ["over"] });
    expect(over.asked).toEqual(["train_step", KNOWN]);
  });

  it("asks a bare number as it is, having no history to read back", async () => {
    const whole = server({ "1 + 1": ["2"], "(1 + 1) or last_over_time((1 + 1)[600s:15s])": refused });
    expect(await latestIn(whole.ask, "1 + 1", 600, true, unreadable)).toEqual({ series: ["2"] });
    const empty = server({ "time() < 0": [], "last_over_time((time() < 0)[600s:15s])": refused });
    expect(await latestIn(empty.ask, "time() < 0", 600, false, unreadable)).toEqual({ series: [] });
  });

  it("passes on any other failure", async () => {
    const down = new Error("metrics are off");
    await expect(latestIn(server({ [KNOWN]: down }).ask, "train_step", 600, true, unreadable)).rejects.toBe(down);
    await expect(latestIn(server({ train_step: [], [KNOWN]: down }).ask, "train_step", 600, false, unreadable)).rejects.toBe(down);
    await expect(latestIn(server({ train_step: down }).ask, "train_step", 600, false, unreadable)).rejects.toBe(down);
  });
});

describe("runOf", () => {
  const at = (s: number) => new Date(s * 1000).toISOString();

  it("is from the first start to the last end", () => {
    expect(
      runOf([
        { state: "succeeded", started_at: at(100), finished_at: at(160) },
        { state: "failed", started_at: at(170), finished_at: at(400) },
        // Cancelled before it started: it ended, and never ran.
        { state: "cancelled", finished_at: at(405) },
      ]),
    ).toEqual({ start: 100, end: 405 });
  });

  it("is open while anything has yet to finish, and nothing before a start", () => {
    expect(runOf([{ state: "succeeded", started_at: at(100), finished_at: at(160) }, { state: "queued" }])).toEqual({ start: 100, end: null });
    expect(runOf([{ state: "running", started_at: at(100) }])).toEqual({ start: 100, end: null });
    expect(runOf([{ state: "queued" }, { state: "starting" }])).toBeNull();
    expect(runOf([])).toBeNull();
  });
});

describe("runWindow", () => {
  it("holds a short run on the finest grid, with room for its last readings", () => {
    // 39 seconds of training: every scrape is a point, and the window ends after the run does.
    const w = runWindow({ start: 1_000_003, end: 1_000_042 }, 0);
    expect(w).toEqual({ start: 999_975, end: 1_000_080, step: 15 });
  });

  it("keeps about two hundred points across a long one", () => {
    const w = runWindow({ start: 0, end: 86_400 }, 0);
    expect(w.step).toBe(432);
    expect(w.start).toBe(-432);
    expect(w.end).toBe(86_400 + 2 * 432);
  });

  it("ends now while the run is under way", () => {
    const w = runWindow({ start: 1000, end: null }, 4_600_000);
    expect(w.step).toBe(18);
    expect(w.end).toBe(4608);
    expect(w.start).toBe(972);
    // A clock behind the server's start never turns the window inside out.
    expect(runWindow({ start: 1000, end: null }, 0).end).toBeGreaterThan(runWindow({ start: 1000, end: null }, 0).start);
  });
});

describe("grafanaQuery", () => {
  const win = { start: 999_975, end: 1_000_080 };
  const base = { run: null, win, refresh: null, tick: 0, theme: "light" as const };

  it("asks for a range that ends now as one, and hides Grafana's own pickers", () => {
    expect(grafanaQuery({ ...base, range: "6h" })).toBe("&_dash.hideTimePicker=true&theme=light&from=now-6h&to=now&_=0");
    expect(grafanaQuery({ ...base, range: "30d", theme: "dark" })).toContain("&theme=dark&from=now-30d&to=now");
  });

  it("follows a run from its start, and to its end once it is over", () => {
    const going = grafanaQuery({ ...base, range: "run", run: { start: 1_000_003, end: null }, refresh: "30s" });
    expect(going).toBe("&_dash.hideTimePicker=true&theme=light&from=999975000&to=now&refresh=30s");
    const over = grafanaQuery({ ...base, range: "run", run: { start: 1_000_003, end: 1_000_042 } });
    expect(over).toBe("&_dash.hideTimePicker=true&theme=light&from=999975000&to=1000080000&_=0");
  });

  it("looks again on a tick only when Grafana is not refreshing by itself", () => {
    expect(grafanaQuery({ ...base, range: "1h", tick: 3 })).toMatch(/&_=3$/);
    expect(grafanaQuery({ ...base, range: "1h", tick: 3, refresh: "1m" })).toMatch(/&refresh=1m$/);
  });

  it("falls back to six hours for a run that has not started", () => {
    expect(grafanaQuery({ ...base, range: "run" })).toContain("&from=now-6h&to=now");
  });
});
