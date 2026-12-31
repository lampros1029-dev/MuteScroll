# MuteScroll Desktop: operator decisions

Recorded: 19 December 2026
Source plan: `docs/desktop/ULTRAPLAN.md` sections 10 (Phase 0) and 11.2
Operator rule: any decision not named in the 19 December answers uses the plan's recommended default.

Nothing in this file authorizes a purchase, a global install, a merge to `main`, a deploy, a legal-page change, or a certificate order. Those still need their own operator YES in chat.

## Status of Phase 0 gates

| Gate | Status on 19 Dec 2026 |
|---|---|
| D1–D36 recorded | Yes, this file |
| D5 certificate order | Not placed. Free-option research finished 19 Dec 2026: no usable free Authenticode path. Purchase still needs a later YES. See `docs/desktop/signing-options-2026-12.md`. |
| D10 DELETE OAuth scope fix | Approved to implement as its own mini-track. Merge and deploy still need a separate YES. 24 December 2026: YES given; merged to `main` as 35bafaf (PR 11) and deployed to Railway `mutescroll-api` the same evening, after the operator selected a plan. |
| D18 eval corpus export | Approved as recommended. Export itself still needs the plan's D18 YES before transcripts leave the account into `D:\MuteScroll-eval\`. |
| Product code | Not started in this recording step. |

## Label mix-up to keep straight

The operator's 19 December text labelled **D18** described account sync and quota. That text was first recorded under **D8**, because D8 is account import. **D18** in this file is the plan's eval-corpus decision. The 19 December evening override cancelled account import, OAuth, sync, and quota-after-sign-in. See C8.

The operator's **D7** comment was about the starter UI. Hosting stays the recommended D7 answer. The UI constraint is recorded as a D7 amendment.

## Conflicts and overrides

### C1. Account limits versus no account needed (D3 vs D8 amendment)

- Plan D3: MuteScroll Desktop is free for everyone. Section 8.1 says no account is needed.
- Earlier 19 December D8 amendment: the desktop app would extend MuteScroll web, sync transcripts from the signed-in account, and apply account limits.

**19 December evening override (C8):** C1 is closed. The free non-commercial app does not sign in, import from a MuteScroll account, or apply account quota. File import of TXT, Markdown, SRT, VTT, JSON and DOCX stays. Do not invent a website paywall. `/pricing` stays the plan's "Desktop app: Included" row. `/plans` stays informational.

### C2. D20 override: diagnostics stay on the PC

Plan D20: no telemetry; diagnostics zip by email; no Sentry.
Operator override: no Sentry SaaS, no telemetry upload, and no diagnostics-in-the-mail. Build a local Sentry alternative from the best GitHub repos. Diagnostics stay on the PC.

### C3. D26 override: local ask in v1

Plan D26: `ask` tool over MCP is not in v1.
Operator override: ship a local `ask` path in v1 for the user on their PC. Keep hosted MCP tools frozen. In-app ask is required. A desktop MCP ask tool, if added, is local-only. Hosted `apps/api-mcp` tools hash stays unchanged.

### C4. D31 override: global Astryx CLI

Plan D31: per project only.
Operator override: global Astryx CLI is approved.

### C5. D34 override: whole-transcript summaries in v1

Plan D34: no; detect the intent and point to a connected assistant.
Operator override: whole-transcript summaries ARE in v1, produced by the local model or the model the user selected.

### C6. D35 override: one assistant connection covers every chatbot

Plan D35: decide before the Phase 6 freeze; options (a) optional `chatbot` argument, (b) per-chatbot connections, or neither.
Operator override: chatbots are reachable from assistants. Prefer one assistant connection that covers every chatbot created in the app (option (a)-like: one connection, chatbot selectable). Use a separate connect per chatbot only when a client cannot do the one-connection path.

### C7. D7 UI amendment (not a hosting change)

