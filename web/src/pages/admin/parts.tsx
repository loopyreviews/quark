// Pieces the admin pages share: the guard that keeps members out, role badges and role choices,
// and loading every user across pages.
import type { ReactNode } from "react";
import { listUsers } from "../../api/endpoints.ts";
import type { Role, User } from "../../api/types.ts";
import { paths } from "../../router.ts";
import { useMe } from "../../session.tsx";
import { useTitle } from "../../shell/frame.tsx";
import { Badge, Button } from "../../ui/controls.tsx";
import { navigate } from "../../router.ts";
import type { PickerOption } from "../../ui/fields.tsx";
import { EmptyState, Page, PageHeader, Card } from "../../ui/page.tsx";

/** Admin pages render their content only for admins; anyone else who types the URL is told so. */
export function AdminOnly({ title, children }: { title: string; children: ReactNode }) {
  const me = useMe();
  useTitle(title);
  if (me.user.role === "admin") {
    return <>{children}</>;
  }
  return (
    <Page>
      <PageHeader title={title} />
      <Card>
        <EmptyState
          icon="lock"
          title="Admins only"
          line="Ask an admin if you need something changed here."
          action={
            <Button tone="secondary" onClick={() => navigate(paths.overview())}>
              Overview
            </Button>
          }
        />
      </Card>
    </Page>
  );
}

export function RoleBadge({ role }: { role: Role }) {
  return (
    <Badge tone={role === "admin" ? "red" : role === "viewer" ? "grey" : "blue"} icon={role === "admin" ? "shield" : "user"}>
      {role}
    </Badge>
  );
}

export function DisabledBadge() {
  return (
    <Badge tone="grey" icon="user-off">
      disabled
    </Badge>
  );
}

export const ROLE_OPTIONS: PickerOption<Role>[] = [
  { value: "admin", title: "Admin", desc: "Everything, including people and settings", icon: "shield", iconColor: "var(--red)" },
  { value: "member", title: "Member", desc: "Runs jobs and services within limits", icon: "user", iconColor: "var(--blue)" },
  { value: "viewer", title: "Viewer", desc: "Sees work, changes nothing", icon: "eye" },
];

export const ROLE_NAME: Record<Role, string> = { admin: "Admin", member: "Member", viewer: "Viewer" };

/** Every user, following the cursor. */
export async function allUsers(signal: AbortSignal): Promise<User[]> {
  const out: User[] = [];
  let cursor: string | undefined;
  for (let i = 0; i < 50; i++) {
    const page = await listUsers({ limit: 200, cursor }, { signal });
    out.push(...page.items);
    cursor = page.next_cursor ?? undefined;
    if (!cursor) {
      break;
    }
  }
  return out;
}
