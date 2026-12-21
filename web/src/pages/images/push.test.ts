import { describe, expect, it } from "vitest";
import type { ServerInfo } from "../../api/types.ts";
import { platformFlag, pushCommands, pushHost } from "./push.tsx";

const info = (over: Partial<ServerInfo["registry"]> = {}, base = "http://127.0.0.1:18200"): ServerInfo =>
  ({ base_url: base, registry: { push_host: "registry.example.com", pull_host: "registry.example.com", insecure: false, ...over } }) as ServerInfo;

describe("how to push", () => {
  it("uses the push host, or the server's own", () => {
    expect(pushHost(info())).toBe("registry.example.com");
    expect(pushHost(info({ push_host: "" }))).toBe("127.0.0.1:18200");
  });
  it("builds for the nodes' architectures", () => {
    expect(platformFlag(undefined)).toBe("linux/amd64");
    expect(platformFlag(["amd64", "arm64"])).toBe("linux/amd64,linux/arm64");
    const one = pushCommands(info({ architectures: ["arm64"] }), "ada");
    expect(one.cli).toContain("--platform linux/arm64");
    expect(one.docker).toContain("docker push registry.example.com/ada/train:1");
    const two = pushCommands(info({ architectures: ["amd64", "arm64"] }), "ada");
    expect(two.docker).toContain("buildx build --platform linux/amd64,linux/arm64 -t registry.example.com/ada/train:1 --push .");
  });
  it("tells Docker about a plain-HTTP registry", () => {
    expect(pushCommands(info(), "ada").daemon).toBeNull();
    expect(pushCommands(info({ insecure: true }), "ada").daemon).toContain('"insecure-registries"');
  });
});
