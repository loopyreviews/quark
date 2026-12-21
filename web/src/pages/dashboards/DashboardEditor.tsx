// Making and changing a dashboard from a short form: its name, title and target, then each chart's
// title, query, kind, unit, legend and width, with a live preview of each chart as its query is
// typed. New dashboards can start from a copy (`?from=<id>`) or from the explorer (`?query=`).
import { useEffect, useMemo, useRef, useState } from "react";
import { ApiError, newIdempotencyKey } from "../../api/client.ts";
import { createDashboard, getDashboard, putDashboard } from "../../api/endpoints.ts";
import type { Chart } from "../../api/types.ts";
import { useResource } from "../../lib/resource.ts";
import { navigate, paths, useLocation } from "../../router.ts";
import { useInfo } from "../../session.tsx";
import { useTitle } from "../../shell/frame.tsx";
import { Button, IconButton } from "../../ui/controls.tsx";
import { Picker, Segmented, TextArea, TextField } from "../../ui/fields.tsx";
import { afterPress, sortViolations } from "../../ui/form.ts";
import { Bone, Card, EmptyState, ErrorLine, ErrorState, Page, PageHeader, Section, SettingRow, Settings } from "../../ui/page.tsx";
import { isOff } from "../../ui/PartOff.tsx";
import { ChartView } from "./ChartView.tsx";
import { UNITS, rangeWindow } from "./metrics.ts";
import { MetricsOff, useCanEdit } from "./parts.tsx";
import { KIND_OPTIONS, MAX_CHARTS, blankChart, draftOf, draftProblems, emptyDraft, specOf, targetFrom, type Draft, type TargetKind } from "./spec.ts";

const WIDTHS = [
  { value: "8", label: "Third" },
  { value: "12", label: "Half" },
  { value: "16", label: "Two thirds" },
  { value: "24", label: "Full" },
];

const TARGET_HINT: Record<TargetKind, string> = {
  none: "",
  job: "A job id or name, such as nightly-eval",
  service: "A service id or name, such as model-api",
  pipeline: "A pipeline name, such as nightly",
};

/** The value after it has stopped changing for `ms`. */
function useSettled<T>(value: T, ms: number): T {
  const [settled, setSettled] = useState(value);
  useEffect(() => {
    const t = window.setTimeout(() => setSettled(value), ms);
    return () => window.clearTimeout(t);
  }, [value, ms]);
  return settled;
}

function Preview({ chart, draft }: { chart: Chart; draft: Draft }) {
  const settled = useSettled(chart, 600);
  const target = useSettled(targetFrom(draft), 600);
  const win = useMemo(() => rangeWindow("6h", Date.now()), []);
  if (!settled.query.trim()) {
    return <div className="chart-empty preview-empty">Type a query to see it here.</div>;
  }
  return <ChartView chart={{ ...settled, title: settled.title || "Preview" }} target={target} win={win} tick={0} />;
}

