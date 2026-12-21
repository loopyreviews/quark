// One service: its state and why, where it answers and who may open it, how many replicas are
// ready, how long a temporary one has left (with "add time"), what it costs, its live logs, its
// events and its spec. The next step (Start, Add time) is a visible button; the rest sit in the ⋯
// menu, delete last and in red. Only deleting asks first.
import { useEffect, useMemo, useState } from "react";
import { ApiError } from "../../api/client.ts";
import { deleteService, estimatePatch, getService, getServiceEvents, patchService, restartService, serviceLogsRequest, startService, stopService } from "../../api/resource-endpoints.ts";
import type { ServicePatch } from "../../api/resource-types.ts";
import type { Estimate, Service as ServiceT } from "../../api/types.ts";
import { cu, dateTime, durationSpec, plural, rate, resourcesLabel } from "../../lib/format.ts";
import { currentEstimate, useEstimate } from "../../lib/estimate.ts";
import { useTextStream } from "../../lib/logs.ts";
import { useResource } from "../../lib/resource.ts";
import { accessLine, exposureOf } from "../../lib/services.ts";
import { joinWords } from "../../lib/shell.ts";
import { countError, imageError } from "../../lib/validation.ts";
import { navigate, paths } from "../../router.ts";
import { useMe } from "../../session.tsx";
import { useTitle } from "../../shell/frame.tsx";
import { CodeBlock } from "../../ui/CodeBlock.tsx";
import { Avatar, Badge, Button, Chips, IconButton, Spinner, copyText } from "../../ui/controls.tsx";
import { Picker, Segmented, TextField } from "../../ui/fields.tsx";
import { sortViolations } from "../../ui/form.ts";
import { Icon } from "../../ui/icons/Icon.tsx";
import { LogViewer } from "../../ui/LogViewer.tsx";
import { Meter } from "../../ui/Meter.tsx";
import { Menu, MenuRow, MenuSeparator, Modal, useMenu, useToast } from "../../ui/overlay.tsx";
import { Bone, Card, EmptyState, ErrorLine, ErrorState, Kv, Page, PageHeader, RowsSkeleton, Section } from "../../ui/page.tsx";
import { RelativeTime, useNow } from "../../ui/RelativeTime.tsx";
import { ServiceState, UrlLines, isActive, isDown } from "./parts.tsx";

type Tab = "logs" | "events" | "spec";
type Dialog = null | "scale" | "image" | "time" | "delete";

function useServiceActions(svc: ServiceT | null, set: (s: ServiceT) => void) {
  const toast = useToast();
  const [busy, setBusy] = useState<string | null>(null);
  const run = async (what: string, fn: () => Promise<ServiceT | null>) => {
    setBusy(what);
    try {
      const s = await fn();
      if (s) {
        set(s);
      }
      return true;
    } catch (e) {
      toast({ kind: "error", message: e instanceof ApiError ? e.message : "That didn't work. Try again." });
      return false;
    } finally {
      setBusy(null);
    }
  };
  return {
    busy,
    start: () => svc && run("start", () => startService(svc.id)),
    stop: () => svc && run("stop", () => stopService(svc.id)),
    restart: () => svc && run("restart", () => restartService(svc.id)),
    persistent: (p: boolean) => svc && run("persistent", () => patchService(svc.id, { persistent: p })),
  };
}

/** The extensions offered, each kept only if the policy allows that much from now. */
const EXTENSIONS: { secs: number; label: string }[] = [
  { secs: 3600, label: "1 hour" },
  { secs: 4 * 3600, label: "4 hours" },
  { secs: 12 * 3600, label: "12 hours" },
  { secs: 86_400, label: "1 day" },
  { secs: 3 * 86_400, label: "3 days" },
  { secs: 7 * 86_400, label: "7 days" },
];

/**
 * A change sent through the dry run first, so the dialog can say what it costs and put the
 * server's complaint under the field; the real request goes when the person confirms.
 */
