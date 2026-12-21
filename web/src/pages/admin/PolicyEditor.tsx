// Every permission and limit of a policy, one settings row each, saving as it changes. For a
// person it also says where each value comes from: their role, or an override of their own, with a
// button that resets an override to the role. Fields that allow it have a "No limit" button (for
// pools, "Every pool"). The same editor edits each role's defaults on the settings page.
import type { Policy, PolicyPatch, Priority } from "../../api/types.ts";
import { AutoPicker, AutoSwitch, AutoTextField, saveError } from "../../ui/AutoSave.tsx";
import { IconButton } from "../../ui/controls.tsx";
import { useToast } from "../../ui/overlay.tsx";
import { Card, Section, Settings } from "../../ui/page.tsx";
import { POLICY_GROUPS, fieldText, originOf, parseField, type FieldInfo, type PolicyKey } from "./policy.ts";

type Value = Policy[PolicyKey];

const PRIORITY_OPTIONS: { value: Priority; title: string; desc: string; icon: "arrow-narrow-down" | "arrow-right" | "arrow-narrow-up" | "alert-triangle" }[] = [
  { value: "low", title: "Low", desc: "Only background work", icon: "arrow-narrow-down" },
  { value: "normal", title: "Normal", desc: "Up to the default", icon: "arrow-right" },
  { value: "high", title: "High", desc: "Ahead of normal work", icon: "arrow-narrow-up" },
  { value: "urgent", title: "Urgent", desc: "First in the queue", icon: "alert-triangle" },
];

export interface PolicyEditorProps {
  policy: Policy;
  /** The role's policy, for a person: rows then show whether each value is the role's or their own. */
  role?: Policy;
  overrides?: PolicyPatch;
  /** Saves one field; `undefined` resets it to the role's value. Resolves once the parent has the result. */
  save: (key: PolicyKey, value: Value | undefined) => Promise<void>;
  disabled?: boolean;
}

function Control({ f, value, save, disabled }: { f: FieldInfo; value: Value; save: (v: Value) => Promise<void>; disabled?: boolean }) {
  if (f.kind === "bool") {
    return <AutoSwitch label={f.label} checked={value as boolean} disabled={disabled} save={(v) => save(v)} />;
  }
  if (f.kind === "priority") {
    return <AutoPicker label={f.label} value={value as Priority} options={PRIORITY_OPTIONS} disabled={disabled} save={(v) => save(v)} menuWidth={260} />;
  }
  const placeholder = f.nullable ? (f.kind === "pools" ? "Every pool" : "No limit") : undefined;
  return (
    <AutoTextField
      label={f.label}
      value={fieldText(f.kind, value)}
      placeholder={placeholder}
      mono={f.kind === "pools" || f.kind === "memory" || f.kind === "cpu" || f.kind === "duration"}
      inputMode={f.kind === "count" ? "numeric" : f.kind === "cu" ? "decimal" : undefined}
      disabled={disabled}
      validate={(draft) => {
        if (f.nullable && !draft.trim()) {
          return null;
        }
        const p = parseField(f.kind, draft);
        return p.ok ? null : p.error;
      }}
      save={async (draft) => {
        if (f.nullable && !draft.trim()) {
          return save(null);
        }
        const p = parseField(f.kind, draft);
        if (p.ok) {
          await save(p.value);
        }
      }}
    />
  );
}

export function PolicyEditor({ policy, role, overrides, save, disabled }: PolicyEditorProps) {
  const toast = useToast();
  // The reset and no-limit buttons have no field to put a failure under, so it goes in a toast.
  const quick = (key: PolicyKey, value: Value | undefined) => void save(key, value).catch((e) => toast({ kind: "error", message: saveError(e) }));
  return (
    <>
      {POLICY_GROUPS.map((g) => (
        <Section key={g.title} title={g.title}>
          <Card>
            <Settings>
              {g.fields.map((f) => {
                const own = role ? originOf(overrides, f.key) === "own" : false;
                const value = policy[f.key];
                return (
                  <div className="setting" key={f.key}>
                    <div className="setting-label">
                      <span className="setting-name">{f.label}</span>
                      <span className="setting-why">{f.why}</span>
                    </div>
                    <div className="setting-control">
                      <div className="control-line">
                        {role ? (
                          <span className={`origin ${own ? "is-own" : ""}`}>
                            {own ? "Own" : "Role"}
                            {own ? <IconButton small icon="arrow-back-up" label="Reset to role" disabled={disabled} onClick={() => quick(f.key, undefined)} /> : null}
                          </span>
                        ) : null}
                        <Control f={f} value={value} disabled={disabled} save={(v) => save(f.key, v)} />
                        {f.nullable ? (
                          <IconButton
                            small
                            icon="infinity"
                            label={f.kind === "pools" ? "Every pool" : "No limit"}
                            disabled={disabled || value == null}
                            onClick={() => quick(f.key, null)}
                          />
                        ) : f.kind !== "bool" ? (
                          <span className="control-slot" aria-hidden="true" />
                        ) : null}
                      </div>
                    </div>
                  </div>
                );
              })}
            </Settings>
          </Card>
        </Section>
      ))}
    </>
  );
}
