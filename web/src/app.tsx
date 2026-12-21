// Routes to pages. Decides, from the session, whether a URL is shown, sent to setup (while the
// server has no admin), or sent to sign in (and back afterwards). Every page renders inside an
// error boundary keyed by its URL, so one page failing never blanks the shell.
import { lazy, Suspense, useEffect, type ReactNode } from "react";
import { navigate, parseRoute, paths, safeNext, useLocation, type Route } from "./router.ts";
import { useSession } from "./session.tsx";
import { LoadingShell, NotFound, ServerDown } from "./shell/frame.tsx";
import { Shell, type NavKey } from "./shell/Shell.tsx";
import { ErrorBoundary } from "./ui/ErrorBoundary.tsx";
import { Account } from "./pages/Account.tsx";
import { AcceptInvite, ConfirmEmail, Device, ForgotPassword, SignIn, Setup } from "./pages/auth.tsx";
import { JobPage } from "./pages/Job.tsx";
import { Jobs } from "./pages/Jobs.tsx";
import { NewJob } from "./pages/NewJob.tsx";
import { Overview } from "./pages/Overview.tsx";
import { Queue } from "./pages/Queue.tsx";
import { resourceKey, resourcePage } from "./pages/resources.tsx";
import { NodePage } from "./pages/nodes/NodePage.tsx";
import { Nodes } from "./pages/nodes/Nodes.tsx";
import { Usage } from "./pages/usage/Usage.tsx";
import { People } from "./pages/admin/People.tsx";
import { Person } from "./pages/admin/Person.tsx";
import { AdminSettings } from "./pages/admin/AdminSettings.tsx";
import { Audit } from "./pages/admin/Audit.tsx";
import { Dashboards } from "./pages/dashboards/Dashboards.tsx";
import { DashboardPage } from "./pages/dashboards/DashboardPage.tsx";
import { DashboardEditor } from "./pages/dashboards/DashboardEditor.tsx";
import { Explore } from "./pages/dashboards/Explore.tsx";

// The kit is a development page: in a production build this branch is dead code and the module is
// never bundled.
const Kit = import.meta.env.DEV ? lazy(() => import("./kit/Kit.tsx")) : null;

const PUBLIC = new Set<Route["name"]>(["signin", "setup", "invite", "reset", "forgot", "confirm-email"]);

function activeKey(r: Route): NavKey {
  const resource = resourceKey(r);
  if (resource) {
    return resource;
  }
  switch (r.name) {
    case "jobs":
    case "job":
    case "job-new":
      return "jobs";
    case "queue":
      return "queue";
    case "account":
      return "account";
    case "kit":
      return "kit";
    case "nodes":
    case "node":
      return "nodes";
    case "usage":
      return "usage";
    case "dashboards":
    case "dashboard":
    case "dashboard-new":
    case "dashboard-edit":
    case "explore":
      return "dashboards";
    case "people":
    case "person":
      return "users";
    case "admin-settings":
      return "settings";
    case "audit":
      return "audit";
    default:
      return "overview";
  }
}

function Redirect({ to }: { to: string }) {
  useEffect(() => navigate(to, { replace: true }), [to]);
  return null;
}

function page(r: Route): ReactNode {
  const resource = resourcePage(r);
  if (resource) {
    return resource;
  }
  switch (r.name) {
    case "overview":
      return <Overview />;
    case "jobs":
      return <Jobs />;
    case "job-new":
      return <NewJob />;
    case "job":
      return <JobPage key={r.id} id={r.id} />;
    case "queue":
      return <Queue />;
    case "account":
      return <Account />;
    case "nodes":
      return <Nodes />;
    case "node":
      return <NodePage key={r.id} name={r.id} />;
    case "usage":
      return <Usage />;
    case "people":
      return <People />;
    case "person":
      return <Person key={r.username} username={r.username} />;
    case "admin-settings":
      return <AdminSettings />;
    case "audit":
      return <Audit />;
    case "dashboards":
      return <Dashboards />;
    case "dashboard":
      return <DashboardPage key={r.id} id={r.id} />;
    case "dashboard-new":
      return <DashboardEditor />;
    case "dashboard-edit":
      return <DashboardEditor key={r.id} id={r.id} />;
    case "explore":
      return <Explore />;
    case "kit":
      return Kit ? (
        <Suspense fallback={null}>
          <Kit />
        </Suspense>
      ) : null;
    default:
      return null;
  }
}

export function App() {
  const { state, retry } = useSession();
  const location = useLocation();
  const pathname = location.split("?")[0];
  const route = parseRoute(pathname);

  if (state.status === "loading") {
    return PUBLIC.has(route.name) ? null : <LoadingShell />;
  }
  if (state.status === "down") {
    return <ServerDown error={state.error} onRetry={retry} />;
  }

  const { info, me } = state;
  if (info.setup_required) {
    return route.name === "setup" ? <Setup /> : <Redirect to={paths.setup()} />;
  }
  if (route.name === "setup") {
    return <Redirect to={me ? paths.overview() : paths.signin()} />;
  }
  if (route.name === "invite" || route.name === "reset") {
    return <AcceptInvite token={route.token} />;
  }
  if (route.name === "confirm-email") {
    return <ConfirmEmail token={route.token} signedIn={!!me} />;
  }
  if (route.name === "forgot") {
    return me ? <Redirect to={paths.account()} /> : <ForgotPassword />;
  }
  if (!me) {
    if (route.name === "signin") {
      return <SignIn />;
    }
    if (route.name === "notfound") {
      return <NotFound signedIn={false} />;
    }
    return <Redirect to={paths.signin(location)} />;
  }
  if (route.name === "signin") {
    return <Redirect to={safeNext(new URLSearchParams(location.split("?")[1] ?? "").get("next")) ?? paths.overview()} />;
  }
  if (route.name === "device") {
    return <Device />;
  }
  if (route.name === "notfound" || (route.name === "kit" && !Kit)) {
    return <NotFound signedIn />;
  }
  return (
    <Shell active={activeKey(route)}>
      <ErrorBoundary resetKey={pathname}>{page(route)}</ErrorBoundary>
    </Shell>
  );
}
