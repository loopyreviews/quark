// Apply a manifest by pasting it. Two steps: check it (a dry run that answers with the plan: what
// it would cost in all and job by job, and every problem drawn under the line it is about), then
// apply exactly what was checked. Editing again goes back to the first step.
import { useRef, useState } from "react";
import { ApiError, newIdempotencyKey } from "../../api/client.ts";
import { applyManifest, planManifest } from "../../api/resource-endpoints.ts";
import type { Manifest, Plan, PlannedItem } from "../../api/resource-types.ts";
import { cu, duration, rate } from "../../lib/format.ts";
import { parseManifest, readablePath, type ParsedManifest } from "../../lib/manifest.ts";
import { navigate, paths } from "../../router.ts";
import { useTitle } from "../../shell/frame.tsx";
import { AnnotatedCode, Notice, type CodeNote } from "../../ui/blocks.tsx";
import { Button } from "../../ui/controls.tsx";
import { Switch, TextArea } from "../../ui/fields.tsx";
import { Icon } from "../../ui/icons/Icon.tsx";
import { Card, ErrorLine, Page, PageHeader } from "../../ui/page.tsx";

const EXAMPLE = `pipeline: moons
jobs:
  - name: prepare
    image: ada/moons:1
    args: [prepare]
    resources: { cpu: "2", memory: 4Gi }
  - name: train
    image: ada/moons:1
    args: [train]
    after: [prepare]
    resources: { cpu: "4", memory: 8Gi, gpu: 1 }
    max_runtime: 2h
services:
  - name: status
    image: ada/moons-status:1
    port: 8080
    resources: { cpu: 500m, memory: 256Mi }
    ttl: 8h`;

type Checked = { text: string; parsed: ParsedManifest; plan: Plan; replace: boolean };

function addresses(urls?: PlannedItem["urls"]) {
  if (!urls) return "";
  return " · " + (urls.map((u) => `${u.public ? "Public" : "Private"} ${u.url}`).join(" · ") || "No gateway address");
}

function itemLine(item: PlannedItem, kind: "job" | "service") {
  const e = item.estimate;
  const start = !e.schedulable ? "can't start: no node is big enough" : e.fits_now && e.queue_ahead === 0 ? "starts now" : "waits for room";
  return kind === "job" ? `${rate(e.rate)} for up to ${duration(e.max_runtime)} · ${start}` : `${rate(e.rate)} · ${start}`;
}

function PlanItems({ title, items, kind, problems }: { title: string; items: PlannedItem[]; kind: "job" | "service"; problems: Set<string> }) {
  if (!items.length) {
    return null;
  }
  return (
    <div className="stack gap-6">
      <span className="stat-label">{title}</span>
      <ul className="plan-items">
        {items.map((it) => (
          <li key={it.name} className={problems.has(it.name) ? "is-bad" : undefined}>
            <span className="plan-item-name">
              {problems.has(it.name) ? <Icon name="alert-triangle" size={13} /> : null}
              {it.name}
            </span>
            <span className="plan-item-cost">{kind === "job" ? `${cu(it.estimate.max_cost)} CU` : rate(it.estimate.rate)}</span>
            <span className="plan-item-line">{itemLine(it, kind)}{addresses(it.urls)}</span>
          </li>
        ))}
      </ul>
    </div>
  );
}

function PlanPanel({ checked }: { checked: Checked | null }) {
  if (!checked) {
    return (
      <Card pad>
        <div className="stack gap-6">
          <h2 className="card-title">Plan</h2>
          <p className="soft">Check the manifest to see what it would run and cost, job by job, before anything starts.</p>
        </div>
      </Card>
    );
  }
  const { plan, parsed } = checked;
  const m = parsed.manifest;
  const bad = new Set<string>();
  for (const v of plan.violations ?? []) {
    const r = /^(jobs|services)\[(\d+)\]/.exec(v.field);
    const name = r ? (m[r[1] as "jobs" | "services"]?.[Number(r[2])]?.name ?? "") : "";
    if (name) {
      bad.add(name);
    }
  }
  const hasServices = plan.services.length > 0;
  return (
    <Card pad>
      <div className="stack">
        <h2 className="card-title">Plan</h2>
        <div className="stats is-inset" style={{ "--stats-n": hasServices ? 2 : 1 } as React.CSSProperties}>
          <div className="stat">
            <span className="stat-label">Jobs at most</span>
            <span className="stat-value">
              {cu(plan.max_cost)} <span className="stat-unit">CU</span>
            </span>
          </div>
          {hasServices ? (
            <div className="stat">
              <span className="stat-label">Services</span>
              <span className="stat-value">{rate(plan.service_rate)}</span>
            </div>
          ) : null}
        </div>
        <PlanItems title="Jobs" items={plan.jobs} kind="job" problems={bad} />
        <PlanItems title="Services" items={plan.services} kind="service" problems={bad} />
        {(["dashboards", "controls"] as const).map((kind) =>
          (plan[kind] ?? []).map((item) => (
            <p className="text-small" key={`${kind}-${item.name}`}>
              {item.action === "replace" ? "Replace" : "Create"} {kind === "dashboards" ? "dashboard" : "control"} {item.name}{addresses(item.urls)}
            </p>
          )),
        )}
        {plan.missing_secrets?.length ? <p className="text-small tone-wait">Missing secrets · {plan.missing_secrets.join(", ")}</p> : null}
        {(plan.warnings ?? []).map((w) => (
          <p key={w} className="icon-line text-small">
            <span className="icon-line-icon tone-wait">
              <Icon name="alert-triangle" size={14} />
            </span>
            <span>{w}</span>
          </p>
        ))}
        {plan.ok ? (
          <p className="icon-line text-note">
            <span className="icon-line-icon tone-ok">
              <Icon name="circle-check" size={15} />
            </span>
            <span>Nothing is in the way. Applying starts it all as planned.</span>
          </p>
        ) : null}
      </div>
    </Card>
  );
}

