import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./app/App";
import "@astryxdesign/core/reset.css";
import "@astryxdesign/core/astryx.css";
import "./copy-actions.css";

const root = document.getElementById("root");
if (!root) {
  throw new Error("MuteScroll Desktop could not find the app root.");
}

createRoot(root).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
