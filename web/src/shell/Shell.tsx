// The signed-in frame: a top bar (lockup, the palette trigger, theme and account), the sidebar
// with every destination, and the content pane. On phones the sidebar folds into a menu.
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { listJobs } from "../api/endpoints.ts";
import { useLiveStatus } from "../api/live.ts";
import { useTheme } from "../lib/theme.ts";
import { navigate, paths, type SectionKey } from "../router.ts";
import { useMe, useSession } from "../session.tsx";
import { CommandPalette, type Command } from "../ui/CommandPalette.tsx";
import { Avatar, IconButton, Kbd, Spinner } from "../ui/controls.tsx";
import { Icon, type IconName } from "../ui/icons/Icon.tsx";
import { Menu, MenuOption, MenuRow, MenuSeparator } from "../ui/overlay.tsx";
import { Logo } from "./Brand.tsx";
import { useShortcuts } from "./keys.ts";

export type NavKey = "overview" | "jobs" | "queue" | "account" | "kit" | SectionKey | "volumes" | "controls";

interface NavItem {
  key: NavKey;
  label: string;
  icon: IconName;
  href: string;
  /** A g-chord that goes here: `g` then this key. */
  chord?: string;
}

interface NavGroup {
  title: string;
  items: NavItem[];
}

export function navGroups(admin: boolean): NavGroup[] {
  const groups: NavGroup[] = [
    {
      title: "Workloads",
      items: [
        { key: "overview", label: "Overview", icon: "layout-dashboard", href: paths.overview(), chord: "o" },
        { key: "jobs", label: "Jobs", icon: "list-details", href: paths.jobs(), chord: "j" },
        { key: "queue", label: "Queue", icon: "stack-2", href: paths.queue(), chord: "q" },
        { key: "services", label: "Services", icon: "world", href: paths.section("services"), chord: "s" },
        { key: "pipelines", label: "Pipelines", icon: "git-merge", href: paths.section("pipelines"), chord: "p" },
        { key: "controls", label: "Controls", icon: "adjustments", href: paths.controls() },
      ],
    },
    {
      title: "Resources",
      items: [
        { key: "images", label: "Images", icon: "box", href: paths.section("images"), chord: "i" },
        { key: "secrets", label: "Secrets", icon: "key", href: paths.section("secrets") },
        { key: "volumes", label: "Volumes", icon: "database", href: paths.volumes() },
        { key: "dashboards", label: "Dashboards", icon: "chart-line", href: paths.section("dashboards"), chord: "d" },
        { key: "integrations", label: "Integrations", icon: "plug", href: paths.section("integrations") },
      ],
    },
    {
      title: "Cluster",
      items: [
        { key: "nodes", label: "Nodes", icon: "server", href: paths.section("nodes"), chord: "n" },
        { key: "usage", label: "Usage", icon: "chart-bar", href: paths.section("usage"), chord: "u" },
      ],
    },
  ];
  if (admin) {
    groups.push({
      title: "Admin",
      items: [
        { key: "users", label: "People", icon: "users", href: paths.section("users") },
        { key: "settings", label: "Settings", icon: "settings", href: paths.section("settings") },
        { key: "audit", label: "Audit log", icon: "history", href: paths.section("audit") },
      ],
    });
  }
  return groups;
}

function go(e: React.MouseEvent, href: string) {
  if (e.metaKey || e.ctrlKey || e.shiftKey || e.altKey || e.button !== 0) {
    return;
  }
  e.preventDefault();
  navigate(href);
}

const ROW_H = 32;
const ROW_GAP = 2;

function NavGroupView({ group, active }: { group: NavGroup; active: NavKey }) {
  const idx = group.items.findIndex((i) => i.key === active);
  // The lift glides between rows of one group; arriving from another group it appears in place.
  const prev = useRef(idx);
  const fresh = prev.current < 0;
  useEffect(() => {
    prev.current = idx;
  }, [idx]);
  return (
    <div className="nav-group">
      <h2 className="nav-group-title">{group.title}</h2>
      <div className="nav-rows">
        {idx >= 0 ? <span className={`nav-pill ${fresh ? "is-fresh" : ""}`} style={{ transform: `translateY(${idx * (ROW_H + ROW_GAP)}px)` }} /> : null}
        {group.items.map((item) => (
          <a
            key={item.key}
            href={item.href}
            className={`nav-row ${item.key === active ? "is-active" : ""}`}
            aria-current={item.key === active ? "page" : undefined}
            onClick={(e) => go(e, item.href)}
          >
            <Icon name={item.icon} size={15} />
            <span className="nav-label">{item.label}</span>
          </a>
        ))}
      </div>
    </div>
  );
}

