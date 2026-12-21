// Submit a job, in steps as a cloud console lays a creation out: what runs, what it gets, what it
// mounts, how it queues, then a review of all four before anything is sent. A rail on the left names the steps;
// on the right, what it would cost and when it would start, estimated by the server as the fields
// change. Every field is checked with the server's rules and the person's own limits, and a step
// is not left while one of its fields is wrong.
import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { estimateJob, submitJob } from "../api/endpoints.ts";
import { newIdempotencyKey } from "../api/client.ts";
import { listVolumes } from "../api/resource-endpoints.ts";
import type { Volume } from "../api/resource-types.ts";
import { PRIORITIES, type Estimate, type JobSpec, type Policy, type Priority, type WindowUsage } from "../api/types.ts";
import { cu, duration, durationSpec, memLabel, plural, rate, until } from "../lib/format.ts";
import { currentEstimate, useEstimate } from "../lib/estimate.ts";
import { PRIORITY, PRIORITY_NAME } from "../lib/jobs.ts";
import { formatCpuMillis, formatMemoryMib, gib, parseCpu, parseDuration, parseMemory } from "../lib/quantity.ts";
import { useResource } from "../lib/resource.ts";
import { splitWords } from "../lib/shell.ts";
import { countError, envNameError, imageError, nameError } from "../lib/validation.ts";
import { navigate, paths } from "../router.ts";
import { useMe } from "../session.tsx";
import { useTitle } from "../shell/frame.tsx";
import { Badge, Button, Spinner } from "../ui/controls.tsx";
import { Picker, TextArea, TextField } from "../ui/fields.tsx";
import { sortViolations, useForm } from "../ui/form.ts";
import { Icon } from "../ui/icons/Icon.tsx";
import { Meter } from "../ui/Meter.tsx";
import { Card, ErrorLine, Kv, Page, PageHeader, SettingRow, Settings } from "../ui/page.tsx";
import { useNow } from "../ui/RelativeTime.tsx";
import { StepActions, Steps, type StepItem } from "../ui/steps.tsx";
import { MountEditor } from "./volumes/MountEditor.tsx";
import { firstProblem, homeNode, mountProblems, nodeConflict, toVolumeMounts, type Mount } from "./volumes/mounts.ts";

type Values = {
  name: string;
  image: string;
  command: string;
  cpu: string;
  memory: string;
  gpu: string;
  workers: string;
  max_runtime: string;
  priority: Priority;
  retries: string;
  env: string;
  after: string;
  volumes: Mount[];
};

const KEYS: (keyof Values & string)[] = ["name", "image", "command", "cpu", "memory", "gpu", "workers", "max_runtime", "priority", "retries", "env", "after", "volumes"];

/** Where each field lands in the request, for the server's violations. */
const PATHS: Partial<Record<keyof Values & string, string>> = {
  cpu: "resources.cpu",
  memory: "resources.memory",
  gpu: "resources.gpu",
};

const RANK: Record<Priority, number> = { low: 0, normal: 1, high: 2, urgent: 3 };

type StepKey = "details" | "resources" | "storage" | "queue" | "review";
type FormStep = Exclude<StepKey, "review">;

const STEPS: StepItem<StepKey>[] = [
  { key: "details", label: "Details" },
  { key: "resources", label: "Resources" },
  { key: "storage", label: "Storage" },
  { key: "queue", label: "Queue" },
  { key: "review", label: "Review" },
];

/** The fields each step holds: what must be right before the step is left. Exported for tests. */
export const STEP_FIELDS: Record<FormStep, (keyof Values & string)[]> = {
  details: ["name", "image", "command", "env"],
  resources: ["cpu", "memory", "gpu", "workers", "max_runtime"],
  storage: ["volumes"],
  queue: ["priority", "retries", "after"],
};
const FORM_STEPS = Object.keys(STEP_FIELDS) as FormStep[];

/** Parses `KEY=value` lines. Exported for tests. */
export function parseEnv(text: string): { ok: true; env: Record<string, string> } | { ok: false; error: string } {
  const env: Record<string, string> = {};
  const lines = text.split("\n");
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i].trim();
    if (!line || line.startsWith("#")) {
      continue;
    }
    const eq = line.indexOf("=");
    if (eq <= 0) {
      return { ok: false, error: `Line ${i + 1} needs the form NAME=value.` };
    }
    const name = line.slice(0, eq).trim();
    const err = envNameError(name);
    if (err) {
      return { ok: false, error: `Line ${i + 1}: ${err}` };
    }
    if (name in env) {
      return { ok: false, error: `${name} is set more than once.` };
    }
    env[name] = line.slice(eq + 1);
  }
  return { ok: true, env };
}

