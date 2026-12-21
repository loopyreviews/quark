// One chart of a dashboard, drawn natively from `POST /metrics/query` with the kit's charts: a line
// chart over the page's range, or the latest values as a big figure, gauges, bars or a table. Each
// chart asks on its own, so a slow or broken query never holds up the rest.
import { useEffect, useRef, useState, type ReactNode } from "react";
import { isAbort } from "../../api/client.ts";
import { queryMetrics } from "../../api/endpoints.ts";
import type { Chart, DashboardTarget, MetricResult } from "../../api/types.ts";
import { clock, shortDate } from "../../lib/format.ts";
import { BarChart, TimeSeries } from "../../ui/charts.tsx";
import { Meter } from "../../ui/Meter.tsx";
import { Bone, ErrorLine } from "../../ui/page.tsx";
import { PartOff, isOff } from "../../ui/PartOff.tsx";
import { SortTable, type Column } from "../../ui/SortTable.tsx";
import { alignSeries, formatValue, lastValue, seriesName } from "./metrics.ts";

const COLORS = ["var(--series-2)", "var(--series-3)", "var(--series-4)", "var(--series-5)", "var(--series-6)", "var(--series-1)"];
const MAX_LINES = 6;

export interface Window {
  start: number;
  end: number;
  step: number;
}

function ChartHead({ title, aside }: { title: string; aside?: ReactNode }) {
  return (
    <div className="chart-head">
      <span className="chart-title">{title}</span>
      {aside}
    </div>
  );
}

function Body({ chart, data, win }: { chart: Chart; data: MetricResult; win: Window }) {
  const kind = chart.kind ?? "timeseries";
  const unit = chart.unit ?? "short";
  const fmt = (v: number) => formatValue(v, unit);
  const named = data.series.map((s, i) => ({ s, key: `${i}`, name: seriesName(s.labels, chart.legend) }));

  if (kind === "timeseries") {
    const values = alignSeries(
      named.map((n) => n.s),
      win.start,
      win.end,
      win.step,
    );
    // The busiest lines first; past six the chart says how many it left out.
    const ranked = named.map((n, i) => ({ ...n, values: values[i], peak: Math.max(0, ...values[i]) })).sort((a, b) => b.peak - a.peak);
    const shown = ranked.slice(0, MAX_LINES);
    const hidden = ranked.length - shown.length;
    const long = win.end - win.start > 2 * 86_400;
    return (
      <TimeSeries
        title={chart.title}
        aside={hidden > 0 ? <span className="soft">{hidden} more</span> : undefined}
        series={shown.map((n, i) => ({ key: n.key, label: n.name, color: COLORS[i % COLORS.length], values: n.values }))}
        start={win.start * 1000}
        step={win.step}
        format={fmt}
        formatTime={(ms) => {
          const iso = new Date(ms).toISOString();
          return long ? shortDate(iso) : clock(iso);
        }}
        height={200}
        empty="No data in this range."
        zeroIsData
      />
    );
  }

  if (!named.length) {
    return (
      <>
        <ChartHead title={chart.title} />
        <div className="chart-empty" style={{ height: kind === "stat" ? 64 : 120 }}>
          No data right now.
        </div>
      </>
    );
  }

  if (kind === "stat") {
    if (named.length === 1) {
      return (
        <>
          <ChartHead title={chart.title} />
          <div className="figure">{fmt(lastValue(named[0].s))}</div>
        </>
      );
    }
    return (
      <>
        <ChartHead title={chart.title} />
        <dl className="kv stat-list">
          {named.slice(0, 8).map((n) => (
            <div key={n.key} style={{ display: "contents" }}>
              <dt>{n.name}</dt>
              <dd>{fmt(lastValue(n.s))}</dd>
            </div>
          ))}
        </dl>
      </>
    );
  }

  if (kind === "gauge") {
    const full = unit === "percentunit" ? 1 : unit === "percent" ? 100 : Math.max(...named.map((n) => lastValue(n.s)).filter(Number.isFinite), 0) || 1;
    return (
      <>
        <ChartHead title={chart.title} />
        <div className="stack is-tight">
          {named.slice(0, 6).map((n, i) => {
            const v = lastValue(n.s);
            return (
              <Meter
                key={n.key}
                label={named.length > 1 ? n.name : null}
                aside={named.length > 1 ? fmt(v) : undefined}
                figure={named.length > 1 ? undefined : fmt(v)}
                segments={[{ label: n.name, value: Number.isFinite(v) ? v : 0, color: COLORS[i % COLORS.length] }]}
                scale={full}
                format={fmt}
                compact={named.length > 1}
              />
            );
          })}
        </div>
      </>
    );
  }

  if (kind === "bar") {
    return (
      <BarChart
        title={chart.title}
        bars={named.slice(0, 24).map((n, i) => ({ key: n.key, label: n.name, value: lastValue(n.s), color: COLORS[i % COLORS.length] }))}
        format={fmt}
        height={180}
        empty="No data right now."
      />
    );
  }

  // A table: one column per label that varies, then the value.
  const keys = [...new Set(named.flatMap((n) => Object.keys(n.s.labels)))].filter((k) => k !== "__name__" && new Set(named.map((n) => n.s.labels[k])).size > 1);
  const columns: Column<(typeof named)[number]>[] = [
    ...(keys.length
      ? keys.map((k, i) => ({ key: k, label: k, wide: i === 0, sort: (n: (typeof named)[number]) => n.s.labels[k] ?? "", render: (n: (typeof named)[number]) => n.s.labels[k] ?? "" }))
      : [{ key: "series", label: "Series", wide: true, sort: (n: (typeof named)[number]) => n.name, render: (n: (typeof named)[number]) => n.name }]),
    { key: "value", label: "Value", num: true, sort: (n) => lastValue(n.s), render: (n) => fmt(lastValue(n.s)) },
  ];
  return (
    <>
      <ChartHead title={chart.title} />
      <div className="chart-table">
        <SortTable label={chart.title} columns={columns} rows={named} rowKey={(n) => n.key} initial={{ key: "value", dir: "desc" }} />
      </div>
    </>
  );
}