export function ApplyManifest() {
  useTitle("Apply manifest");
  const [text, setText] = useState("");
  const [replace, setReplace] = useState(false);
  const [checked, setChecked] = useState<Checked | null>(null);
  const [syntax, setSyntax] = useState<{ error: string; line: number | null } | null>(null);
  const [error, setError] = useState<unknown>(null);
  const [busy, setBusy] = useState<null | "check" | "apply">(null);
  const keys = useRef(new Map<string, string>());
  const keyFor = (k: string) => {
    if (!keys.current.has(k)) {
      keys.current.set(k, newIdempotencyKey());
    }
    return keys.current.get(k)!;
  };

  const check = async () => {
    setBusy("check");
    setError(null);
    setSyntax(null);
    try {
      const parsed = await parseManifest(text);
      if (!parsed.ok) {
        setSyntax({ error: parsed.error, line: parsed.line });
        return;
      }
      const plan = await planManifest(parsed.value.manifest, { replace: replace || undefined });
      setChecked({ text, parsed: parsed.value, plan, replace });
    } catch (e) {
      setError(e);
    } finally {
      setBusy(null);
    }
  };

  const apply = async () => {
    if (!checked) {
      return;
    }
    setBusy("apply");
    setError(null);
    try {
      const m: Manifest = checked.parsed.manifest;
      const out = await applyManifest(m, { replace: checked.replace || undefined, idempotencyKey: keyFor(`${checked.replace}:${checked.text}`) });
      if (out.pipeline) {
        navigate(paths.pipeline(out.pipeline));
      } else if (out.services.length && !out.jobs.length) {
        navigate(paths.services());
      } else {
        navigate(paths.jobs());
      }
    } catch (e) {
      // What changed between the check and now comes back as violations: show them on the lines.
      if (e instanceof ApiError && e.violations.length) {
        setChecked({ ...checked, plan: { ...checked.plan, ok: false, violations: e.violations } });
      } else {
        setError(e);
      }
    } finally {
      setBusy(null);
    }
  };

  const edit = () => {
    setChecked(null);
    setError(null);
  };

  const notes: CodeNote[] = [];
  const unplaced: string[] = [];
  if (checked) {
    for (const v of checked.plan.violations ?? []) {
      const line = v.field ? checked.parsed.lineOf(v.field) : null;
      if (line) {
        notes.push({ line, message: v.message });
      } else {
        unplaced.push(v.field ? `${readablePath(v.field, checked.parsed.manifest)}: ${v.message}` : v.message);
      }
    }
  }
  const count = checked?.plan.violations?.length ?? 0;
  const partOff = error instanceof ApiError && error.code === "not_configured";

  return (
    <Page>
      <PageHeader title="Apply manifest" back={{ href: paths.pipelines(), label: "Pipelines" }} />
      <div className="split">
        <div className="stack">
          {checked ? (
            <>
              {count ? (
                <Notice tone="wait">{count === 1 ? "One problem stops it." : `${count} problems stop it.`} Each is drawn under the line it is about. Edit the manifest and check it again.</Notice>
              ) : null}
              <AnnotatedCode code={checked.text} notes={notes} label="The manifest, as checked" maxHeight={640} />
              {unplaced.length ? (
                <ul className="error-list">
                  {unplaced.map((u) => (
                    <li key={u} className="error-line">
                      {u}
                    </li>
                  ))}
                </ul>
              ) : null}
            </>
          ) : (
            <Card pad>
              <TextArea
                label="Manifest"
                mono
                rows={20}
                value={text}
                onChange={(t) => {
                  setText(t);
                  setSyntax(null);
                }}
                placeholder={EXAMPLE}
                error={syntax ? (syntax.line ? `Line ${syntax.line}: ${syntax.error}` : syntax.error) : null}
                hint="YAML or JSON: a pipeline name, its jobs and services. after can name a job in the same manifest."
              />
            </Card>
          )}
          {error && !partOff ? <ErrorLine error={error} /> : null}
          {partOff ? (
            <Notice tone="wait" icon="plug-off">
              {(error as ApiError).message} {(error as ApiError).hint}
            </Notice>
          ) : null}
          <div className="form-foot">
            <label className="form-foot-switch">
              <Switch checked={checked ? checked.replace : replace} onChange={setReplace} label="Replace an earlier apply" disabled={!!checked} />
              <span>Replace what an earlier apply of this pipeline left unfinished</span>
            </label>
            <div className="form-foot-actions">
              {checked ? (
                <>
                  <Button icon="pencil" onClick={edit} disabled={busy === "apply"}>
                    Edit
                  </Button>
                  <Button tone="primary" icon="player-play" busy={busy === "apply"} disabled={!checked.plan.ok} onClick={() => void apply()}>
                    Apply
                  </Button>
                </>
              ) : (
                <Button tone="primary" icon="list-details" busy={busy === "check"} disabled={!text.trim()} onClick={() => void check()}>
                  Check plan
                </Button>
              )}
            </div>
          </div>
        </div>
        <aside className="split-aside" aria-label="Plan" aria-live="polite">
          <PlanPanel checked={checked} />
        </aside>
      </div>
    </Page>
  );
}
