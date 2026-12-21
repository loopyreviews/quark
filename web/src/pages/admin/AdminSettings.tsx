// Platform settings, for admins: the compute-unit weights with a worked example that follows the
// typing, each role's default policy, the queue's switches, the defaults for work that names
// none, and how email is sent (EmailSettings.tsx, which saves through its own route). Every change saves the whole document; saves run in order and each starts from the
// server's latest copy, so two quick changes never undo each other.
import { useState } from "react";
import { getSettings, putSettings } from "../../api/endpoints.ts";
import type { CuMode, CuWeights, Role, Settings as PlatformSettings } from "../../api/types.ts";
import { cu, cpuLabel, durationSpec, memLabel } from "../../lib/format.ts";
import { formatCpuMillis, formatMemoryMib, parseCpu, parseDuration, parseMemory } from "../../lib/quantity.ts";
import { useResource } from "../../lib/resource.ts";
import { AutoPicker, AutoSwitch, AutoTextField, useSaveQueue } from "../../ui/AutoSave.tsx";
import { Segmented } from "../../ui/fields.tsx";
import { Bone, Card, ErrorState, Page, PageHeader, Section, SettingRow, Settings } from "../../ui/page.tsx";
import { rateOf } from "../usage/cu.ts";
import { EmailSettings } from "./EmailSettings.tsx";
import { AdminOnly } from "./parts.tsx";
import { PolicyEditor } from "./PolicyEditor.tsx";
import { parseField } from "./policy.ts";

/** The job the worked example prices. */
const EXAMPLE = { cpu: "4", memory: "16Gi", gpu: 1 };

function weightError(raw: string): string | null {
  const n = Number(raw.trim());
  return raw.trim() && Number.isFinite(n) && n >= 0 ? null : "Use a number, 0 or more.";
}

function num(n: number): string {
  return String(Number(n.toFixed(4)));
}

/** The receipt: each resource times its weight, then the rate the mode makes of them. */
function Example({ w }: { w: CuWeights }) {
  const r = rateOf(EXAMPLE, w);
  const lines: [string, string, number][] = [
    [cpuLabel(EXAMPLE.cpu), `× ${num(w.cpu_core)}`, r.cpu],
    [memLabel(EXAMPLE.memory), `× ${num(w.memory_gib)}`, r.memory],
    [`${EXAMPLE.gpu} GPU`, `× ${num(w.gpu)}`, r.gpu],
  ];
  const top = Math.max(r.cpu, r.memory, r.gpu);
  return (
    <div className="receipt" aria-label="Worked example">
      {lines.map(([what, times, v]) => (
        <div key={what} className={`receipt-line ${w.mode === "max" && v === top && v > 0 ? "is-picked" : ""}`}>
          <span>{what}</span>
          <span className="soft">{times}</span>
          <span className="receipt-figure">{cu(v)} CU/h</span>
        </div>
      ))}
      <div className="receipt-line is-total">
        <span>A job of this size</span>
        <span className="soft">{w.mode === "sum" ? "sum" : "largest"}</span>
        <span className="receipt-figure">{cu(r.rate)} CU/h</span>
      </div>
    </div>
  );
}

const MODE_OPTIONS: { value: CuMode; title: string; desc: string; icon: "arrow-narrow-up" | "plus" }[] = [
  { value: "max", title: "Largest", desc: "Pay for the resource used most", icon: "arrow-narrow-up" },
  { value: "sum", title: "Sum", desc: "Pay for every resource", icon: "plus" },
];

