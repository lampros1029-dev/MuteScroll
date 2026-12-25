# D5 signing: free non-commercial licence addendum

Date: 19 December 2026, evening re-check
Prior research: `docs/desktop/signing-options-2026-12.md`
Recorded D4 in `docs/desktop/decisions.md` and `apps/desktop/LICENSE`: still source-available, all rights reserved, at the time of this re-check.

Research only. Nothing was bought, no vendor account was created, and no identity documents were submitted.

## Question

The operator switched MuteScroll Desktop to a **free non-commercial** licence and a fully free app. Does that unlock any legitimate **free** Authenticode path that the earlier D5 check treated as blocked?

## Verdict

**No free Authenticode path is usable for MuteScroll Desktop v1 after the NC switch.**

A free non-commercial licence is still a source-available restriction. It is not an OSI-approved open-source licence. The free signing programmes that exist still require OSI open source, or they sign only Store MSIX, or they are closed to a Greek individual. Certum Open Source is cheaper and still paid, and it still fails this product.

**"Free to use" plus MuteScroll as a paid web service still counts as commercial distribution** for the programmes that police commercial use. The desktop installer can cost €0. The operator still distributes a branded client of a paid SaaS, in relation to that business.

D5 stays SSL.com IV + eSigner, after a later operator **[YES]**. Certum Standard Cloud from €209 stays the fallback. Do not apply to SignPath Foundation, do not buy Certum Open Source, and do not treat Store signing as a v1 substitute.

## What "free non-commercial" changes, and what it does not

| Fact after the switch | Effect on signing eligibility |
|---|---|
| Users pay €0 for the desktop app | Helps Certum's shop question "share your software as free to use?" only as one of two questions. |
| Licence forbids commercial use (typical NC / PolyForm Noncommercial / CC BY-NC shape) | Fails OSI Open Source Definition criterion 6: a licence must not restrict use in a business. NC licences are absent from the OSI approved list fetched 19 Dec 2026. |
| Source can stay public | Public GitHub is already true. SignPath and Certum still ask for an open-source licence, not only public source. |
| MuteScroll web remains a paid service with plans | Store individual-account rules and Certum's commercial-distribution revocation still apply to the publisher's business. |
| Operator remains a Greek individual, no company | Azure Artifact Signing Public Trust for individuals stays US/Canada only. |

`apps/desktop/LICENSE` still says all rights reserved. This addendum evaluates the operator's stated NC switch. Eligibility does not improve if that LICENSE is later rewritten as NC, unless the rewrite is an OSI licence **and** the paid MuteScroll service is no longer the commercial context of distribution.

## Live programme checks, 19 December 2026

### 1. SignPath Foundation — free, still closed

