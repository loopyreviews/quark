// Connect a domain to publish services under. One clear choice at the start: Quark manages
// Cloudflare (account, zone, domain and an API token with three named permissions), or the domain
// already reaches Quark (its name, and optionally a tunnel token so Quark runs the connector).
// Tokens are write-only: typed here once, never shown or filled in again.
import { useMemo, useRef, useState } from "react";
import { newIdempotencyKey } from "../../api/client.ts";
import { createCloudflare, createDomain, listIntegrations, type IntegrationScopeQuery } from "../../api/resource-endpoints.ts";
import type { IntegrationKind } from "../../api/resource-types.ts";
import { useResource } from "../../lib/resource.ts";
import { nameError } from "../../lib/validation.ts";
import { navigate, paths } from "../../router.ts";
import { useMe } from "../../session.tsx";
import { useTitle } from "../../shell/frame.tsx";
import { ChoiceList, PartOff, isPartOff, type Choice } from "../../ui/blocks.tsx";
import { Button } from "../../ui/controls.tsx";
import { PasswordField, TextField } from "../../ui/fields.tsx";
import { useForm } from "../../ui/form.ts";
import { Icon } from "../../ui/icons/Icon.tsx";
import { Card, EmptyState, ErrorLine, Page, PageHeader, RowsSkeleton } from "../../ui/page.tsx";

type Values = {
  scope: IntegrationScopeQuery;
  kind: IntegrationKind;
  name: string;
  account_id: string;
  zone: string;
  domain: string;
  api_token: string;
  tunnel_token: string;
};