function PatchDialog({
  svc,
  open,
  onClose,
  title,
  line,
  field,
  patch,
  localError,
  confirm,
  onDone,
  extra,
}: {
  svc: ServiceT;
  open: boolean;
  onClose: () => void;
  title: string;
  line: React.ReactNode;
  field: (error: string | null) => React.ReactNode;
  /** The change, or null while the field is wrong. */
  patch: ServicePatch | null;
  localError: string | null;
  confirm: string;
  onDone: (s: ServiceT) => void | Promise<void>;
  extra?: (estimate: Estimate) => React.ReactNode;
}) {
  const est = useEstimate(open ? patch : null, (p, signal) => estimatePatch(svc.id, p, { signal }));
  const estimate = currentEstimate(est);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);
  useEffect(() => setError(null), [JSON.stringify(patch)]); // eslint-disable-line react-hooks/exhaustive-deps
  const keys = Object.keys(patch ?? {}) as string[];
  const fromEstimate = estimate?.violations?.length && est.status === "ready" ? sortViolations(estimate.violations, keys, {}) : { fields: {}, rest: [] as string[] };
  const fromServer = error instanceof ApiError && error.violations?.length ? sortViolations(error.violations, keys, {}) : null;
  const fieldError = localError ?? (Object.values(fromServer?.fields ?? {})[0] as string | undefined) ?? (Object.values(fromEstimate.fields)[0] as string | undefined) ?? null;
  const rest = [...fromEstimate.rest, ...(fromServer?.rest ?? [])];
  return (
    <Modal
      open={open}
      onClose={onClose}
      title={title}
      line={line}
      locked={busy}
      width={440}
      footer={
        <>
          <Button size="pill" block onClick={onClose} disabled={busy}>
            Cancel
          </Button>
          <Button
            tone="primary"
            size="pill"
            block
            busy={busy}
            disabled={!patch || !!fieldError || rest.length > 0}
            onClick={async () => {
              if (!patch) {
                return;
              }
              setBusy(true);
              setError(null);
              try {
                const s = await patchService(svc.id, patch);
                await onDone(s);
                onClose();
              } catch (e) {
                setError(e);
              } finally {
                setBusy(false);
              }
            }}
          >
            {confirm}
          </Button>
        </>
      }
    >
      <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
        {field(fieldError)}
        {patch && estimate ? (
          <p className="soft" style={{ fontSize: 12.5, display: "flex", gap: 8, alignItems: "center", opacity: est.status === "loading" ? 0.55 : 1 }}>
            {est.status === "loading" ? <Spinner size={11} /> : <Icon name="bolt" size={13} />}
            {extra ? extra(estimate) : <>It would run at {rate(estimate.rate)}.</>}
          </p>
        ) : null}
        {rest.length ? <p className="error-line">{rest.join(" ")}</p> : null}
        {error && !fromServer ? <ErrorLine error={error} /> : null}
      </div>
    </Modal>
  );
}

function ScaleDialog({ svc, open, onClose, set }: { svc: ServiceT; open: boolean; onClose: () => void; set: (s: ServiceT) => void }) {
  const me = useMe();
  const max = me.user.policy.max_replicas;
  const [value, setValue] = useState(String(svc.spec.replicas ?? 1));
  useEffect(() => {
    if (open) {
      setValue(String(svc.spec.replicas ?? 1));
    }
  }, [open]); // eslint-disable-line react-hooks/exhaustive-deps
  const error = countError("Replicas", value, 0, max);
  const n = Number(value);
  const patch = !error && n !== (svc.spec.replicas ?? 1) ? { replicas: n } : null;
  return (
    <PatchDialog
      svc={svc}
      open={open}
      onClose={onClose}
      title={`Scale ${svc.spec.name}`}
      line={`Copies that answer together, each with ${resourcesLabel(svc.spec.resources)}. Your limit is ${max}.`}
      patch={patch}
      localError={error}
      confirm="Scale"
      onDone={set}
      field={(e) => (
        <TextField label="Replicas" mono inputMode="numeric" autoFocus value={value} onChange={setValue} error={e} hint={n === 0 ? "With none it keeps its address but nothing answers." : undefined} />
      )}
      extra={(est) => (
        <>
          It would run at {rate(est.rate)}, from {rate(svc.cu.rate)} now.
        </>
      )}
    />
  );
}

