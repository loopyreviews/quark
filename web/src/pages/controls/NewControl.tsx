// Make a control: pick the jobs and services it acts on, what its buttons may do, and who may open
// it (never everyone: Quark sign-in or a password). Its address is shown before and after.
import { useMemo, useRef, useState } from "react";
import { listJobs } from "../../api/endpoints.ts";
import { newIdempotencyKey } from "../../api/client.ts";
import { createControl, listControls, listServicesBy, setSecret } from "../../api/resource-endpoints.ts";
import { CONTROL_ACTIONS, SECRET_MAX_BYTES, type Control, type ControlAction, type ControlSpec } from "../../api/resource-types.ts";
import { durationSpec, plural } from "../../lib/format.ts";
import { parseDuration } from "../../lib/quantity.ts";
import { useResource } from "../../lib/resource.ts";
import { exposeFor, hostnameError, privateUrl, publicUrl } from "../../lib/services.ts";
import { nameError } from "../../lib/validation.ts";
import { navigate, paths } from "../../router.ts";
import { useInfo, useMe } from "../../session.tsx";
import { useTitle } from "../../shell/frame.tsx";
import { ChoiceList, ValueLine, ValueLines, type Choice } from "../../ui/blocks.tsx";
import { PartOff, isOff } from "../../ui/PartOff.tsx";
import { Button, CopyButton } from "../../ui/controls.tsx";
import { CheckRow, SearchField, TextField } from "../../ui/fields.tsx";
import { useForm } from "../../ui/form.ts";
import { Icon } from "../../ui/icons/Icon.tsx";
import { Card, ErrorLine, Page, PageHeader, RowsSkeleton, SettingRow, Settings } from "../../ui/page.tsx";
import { JobState } from "../parts.tsx";
import { NEW_SECRET, PeopleField, SecretField } from "../services/access.tsx";
import { ServiceState } from "../services/parts.tsx";

type Access = "private" | "quark" | "password";

type Values = {
  name: string;
  title: string;
  jobs: string[];
  services: string[];
  actions: ControlAction[];
  access: Access;
  users: string[];
  secret: string;
  secretName: string;
  secretValue: string;
  hostname: string;
  ttl: string;
};

const PATHS: Partial<Record<keyof Values & string, string>> = {
  access: "expose",
  secret: "expose.access.secret",
  hostname: "expose.hostname",
  users: "expose.access.users",
};

const ACTION_DESC: Record<ControlAction, { title: string; desc: string }> = {
  start: { title: "Start", desc: "Start a stopped service, or run a finished job again." },
  stop: { title: "Stop", desc: "Stop a service, or cancel a job." },
  restart: { title: "Restart", desc: "Replace a service's replicas." },
  logs: { title: "Logs", desc: "Read the newest log lines." },
};

/** Rows shown per group before the rest wait behind the search field. Picked rows always show. */
const TARGETS_SHOWN = 6;

/** The picked rows, then the first matches of the rest; and how many matches are left out. */
function visible<T extends { id: string; spec: { name: string } }>(items: T[], picked: string[], q: string): { rows: T[]; hidden: number } {
  const needle = q.trim().toLowerCase();
  const match = (x: T) => !needle || x.spec.name.toLowerCase().includes(needle) || x.id.toLowerCase().includes(needle);
  const on = items.filter((x) => picked.includes(x.id));
  const rest = items.filter((x) => !picked.includes(x.id) && match(x));
  return { rows: [...on, ...rest.slice(0, TARGETS_SHOWN)], hidden: Math.max(0, rest.length - TARGETS_SHOWN) };
}

