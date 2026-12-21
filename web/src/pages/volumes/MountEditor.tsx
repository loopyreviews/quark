// Storage for a job, as blocks: every volume the person has, as wide as its size, in the lane of
// the node its data lives on, to press into the job. Under the map, one row per mounted volume
// with where it mounts and whether the job may write to it. A volume that does not exist yet is
// named and sized here, and made when the job is submitted.
import { useEffect, useRef, useState } from "react";
import type { Volume } from "../../api/resource-types.ts";
import { memLabel, plural } from "../../lib/format.ts";
import { gib } from "../../lib/quantity.ts";
import type { Resource } from "../../lib/resource.ts";
import { BlockMap, type MapLane } from "../../ui/blockmap.tsx";
import { Button, IconButton } from "../../ui/controls.tsx";
import { Switch, TextField } from "../../ui/fields.tsx";
import { afterPress } from "../../ui/form.ts";
import { Icon } from "../../ui/icons/Icon.tsx";
import { Bone, EmptyState, ErrorState } from "../../ui/page.tsx";
import { useWorkNames, type WorkNames } from "../secrets/usedBy.tsx";
import { freshMount, homeNode, mountOf, mountProblems, nodeConflict, type Mount, type MountField } from "./mounts.ts";

/** "notebook, moons-status", or a count until the names arrive, so ids never show. */
function usedBy(ids: string[], names: WorkNames): string {
  return names ? ids.map((id) => names.get(id)?.name ?? id).join(", ") : plural(ids.length, "workload");
}

const where = (v: Volume) => (v.node ? `on ${v.node}` : "not placed yet");

const ROW_FIELDS: readonly MountField[] = ["name", "size", "path"];

/** What a volume to be made is called until it has a name. Not "New volume": that is the button. */
const UNNAMED = "Unnamed";

/**
 * The map's lanes: one per node that holds a volume, then the volumes no node holds yet, then
 * the ones this job would make. Within a lane the largest comes first. Exported for tests.
 */
export function lanesOf(volumes: Volume[], mounts: Mount[], names: WorkNames): MapLane[] {
  const home = homeNode(mounts, volumes);
  const picked = new Set(mounts.filter((m) => !m.fresh).map((m) => m.name));
  const byNode = new Map<string, Volume[]>();
  for (const v of volumes) {
    const key = v.node ?? "";
    byNode.set(key, [...(byNode.get(key) ?? []), v]);
  }
  const block = (v: Volume) => {
    const used = v.used_by ?? [];
    return {
      key: v.name,
      label: v.name,
      figure: memLabel(v.size),
      weight: gib(v.size),
      selected: picked.has(v.name),
      off: home && v.node && v.node !== home.node && !picked.has(v.name) ? `It lives on ${v.node}. This job runs on ${home.node}.` : undefined,
      hint: used.length ? `Mounted by ${usedBy(used, names)}` : undefined,
    };
  };
  const lane = (key: string, label: string, list: Volume[]): MapLane => ({
    key,
    label,
    blocks: [...list].sort((a, b) => gib(b.size) - gib(a.size) || a.name.localeCompare(b.name)).map(block),
  });
  const lanes = [...byNode.keys()]
    .filter(Boolean)
    .sort()
    .map((node) => lane(`node:${node}`, node, byNode.get(node)!));
  if (byNode.has("")) {
    lanes.push(lane("unplaced", "Not placed", byNode.get("")!));
  }
  const fresh = mounts.filter((m) => m.fresh);
  if (fresh.length) {
    lanes.push({
      key: "new",
      label: "New",
      blocks: fresh.map((m) => ({ key: m.id, label: m.name.trim() || UNNAMED, figure: gib(m.size) > 0 ? memLabel(m.size) : undefined, weight: gib(m.size), selected: true })),
    });
  }
  return lanes;
}

function MapSkeleton() {
  return (
    <div className="blockmap" aria-hidden="true">
      {[100, 46, 18].map((w) => (
        <div className="blockmap-lane" key={w}>
          <Bone w={44} h={12} />
          <Bone w={`${w}%`} h={46} />
        </div>
      ))}
    </div>
  );
}

export interface MountEditorProps {
  mounts: Mount[];
  onChange: (next: Mount[]) => void;
  /** The person's volumes. */
  volumes: Resource<Volume[]>;
  /** Show what is missing too, not only what is wrong: once the step was asked to be left. */
  reveal: boolean;
  /** What the server or the person's limits say about the volumes. */
  error?: string | null;
}

