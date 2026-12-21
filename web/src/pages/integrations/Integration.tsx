// One integration: whether it works and, if not, what is wrong in plain words; its tunnel and
// connector; the hostnames published through it; checking it again; and removing it, which the
// server refuses while services are published through it (and says which).
import { useState } from "react";
import { ApiError } from "../../api/client.ts";
import { checkIntegration, deleteIntegration, getIntegration, listServicesBy } from "../../api/resource-endpoints.ts";
import { dateTime, plural } from "../../lib/format.ts";
import { useResource } from "../../lib/resource.ts";
import { navigate, paths } from "../../router.ts";
import { useMe } from "../../session.tsx";
import { useTitle } from "../../shell/frame.tsx";
import { PartOff, isOff } from "../../ui/PartOff.tsx";
import { Badge, Button, IconButton, copyText } from "../../ui/controls.tsx";
import { Icon } from "../../ui/icons/Icon.tsx";
import { Menu, MenuRow, MenuSeparator, Modal, useMenu } from "../../ui/overlay.tsx";
import { Bone, Card, EmptyState, ErrorLine, ErrorState, Kv, Page, PageHeader, Rows, RowsSkeleton, Section } from "../../ui/page.tsx";
import { ServiceRow } from "../services/parts.tsx";
import { IntegrationState, KindMark, kindOf, statusLine } from "./parts.tsx";

