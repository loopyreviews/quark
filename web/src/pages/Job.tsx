// One job: its state and why, what it costs, its live logs, its events and its spec, and the
// actions that fit its state. The next step (Retry, Release) is a visible button; the rest
// (priority, hold, copy, cancel) sit in the ⋯ menu, cancel last and in red.
import { useEffect, useMemo, useRef, useState } from "react";
import { ApiError } from "../api/client.ts";
import { cancelJob, getJob, getJobEvents, patchJob, retryJob } from "../api/endpoints.ts";
import { PRIORITIES, isTerminal, type Job as JobT, type Priority } from "../api/types.ts";
import { cu, dateTime, duration, elapsed, rate, resourcesLabel } from "../lib/format.ts";
import { PRIORITY, PRIORITY_NAME, canCancel, canHold, canRetry, reasonLabel } from "../lib/jobs.ts";
import { useLogStream } from "../lib/logs.ts";
import { useResource } from "../lib/resource.ts";
import { joinWords } from "../lib/shell.ts";
import { navigate, paths } from "../router.ts";
import { useMe } from "../session.tsx";
import { useTitle } from "../shell/frame.tsx";
import { CodeBlock } from "../ui/CodeBlock.tsx";
import { Avatar, Badge, Button, Chips, IconButton, MonoPill, Spinner, copyText } from "../ui/controls.tsx";
import { Picker, Segmented } from "../ui/fields.tsx";
import { Icon } from "../ui/icons/Icon.tsx";
import { LogViewer } from "../ui/LogViewer.tsx";
import { Meter } from "../ui/Meter.tsx";
import { Menu, MenuOption, MenuRow, MenuSeparator, Modal, Submenu, useMenu, useToast } from "../ui/overlay.tsx";
import { Bone, Card, EmptyState, ErrorState, Kv, Page, PageHeader, RowsSkeleton, Section } from "../ui/page.tsx";
import { Elapsed, RelativeTime } from "../ui/RelativeTime.tsx";
import { JobState, PriorityBadge, ReasonChip } from "./parts.tsx";

type Tab = "logs" | "events" | "spec";

function useJobActions(job: JobT | null, set: (j: JobT) => void) {
  const toast = useToast();
  const [busy, setBusy] = useState<string | null>(null);
  const run = async (what: string, fn: () => Promise<JobT | null>, after?: (j: JobT) => void) => {
    setBusy(what);
    try {
      const j = await fn();
      if (j) {
        set(j);
        after?.(j);
      }
    } catch (e) {
      toast({ kind: "error", message: e instanceof ApiError ? e.message : "That didn't work. Try again." });
    } finally {
      setBusy(null);
    }
  };
  return {
    busy,
    retry: () => job && run("retry", () => retryJob(job.id), (j) => j.id !== job.id && navigate(paths.job(j.id))),
    cancel: () => job && run("cancel", () => cancelJob(job.id)),
    hold: (held: boolean) => job && run(held ? "hold" : "release", () => patchJob(job.id, { held })),
    priority: (p: Priority) => job && run("priority", () => patchJob(job.id, { priority: p })),
  };
}