export function parseAfter(text: string): string[] {
  return text
    .split(/[\s,]+/)
    .map((s) => s.trim())
    .filter(Boolean);
}

/** `volumes` is what the person has, or null while that is still loading. */
function rules(policy: Policy, volumes: Volume[] | null) {
  return {
    volumes: (v: Mount[]) => firstProblem(mountProblems(v, volumes)) ?? nodeConflict(v, volumes),
    name: (v: string) => nameError("Name", v.trim()),
    image: (v: string) => imageError(v),
    command: (v: string) => {
      const r = splitWords(v);
      return r.ok ? null : r.error;
    },
    cpu: (v: string) => {
      const r = parseCpu(v);
      if (!r.ok) {
        return r.error;
      }
      if (r.value === 0) {
        return "Give each worker some CPU, like 2 or 500m.";
      }
      const max = parseCpu(policy.max_cpu);
      return max.ok && r.value > max.value ? `Your limit is ${formatCpuMillis(max.value)} CPU per worker.` : null;
    },
    memory: (v: string) => {
      const r = parseMemory(v);
      if (!r.ok) {
        return r.error;
      }
      if (r.value < 16) {
        return "Memory must be at least 16Mi.";
      }
      const max = parseMemory(policy.max_memory);
      return max.ok && r.value > max.value ? `Your limit is ${formatMemoryMib(max.value)} per worker.` : null;
    },
    gpu: (v: string) => countError("GPUs", v, 0, policy.max_gpu),
    workers: (v: string) => countError("Workers", v, 1, policy.max_workers),
    max_runtime: (v: string) => {
      if (!v.trim()) {
        return null;
      }
      const r = parseDuration(v);
      if (!r.ok) {
        return r.error;
      }
      if (r.value === 0) {
        return "The time limit must be above zero, like 30m or 2h.";
      }
      return r.value > policy.max_runtime ? `Your limit is ${durationSpec(policy.max_runtime)}.` : null;
    },
    retries: (v: string) => countError("Retries", v, 0, 10),
    env: (v: string) => {
      const r = parseEnv(v);
      return r.ok ? null : r.error;
    },
    after: (v: string) => {
      const ids = parseAfter(v);
      const dup = ids.find((id, i) => ids.indexOf(id) !== i);
      return dup ? `${dup} is listed twice.` : null;
    },
  };
}

/** The request the form describes, or null while any field is wrong. Exported for tests. */
export function toSpec(v: Values): JobSpec | null {
  const cpu = parseCpu(v.cpu);
  const mem = parseMemory(v.memory);
  const words = splitWords(v.command);
  const env = parseEnv(v.env);
  if (!cpu.ok || !mem.ok || !words.ok || !env.ok || !v.name.trim() || !v.image.trim()) {
    return null;
  }
  const spec: JobSpec = {
    name: v.name.trim(),
    image: v.image.trim(),
    resources: { cpu: v.cpu.trim(), memory: v.memory.trim(), gpu: Number(v.gpu) || 0 },
    workers: Number(v.workers) || 1,
    priority: v.priority,
  };
  if (words.words.length) {
    spec.command = words.words;
  }
  if (v.max_runtime.trim()) {
    spec.max_runtime = v.max_runtime.trim();
  }
  if (Number(v.retries) > 0) {
    spec.retries = Number(v.retries);
  }
  if (Object.keys(env.env).length) {
    spec.env = env.env;
  }
  const after = parseAfter(v.after);
  if (after.length) {
    spec.after = after;
  }
  if (v.volumes.length) {
    spec.volumes = toVolumeMounts(v.volumes);
  }
  return spec;
}

