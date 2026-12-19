import { createSignal, flush } from "solid-js";
import { localeKey, readPreference, resolveLocale, type Locale } from "../i18n/preferences";
import { messages } from "./messages";

const column: Record<Locale, number> = {en: 0, ja: 1, "zh-Hans": 2, "zh-Hant": 3, es: 4, "pt-BR": 5};
const [selected, setLocale] = createSignal(resolveLocale(readPreference()));
export const locale = selected;

function applyLocale() {
  flush(() => setLocale(resolveLocale(readPreference())));
}
addEventListener("storage", event => { if (event.key === localeKey || event.key === null) applyLocale(); });
addEventListener("languagechange", applyLocale);

export function msgFor(lang: Locale, key: keyof typeof messages, values: Readonly<Record<string, string>> = {}) {
  const content = messages[key][column[lang]] ?? messages[key][0];
  return content.replace(/\{([A-Za-z][\w]*)\}/g, (match, name: string) =>
    Object.hasOwn(values, name) ? values[name] : match);
}

export function msg(key: keyof typeof messages, values: Readonly<Record<string, string>> = {}) {
  return msgFor(locale(), key, values);
}

// Keep the platform select enhancement shared with the main app; only the
// small amount of copy it owns is exposed to its classic script.
const selectCopy = {
  "common.choose": ["Please choose", "選択してください", "请选择", "請選擇", "Elige una opción", "Escolha uma opção"],
  "common.chooseLabel": ["Choose", "選択", "选择", "選擇", "Elegir", "Escolher"],
  "common.noChoices": ["No options", "選択肢がありません", "没有可选项", "沒有可選項", "No hay opciones", "Nenhuma opção"],
} as const;

declare global {
  var rclvMuseSelectText: (key: string) => string | undefined;
}
globalThis.rclvMuseSelectText = key => Object.hasOwn(selectCopy, key)
  ? selectCopy[key as keyof typeof selectCopy][column[locale()]] : undefined;
