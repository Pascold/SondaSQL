// Translated texts. They come from assets/i18n/*.toml through the Rust side,
// so both user interfaces share one source.
import { createContext, useContext } from "react";

import type { Language } from "./api";

export type Args = Record<string, string | number>;

export interface I18n {
  language: Language;
  /** The text of `key`; `???` if it is unknown. */
  t: (key: string) => string;
  /** The text of `key` with `{name}` placeholders filled in. */
  tf: (key: string, args: Args) => string;
}

export function makeI18n(language: Language, texts: Record<string, string>): I18n {
  const t = (key: string) => texts[key] ?? "???";
  const tf = (key: string, args: Args) =>
    t(key).replace(/\{(\w+)\}/g, (whole, name: string) =>
      name in args ? String(args[name]) : whole,
    );
  return { language, t, tf };
}

export const I18nContext = createContext<I18n>(makeI18n("en", {}));

export function useI18n(): I18n {
  return useContext(I18nContext);
}

/** Names of the languages in the languages themselves. */
export const LANGUAGE_NAMES: Record<Language, string> = { en: "English", pl: "Polski" };
