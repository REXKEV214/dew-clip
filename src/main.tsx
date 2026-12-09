import React from "react";
import { MotionConfig } from "framer-motion";
import ReactDOM from "react-dom/client";
import "./index.css";
import App from "./App";
import ErrorBoundary from "./shared/components/ErrorBoundary";
import { installBrowserAcceleratorBlocker } from "./shared/lib/blockBrowserAccelerators";
import { applyAccent, mirroredAccent } from "./shared/lib/accent";
import { applyEffectiveTheme, mirroredAppearance, resolveInitialTheme } from "./shared/lib/appearance";

// Suppress WebView browser accelerators (reload, find…).
installBrowserAcceleratorBlocker();

// Last chosen 主题色, so the window does not flash blue before settings load.
applyAccent(mirroredAccent());
applyEffectiveTheme(resolveInitialTheme(mirroredAppearance()));

const renderApp = () => ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <ErrorBoundary>
      <MotionConfig reducedMotion="user">
        <React.Suspense fallback={null}><App /></React.Suspense>
      </MotionConfig>
    </ErrorBoundary>
  </React.StrictMode>
);

if (import.meta.env.DEV && "__DEWCLIP_HISTORY_DIAGNOSTICS__" in window) {
  void import("./features/clipboard/historyDiagnostics").then(({ startHistoryDiagnostics }) => {
    void startHistoryDiagnostics().catch(console.error);
  }).catch(console.error).finally(renderApp);
} else {
  renderApp();
}
