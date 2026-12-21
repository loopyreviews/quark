// The pieces around pages: document titles, the centred frame for signed-out pages and the 404,
// the loading frame shown while the session lands, and the screen for a server that can't be reached.
import { useEffect, type ReactNode } from "react";
import { errorMessage } from "../api/client.ts";
import { useTheme } from "../lib/theme.ts";
import { linkClick, paths } from "../router.ts";
import { Button, IconButton } from "../ui/controls.tsx";
import { Icon } from "../ui/icons/Icon.tsx";
import { Bone, RowsSkeleton, StatsSkeleton } from "../ui/page.tsx";
import { Logo } from "./Brand.tsx";
import { navGroups } from "./Shell.tsx";

/** Sets the tab's title to "Page · Quark" while the page is shown. */
export function useTitle(title: string | null | undefined) {
  useEffect(() => {
    document.title = title ? `${title} · Quark` : "Quark";
  }, [title]);
}

/**
 * A centred page on the ground: the lockup, then one card. The docs link and the theme toggle
 * sit in the corner.
 * `art` is for the pages people arrive at: on a wide screen the tile render fills a pane beside
 * the card (`brand/renders`, made by `brand/tools/renders`).
 */
export function Standalone({ children, art = false }: { children: ReactNode; art?: boolean }) {
  const [theme, toggle] = useTheme();
  return (
    <main className={art ? "standalone has-art" : "standalone"}>
      <div className="standalone-main">
        <div className="standalone-corner">
          <a className="topbar-link" href="/docs" aria-label="Docs">
            <Icon name="book" size={15} />
            <span className="topbar-link-text">Docs</span>
          </a>
          <IconButton icon={theme === "dark" ? "sun" : "moon"} label={theme === "dark" ? "Light mode" : "Dark mode"} onClick={toggle} />
        </div>
        <Logo height={32} />
        {children}
      </div>
      {art ? <div className="standalone-art" aria-hidden="true" /> : null}
    </main>
  );
}

export function NotFound({ signedIn }: { signedIn: boolean }) {
  useTitle("Not found");
  const home = signedIn ? paths.overview() : paths.signin();
  return (
    <Standalone>
      <div className="standalone-card">
        <h1 className="standalone-title">Page not found</h1>
        <p className="standalone-line">Nothing lives at this address. It may have moved, or the link may be mistyped.</p>
        <a href={home} className="btn btn-primary btn-block" onClick={(e) => linkClick(e, home)}>
          <span>{signedIn ? "Go to overview" : "Sign in"}</span>
        </a>
      </div>
    </Standalone>
  );
}

/** The server didn't answer the first requests: say so and offer to try again. */
export function ServerDown({ error, onRetry }: { error: unknown; onRetry: () => void }) {
  useTitle("Can't reach Quark");
  return (
    <Standalone>
      <div className="standalone-card">
        <h1 className="standalone-title">Can't reach Quark</h1>
        <p className="standalone-line">{errorMessage(error)} The dashboard needs the server to load anything.</p>
        <Button tone="primary" size="pill" icon="refresh" block onClick={onRetry}>
          Try again
        </Button>
      </div>
    </Standalone>
  );
}

/** The signed-in frame's shape, drawn while the session loads, so nothing jumps when it lands. */
export function LoadingShell() {
  const groups = navGroups(false);
  return (
    <div className="app shell-skeleton" aria-busy="true" aria-label="Loading">
      <header className="topbar">
        <div className="topbar-left">
          <span className="brand">
            <Logo height={24} />
          </span>
        </div>
        <div className="topbar-right">
          <Bone w={180} h={30} round />
          <Bone w={28} h={28} round style={{ marginLeft: 6 }} />
        </div>
      </header>
      <div className="bento">
        <nav className="sidebar pane" aria-hidden="true">
          {groups.map((g) => (
            <div key={g.title} className="nav-group">
              <Bone w={64} h={10} style={{ margin: "3px 10px 7px" }} />
              <div className="nav-rows">
                {g.items.map((i) => (
                  <span key={i.key} className="nav-row">
                    <Bone w={15} h={15} />
                    <Bone w={i.label.length * 6 + 10} h={10} />
                  </span>
                ))}
              </div>
            </div>
          ))}
        </nav>
        <main className="content pane">
          <div className="page">
            <div className="page-header">
              <Bone w={140} h={22} />
            </div>
            <div className="card">
              <StatsSkeleton />
            </div>
            <div className="card">
              <RowsSkeleton rows={5} />
            </div>
          </div>
        </main>
      </div>
    </div>
  );
}
