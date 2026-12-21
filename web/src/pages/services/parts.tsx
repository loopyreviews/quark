// Pieces the services pages share: a service's state pill, its one-line row, its URLs on their own
// lines, and the estimate panel beside the create form.
import type { CSSProperties } from "react";
import type { Estimate, Service, WindowUsage } from "../../api/types.ts";
import { cu, plural, rate } from "../../lib/format.ts";
import { exposureOf } from "../../lib/services.ts";
import { paths } from "../../router.ts";
import { ValueLine, ValueLines } from "../../ui/blocks.tsx";
import { Avatar, Chip, CopyButton, Spinner, StatePill } from "../../ui/controls.tsx";
import { Icon } from "../../ui/icons/Icon.tsx";
import { Meter } from "../../ui/Meter.tsx";
import { Card, ErrorLine, Row } from "../../ui/page.tsx";
import { RelativeTime } from "../../ui/RelativeTime.tsx";
import { SERVICE_STATE } from "../parts.tsx";

/** States that hold replicas and cost units. */
export const ACTIVE_STATES = ["deploying", "running", "degraded", "failed"] as const;

export function isActive(s: Service): boolean {
  return (ACTIVE_STATES as readonly string[]).includes(s.state);
}

/** Can be started again. */
export function isDown(s: Service): boolean {
  return s.state === "stopped" || s.state === "expired" || s.state === "suspended";
}

export function ServiceState({ service }: { service: Pick<Service, "state"> }) {
  const s = SERVICE_STATE[service.state] ?? { label: service.state, tone: "idle" as const };
  return <StatePill tone={s.tone} label={s.label} live={s.live} />;
}

