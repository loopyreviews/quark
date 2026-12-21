// One dashboard: its charts drawn natively over a chosen range, refreshed on a chosen interval,
// or the embedded Grafana view when the server has Grafana. The range, refresh and view live in the
// URL. A dashboard of a job or a pipeline opens on that work's own run, and follows it while it
// runs. Built-ins can be copied; the person's own can be edited and deleted.
import { useEffect, useMemo, useState, type CSSProperties } from "react";
import { ApiError } from "../../api/client.ts";
import { deleteDashboard, getDashboard, getJob } from "../../api/endpoints.ts";
import { getPipeline } from "../../api/resource-endpoints.ts";
import { useResource } from "../../lib/resource.ts";
import { navigate, paths, useLocation } from "../../router.ts";
import { useInfo } from "../../session.tsx";
import { useTitle } from "../../shell/frame.tsx";
import { saveError } from "../../ui/AutoSave.tsx";
import { Badge, Button, IconButton } from "../../ui/controls.tsx";
import { Picker, Segmented } from "../../ui/fields.tsx";
import { Menu, MenuRow, Modal, useMenu, useToast } from "../../ui/overlay.tsx";
import { Bone, Card, EmptyState, ErrorLine, ErrorState, Page, PageHeader } from "../../ui/page.tsx";
import { isOff } from "../../ui/PartOff.tsx";
import { ChartView } from "./ChartView.tsx";
import { RANGE_PRESETS, chartSpan, rangeWindow, runOf, runWindow, type RangeChoice, type Run } from "./metrics.ts";
import { MetricsOff, dashboardTitle, targetLabel, useCanEdit } from "./parts.tsx";

const REFRESH = [
  { value: "off", title: "Off", desc: "Only when the range changes", seconds: 0 },
  { value: "30s", title: "30s", desc: "Every 30 seconds", seconds: 30 },
  { value: "1m", title: "1m", desc: "Every minute", seconds: 60 },
  { value: "5m", title: "5m", desc: "Every 5 minutes", seconds: 300 },
];

/**
 * Range and refresh controls from the URL, shared with the explorer. With a `run` (when the
 * page's target ran) the range starts on it, and refreshes by itself while the run is under way.
 */
export function useRangeControls(base: (q: Record<string, string>) => string, run: Run | null = null) {
  const location = useLocation();
  const q = new URLSearchParams(location.split("?")[1] ?? "");
  const asked = q.get("range");
  const range: RangeChoice = asked === "run" && run ? "run" : (RANGE_PRESETS.find((r) => r.value === asked)?.value ?? (run ? "run" : "6h"));
  const refresh = REFRESH.find((r) => r.value === q.get("refresh")) ?? REFRESH[run && run.end == null ? 1 : 0];
  const [tick, setTick] = useState(0);
  // The window is fixed when the range changes or a refresh comes due, not on every render.
  const win = useMemo(
    () => (range === "run" && run ? { ...runWindow(run, Date.now()), whole: true } : rangeWindow(range === "run" ? "6h" : range, Date.now())),
    [range, tick, run?.start, run?.end],
  );
  useEffect(() => {
    if (!refresh.seconds) {
      return;
    }
    const t = window.setInterval(() => setTick((n) => n + 1), refresh.seconds * 1000);
    return () => window.clearInterval(t);
  }, [refresh.seconds]);
  // A run's last readings are taken as it ends, a little after the page hears that it did: look
  // once more when they are in, so a page left open ends on the run's final numbers.
  useEffect(() => {
    const wait = run?.end == null ? 0 : run.end * 1000 + 40_000 - Date.now();
    if (wait <= 0 || wait > 60_000) {
      return;
    }
    const t = window.setTimeout(() => setTick((n) => n + 1), wait);
    return () => window.clearTimeout(t);
  }, [run?.end]);
  const set = (k: string, v: string) => {
    const next = new URLSearchParams(q);
    next.set(k, v);
    navigate(base(Object.fromEntries(next)), { replace: true, keepScroll: true });
  };
  const controls = (
    <>
      <Picker compact label="Refresh" value={refresh.value} options={REFRESH.map((r) => ({ value: r.value, title: r.title, desc: r.desc, icon: "refresh" as const }))} onChange={(v) => set("refresh", v)} align="end" />
      <Segmented<RangeChoice>
        quiet
        label="Range"
        value={range}
        onChange={(v) => set("range", v)}
        options={[...(run ? [{ value: "run" as const, label: "Run" }] : []), ...RANGE_PRESETS.map((r) => ({ value: r.value, label: r.label }))]}
      />
    </>
  );
  // The same range for Grafana. A preset, or a run under way, ends at "now" and Grafana keeps it
  // current by itself. A run that is over has fixed ends, so its frame only looks again when its
  // address changes: the tick does that, unless Grafana is refreshing on its own.
  const over = range === "run" && run?.end != null;
  const from = range === "run" && run ? Math.round(win.start * 1000) : `now-${range}`;
  const to = over ? Math.round(win.end * 1000) : "now";
  const grafana = `&from=${from}&to=${to}${refresh.seconds ? `&refresh=${refresh.value}` : over ? `&_=${tick}` : ""}`;
  return { q, set, win, tick, controls, grafana, refresh: () => setTick((n) => n + 1) };
}

/**
 * When a dashboard's target ran: the stages of its pipeline taken together, else its job. Null
 * for a service, for work that has not started, and for a target that is gone. `settled` is false
 * until that is known, so a page does not draw one range and then another.
 */
