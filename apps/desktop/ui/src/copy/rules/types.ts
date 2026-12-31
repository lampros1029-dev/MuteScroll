import type { ShellKey } from "../../app/shell/strings";
import type { CopyKey } from "../index";

/**
 * What the copy tests check in one language, on top of the rules for every language in
 * `rules/index.ts`. Only tests import this folder.
 */
export type LanguageRules = {
  /** Keys of `copy/<language>.ts` whose text really is the same word as in English ("Status"). */
  sameCopy: readonly CopyKey[];
  /** The same for `app/shell/strings/<language>.ts`. */
  sameShell: readonly ShellKey[];
  /** Claims the app does not make: "any link", "any AI", awards, an account to sign in to. */
  banned: readonly RegExp[];
  /** Prices and offers. Not checked in `connectTry`, where pricing is a topic in the person's own talks. */
  prices: readonly RegExp[];
  /** How the language says "public video link". */
  publicLink: RegExp;
};