export function MountEditor({ mounts, onChange, volumes, reveal, error }: MountEditorProps) {
  const list = volumes.data;
  const names = useWorkNames((list ?? []).flatMap((v) => v.used_by ?? []));
  // Fields the person has left: a missing value speaks from then on.
  const [left, setLeft] = useState<ReadonlySet<string>>(new Set());
  const problems = mountProblems(mounts, list);
  const home = homeNode(mounts, list);
  const conflict = nodeConflict(mounts, list);
  const lanes = lanesOf(list ?? [], mounts, names);

  const update = (id: string, patch: Partial<Mount>) => onChange(mounts.map((m) => (m.id === id ? { ...m, ...patch } : m)));
  const remove = (id: string) => onChange(mounts.filter((m) => m.id !== id));
  const toggle = (key: string) => {
    const at = mounts.find((m) => (m.fresh ? m.id === key : m.name === key));
    if (at) {
      remove(at.id);
      return;
    }
    const v = list?.find((x) => x.name === key);
    if (v) {
      onChange([...mounts, mountOf(v)]);
    }
  };
  // A new row starts in its name. Not `autoFocus`: coming back to the step must not jump into a row.
  const added = useRef<string | null>(null);
  useEffect(() => {
    if (added.current) {
      document.getElementById(`${added.current}-name`)?.focus();
      added.current = null;
    }
  }, [mounts]);
  const add = () => {
    const m = freshMount();
    added.current = m.id;
    onChange([...mounts, m]);
  };
  // What leaving a field puts on the page waits for the press that took the focus away: a line
  // that appears while a button under it is still down moves the button from under the pointer.
  const pending = useRef(new Set<() => void>());
  useEffect(
    () => () => {
      for (const cancel of pending.current) {
        cancel();
      }
    },
    [],
  );
  const leave = (id: string, fields: readonly MountField[]) => {
    let cancel: (() => void) | null = null;
    cancel = afterPress(() => {
      if (cancel) {
        pending.current.delete(cancel);
      }
      setLeft((s) => {
        const next = new Set(s);
        for (const f of fields) {
          next.add(`${id}:${f}`);
        }
        return next.size === s.size ? s : next;
      });
    });
    if (cancel) {
      pending.current.add(cancel);
    }
  };
  const say = (i: number, field: MountField): string | null => {
    const p = problems[i][field];
    return p && (!p.missing || reveal || left.has(`${mounts[i].id}:${field}`)) ? p.error : null;
  };

  return (
    <>
      <div className="card-pad">
        {!list && volumes.error ? (
          <ErrorState compact error={volumes.error} onRetry={() => void volumes.reload()} />
        ) : !list ? (
          <MapSkeleton />
        ) : lanes.length === 0 ? (
          <EmptyState compact icon="database" title="No volumes yet" line="A volume keeps data between jobs. Make one here and later jobs can mount it too." />
        ) : (
          <BlockMap lanes={lanes} onToggle={toggle} label="Volumes" />
        )}
      </div>
      {mounts.length ? (
        <div className="mounts" role="list" aria-label="Mounts">
          {mounts.map((m, i) => {
            const v = m.fresh ? undefined : list?.find((x) => x.name === m.name);
            const used = v?.used_by ?? [];
            const title = m.name.trim() || "the new volume";
            return (
              <div
                className="mount"
                role="listitem"
                key={m.id}
                // Leaving the row leaves all of it: what it still needs speaks, not only the last field.
                onBlur={(e) => {
                  if (!e.currentTarget.contains(e.relatedTarget as Node | null)) {
                    leave(m.id, ROW_FIELDS);
                  }
                }}
              >
                {m.fresh ? (
                  <div className="mount-new">
                    <TextField
                      id={`${m.id}-name`}
                      aria-label="Volume name"
                      placeholder="checkpoints"
                      value={m.name}
                      onChange={(name) => update(m.id, { name })}
                      onBlur={() => leave(m.id, ["name"])}
                      error={say(i, "name")}
                    />
                    <TextField aria-label="Size" mono placeholder="20Gi" value={m.size} onChange={(size) => update(m.id, { size })} onBlur={() => leave(m.id, ["size"])} error={say(i, "size")} />
                  </div>
                ) : (
                  <div className="mount-what">
                    <span className="mount-name">{m.name}</span>
                    {say(i, "name") ? (
                      <span className="error-line">{say(i, "name")}</span>
                    ) : v ? (
                      <span className="mount-sub">
                        {memLabel(v.size)} · {where(v)}
                        {used.length ? ` · mounted by ${usedBy(used, names)}` : ""}
                      </span>
                    ) : null}
                  </div>
                )}
                <TextField
                  className="mount-path"
                  aria-label={`Path for ${title}`}
                  mono
                  placeholder="/data"
                  value={m.path}
                  onChange={(path) => update(m.id, { path })}
                  onBlur={() => leave(m.id, ["path"])}
                  error={say(i, "path")}
                />
                <label className="mount-ro">
                  Read only
                  <Switch checked={m.read_only} onChange={(read_only) => update(m.id, { read_only })} label={`Read only for ${title}`} />
                </label>
                <span className="mount-end">
                  <IconButton icon="x" label={`Remove ${title}`} onClick={() => remove(m.id)} />
                </span>
              </div>
            );
          })}
        </div>
      ) : null}
      <div className="mounts-foot">
        <Button icon="plus" onClick={add}>
          New volume
        </Button>
        {conflict || error ? (
          <p className="error-line">{conflict ?? error}</p>
        ) : home ? (
          <p className="mounts-note">
            <Icon name="server" size={14} />
            <span>
              It runs on {home.node}, where {home.volume} lives.
            </span>
          </p>
        ) : null}
      </div>
    </>
  );
}
