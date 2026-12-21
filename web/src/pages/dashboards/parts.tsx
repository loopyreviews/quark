// Pieces the dashboard pages share: the "metrics are off" state, how a target is written, and
// whether the person may write dashboards.
import type { Dashboard, DashboardTarget } from "../../api/types.ts";
import { useMe } from "../../session.tsx";
import { Card } from "../../ui/page.tsx";
import { PartOff } from "../../ui/PartOff.tsx";

/** Metrics are off: say so, and tell an admin what switches them on. */
export function MetricsOff({ error }: { error?: unknown }) {
  const me = useMe();
  return (
    <Card>
      <PartOff
        title="Metrics are off"
        error={error}
        message="This server runs without Prometheus, so it has no metrics or dashboards."
        detail={
          me.user.role === "admin" ? (
            <>
              Set <code>QUARK_PROMETHEUS_URL</code> to the Prometheus address, and <code>QUARK_GRAFANA_URL</code> for the embedded Grafana view.
            </>
          ) : undefined
        }
      />
    </Card>
  );
}

/** "job j-7f3k2a", "service model-api", "pipeline nightly", or empty. */
export function targetLabel(t?: DashboardTarget): string {
  if (t?.job) {
    return `job ${t.job}`;
  }
  if (t?.service) {
    return `service ${t.service}`;
  }
  if (t?.pipeline) {
    return `pipeline ${t.pipeline}`;
  }
  return "";
}

export function dashboardTitle(d: Dashboard): string {
  return d.spec.title?.trim() || d.spec.name;
}

/** Whether this person may change a dashboard: their own, and the policy allows it. */
export function useCanEdit(d?: Dashboard | null): boolean {
  const me = useMe();
  if (!me.user.policy.manage_dashboards) {
    return false;
  }
  return d ? !d.builtin && d.owner === me.user.username : true;
}