function ImageDialog({ svc, open, onClose, set }: { svc: ServiceT; open: boolean; onClose: () => void; set: (s: ServiceT) => void }) {
  const [value, setValue] = useState(svc.spec.image);
  useEffect(() => {
    if (open) {
      setValue(svc.spec.image);
    }
  }, [open]); // eslint-disable-line react-hooks/exhaustive-deps
  const error = value.trim() ? imageError(value.trim()) : "Give an image to run.";
  const patch = !error && value.trim() !== svc.spec.image ? { image: value.trim() } : null;
  return (
    <PatchDialog
      svc={svc}
      open={open}
      onClose={onClose}
      title="Change image"
      line="Its replicas are replaced one at a time, so it keeps answering while the new image starts."
      patch={patch}
      localError={patch || value.trim() === svc.spec.image ? null : error}
      confirm="Roll out"
      onDone={set}
      field={(e) => <TextField label="Image" mono autoFocus value={value} onChange={setValue} error={e} />}
    />
  );
}

function TimeDialog({ svc, open, onClose, set, start }: { svc: ServiceT; open: boolean; onClose: () => void; set: (s: ServiceT) => void; start: boolean }) {
  const me = useMe();
  const now = useNow();
  const max = me.user.policy.max_temporary_ttl;
  const ends = svc.expires_at ? Math.max(Date.parse(svc.expires_at), now) : now;
  // The server caps the end at the policy's lifetime from now.
  const room = Math.max(0, Math.floor((now + max * 1000 - ends) / 1000));
  const options = EXTENSIONS.filter((o) => o.secs <= room);
  const [secs, setSecs] = useState<string>("");
  useEffect(() => {
    if (open) {
      setSecs(String(options[Math.min(1, options.length - 1)]?.secs ?? ""));
    }
  }, [open]); // eslint-disable-line react-hooks/exhaustive-deps
  const n = Number(secs);
  const patch = n ? { extend: n } : null;
  return (
    <PatchDialog
      svc={svc}
      open={open}
      onClose={onClose}
      title={start ? `Start ${svc.spec.name} again` : "Add time"}
      line={
        start
          ? "It ran out of time. Give it more, and it starts again at the same addresses."
          : svc.expires_at
            ? `It ends ${dateTime(svc.expires_at)}. A temporary service may run at most ${durationSpec(max)} from now.`
            : `A temporary service may run at most ${durationSpec(max)} from now.`
      }
      patch={patch}
      localError={options.length ? null : `It already runs as long as your role allows: ${durationSpec(max)} from now.`}
      confirm={start ? "Add time and start" : "Add time"}
      onDone={async (s) => {
        set(s);
        if (start) {
          set(await startService(s.id));
        }
      }}
      field={(e) =>
        options.length ? (
          <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
            <Picker
              label="How much longer"
              showLabel
              value={secs}
              onChange={setSecs}
              options={options.map((o) => ({ value: String(o.secs), title: o.label, desc: `Until ${dateTime(new Date(ends + o.secs * 1000).toISOString())}` }))}
              error={e}
            />
          </div>
        ) : (
          <p className="error-line">{e}</p>
        )
      }
      extra={(est) => (
        <>
          Up to {cu(est.max_cost)} CU more at {rate(est.rate)}.
        </>
      )}
    />
  );
}

function DeleteDialog({ svc, open, onClose }: { svc: ServiceT; open: boolean; onClose: () => void }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);
  return (
    <Modal
      open={open}
      onClose={onClose}
      title={`Delete ${svc.spec.name}?`}
      line={`Its replicas stop and ${svc.urls.length ? "its addresses stop answering" : "it is gone"}. Its volumes and secrets stay.`}
      locked={busy}
      footer={
        <>
          <Button size="pill" block onClick={onClose} disabled={busy}>
            Keep it
          </Button>
          <Button
            tone="danger"
            size="pill"
            block
            busy={busy}
            onClick={async () => {
              setBusy(true);
              setError(null);
              try {
                await deleteService(svc.id);
                navigate(paths.services(), { replace: true });
              } catch (e) {
                setError(e);
                setBusy(false);
              }
            }}
          >
            Delete service
          </Button>
        </>
      }
    >
      {error ? <ErrorLine error={error} /> : null}
    </Modal>
  );
}