function Actions({ job, actions }: { job: JobT; actions: ReturnType<typeof useJobActions> }) {
  const menu = useMenu();
  const [confirm, setConfirm] = useState(false);
  const priority = job.spec.priority ?? "normal";
  return (
    <>
      {canRetry(job) ? (
        <Button tone="primary" icon="refresh" busy={actions.busy === "retry"} onClick={() => void actions.retry()}>
          Retry
        </Button>
      ) : null}
      {job.state === "queued" && job.held ? (
        <Button tone="primary" icon="player-play" busy={actions.busy === "release"} onClick={() => void actions.hold(false)}>
          Release
        </Button>
      ) : null}
      <IconButton ref={menu.anchor} icon="dots" label="More actions" aria-haspopup="menu" aria-expanded={menu.open} onClick={menu.toggle} />
      <Menu anchor={menu.anchor} open={menu.open} onClose={menu.close} label="Job actions" align="end" width={220}>
        {job.state === "queued" ? (
          <Submenu icon="flag" label="Priority" width={300}>
            {PRIORITIES.map((p) => (
              <MenuOption
                key={p}
                icon={PRIORITY[p].icon}
                title={PRIORITY_NAME[p]}
                desc={PRIORITY[p].desc}
                selected={p === priority}
                onSelect={() => {
                  menu.close();
                  if (p !== priority) {
                    void actions.priority(p);
                  }
                }}
              />
            ))}
          </Submenu>
        ) : null}
        {canHold(job) && !job.held ? (
          <MenuRow
            icon="player-pause"
            label="Hold"
            onSelect={() => {
              menu.close();
              void actions.hold(true);
            }}
          />
        ) : null}
        <MenuRow
          icon="copy"
          label="Copy ID"
          detail={<span className="mono">{job.id}</span>}
          onSelect={() => {
            menu.close();
            void copyText(job.id);
          }}
        />
        {canCancel(job) ? (
          <>
            <MenuSeparator />
            <MenuRow
              icon="ban"
              label="Cancel"
              danger
              onSelect={() => {
                menu.close();
                setConfirm(true);
              }}
            />
          </>
        ) : null}
      </Menu>
      <Modal
        open={confirm}
        onClose={() => setConfirm(false)}
        title={`Cancel ${job.spec.name}?`}
        line={job.state === "queued" ? "It leaves the queue and never starts." : "Its pods are stopped now. The units it used so far still count."}
        locked={actions.busy === "cancel"}
        footer={
          <>
            <Button size="pill" block onClick={() => setConfirm(false)} disabled={actions.busy === "cancel"}>
              Keep it
            </Button>
            <Button
              tone="danger"
              size="pill"
              block
              busy={actions.busy === "cancel"}
              onClick={async () => {
                await actions.cancel();
                setConfirm(false);
              }}
            >
              Cancel job
            </Button>
          </>
        }
      />
    </>
  );
}

/** The state, in a sentence: why it waits, why it ended, or what it is doing. */
function StatusLine({ job }: { job: JobT }) {
  const reason = reasonLabel(job);
  let line: React.ReactNode = job.message;
  if (!line) {
    if (job.state === "running" && job.started_at) {
      line = (
        <>
          Running for <Elapsed from={job.started_at} /> on {job.nodes?.join(", ") || "the cluster"}.
        </>
      );
    } else if (job.state === "succeeded") {
      line = "Finished with exit code 0.";
    } else if (job.state === "starting") {
      line = "Admitted; pulling the image and starting its pods.";
    }
  }
  if (!line && !reason) {
    return null;
  }
  return (
    <div className="card-pad" style={{ display: "flex", gap: 10, alignItems: "flex-start" }}>
      <Icon name={job.state === "failed" || job.state === "timed_out" ? "alert-triangle" : job.state === "queued" ? "hourglass" : "info-circle"} size={16} className="soft" />
      <div style={{ display: "flex", flexDirection: "column", gap: 4, minWidth: 0 }}>
        <span>{line ?? reason}</span>
        {job.state === "queued" && job.queue ? (
          <span className="soft" style={{ fontSize: 12.5 }}>
            {job.queue.position > 0 ? `Position ${job.queue.position} in the queue` : "Next in the queue"}
            {job.queue.estimated_start ? (
              <>
                {" "}
                · expected to start <RelativeTime at={job.queue.estimated_start} kind="until" />
              </>
            ) : null}
            {job.queue.waiting_on?.length ? <> · waiting on {job.queue.waiting_on.join(", ")}</> : null}
          </span>
        ) : null}
      </div>
    </div>
  );
}

