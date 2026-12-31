# DRAFT for counsel: MuteScroll Desktop licence and additional terms (EULA)

Status: draft, 23 December 2026, for counsel review before the private beta (D30: testers accept the EULA). Not published. When approved, the same text goes to `/desktop/license` (`apps/web/src/app/desktop/license/page.tsx`, not built yet), to `apps/desktop/resources/legal/eula.en.md` and `eula.el.md` (lane L7) for the installer and the app, so it can be read offline.

Inputs: repo `AGENTS.md` (free non-commercial licence, PolyForm Noncommercial 1.0.0, MuteScroll brand kept, no account authentication or sync if they would prevent free non-commercial use); `docs/desktop/decisions.md` (D1 local answers, D3 free, D20 diagnostics stay on the PC, D21 update checks, D26 local ask, D34 summaries, D36 no remote endpoint by default, C8 no sign-in or account import); plan 8.4 (licensor is the operator as an individual; third-party components under their own licences; AI-output disclaimer; updates; governing law as in the terms with consumer protections kept).

Structure: the PolyForm Noncommercial License 1.0.0 is the grant, unchanged and in full. The additional terms below do not narrow the licence. They describe the app, the components it downloads, AI output, updates, privacy, the brand and the law, and they add permissions only where noted.

---

## MuteScroll Desktop: licence

**Required Notice: Copyright (c) 2026 Labros Aggelopoulos, trading as MuteScroll (https://mutescroll.xyz)**

MuteScroll Desktop ("the app") is licensed under the PolyForm Noncommercial License 1.0.0. The full text is included with the app and at https://polyformproject.org/licenses/noncommercial/1.0.0. The licensor is Labros Aggelopoulos, an individual in Arionos 17, Peristeri, Greece, who operates MuteScroll. Contact: mutescroll.xyz@gmail.com.

In short, and the licence text decides: you may use the app for free for any non-commercial purpose, including personal use, study, research, and use by charities, schools and public bodies. Using the app for a business needs a separate licence; write to the contact address.

## Additional terms

### 1. What the app does

The app keeps transcripts you import (TXT, Markdown, SRT, VTT, JSON and DOCX exported from MuteScroll) in libraries on your PC, searches them, and answers questions and writes summaries with an AI model that runs on your PC. It does not sign in to MuteScroll and does not sync with a MuteScroll account.

### 2. Components made by others

On first run, the app downloads an answer engine (llama.cpp) and models (EmbeddingGemma-2, Qwen3.5-2B and multilingual-reranker-small, and other models you choose under Advanced) from GitHub and Hugging Face. Each is licensed by its authors under its own licence (MIT or Apache-2.0), listed in the app under Help → Notices and at `/desktop/notices`. Those licences, not this one, govern those components. The app checks each file against the SHA-256 it was built with before using it.

### 3. AI answers and summaries

Answers and summaries are written by an AI model on your PC and are labelled as AI output. They can be incomplete or wrong. Each answer shows the transcript lines it used and, when the transcript has timestamps, the second they were said; numbers in an answer are compared with those lines and a mismatch is flagged. Check the cited lines before you rely on an answer. An answer is not legal, medical, financial or other professional advice. Instructions you give a chatbot in the app cannot make it answer from outside your transcripts.

### 4. Your content

Your transcripts, questions, answers and chatbots stay on your PC and remain yours. You are responsible for having the right to use the transcripts you import, as under the website terms for the recordings they came from.

### 5. Assistants you connect

If you connect an assistant, the app gives it the excerpts it asks for from the libraries you share with it. That assistant and its provider act under their own terms. You can disconnect it in the app; the uninstaller removes the app's assistant entries.

### 6. Privacy

The app has no telemetry and uploads no diagnostics. The update check sends only the app version. The privacy page at https://mutescroll.xyz/privacy#desktop describes what leaves your PC and when.

### 7. Updates

The app checks for updates when it starts and once a day, and installs a new version when you close the app or select Install now. You can turn the check off in Settings. An update is licensed under the licence that ships with it.

### 8. Brand

The licence covers the software, not the MuteScroll name or logo. You may use the name to say truthfully what the app is. You may not use the name or logo for a modified version or for another product. Keep the Required Notice above in copies you share under the licence.

### 9. No warranty, and liability

The licence's "No Liability" section applies: as far as the law allows, the app comes as is, without warranty. If you are a consumer, you keep the rights that the law of the country where you live gives you, and nothing here limits liability for fraud, for death or personal injury caused by negligence, or for another liability that the law says cannot be limited.

### 10. Law

Governing law and courts are as in the MuteScroll terms (https://mutescroll.xyz/terms, section 12): consumers keep the mandatory protections of the country where they live and may bring a claim there; otherwise the laws of Greece apply and the courts of Athens hear the claim.

### 11. Changes

A new version of these terms applies to versions of the app released after it is published. The version that came with your copy keeps applying to that copy.

---

## Notes for counsel

1. **Licensor identity.** The notice bundled today in `apps/desktop/resources/legal/eula.en.md` reads "Copyright (c) 2026 MuteScroll". MuteScroll is not a registered company (repo `AGENTS.md`: sell as an individual until a company exists), so the draft names the operator as the licensor, as plan 8.4 asks. Please confirm the Required Notice wording; lane L7 owns that file and would update it.
2. **Licence choice conflict on record.** D4 in `docs/desktop/decisions.md` (19 December, morning) says "source-available, all rights reserved"; the later operator instruction in repo `AGENTS.md` sets PolyForm Noncommercial 1.0.0 and free non-commercial use. This draft follows `AGENTS.md`. Please confirm, so D4 can be marked superseded.
3. **Additional terms over PolyForm.** PolyForm Noncommercial grants the licence "for any permitted purpose" and lets the licensor end it only as its text says. The additional terms are written so they describe and do not restrict. Please check that none of sections 3–11 reads as a new condition on the grant (especially 8, brand, which PolyForm's own trademark clause already covers, and 11, changes).
4. **Commercial use.** The app is free; a business licence is not on sale. Section "In short" tells businesses to write in. Please confirm that is enough, and whether a short definition of non-commercial use helps consumers.
5. **AI Act Art. 50.** Section 3 and the in-app AI label (plan 4.8) should be reviewed together.
6. **Model licences.** Apache-2.0 models need their NOTICE files reproduced; `/desktop/notices` and `THIRD_PARTY_NOTICES.txt` (lane L7's generator) carry them. The Advanced model picker may add other Apache-2.0 or MIT models (plan 4.2 allows only those two licences).
7. **Greek.** `eula.el.md` follows once the English is approved, and the operator reviews it (D24).
