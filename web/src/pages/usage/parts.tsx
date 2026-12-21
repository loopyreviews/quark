// Pieces of usage shared by the usage page and the people pages.
import type { WindowUsage } from "../../api/types.ts";
import { cu, until } from "../../lib/format.ts";
import { useNow } from "../../ui/RelativeTime.tsx";
import { Meter } from "../../ui/Meter.tsx";
import { overLimit } from "./cu.ts";

/** A week or month window: used and reserved against the limit, with when it resets. */
export function WindowMeter({ title, w, compact }: { title: string; w: WindowUsage; compact?: boolean }) {
  const now = useNow();
  const over = overLimit(w);
  return (
    <Meter
      label={title}
      aside={compact ? <span className={over ? "over" : undefined}>{fraction(w)}</span> : `Resets ${until(w.end, now)}`}
      figure={
        compact ? undefined : (
          <>
            <span className={over ? "over" : undefined}>{cu(w.used)}</span>
            <span className="soft"> {w.limit != null ? `of ${cu(w.limit)} CU` : "CU, no limit"}</span>
          </>
        )
      }
      segments={[
        { label: "Used", value: w.used, color: over ? "var(--red)" : "var(--ink)" },
        { label: "Reserved", value: w.reserved, color: "var(--series-3)" },
      ]}
      limit={w.limit}
      scale={w.limit == null ? Math.max(w.used + w.reserved, 1) * 1.25 : undefined}
      format={(n) => `${cu(n)} CU`}
      legend={!compact}
      compact={compact}
    />
  );
}

/** "120 of 400" or "120", for tables and compact meters. */
export function fraction(w: WindowUsage): string {
  return w.limit != null ? `${cu(w.used)} of ${cu(w.limit)}` : cu(w.used);
}

/** A window's figure for a table cell, red past its limit. */
export function WindowCell({ w }: { w: WindowUsage }) {
  return <span className={overLimit(w) ? "over" : undefined}>{fraction(w)}</span>;
}
