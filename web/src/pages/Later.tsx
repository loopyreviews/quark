// Destinations the navigation already offers but this build of the dashboard does not draw yet.
// Each has its real URL, so links made now keep working once the page lands; until then it says
// plainly what is missing and where the same thing is available.
import type { LaterSection } from "../router.ts";
import { useTitle } from "../shell/frame.tsx";
import type { IconName } from "../ui/icons/Icon.tsx";
import { Card, EmptyState, Page, PageHeader } from "../ui/page.tsx";

const SECTIONS: Record<LaterSection, { title: string; icon: IconName; route: string }> = {
  services: { title: "Services", icon: "world", route: "/services" },
  pipelines: { title: "Pipelines", icon: "git-merge", route: "/pipelines" },
  images: { title: "Images", icon: "box", route: "/images" },
  secrets: { title: "Secrets", icon: "key", route: "/secrets" },
  dashboards: { title: "Dashboards", icon: "chart-line", route: "/dashboards" },
  integrations: { title: "Integrations", icon: "plug", route: "/integrations" },
  nodes: { title: "Nodes", icon: "server", route: "/nodes" },
  usage: { title: "Usage", icon: "chart-bar", route: "/usage" },
  users: { title: "Users", icon: "users", route: "/users" },
  settings: { title: "Settings", icon: "settings", route: "/settings" },
  audit: { title: "Audit log", icon: "history", route: "/audit" },
};

export function Later({ section, param }: { section: LaterSection; param?: string }) {
  const s = SECTIONS[section];
  useTitle(param ? `${param} · ${s.title}` : s.title);
  return (
    <Page>
      <PageHeader title={param ? param : s.title} />
      <Card>
        <EmptyState
          icon={s.icon}
          title={`${s.title} isn't in this dashboard yet`}
          line={
            <>
              This page is still being built. The API already serves it at <span className="mono">GET /api/v1{s.route}</span>.
            </>
          }
        />
      </Card>
    </Page>
  );
}
