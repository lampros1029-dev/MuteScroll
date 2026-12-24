# DRAFT for counsel: "MuteScroll Desktop" section of /privacy

Status: draft, 23 December 2026. Not published. Publication on https://mutescroll.xyz/privacy needs counsel review (D30) and the operator's YES, then a bump of `LEGAL_UPDATED` in `apps/web/src/lib/legal.ts`. The live `/privacy` page is unchanged.

Reflects the 19 December 2026 overrides in `docs/desktop/decisions.md`: free non-commercial licence; no sign-in, no account import, no OAuth and no sync in v1 (C8, replaces plan 8.4's account-import paragraph); no telemetry; diagnostics stay on the PC and are never mailed (D20); local answers and whole-transcript summaries (D1, D26, D34); update checks on, version only (D21); connections log keeps query length only (D22); no own API key or remote endpoint unless later approved (D36).

Placement: a new section after "What we process", with its own heading and anchor `#desktop`. The rest of the page keeps describing the website and the API.

---

## MuteScroll Desktop

MuteScroll Desktop is a free Windows app. It works on your PC. It does not have a MuteScroll account, it does not sign in, and it does not send your transcripts, questions or answers to MuteScroll.

### What stays on your PC

| Data | Where it is kept | How long |
|---|---|---|
| Transcript files you import, and the library built from them (text, timestamps, search index) | `%LOCALAPPDATA%\MuteScrollDesktop` on your PC | Until you delete them in the app or uninstall and choose to delete your libraries |
| Questions you ask, answers and summaries the app writes, chatbots you create | The same folder | Until you clear them in the app |
| Settings, the list of connected assistants, and the connections log (time, tool name, and the length of the question an assistant sent; not its text unless you switch that on) | The same folder | Until you delete them |
| Downloaded models and the answer engine | The same folder, or the drive you chose for models | Until you remove them or uninstall |
| Logs and crash reports | `logs` inside the same folder | 7 days or 50 MB, whichever comes first |
| A random install number used only to stagger updates | The same folder | It is never sent |

The answer model runs on your PC. Answers and summaries are made on your PC. Nothing is used to train a model.

### What leaves your PC, and only when

- **First-run downloads.** The installer is downloaded from GitHub. The app then downloads its answer engine from GitHub and its models from Hugging Face. Those sites see your IP address and the file requested, as for every download. They are not processors for MuteScroll; they act under their own terms. MuteScroll receives nothing from these downloads.
- **Update check.** When it starts and once a day, the app asks `mutescroll.xyz` whether a new version exists. The request carries the app version in its User-Agent and nothing else: no install number, no account, no library data. Our hosting provider sees the IP address, as for every web request. You can turn the update check off in Settings.
- **Assistants you connect.** If you connect an assistant (for example Claude, Claude Code, Cursor, Codex or VS Code), the assistant asks the app for passages, and the app gives it the excerpts it asked for from the libraries you shared with it. The assistant and its provider then handle those excerpts under their own terms and privacy notice. The connection is local to your Windows user; the app does not open it to the network. You can disconnect an assistant at any time.
- **Knowledge packs and copies.** When you export a knowledge pack or copy passages, the app writes files or puts text on your clipboard. Where you upload or paste them is your choice, under that service's terms.
- **Links to the website.** Links from the app to `mutescroll.xyz/try` and `mutescroll.xyz/plans` carry `utm_source=desktop&utm_medium=app`, so the website's cookieless page counts can tell that a visit came from the app.

### What the app does not do

- No telemetry, no analytics and no usage reporting.
- No crash or error reports are uploaded. Diagnostics files stay on your PC; Help opens the folder that holds them, and you decide what to do with them.
- No sign-in, no account import and no transcript sync.
- No remote answer service. Answers use the model on your PC.

### Your rights

The data the app keeps is on your PC and under your control: you can export it, delete it in the app, or delete the folder above. MuteScroll does not hold a copy, so it cannot look it up, correct it, or delete it for you. For questions, email the contact address at the top of this page.

---

## Notes for counsel

1. **Controller question.** MuteScroll receives no personal data from the app other than the IP address and User-Agent of the update request (and of website visits). Please confirm that a short statement is enough for that request and that no new row is needed on `/subprocessors` (download hosts are not processors for MuteScroll; plan 8.4).
2. **Assistants.** The text says the assistant's provider handles excerpts under its own terms. Please confirm the wording assigns responsibility correctly when the user connects a third-party assistant.
3. **EU AI Act Art. 50 label.** In-app answers carry "AI answer · {model} · on this PC". Counsel reviews that chip, the copy/export footer, and the first-run banner text (plan 4.8) together with this section.
4. **Plan 8.4 text that no longer applies.** Account import (OAuth, `library:read`, DPAPI token, revoke on /account) is cancelled by override C8 and is left out. "Diagnostics only when the user sends them by email" is replaced by D20: diagnostics stay on the PC.
5. **Greek.** A Greek version follows after counsel approves the English, and the operator reviews every Greek string (D24).