function useRun(target: { job?: string; pipeline?: string } | undefined, ready: boolean): { run: Run | null; settled: boolean } {
  const pipeline = target?.pipeline;
  const job = pipeline ? undefined : target?.job;
  const p = useResource(pipeline ? (signal) => getPipeline(pipeline, { signal }) : null, [pipeline], { live: { topics: ["job"] } });
  const j = useResource(job ? (signal) => getJob(job, { signal }) : null, [job], { live: { topics: ["job"] } });
  const jobs = pipeline ? p.data?.jobs : j.data ? [j.data] : undefined;
  const run = useMemo(() => (jobs ? runOf(jobs) : null), [jobs]);
  const waiting = pipeline ? !p.data && !p.error : job ? !j.data && !j.error : false;
  return { run, settled: ready && !waiting };
}

export function DashboardPage({ id }: { id: string }) {
  const info = useInfo();
  const toast = useToast();
  const dash = useResource(info.features.metrics ? (signal) => getDashboard(id, { signal }) : null, [id, info.features.metrics], { live: { topics: ["dashboard", "job"] } });
  const d = dash.data;
  useTitle(d ? dashboardTitle(d) : "Dashboard");
  const canEdit = useCanEdit(d);
  const canCopy = useCanEdit();
  const menu = useMenu();
  const [confirm, setConfirm] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const { run, settled } = useRun(d?.spec.target, !!d);
  const { q, set, win, tick, controls, grafana: grafanaRange } = useRangeControls((x) => paths.dashboard(id, x), run);
  const grafana = info.features.grafana && !!d?.embed_path;
  const view = grafana && q.get("view") === "grafana" ? "grafana" : "charts";

  const header = (
    <PageHeader title={d ? dashboardTitle(d) : id} back={{ href: paths.dashboards(), label: "Dashboards" }} lead={d?.builtin ? <Badge tone="grey" icon="layout-dashboard">built in</Badge> : null}>
      {d ? (
        <>
          {grafana ? (
            <Segmented
              label="View"
              quiet
              value={view}
              onChange={(v) => set("view", v)}
              options={[
                { value: "charts", label: "Charts", icon: "chart-line" },
                { value: "grafana", label: "Grafana", icon: "layout-dashboard" },
              ]}
            />
          ) : null}
          {controls}
          {canEdit || (d.builtin && canCopy) ? (
            <>
              <IconButton ref={menu.anchor} icon="dots" label="More" onClick={menu.toggle} aria-expanded={menu.open} />
              <Menu anchor={menu.anchor} open={menu.open} onClose={menu.close} label="More" align="end" width={200}>
                {canEdit ? <MenuRow icon="pencil" label="Edit" onSelect={() => navigate(paths.editDashboard(d.id))} /> : null}
                {canCopy ? <MenuRow icon="copy" label="Copy" onSelect={() => navigate(paths.newDashboard({ from: d.id }))} /> : null}
                {canEdit ? (
                  <MenuRow
                    icon="trash"
                    label="Delete"
                    danger
                    onSelect={() => {
                      menu.close();
                      setConfirm(true);
                    }}
                  />
                ) : null}
              </Menu>
            </>
          ) : null}
        </>
      ) : null}
    </PageHeader>
  );

  if (!info.features.metrics || isOff(dash.error)) {
    return (
      <Page>
        {header}
        <MetricsOff error={dash.error ?? undefined} />
      </Page>
    );
  }
  if (dash.error) {
    return (
      <Page>
        {header}
        {dash.error instanceof ApiError && dash.error.code === "not_found" ? (
          <Card>
            <EmptyState icon="chart-line" title="No such dashboard" line="It may have been deleted, or belong to someone else." />
          </Card>
        ) : (
          <ErrorState error={dash.error} onRetry={() => void dash.reload()} />
        )}
      </Page>
    );
  }
  return (
    <Page>
      {header}
      {!d || !settled ? (
        <div className="chart-grid-24">
          {[16, 8, 12, 12].map((w, i) => (
            <Card pad key={i} style={{ "--span": w } as CSSProperties}>
              <div className="stack is-tight">
                <Bone w="40%" h={12} />
                <Bone w="100%" h={180} />
              </div>
            </Card>
          ))}
        </div>
      ) : view === "grafana" ? (
        <iframe className="embed-frame" src={`${d.embed_path}${grafanaRange}`} title={`${dashboardTitle(d)} in Grafana`} />
      ) : (
        <>
          {targetLabel(d.spec.target) ? <p className="footnote mono">{targetLabel(d.spec.target)}</p> : null}
          <div className="chart-grid-24">
            {d.spec.charts.map((c, i) => (
              <Card pad key={i} style={{ "--span": chartSpan(c.width) } as CSSProperties}>
                <ChartView chart={c} target={d.spec.target} win={win} tick={tick} />
              </Card>
            ))}
          </div>
        </>
      )}
      {d ? (
        <Modal
          open={confirm}
          onClose={() => setConfirm(false)}
          locked={busy}
          title={`Delete ${dashboardTitle(d)}?`}
          line="Its charts go, here and in Grafana. The metrics themselves stay."
          footer={
            <>
              <Button size="pill" onClick={() => setConfirm(false)} disabled={busy}>
                Cancel
              </Button>
              <Button
                tone="danger"
                size="pill"
                busy={busy}
                onClick={async () => {
                  setBusy(true);
                  setError(null);
                  try {
                    await deleteDashboard(d.id);
                    toast({ message: `${dashboardTitle(d)} was deleted.` });
                    navigate(paths.dashboards(), { replace: true });
                  } catch (e) {
                    setError(saveError(e));
                  } finally {
                    setBusy(false);
                  }
                }}
              >
                Delete
              </Button>
            </>
          }
        >
          {error ? <ErrorLine error={error} /> : null}
        </Modal>
      ) : null}
    </Page>
  );
}
