// Catches a page that throws while rendering, so one broken page never blanks the whole shell.
// The fallback says what happened and offers the ways forward: try the page again, or go home.
import { Component, type ErrorInfo, type ReactNode } from "react";
import { paths } from "../router.ts";
import { Button } from "./controls.tsx";
import { EmptyState } from "./page.tsx";

interface Props {
  children: ReactNode;
  /** Changing this (the URL, usually) clears a caught error, so moving away from a broken page works. */
  resetKey?: string;
}

interface State {
  error: Error | null;
}

export class ErrorBoundary extends Component<Props, State> {
  state: State = { error: null };

  static getDerivedStateFromError(error: Error): State {
    return { error };
  }

  componentDidUpdate(prev: Props) {
    if (prev.resetKey !== this.props.resetKey && this.state.error) {
      this.setState({ error: null });
    }
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    // Keep the stack in the console for whoever reports it; the page shows a sentence instead.
    console.error("A page failed to render.", error, info.componentStack);
  }

  render() {
    if (!this.state.error) {
      return this.props.children;
    }
    return (
      <div className="card">
        <EmptyState
          icon="alert-triangle"
          title="This page hit a problem"
          line="Something on this page failed to draw. Trying again usually fixes it; if it keeps happening, reload the dashboard."
          action={
            <>
              <Button tone="primary" icon="refresh" onClick={() => this.setState({ error: null })}>
                Try again
              </Button>
              <Button
                icon="layout-dashboard"
                onClick={() => {
                  this.setState({ error: null });
                  window.location.assign(paths.overview());
                }}
              >
                Overview
              </Button>
            </>
          }
        />
      </div>
    );
  }
}