function SettingsView() {
  const settings = useResource((signal) => getSettings({ signal }), [], { live: { topics: ["settings"] } });
  const queue = useSaveQueue();
  const [role, setRole] = useState<Role>("member");
  const [draft, setDraft] = useState<Partial<Record<"cpu_core" | "memory_gib" | "gpu", number>>>({});

  /** Saves a change made to the server's latest settings. */
  const change = (fn: (s: PlatformSettings) => void) =>
    queue(async () => {
      const latest = structuredClone(await getSettings());
      fn(latest);
      const saved = await putSettings(latest);
      settings.set(() => saved);
    });

  if (settings.error) {
    return (
      <Page>
        <PageHeader title="Settings" />
        <ErrorState error={settings.error} onRetry={() => void settings.reload()} />
      </Page>
    );
  }
  const s = settings.data;
  const weights: CuWeights | null = s ? { ...s.cu, ...draft } : null;
  const weightRow = (key: "cpu_core" | "memory_gib" | "gpu", name: string, why: string) =>
    s ? (
      <SettingRow name={name} why={why}>
        <AutoTextField
          label={name}
          value={String(s.cu[key])}
          inputMode="decimal"
          suffix="CU/h"
          validate={weightError}
          onDraft={(d) =>
            setDraft((prev) => {
              const n = Number(d);
              const next = { ...prev };
              if (d.trim() && Number.isFinite(n) && n >= 0) {
                next[key] = n;
              } else {
                delete next[key];
              }
              return next;
            })
          }
          save={(d) => change((x) => void (x.cu[key] = Number(d.trim())))}
        />
      </SettingRow>
    ) : null;

  return (
    <Page>
      <PageHeader title="Settings" />
      {!s || !weights ? (
        <>
          <Card pad>
            <Bone w="100%" h={180} />
          </Card>
          <Card pad>
            <Bone w="100%" h={240} />
          </Card>
        </>
      ) : (
        <>
          <Section title="Compute units">
            <Card>
              <Settings>
                {weightRow("cpu_core", "CPU", "Units an hour for each core.")}
                {weightRow("memory_gib", "Memory", "Units an hour for each GiB.")}
                {weightRow("gpu", "GPU", "Units an hour for each GPU.")}
                <SettingRow name="Mode" why="How the three make one rate.">
                  <AutoPicker label="Mode" value={s.cu.mode} options={MODE_OPTIONS} save={(mode) => change((x) => void (x.cu.mode = mode))} menuWidth={300} />
                </SettingRow>
              </Settings>
              <div className="card-pad card-rule">
                <Example w={weights} />
              </div>
            </Card>
          </Section>

          <Section title="Queue">
            <Card>
              <Settings>
                <SettingRow name="Backfill" why="A job further back starts early when that cannot delay any job ahead of it.">
                  <AutoSwitch label="Backfill" checked={s.queue.backfill} save={(v) => change((x) => void (x.queue.backfill = v))} />
                </SettingRow>
                <SettingRow name="Preemption" why="Urgent jobs of people who may preempt stop preemptible jobs of lower priority.">
                  <AutoSwitch label="Preemption" checked={s.queue.preemption} save={(v) => change((x) => void (x.queue.preemption = v))} />
                </SettingRow>
              </Settings>
            </Card>
          </Section>

          <Section title="Defaults">
            <Card>
              <Settings>
                <SettingRow name="Job runtime" why="For a job that names none.">
                  <AutoTextField
                    label="Job runtime"
                    mono
                    value={durationSpec(s.defaults.job_max_runtime)}
                    validate={(v) => {
                      const p = parseDuration(v);
                      return !p.ok ? p.error : p.value === 0 ? "Use a runtime above zero." : null;
                    }}
                    save={(v) => change((x) => void (x.defaults.job_max_runtime = (parseDuration(v) as { value: number }).value))}
                  />
                </SettingRow>
                <SettingRow name="Retries" why="Of a failed attempt, for a job that names none.">
                  <AutoTextField
                    label="Retries"
                    inputMode="numeric"
                    value={String(s.defaults.job_retries)}
                    validate={(v) => {
                      const p = parseField("count", v);
                      return p.ok ? null : p.error;
                    }}
                    save={(v) => change((x) => void (x.defaults.job_retries = Number(v.trim())))}
                  />
                </SettingRow>
                <SettingRow name="Service lifetime" why="For a temporary service that names none.">
                  <AutoTextField
                    label="Service lifetime"
                    mono
                    value={durationSpec(s.defaults.service_ttl)}
                    validate={(v) => {
                      const p = parseDuration(v);
                      return !p.ok ? p.error : p.value < 60 ? "Use at least a minute." : null;
                    }}
                    save={(v) => change((x) => void (x.defaults.service_ttl = (parseDuration(v) as { value: number }).value))}
                  />
                </SettingRow>
                <SettingRow name="Log retention" why="How long finished jobs' logs are kept.">
                  <AutoTextField
                    label="Log retention"
                    mono
                    value={durationSpec(s.defaults.log_retention)}
                    validate={(v) => {
                      const p = parseDuration(v);
                      return p.ok ? null : p.error;
                    }}
                    save={(v) => change((x) => void (x.defaults.log_retention = (parseDuration(v) as { value: number }).value))}
                  />
                </SettingRow>
                <SettingRow name="Node reserve CPU" why="Held back on every node without a reserve of its own.">
                  <AutoTextField
                    label="Node reserve CPU"
                    mono
                    value={s.defaults.node_reserve.cpu}
                    validate={(v) => {
                      const p = parseCpu(v);
                      return p.ok ? null : p.error;
                    }}
                    save={(v) => change((x) => void (x.defaults.node_reserve.cpu = formatCpuMillis((parseCpu(v) as { value: number }).value)))}
                  />
                </SettingRow>
                <SettingRow name="Node reserve memory">
                  <AutoTextField
                    label="Node reserve memory"
                    mono
                    value={s.defaults.node_reserve.memory}
                    validate={(v) => {
                      const p = parseMemory(v);
                      return p.ok ? null : p.error;
                    }}
                    save={(v) => change((x) => void (x.defaults.node_reserve.memory = formatMemoryMib((parseMemory(v) as { value: number }).value)))}
                  />
                </SettingRow>
                <SettingRow name="Node reserve GPUs">
                  <AutoTextField
                    label="Node reserve GPUs"
                    inputMode="numeric"
                    value={String(s.defaults.node_reserve.gpu)}
                    validate={(v) => {
                      const p = parseField("count", v);
                      return p.ok ? null : p.error;
                    }}
                    save={(v) => change((x) => void (x.defaults.node_reserve.gpu = Number(v.trim())))}
                  />
                </SettingRow>
              </Settings>
            </Card>
          </Section>

          <EmailSettings />

          <Section
            title="Role policies"
            action={
              <Segmented
                quiet
                label="Role"
                value={role}
                onChange={setRole}
                options={[
                  { value: "admin", label: "Admin", icon: "shield" },
                  { value: "member", label: "Member", icon: "user" },
                  { value: "viewer", label: "Viewer", icon: "eye" },
                ]}
              />
            }
          >
            <div className="stack">
              <PolicyEditor key={role} policy={s.roles[role]} save={(k, v) => change((x) => void ((x.roles[role] as unknown as Record<string, unknown>)[k] = v))} />
            </div>
          </Section>
        </>
      )}
    </Page>
  );
}

export function AdminSettings() {
  return (
    <AdminOnly title="Settings">
      <SettingsView />
    </AdminOnly>
  );
}
