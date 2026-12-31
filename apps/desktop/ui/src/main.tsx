import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./app/App";
import { ensureLanguageStored } from "./app/theme";
import "@astryxdesign/core/reset.css";
import "@astryxdesign/core/astryx.css";
import "./themes/mutescroll/mutescroll.app.css";
import "./themes/mutescroll/astryx-layer-slide-rules.css";
import "./themes/mutescroll/astryx-highlight.css";
import "./copy-actions.css";

const root = document.getElementById("root");
if (!root) {
  throw new Error("MuteScroll Desktop could not find the app root.");
}

// Before the first render: whatever reads the language while the app starts (the sample library's
// name too) gets the Windows language, not the English default.
ensureLanguageStored();

createRoot(root).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
