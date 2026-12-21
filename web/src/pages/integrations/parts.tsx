// Pieces the integrations pages share: the status pill and what each kind means in words.
import type { Integration } from "../../api/resource-types.ts";
import { StatePill } from "../../ui/controls.tsx";
import { Brand, type BrandName } from "../../ui/icons/Brand.tsx";
import { Icon, type IconName } from "../../ui/icons/Icon.tsx";

export function IntegrationState({ i }: { i: Pick<Integration, "status"> }) {
  return i.status === "ready" ? (
    <StatePill tone="ok" label="Ready" />
  ) : i.status === "pending" ? (
    <StatePill tone="info" label="Setting up" live />
  ) : i.status === "error" ? (
    <StatePill tone="err" label="Not working" />
  ) : (
    <StatePill tone="idle" label={i.status} />
  );
}

export const KIND: Record<string, { title: string; icon: IconName; brand?: BrandName }> = {
  cloudflare: { title: "Quark manages Cloudflare", icon: "cloud", brand: "cloudflare" },
  domain: { title: "The domain already reaches Quark", icon: "world-www" },
};

export function kindOf(kind: string): { title: string; icon: IconName; brand?: BrandName } {
  return KIND[kind] ?? { title: kind, icon: "plug" };
}

/** A kind's mark: Cloudflare's own logo where Quark drives Cloudflare, a line icon otherwise. */
export function KindMark({ kind, size = 15 }: { kind: string; size?: number }) {
  const k = kindOf(kind);
  return k.brand ? <Brand name={k.brand} size={size + 3} /> : <Icon name={k.icon} size={size} />;
}

/** The status in a sentence: the server's own message when it has one. */
export function statusLine(i: Integration): string {
  if (i.message) {
    return i.message;
  }
  switch (i.status) {
    case "ready":
      return `Working. Services can publish under ${i.domain}.`;
    case "pending":
      return i.kind === "cloudflare" ? "Creating the tunnel and its DNS records." : "Checking that names under the domain reach this server.";
    default:
      return "It isn't working. Check it again for the reason.";
  }
}
