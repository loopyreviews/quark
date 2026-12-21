// How to push to this server's registry, with its own address and the architectures its nodes
// run. Two ways: the Quark CLI (no Docker daemon in the path of the bytes), or docker itself.
import type { ServerInfo } from "../../api/types.ts";
import { Notice } from "../../ui/blocks.tsx";
import { CodeBlock } from "../../ui/CodeBlock.tsx";

/** The host to push to: the registry's, or the server's own (it serves `/v2/` itself). */
export function pushHost(info: ServerInfo): string {
  if (info.registry.push_host) {
    return info.registry.push_host;
  }
  try {
    return new URL(info.base_url).host;
  } catch {
    return "";
  }
}

/** `--platform` for the architectures the caller's nodes run; amd64 when unknown. */
export function platformFlag(archs: string[] | undefined): string {
  const list = archs?.length ? archs : ["amd64"];
  return list.map((a) => `linux/${a}`).join(",");
}

export function pushCommands(info: ServerInfo, username: string): { cli: string; docker: string; daemon: string | null; multi: boolean } {
  const host = pushHost(info);
  const archs = info.registry.architectures;
  const multi = (archs?.length ?? 0) > 1;
  const first = `linux/${archs?.[0] ?? "amd64"}`;
  const ref = `${username}/train:1`;
  const cli = [`docker build --platform ${first} -t train:1 .`, `quark image push ${ref} --docker train:1`].join("\n");
  const docker = [
    `docker login ${host} -u ${username}`,
    "# The password is an API token with the registry scope.",
    multi ? `docker buildx build --platform ${platformFlag(archs)} -t ${host}/${ref} --push .` : `docker build --platform ${first} -t ${host}/${ref} .`,
    ...(multi ? [] : [`docker push ${host}/${ref}`]),
  ].join("\n");
  const daemon = info.registry.insecure ? JSON.stringify({ "insecure-registries": [host] }, null, 2) : null;
  return { cli, docker, daemon, multi };
}

export function HowToPush({ info, username, canPush }: { info: ServerInfo; username: string; canPush: boolean }) {
  const c = pushCommands(info, username);
  const archs = info.registry.architectures;
  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 14 }}>
      {!canPush ? <Notice tone="wait">Your role can pull images but not push them. An admin can allow it.</Notice> : null}
      <p className="soft" style={{ fontSize: 13 }}>
        {archs?.length ? `The nodes your work runs on are ${archs.join(" and ")}, so build for ${archs.length > 1 ? "one of them, or both" : "that"}. ` : ""}
        In a job or service, write the image as <span className="mono">{username}/train:1</span>.
      </p>
      <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
        <span className="stat-label">With the Quark CLI</span>
        <CodeBlock code={c.cli} lang="shell" label="Push with the Quark CLI" />
      </div>
      <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
        <span className="stat-label">With Docker</span>
        <CodeBlock code={c.docker} lang="shell" label="Push with Docker" />
      </div>
      {c.daemon ? (
        <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
          <span className="soft" style={{ fontSize: 13 }}>
            This registry speaks plain HTTP, so Docker refuses it until you list it in its daemon settings (daemon.json, or Docker Desktop's Docker Engine settings) and restart Docker. The Quark CLI
            needs nothing.
          </span>
          <CodeBlock code={c.daemon} lang="json" label="Docker daemon settings" />
        </div>
      ) : null}
    </div>
  );
}
