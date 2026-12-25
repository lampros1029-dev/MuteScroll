# D5 signing options (live check, 2026-12-19)

Research only. Nothing was bought, no vendor account was created, and no identity documents were submitted.

## What D5 is

D5 in `docs/desktop/ULTRAPLAN.md` is the Windows code-signing purchase for MuteScroll Desktop. Phase 0 starts it because identity validation takes days to weeks, and Smart App Control tests need signed binaries.

The plan default is an **SSL.com Individual Validation (IV)** certificate plus **eSigner** cloud signing in GitHub Actions, about **$129/year plus eSigner fees**. Every non-Microsoft PE we ship is Authenticode-signed and timestamped: `MuteScrollDesktop.exe`, `mutescroll-desktop-mcp.exe`, the llama runtime PEs, the NSIS installer, the uninstaller, and the NSIS plugin DLLs.

Operator facts used for eligibility:

- Individual in Greece (EU).
- Not a registered company. Company formation waits until the first €10k.
- D4 recommended licence: source-available, all rights reserved, public monorepo `github.com/lampros1029-dev/MuteScroll`.
- D3 recommended price: free for everyone. Free distribution is still commercial product distribution for a paid SaaS brand.
- D6 Microsoft Store MSIX is v1.1, after v1.

## Verdict

**No free or clearly cheaper legitimate Authenticode path covers v1.** Keep the plan default: SSL.com IV + eSigner, after the operator’s **[YES]**.

Azure Artifact Signing Basic is cheaper on paper (~$9.99/month, 5,000 signatures) and would be the cost winner if the operator were eligible. Public Trust for individual developers is limited to the United States and Canada. A Greek individual cannot use it. An EU organisation can, but that needs a registered legal entity, which this product does not have.

## Option-by-option

### 1. SignPath Foundation / SignPath.io for OSS — free, not usable