function Targets({ form }: { form: ReturnType<typeof useForm<Values>> }) {
  const me = useMe();
  const [q, setQ] = useState("");
  const data = useResource(async (signal) => {
    const [s, j] = await Promise.all([listServicesBy({ limit: 200 }, { signal }), listJobs({ limit: 50 }, { signal })]);
    return { services: s.items.filter((x) => x.owner === me.user.username), jobs: j.items.filter((x) => x.owner === me.user.username) };
  }, []);
  const v = form.values;
  const toggle = (k: "jobs" | "services", id: string, on: boolean) => form.set(k, on ? [...v[k], id] : v[k].filter((x) => x !== id));
  if (data.loading) {
    return <RowsSkeleton rows={3} lead={false} end={false} />;
  }
  if (data.error) {
    return <ErrorLine error={data.error} />;
  }
  const { services, jobs } = data.data!;
  if (!services.length && !jobs.length) {
    return <p className="soft">You have no jobs or services for it to act on yet.</p>;
  }
  const svc = visible(services, v.services, q);
  const job = visible(jobs, v.jobs, q);
  const searchable = services.length + jobs.length > TARGETS_SHOWN * 2;
  const more = (n: number, what: string) => (n ? <span className="soft text-small">{`${plural(n, `more ${what}`)}. Search by name to find ${n === 1 ? "it" : "them"}.`}</span> : null);
  return (
    <div className="stack gap-12">
      {searchable ? <SearchField value={q} onChange={setQ} label="Find a job or service" /> : null}
      {svc.rows.length || svc.hidden ? (
        <div className="check-group">
          <span className="stat-label">Services</span>
          {svc.rows.map((s) => (
            <div key={s.id} className="check-line">
              <CheckRow checked={v.services.includes(s.id)} onChange={(on) => toggle("services", s.id, on)} title={s.spec.name} />
              <ServiceState service={s} />
            </div>
          ))}
          {more(svc.hidden, "service")}
        </div>
      ) : null}
      {job.rows.length || job.hidden ? (
        <div className="check-group">
          <span className="stat-label">Jobs</span>
          {job.rows.map((j) => (
            <div key={j.id} className="check-line">
              <CheckRow checked={v.jobs.includes(j.id)} onChange={(on) => toggle("jobs", j.id, on)} title={j.spec.name} desc={j.id} />
              <JobState job={j} />
            </div>
          ))}
          {more(job.hidden, "job")}
        </div>
      ) : null}
      {q && !svc.rows.length && !job.rows.length ? <p className="soft text-small">{`Nothing of yours is called “${q.trim()}”.`}</p> : null}
    </div>
  );
}

function Made({ control }: { control: Control }) {
  return (
    <Card pad>
      <div className="stack gap-12">
        <p className="icon-line is-center">
          <span className="icon-line-icon tone-ok">
            <Icon name="circle-check" size={16} />
          </span>
          <span>{control.spec.title ?? control.spec.name} is ready. Send its address to the people who need its buttons.</span>
        </p>
        <ValueLines>
          {control.urls.map((u) => (
            <ValueLine key={u.url} icon={u.public ? "world-www" : "lock"} actions={<CopyButton text={u.url} size="chip" />}>
              {u.url}
            </ValueLine>
          ))}
        </ValueLines>
        <div className="end-actions">
          <Button tone="primary" onClick={() => navigate(paths.controls())}>
            Done
          </Button>
        </div>
      </div>
    </Card>
  );
}

