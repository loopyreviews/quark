// Integrations: the domains services can be published under. The platform's, which admins
// connect for everyone, and a person's own when their role allows. Each row says whether it works.
import { listIntegrations } from "../../api/resource-endpoints.ts";
import type { Integration } from "../../api/resource-types.ts";
import { plural } from "../../lib/format.ts";
import { useResource } from "../../lib/resource.ts";
import { navigate, paths } from "../../router.ts";
import { useMe } from "../../session.tsx";
import { useTitle } from "../../shell/frame.tsx";
import { Notice } from "../../ui/blocks.tsx";
import { PartOff, isOff } from "../../ui/PartOff.tsx";
import { Button } from "../../ui/controls.tsx";
import { Icon } from "../../ui/icons/Icon.tsx";
import { Card, EmptyState, ErrorState, Page, PageHeader, Row, Rows, RowsSkeleton, Section } from "../../ui/page.tsx";
import { IntegrationState, kindOf } from "./parts.tsx";

function IntegrationRow({ i }: { i: Integration }) {
  const k = kindOf(i.kind);
  return (
    <Row
      href={paths.integration(i.id)}
      lead={
        <span className="row-icon" aria-hidden="true">
          <Icon name={k.icon} size={15} />
        </span>
      }
      name={i.name}
      sub={
        <>
          <span className="mono">{i.domain}</span> · {k.title} · {i.hostnames ? `${plural(i.hostnames, "hostname")} published` : "nothing published"}
        </>
      }
      end={<IntegrationState i={i} />}
    />
  );
}

export function Integrations() {
  useTitle("Integrations");
  const me = useMe();
  const admin = me.user.role === "admin";
  const own = me.user.policy.own_integrations;
  const list = useResource((signal) => listIntegrations({ signal }), [], { live: { topics: ["integration"] } });
  const all = list.data ?? [];
  const platform = all.filter((i) => i.scope === "platform");
  const mine = all.filter((i) => i.scope === "user");
  const canAdd = admin || own;
  const add = canAdd ? (
    <Button tone="primary" icon="plus" onClick={() => navigate(paths.newIntegration())}>
      Connect a domain
    </Button>
  ) : null;

  if (isOff(list.error)) {
    return (
      <Page>
        <PageHeader title="Integrations" />
        <Card>
          <PartOff title="Integrations are off" error={list.error} />
        </Card>
      </Page>
    );
  }

  return (
    <Page>
      <PageHeader title="Integrations">{add}</PageHeader>
      {list.loading ? (
        <Card>
          <RowsSkeleton rows={3} />
        </Card>
      ) : list.error ? (
        <Card>
          <ErrorState error={list.error} onRetry={() => void list.reload()} />
        </Card>
      ) : (
        <>
          <Section title="For everyone">
            <Card clip>
              {platform.length ? (
                <Rows label="The platform's integrations">
                  {platform.map((i) => (
                    <IntegrationRow key={i.id} i={i} />
                  ))}
                </Rows>
              ) : (
                <EmptyState
                  icon="world-www"
                  title="No domain to publish under"
                  line={admin ? "Connect one, and everyone's public services get an address under it." : "Services stay private until an admin connects a domain."}
                  action={admin ? add : null}
                />
              )}
            </Card>
          </Section>
          {own || mine.length ? (
            <Section title="Yours">
              <Card clip>
                {mine.length ? (
                  <Rows label="Your integrations">
                    {mine.map((i) => (
                      <IntegrationRow key={i.id} i={i} />
                    ))}
                  </Rows>
                ) : (
                  <EmptyState compact icon="cloud" title="None of your own" line="Connect a domain of yours to publish your services under it." />
                )}
              </Card>
            </Section>
          ) : !admin ? (
            <Notice>Your role uses the domains above. An admin can allow you to connect your own.</Notice>
          ) : null}
        </>
      )}
    </Page>
  );
}
