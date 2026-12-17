export const languageNames = {
  en: "English",
  ja: "日本語",
  "zh-Hans": "简体中文",
  "zh-Hant": "繁體中文",
  es: "Español",
  "pt-BR": "Português (Brasil)",
} as const;
export type Locale = keyof typeof languageNames;
export type LocalePreference = Locale | "system";
export const defaultLocale: Locale = "en";
export const localeKey = "rondclave.locale.v1";

export function preferenceFrom(value: unknown): LocalePreference {
  return typeof value === "string" && Object.hasOwn(languageNames, value) ? value as Locale : "system";
}

export function deviceLocale(tags: readonly string[]): Locale {
  for (const tag of tags) {
    try {
      const { language, script, region } = new Intl.Locale(tag);
      switch (language) {
        case "en": case "ja": case "es": return language;
        case "pt": return "pt-BR";
        case "zh":
          if (script === "Hant") return "zh-Hant";
          if (script === "Hans") return "zh-Hans";
          if (script) continue;
          return region === "TW" || region === "HK" || region === "MO" ? "zh-Hant" : "zh-Hans";
      }
    } catch { /* Ignore malformed device language tags. */ }
  }
  return defaultLocale;
}

export function readPreference(): LocalePreference {
  try { return preferenceFrom(localStorage.getItem(localeKey)); }
  catch { return "system"; }
}

export function resolveLocale(preference: LocalePreference): Locale {
  if (preference !== "system") return preference;
  const languages = globalThis.navigator?.languages;
  const language = globalThis.navigator?.language;
  return deviceLocale(languages?.length ? languages : language ? [language] : []);
}

export function applyDocumentLocale(locale: Locale) {
  if (document.documentElement.lang !== locale) document.documentElement.lang = locale;
  const title = document.head.querySelector("title");
  if (title && document.documentElement.hasAttribute("data-rclv-main"))
    title.textContent = locale === "ja" ? "Rondclave（ロンドクレイヴ）" : "Rondclave";
}