const DOMAIN = /^([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}$/;

/** The three permissions the Cloudflare token needs, as Cloudflare's token page names them. */
export const CLOUDFLARE_PERMISSIONS = [
  { scope: "Account", name: "Cloudflare Tunnel", level: "Edit", why: "to make the tunnel and route its hostnames" },
  { scope: "Zone", name: "DNS", level: "Edit", why: "to point each published name at the tunnel" },
  { scope: "Zone", name: "Zone", level: "Read", why: "to find the zone by its name" },
];

export function domainError(raw: string, what: string): string | null {
  const d = raw.trim().toLowerCase();
  if (!d) {
    return null;
  }
  return DOMAIN.test(d) ? null : `${what} is a domain like example.com.`;
}

export function NewIntegration() {
  useTitle("Connect a domain");
  const me = useMe();
  const admin = me.user.role === "admin";
  const own = me.user.policy.own_integrations;
  const probe = useResource((signal) => listIntegrations({ signal }), []);
  const [refused, setRefused] = useState<unknown>(null);
  const rules = useMemo(
    () => ({
      name: (v: string) => nameError("Name", v.trim()),
      account_id: (v: string, all: Values) =>
        all.kind === "cloudflare" && !/^[0-9a-f]{32}$/.test(v.trim()) ? "An account ID is 32 characters of 0-9 and a-f. Cloudflare shows it on the account's overview page." : null,
      zone: (v: string, all: Values) => (all.kind === "cloudflare" ? (v.trim() ? domainError(v, "A zone") : "Give the zone, like example.com.") : null),
      domain: (v: string, all: Values) => {
        if (all.kind === "domain") {
          return v.trim() ? domainError(v, "The domain") : "Give the domain, like apps.example.com.";
        }
        const d = v.trim().toLowerCase();
        const z = all.zone.trim().toLowerCase();
        if (!d) {
          return null;
        }
        return domainError(d, "The domain") ?? (z && d !== z && !d.endsWith(`.${z}`) ? `It must be ${z} or a name under it.` : null);
      },
      api_token: (v: string, all: Values) => (all.kind === "cloudflare" && !v.trim() ? "Paste the API token." : null),
    }),
    [],
  );
  const form = useForm<Values>({
    initial: { scope: admin ? "platform" : "user", kind: "cloudflare", name: "", account_id: "", zone: "", domain: "", api_token: "", tunnel_token: "" },
    required: { name: "Name it, so you can tell it apart." },
    rules,
  });
  const v = form.values;
  const keys = useRef(new Map<string, string>());
  const keyFor = (k: string) => {
    if (!keys.current.has(k)) {
      keys.current.set(k, newIdempotencyKey());
    }
    return keys.current.get(k)!;
  };
  const back = { href: paths.integrations(), label: "Integrations" };
  const off = refused ?? (isPartOff(probe.error) ? probe.error : null);

  if (off) {
    return (
      <Page>
        <PageHeader title="Connect a domain" back={back} />
        <Card>
          <PartOff title="Integrations are off" error={off} />
        </Card>
      </Page>
    );
  }
  if (!admin && !own) {
    return (
      <Page>
        <PageHeader title="Connect a domain" back={back} />
        <Card>
          <EmptyState
            icon="lock"
            title="Your role can't connect domains"
            line="An admin connects domains for everyone, or can allow you to connect your own."
            action={<Button onClick={() => navigate(paths.integrations())}>Integrations</Button>}
          />
        </Card>
      </Page>
    );
  }
  if (probe.loading) {
    return (
      <Page>
        <PageHeader title="Connect a domain" back={back} />
        <Card>
          <RowsSkeleton rows={3} lead={false} end={false} />
        </Card>
      </Page>
    );
  }

  const kinds: Choice<IntegrationKind>[] = [
    {
      value: "cloudflare",
      icon: "cloud",
      title: "Quark manages Cloudflare",
      desc: "Give it a Cloudflare zone and an API token. Quark makes the tunnel and a DNS record for each service it publishes.",
    },
    {
      value: "domain",
      icon: "world-www",
      title: "The domain already reaches Quark",
      desc: "Every name under it already reaches this server's public gateway, through a tunnel or proxy kept outside Quark.",
    },
  ];
  const scopes: Choice<IntegrationScopeQuery>[] = [
    { value: "platform", icon: "users-group", title: "For everyone", desc: "Everyone's public services can publish under it." },
    { value: "user", icon: "user", title: "Just for me", desc: "Only your services publish under it.", disabled: own ? false : "Your role can't have integrations of its own." },
  ];

  return (
    <Page>
      <PageHeader title="Connect a domain" back={back} />
      <form
        noValidate
        style={{ display: "flex", flexDirection: "column", gap: 14, maxWidth: 760 }}
        onSubmit={(e) => {
          e.preventDefault();
          void form.submit(async (x) => {
            const name = x.name.trim();
            try {
              const made =
                x.kind === "cloudflare"
                  ? await createCloudflare(
                      { name, account_id: x.account_id.trim(), zone: x.zone.trim().toLowerCase(), domain: x.domain.trim().toLowerCase() || null, api_token: x.api_token.trim() },
                      x.scope,
                      keyFor(`${x.scope}:cf:${name}:${x.zone}:${x.domain}`),
                    )
                  : await createDomain({ name, domain: x.domain.trim().toLowerCase(), tunnel_token: x.tunnel_token.trim() || null }, x.scope, keyFor(`${x.scope}:domain:${name}:${x.domain}`));
              navigate(paths.integration(made.id));
            } catch (err) {
              if (isPartOff(err)) {
                setRefused(err);
                return;
              }
              throw err;
            }
          });
        }}
      >
        {admin ? (
          <Card pad>
            <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
              <h2 className="card-title">Who publishes under it</h2>
              <ChoiceList row label="Who publishes under it" value={v.scope} options={scopes} onChange={(s) => form.set("scope", s)} />
            </div>
          </Card>
        ) : null}
        <Card pad>
          <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
            <h2 className="card-title">How the domain reaches Quark</h2>
            <ChoiceList label="How the domain reaches Quark" value={v.kind} options={kinds} onChange={(k) => form.set("kind", k)}>
              {v.kind === "cloudflare" ? (
                <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
                  <TextField label="Name" placeholder="Main zone" {...form.field("name")} />
                  <div className="grid-2 is-top">
                    <TextField label="Zone" mono placeholder="example.com" {...form.field("zone")} hint="The domain as Cloudflare lists it." />
                    <TextField label="Domain" mono placeholder={v.zone.trim() || "Default: the zone"} {...form.field("domain")} hint="Optional: a name under the zone, like apps.example.com." />
                  </div>
                  <TextField label="Account ID" mono placeholder="32 characters, 0-9 and a-f" {...form.field("account_id")} />
                  <PasswordField label="API token" autoComplete="off" {...form.field("api_token")} hint="Stored encrypted. Nobody can read it back, you included." />
                  <div className="permission-list">
                    <span className="stat-label">The token needs these three permissions</span>
                    <ul>
                      {CLOUDFLARE_PERMISSIONS.map((p) => (
                        <li key={p.name}>
                          <Icon name="key" size={13} />
                          <span>
                            <b>
                              {p.scope} · {p.name} · {p.level}
                            </b>{" "}
                            <span className="soft">{p.why}</span>
                          </span>
                        </li>
                      ))}
                    </ul>
                  </div>
                </div>
              ) : (
                <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
                  <TextField label="Name" placeholder="Lab domain" {...form.field("name")} />
                  <TextField label="Domain" mono placeholder="apps.example.com" {...form.field("domain")} hint="Every name under it must already reach this server's public gateway." />
                  <PasswordField
                    label="Tunnel token"
                    autoComplete="off"
                    {...form.field("tunnel_token")}
                    hint="Optional. Give the Cloudflare tunnel's token and Quark runs its connector for you. Stored encrypted; never shown again."
                  />
                </div>
              )}
            </ChoiceList>
          </div>
        </Card>
        <p className="soft" style={{ fontSize: 12.5 }}>
          After connecting, Quark checks it: the token, the zone and the tunnel, then that a name under the domain reaches this server. If something is wrong it says what.
        </p>
        <ErrorLine error={form.serverLine} />
        <div style={{ display: "flex", justifyContent: "flex-end", gap: 8 }}>
          <Button onClick={() => navigate(paths.integrations())}>Cancel</Button>
          <Button type="submit" tone="primary" icon="plug" busy={form.busy} disabled={!form.valid}>
            Connect
          </Button>
        </div>
      </form>
    </Page>
  );
}
