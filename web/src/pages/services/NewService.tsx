// Start a service. Setting rows on the left; on the right, the addresses it will answer at and
// what it would cost, both worked out as the fields change. Who may open it is one clear choice:
// private, public behind Quark sign-in (optionally for chosen people), public behind a password
// kept in a secret, or public and open, offered only when the role allows it.
import { useMemo, useRef } from "react";
import { newIdempotencyKey } from "../../api/client.ts";
import { createService, estimateService, listServicesBy, setSecret } from "../../api/resource-endpoints.ts";
import { SECRET_MAX_BYTES } from "../../api/resource-types.ts";
import type { Policy, ServiceSpec } from "../../api/types.ts";
import { durationSpec, plural } from "../../lib/format.ts";
import { currentEstimate, useEstimate } from "../../lib/estimate.ts";
import { formatCpuMillis, formatMemoryMib, parseCpu, parseDuration, parseMemory } from "../../lib/quantity.ts";
import { useResource } from "../../lib/resource.ts";
import { exposeFor, hostnameError, privateUrl, publicUrl, type Exposure } from "../../lib/services.ts";
import { splitWords } from "../../lib/shell.ts";
import { countError, imageError, nameError } from "../../lib/validation.ts";
import { navigate, paths } from "../../router.ts";
import { useInfo, useMe } from "../../session.tsx";
import { useTitle } from "../../shell/frame.tsx";
import { ChoiceList, Notice, ValueLine, ValueLines, type Choice } from "../../ui/blocks.tsx";
import { Button } from "../../ui/controls.tsx";
import { TextArea, TextField } from "../../ui/fields.tsx";
import { sortViolations, useForm } from "../../ui/form.ts";
import { Card, EmptyState, ErrorLine, Page, PageHeader, SettingRow, Settings } from "../../ui/page.tsx";
import { parseEnv } from "../NewJob.tsx";
import { NEW_SECRET, PeopleField, SecretField } from "./access.tsx";
import { ServiceEstimate } from "./parts.tsx";

type Lifetime = "temporary" | "persistent";

type Values = {
  name: string;
  image: string;
  command: string;
  port: string;
  replicas: string;
  cpu: string;
  memory: string;
  gpu: string;
  lifetime: Lifetime;
  ttl: string;
  exposure: Exposure;
  users: string[];
  secret: string;
  secretName: string;
  secretValue: string;
  hostname: string;
  env: string;
};

const KEYS: (keyof Values & string)[] = [
  "name",
  "image",
  "command",
  "port",
  "replicas",
  "cpu",
  "memory",
  "gpu",
  "lifetime",
  "ttl",
  "exposure",
  "users",
  "secret",
  "secretName",
  "secretValue",
  "hostname",
  "env",
];

/** Where each field lands in the request, for the server's violations. */
const PATHS: Partial<Record<keyof Values & string, string>> = {
  cpu: "resources.cpu",
  memory: "resources.memory",
  gpu: "resources.gpu",
  lifetime: "persistent",
  exposure: "expose.public",
  secret: "expose.access.secret",
  hostname: "expose.hostname",
  users: "expose.access.users",
};

function rules(policy: Policy, domains: string[]) {
  return {
    name: (v: string) => nameError("Name", v.trim()),
    image: (v: string) => imageError(v),
    command: (v: string) => {
      const r = splitWords(v);
      return r.ok ? null : r.error;
    },
    port: (v: string) => countError("Port", v, 1, 65_535),
    replicas: (v: string) => countError("Replicas", v, 1, Math.max(1, policy.max_replicas)),
    cpu: (v: string) => {
      const r = parseCpu(v);
      if (!r.ok) {
        return r.error;
      }
      if (r.value === 0) {
        return "Give each replica some CPU, like 1 or 500m.";
      }
      const max = parseCpu(policy.max_cpu);
      return max.ok && r.value > max.value ? `Your limit is ${formatCpuMillis(max.value)} CPU per replica.` : null;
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
      return max.ok && r.value > max.value ? `Your limit is ${formatMemoryMib(max.value)} per replica.` : null;
    },
    gpu: (v: string) => countError("GPUs", v, 0, policy.max_gpu),
    ttl: (v: string, all: Values) => {
      if (all.lifetime !== "temporary") {
        return null;
      }
      const r = parseDuration(v);
      if (!r.ok) {
        return r.error;
      }
      if (r.value < 60) {
        return "Give it at least a minute, like 30m or 8h.";
      }
      return r.value > policy.max_temporary_ttl ? `Your limit is ${durationSpec(policy.max_temporary_ttl)}.` : null;
    },
    secret: (v: string, all: Values) => (all.exposure === "password" && !v ? "Pick the secret that holds the password, or make one." : null),
    secretName: (v: string, all: Values) => (all.exposure === "password" && all.secret === NEW_SECRET ? nameError("Secret name", v.trim()) : null),
    secretValue: (v: string, all: Values) => {
      if (all.exposure !== "password" || all.secret !== NEW_SECRET) {
        return null;
      }
      if (v.length < 8) {
        return "Use at least 8 characters.";
      }
      return new TextEncoder().encode(v).length > SECRET_MAX_BYTES ? "A secret holds at most 64 KiB." : null;
    },
    hostname: (v: string, all: Values) => (all.exposure === "private" ? null : hostnameError(v, domains)),
    env: (v: string) => {
      const r = parseEnv(v);
      return r.ok ? null : r.error;
    },
  };
}

