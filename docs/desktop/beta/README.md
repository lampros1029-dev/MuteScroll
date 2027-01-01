# Private beta: what is ready and how to open it

Prepared on 31 December 2026. **Closed.** Nothing here is switched on, published or sent.

| File | For |
|---|---|
| `invitation.md` | The message you send to each tester, in English and Greek |
| `tester-guide.en.md`, `tester-guide.el.md` | What a tester does in the week |
| this file | Your steps, in order |

The page for testers exists on the site and answers 404 until `DESKTOP_BETA=true`: `/desktop/beta`, `/desktop/license`, `/desktop/notices`.

## Before opening

1. **D30: a lawyer reads the licence note, the AI label wording and the privacy text before the beta**, because testers accept the licence when they install. This is your own recorded decision. To open without it, record a new answer to D30 first.
2. You have read the Greek texts (D24).
3. The installer went through the laptop test (done), the update test (done) and the 72-hour run (ends on 4 January 2027). See the test log in `../RELEASE.md`.

## Opening it (each step needs your yes)

1. In GitHub, create the environment `desktop-release` with yourself as required reviewer, and put in it the two updater secrets named in `../RELEASE.md`, "Release in CI". You enter the values yourself.
2. Set `version = "0.2.0-beta.1"` in `apps/desktop/Cargo.toml` and merge that to `main`: the workflow stops when the tag and the app version differ. Tag that commit `desktop-v0.2.0-beta.1`. Run the workflow **Desktop release** with that tag and `draft_release` on.
3. Download the installer from the draft, install it on one PC, check the version and one search. Then publish the draft as a **pre-release**. Never mark it "latest".
4. On Railway, `mutescroll-web`: set `DESKTOP_BETA=true`. Leave `DESKTOP_PUBLIC` off. Open `/desktop/beta` and check that `/desktop` still answers 404.
5. Send the invitations yourself, one by one.

## Who to invite

10 to 15 people. The plan's mix (9.2):

- at least 3 laptops without a separate graphics card, one of them with 8 GB of memory from 2017 to 2020
- one AMD graphics card, one laptop with two graphics chips
- 2 PCs with an antivirus other than the one in Windows
- one Windows 10 PC
- one Windows account name in Greek letters
- at least 3 people who read Greek, and one native reader each for Spanish, German, French and Portuguese

## During the week

- Read what testers send every day. Sort each report:
  - **Stop:** lost or changed transcripts, an assistant's settings broken, a PC that hangs, an installer or uninstaller that touches anything of the person's own. Stop inviting, fix, send a new build.
  - **Fix before launch:** something a tester could not finish without help, a wrong answer shown as certain, a text that misleads.
  - **Later:** the rest.
- A fix ships as the next `-beta.N`. Testers get it from the releases page: automatic updates stay off for pre-releases.
- The diagnostics file holds no transcript text. Still, keep it private and delete it when the report is closed.

## It is over when

- 7 days have passed on at least 10 PCs
- no **Stop** report happened after the last build, and no **Fix before launch** report is open
- every diagnostics file was read
- the native readers have answered

## Closing it in a hurry

Set `DESKTOP_BETA=false`: the page is gone at the next request. Turn the pre-release back into a draft. Installed copies keep working on the testers' PCs, because the app needs no server.
