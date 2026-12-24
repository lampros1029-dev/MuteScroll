# MuteScroll Desktop house rules

- Product name: MuteScroll Desktop. MCP server key: `mutescroll-library`. Display name: MuteScroll Desktop.
- UI uses Astryx first, with the `mutescroll` theme. Tokens only. No raw hex on screens except documented exceptions.
- Main path is starter-friendly: drop transcripts, search, ask. No coding and no agent-config on the main path. Model selection lives later under Advanced.
- Copy and export controls fill `#ff8a5c` with `#1d1b16` text on hover and focus.
- No telemetry. No PowerShell spawned at runtime.
- Hosted MCP tools in `apps/api-mcp` stay frozen. Desktop MCP is a separate server.
- License: PolyForm Noncommercial 1.0.0. Free for non-commercial use. Keep the MuteScroll brand. No Sign in, account import, OAuth, or account sync in v1. File import of TXT, Markdown, SRT, VTT, JSON and DOCX stays.
- CSP (`src-tauri/tauri.conf.json`): never `'unsafe-inline'` or `'unsafe-eval'`. `style-src` is `'self'` plus the sha256 hashes of the exact `<style>` texts Astryx 0.7.29 injects at runtime, and nothing else:
  - `'sha256-Vl/kHOsgXXVOoitwAJzC/UrsYDjtwG+Tw8C3Z9det8U='`: CodeBlock's `ensureHighlightStyles()` (`<style data-astryx-highlight-styles>`). A static copy also ships in `ui/src/themes/mutescroll/astryx-highlight.css`.
  - `'sha256-S3X78TfYa2X+eJlpah8LnW4Dq9tZQGGwE5PSRFXzGGo='`: the chat list's scroll-anchoring rule (`privateAttributes/scrollAnchoring.stylex.js`, used by `ChatMessageList` while it follows a streaming answer).
  - The anchored-layer slide rules need no hash: they ship as `ui/src/themes/mutescroll/astryx-layer-slide-rules.css`, and `ui/index.html` carries `<meta id="astryx-layer-slide-rules">`, so Astryx skips its own `<style>`. Keep both, or add that style's hash back.
  - Re-check every hash on any Astryx upgrade: in Node, import the module from `ui/node_modules/@astryxdesign/core/dist`, take the exact `textContent` it assigns (`ensureHighlightStyles()` writes `@layer reset, astryx-base, astryx-theme;\n@layer astryx-base {\n…\n}`; `slideRulesCss()`; the scroll-anchoring literal), and hash it with `crypto.createHash("sha256").update(text, "utf8").digest("base64")`. Then update `tauri.conf.json` and the `webview_lockdown_is_tight` test in `src-tauri/src/setup.rs`. A stale hash shows as a CSP console error in the app.
- Documented UI exceptions: transcript segment grid and download-panel stage, tokens-only StyleX.