D7 hosting stays the recommended GitHub Releases + Hugging Face + GitHub mirror path.
UI amendment: starter-friendly UI. The main path has no difficult coding and no agent configuration. An Advanced toggle includes model selection.

## Decisions D1–D36

### D1. Local model may answer questions
- **Answer:** Yes, desktop only (recommended).
- **Recorded:** The desktop app's local model may answer from the user's transcripts on this PC, with timestamps. This is a scoped exception to AGENTS.md and Terms §1. AGENTS.md and terms are updated in the legal phase, after counsel (D30).
- **Blocks:** P5 chat ship; P8 legal copy.

### D2. Names and identifiers
- **Answer:** Recommended names.
- **Recorded:** MuteScroll Desktop; route `/desktop`; MCP server key `mutescroll-library`; display name "MuteScroll Desktop"; bridge `mutescroll-desktop-mcp.exe`; scheme `mutescroll-desktop://`; install `%LOCALAPPDATA%\Programs\MuteScrollDesktop`.
- **Blocks:** P1 scaffold.

### D3. Price
- **Answer:** Free for everyone (recommended).
- **Recorded:** Free for everyone. "Included" row on all plans. Revisit after 60–90 days. See conflict C1: the app stays free; account-limit gating after sign-in is a local desktop quota, not a website paywall.
- **Blocks:** P8 pricing.

### D4. Licence for `apps/desktop`
- **Answer:** Source-available, all rights reserved (recommended).
- **Recorded:** Source-available, all rights reserved, in the public monorepo.
- **Blocks:** P1 LICENSE; P9 release.

### D5. Code-signing purchase
- **Answer:** Not decided to buy yet.
- **What D5 is:** D5 is the code-signing certificate purchase. Windows SmartScreen, Smart App Control, and the signed installer need a trusted Authenticode identity. Identity validation takes days to weeks, so the plan put the order in Phase 0. The recommended product is an SSL.com individual validation (IV) certificate with eSigner cloud signing in GitHub Actions (about $129/yr plus eSigner). Certum Standard is the plan's fallback (manual signing on the operator PC). Store-only was the third option.
- **Free option:** Research finished 19 Dec 2026 in `docs/desktop/signing-options-2026-12.md`. No free legitimate Authenticode path covers v1. SignPath Foundation needs an OSI licence. Certum Open Source is revoked for commercial distribution. Azure Artifact Signing is closed to EU individuals. Store signing covers Store MSIX only, and D6 is v1.1. Self-signed builds fail Smart App Control.
- **Recorded:** Recommended SSL.com IV+eSigner ($129/year plus eSigner). Certum Standard from €209 is the fallback. Purchase still needs operator YES. Do not order anything.
- **Blocks:** P9, SAC tests, P10. Phase 0 stop condition "certificate order is placed" stays open.

### D6. Microsoft Store MSIX
- **Answer:** v1.1 (recommended).
- **Recorded:** Store MSIX in v1.1, after checking the individual-account terms. Nothing in v1 is blocked.
- **Blocks:** nothing in v1.

