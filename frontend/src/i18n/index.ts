import { createSignal, flush } from "solid-js";
import ja from "./ja";
import en from "./en";
import zhHans from "./zh-Hans";
import zhHant from "./zh-Hant";
import ptBR from "./pt-BR";
import es from "./es";
import {
  applyDocumentLocale, languageNames, localeKey, preferenceFrom, readPreference, resolveLocale,
  type Locale, type LocalePreference,
} from "./preferences";

export { languageNames, type Locale, type LocalePreference };
export type MessageKey = keyof typeof ja;
type Catalog = Readonly<Record<MessageKey, string>>;
type Variables = Readonly<Record<string, string | number>>;
const catalogs: Record<Locale, Catalog> = {
  en, ja, "zh-Hans": zhHans, "zh-Hant": zhHant, es, "pt-BR": ptBR,
};

export const [localePreference, setLocalePreferenceSignal] = createSignal<LocalePreference>(readPreference());
export const [locale, setLocaleSignal] = createSignal<Locale>(resolveLocale(localePreference()));

function apply(preference: LocalePreference) {
  const selected = resolveLocale(preference);
  applyDocumentLocale(selected);
  // Keep trusted Settings interactions and the subsequent aria names in the
  // same event. Do not reload or modify room/session/draft state.
  flush(() => {
    setLocalePreferenceSignal(preference);
    setLocaleSignal(selected);
  });
}

export function setLocalePreference(value: string) {
  const next = preferenceFrom(value);
  try {
    if (next === "system") localStorage.removeItem(localeKey);
    else localStorage.setItem(localeKey, next);
  } catch { /* Session still works without local storage. */ }
  apply(next);
}

window.addEventListener("storage", event => {
  if (event.key === localeKey || event.key == null) apply(preferenceFrom(event.newValue));
});
window.addEventListener("languagechange", () => {
  if (localePreference() === "system") apply("system");
});

export function t(key: MessageKey, variables: Variables = {}): string {
  const pattern = catalogs[locale()][key] ?? en[key];
  return pattern.replace(/\{([A-Za-z][\w]*)\}/g, (match, name: string) =>
    Object.hasOwn(variables, name) ? String(variables[name]) : match);
}

export function dateTime(options: Intl.DateTimeFormatOptions): Intl.DateTimeFormat {
  return new Intl.DateTimeFormat(locale(), options);
}

export function number(value: number): string {
  return new Intl.NumberFormat(locale()).format(value);
}

export function applyLocaleToDocument() { applyDocumentLocale(locale()); }

export function quantity(key: MessageKey, count: number): string {
  const singular = (key + ".one") as MessageKey;
  const template = new Intl.PluralRules(locale()).select(count) === "one" &&
    Object.hasOwn(en, singular) ? singular : key;
  return t(template, { count: number(count) });
}
