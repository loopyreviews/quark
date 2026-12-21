// The metrics explorer: type PromQL, run it with ⌘Enter, see it over the range as lines and its
// latest values as a table, then keep it as a dashboard. The query lives in the URL.
import { useEffect, useState, type CSSProperties } from "react";
import { navigate, paths } from "../../router.ts";
import { useInfo, useMe } from "../../session.tsx";
import { useTitle } from "../../shell/frame.tsx";
import { Button, Kbd } from "../../ui/controls.tsx";
import { Picker, TextArea } from "../../ui/fields.tsx";
import { Card, EmptyState, Page, PageHeader } from "../../ui/page.tsx";
import { ChartView } from "./ChartView.tsx";
import { useRangeControls } from "./DashboardPage.tsx";
import { UNITS } from "./metrics.ts";
import { MetricsOff, useCanEdit } from "./parts.tsx";

export function Explore() {
  useTitle("Explore");
  const info = useInfo();
  const me = useMe();
  const canSave = useCanEdit();
  const { q, set, win, tick, controls } = useRangeControls((x) => paths.explore(x));
  const query = q.get("q") ?? "";
  const unit = q.get("unit") ?? "short";
  const [draft, setDraft] = useState(query);
  useEffect(() => setDraft(query), [query]);
  const [runs, setRuns] = useState(0);
  const run = () => {
    if (draft.trim() === query) {
      setRuns((n) => n + 1);
    } else {
      set("q", draft.trim());
    }
  };

  const header = (
    <PageHeader title="Explore" back={{ href: paths.dashboards(), label: "Dashboards" }}>
      {info.features.metrics ? controls : null}
    </PageHeader>
  );
  if (!info.features.metrics) {
    return (
      <Page>
        {header}
        <MetricsOff />
      </Page>
    );
  }
  return (
    <Page>
      {header}
      <Card pad>
        <div
          className="stack is-tight"
          onKeyDown={(e) => {
            if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
              e.preventDefault();
              run();
            }
          }}
        >
          <TextArea
            label="Query"
            mono
            rows={3}
            placeholder={me.user.role === "admin" ? 'sum by (quark_owner) (quark_owner_cu_rate{job="quark"})' : 'sum by (quark_name) (quark_workload_cu_used{job="quark"})'}
            value={draft}
            onChange={setDraft}
          />
          <div className="control-row">
            <Button tone="primary" icon="player-play" disabled={!draft.trim()} onClick={run}>
              Run
            </Button>
            <span className="soft">
              <Kbd>⌘</Kbd> <Kbd>Enter</Kbd>
            </span>
            <span className="toolbar-end">
              <Picker compact searchable label="Unit" value={unit} options={UNITS} onChange={(v) => set("unit", v)} align="end" />
              {canSave ? (
                <Button icon="layout-dashboard" disabled={!query} onClick={() => navigate(paths.newDashboard({ query }))}>
                  Save as dashboard
                </Button>
              ) : null}
            </span>
          </div>
        </div>
      </Card>
      {query ? (
        <div className="chart-grid-24">
          <Card pad style={{ "--span": 24 } as CSSProperties}>
            <ChartView chart={{ title: "Over time", query, kind: "timeseries", unit }} win={win} tick={tick + runs} />
          </Card>
          <Card pad style={{ "--span": 24 } as CSSProperties}>
            <ChartView chart={{ title: "Now", query, kind: "table", unit }} win={win} tick={tick + runs} />
          </Card>
        </div>
      ) : (
        <Card>
          <EmptyState compact icon="chart-dots" title="Run a query" line={me.user.role === "admin" ? "Every series is yours to query." : "Your queries see your own workloads' series."} />
        </Card>
      )}
    </Page>
  );
}
