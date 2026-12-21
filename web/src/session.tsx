// Who is signed in, and what the server is. Loaded once at start: `GET /info` (public: the name,
// the version, whether first-run setup is still open) and `GET /auth/me` (401 means nobody is
// signed in). `/info` tells a signed-in caller more (the registry's hosts, the gateway's address,
// the domains they may publish on), so it is read again once somebody signs in. A 401 from any
// later request ends the session: the client fires SESSION_ENDED and the app sends the person to
// sign in, back to where they were afterwards.
import { createContext, useCallback, useContext, useEffect, useRef, useState, type ReactNode } from "react";
import { ApiError, SESSION_ENDED } from "./api/client.ts";
import { getInfo, getMe, logout } from "./api/endpoints.ts";
import { live, useLive } from "./api/live.ts";
import type { Me, ServerInfo } from "./api/types.ts";

export type SessionState =
  | { status: "loading" }
  /** The server could not be reached or answered with an error; `retry` tries again. */
  | { status: "down"; error: unknown }
  | { status: "ready"; info: ServerInfo; me: Me | null };

interface SessionApi {
  state: SessionState;
  /** Set after signing in, setting up or accepting an invite: each answers with `Me`. */
  signedIn: (me: Me) => void;
  signOut: () => Promise<void>;
  refresh: () => Promise<void>;
  retry: () => void;
}

const SessionContext = createContext<SessionApi | null>(null);

export function useSession(): SessionApi {
  const s = useContext(SessionContext);
  if (!s) {
    throw new Error("useSession is used outside SessionProvider.");
  }
  return s;
}

/** The signed-in person. Only for pages the app renders after sign-in. */
export function useMe(): Me {
  const { state } = useSession();
  if (state.status !== "ready" || !state.me) {
    throw new Error("useMe is used on a page that renders before sign-in.");
  }
  return state.me;
}

export function useInfo(): ServerInfo {
  const { state } = useSession();
  if (state.status !== "ready") {
    throw new Error("useInfo is used before the server answered.");
  }
  return state.info;
}

async function loadMe(signal?: AbortSignal): Promise<Me | null> {
  try {
    return await getMe({ signal });
  } catch (e) {
    // Nobody is signed in: either no session, or no account can exist yet because first-run
    // setup is still open (`GET /info` says which, and the app sends the visitor to setup).
    if (e instanceof ApiError && (e.status === 401 || e.code === "setup_required")) {
      return null;
    }
    throw e;
  }
}

export function SessionProvider({ children }: { children: ReactNode }) {
  const [state, setState] = useState<SessionState>({ status: "loading" });
  const [attempt, setAttempt] = useState(0);
  /** Whose question the `info` in state answers: a user's id, or undefined for nobody's. */
  const askedAs = useRef<string | undefined>(undefined);

  useEffect(() => {
    const ctl = new AbortController();
    Promise.all([getInfo({ signal: ctl.signal }), loadMe(ctl.signal)]).then(
      ([info, me]) => {
        askedAs.current = me?.user.id;
        setState({ status: "ready", info, me });
      },
      (error) => {
        if (!ctl.signal.aborted) {
          setState({ status: "down", error });
        }
      },
    );
    return () => ctl.abort();
  }, [attempt]);

  useEffect(() => {
    const ended = () => setState((s) => (s.status === "ready" ? { ...s, me: null } : s));
    window.addEventListener(SESSION_ENDED, ended);
    return () => window.removeEventListener(SESSION_ENDED, ended);
  }, []);

  const me = state.status === "ready" ? state.me : null;

  // What the server says about itself depends on who asks; ask again as the person who signed in.
  // The first answer stays if this one fails: it is still true, only shorter.
  const user = me?.user.id;
  useEffect(() => {
    if (!user || askedAs.current === user) {
      return;
    }
    const ctl = new AbortController();
    getInfo({ signal: ctl.signal }).then(
      (info) => {
        askedAs.current = user;
        setState((s) => (s.status === "ready" ? { ...s, info } : s));
      },
      () => undefined,
    );
    return () => ctl.abort();
  }, [user]);

  // The live stream needs a session; it opens with the first page that listens and closes when
  // the session ends.
  useEffect(() => {
    if (!me) {
      live.close();
    }
  }, [me]);

  const refresh = useCallback(async () => {
    const next = await loadMe().catch(() => undefined);
    if (next !== undefined) {
      setState((s) => (s.status === "ready" ? { ...s, me: next } : s));
    }
  }, []);

  // The person's own record and usage change underneath them (an admin edits their limits, their
  // jobs use units); `Me` carries both.
  useLive(me ? { topics: ["user"], id: me.user.id } : null, () => void refresh(), 400);
  useLive(me ? { topics: ["usage"], owner: me.user.username } : null, () => void refresh(), 1500);

  const api: SessionApi = {
    state,
    signedIn: (next) => setState((s) => (s.status === "ready" ? { ...s, me: next, info: { ...s.info, setup_required: false } } : s)),
    signOut: async () => {
      try {
        await logout();
      } finally {
        setState((s) => (s.status === "ready" ? { ...s, me: null } : s));
      }
    },
    refresh,
    retry: () => {
      setState({ status: "loading" });
      setAttempt((a) => a + 1);
    },
  };
  return <SessionContext.Provider value={api}>{children}</SessionContext.Provider>;
}
