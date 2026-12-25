// A fake Windows profile for the app, the bridge and anything they start, so a test run never
// reads or writes a real assistant config (Claude Code, Claude Desktop, Codex, Cursor, VS Code),
// and a throw-away data root (MSD_DATA_ROOT).
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, statSync } from "node:fs";
import os from "node:os";
import path from "node:path";

/** Creates `<work>/profile` and `<work>/root`; returns the environment overrides. */
export function makeProfile(work, { cdpPort } = {}) {
  const profile = path.join(work, "profile");
  const env = {
    USERPROFILE: profile,
    HOME: profile,
    HOMEDRIVE: path.parse(profile).root.replace(/\\$/, ""),
    HOMEPATH: profile.slice(path.parse(profile).root.length - 1),
    APPDATA: path.join(profile, "AppData", "Roaming"),
    LOCALAPPDATA: path.join(profile, "AppData", "Local"),
    CLAUDE_CONFIG_DIR: path.join(profile, ".claude"),
    CODEX_HOME: path.join(profile, ".codex"),
    MSD_DATA_ROOT: path.join(work, "root"),
    WEBVIEW2_USER_DATA_FOLDER: path.join(work, "webview2"),
    RUST_LOG: process.env.RUST_LOG || "info",
  };
  if (cdpPort) env.WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = `--remote-debugging-port=${cdpPort}`;
  // The native file dialogs open in the profile's Desktop; without it Windows shows an error box.
  const known = ["Desktop", "Documents", "Downloads"].map((d) => path.join(profile, d));
  for (const dir of [env.APPDATA, env.LOCALAPPDATA, env.CLAUDE_CONFIG_DIR, env.CODEX_HOME, env.MSD_DATA_ROOT, env.WEBVIEW2_USER_DATA_FOLDER, ...known]) {
    mkdirSync(dir, { recursive: true });
  }
  return env;
}

/** The real assistant config files of the account running the test (read only). */
export function realConfigFiles(realEnv = process.env) {
  const home = realEnv.USERPROFILE || os.homedir();
  const appData = realEnv.APPDATA || path.join(home, "AppData", "Roaming");
  return [
    path.join(home, ".cursor", "mcp.json"),
    path.join(home, ".codex", "config.toml"),
    path.join(appData, "Code", "User", "mcp.json"),
    path.join(appData, "Claude", "claude_desktop_config.json"),
    path.join(home, ".claude.json"),
  ];
}

/**
 * Hash and modification time of each real config (read only). `.claude.json` is compared by
 * whether it mentions the desktop server key only: running Claude Code sessions rewrite it.
 */
export function realConfigState(realEnv = process.env) {
  return realConfigFiles(realEnv).map((file) => {
    if (!existsSync(file)) return `${file} absent`;
    const bytes = readFileSync(file);
    if (file.endsWith(".claude.json")) return `${file} mutescroll-library mentions: ${(bytes.toString("utf8").match(/mutescroll-library/g) || []).length}`;
    return `${file} ${createHash("sha256").update(bytes).digest("hex")} ${statSync(file).mtimeMs}`;
  });
}