function Cost({ job }: { job: JobT }) {
  const live = job.state === "running" || job.state === "starting";
  return (
    <Meter
      label="Compute units"
      aside={live ? `${rate(job.cu.rate)} now` : rate(job.cu.rate)}
      figure={
        <>
          {cu(job.cu.used)}
          <span className="soft"> used{isTerminal(job.state) ? "" : ` of ${cu(job.cu.used + job.cu.reserved)} at most`}</span>
        </>
      }
      segments={[
        { label: "Used", value: job.cu.used, color: "var(--ink)" },
        { label: "Reserved", value: isTerminal(job.state) ? 0 : job.cu.reserved, color: "var(--series-3)" },
      ]}
      scale={Math.max(job.cu.used + job.cu.reserved, 0.0001)}
      format={(n) => `${cu(n)} CU`}
      legend={!isTerminal(job.state)}
    />
  );
}

function Details({ job }: { job: JobT }) {
  const s = job.spec;
  const command = [...(s.command ?? []), ...(s.args ?? [])];
  const items: [React.ReactNode, React.ReactNode][] = [
    ["ID", <span className="mono">{job.id}</span>],
    [
      "Owner",
      <>
        <Avatar name={job.owner} seed={job.owner} src={job.owner_avatar_url} size={18} /> {job.owner}
      </>,
    ],
    ["Image", <span className="mono" style={{ overflowWrap: "anywhere" }}>{job.image ?? s.image ?? "Native runtime"}</span>],
  ];
  if (command.length) {
    items.push(["Command", <span className="mono" style={{ overflowWrap: "anywhere" }}>{joinWords(command)}</span>]);
  }
  items.push(["Resources", resourcesLabel(s.resources, s.workers)]);
  items.push(["Priority", <PriorityBadge job={job} always />]);
  if (s.pool || s.node) {
    items.push(["Placement", s.node ? `Node ${s.node}` : `Pool ${s.pool}`]);
  }
  if (s.after?.length) {
    items.push(["After", <Chips items={s.after} />]);
  }
  items.push(["Submitted", dateTime(job.submitted_at)]);
  if (job.started_at) {
    items.push(["Started", dateTime(job.started_at)]);
  }
  if (job.finished_at) {
    items.push(["Finished", `${dateTime(job.finished_at)}${job.started_at ? `, after ${duration(elapsed(job.started_at, job.finished_at))}` : ""}`]);
  }
  items.push(["Time limit", duration(job.max_runtime)]);
  if (job.attempt > 1 || (s.retries ?? 0) > 0) {
    items.push(["Attempt", `${job.attempt} of ${(s.retries ?? 0) + 1}`]);
  }
  if (job.exit_code !== undefined) {
    items.push(["Exit code", <MonoPill>{job.exit_code}</MonoPill>]);
  }
  if (job.nodes?.length) {
    items.push(["Nodes", <Chips items={job.nodes} />]);
  }
  return <Kv items={items} />;
}

function Logs({ job }: { job: JobT }) {
  const [attempt, setAttempt] = useState(job.attempt);
  const [worker, setWorker] = useState<string>("all");
  const [stamps, setStamps] = useState(false);
  // Follow only while this attempt can still write; decided when the attempt is picked, so the
  // stream isn't restarted the moment the job ends (the follow request ends by itself).
  const follow = useMemo(() => attempt === job.attempt && !isTerminal(job.state), [attempt]); // eslint-disable-line react-hooks/exhaustive-deps
  const stream = useLogStream(job.id, { follow, attempt, worker: worker === "all" ? undefined : Number(worker), timestamps: stamps });
  const workers = job.spec.workers ?? 1;

  // A retry makes a new attempt: move to it.
  const lastAttempt = useRef(job.attempt);
  useEffect(() => {
    if (job.attempt !== lastAttempt.current) {
      lastAttempt.current = job.attempt;
      setAttempt(job.attempt);
    }
  }, [job.attempt]);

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
        name={job.spec.name}
        lines={stream.lines}
        status={status}
        empty={
          stream.status === "error"
            ? stream.error instanceof ApiError
              ? stream.error.message
              : "The log stream stopped. Reconnect to read it again."
            : job.state === "queued"
              ? "It hasn't started, so there is nothing to read yet."
              : stream.status === "loading"
                ? "Loading the log."
                : "Nothing has been written yet."
        }
        controls={
          <>
            <button type="button" className="night-btn" aria-pressed={stamps} onClick={() => setStamps((s) => !s)}>
              <Icon name="clock" size={13} /> Times
            </button>
          </>
        }
      />
      {job.attempt > 1 || workers > 1 ? (
        <div className="toolbar">
          {job.attempt > 1 ? (
            <Picker
              compact
              label="Attempt"
              value={String(attempt)}
              onChange={(v) => setAttempt(Number(v))}
              options={Array.from({ length: job.attempt }, (_, i) => ({ value: String(i + 1), title: `Attempt ${i + 1}`, desc: i + 1 === job.attempt ? "The latest" : undefined }))}
            />
          ) : null}
          {workers > 1 ? (
            <Picker
              compact
              label="Worker"
              value={worker}
              onChange={setWorker}
              options={[{ value: "all", title: "All workers", desc: "Each line marked with its worker." }, ...Array.from({ length: workers }, (_, i) => ({ value: String(i), title: `Worker ${i}` }))]}
            />
          ) : null}
        </div>
      ) : null}
    </div>
  );
}