function ChartForm({
  chart,
  index,
  count,
  draft,
  error,
  onBlur,
  onChange,
  onMove,
  onRemove,
}: {
  chart: Chart;
  index: number;
  count: number;
  draft: Draft;
  error: (field: string) => string | null;
  onBlur: (field: string) => void;
  onChange: (c: Chart) => void;
  onMove: (by: number) => void;
  onRemove: () => void;
}) {
  const f = (k: string) => `charts[${index}].${k}`;
  const width = String(chart.width ?? 12);
  return (
    <Card>
      <div className="card-pad chart-form">
        <div className="chart-form-fields">
          <div className="chart-form-line">
            <TextField label="Title" placeholder="Loss" value={chart.title} onChange={(v) => onChange({ ...chart, title: v })} onBlur={() => onBlur(f("title"))} error={error(f("title"))} />
            <span className="chart-form-tools">
              <IconButton small icon="arrow-up" label="Move up" disabled={index === 0} onClick={() => onMove(-1)} />
              <IconButton small icon="arrow-down" label="Move down" disabled={index === count - 1} onClick={() => onMove(1)} />
              <IconButton small icon="trash" label="Remove" disabled={count === 1} onClick={onRemove} />
            </span>
          </div>
          <TextArea
            label="Query"
            mono
            rows={3}
            placeholder={'avg by (worker) (train_loss{quark_id="$job"})'}
            value={chart.query}
            onChange={(v) => onChange({ ...chart, query: v })}
            onBlur={() => onBlur(f("query"))}
            error={error(f("query"))}
          />
          <div className="grid-2 is-tight">
            <Picker label="Kind" showLabel value={chart.kind ?? "timeseries"} options={KIND_OPTIONS} onChange={(v) => onChange({ ...chart, kind: v })} />
            <Picker label="Unit" showLabel searchable value={chart.unit || "short"} options={UNITS} onChange={(v) => onChange({ ...chart, unit: v })} />
          </div>
          <TextField label="Legend" placeholder="worker {{worker}}" mono value={chart.legend ?? ""} onChange={(v) => onChange({ ...chart, legend: v })} />
          <div className="field">
            <span className="field-label">Width</span>
            <Segmented block quiet label="Width" value={WIDTHS.some((w) => w.value === width) ? width : "12"} options={WIDTHS} onChange={(v) => onChange({ ...chart, width: Number(v) })} />
            {error(f("width")) ? <span className="field-error">{error(f("width"))}</span> : null}
          </div>
        </div>
        <div className="chart-form-preview">
          <Preview chart={chart} draft={draft} />
        </div>
      </div>
    </Card>
  );
}

function Editor({ id, initial }: { id?: string; initial: Draft }) {
  const [draft, setDraft] = useState<Draft>(initial);
  const [touched, setTouched] = useState<Set<string>>(new Set());
  const [tried, setTried] = useState(false);
  const [server, setServer] = useState<{ fields: Record<string, string>; line: string | null }>({ fields: {}, line: null });
  const [busy, setBusy] = useState(false);
  const key = useRef(newIdempotencyKey());
  const problems = useMemo(() => draftProblems(draft), [draft]);
  const valid = Object.keys(problems).length === 0;
  const error = (field: string): string | null => {
    const p = problems[field];
    if (p && (tried || touched.has(field))) {
      return p;
    }
    return p ? null : (server.fields[field] ?? null);
  };
  const blur = (field: string) => void afterPress(() => setTouched((t) => (t.has(field) ? t : new Set(t).add(field))));
  const update = (next: Partial<Draft>) => {
    setDraft((d) => ({ ...d, ...next }));
    setServer((s) => ({ ...s, fields: {} }));
  };
  const setChart = (i: number, c: Chart) => update({ charts: draft.charts.map((x, k) => (k === i ? c : x)) });

  const save = async () => {
    setTried(true);
    if (!valid || busy) {
      return;
    }
    setBusy(true);
    setServer({ fields: {}, line: null });
    try {
      const spec = specOf(draft);
      const d = id ? await putDashboard(id, spec) : await createDashboard(spec, key.current);
      navigate(paths.dashboard(d.id), { replace: true });
    } catch (e) {
      if (e instanceof ApiError && e.violations.length) {
        const paths = [...Object.keys(problems), "name", "title", "target", "charts", ...draft.charts.flatMap((_, i) => ["title", "query", "width"].map((k) => `charts[${i}].${k}`))];
        const { fields, rest } = sortViolations(e.violations, paths);
        // `target.job` and the like belong under the target field.
        setServer({ fields: fields as Record<string, string>, line: rest.length ? rest.join(" ") : null });
      } else {
        setServer({ fields: {}, line: e instanceof ApiError ? `${e.message}${e.hint ? ` ${e.hint}` : ""}` : String(e) });
      }
    } finally {
      setBusy(false);
    }
  };

  const back = id ? paths.dashboard(id) : paths.dashboards();
  return (
    <Page>
      <PageHeader title={id ? `Edit ${initial.title || initial.name}` : "New dashboard"} back={{ href: back, label: "Back" }}>
        <Button onClick={() => navigate(back)} disabled={busy}>
          Cancel
        </Button>
        <Button tone="primary" icon="check" busy={busy} disabled={tried && !valid} onClick={() => void save()}>
          {id ? "Save" : "Create"}
        </Button>
      </PageHeader>
      <Card>
        <Settings>
          <SettingRow name="Name" why="Lowercase letters, numbers and hyphens.">
            <TextField aria-label="Name" mono placeholder="training-overview" value={draft.name} onChange={(v) => update({ name: v })} onBlur={() => blur("name")} error={error("name")} />
          </SettingRow>
          <SettingRow name="Title">
            <TextField aria-label="Title" placeholder={draft.name || "Training overview"} value={draft.title} onChange={(v) => update({ title: v })} />
          </SettingRow>
          <SettingRow name="Target" why="What $job, $service or $pipeline stand for in the queries." top>
            <div className="stack is-tight">
              <Segmented
                block
                quiet
                label="Target"
                value={draft.targetKind}
                onChange={(v) => update({ targetKind: v })}
                options={[
                  { value: "none", label: "None" },
                  { value: "job", label: "Job" },
                  { value: "service", label: "Service" },
                  { value: "pipeline", label: "Pipeline" },
                ]}
              />
              {draft.targetKind !== "none" ? (
                <TextField aria-label={`Target ${draft.targetKind}`} mono placeholder={TARGET_HINT[draft.targetKind]} value={draft.target} onChange={(v) => update({ target: v })} onBlur={() => blur("target")} error={error("target")} />
              ) : null}
            </div>
          </SettingRow>
        </Settings>
      </Card>
      <Section title="Charts">
        <div className="stack">
          {draft.charts.map((c, i) => (
            <ChartForm
              key={i}
              chart={c}
              index={i}
              count={draft.charts.length}
              draft={draft}
              error={error}
              onBlur={blur}
              onChange={(next) => setChart(i, next)}
              onMove={(by) => {
                const list = [...draft.charts];
                const [x] = list.splice(i, 1);
                list.splice(i + by, 0, x);
                update({ charts: list });
              }}
              onRemove={() => update({ charts: draft.charts.filter((_, k) => k !== i) })}
            />
          ))}
          {error("charts") ? <ErrorLine error={error("charts")} /> : null}
          <div>
            <Button icon="plus" disabled={draft.charts.length >= MAX_CHARTS} onClick={() => update({ charts: [...draft.charts, blankChart()] })}>
              Add chart
            </Button>
          </div>
          {server.line ? <ErrorLine error={server.line} /> : null}
          {tried && !valid ? <ErrorLine error="Fix the fields marked in red first." /> : null}
        </div>
      </Section>
    </Page>
  );
}