function Projection({ title, w, cost }: { title: string; w: WindowUsage; cost: number }) {
  const over = w.limit != null && w.used + w.reserved + cost > w.limit;
  return (
    <Meter
      compact
      label={title}
      aside={w.limit != null ? `${cu(w.used + w.reserved + cost)} of ${cu(w.limit)} CU` : "No limit"}
      segments={[
        { label: "Used", value: w.used, color: "var(--ink)" },
        { label: "Reserved", value: w.reserved, color: "var(--series-3)" },
        { label: "This job", value: cost, color: over ? "var(--red)" : "var(--series-2)" },
      ]}
      limit={w.limit}
      scale={w.limit == null ? Math.max(1, (w.used + w.reserved + cost) * 1.2) : undefined}
      format={(n) => `${cu(n)} CU`}
    />
  );
}

/** `home` is the node the job's volumes hold it to, when they do. */
function EstimatePanel({ estimate, loading, stale, error, home }: { estimate: Estimate | null; loading: boolean; stale: boolean; error: unknown; home?: string | null }) {
  const now = useNow();
  if (!estimate) {
    return (
      <Card pad>
        <div className="section-head" style={{ marginBottom: 6 }}>
          <h2 className="card-title">Estimate</h2>
          {loading ? <Spinner /> : null}
        </div>
        {error ? <ErrorLine error={error} /> : <p className="soft">Fill in the name, image and resources to see what it costs and when it starts.</p>}
      </Card>
    );
  }
  const e = estimate;
  const start = !e.schedulable
    ? { icon: "ban" as const, text: home ? `It can't start: ${home}, where its volumes live, has no room for one worker.` : "It can't start: no node is big enough for one worker." }
    : e.fits_now && e.queue_ahead === 0
      ? { icon: "player-play" as const, text: "It would start now." }
      : e.estimated_start
        ? { icon: "hourglass" as const, text: `It would start ${until(e.estimated_start, now)}, after ${plural(e.queue_ahead, "job")} ahead.` }
        : { icon: "hourglass" as const, text: `It would wait for room, behind ${plural(e.queue_ahead, "job")}.` };
  return (
    <Card pad>
      <div style={{ display: "flex", flexDirection: "column", gap: 14, opacity: stale ? 0.55 : 1, transition: "opacity var(--dur-hover) ease" }}>
        <div className="section-head">
          <h2 className="card-title">Estimate</h2>
          {loading ? <Spinner /> : null}
        </div>
        <div className="stats" style={{ "--stats-n": 2, margin: "0 -16px" } as React.CSSProperties}>
          <div className="stat" style={{ paddingTop: 0 }}>
            <span className="stat-label">Rate</span>
            <span className="stat-value">{rate(e.rate)}</span>
          </div>
          <div className="stat" style={{ paddingTop: 0 }}>
            <span className="stat-label">At most</span>
            <span className="stat-value">
              {cu(e.max_cost)} <span className="soft">CU</span>
            </span>
          </div>
        </div>
        <p style={{ display: "flex", gap: 8, alignItems: "flex-start" }}>
          <Icon name={start.icon} size={15} className="soft" />
          <span>{start.text}</span>
        </p>
        <p className="soft" style={{ fontSize: 12.5, marginTop: -8 }}>
          The most it can cost is the rate for its whole time limit of {duration(e.max_runtime)}.
        </p>
        <Projection title="This week" w={e.week} cost={e.max_cost} />
        <Projection title="This month" w={e.month} cost={e.max_cost} />
        {!e.within_limits ? (
          <p className="error-line">It would pass your limit, so it would wait until units free up or the window resets.</p>
        ) : null}
        {[...(e.warnings ?? []), ...(e.suggestions ?? [])].length ? (
          <ul style={{ display: "flex", flexDirection: "column", gap: 6, fontSize: 12.5 }}>
            {(e.warnings ?? []).map((w) => (
              <li key={w} style={{ display: "flex", gap: 8 }}>
                <span style={{ color: "var(--wait)", display: "inline-flex" }}>
                  <Icon name="alert-triangle" size={14} />
                </span>
                <span>{w}</span>
              </li>
            ))}
            {(e.suggestions ?? []).map((s) => (
              <li key={s} style={{ display: "flex", gap: 8 }} className="soft">
                <Icon name="sparkles" size={14} />
                <span>{s}</span>
              </li>
            ))}
          </ul>
        ) : null}
        {error ? <ErrorLine error={error} /> : null}
      </div>
    </Card>
  );
}