/**
 * Loads on mount and whenever `deps` change, keeping the last answer on screen meanwhile so a
 * refresh never blanks the chart. (useResource clears its data on every change.)
 */
function useKeptQuery<T>(load: ((signal: AbortSignal) => Promise<T>) | null, deps: unknown[]) {
  const [data, setData] = useState<T | null>(null);
  const [error, setError] = useState<unknown>(null);
  const loader = useRef(load);
  loader.current = load;
  useEffect(() => {
    const fn = loader.current;
    if (!fn) {
      setData(null);
      setError(null);
      return;
    }
    const ctl = new AbortController();
    fn(ctl.signal).then(
      (v) => {
        if (!ctl.signal.aborted) {
          setData(v);
          setError(null);
        }
      },
      (e) => {
        if (!ctl.signal.aborted && !isAbort(e)) {
          setError(e);
        }
      },
    );
    return () => ctl.abort();
    // The caller's deps decide when to load again.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, deps);
  return { data, error };
}

/** A chart's card body: it asks for its data and draws it, with its own loading and error states. */
export function ChartView({ chart, target, win, tick }: { chart: Chart; target?: DashboardTarget; win: Window; tick: number }) {
  const instant = (chart.kind ?? "timeseries") !== "timeseries";
  const result = useKeptQuery(
    chart.query.trim()
      ? (signal) =>
          queryMetrics(
            instant ? { query: chart.query } : { query: chart.query, start: new Date(win.start * 1000).toISOString(), end: new Date(win.end * 1000).toISOString(), step: win.step },
            target ?? {},
            { signal },
          )
      : null,
    [chart.query, chart.kind, instant ? 0 : win.start, win.end, win.step, target?.job, target?.service, target?.pipeline, tick],
  );
  if (result.error) {
    return (
      <>
        <ChartHead title={chart.title || "Untitled"} />
        {isOff(result.error) ? <PartOff compact title="Metrics are off" error={result.error} /> : <ErrorLine error={result.error} />}
      </>
    );
  }
  if (!result.data) {
    return (
      <>
        <ChartHead title={chart.title || "Untitled"} />
        <Bone w="100%" h={(chart.kind ?? "timeseries") === "stat" ? 48 : 160} />
      </>
    );
  }
  return <Body chart={{ ...chart, title: chart.title || "Untitled" }} data={result.data} win={win} />;
}
