// The dashboard's entry. Styles load in cascade order: tokens, base, the kit's parts, then the
// shell. The stored theme is applied before the first render so it never flashes.
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import "./ui/tokens.css";
import "./ui/base.css";
import "./ui/controls.css";
import "./ui/overlay.css";
import "./ui/page.css";
import "./ui/data.css";
import "./shell/shell.css";
import { App } from "./app.tsx";
import { markScrollLane } from "./lib/scrollbars.ts";
import { applyStoredTheme } from "./lib/theme.ts";
import { SessionProvider } from "./session.tsx";
import { ToastProvider } from "./ui/overlay.tsx";

applyStoredTheme();
markScrollLane();

const root = document.getElementById("root");
if (!root) {
  throw new Error("The page has no #root element to render into.");
}

createRoot(root).render(
  <StrictMode>
    <SessionProvider>
      <ToastProvider>
        <App />
      </ToastProvider>
    </SessionProvider>
  </StrictMode>,
);
