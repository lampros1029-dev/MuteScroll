# MuteScroll Desktop house rules

- Product name: MuteScroll Desktop. MCP server key: `mutescroll-library`. Display name: MuteScroll Desktop.
- UI uses Astryx first, with the `mutescroll` theme. Tokens only. No raw hex on screens except documented exceptions.
- Main path is starter-friendly: drop transcripts, search, ask. No coding and no agent-config on the main path. Model selection lives later under Advanced.
- Copy and export controls fill `#ff8a5c` with `#1d1b16` text on hover and focus.
- No telemetry. No PowerShell spawned at runtime.
- Hosted MCP tools in `apps/api-mcp` stay frozen. Desktop MCP is a separate server.
- License: PolyForm Noncommercial 1.0.0. Free for non-commercial use. Keep the MuteScroll brand. No Sign in, account import, OAuth, or account sync in v1. File import of TXT, Markdown, SRT, VTT, JSON and DOCX stays.
- CSP exceptions, if Astryx needs inline styles: only `style-src 'unsafe-inline'`, recorded here.
- Documented UI exceptions: transcript segment grid and download-panel stage, tokens-only StyleX.
