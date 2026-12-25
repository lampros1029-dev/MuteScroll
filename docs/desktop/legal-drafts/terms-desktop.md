# DRAFT for counsel: /terms changes for MuteScroll Desktop

Status: draft, 23 December 2026. Not published. The live `/terms` page (`apps/web/src/app/terms/page.tsx`, updated 16 December 2026) is unchanged. Publication needs counsel review (D30) and the operator's YES, then a bump of `LEGAL_UPDATED`.

Why the terms change: today the intro covers "the MuteScroll website, the transcription service, and the API", and §1 says MuteScroll "does not summarize, translate, or check claims". MuteScroll Desktop answers questions and writes whole-transcript summaries with a model on the user's PC (D1, D26, D34). Plan 8.4 asks to scope the intro and §1 to the web service and to add a "Desktop app" section that points to the EULA.

---

## 1. Intro (replace the lede)

**Now:** These terms apply to the MuteScroll website, the transcription service, and the API.

**Draft:** These terms apply to the MuteScroll website, the transcription service, and the API (together, "the web service"). MuteScroll Desktop, the Windows app, is covered by its own licence and the additional terms in section 13.

## 2. §1 "What MuteScroll does" (scope the second paragraph)

**Now:** MuteScroll returns timestamped text, confidence flags, and exports. It does not return video frames. It does not summarize, translate, or check claims. Your assistant does that with the text.

**Draft:** The web service returns timestamped text, confidence flags, and exports. It does not return video frames. It does not summarize, translate, or check claims; your assistant does that with the text. MuteScroll Desktop is different: it can answer questions about your transcripts and summarize them with a model that runs on your PC (section 13).

## 3. New §13 "MuteScroll Desktop"

**13. MuteScroll Desktop**

MuteScroll Desktop is a free Windows app for non-commercial use. It is licensed to you under the PolyForm Noncommercial License 1.0.0 and the MuteScroll Desktop additional terms (together, "the licence"), published at `/desktop/license` and shown in the installer. If these terms and the licence differ about the app, the licence applies.

- **No account.** The app does not sign in to MuteScroll and is not part of a plan. Credits, plans and refunds in sections 7 and 8 do not apply to it.
- **Your transcripts stay on your PC.** The app works on files you import. The privacy page explains what leaves your PC and when.
- **AI answers and summaries.** The app's answers and summaries are written by an AI model on your PC. They can be incomplete or wrong. Each answer shows the transcript lines it used and, when the transcript has timestamps, the second they were said. Check the cited lines before you rely on an answer. Do not use an answer as legal, medical, financial or other professional advice.
- **Assistants you connect.** If you connect an assistant, it receives the excerpts it asks for. Your use of that assistant is governed by its provider's terms.
- **Third-party components.** The app downloads an answer engine and models made by others. They are licensed under their own terms, listed at `/desktop/notices` and in the app.
- **Updates.** The app checks for updates and installs them when you allow it. You can turn the check off in Settings.
- **Liability.** Section 11 applies to the app. In addition, because the app is free, and as far as the law allows, we are not liable for a decision you take from an AI answer or a summary. If you are a consumer, you keep the rights the law gives you.

## 4. §11 "Liability" (one sentence, so the paid-plan cap does not read oddly for a free app)

**Now (second paragraph):** For other claims, and for customers who use MuteScroll for a business, our total liability arising in a period of 12 months is limited to the amount paid for your MuteScroll plan during the 3 months before the claim.

**Draft addition at the end of §11:** For MuteScroll Desktop, which is free, section 13 and the licence apply.

---

## Notes for counsel

1. **Non-commercial scope.** PolyForm Noncommercial 1.0.0 allows non-commercial organisations (charities, schools, public bodies) and personal use. Please confirm the §13 wording "free Windows app for non-commercial use" matches the licence's permitted purposes, and how a business user should be told that commercial use needs a separate licence.
2. **Precedence.** §13 says the licence wins over the terms for the app. Please confirm this is the right order, given that the website terms also govern the download page.
3. **Liability for a free app.** The draft keeps §11's consumer protections and adds a no-reliance sentence for AI output. Please check the "as far as the law allows" wording against Greek and EU consumer law, including the Digital Content Directive (EU) 2019/770. That directive reaches free digital content only when the consumer provides personal data; please confirm whether the IP address seen by the update check brings the app inside it.
4. **AI label.** The answer chip, export footer and first-run banner (plan 4.8) should be reviewed with §13's AI paragraph.
5. **Homepage FAQ.** The homepage FAQ "Does MuteScroll summarize or translate? No." describes the web service. When the desktop page goes public, that answer should say "The website doesn't; MuteScroll Desktop can, on your PC." That file is outside lane L8; this is a request, not an edit.
