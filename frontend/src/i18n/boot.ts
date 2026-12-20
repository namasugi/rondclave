import { applyDocumentLocale, readPreference, resolveLocale, type Locale } from "./preferences";

// This small asset runs ahead of /app.js. Keep a recovery message even if the
// main bundle cannot download; do not carry the original capability into it.
const protectedEntry = location.pathname === "/setup" || location.pathname === "/invite";
const bootCopy: Record<Locale, readonly [reload: string, reopen: string]> = {
  en: ["Rondclave didn’t load. Reload this page to try again.", "Rondclave didn’t load. Reopen the original link to try again."],
  ja: ["Rondclaveを開けませんでした。ページを再読み込みしてください。", "Rondclaveを開けませんでした。元のリンクをもう一度開いてください。"],
  "zh-Hans": ["无法加载 Rondclave。请刷新页面后重试。", "无法加载 Rondclave。请重新打开原始链接后重试。"],
  "zh-Hant": ["無法載入 Rondclave。請重新整理頁面後再試。", "無法載入 Rondclave。請重新開啟原始連結後再試。"],
  es: ["Rondclave no se cargó. Vuelve a cargar la página para intentarlo de nuevo.", "Rondclave no se cargó. Vuelve a abrir el enlace original para intentarlo de nuevo."],
  "pt-BR": ["Não foi possível carregar o Rondclave. Recarregue a página para tentar novamente.", "Não foi possível carregar o Rondclave. Abra o link original para tentar novamente."],
};
applyDocumentLocale(resolveLocale(readPreference()));
document.addEventListener("DOMContentLoaded", () => {
  const message = document.getElementById("boot-message");
  if (!message) return; // Successful startup removed the fallback.
  const locale = resolveLocale(readPreference());
  message.textContent = bootCopy[locale][protectedEntry ? 1 : 0];
  // app.js marks #boot-fallback busy while async Wasm/locale boot is in flight.
  if (document.getElementById("boot-fallback")?.getAttribute("aria-busy") !== "true") {
    message.hidden = false;
  }
}, { once: true });
