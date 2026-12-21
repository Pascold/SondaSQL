// Translated texts. They come from assets/i18n/*.toml through the Rust side,
// so both user interfaces share one source.
import { createContext, useContext } from "react";

import type { Language } from "./api";

export type Args = Record<string, string | number>;

export interface I18n {
  language: Language;
  /** The text of `key`; `???` if it is unknown. */
  t: (key: string) => string;
  /** The text of `key` with `{name}` placeholders filled in, and
   *  `{rows:row|rows}` with the word that goes with the number. */
  tf: (key: string, args: Args) => string;
}

/** The form of `forms` that goes with a number: two forms are for one and
 *  for more, three the Polish ones (1 wiersz, 2 wiersze, 5 wierszy). As
 *  `fill` of the core does for the texts of the Rust side. */
function numberForm(value: string | number, forms: string[]): string {
  const n = Number(String(value).replace(/\D/g, ""));
  if (n === 1) return forms[0];
  const few = n % 10 >= 2 && n % 10 <= 4 && !(n % 100 >= 12 && n % 100 <= 14);
  return forms.length === 3 && few ? forms[1] : forms[forms.length - 1];
}

export function makeI18n(language: Language, texts: Record<string, string>): I18n {
  const t = (key: string) => texts[key] ?? "???";
  const tf = (key: string, args: Args) =>
    t(key).replace(/\{(\w+)(?::([^{}]*))?\}/g, (whole, name: string, forms?: string) => {
      if (!(name in args)) return whole;
      return forms === undefined ? String(args[name]) : numberForm(args[name], forms.split("|"));
    });
  return { language, t, tf };
}

export const I18nContext = createContext<I18n>(makeI18n("en", {}));

export function useI18n(): I18n {
  return useContext(I18nContext);
}

/** Names of the languages in the languages themselves. */
export const LANGUAGE_NAMES: Record<Language, string> = { en: "English", pl: "Polski" };