Live pages: [signpath.org](https://signpath.org/), [conditions](https://signpath.org/terms.html), [SignPath OSS](https://about.signpath.io/product/open-source). Microsoft's Windows signing options page (updated 2026-11-10) still points open-source projects at SignPath Foundation: [code signing options](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/code-signing-options).

The live conditions still require:

- an **OSI-approved Open Source licence**, with no commercial dual-licensing, for all components;
- no proprietary code;
- the project already released.

SignPath.org still describes the offer as "Free Code Signing for Open Source software."

OSI Open Source Definition criterion 6, live on 19 Dec 2026: "The license must not restrict anyone from making use of the program in a specific field of endeavor. For example, it may not restrict the program from being used in a business." [OSD](https://opensource.org/osd). The OSI approved-licence list fetched the same day contains no CC BY-NC and no PolyForm Noncommercial entry. [OSI licences](https://opensource.org/licenses).

CC BY-NC 4.0 itself says: "You may not use the material for commercial purposes." [CC BY-NC 4.0](https://creativecommons.org/licenses/by-nc/4.0/). PolyForm Noncommercial 1.0.0 permits only noncommercial purposes. [PolyForm Noncommercial](https://polyformproject.org/licenses/noncommercial/1.0.0).

An NC licence fails SignPath's OSI rule. Do not apply.

### 2. Certum Open Source — still paid, still the wrong product

Live pages: [family](https://www.certum.eu/en/code-signing-certificates/), [shop list](https://shop.certum.eu/data-safety/code-signing-certificates.html), [OSS cloud €49](https://shop.certum.eu/open-source-code-signing-on-simplysign.html), [OSS set €69](https://shop.certum.eu/open-source-code-signing.html), [OSS code €25](https://shop.certum.eu/open-source-code-signing-code.html), [required documents](https://support.certum.eu/en/code-signing-required-documents/).

This path is **not free**. Live shop prices on 19 Dec 2026: €25 code only, €49 cloud, €69 card set.

Certum's family page still lists Open Source as "Dedicated to Open Source Licenses." The shop still asks both: "share your software as free to use?" **and** "Do you share it as open source project?"

Required documents, live: "If Certum determines that the certificate is being used to sign software distributed commercially, the certificate will be revoked." The certificate CN/O is "Open Source Developer."

An NC desktop that is free to download can look closer to "free to use" than an all-rights-reserved paid binary. Certum still requires an open-source project, and still revokes for commercial distribution. MuteScroll Desktop is the Windows client of a paid web service, synced to paid-plan account limits. That is commercial distribution of a commercial brand. Using Certum Open Source would risk revocation of every signature on that certificate.

Standard Cloud remains from €209 and is still the legitimate Certum fallback.

### 3. Microsoft Store — free Store MSIX signing, still not v1, still commercial-account rules

Live pages: [code signing options](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/code-signing-options) (updated 2026-11-10), [MSIX package requirements](https://learn.microsoft.com/en-us/windows/apps/publish/publish-your-app/msix/app-package-requirements) (updated 2026-08-24), [Partner Center accounts](https://learn.microsoft.com/en-us/windows/apps/publish/partner-center/open-a-developer-account) (updated 2026-10-29), [MSIX certification](https://learn.microsoft.com/en-us/windows/apps/publish/publish-your-app/msix/app-certification-process) (updated 2026-08-24).

Microsoft still re-signs Store MSIX/AppX for free. Account registration is free on the new flow. An NC or free app does not change the rest:

- v1 ships an NSIS installer from GitHub Releases (D7). Store signing does not sign that installer, the installed PEs, the MCP bridge, or the llama runtime.
- If an MSI or EXE installer is submitted to the Store, Microsoft does not re-sign those files. The publisher Authenticode-signs them.
- Sideloaded MSIX still needs the publisher's own certificate.
- D6 keeps Store MSIX in v1.1.

Partner Center still tells people to choose an **Individual** account when Store distribution is **not** in relation to their business, trade, or profession, including "non-commercial purposes" and hobbyist work. Independent developers whose Store distribution **is** related to their business must open a **Company** account, which needs a registered legal entity or DUNS.

A free NC desktop client of paid MuteScroll is still distribution in relation to the operator's business. The NC licence does not make the Individual Store account the right account, and it does not replace D5 for v1.

### 4. Azure Artifact Signing — still paid, still closed to a Greek individual

Live pages: [quickstart](https://learn.microsoft.com/en-us/azure/artifact-signing/quickstart) (HTML updated 2026-11-20), [FAQ](https://learn.microsoft.com/en-us/azure/artifact-signing/faq) (updated 2026-11-20), [pricing](https://azure.microsoft.com/en-us/pricing/details/artifact-signing/), [code signing options](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/code-signing-options), [MSIX signing](https://learn.microsoft.com/en-us/windows/msix/package/signing-package-overview) (updated 2026-10-12).

Eligibility is unchanged and does not mention licence or price of the app:

> Public Trust certificates are available to organizations in the United States, Canada, the European Union, the United Kingdom, Australia, New Zealand, Japan, South Korea, Singapore, Switzerland, Norway, and Israel. Individual developers must be located in the United States or Canada.

Microsoft's 2026-11-10 options page repeats: individuals USA and Canada only. The MSIX signing page still adds a three-year tax history for organisations.

The service is paid: Basic **$9.99/month**, 5,000 signatures. Free, trial, and sponsored Azure subscriptions are rejected. An NC licence does not open Public Trust to a Greek individual.

### 5. Other free or NC programmes

Microsoft's own 2026-11-10 comparison lists two free trusted paths: Store MSIX re-signing, and SignPath Foundation for qualifying open-source projects. Self-signed remains free and blocked for public users.

No other reputable free Authenticode programme turned up that accepts a free non-commercial Windows desktop from an EU individual who also runs a paid web service. Let's Encrypt still does not issue code-signing certificates. SSL.com IV is still **$129/year**. Sectigo still "starts at $536.25 per year" on the five-year option. Certum Open Source remains the cheap paid OSS product, and it is the wrong product here.

## Commercial distribution, answered directly

Yes. Free-to-use desktop software from a paid MuteScroll service still counts as commercial distribution for these checks.

- Certum revokes an Open Source certificate used to sign software distributed commercially. The shop also requires an open-source project, not only a €0 download.
- Microsoft Store Individual accounts are for distribution that is not in relation to the publisher's business, trade, or profession. MuteScroll Desktop extends the paid web account.
- SignPath never reaches the commercial-use question, because an NC licence is not OSI-approved.
- Azure Artifact Signing eligibility is geography and legal-entity type. Price and licence of the app do not appear.

Creative Commons defines commercial use as use primarily intended for commercial advantage or monetary compensation. Distributing the official MuteScroll Desktop client of a paid transcription service is that kind of distribution, even when the installer itself is free.

## Recommendation after the NC re-check

1. No free signing path is now usable.
2. D5 stays **SSL.com IV + eSigner** ($129/year plus eSigner), after operator **[YES]**.
3. Fallback stays **Certum Standard Code Signing in the Cloud, from €209**.
4. Skip SignPath Foundation, Certum Open Source, self-signed public builds, Store-only signing for v1, and Azure Artifact Signing for this operator.
5. Agents do not buy, create vendor accounts, or submit ID.

## Sources fetched 2026-12-19 (NC re-check)

- https://signpath.org/
- https://signpath.org/terms.html
- https://about.signpath.io/product/open-source
- https://opensource.org/osd
- https://opensource.org/licenses
- https://creativecommons.org/licenses/by-nc/4.0/
- https://polyformproject.org/licenses/noncommercial/1.0.0
- https://www.certum.eu/en/code-signing-certificates/
- https://shop.certum.eu/data-safety/code-signing-certificates.html
- https://shop.certum.eu/open-source-code-signing-on-simplysign.html
- https://shop.certum.eu/open-source-code-signing.html
- https://shop.certum.eu/open-source-code-signing-code.html
- https://shop.certum.eu/standard-code-signing-in-the-cloud.html
- https://support.certum.eu/en/code-signing-required-documents/
- https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/code-signing-options
- https://learn.microsoft.com/en-us/windows/apps/publish/publish-your-app/msix/app-package-requirements
- https://learn.microsoft.com/en-us/windows/apps/publish/partner-center/open-a-developer-account
- https://learn.microsoft.com/en-us/windows/apps/publish/publish-your-app/msix/app-certification-process
- https://learn.microsoft.com/en-us/windows/msix/package/signing-package-overview
- https://learn.microsoft.com/en-us/azure/artifact-signing/quickstart
- https://learn.microsoft.com/en-us/azure/artifact-signing/faq
- https://azure.microsoft.com/en-us/pricing/details/artifact-signing/
- https://www.ssl.com/products/software-integrity/code-signing/iv/
- https://www.ssl.com/faqs/which-code-signing-certificate-do-i-need/
- https://www.sectigo.com/ssl-certificates-tls/code-signing