export function NewControl() {
  useTitle("New control");
  const me = useMe();
  const info = useInfo();
  const policy = me.user.policy;
  const domains = info.gateway.public_domains;
  const [made, setMade] = useState<Control | null>(null);
  const [refused, setOff] = useState<unknown>(null);
  // Ask first, so nobody fills in a form for a part the server doesn't have.
  const probe = useResource((signal) => listControls({ signal }), []);
  const off = refused ?? (isOff(probe.error) ? probe.error : null);
  const rules = useMemo(
    () => ({
      name: (v: string) => nameError("Name", v.trim()),
      jobs: (_: string[], all: Values) => (all.jobs.length + all.services.length ? null : "Pick at least one job or service."),
      actions: (v: ControlAction[]) => (v.length ? null : "Allow at least one action."),
      secret: (v: string, all: Values) => (all.access === "password" && !v ? "Pick the secret that holds the password, or make one." : null),
      secretName: (v: string, all: Values) => (all.access === "password" && all.secret === NEW_SECRET ? nameError("Secret name", v.trim()) : null),
      secretValue: (v: string, all: Values) =>
        all.access === "password" && all.secret === NEW_SECRET
          ? v.length < 8
            ? "Use at least 8 characters."
            : new TextEncoder().encode(v).length > SECRET_MAX_BYTES
              ? "A secret holds at most 64 KiB."
              : null
          : null,
      hostname: (v: string, all: Values) => (all.access === "private" ? null : hostnameError(v, domains)),
      ttl: (v: string) => {
        if (!v.trim()) {
          return null;
        }
        const r = parseDuration(v);
        return r.ok ? (r.value < 60 ? "At least a minute, like 30m or 7d." : null) : r.error;
      },
    }),
    [domains],
  );
  const form = useForm<Values>({
    initial: {
      name: "",
      title: "",
      jobs: [],
      services: [],
      actions: ["start", "stop", "restart", "logs"],
      access: "quark",
      users: [],
      secret: "",
      secretName: "",
      secretValue: "",
      hostname: "",
      ttl: "",
    },
    required: { name: "Name the control." },
    rules,
    paths: PATHS,
  });
  const v = form.values;
  const keys = useRef(new Map<string, string>());
  const keyFor = (k: string) => {
    if (!keys.current.has(k)) {
      keys.current.set(k, newIdempotencyKey());
    }
    return keys.current.get(k)!;
  };

  if (off) {
    return (
      <Page>
        <PageHeader title="New control" back={{ href: paths.controls(), label: "Controls" }} />
        <Card>
          <PartOff title="Control pages are off" error={off} />
        </Card>
      </Page>
    );
  }
  if (made) {
    return (
      <Page>
        <PageHeader title="New control" back={{ href: paths.controls(), label: "Controls" }} />
        <Made control={made} />
      </Page>
    );
  }

  const publicWhy = !policy.public_services ? "Your role can't publish." : !domains.length ? "No domain to publish under yet. An admin connects one under Integrations." : false;
  const choices: Choice<Access>[] = [
    { value: "private", icon: "lock", title: "Private", desc: "Behind Quark sign-in, at its private address." },
    { value: "quark", icon: "lock-access", title: "Public, behind Quark sign-in", desc: "On the internet; people sign in with their Quark account.", disabled: publicWhy },
    { value: "password", icon: "password", title: "Public, behind a password", desc: "On the internet; one shared password, for people without an account.", disabled: publicWhy },
  ];
  const name = v.name.trim() || "<name>";
  const priv = privateUrl(info, name, me.user.username);
  const pub = v.access !== "private" ? publicUrl(info, name, me.user.username, v.hostname) : null;
  const targetsError = form.errorOf("jobs");
  const actionsError = form.errorOf("actions");

  return (
    <Page>
      <PageHeader title="New control" back={{ href: paths.controls(), label: "Controls" }} />
      <form
        className="split"
        noValidate
        onSubmit={(e) => {
          e.preventDefault();
          void form.submit(async (x) => {
            const secret = x.secret === NEW_SECRET ? x.secretName.trim() : x.secret;
            const spec: ControlSpec = { name: x.name.trim(), actions: x.actions };
            if (x.title.trim()) {
              spec.title = x.title.trim();
            }
            if (x.jobs.length) {
              spec.jobs = x.jobs;
            }
            if (x.services.length) {
              spec.services = x.services;
            }
            if (x.access === "private") {
              spec.expose = { access: x.users.length ? { mode: "quark", users: x.users } : { mode: "quark" } };
            } else {
              spec.expose = exposeFor(x.access, { users: x.users, secret, hostname: x.hostname });
            }
            if (x.ttl.trim()) {
              spec.ttl = x.ttl.trim();
            }
            if (x.access === "password" && x.secret === NEW_SECRET) {
              await setSecret(secret, x.secretValue);
              form.set("secret", secret);
            }
            try {
              setMade(await createControl(spec, keyFor(JSON.stringify(spec))));
            } catch (err) {
              if (isOff(err)) {
                setOff(err);
                return;
              }
              throw err;
            }
          });
        }}
      >
        <div className="stack">
          <Card>
            <Settings>
              <SettingRow name="Name" why="Part of its address, so keep it short.">
                <TextField aria-label="Name" placeholder="demo-buttons" autoFocus {...form.field("name")} />
              </SettingRow>
              <SettingRow name="Title" why="What its page says at the top. The name if empty.">
                <TextField aria-label="Title" placeholder="Demo controls" {...form.field("title")} />
              </SettingRow>
              <SettingRow name="Remove after" why="It goes by itself after this long, like 7d. Empty keeps it until you delete it.">
                <TextField aria-label="Remove after" mono placeholder="Never" {...form.field("ttl")} />
              </SettingRow>
            </Settings>
          </Card>
          <Card pad>
            <div className="stack gap-10">
              <h2 className="card-title">What it acts on</h2>
              <Targets form={form} />
              {targetsError ? <p className="error-line">{targetsError}</p> : null}
            </div>
          </Card>
          <Card pad>
            <div className="stack gap-10">
              <h2 className="card-title">What its buttons may do</h2>
              <div className="check-group">
                {CONTROL_ACTIONS.map((a) => (
                  <CheckRow
                    key={a}
                    checked={v.actions.includes(a)}
                    onChange={(on) => form.set("actions", on ? CONTROL_ACTIONS.filter((x) => x === a || v.actions.includes(x)) : v.actions.filter((x) => x !== a))}
                    title={ACTION_DESC[a].title}
                    desc={ACTION_DESC[a].desc}
                  />
                ))}
              </div>
              {actionsError ? <p className="error-line">{actionsError}</p> : null}
            </div>
          </Card>
          <Card pad>
            <div className="stack gap-10">
              <h2 className="card-title">Who can open it</h2>
              <ChoiceList label="Who can open it" value={v.access} options={choices} onChange={(x) => form.set("access", x)}>
                {v.access === "private" ? (
                  <PeopleField chosen={v.users} onChange={(u) => form.set("users", u)} owner={me.user.username} />
                ) : v.access === "quark" ? (
                  <div className="stack gap-12">
                    <PeopleField chosen={v.users} onChange={(u) => form.set("users", u)} owner={me.user.username} />
                    <TextField label="Hostname" mono placeholder={`Default: <name>-${me.user.username}.${domains[0] ?? "example.com"}`} {...form.field("hostname")} />
                  </div>
                ) : v.access === "password" ? (
                  <div className="stack gap-12">
                    <SecretField secret={form.field("secret")} name={form.field("secretName")} value={form.field("secretValue")} />
                    <TextField label="Hostname" mono placeholder={`Default: <name>-${me.user.username}.${domains[0] ?? "example.com"}`} {...form.field("hostname")} />
                  </div>
                ) : null}
              </ChoiceList>
              <p className="soft text-small">A control is never open to everyone: its buttons change running work.</p>
            </div>
          </Card>
          <ErrorLine error={form.serverLine} />
          <div className="end-actions">
            <Button onClick={() => navigate(paths.controls())}>Cancel</Button>
            <Button type="submit" tone="primary" icon="plus" busy={form.busy} disabled={!form.valid}>
              Make control
            </Button>
          </div>
        </div>
        <aside className="split-aside" aria-label="Address">
          <Card pad>
            <div className="stack gap-10">
              <h2 className="card-title">It will answer at</h2>
              {priv || pub ? (
                <ValueLines>
                  {priv ? <ValueLine icon="lock">{priv}</ValueLine> : null}
                  {pub ? <ValueLine icon="world-www">{pub}</ValueLine> : null}
                </ValueLines>
              ) : (
                <p className="soft text-note">This server has no private gateway address, so a private control has nowhere to answer. Make it public.</p>
              )}
              {v.ttl.trim() && parseDuration(v.ttl).ok ? <p className="soft text-small">It goes by itself after {durationSpec((parseDuration(v.ttl) as { value: number }).value)}.</p> : null}
            </div>
          </Card>
        </aside>
      </form>
    </Page>
  );
}
