# D5 signing checklist (operator)

Status: research complete 2026-12-19. Purchase is still **[YES]**. Do not order until that yes is in chat.

Full comparison: `docs/desktop/signing-options-2026-12.md`.

## Decision

- Default: SSL.com IV code signing, 1 year, **$129**, plus eSigner.
- Fallback: Certum Standard Code Signing in the Cloud, **from €209**.
- Skip: SignPath Foundation, Certum Open Source, self-signed public builds, Store-only signing, Azure Artifact Signing.

## Before paying

1. Confirm D5 in chat: SSL.com IV + eSigner.
2. Confirm the publisher name that should appear on the certificate. IV shows the operator’s verified personal name. OV needs a registered organisation, which does not exist yet.
3. Have ready, for the operator to submit themselves:
   - government photo ID (passport or national ID);
   - a phone number SSL.com can call back;
   - payment card.
4. Agents do not create the SSL.com account, do not pay, and do not upload ID.

## Order (operator)

1. Open [SSL.com IV](https://www.ssl.com/products/software-integrity/code-signing/iv/).
2. Choose **1 Year $129.00**. Skip expedited validation (+$599). Skip YubiKey.
3. Add **eSigner Cloud Signing**. Prefer the **annual Tier 1** after the free 30 days: $180/year, 240 signings. Monthly Tier 1 is $20 for only 20 signings and is too small for one PE set.
4. Complete identity validation on SSL.com’s site. Standard listing is 3–5 days after a complete submission and callback; allow days to weeks.
5. After issuance, enrol the certificate in eSigner. Store eSigner credentials in gitignored `.secrets` and in the GitHub repository secrets used by `desktop-release.yml`. Never commit them.

## While validation is pending

- Check SSL.com order status every 3 days.
- Phase 1–8 work can continue on unsigned `dev-unsigned` builds.
- Phase 9 signing, Smart App Control tests on VM2, and Phase 10 wait for a live certificate.

## After the certificate exists

- `sign.ps1`: `signtool` with the eSigner CKA, `/fd SHA256 /tr http://ts.ssl.com /td SHA256`.
- Sign every non-Microsoft PE, the NSIS plugins, the installer, and the uninstaller.
- Reuse the signed runtime zip until `LLAMA_TAG` changes.
- Log the signature count per release before any eSigner tier change.
- Calendar reminder 30 days before certificate expiry. Keep the same publisher identity.

## If SSL.com validation fails

Switch to Certum Standard Cloud from €209, sign on the operator PC with SimplySign, and keep the same “every PE signed” gate. Do not fall back to the Certum Open Source certificate.