function Actions({ svc, actions, open, persistentAllowed }: { svc: ServiceT; actions: ReturnType<typeof useServiceActions>; open: (d: Dialog) => void; persistentAllowed: boolean }) {
  const menu = useMenu();
  const temporary = !svc.spec.persistent;
  const pick = (fn: () => void) => () => {
    menu.close();
    fn();
  };
  return (
    <>
      {svc.state === "expired" ? (
        <Button tone="primary" icon="clock-plus" onClick={() => open("time")}>
          Start again
        </Button>
      ) : isDown(svc) ? (
        <Button tone="primary" icon="player-play" busy={actions.busy === "start"} onClick={() => void actions.start()}>
          Start
        </Button>
      ) : svc.state === "failed" ? (
        <Button tone="primary" icon="refresh" busy={actions.busy === "restart"} onClick={() => void actions.restart()}>
          Restart
        </Button>
      ) : temporary ? (
        <Button icon="clock-plus" onClick={() => open("time")}>
          Add time
        </Button>
      ) : null}
      <IconButton ref={menu.anchor} icon="dots" label="More actions" aria-haspopup="menu" aria-expanded={menu.open} onClick={menu.toggle} />
      <Menu anchor={menu.anchor} open={menu.open} onClose={menu.close} label="Service actions" align="end" width={230}>
        {isActive(svc) && svc.state !== "failed" ? <MenuRow icon="refresh" label="Restart" onSelect={pick(() => void actions.restart())} /> : null}
        <MenuRow icon="arrows-vertical" label="Scale" detail={plural(svc.spec.replicas ?? 1, "replica")} onSelect={pick(() => open("scale"))} />
        <MenuRow icon="box" label="Change image" onSelect={pick(() => open("image"))} />
        {temporary && persistentAllowed ? <MenuRow icon="rotate-clockwise" label="Keep it running" detail="Persistent" onSelect={pick(() => void actions.persistent(true))} /> : null}
        {!temporary ? <MenuRow icon="hourglass" label="Make temporary" onSelect={pick(() => void actions.persistent(false))} /> : null}
        {isActive(svc) ? <MenuRow icon="player-stop" label="Stop" onSelect={pick(() => void actions.stop())} /> : null}
        <MenuRow icon="copy" label="Copy ID" detail={<span className="mono">{svc.id}</span>} onSelect={pick(() => void copyText(svc.id))} />
        <MenuSeparator />
        <MenuRow icon="trash" label="Delete" danger onSelect={pick(() => open("delete"))} />
      </Menu>
    </>
  );
}

/** The state, in a sentence. */
function StatusLine({ svc }: { svc: ServiceT }) {
  const want = svc.spec.replicas ?? 1;
  let line: React.ReactNode = svc.message;
  if (!line) {
    switch (svc.state) {
      case "running":
        line = `${plural(svc.ready_replicas, "replica")} ready and answering.`;
        break;
      case "deploying":
        line = `Starting: ${svc.ready_replicas} of ${want} ready.`;
        break;
      case "degraded":
        line = `Only ${svc.ready_replicas} of ${want} replicas are ready.`;
        break;
      case "stopped":
        line = "Stopped. Its addresses are kept; start it to answer again.";
        break;
      case "expired":
        line = "It ran out of time and stopped. Add time to start it again.";
        break;
      case "suspended":
        line = "Suspended by an admin.";
        break;
      case "failed":
        line = "It failed to start.";
        break;
    }
  }
  const bad = svc.state === "failed" || svc.state === "degraded";
  return (
    <div style={{ display: "flex", gap: 10, alignItems: "flex-start" }}>
      <span style={{ display: "inline-flex", marginTop: 2, color: bad ? (svc.state === "failed" ? "var(--err)" : "var(--wait)") : "var(--ink-soft)" }}>
        <Icon name={bad ? "alert-triangle" : svc.state === "deploying" ? "hourglass" : "info-circle"} size={16} />
      </span>
      <span>{line}</span>
    </div>
  );
}