/** `/dashboards/new` and `/dashboards/{id}/edit`. */
export function DashboardEditor({ id }: { id?: string }) {
  useTitle(id ? "Edit dashboard" : "New dashboard");
  const info = useInfo();
  const location = useLocation();
  const q = new URLSearchParams(location.split("?")[1] ?? "");
  const from = id ?? q.get("from");
  const source = useResource(info.features.metrics && from ? (signal) => getDashboard(from, { signal }) : null, [from, info.features.metrics]);
  const canEdit = useCanEdit(id ? source.data : undefined);
  const header = <PageHeader title={id ? "Edit dashboard" : "New dashboard"} back={{ href: id ? paths.dashboard(id) : paths.dashboards(), label: "Back" }} />;

  if (!info.features.metrics || isOff(source.error)) {
    return (
      <Page>
        {header}
        <MetricsOff error={source.error ?? undefined} />
      </Page>
    );
  }
  if (source.error) {
    return (
      <Page>
        {header}
        <ErrorState error={source.error} onRetry={() => void source.reload()} />
      </Page>
    );
  }
  if (from && !source.data) {
    return (
      <Page>
        {header}
        <Card pad>
          <Bone w="100%" h={160} />
        </Card>
      </Page>
    );
  }
  if (!canEdit) {
    return (
      <Page>
        {header}
        <Card>
          <EmptyState
            icon="lock"
            title={id && source.data?.builtin ? "Built-in dashboards are read-only" : "You can't change dashboards"}
            line={id && source.data?.builtin ? "Copy it to make one of your own." : "Your policy doesn't allow managing dashboards. Ask an admin."}
          />
        </Card>
      </Page>
    );
  }
  const initial = source.data ? draftOf(source.data, !id) : emptyDraft(q.get("query") ?? undefined);
  return <Editor key={from ?? "new"} id={id} initial={initial} />;
}