### D7. Hosting
- **Answer:** Recommended hosting.
- **Recorded:** Installer and runtime on GitHub Releases. Models from Hugging Face pinned commits plus the `desktop-models-v1` byte-split mirror. Update feed and manifest on mutescroll.xyz. No R2 custom domain.
- **Amendment (UI, from the operator's D7 comment):** Starter-friendly UI. The main path has no difficult coding and no agent configuration. An Advanced toggle includes model selection. See C7. D19 still sets the two-stage defaults; Advanced may let the user pick a model. D36 keeps Advanced model selection local-models first.
- **Blocks:** P3 manifest, P9.

### D7c. Third mirror via api.mutescroll.xyz presigned R2 redirect
- **Answer:** Recommended default (unmentioned).
- **Recorded:** Only if mirrors fail in beta.
- **Blocks:** none at launch.

### D8. Account import in v1
- **Answer:** Yes, behind `oauth_import` (recommended), plus the operator's account-sync amendment.
- **Recorded:** Account import (REST OAuth loopback client) ships in v1 behind the `oauth_import` flag. File import is the guaranteed path.
- **Amendment (operator text labelled D18 on 19 Dec 2026):** The desktop app is an extension of MuteScroll web. Transcripts sync from the signed-in account. Users may add more transcripts themselves only within account limits. Manually uploaded transcripts may be up to double the account's MuteScroll transcript allowance.
- **Unsigned-in path:** Keep the plan's local file import path. Quota applies once an account is connected. See conflict C1.
- **Blocks:** P8 L8e/L8f; import UI.

### D9. JSON export enrichment
- **Answer:** Yes (recommended).
- **Recorded:** REST export route only adds `job_id`, `created_at`, and `metadata.source_url`. Hosted MCP output stays byte-identical.
- **Blocks:** P8 L8e.

### D10. DELETE OAuth scope fix
- **Answer:** Recommended NOW. Merge and deploy still need a separate YES.
- **What D10 does:** Today `DELETE /v1/transcriptions/:job_id` accepts an OAuth bearer token. Any connector token (ChatGPT, Claude, Cursor) can delete transcripts. The fix makes that DELETE route refuse OAuth bearer tokens with 403 `insufficient_scope`, checked before the job lookup. Cookie sessions and Team API keys keep working. The change is limited to `apps/api-mcp/src/api/transcription-routes.ts` and a new test `apps/api-mcp/test/e2e/delete-scope.test.ts`. `mcp-tools.test.ts` must keep the hosted tools hash unchanged.
- **Operator question:** The operator asked what D10 does. The paragraph above is the recorded explanation.
- **Recorded:** Ship the DELETE OAuth scope fix. Merge/deploy still needs a separate YES.
- **Blocks:** P0. Live 403 check is a Phase 0 stop condition and stays open until merge and deploy are separately approved.

### D11. Names on user surfaces
- **Answer:** Recommended. Operator said starter-friendly recommended.
- **Recorded:** Approve (a) Codex and VS Code in guides; (c) GitHub and Hugging Face as download hosts; (d) model names (Qwen3.5, Gemma 4, EmbeddingGemma-2, bge) in the AI label, Components, Settings and notices. (b) Windsurf, Antigravity CLI, LM Studio, Zed, Cline, Continue, Jan appear in the app's "More assistants" only, not on the website. Never the Grok mark. Starter UI stays the main path (D7 amendment).
- **25 December 2026:** The operator said yes to adding the small reranker ("Yes add"). `multilingual-reranker-small` joins the model names in (d). It is a fourth download of 164 MB (Apache-2.0; the model it is made from is MIT), last in the queue; search and answers work without it. See `eval-results-2026-12-25.md`.
- **Blocks:** P7 copy, P8 pages, copy twin test.

### D12. Online (browser-only) assistants
- **Answer:** Recommended knowledge packs.
- **Recorded:** v1 knowledge packs plus Copy cited passages. Relay decided for v1.1. A relay can never be a second ChatGPT plugin or any change to the frozen hosted tools.
- **Blocks:** none for the v1 pack path.

### D13. New libraries shared with assistants by default
- **Answer:** Recommended on + consent.
- **Recorded:** On per library, with a first-connect consent dialog listing the libraries.
- **Blocks:** P6, P7.

### D14. Windows 10 22H2 label
- **Answer:** Recommended Windows 10 label.
- **Recorded:** "Works on Windows 10 22H2; Windows 11 recommended" (tested on VM1).
- **Blocks:** P8 requirements copy.

### D15. Installs on this PC
- **Answer:** Recommended yes at their phase.
- **Recorded:** Yes at their phase: Rust update, VS 2026 Build Tools, VirtualBox + ISOs in Phase 1. Vulkan SDK only in CI. Intel SDE only in CI. Global/system installs still happen only when the phase needs them. Approval is recorded as recommended yes; each install still runs at the phase that needs it.
- **Blocks:** P1.

### D16. GitHub Actions environment with signing secrets
- **Answer:** Recommended GitHub environment later.
- **Recorded:** Yes, `desktop-release` with the operator as required reviewer; the operator enters the secrets. This is a Phase 9 item.
- **24 December 2026:** The operator said yes to creating both key pairs (Tauri updater, component manifest) on this PC. Private halves only in gitignored `.secrets`; public halves in the app. The GitHub environment and its secrets are still open.
- **Blocks:** P9.

### D17. Standing approval to commit and push `desktop/*`
- **Answer:** Recommended yes for `desktop/*` commits and pushes, never `main`.
- **Recorded:** Standing approval to commit and push `desktop/*` and lane branches during implementation. Never `main`. Each PR to `main` needs its own yes. This recording step leaves files uncommitted.
- **Blocks:** P1 onward.

### D18. Eval corpus and gold set
- **Answer:** Recommended eval corpus export.
- **Recorded:** Operator account transcripts plus new ones at ≤ 30 speech requests a day (captioned first) in `D:\MuteScroll-eval\` (optional private repo). Claude drafts and judges questions (excerpts go to Anthropic). Operator reviews Greek, 30% of English, and a stratified sample of ≈ 300 judgments (≈ 12–16 h in Phase 2). Do not confuse this with the operator's 19 December D18 text, which maps to D8.
- **24 December 2026:** Instead of an account export, the operator gave a local folder of transcripts. It is the private English set in `D:\MuteScroll-eval\social-en` (see `eval-results-2026-12-24.md`). Greek and timestamped talks are still missing.
- **Blocks:** P2 gold set: Greek, timestamps, and the operator's review of a sample of the judgments.

### D19. Two-stage models and defaults
- **Answer:** Recommended two-stage models.
- **Recorded:** Starter Qwen3.5-2B for all; T2 Gemma-4-E2B; T3 Qwen3.5-4B (Gemma-4-E4B opt-in, default only if the bake-off rule says so). UI Advanced may still let the user pick a model (D7 amendment). D36 keeps that picker local-models first.
- **Blocks:** P3 manifest, P5.

### D20. Telemetry
- **Answer:** OVERRIDE.
- **Recorded:** No Sentry SaaS, no telemetry upload, and no diagnostics-in-the-mail. Build a local Sentry alternative from the best GitHub repos. Diagnostics stay on the PC. See C2.
- **Chosen stack (19 Dec 2026):** `tracing` + `tracing-appender`, `tauri-plugin-log`, the plan panic hook, and optional local minidumps. Help opens the diagnostics folder. Nothing uploads and nothing opens mail. Write-up: `docs/desktop/local-diagnostics-choice.md`.
- **Blocks:** P3 diagnostics.

### D21. Update checks
- **Answer:** Recommended update checks on.
- **Recorded:** On, version-only User-Agent, disclosed.
- **Blocks:** P9.

### D22. Connections log content
- **Answer:** Recommended query length only.
- **Recorded:** Length only; query text behind an opt-in switch.
- **Blocks:** P6.

### D23. ARM64 and CUDA pack
- **Answer:** v1.1 (recommended).
- **Recorded:** ARM64 and CUDA pack in v1.1. In v1 the x64 build runs under emulation with chat forced to CPU.
- **Blocks:** none in v1.

### D24. Greek copy review
- **Answer:** Operator reviews Greek.
- **Recorded:** The operator reviews every Greek string before Phase 10.
- **Blocks:** P10.

### D25. Chatbot profile scope
- **Answer:** Recommended chatbot profile.
- **Recorded:** Name, description, voice preset, instructions ≤ 600 chars, language, length, strict/balanced, starter questions.
- **Blocks:** P5, P7.

### D26. `ask` tool over MCP
- **Answer:** OVERRIDE.
- **Recorded:** Ship a local `ask` path in v1 for the user on their PC. In-app ask is required. Desktop MCP may add a local ask tool only; that tool stays local to the PC. Hosted `apps/api-mcp` tools hash unchanged. See C3.
- **Blocks:** P5 in-app chat; P6 only if a local desktop MCP ask tool is added. Hosted tools freeze is unchanged.

### D27. Retrieval v1 scope
- **Answer:** Recommended retrieval scope.
- **Recorded:** As in plan section 3.17. Greeklish, cross-language translation, and HyDE are v1.1, measured in the harness.
- **Blocks:** P4.

### D28. Homepage placement
- **Answer:** Recommended homepage section at launch.
- **Recorded:** Short section after `#connect` at launch, behind `DESKTOP_PUBLIC`.
- **Blocks:** P8 L8d.

### D29. Auto-update rollout
- **Answer:** Recommended rollout.
- **Recorded:** 10% → 50% → 100%, ≥ 72 h per step.
- **Blocks:** P11.

### D30. Counsel review
- **Answer:** Counsel yes before beta.
- **Recorded:** Yes: EULA, AI label wording and privacy diff before the Phase 10 beta (testers accept the EULA); terms before publication. D20 and D26 overrides change the privacy and AI-label text that counsel reviews. D34 summaries also change the in-app answer wording counsel sees.
- **Blocks:** P10 beta; P11 legal publication.

### D31. Astryx install scope
- **Answer:** OVERRIDE.
- **Recorded:** Global Astryx CLI is approved. See C4.
- **Blocks:** P1.

### D32. Sample library and public eval fixtures
- **Answer:** Recommended sample library.
- **Recorded:** Two short MuteScroll-owned recordings (EN, EL, ≈ 3 min) for the sample; 12 operator-authored transcripts for the public eval set.
- **Blocks:** P2 L2f, P7 onboarding.

### D33. VirtualBox with Memory Integrity (VBS) on
- **Answer:** Accept slower VMs (recommended).
- **Recorded:** Accept slower VMs; no security-setting change.
- **Blocks:** P1 L1f.

### D34. Whole-transcript summaries
- **Answer:** OVERRIDE.
- **Recorded:** Whole-transcript summaries ARE in v1, produced by the local model or the model the user selected. See C5.
- **Blocks:** P5 prompt and eval; P7 chat copy.

### D35. Chatbots reachable from assistants
- **Answer:** OVERRIDE.
- **Recorded:** Chatbots are reachable from assistants. Prefer one assistant connection that covers every chatbot created in the app (option (a)-like: one connection, chatbot selectable). A separate connect per chatbot is used only when a client cannot do that. See C6.
- **Blocks:** P6 tools hash, per-client matrix. Decide is now recorded; Phase 6 freeze uses this answer.

### D36. Own API key or remote endpoint
- **Answer:** Recommended off unless later approved.
- **Recorded:** Off by default. If later approved, opt-in only, with the disclosure dialog and privacy-page text. Advanced model selection is local models first.
- **Blocks:** P5, P8 privacy copy.

### D37. Languages (30 December 2026)
- **Answer:** "also add Spanish, German and French and Portuguese".
- **Recorded:** The app speaks six languages: English, Greek, Spanish, German, French and Portuguese (interface, help, installer, license note, search, answers, checks, samples). Portuguese is in Brazilian spelling, with the word a reader in Portugal also uses where there is a choice. Transcripts in other languages can be added, but search and answers in them are not tested. An answer comes in the language of the question. A few keywords that do not tell their language ("tirada larga de 32 kilómetros") are answered in the language of the talk they match, else in the language of the app.
- **Blocks:** a native reader for each of the four new languages before launch, next to the Greek review (D24).

## What this recording does not do

- No product code.
- No certificate order.
- No DELETE-fix merge or deploy.
- No commit. D17 covers `desktop/*` branches only, and this step prefers uncommitted docs.