function Lifetime({ svc, onAdd }: { svc: ServiceT; onAdd: () => void }) {
  const now = useNow();
  if (svc.spec.persistent) {
    return (
      <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
        <span className="stat-label">Lifetime</span>
        <span style={{ fontSize: 15 }}>Persistent</span>
        <span className="soft" style={{ fontSize: 12.5 }}>
          It runs until it is stopped, and its units count every hour it does.
        </span>
      </div>
    );
  }
  if (!svc.expires_at) {
    return null;
  }
  const left = Date.parse(svc.expires_at) - now;
  const total = Math.max(1, Date.parse(svc.expires_at) - Date.parse(svc.created_at));
  const soon = left > 0 && left < 30 * 60_000;
  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
      <Meter
        label={left > 0 ? "Time left" : "Ended"}
        aside={
          isActive(svc) ? (
            <Button size="chip" icon="clock-plus" onClick={onAdd}>
              Add time
            </Button>
          ) : null
        }
        figure={<span style={{ color: soon ? "var(--wait)" : undefined }}>{left > 0 ? <RelativeTime at={svc.expires_at} kind="left" /> : <RelativeTime at={svc.expires_at} />}</span>}
        segments={[{ label: "Left", value: Math.max(0, left), color: soon ? "var(--wait-dot)" : "var(--ink)" }]}
        scale={total}
        format={(n) => durationSpec(Math.round(n / 1000))}
      />
      <span className="soft" style={{ fontSize: 12.5 }}>
        {left > 0 ? `It stops by itself ${dateTime(svc.expires_at)}.` : `It stopped ${dateTime(svc.expires_at)}.`}
      </span>
    </div>
  );
}

function Cost({ svc }: { svc: ServiceT }) {
  const live = isActive(svc);
  return (
    <Meter
      label="Compute units"
      aside={live ? `${rate(svc.cu.rate)} now` : "Not running"}
      figure={
        <>
          {cu(svc.cu.used)}
          <span className="soft"> used{live && svc.cu.reserved ? ` of ${cu(svc.cu.used + svc.cu.reserved)} at most` : ""}</span>
        </>
      }
      segments={[
        { label: "Used", value: svc.cu.used, color: "var(--ink)" },
        { label: "Reserved", value: live ? svc.cu.reserved : 0, color: "var(--series-3)" },
      ]}
      scale={Math.max(svc.cu.used + (live ? svc.cu.reserved : 0), 0.0001)}
      format={(n) => `${cu(n)} CU`}
      legend={live && svc.cu.reserved > 0}
    />
  );
}

function Details({ svc }: { svc: ServiceT }) {
  const s = svc.spec;
  const command = [...(s.command ?? []), ...(s.args ?? [])];
  const items: [React.ReactNode, React.ReactNode][] = [
    ["ID", <span className="mono">{svc.id}</span>],
    [
      "Owner",
      <>
        <Avatar name={svc.owner} seed={svc.owner} size={18} /> {svc.owner}
      </>,
    ],
    [
      "Image",
      <span className="mono" style={{ overflowWrap: "anywhere" }}>
        {svc.image || s.image}
      </span>,
    ],
  ];
  if (command.length) {
    items.push([
      "Command",
      <span className="mono" style={{ overflowWrap: "anywhere" }}>
        {joinWords(command)}
      </span>,
    ]);
  }
  items.push(["Port", <span className="mono">{s.port}</span>]);
  items.push(["Replicas", isActive(svc) ? `${svc.ready_replicas} of ${s.replicas ?? 1} ready` : String(s.replicas ?? 1)]);
  items.push(["Resources", `${resourcesLabel(s.resources)} each`]);
  if (svc.nodes?.length) {
    items.push(["Nodes", <Chips items={svc.nodes} />]);
  }
  items.push([
    "In the cluster",
    <span className="mono" style={{ overflowWrap: "anywhere" }}>
      {svc.internal_address}
    </span>,
  ]);
  if (s.pipeline) {
    items.push([
      "Pipeline",
      <a href={paths.pipeline(s.pipeline)} onClick={(e) => linkTo(e, paths.pipeline(s.pipeline!))}>
        {s.pipeline}
      </a>,
    ]);
  }
  if (s.secrets?.length) {
    items.push(["Secrets", <Chips items={s.secrets.map((r) => r.name)} />]);
  }
  if (s.volumes?.length) {
    items.push(["Volumes", <Chips items={s.volumes.map((v) => v.name)} />]);
  }
  items.push(["Created", dateTime(svc.created_at)]);
  return <Kv items={items} />;
}