/** The request the form describes, or null while any field is wrong. */
function toSpec(v: Values): ServiceSpec | null {
  const words = splitWords(v.command);
  const env = parseEnv(v.env);
  if (!words.ok || !env.ok || !v.name.trim() || !v.image.trim()) {
    return null;
  }
  const spec: ServiceSpec = {
    name: v.name.trim(),
    image: v.image.trim(),
    port: Number(v.port),
    replicas: Number(v.replicas) || 1,
    resources: { cpu: v.cpu.trim(), memory: v.memory.trim(), gpu: Number(v.gpu) || 0 },
  };
  if (words.words.length) {
    spec.command = words.words;
  }
  if (Object.keys(env.env).length) {
    spec.env = env.env;
  }
  if (v.lifetime === "persistent") {
    spec.persistent = true;
  } else {
    spec.ttl = v.ttl.trim();
  }
  const secret = v.secret === NEW_SECRET ? v.secretName.trim() : v.secret;
  const expose = exposeFor(v.exposure, { users: v.users, secret, hostname: v.hostname });
  if (expose) {
    spec.expose = expose;
  }
  return spec;
}

function HostnameField({ form, domains }: { form: ReturnType<typeof useForm<Values>>; domains: string[] }) {
  return (
    <TextField
      label="Hostname"
      mono
      placeholder={`Default: <name>-<you>.${domains[0] ?? "example.com"}`}
      hint={domains.length ? `Optional. Under ${domains.join(" or ")}.` : undefined}
      {...form.field("hostname")}
    />
  );
}