function Sidebar({ groups, active }: { groups: NavGroup[]; active: NavKey }) {
  return (
    <nav className="sidebar pane" aria-label="Dashboard">
      {groups.map((g) => (
        <NavGroupView key={g.title} group={g} active={active} />
      ))}
    </nav>
  );
}

function MobileNav({ groups, active }: { groups: NavGroup[]; active: NavKey }) {
  const trigger = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  return (
    <>
      <IconButton ref={trigger} icon="list" label="Menu" tip={false} className="mobile-only" aria-haspopup="menu" aria-expanded={open} onClick={() => setOpen((o) => !o)} />
      <Menu anchor={trigger} open={open} onClose={() => setOpen(false)} label="Menu" width={240} align="end">
        {groups.map((g, gi) => (
          <div key={g.title}>
            {gi > 0 ? <MenuSeparator /> : null}
            {g.items.map((item) => (
              <MenuOption
                key={item.key}
                icon={item.icon}
                title={item.label}
                selected={item.key === active}
                onSelect={() => {
                  setOpen(false);
                  navigate(item.href);
                }}
              />
            ))}
          </div>
        ))}
      </Menu>
    </>
  );
}

function AccountMenu() {
  const me = useMe();
  const { signOut } = useSession();
  const trigger = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  const name = me.user.display_name || me.user.username;
  return (
    <>
      <button ref={trigger} type="button" className="avatar-btn" aria-label="Account" aria-haspopup="menu" aria-expanded={open} onClick={() => setOpen((o) => !o)}>
        <Avatar name={name} seed={me.user.username} src={me.user.avatar_url} size={28} />
      </button>
      <Menu anchor={trigger} open={open} onClose={() => setOpen(false)} label="Account" align="end" width={240}>
        <div className="account-head">
          <Avatar name={name} seed={me.user.username} src={me.user.avatar_url} size={34} />
          <div className="account-who">
            <span className="account-name">{name}</span>
            <span className="account-sub mono">{me.user.username}</span>
          </div>
        </div>
        <MenuSeparator />
        <MenuRow
          icon="user"
          label="Account"
          onSelect={() => {
            setOpen(false);
            navigate(paths.account());
          }}
        />
        <MenuRow
          icon="logout"
          label="Sign out"
          onSelect={async () => {
            setOpen(false);
            await signOut().catch(() => undefined);
            navigate(paths.signin(), { replace: true });
          }}
        />
      </Menu>
    </>
  );
}

/** Says so when the live stream is down, so a page that stops moving is not mistaken for idle. */
function LiveNote() {
  const status = useLiveStatus();
  const [late, setLate] = useState(false);
  useEffect(() => {
    // A reconnect usually takes a second; only say something if it doesn't.
    if (status === "down" || status === "connecting") {
      const t = window.setTimeout(() => setLate(true), 4000);
      return () => window.clearTimeout(t);
    }
    setLate(false);
  }, [status]);
  if (!late) {
    return null;
  }
  return (
    <span className="live-note" role="status">
      <Spinner size={11} />
      Reconnecting
    </span>
  );
}

const isMac = typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform);