function linkTo(e: React.MouseEvent, href: string) {
  if (e.metaKey || e.ctrlKey || e.shiftKey || e.button !== 0) {
    return;
  }
  e.preventDefault();
  navigate(href);
}

function Logs({ svc }: { svc: ServiceT }) {
  const [replica, setReplica] = useState("all");
  const [stamps, setStamps] = useState(false);
  const replicas = svc.spec.replicas ?? 1;
  const active = isActive(svc);
  // Follow while it runs; decided when the view opens, so the stream isn't restarted on each change.
  const follow = useMemo(() => active, [replica]); // eslint-disable-line react-hooks/exhaustive-deps
  const stream = useTextStream(serviceLogsRequest(svc.id, { follow: follow || undefined, replica: replica === "all" ? undefined : Number(replica), timestamps: stamps || undefined }));
  const status =
    stream.status === "loading" ? (
      <>
        <Spinner size={11} /> Loading
      </>
    ) : stream.status === "streaming" && follow ? (
      <>
        <span className="state-dot" style={{ background: "var(--info-dot)" }} /> Following
      </>
    ) : stream.status === "error" ? (
      <>
        <Icon name="alert-triangle" size={12} /> Stopped
        <button type="button" className="night-btn" onClick={stream.retry}>
          Reconnect
        </button>
      </>
    ) : stream.trimmed ? (
      "Newest lines"
    ) : null;
  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
      <LogViewer
        name={svc.spec.name}
        lines={stream.lines}
        status={status}
        empty={
          stream.status === "error"
            ? stream.error instanceof ApiError
              ? stream.error.message
              : "The log stream stopped. Reconnect to read it again."
            : stream.status === "loading"
              ? "Loading the log."
              : active
                ? "Nothing has been written yet."
                : "It isn't running, and nothing was kept from before."
        }
        controls={
          <button type="button" className="night-btn" aria-pressed={stamps} onClick={() => setStamps((s) => !s)}>
            <Icon name="clock" size={13} /> Times
          </button>
        }
      />
      {replicas > 1 ? (
        <div className="toolbar">
          <Picker
            compact
            label="Replica"
            value={replica}
            onChange={setReplica}
            options={[
              { value: "all", title: "All replicas", desc: "Each line marked with its replica." },
              ...Array.from({ length: replicas }, (_, i) => ({ value: String(i), title: `Replica ${i}` })),
            ]}
          />
        </div>
      ) : null}
    </div>
  );
}

export function dotFor(kind: string): string {
  if (/fail|error|kill|oom|lost|crash|degrad|expire/i.test(kind)) {
    return "var(--err-dot)";
  }
  if (/ready|running|succeed|finish|complete|extend/i.test(kind)) {
    return "var(--ok-dot)";
  }
  if (/start|deploy|roll|scale|restart|creat/i.test(kind)) {
    return "var(--info-dot)";
  }
  if (/stop|suspend|wait/i.test(kind)) {
    return "var(--wait-dot)";
  }
  return "var(--ink-faint)";
}

function Events({ svc }: { svc: ServiceT }) {
  const events = useResource((signal) => getServiceEvents(svc.id, { signal }), [svc.id], { live: { topics: ["service"], id: svc.id } });
  if (events.loading) {
    return <RowsSkeleton rows={4} lead={false} end={false} />;
  }
  if (events.error) {
    return <ErrorState error={events.error} onRetry={() => void events.reload()} />;
  }
  if (!events.data?.length) {
    return <EmptyState compact icon="history" title="No events yet" />;
  }
  return (
    <ol className="timeline">
      {events.data.map((e, i) => (
        <li key={i} className="timeline-item">
          <span className="timeline-time">
            <RelativeTime at={e.at} />
          </span>
          <span className="timeline-rail">
            <span className="timeline-dot" style={{ "--dot": dotFor(e.kind) } as React.CSSProperties} />
          </span>
          <span className="timeline-body">
            {e.message} <span className="timeline-kind mono">{e.kind}</span>
          </span>
        </li>
      ))}
    </ol>
  );
}