Live pages: [signpath.org](https://signpath.org/), [conditions](https://signpath.org/terms.html), [SignPath OSS](https://about.signpath.io/product/open-source).

Free signing is for OSI-approved open-source projects. The conditions require:

- an OSI-approved Open Source licence, with no commercial dual-licensing, for all components;
- no proprietary code;
- the project already released;
- the certificate issued to **SignPath Foundation**, so SignPath is the publisher.

D4 is source-available, all rights reserved. That fails the OSI-licence rule. A public GitHub repo is not enough. Do not apply.

Paid SignPath.io exists for commercial teams. It is a signing platform, not a free Authenticode certificate, and it still needs a CA-issued code-signing certificate.

### 2. Microsoft Store signing — free for Store MSIX, not a v1 substitute

Live pages: [MSIX package requirements](https://learn.microsoft.com/en-us/windows/apps/publish/publish-your-app/msix/app-package-requirements) (updated 2026-07-17), [Partner Center accounts](https://learn.microsoft.com/en-us/windows/apps/publish/partner-center/open-a-developer-account) (updated 2026-10-29), [MSIX certification](https://learn.microsoft.com/en-us/windows/apps/publish/publish-your-app/msix/app-certification-process) (updated 2026-08-24).

Microsoft re-signs Store MSIX/AppX packages. Store MSIX submission does not need a purchased CA certificate. Account registration is free on the new flow.

That path does not sign the v1 GitHub NSIS installer, the installed PEs, the MCP bridge, or the llama runtime. Microsoft also says: if you submit an MSI or EXE installer to the Store, the Store does not re-sign those files; you Authenticode-sign them yourself. Sideloaded MSIX outside the Store also needs your own certificate.

Individual Partner Center accounts are described as independent developers whose Store distribution is **not** in relation to their business, trade, or profession. MuteScroll Desktop is a product of a paid service. The Microsoft page tells independent developers whose distribution **is** related to their business to open a **Company** account, which needs a registered legal entity or DUNS. D6 already defers Store to v1.1 after checking individual-account terms. Store signing does not replace D5 for v1.

### 3. Azure Artifact Signing (formerly Trusted Signing) — cheaper, closed to this operator

Live pages: [quickstart](https://learn.microsoft.com/en-us/azure/artifact-signing/quickstart) (updated 2026-05-21), [FAQ](https://learn.microsoft.com/en-us/azure/artifact-signing/faq) (updated 2026-11-20), [pricing](https://azure.microsoft.com/en-us/pricing/details/artifact-signing/), [MSIX signing](https://learn.microsoft.com/en-us/windows/msix/package/signing-package-overview) (updated 2026-04-15), [Smart App Control signing](https://learn.microsoft.com/en-us/windows/apps/develop/smart-app-control/code-signing-for-smart-app-control) (updated 2026-09-28).

Eligibility on the current quickstart:

> Public Trust certificates are available to organizations in the United States, Canada, the European Union, the United Kingdom, Australia, New Zealand, Japan, South Korea, Singapore, Switzerland, Norway, and Israel. Individual developers must be located in the United States or Canada.

The MSIX signing page repeats that individuals are USA and Canada only, and adds that organisations must have a verifiable tax history of three or more years.

A Greek individual is in the EU and is still an individual, so Public Trust is closed. Forming a company solely to reach Artifact Signing would contradict the “no company until €10k” rule, and a new company would still face the three-year tax-history rule on the MSIX page.

Price if it were eligible: Basic **$9.99/month**, 5,000 signatures/month, then $0.005/signature. Premium **$99.99/month**, 100,000 signatures. Paid Azure subscription required; free, trial, and sponsored subscriptions are rejected. Identity validation can take 1 to 30 business days.

This remains the later option if a Greek company is registered and Microsoft still accepts that organisation. It is not D5 for Phase 0.

### 4. Certum Open Source vs Standard

Live pages: [code signing family](https://www.certum.eu/en/code-signing-certificates/), [shop list](https://shop.certum.eu/data-safety/code-signing-certificates.html), [OSS cloud €49](https://shop.certum.eu/open-source-code-signing-on-simplysign.html), [OSS set €69](https://shop.certum.eu/open-source-code-signing.html), [OSS code €25](https://shop.certum.eu/open-source-code-signing-code.html), [Standard cloud from €209](https://shop.certum.eu/standard-code-signing-in-the-cloud.html), [required documents](https://support.certum.eu/en/code-signing-required-documents/).

| Product | Live price | Usable for MuteScroll Desktop? |
|---|---|---|
| Open Source Code Signing, code only | €25 | No |
| Open Source Code Signing in the Cloud | €49 | No |
| Open Source Code Signing set (card + reader) | €69 | No |
| Standard Code Signing, electronic code | from €139 | Possible fallback, card/reader path |
| Standard Code Signing set | from €169 | Possible fallback, hardware path |
| Standard Code Signing in the Cloud | from €209 | Plan fallback |
| EV Code Signing | from €329 | Organisation only |

Certum’s Open Source certificate is for developers working under an Open Source licence, sharing software as free to use, on a publicly available project. The certificate CN and O are prefixed or set to “Open Source Developer”. Certum’s required-documents page states: **if Certum determines that the certificate is being used to sign software distributed commercially, the certificate will be revoked.**

D4 is all rights reserved. MuteScroll is a commercial product with paid plans. The €25–€69 Open Source certificates are cheaper and still the wrong product. Using them would risk revocation of every signature that chains to that certificate.

Standard is the legitimate Certum path for an individual. Cloud SimplySign is from €209 for 1 year, with a 5,000 signatures/month cap. Signing is manual on the operator PC unless a CI adapter is built later. That is why the plan keeps Certum Standard as fallback, not as the default.

### 5. Self-signed — free, fails Smart App Control and SmartScreen

Live pages: [Smart App Control FAQ](https://support.microsoft.com/en-us/windows/smart-app-control-frequently-asked-questions-285ea03d-fa88-4d56-882e-6698afdb7003), [Sign your app for Smart App Control](https://learn.microsoft.com/en-us/windows/apps/develop/smart-app-control/code-signing-for-smart-app-control), [Defender SmartScreen](https://learn.microsoft.com/en-us/windows/security/operating-system-security/virus-and-threat-protection/microsoft-defender-smartscreen/), [MSIX signing](https://learn.microsoft.com/en-us/windows/msix/package/signing-package-overview).

Microsoft’s MSIX signing table lists a self-signed certificate as **Development and local testing, Free**. Production distribution needs a trusted provider.

Smart App Control: if the cloud reputation check cannot make a confident prediction, it allows the app only when the signature is valid. Unsigned files, and signatures that are not from a trusted provider, are treated as untrusted and blocked. There is no per-app bypass. Self-signed certificates are not in the trusted-provider set that Windows ships for public software.

SmartScreen: unsigned or unknown-publisher downloads get a caution. A self-signed publisher is still unknown to the public trust store, so the installer and the app stay in the warning path. VM2 tests with Smart App Control on would fail. Self-signed is only for local `dev-unsigned` work.

### 6. Other reputable paid CAs — not cheaper

- SSL.com IV: **$129.00/year** on a 1-year term. Multi-year orders lower the annual rate ($116.10, $109.65, $103.20, $96.75) but each issued certificate is still capped. [IV product](https://www.ssl.com/products/software-integrity/code-signing/iv/), [code signing](https://www.ssl.com/certificates/code-signing/).
- SSL.com OV is also $129/year and needs an organisation. EV is $349/year. Sole Proprietor EV is $359/year. SSL.com’s own pages say EV and OV now build SmartScreen reputation the same way, through download history; EV is required for kernel-mode drivers, which this app does not ship. [FAQ dated 2026-08-25](https://www.ssl.com/faqs/which-code-signing-certificate-do-i-need/).
- Sectigo: “starts at $536.25 per year” on the five-year option. [Sectigo code signing](https://www.sectigo.com/ssl-certificates-tls/code-signing).
- DigiCert’s public product page blocked the fetch (Incapsula). No live DigiCert price is recorded here. DigiCert is not expected to undercut SSL.com IV.

No other reputable **free** public Authenticode programme turned up that accepts a source-available commercial Windows desktop from an EU individual.

## SSL.com eSigner fees (Appendix A row 27)

Live pages: [eSigner](https://www.ssl.com/esigner/), [pricing guide updated 2026-11-24](https://www.ssl.com/guide/esigner-pricing/).

Certificate and eSigner are separate purchases. New certificates get **30 days of eSigner free**, including unlimited signings in that window.

IV/OV eSigner tiers:

| Tier | Monthly | Annual (25% off) | Included signings |
|---|---|---|---|
| 1 | $20.00 / 20 signings | $180.00 / 240 signings ($15/mo) | 1 credential |
| 2 | $85.00 / 100 | $765.00 / 1,200 | 5 credentials |
| 3 | $175.00 / 300 | $1,575.00 / 3,600 | 9 credentials |
| 4 | $250.00 / 1,000 | $2,250.00 / 12,000 | 13 credentials |

Overage on annual Tier 1 is $1.00 per extra signing. Unused signings roll over while the subscription stays active. One signed file is one signing. A retry counts again.

The plan’s signature budget still holds: sign the llama runtime once per `LLAMA_TAG`, reuse that zip, and log the per-release count before choosing a tier. A first-year cash figure, if the operator later says yes, is **$129 certificate + $180 annual Tier 1 eSigner = $309**, after the 30 free days. Monthly billing is worse for CI: 20 signings/month is below one full PE set.

YubiKey hardware is $249–$379 extra and is the wrong fit for GitHub Actions. eSigner CKA + `signtool` is the CI path.

SSL.com lists standard IV validation as 3–5 days after a complete submission and phone callback. Expedited 2-business-day validation is +$599 and is not recommended. Real-world identity checks can still run longer, which is why Phase 0 starts the order.

## Certificate lifetime

CA/Browser Forum Code Signing BR: certificates issued on or after 2026-03-01 must not exceed **460 days**. [CS BR](https://cabforum.org/working-groups/code-signing/requirements/). SSL.com says it enforces a 458-day cap from 2026-02-27. Certum and Sectigo say 459 days from 2026-02-27 / 2026-02-23. Timestamp every signature so installed files stay valid after the certificate expires. Keep one publisher identity for years so SmartScreen reputation can accumulate.

## Recommendation

1. D5 stays **SSL.com IV + eSigner**. It is the cheapest legitimate option that an EU individual can buy, that puts the operator’s verified name on the installer, and that can sign from GitHub Actions.
2. Fallback stays **Certum Standard Code Signing in the Cloud, from €209**, if SSL.com validation fails.
3. Do not use SignPath Foundation, Certum Open Source, self-signed public builds, Store-only signing, or Azure Artifact Signing for this operator in Phase 0.
4. Buying still needs the operator’s **[YES]**. The operator places the order and completes identity validation. Agents do not submit ID documents.

## Addendum 2026-12-19 evening: free non-commercial licence

The operator later switched MuteScroll Desktop to a free non-commercial licence and a fully free app. A live re-check the same day is in `docs/desktop/signing-nc-2026-12-19.md`.

**The NC switch unlocks no free Authenticode path.** SignPath Foundation still requires an OSI-approved licence; NC licences fail OSI criterion 6. Certum Open Source is still paid (€25–€69) and still revoked for commercial distribution. Microsoft Store still re-signs Store MSIX only, and Individual accounts are for distribution unrelated to the publisher's business. Azure Artifact Signing Public Trust for individuals is still US/Canada only, and the service is paid. Free-to-use desktop software from the paid MuteScroll web service still counts as commercial distribution.

D5 remains SSL.com IV + eSigner after a later **[YES]**. Nothing was bought, and no identity documents were submitted.

## Sources fetched 2026-12-19

- https://www.ssl.com/certificates/code-signing/
- https://www.ssl.com/products/software-integrity/code-signing/iv/
- https://www.ssl.com/esigner/
- https://www.ssl.com/guide/esigner-pricing/
- https://www.ssl.com/faqs/which-code-signing-certificate-do-i-need/
- https://signpath.org/
- https://signpath.org/terms.html
- https://about.signpath.io/product/open-source
- https://learn.microsoft.com/en-us/azure/artifact-signing/quickstart
- https://learn.microsoft.com/en-us/azure/artifact-signing/faq
- https://azure.microsoft.com/en-us/pricing/details/artifact-signing/
- https://learn.microsoft.com/en-us/windows/msix/package/signing-package-overview
- https://learn.microsoft.com/en-us/windows/apps/publish/publish-your-app/msix/app-package-requirements
- https://learn.microsoft.com/en-us/windows/apps/publish/partner-center/open-a-developer-account
- https://learn.microsoft.com/en-us/windows/apps/develop/smart-app-control/code-signing-for-smart-app-control
- https://support.microsoft.com/en-us/windows/smart-app-control-frequently-asked-questions-285ea03d-fa88-4d56-882e-6698afdb7003
- https://www.certum.eu/en/code-signing-certificates/
- https://shop.certum.eu/data-safety/code-signing-certificates.html
- https://shop.certum.eu/open-source-code-signing-on-simplysign.html
- https://shop.certum.eu/standard-code-signing-in-the-cloud.html
- https://support.certum.eu/en/code-signing-required-documents/
- https://www.sectigo.com/ssl-certificates-tls/code-signing
- https://cabforum.org/working-groups/code-signing/requirements/
