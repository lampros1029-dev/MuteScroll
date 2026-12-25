/**
 * /desktop/notices rows that do not come from components.toml: the installer and the Windows
 * pieces it carries. Mirrors STATIC_ENTRIES in apps/desktop/scripts/release/third-party-notices.mjs,
 * the generator of the app's THIRD_PARTY_NOTICES.txt; `page.test.tsx` fails if the two drift apart.
 * `license` null means the vendor's own terms, as the generator writes it.
 */
export interface InstallerNotice {
  readonly name: string;
  readonly version: string;
  readonly license: string | null;
  readonly url: string;
  readonly note: string | null;
}

export const INSTALLER_NOTICES: readonly InstallerNotice[] = [
  {
    name: "NSIS (Nullsoft Scriptable Install System)",
    version: "3.13",
    license: "Zlib",
    url: "https://nsis.sourceforge.io/License",
    note: "The installer and uninstaller are built with NSIS. Portions use the bzip2 and LZMA licences listed at the address above.",
  },
  {
    name: "nsis_tauri_utils",
    version: "0.6.1",
    license: "MIT OR Apache-2.0",
    url: "https://github.com/tauri-apps/nsis-tauri-utils",
    note: null,
  },
  {
    name: "Microsoft Visual C++ 2015-2022 Redistributable (x64) runtime DLLs",
    version: "",
    license: null,
    url: "https://learn.microsoft.com/cpp/windows/redistributing-visual-cpp-files",
    note: "msvcp140.dll, vcruntime140.dll and vcruntime140_1.dll ship next to the answer engine in release builds. Distributed under the Microsoft Visual Studio redistribution terms.",
  },
  {
    name: "Microsoft Edge WebView2 Runtime bootstrapper",
    version: "",
    license: null,
    url: "https://developer.microsoft.com/microsoft-edge/webview2/",
    note: "Runs only when WebView2 is missing. Distributed under Microsoft's terms for the WebView2 Runtime.",
  },
];

/** Where the full list, with every licence text, ships in the install folder. */
export const NOTICES_FILE = "resources\\legal\\THIRD_PARTY_NOTICES.txt";