export function ServicePage({ id }: { id: string }) {
  const me = useMe();
  const svc = useResource((signal) => getService(id, { signal }), [id], { live: { topics: ["service"], id } });
  useTitle(svc.data?.spec.name ?? "Service");
  const [tab, setTab] = useState<Tab>("logs");
  const [dialog, setDialog] = useState<Dialog>(null);
  const set = (s: ServiceT) => svc.set(() => s);
  const actions = useServiceActions(svc.data, set);
  const back = { href: paths.services(), label: "Services" };

  if (svc.loading) {
    return (
      <Page>
        <PageHeader title={<Bone w={180} h={22} />} back={back} />
        <div className="grid-2 is-top">
          <Card pad>
            <Bone w="60%" h={14} />
          </Card>
          <Card pad>
            <Bone w="40%" h={14} />
          </Card>
        </div>
        <Card>
          <RowsSkeleton rows={6} lead={false} />
        </Card>
      </Page>
    );
  }
  if (svc.error || !svc.data) {
    const missing = svc.error instanceof ApiError && svc.error.status === 404;
    return (
      <Page>
        <PageHeader title="Service" back={back} />
        <Card>
          {missing ? (
            <EmptyState
              icon="search"
              title="No such service"
              line={`Nothing has the ID ${id}, or it belongs to someone else.`}
              action={<Button onClick={() => navigate(paths.services())}>All services</Button>}
            />
          ) : (
            <ErrorState error={svc.error} onRetry={() => void svc.reload()} />
          )}
        </Card>
      </Page>
    );
  }
  const s = svc.data;
  const close = () => setDialog(null);
  return (
    <Page>
      <PageHeader
        title={s.spec.name}
        back={back}
        lead={
          <>
            <ServiceState service={s} />
            {s.owner !== me.user.username ? <Badge tone="grey">{s.owner.toUpperCase()}</Badge> : null}
          </>
        }
      >
        <Actions svc={s} actions={actions} open={setDialog} persistentAllowed={me.user.policy.persistent_services} />
      </PageHeader>

      <div className="grid-2 is-top">
        <Card pad>
          <div style={{ display: "flex", flexDirection: "column", gap: 14 }}>
            <StatusLine svc={s} />
            <UrlLines service={s} />
            <p className="soft" style={{ fontSize: 13, display: "flex", gap: 8, alignItems: "flex-start" }}>
              <Icon name={exposureOf(s.spec.expose) === "open" ? "lock-open" : "lock-access"} size={14} />
              <span>{accessLine(s.spec.expose, s.owner)}</span>
            </p>
            <Details svc={s} />
          </div>
        </Card>
        <div style={{ display: "flex", flexDirection: "column", gap: 14, minWidth: 0 }}>
          <Card pad>
            <Lifetime svc={s} onAdd={() => setDialog("time")} />
          </Card>
          <Card pad>
            <Cost svc={s} />
          </Card>
        </div>
      </div>

      <Section>
        <div className="toolbar">
          <Segmented
            label="Service views"
            value={tab}
            onChange={setTab}
            options={[
              { value: "logs", label: "Logs", icon: "terminal-2" },
              { value: "events", label: "Events", icon: "history" },
              { value: "spec", label: "Spec", icon: "file-code" },
            ]}
          />
        </div>
        <div className="settle" key={tab}>
          {tab === "logs" ? (
            <Logs svc={s} />
          ) : tab === "events" ? (
            <Card>
              <Events svc={s} />
            </Card>
          ) : (
            <CodeBlock code={JSON.stringify(s.spec, null, 2)} lang="json" label="Service spec" maxHeight={560} />
          )}
        </div>
      </Section>

      <ScaleDialog svc={s} open={dialog === "scale"} onClose={close} set={set} />
      <ImageDialog svc={s} open={dialog === "image"} onClose={close} set={set} />
      <TimeDialog svc={s} open={dialog === "time"} onClose={close} set={set} start={s.state === "expired"} />
      <DeleteDialog svc={s} open={dialog === "delete"} onClose={close} />
    </Page>
  );
}
