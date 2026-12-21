// One dashboard: its charts drawn natively over a chosen range, refreshed on a chosen interval,
// or the embedded Grafana view when the server has Grafana. The range, refresh and view live in the
// URL. Built-ins can be copied; the person's own can be edited and deleted.
import { useEffect, useMemo, useState, type CSSProperties } from "react";
import { ApiError } from "../../api/client.ts";
import { deleteDashboard, getDashboard } from "../../api/endpoints.ts";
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
import { RANGE_PRESETS, chartSpan, rangeWindow, type RangePreset } from "./metrics.ts";
import { MetricsOff, dashboardTitle, targetLabel, useCanEdit } from "./parts.tsx";

const REFRESH = [
  { value: "off", title: "Off", desc: "Only when the range changes", seconds: 0 },
  { value: "30s", title: "30s", desc: "Every 30 seconds", seconds: 30 },
  { value: "1m", title: "1m", desc: "Every minute", seconds: 60 },
  { value: "5m", title: "5m", desc: "Every 5 minutes", seconds: 300 },
];

/** Range and refresh controls from the URL, shared with the explorer. */
export function useRangeControls(base: (q: Record<string, string>) => string) {
  const location = useLocation();
  const q = new URLSearchParams(location.split("?")[1] ?? "");
  const range = (RANGE_PRESETS.some((r) => r.value === q.get("range")) ? q.get("range") : "6h") as RangePreset;
  const refresh = REFRESH.find((r) => r.value === q.get("refresh")) ?? REFRESH[0];
  const [tick, setTick] = useState(0);
  // The window is fixed when the range changes or a refresh comes due, not on every render.
  const win = useMemo(() => rangeWindow(range, Date.now()), [range, tick]);
  useEffect(() => {
    if (!refresh.seconds) {
      return;
    }
    const t = window.setInterval(() => setTick((n) => n + 1), refresh.seconds * 1000);
    return () => window.clearInterval(t);
  }, [refresh.seconds]);
  const set = (k: string, v: string) => {
    const next = new URLSearchParams(q);
    next.set(k, v);
    navigate(base(Object.fromEntries(next)), { replace: true, keepScroll: true });
  };
  const controls = (
    <>
      <Picker compact label="Refresh" value={refresh.value} options={REFRESH.map((r) => ({ value: r.value, title: r.title, desc: r.desc, icon: "refresh" as const }))} onChange={(v) => set("refresh", v)} align="end" />
      <Segmented quiet label="Range" value={range} onChange={(v) => set("range", v)} options={RANGE_PRESETS.map((r) => ({ value: r.value, label: r.label }))} />
    </>
  );
  return { q, set, win, tick, controls, refresh: () => setTick((n) => n + 1) };
}

export function DashboardPage({ id }: { id: string }) {
  const info = useInfo();
  const toast = useToast();
  const dash = useResource(info.features.metrics ? (signal) => getDashboard(id, { signal }) : null, [id, info.features.metrics], { live: { topics: ["dashboard"] } });
  const d = dash.data;
  useTitle(d ? dashboardTitle(d) : "Dashboard");
  const canEdit = useCanEdit(d);
  const canCopy = useCanEdit();
  const menu = useMenu();
  const [confirm, setConfirm] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const { q, set, win, tick, controls } = useRangeControls((x) => paths.dashboard(id, x));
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
          {view === "charts" ? controls : null}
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
      {!d ? (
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
        <iframe className="embed-frame" src={d.embed_path} title={`${dashboardTitle(d)} in Grafana`} />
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
