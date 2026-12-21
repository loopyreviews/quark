// What a job mounts, as its form holds it, checked with the server's rules (job.rs
// `validate_common`, submit.rs `check_volumes`): a volume's name, an absolute path that is not the
// root and has no "..", no name or path twice, and a size for a volume that does not exist yet.
// A volume's data lives on one node and work that mounts it runs there (placement.rs), so the
// volumes of one job have to agree on the node.
import type { Volume } from "../../api/resource-types.ts";
import type { VolumeMount } from "../../api/types.ts";
import { parseMemory } from "../../lib/quantity.ts";
import { nameError } from "../../lib/validation.ts";

export interface Mount {
  /** The form's own key for the row. Never sent. */
  id: string;
  name: string;
  path: string;
  /** The size to make it at, for a volume this work would create. */
  size: string;
  read_only: boolean;
  /** A volume that does not exist yet: this work makes it. */
  fresh: boolean;
}

export type MountField = "name" | "path" | "size";

/** One field's problem. A missing value waits to be shown; a wrong one speaks as it is typed. */
export interface MountProblem {
  error: string;
  missing: boolean;
}

export type MountProblems = Partial<Record<MountField, MountProblem>>;

let seq = 0;
const nextId = () => `mount-${++seq}`;

/** Where a volume mounts unless the person says otherwise: clear of every system directory. */
const defaultPath = (name: string) => `/mnt/${name}`;

/** A mount of a volume the person already has. */
export function mountOf(volume: Volume): Mount {
  return { id: nextId(), name: volume.name, path: defaultPath(volume.name), size: "", read_only: false, fresh: false };
}

/** An empty row for a volume this work would create. */
export function freshMount(): Mount {
  return { id: nextId(), name: "", path: "", size: "", read_only: false, fresh: true };
}

const wrong = (error: string): MountProblem => ({ error, missing: false });
const missing = (error: string): MountProblem => ({ error, missing: true });

/** Trailing slashes do not make another path: the server compares without them. */
const samePath = (p: string) => p.trim().replace(/\/+$/, "");

function pathProblem(raw: string): MountProblem | null {
  const p = raw.trim();
  if (!p) {
    return missing("Say where it mounts, like /data.");
  }
  if (!p.startsWith("/") || samePath(p) === "" || p.split("/").includes("..")) {
    return wrong('A volume path must be absolute, not the root, and without "..".');
  }
  return null;
}

function sizeProblem(raw: string): MountProblem | null {
  if (!raw.trim()) {
    return missing("Give a size, like 20Gi.");
  }
  // The field is short, so one sentence stands for every way a size can be unreadable.
  const r = parseMemory(raw);
  if (!r.ok) {
    return wrong("Write a size like 20Gi.");
  }
  return r.value === 0 ? wrong("Give a size above zero.") : null;
}

/**
 * Every row's problems, in the rows' order. `volumes` is what the person has, or null while that
 * is not known: then nothing is said about a name that may or may not exist.
 */
export function mountProblems(mounts: Mount[], volumes: Volume[] | null): MountProblems[] {
  const have = volumes ? new Set(volumes.map((v) => v.name)) : null;
  return mounts.map((m, i) => {
    const out: MountProblems = {};
    const name = m.name.trim();
    const earlier = mounts.slice(0, i);
    if (m.fresh) {
      const e = nameError("Name", name);
      if (e) {
        out.name = name ? wrong(e) : missing("Name the volume.");
      } else if (have?.has(name)) {
        out.name = wrong(`You already have a volume called ${name}. Pick its block instead.`);
      } else if (earlier.some((o) => o.name.trim() === name)) {
        out.name = wrong(`The volume ${name} is mounted more than once.`);
      }
      const size = sizeProblem(m.size);
      if (size) {
        out.size = size;
      }
    } else if (have && !have.has(name)) {
      out.name = wrong(`The volume ${name} no longer exists.`);
    }
    const path = pathProblem(m.path);
    if (path) {
      out.path = path;
    } else if (earlier.some((o) => samePath(o.path) === samePath(m.path))) {
      out.path = wrong(`${m.path.trim()} is mounted more than once.`);
    }
    return out;
  });
}

/** The first problem among the rows, as one sentence: what keeps the form from being sent. */
export function firstProblem(problems: MountProblems[]): string | null {
  for (const p of problems) {
    const first = p.name ?? p.size ?? p.path;
    if (first) {
      return first.error;
    }
  }
  return null;
}

/** The node each mounted volume lives on, for those that have been placed. */
function placed(mounts: Mount[], volumes: Volume[] | null): { name: string; node: string }[] {
  const out: { name: string; node: string }[] = [];
  for (const m of mounts) {
    const node = m.fresh ? undefined : volumes?.find((v) => v.name === m.name)?.node;
    if (node) {
      out.push({ name: m.name, node });
    }
  }
  return out;
}

/** The node this work would run on because of what it mounts, with the volume that says so. */
export function homeNode(mounts: Mount[], volumes: Volume[] | null): { node: string; volume: string } | null {
  const first = placed(mounts, volumes)[0];
  return first ? { node: first.node, volume: first.name } : null;
}

/** Volumes on two nodes can never be mounted together: the sentence that says so, or null. */
export function nodeConflict(mounts: Mount[], volumes: Volume[] | null): string | null {
  const all = placed(mounts, volumes);
  const other = all.find((p) => p.node !== all[0].node);
  return other ? `${all[0].name} lives on ${all[0].node} and ${other.name} on ${other.node}. A job runs on one node, so it can't mount both.` : null;
}

/** The request's `volumes`. A size goes only with a volume that is to be made. */
export function toVolumeMounts(mounts: Mount[]): VolumeMount[] {
  return mounts.map((m) => {
    const out: VolumeMount = { name: m.name.trim(), path: m.path.trim() };
    if (m.fresh) {
      out.size = m.size.trim();
    }
    if (m.read_only) {
      out.read_only = true;
    }
    return out;
  });
}