/** One step's values on the review, with the way back to change them. */
function ReviewCard({ title, onEdit, items, errors }: { title: string; onEdit: () => void; items: [ReactNode, ReactNode][]; errors: string[] }) {
  return (
    <Card pad>
      <div className="review-head">
        <h2 className="review-title">{title}</h2>
        <Button size="chip" icon="pencil" onClick={onEdit} aria-label={`Edit ${title.toLowerCase()}`}>
          Edit
        </Button>
      </div>
      <Kv items={items} />
      {errors.length ? (
        <p className="error-line" style={{ marginTop: 12 }}>
          {errors.join(" ")}
        </p>
      ) : null}
    </Card>
  );
}

const none = <span className="soft">None</span>;

export function NewJob() {
  useTitle("New job");
  const me = useMe();
  const policy = me.user.policy;
  // What mounts a volume changes as work comes and goes; volumes have no topic of their own.
  const volumes = useResource((signal) => listVolumes({ signal }), [], { live: { topics: ["job", "service"], owner: me.user.username } });
  const rulesFor = useMemo(() => rules(policy, volumes.data), [policy, volumes.data]);
  const form = useForm<Values>({
    initial: { name: "", image: "", command: "", cpu: "1", memory: "2Gi", gpu: "0", workers: "1", max_runtime: "", priority: "normal", retries: "0", env: "", after: "", volumes: [] },
    required: { name: "Name the job.", image: "Give an image to run." },
    rules: rulesFor,
    paths: PATHS,
  });
  const [step, setStep] = useState<StepKey>("details");
  const [reached, setReached] = useState(0);
  // Steps the person tried to leave while something was missing: they say what, from then on.
  const [asked, setAsked] = useState<ReadonlySet<FormStep>>(new Set());
  const at = STEPS.findIndex((s) => s.key === step);
  const main = useRef<HTMLDivElement>(null);

  const spec = form.valid ? toSpec(form.values) : null;
  const est = useEstimate(spec, (s, signal) => estimateJob(s, { signal }));
  const estimate = currentEstimate(est);
  // One key per distinct request: a double click sends the same key, a changed form a new one.
  const keys = useRef(new Map<string, string>());
  const keyFor = (k: string) => {
    if (!keys.current.has(k)) {
      keys.current.set(k, newIdempotencyKey());
    }
    return keys.current.get(k)!;
  };

  // The estimate checks the person's policy too; its violations sit under the fields they name.
  const policyErrors = useMemo(() => (estimate?.violations?.length && est.status === "ready" ? sortViolations(estimate.violations, KEYS, PATHS) : { fields: {}, rest: [] }), [estimate, est.status]);
  const policyOf = (k: keyof Values & string) => (policyErrors.fields as Record<string, string | undefined>)[k];
  const bind = <K extends keyof Values & string>(k: K) => {
    const f = form.field(k);
    return { ...f, error: f.error ?? policyOf(k) ?? null };
  };

  const maxRank = RANK[policy.max_priority];
  const blocked = Object.keys(policyErrors.fields).length > 0 || policyErrors.rest.length > 0;
  /** Whether a step holds a field that is wrong, by the form's rules or by the person's limits. */
  const stepWrong = (s: FormStep) => form.wrong(STEP_FIELDS[s]) || STEP_FIELDS[s].some((k) => policyOf(k));

  /** Opens a step. Going forward stops at the first step on the way that still has something wrong. */
  const go = (to: StepKey) => {
    let target = STEPS.findIndex((s) => s.key === to);
    for (let i = at; i < target; i++) {
      const s = STEPS[i].key;
      if (s !== "review" && stepWrong(s)) {
        form.touch(STEP_FIELDS[s]);
        setAsked((a) => (a.has(s) ? a : new Set(a).add(s)));
        target = i;
        break;
      }
    }
    setStep(STEPS[target].key);
    setReached((r) => Math.max(r, target));
  };

  // A new step starts at its first field, and at its top; the review at the card that leads it.
  const first = useRef(true);
  useEffect(() => {
    if (first.current) {
      first.current = false;
      return;
    }
    const el = main.current;
    if (!el) {
      return;
    }
    // From the page's top, so the rail and the title stay in view on a phone, where the rail lies above.
    el.closest(".page")?.scrollIntoView({ block: "start" });
    // Storage opens on its map, not inside the first row under it.
    ((step === "storage" ? null : el.querySelector<HTMLElement>("input:not(:disabled), textarea, button.picker")) ?? el).focus({ preventScroll: true });
  }, [step]);

  // What the server refuses on submit sits under its field, so the step that holds it is opened.
  const refused = form.serverFields as Record<string, string | undefined>;
  useEffect(() => {
    const s = FORM_STEPS.find((x) => STEP_FIELDS[x].some((k) => refused[k]));
    if (s) {
      setStep(s);
    }
  }, [refused]);

  const v = form.values;
  const cpu = parseCpu(v.cpu);
  const memory = parseMemory(v.memory);
  const envNames = (() => {
    const r = parseEnv(v.env);
    return r.ok ? Object.keys(r.env) : [];
  })();
  const after = parseAfter(v.after);
  const home = homeNode(v.volumes, volumes.data);
  const errorsOf = (s: FormStep) => STEP_FIELDS[s].map((k) => form.errorOf(k) ?? policyOf(k)).filter((e): e is string => !!e);

  return (
    <Page>
      <PageHeader title="New job" back={{ href: paths.jobs(), label: "Jobs" }} />
      <form
        className="wizard"
        noValidate
        onSubmit={(e) => {
          e.preventDefault();
          if (step !== "review") {
            go(STEPS[at + 1].key);
            return;
          }
          void form.submit(async (values) => {
            const s = toSpec(values);
            if (!s) {
              return;
            }
            const job = await submitJob(s, keyFor(JSON.stringify(s)));
            navigate(paths.job(job.id));
          });
        }}
      >
        <Steps steps={STEPS} current={step} reached={reached} onGo={go} label="Steps" />
        <div className="wizard-main" ref={main} tabIndex={-1} style={{ outline: 0 }}>
          {step === "details" ? (
            <Card>
              <Settings>
                <SettingRow name="Name" why="How it shows in lists and the queue.">
                  <TextField aria-label="Name" placeholder="train-resnet" autoFocus {...bind("name")} />
                </SettingRow>
                <SettingRow name="Image" why="The container image to run, from Quark's registry or any you can pull.">
                  <TextField aria-label="Image" mono placeholder="registry.example.com/ada/trainer:1.4" {...bind("image")} />
                </SettingRow>
                <SettingRow name="Command" why="Runs instead of the image's own. Quote words with spaces.">
                  <TextField aria-label="Command" mono placeholder="python train.py --epochs 20" {...bind("command")} />
                </SettingRow>
                <SettingRow name="Environment" why="One NAME=value per line." top>
                  <TextArea aria-label="Environment" mono rows={3} placeholder={"EPOCHS=20\nDATA_DIR=/data"} {...bind("env")} />
                </SettingRow>
              </Settings>
            </Card>
          ) : null}
          {step === "resources" ? (
            <Card>
              <Settings>
                <SettingRow name="CPU" why={`Per worker. Your limit is ${policy.max_cpu}.`}>
                  <TextField aria-label="CPU" mono suffix="cores" inputMode="decimal" {...bind("cpu")} />
                </SettingRow>
                <SettingRow name="Memory" why={`Per worker, like 16Gi or 512Mi. Your limit is ${policy.max_memory}.`}>
                  <TextField aria-label="Memory" mono {...bind("memory")} />
                </SettingRow>
                <SettingRow name="GPUs" why={policy.max_gpu ? `Per worker. Your limit is ${policy.max_gpu}.` : "Your role can't use GPUs."}>
                  <TextField aria-label="GPUs" mono inputMode="numeric" disabled={policy.max_gpu === 0} {...bind("gpu")} />
                </SettingRow>
                <SettingRow name="Workers" why="Copies that run together, each with the resources above.">
                  <TextField aria-label="Workers" mono inputMode="numeric" {...bind("workers")} />
                </SettingRow>
                <SettingRow name="Time limit" why={`It stops after this long, like 30m or 6h. Your limit is ${durationSpec(policy.max_runtime)}.`}>
                  <TextField aria-label="Time limit" mono placeholder="Default" {...bind("max_runtime")} />
                </SettingRow>
              </Settings>
            </Card>
          ) : null}
          {step === "storage" ? (
            <Card clip>
              <MountEditor
                mounts={v.volumes}
                onChange={(next) => form.set("volumes", next)}
                volumes={volumes}
                reveal={asked.has("storage") || form.submitted}
                error={refused.volumes ?? policyOf("volumes") ?? null}
              />
            </Card>
          ) : null}
          {step === "queue" ? (
            <Card>
              <Settings>
                <SettingRow name="Priority" why="Higher priorities start first. Your role goes up to the one shown last.">
                  <Picker
                    label="Priority"
                    value={form.values.priority}
                    onChange={(p) => form.set("priority", p)}
                    options={PRIORITIES.filter((p) => RANK[p] <= maxRank).map((p) => ({ value: p, title: PRIORITY_NAME[p], icon: PRIORITY[p].icon }))}
                    error={bind("priority").error}
                  />
                </SettingRow>
                <SettingRow name="Retries" why="Runs it again after a failure, up to this many times.">
                  <TextField aria-label="Retries" mono inputMode="numeric" {...bind("retries")} />
                </SettingRow>
                <SettingRow name="After" why="Job IDs that must finish first, separated by spaces.">
                  <TextField aria-label="After" mono placeholder="None" {...bind("after")} />
                </SettingRow>
              </Settings>
            </Card>
          ) : null}
          {step === "review" ? (
            <>
              <ReviewCard
                title="Details"
                onEdit={() => go("details")}
                errors={errorsOf("details")}
                items={[
                  ["Name", <span className="review-value">{v.name.trim()}</span>],
                  ["Image", <span className="review-value is-code">{v.image.trim()}</span>],
                  ["Command", v.command.trim() ? <span className="review-value is-code">{v.command.trim()}</span> : <span className="soft">The image's own</span>],
                  ["Environment", envNames.length ? <span className="review-value is-code">{envNames.join(", ")}</span> : none],
                ]}
              />
              <ReviewCard
                title="Resources"
                onEdit={() => go("resources")}
                errors={errorsOf("resources")}
                items={[
                  ["CPU", cpu.ok ? plural(cpu.value / 1000, "core") : v.cpu],
                  ["Memory", memory.ok ? formatMemoryMib(memory.value) : v.memory],
                  ["GPUs", Number(v.gpu) || 0],
                  ["Workers", Number(v.workers) || 1],
                  ["Time limit", v.max_runtime.trim() || (estimate ? duration(estimate.max_runtime) : <span className="soft">Default</span>)],
                ]}
              />
              <ReviewCard
                title="Storage"
                onEdit={() => go("storage")}
                errors={errorsOf("storage")}
                items={
                  v.volumes.length
                    ? v.volumes.map((m) => [
                        m.name.trim() || "New volume",
                        <span className="review-value">
                          <span className="mono">{m.path.trim()}</span>
                          {m.fresh ? ` · new${gib(m.size) > 0 ? `, ${memLabel(m.size)}` : ""}` : ""}
                          {m.read_only ? " · read only" : ""}
                        </span>,
                      ])
                    : [["Volumes", none]]
                }
              />
              <ReviewCard
                title="Queue"
                onEdit={() => go("queue")}
                errors={errorsOf("queue")}
                items={[
                  ["Priority", <Badge tone={PRIORITY[v.priority].tone}>{PRIORITY[v.priority].label}</Badge>],
                  ["Retries", Number(v.retries) || 0],
                  ["After", after.length ? <span className="review-value handle">{after.join(", ")}</span> : none],
                ]}
              />
              {policyErrors.rest.length ? <p className="error-line">{policyErrors.rest.join(" ")}</p> : null}
              <ErrorLine error={form.serverLine} />
            </>
          ) : null}
          <StepActions
            onCancel={() => navigate(paths.jobs())}
            onPrevious={at > 0 ? () => go(STEPS[at - 1].key) : undefined}
            next={step === "review" ? "Submit" : "Next"}
            nextIcon={step === "review" ? "player-play" : undefined}
            busy={form.busy}
            disabled={step === "review" ? !form.valid || blocked || !me.user.policy.submit_jobs : stepWrong(step)}
          />
        </div>
        <aside className="split-aside" aria-label="Estimate" aria-live="polite">
          <EstimatePanel estimate={estimate} loading={est.status === "loading"} stale={!spec || est.status === "loading"} error={est.status === "error" ? est.error : null} home={home?.node} />
        </aside>
      </form>
    </Page>
  );
}