export function Shell({ active, children }: { active: NavKey; children: ReactNode }) {
  const me = useMe();
  const { signOut } = useSession();
  const [theme, toggleTheme] = useTheme();
  const [palette, setPalette] = useState(false);
  const admin = me.user.role === "admin";
  const groups = useMemo(() => navGroups(admin), [admin]);

  const commands = useMemo<Command[]>(() => {
    const out: Command[] = [
      { id: "new-job", group: "Actions", title: "New job", icon: "plus", keywords: "submit run create", shortcut: ["c"], run: () => navigate(paths.newJob()) },
      { id: "theme", group: "Actions", title: theme === "dark" ? "Light mode" : "Dark mode", icon: theme === "dark" ? "sun" : "moon", keywords: "theme appearance", run: toggleTheme },
      { id: "account", group: "Actions", title: "Account", icon: "user", keywords: "password tokens profile", run: () => navigate(paths.account()) },
      { id: "tokens", group: "Actions", title: "API tokens", icon: "key", keywords: "token cli", run: () => navigate(`${paths.account()}#tokens`) },
      {
        id: "signout",
        group: "Actions",
        title: "Sign out",
        icon: "logout",
        keywords: "log out",
        run: () => void signOut().finally(() => navigate(paths.signin(), { replace: true })),
      },
    ];
    for (const g of groups) {
      for (const item of g.items) {
        out.push({ id: `go-${item.key}`, group: "Go to", title: item.label, icon: item.icon, shortcut: item.chord ? ["g", item.chord] : undefined, run: () => navigate(item.href) });
      }
    }
    out.push({ id: "go-docs", group: "Go to", title: "Docs", icon: "book", keywords: "documentation help guide manual", run: () => window.location.assign("/docs") });
    if (import.meta.env.DEV) {
      out.push({ id: "go-kit", group: "Go to", title: "Kit", icon: "sparkles", keywords: "components design", run: () => navigate("/kit") });
    }
    return out;
  }, [groups, theme, toggleTheme, signOut]);

  const searchJobs = useCallback(async (q: string, signal: AbortSignal): Promise<Command[]> => {
    const page = await listJobs({ name: q, limit: 6, all: admin }, { signal });
    return page.items.map((j) => ({
      id: `job-${j.id}`,
      group: "Jobs",
      title: j.spec.name,
      sub: <span className="mono">{j.id}</span>,
      icon: "terminal-2" as IconName,
      run: () => navigate(paths.job(j.id)),
    }));
  }, [admin]);

  const chords = useMemo(() => {
    const map: Record<string, string> = {};
    for (const g of groups) {
      for (const item of g.items) {
        if (item.chord) {
          map[item.chord] = item.href;
        }
      }
    }
    map.a = paths.account();
    return map;
  }, [groups]);

  useShortcuts({
    palette: () => setPalette((p) => !p),
    chords,
    create: () => navigate(paths.newJob()),
  });

  // The page scrolls under the bar; the bar never paints over an open overlay.
  useLayoutEffect(() => {
    document.documentElement.classList.add("has-shell");
    return () => document.documentElement.classList.remove("has-shell");
  }, []);

  return (
    <div className="app">
      <header className="topbar">
        <div className="topbar-left">
          <a className="brand" href={paths.overview()} aria-label="Quark overview" onClick={(e) => go(e, paths.overview())}>
            <Logo height={24} />
          </a>
        </div>
        <div className="topbar-right">
          <LiveNote />
          <button type="button" className="jump" onClick={() => setPalette(true)} aria-label="Search and commands" aria-keyshortcuts={isMac ? "Meta+K" : "Control+K"}>
            <Icon name="search" size={14} />
            <span className="jump-text">Search</span>
            <Kbd>{isMac ? "⌘K" : "Ctrl K"}</Kbd>
          </button>
          {/* The docs are the server's own pages: a full load, never the app's router. */}
          <a className="topbar-link" href="/docs" aria-label="Docs">
            <Icon name="book" size={15} />
            <span className="topbar-link-text">Docs</span>
          </a>
          <MobileNav groups={groups} active={active} />
          <IconButton icon={theme === "dark" ? "sun" : "moon"} label={theme === "dark" ? "Light mode" : "Dark mode"} onClick={toggleTheme} />
          <AccountMenu />
        </div>
      </header>
      <div className="bento">
        <Sidebar groups={groups} active={active} />
        <main className="content pane" id="main">
          {children}
        </main>
      </div>
      <CommandPalette open={palette} onClose={() => setPalette(false)} commands={commands} search={searchJobs} />
    </div>
  );
}
