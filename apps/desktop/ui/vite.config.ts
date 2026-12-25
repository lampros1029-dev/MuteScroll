import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

/**
 * `vite preview` serves the built UI with the same Content-Security-Policy as
 * the app window (`src-tauri/tauri.conf.json`), so a browser check of `dist`
 * shows the CSP violations the native window would have.
 */
function appCsp(): string | null {
  try {
    const config = JSON.parse(
      readFileSync(fileURLToPath(new URL("../src-tauri/tauri.conf.json", import.meta.url)), "utf8"),
    ) as { app?: { security?: { csp?: unknown } } };
    const csp = config.app?.security?.csp;
    if (typeof csp === "string" && csp) {
      return csp;
    }
    if (csp && typeof csp === "object") {
      return Object.entries(csp as Record<string, string | string[]>)
        .map(([key, value]) => `${key} ${Array.isArray(value) ? value.join(" ") : value}`)
        .join("; ");
    }
  } catch {
    // Preview without the Tauri config still works, just without the header.
  }
  return null;
}

const csp = appCsp();
const port = Number(process.env.MSD_UI_PORT) || 5173;

export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: {
    host: "127.0.0.1",
    port,
    strictPort: true,
  },
  preview: {
    host: "127.0.0.1",
    port: Number(process.env.MSD_UI_PREVIEW_PORT) || 4173,
    strictPort: true,
    headers: csp ? { "Content-Security-Policy": csp } : undefined,
  },
  test: {
    exclude: ["e2e/**", "node_modules/**", "dist/**"],
  },
});