export function IntegrationPage({ id }: { id: string }) {
  const me = useMe();
  const admin = me.user.role === "admin";
  const res = useResource((signal) => getIntegration(id, { signal }), [id], { live: { topics: ["integration"], id } });
  const i = res.data;
  useTitle(i?.name ?? "Integration");
  // The services published through it: public addresses under its domain.
  const published = useResource(i ? (signal) => listServicesBy({ all: admin || undefined, limit: 500 }, { signal }) : null, [i?.domain, admin], { live: { topics: ["service"] } });
  const menu = useMenu();
  const [checking, setChecking] = useState(false);
  const [checkError, setCheckError] = useState<unknown>(null);
  const [removing, setRemoving] = useState(false);
  const [busy, setBusy] = useState(false);
  const [removeError, setRemoveError] = useState<unknown>(null);
  const back = { href: paths.integrations(), label: "Integrations" };

  if (res.loading) {
    return (
      <Page>
        <PageHeader title={<Bone w={180} h={22} />} back={back} />
        <Card>
          <RowsSkeleton rows={4} lead={false} />
        </Card>
      </Page>
    );
  }
  if (res.error || !i) {
    const missing = res.error instanceof ApiError && res.error.status === 404;
    return (
      <Page>
        <PageHeader title="Integration" back={back} />
        <Card>
          {isOff(res.error) ? (
            <PartOff title="Integrations are off" error={res.error} />
          ) : missing ? (
            <EmptyState
              icon="search"
              title="No such integration"
              line="It was removed, or it is someone else's."
              action={<Button onClick={() => navigate(paths.integrations())}>All integrations</Button>}
            />
          ) : (
            <ErrorState error={res.error} onRetry={() => void res.reload()} />
          )}
        </Card>
      </Page>
    );
  }

  const canChange = i.scope === "platform" ? admin : i.owner === me.user.username || admin;
  const k = kindOf(i.kind);
  const services = (published.data?.items ?? []).filter((s) => s.urls.some((u) => u.public && new URL(u.url).hostname.endsWith(`.${i.domain}`)));
  const items: [React.ReactNode, React.ReactNode][] = [
    [
      "Kind",
      <>
        <span className="soft">
          <KindMark kind={i.kind} size={14} />
        </span>{" "}
        {k.title}
      </>,
    ],
    ["Domain", <span className="mono">{i.domain}</span>],
    ["For", i.scope === "platform" ? "Everyone on this server" : i.owner === me.user.username ? "You" : (i.owner ?? "Its owner")],
  ];
  if (i.kind === "cloudflare") {
    items.push(["Zone", <span className="mono">{i.zone}</span>]);
    items.push(["Account", <span className="mono">{i.account_id}</span>]);
  }
  items.push(["Tunnel", i.tunnel_id ? <span className="mono">{i.tunnel_id}</span> : i.kind === "cloudflare" ? "Not made yet" : "Kept outside Quark"]);
  items.push(["Connector", i.connector ? (i.status === "ready" ? "Quark runs it, and it is connected" : "Quark runs it") : "Runs outside Quark"]);
  items.push(["Published", plural(i.hostnames, "hostname")]);
  items.push(["Connected", dateTime(i.created_at)]);
  items.push(["Token", i.kind === "cloudflare" || i.connector ? "Stored encrypted. It is never shown again." : "None"]);

  const bad = i.status === "error";
  return (
    <Page>
      <PageHeader
        title={i.name}
        back={back}
        lead={
          <>
            <IntegrationState i={i} />
            {i.scope === "platform" ? <Badge tone="grey">Platform</Badge> : null}
          </>
        }
      >
        {canChange ? (
          <Button
            icon="refresh"
            busy={checking}
            onClick={async () => {
              setChecking(true);
              setCheckError(null);
              try {
                const x = await checkIntegration(i.id);
                res.set(() => x);
              } catch (e) {
                setCheckError(e);
              } finally {
                setChecking(false);
              }
            }}
          >
            Check again
          </Button>
        ) : null}
        <IconButton ref={menu.anchor} icon="dots" label="More actions" aria-haspopup="menu" aria-expanded={menu.open} onClick={menu.toggle} />
        <Menu anchor={menu.anchor} open={menu.open} onClose={menu.close} label="Integration actions" align="end" width={220}>
          <MenuRow
            icon="copy"
            label="Copy ID"
            detail={<span className="handle">{i.id}</span>}
            onSelect={() => {
              menu.close();
              void copyText(i.id);
            }}
          />
          {canChange ? (
            <>
              <MenuSeparator />
              <MenuRow
                icon="trash"
                label="Remove"
                danger
                note={i.hostnames ? "Still publishing" : undefined}
                onSelect={() => {
                  menu.close();
                  setRemoving(true);
                }}
              />
            </>
          ) : null}
        </Menu>
      </PageHeader>

      <Card pad>
        <div className="stack">
          <div className="icon-line is-roomy">
            <span className={`icon-line-icon${bad ? " tone-err" : i.status === "ready" && !i.message ? " tone-ok" : ""}`}>
              {/* A working integration can still carry a note (the probe could not tell, one name did not publish): that is not a green check. */}
              <Icon name={bad ? "alert-triangle" : i.status !== "ready" ? "hourglass" : i.message ? "info-circle" : "circle-check"} size={16} />
            </span>
            <span className={bad ? "tone-err" : undefined}>{statusLine(i)}</span>
          </div>
          {checkError ? <ErrorLine error={checkError} /> : null}
          <Kv items={items} />
        </div>
      </Card>

      <Section title="Published through it">
        <Card clip>
          {published.loading ? (
            <RowsSkeleton rows={2} />
          ) : services.length ? (
            <Rows label="Services published through it">
              {services.map((s) => (
                <ServiceRow key={s.id} service={s} showOwner={admin} />
              ))}
            </Rows>
          ) : (
            <EmptyState
              compact
              icon="world-www"
              title={i.hostnames ? `${plural(i.hostnames, "hostname")}, none of them yours` : "Nothing yet"}
              line={`Public services get an address under ${i.domain}.`}
            />
          )}
        </Card>
      </Section>

      <Modal
        open={removing}
        onClose={() => {
          setRemoveError(null);
          setRemoving(false);
        }}
        title={`Remove ${i.name}?`}
        line={
          i.hostnames
            ? `${plural(i.hostnames, "hostname")} ${i.hostnames === 1 ? "is" : "are"} published through it${services.length ? `: ${services.map((s) => s.spec.name).join(", ")}` : ""}. The server refuses to remove it until those services are private or deleted.`
            : i.kind === "cloudflare"
              ? "Quark deletes the tunnel and the DNS records it made. Nothing else in the zone is touched."
              : "Quark stops handing out names under it" + (i.connector ? " and stops its connector." : ".")
        }
        locked={busy}
        footer={
          <>
            <Button size="pill" block disabled={busy} onClick={() => setRemoving(false)}>
              Keep it
            </Button>
            {
              <Button
                tone="danger"
                size="pill"
                block
                busy={busy}
                onClick={async () => {
                  setBusy(true);
                  setRemoveError(null);
                  try {
                    await deleteIntegration(i.id);
                    navigate(paths.integrations(), { replace: true });
                  } catch (e) {
                    setRemoveError(e);
                    setBusy(false);
                  }
                }}
              >
                Remove
              </Button>
            }
          </>
        }
      >
        {removeError ? <ErrorLine error={removeError} /> : null}
      </Modal>
    </Page>
  );
}