export function hostOf(url: string): string {
  return url.replace(/^https?:\/\//, "").replace(/\/$/, "");
}

/**
 * One service on one line: its name and exposure; under it the replicas ready, the address people
 * open, and when a temporary one ends; at the end its rate and state.
 */
export function ServiceRow({ service, showOwner, mine }: { service: Service; showOwner?: boolean; mine?: boolean }) {
  const want = service.spec.replicas ?? 1;
  const url = service.urls.find((u) => u.public) ?? service.urls[0];
  const kind = exposureOf(service.spec.expose);
  return (
    <Row
      href={paths.service(service.id)}
      mine={mine}
      lead={showOwner ? <Avatar name={service.owner} seed={service.owner} size={22} /> : undefined}
      name={service.spec.name}
      line={kind === "private" ? null : <Chip icon={kind === "open" ? "world" : kind === "password" ? "password" : "lock-access"}>Public</Chip>}
      sub={
        <>
          {showOwner ? <>{service.owner} · </> : null}
          {isActive(service) ? `${service.ready_replicas} of ${plural(want, "replica")} ready` : plural(want, "replica")}
          {url ? (
            <>
              {" "}
              · <span className="mono">{hostOf(url.url)}</span>
            </>
          ) : null}
          {service.expires_at && isActive(service) ? (
            <>
              {" "}
              · ends <RelativeTime at={service.expires_at} kind="until" />
            </>
          ) : service.spec.persistent ? (
            <> · persistent</>
          ) : null}
        </>
      }
      end={
        <>
          {isActive(service) ? <span className="row-figure">{rate(service.cu.rate)}</span> : null}
          <ServiceState service={service} />
        </>
      }
    />
  );
}

/** Each address on its own line with copy and open. Private first, as the server lists them. */
export function UrlLines({ service }: { service: Service }) {
  if (!service.urls.length) {
    return (
      <p className="soft" style={{ fontSize: 13 }}>
        No address yet. Inside the cluster it answers at <span className="mono">{service.internal_address}</span>.
      </p>
    );
  }
  return (
    <ValueLines>
      {service.urls.map((u) => (
        <ValueLine
          key={u.url}
          icon={u.public ? "world-www" : "lock"}
          label={u.public ? "Public address" : "Private address"}
          actions={
            <>
              <CopyButton text={u.url} size="chip" />
              <a className="btn btn-secondary btn-chip" href={u.url} target="_blank" rel="noreferrer">
                <Icon name="external-link" size={12} />
                <span>Open</span>
              </a>
            </>
          }
        >
          {u.url}
        </ValueLine>
      ))}
    </ValueLines>
  );
}

function Projection({ title, w, add, unit }: { title: string; w: WindowUsage; add: number; unit: string }) {
  const over = w.limit != null && w.used + w.reserved + add > w.limit;
  return (
    <Meter
      compact
      label={title}
      aside={w.limit != null ? `${cu(w.used + w.reserved + add)} of ${cu(w.limit)} CU` : "No limit"}
      segments={[
        { label: "Used", value: w.used, color: "var(--ink)" },
        { label: "Reserved", value: w.reserved, color: "var(--series-3)" },
        { label: unit, value: add, color: over ? "var(--red)" : "var(--series-2)" },
      ]}
      limit={w.limit}
      scale={w.limit == null ? Math.max(1, (w.used + w.reserved + add) * 1.2) : undefined}
      format={(n) => `${cu(n)} CU`}
    />
  );
}

/** What a service would cost: its rate, the most it can cost, and both windows with it added. */
export function ServiceEstimate({
  estimate,
  loading,
  stale,
  error,
  empty,
  persistent,
}: {
  estimate: Estimate | null;
  loading: boolean;
  stale: boolean;
  error: unknown;
  empty: string;
  persistent: boolean;
}) {
  if (!estimate) {
    return (
      <Card pad>
        <div className="section-head" style={{ marginBottom: 6 }}>
          <h2 className="card-title">Estimate</h2>
          {loading ? <Spinner /> : null}
        </div>
        {error ? <ErrorLine error={error} /> : <p className="soft">{empty}</p>}
      </Card>
    );
  }
  const e = estimate;
  return (
    <Card pad>
      <div style={{ display: "flex", flexDirection: "column", gap: 14, opacity: stale ? 0.55 : 1, transition: "opacity var(--dur-hover) ease" }}>
        <div className="section-head">
          <h2 className="card-title">Estimate</h2>
          {loading ? <Spinner /> : null}
        </div>
        <div className="stats" style={{ "--stats-n": 2, margin: "0 -16px" } as CSSProperties}>
          <div className="stat" style={{ paddingTop: 0 }}>
            <span className="stat-label">Rate</span>
            <span className="stat-value">{rate(e.rate)}</span>
          </div>
          <div className="stat" style={{ paddingTop: 0 }}>
            <span className="stat-label">{persistent ? "This month" : "At most"}</span>
            <span className="stat-value">
              {cu(e.max_cost)} <span className="soft">CU</span>
            </span>
          </div>
        </div>
        <p style={{ display: "flex", gap: 8, alignItems: "flex-start" }}>
          <Icon name={!e.schedulable ? "ban" : e.fits_now ? "player-play" : "hourglass"} size={15} className="soft" />
          <span>{!e.schedulable ? "It can't start: no node is big enough for one replica." : e.fits_now ? "It would start now." : "It would wait for room on the cluster."}</span>
        </p>
        <Projection title="This week" w={e.week} add={e.max_cost} unit="This service" />
        <Projection title="This month" w={e.month} add={e.max_cost} unit="This service" />
        {!e.within_limits ? <p className="error-line">It would pass your limit of compute units.</p> : null}
        {(e.warnings ?? []).length ? (
          <ul style={{ display: "flex", flexDirection: "column", gap: 6, fontSize: 12.5 }}>
            {(e.warnings ?? []).map((w) => (
              <li key={w} style={{ display: "flex", gap: 8 }}>
                <span style={{ color: "var(--wait)", display: "inline-flex" }}>
                  <Icon name="alert-triangle" size={14} />
                </span>
                <span>{w}</span>
              </li>
            ))}
          </ul>
        ) : null}
        {error ? <ErrorLine error={error} /> : null}
      </div>
    </Card>
  );
}
