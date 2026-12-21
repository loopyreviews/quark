// Pieces the node pages share: the four-part resource bar and a node's state marks.
import type { Node } from "../../api/types.ts";
import { Chip, StatePill } from "../../ui/controls.tsx";
import { Meter } from "../../ui/Meter.tsx";
import type { Split } from "./split.ts";

/** Quark's work, the reserve, other tenants, then free: the same four colours on every bar. */
export const SPLIT_COLORS = {
  allocated: "var(--series-2)",
  reserve: "var(--series-3)",
  other: "var(--series-4)",
  free: "var(--line-strong)",
};

export function SplitBar({ s, compact, legend }: { s: Split; compact?: boolean; legend?: boolean }) {
  const aside = s.live != null ? `${s.format(s.live)} in use` : `${s.format(s.free)} free`;
  return (
    <Meter
      compact={compact}
      label={s.label}
      aside={compact ? `${s.format(s.free)} free of ${s.format(s.total)}` : aside}
      figure={
        compact ? undefined : (
          <>
            {s.format(s.free)}
            <span className="soft"> free of {s.format(s.total)}</span>
          </>
        )
      }
      segments={[
        { label: "Quark", value: s.allocated, color: SPLIT_COLORS.allocated },
        { label: "Reserved", value: s.reserve, color: SPLIT_COLORS.reserve },
        { label: "Other tenants", value: s.other, color: SPLIT_COLORS.other },
        { label: "Free", value: s.free, color: SPLIT_COLORS.free },
      ]}
      scale={Math.max(s.total, s.allocated + s.reserve + s.other + s.free, Number.EPSILON)}
      format={s.format}
      legend={legend}
    />
  );
}

/** Ready or not, and whether Quark places new work there. */
export function NodeState({ node }: { node: Node }) {
  if (!node.ready) {
    return <StatePill tone="err" label="Not ready" />;
  }
  if (!node.schedulable) {
    return <StatePill tone="idle" label="Drained" icon="player-pause" />;
  }
  return <StatePill tone="ok" label="Ready" />;
}

/** The pool a node is in, as the quiet chip that metadata wears. */
export function PoolChip({ pool }: { pool: string }) {
  return <Chip icon="stack-2">{pool}</Chip>;
}