export function NewService() {
  useTitle("New service");
  const me = useMe();
  const info = useInfo();
  const policy = me.user.policy;
  const domains = info.gateway.public_domains;
  const rulesFor = useMemo(() => rules(policy, domains), [policy, domains]);
  const defaultTtl = Math.min(8 * 3600, policy.max_temporary_ttl || 8 * 3600);
  const form = useForm<Values>({
    initial: {
      name: "",
      image: "",
      command: "",
      port: "8080",
      replicas: "1",
      cpu: "1",
      memory: "2Gi",
      gpu: "0",
      lifetime: policy.max_temporary_ttl === 0 && policy.persistent_services ? "persistent" : "temporary",
      ttl: durationSpec(defaultTtl),
      exposure: "private",
      users: [],
      secret: "",
      secretName: "",
      secretValue: "",
      hostname: "",
      env: "",
    },
    required: { name: "Name the service.", image: "Give an image to run.", port: "Give the port it listens on." },
    rules: rulesFor,
    paths: PATHS,
  });
  const v = form.values;
  const spec = form.valid ? toSpec(v) : null;
  // A secret made here doesn't exist yet, so the dry run would refuse it: ask about the rest.
  const quoted = useMemo(() => (spec && v.secret === NEW_SECRET && spec.expose ? { ...spec, expose: { ...spec.expose, access: { mode: "quark" as const } } } : spec), [JSON.stringify(spec), v.secret]); // eslint-disable-line react-hooks/exhaustive-deps
  const est = useEstimate(quoted, (s, signal) => estimateService(s, { signal }));
  const estimate = currentEstimate(est);
  const mine = useResource((signal) => listServicesBy({ limit: 500 }, { signal }), []);
  const atLimit = (mine.data?.items.length ?? 0) >= policy.max_services;

  const keys = useRef(new Map<string, string>());
  const keyFor = (k: string) => {
    if (!keys.current.has(k)) {
      keys.current.set(k, newIdempotencyKey());
    }
    return keys.current.get(k)!;
  };

  const policyErrors = useMemo(() => (estimate?.violations?.length && est.status === "ready" ? sortViolations(estimate.violations, KEYS, PATHS) : { fields: {}, rest: [] }), [estimate, est.status]);
  const bind = <K extends keyof Values & string>(k: K) => {
    const f = form.field(k);
    return { ...f, error: f.error ?? (policyErrors.fields as Record<string, string | undefined>)[k] ?? null };
  };
  const blocked = Object.keys(policyErrors.fields).length > 0 || policyErrors.rest.length > 0;

  if (!policy.create_services) {
    return (
      <Page>
        <PageHeader title="New service" back={{ href: paths.services(), label: "Services" }} />
        <Card>
          <EmptyState
            icon="lock"
            title="Your role can't run services"
            line="An admin can allow it for your role or for you."
            action={<Button onClick={() => navigate(paths.services())}>Services</Button>}
          />
        </Card>
      </Page>
    );
  }

  const noDomain = "No domain to publish under yet. An admin connects one under Integrations.";
  const publicWhy = !policy.public_services ? "Your role can't publish services." : !domains.length ? noDomain : false;
  const exposures: Choice<Exposure>[] = [
    { value: "private", icon: "lock", title: "Private", desc: "Only people signed in to Quark, at its private address." },
    { value: "quark", icon: "lock-access", title: "Public, behind Quark sign-in", desc: "On the internet; people sign in with their Quark account first.", disabled: publicWhy },
    { value: "password", icon: "password", title: "Public, behind a password", desc: "On the internet; one shared password, kept in a secret.", disabled: publicWhy },
  ];
  // Open to anyone only when the role allows public services at all.
  if (policy.public_services) {
    exposures.push({ value: "open", icon: "world", title: "Public and open", desc: "Anyone with the link, no sign-in. For demos and status pages.", disabled: publicWhy });
  }
  const lifetimes: Choice<Lifetime>[] = [
    {
      value: "temporary",
      icon: "hourglass",
      title: "Temporary",
      desc: `Stops by itself after the time you give it, up to ${durationSpec(policy.max_temporary_ttl)}.`,
      disabled: policy.max_temporary_ttl === 0 ? "Your role can't run temporary services." : false,
    },
    {
      value: "persistent",
      icon: "rotate-clockwise",
      title: "Persistent",
      desc: "Runs until it is stopped. Its units count every hour.",
      disabled: policy.persistent_services ? false : "Your role can't run persistent services.",
    },
  ];

  const name = v.name.trim() || "<name>";
  const priv = privateUrl(info, name, me.user.username);
  const pub = v.exposure !== "private" ? publicUrl(info, name, me.user.username, v.hostname) : null;

  return (
    <Page>
      <PageHeader title="New service" back={{ href: paths.services(), label: "Services" }} />
      {atLimit ? <Notice tone="wait">You have {plural(mine.data?.items.length ?? 0, "service")}, the most your role allows. Delete one to start another.</Notice> : null}
      <form
        className="split"
        noValidate
        onSubmit={(e) => {
          e.preventDefault();
          void form.submit(async (values) => {
            const s = toSpec(values);
            if (!s) {
              return;
            }
            if (values.exposure === "password" && values.secret === NEW_SECRET) {
              await setSecret(values.secretName.trim(), values.secretValue);
              form.set("secret", values.secretName.trim());
            }
            const svc = await createService(s, keyFor(JSON.stringify(s)));
            navigate(paths.service(svc.id));
          });
        }}
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 14, minWidth: 0 }}>
          <Card>
            <Settings>
              <SettingRow name="Name" why="Part of its address, so keep it short.">
                <TextField aria-label="Name" placeholder="model-api" autoFocus {...bind("name")} />
              </SettingRow>
              <SettingRow name="Image" why="The container image to run, from Quark's registry or any you can pull.">
                <TextField aria-label="Image" mono placeholder={`${me.user.username}/api:1.0`} {...bind("image")} />
              </SettingRow>
              <SettingRow name="Port" why="The port it listens on inside the container.">
                <TextField aria-label="Port" mono inputMode="numeric" {...bind("port")} />
              </SettingRow>
              <SettingRow name="Command" why="Runs instead of the image's own. Quote words with spaces.">
                <TextField aria-label="Command" mono placeholder="Default" {...bind("command")} />
              </SettingRow>
            </Settings>
          </Card>
          <Card>
            <Settings>
              <SettingRow name="Replicas" why={`Copies that answer together. Your limit is ${policy.max_replicas}.`}>
                <TextField aria-label="Replicas" mono inputMode="numeric" {...bind("replicas")} />
              </SettingRow>
              <SettingRow name="CPU" why={`Per replica. Your limit is ${policy.max_cpu}.`}>
                <TextField aria-label="CPU" mono suffix="cores" inputMode="decimal" {...bind("cpu")} />
              </SettingRow>
              <SettingRow name="Memory" why={`Per replica, like 2Gi or 512Mi. Your limit is ${policy.max_memory}.`}>
                <TextField aria-label="Memory" mono {...bind("memory")} />
              </SettingRow>
              <SettingRow name="GPUs" why={policy.max_gpu ? `Per replica. Your limit is ${policy.max_gpu}.` : "Your role can't use GPUs."}>
                <TextField aria-label="GPUs" mono inputMode="numeric" disabled={policy.max_gpu === 0} {...bind("gpu")} />
              </SettingRow>
            </Settings>
          </Card>
          <Card pad>
            <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
              <h2 className="card-title">How long it runs</h2>
              <ChoiceList label="How long it runs" value={v.lifetime} options={lifetimes} onChange={(l) => form.set("lifetime", l)}>
                {v.lifetime === "temporary" ? <TextField label="Runs for" mono {...bind("ttl")} hint="Like 30m, 8h or 2d. You can add time later." /> : null}
              </ChoiceList>
              {bind("lifetime").error ? <p className="error-line">{bind("lifetime").error}</p> : null}
            </div>
          </Card>
          <Card pad>
            <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
              <h2 className="card-title">Who can open it</h2>
              <ChoiceList label="Who can open it" value={v.exposure} options={exposures} onChange={(x) => form.set("exposure", x)}>
                {v.exposure === "quark" ? (
                  <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
                    <PeopleField chosen={v.users} onChange={(u) => form.set("users", u)} owner={me.user.username} />
                    <HostnameField form={form} domains={domains} />
                  </div>
                ) : v.exposure === "password" ? (
                  <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
                    <SecretField secret={bind("secret")} name={bind("secretName")} value={bind("secretValue")} />
                    <HostnameField form={form} domains={domains} />
                  </div>
                ) : v.exposure === "open" ? (
                  <HostnameField form={form} domains={domains} />
                ) : null}
              </ChoiceList>
              {bind("exposure").error ? <p className="error-line">{bind("exposure").error}</p> : null}
            </div>
          </Card>
          <Card>
            <Settings>
              <SettingRow name="Environment" why="One NAME=value per line. Keep passwords in secrets." top>
                <TextArea mono rows={3} placeholder={"MODEL=resnet50\nLOG_LEVEL=info"} {...bind("env")} />
              </SettingRow>
            </Settings>
          </Card>
          {policyErrors.rest.length ? <p className="error-line">{policyErrors.rest.join(" ")}</p> : null}
          <ErrorLine error={form.serverLine} />
          <div style={{ display: "flex", justifyContent: "flex-end", gap: 8 }}>
            <Button onClick={() => navigate(paths.services())}>Cancel</Button>
            <Button type="submit" tone="primary" icon="player-play" busy={form.busy} disabled={!form.valid || blocked || atLimit}>
              Start service
            </Button>
          </div>
        </div>
        <aside className="split-aside" aria-label="Addresses and estimate" aria-live="polite">
          <Card pad>
            <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
              <h2 className="card-title">It will answer at</h2>
              {priv || pub ? (
                <ValueLines>
                  {priv ? (
                    <ValueLine icon="lock" label="Private address">
                      {priv}
                    </ValueLine>
                  ) : null}
                  {pub ? (
                    <ValueLine icon="world-www" label="Public address">
                      {pub}
                    </ValueLine>
                  ) : null}
                </ValueLines>
              ) : (
                <p className="soft" style={{ fontSize: 13 }}>
                  This server has no private gateway address, so it answers only inside the cluster.
                </p>
              )}
            </div>
          </Card>
          <ServiceEstimate
            estimate={estimate}
            loading={est.status === "loading"}
            stale={!spec || est.status === "loading"}
            error={est.status === "error" ? est.error : null}
            empty="Fill in the name, image and resources to see what it costs."
            persistent={v.lifetime === "persistent"}
          />
        </aside>
      </form>
    </Page>
  );
}