function Events({ job }: { job: JobT }) {
  const events = useResource((signal) => getJobEvents(job.id, { signal }), [job.id], { live: { topics: ["job"], id: job.id } });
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

function dotFor(kind: string): string {
  if (/fail|error|kill|oom|lost|timeout|timed/i.test(kind)) {
    return "var(--err-dot)";
  }
  if (/succeed|finish|complete/i.test(kind)) {
    return "var(--ok-dot)";
  }
  if (/start|run|admit|schedul/i.test(kind)) {
    return "var(--info-dot)";
  }
  if (/queue|wait|hold|preempt/i.test(kind)) {
    return "var(--wait-dot)";
  }
  return "var(--ink-faint)";
}

export function JobPage({ id }: { id: string }) {
  const me = useMe();
  const job = useResource((signal) => getJob(id, { signal }), [id], { live: { topics: ["job"], id } });
  useTitle(job.data?.spec.name ?? "Job");
  const [tab, setTab] = useState<Tab>("logs");
  const actions = useJobActions(job.data, (j) => job.set(() => j));
  const back = { href: paths.jobs(), label: "Jobs" };

  if (job.loading) {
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
  if (job.error || !job.data) {
    const missing = job.error instanceof ApiError && job.error.status === 404;
    return (
      <Page>
        <PageHeader title="Job" back={back} />
        <Card>
          {missing ? (
            <EmptyState
              icon="search"
              title="No such job"
              line={`Nothing has the ID ${id}, or it belongs to someone else. Finished jobs are removed after their retention ends.`}
              action={<Button onClick={() => navigate(paths.jobs())}>All jobs</Button>}
            />
          ) : (
            <ErrorState error={job.error} onRetry={() => void job.reload()} />
          )}
        </Card>
      </Page>
    );
  }
  const j = job.data;
  return (
    <Page>
      <PageHeader
        title={j.spec.name}
        back={back}
        lead={
          <>
            <JobState job={j} />
            {j.state === "queued" ? <ReasonChip job={j} /> : null}
            {j.owner !== me.user.username ? <Badge tone="grey">{j.owner.toUpperCase()}</Badge> : null}
          </>
        }
      >
        <Actions job={j} actions={actions} />
      </PageHeader>

      <div className="grid-2 is-top">
        <Card>
          <StatusLine job={j} />
          <div className="card-pad" style={{ paddingTop: 4 }}>
            <Details job={j} />
          </div>
        </Card>
        <Card pad>
          <Cost job={j} />
        </Card>
      </div>

      <Section>
        <div className="toolbar">
          <Segmented
            label="Job views"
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
            <Logs job={j} />
          ) : tab === "events" ? (
            <Card>
              <Events job={j} />
            </Card>
          ) : (
            <CodeBlock code={JSON.stringify(j.spec, null, 2)} lang="json" label="Job spec" maxHeight={560} />
          )}
        </div>
      </Section>
    </Page>
  );
}
