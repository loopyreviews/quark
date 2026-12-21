// A creation flow in steps, as a cloud console lays one out: a rail that names the steps and shows
// how far along you are, and the row of actions under each step. The page owns the form and decides
// when a step may be left; these are only the rail and the buttons.
import type { ReactNode } from "react";
import { Button } from "./controls.tsx";
import { Icon, type IconName } from "./icons/Icon.tsx";
import "./steps.css";

export interface StepItem<K extends string> {
  key: K;
  /** One or two words: "Resources", "Review". */
  label: string;
}

/**
 * The rail. Steps before the one in hand are done and can be gone back to; a step ahead opens only
 * once it has been reached (`reached` is the furthest step's index), so nothing is skipped.
 */
export function Steps<K extends string>({ steps, current, reached, onGo, label }: { steps: StepItem<K>[]; current: K; reached: number; onGo: (key: K) => void; label: string }) {
  const at = steps.findIndex((s) => s.key === current);
  return (
    <nav className="wizard-rail" aria-label={label}>
      <ol className="steps">
        {steps.map((s, i) => {
          const state = i === at ? "is-current" : i < at ? "is-done" : "is-ahead";
          return (
            <li key={s.key} className={`step ${state}`}>
              <button type="button" className="step-button" aria-current={i === at ? "step" : undefined} disabled={i > reached} onClick={() => i !== at && onGo(s.key)}>
                <span className="step-dot" aria-hidden="true">
                  {i < at ? <Icon name="check" size={13} stroke={2.2} /> : i + 1}
                </span>
                <span className="step-name">{s.label}</span>
                <span className="sr-only">{i < at ? ", done" : i === at ? `, step ${i + 1} of ${steps.length}` : ""}</span>
              </button>
            </li>
          );
        })}
      </ol>
    </nav>
  );
}

/**
 * The buttons under a step: Cancel on the left; on the right Previous (from the second step on) and
 * the step's own way forward, which submits the form it sits in: "Next", or the last step's action.
 */
export function StepActions({
  onCancel,
  onPrevious,
  next = "Next",
  nextIcon,
  busy,
  disabled,
}: {
  onCancel: () => void;
  onPrevious?: () => void;
  next?: ReactNode;
  nextIcon?: IconName;
  busy?: boolean;
  disabled?: boolean;
}) {
  return (
    <div className="step-actions">
      <Button onClick={onCancel}>Cancel</Button>
      <div className="step-actions-move">
        {onPrevious ? <Button onClick={onPrevious}>Previous</Button> : null}
        <Button type="submit" tone="primary" icon={nextIcon} busy={busy} disabled={disabled}>
          {next}
        </Button>
      </div>
    </div>
  );
}
