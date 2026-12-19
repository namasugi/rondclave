import { createEffect, onCleanup } from "solid-js";
import { render } from "@solidjs/web";
import { lifecycle, lockEnabled, loginErrors, ownerRequest, passkey } from "./shared";
import { locale, msg } from "./copy";
import { MuseServicePanel, type MusePanelHandle } from "./service-panel";

const regular = document.documentElement.dataset.museConnector === "regular";
const wakeMode = regular ? document.documentElement.dataset.museWake : undefined;
const base = regular ? "/connectors/muse/regular/v2/owner/" : "/connectors/muse/v2/owner/";

function Service() {
  let screen = "", needScreen = false, lastFault = "";
  let credentialRequest: AbortController | undefined;
  let handle: MusePanelHandle | undefined;

  const request = ownerRequest(() => screen, 2);

  const theme = matchMedia("(prefers-color-scheme: dark)");
  const applyTheme = () => {
    let choice;
    try { choice = localStorage.getItem("rondclave.theme"); } catch { /* use the OS preference */ }
    document.documentElement.dataset.theme =
      choice === "dark" || choice === "light" ? choice : theme.matches ? "dark" : "light";
  };
  const storage = (event: StorageEvent) => {
    if (event.key === null || event.key === "rondclave.theme") applyTheme();
  };
  theme.addEventListener("change", applyTheme);
  addEventListener("storage", storage);
  onCleanup(() => {
    theme.removeEventListener("change", applyTheme);
    removeEventListener("storage", storage);
    credentialRequest?.abort();
  });
  applyTheme();

  function invalidatePage() {
    credentialRequest?.abort();
    screen = "";
    const lock = lockEnabled() || needScreen;
    lastFault = lock ? "SCREEN_LOCKED" : "";
    handle?.lockNotice(lock ? "screenLocked" : undefined);
  }

  lifecycle(invalidatePage, () => {
    if (!loginErrors.has(lastFault)) handle?.refresh();
  });

  async function reauth() {
    const controller = new AbortController();
    credentialRequest = controller;
    try {
      const checked = await passkey(request, () => !document.hidden && !controller.signal.aborted,
        () => lockEnabled() || needScreen, controller.signal);
      if (checked === undefined) return false;
      screen = checked;
      lastFault = "";
      return true;
    } finally {
      credentialRequest = undefined;
    }
  }

  createEffect(locale, language => {
    document.documentElement.lang = language;
    document.title = msg("serviceTitle") + " · Rondclave";
  });

  return <>
    <header>
      <a class="back" href="/"><svg viewBox="0 0 24 24" aria-hidden="true"><use href="/ink-icons.svg#back-icon"/></svg>Rondclave</a>
      <h1>{msg("serviceTitle")}</h1>
    </header>
    <MuseServicePanel
      mode="standalone"
      idPrefix=""
      base={base}
      regular={regular}
      wakeMode={wakeMode}
      request={request}
      onReauth={reauth}
      onHandle={h => { handle = h; }}
      onFault={code => {
        lastFault = code;
        if (code === "SCREEN_LOCKED") needScreen = true;
      }}
    />
  </>;
}

const host = document.querySelector("main");
if (host) {
  const fallback = [...host.childNodes];
  host.replaceChildren();
  try { render(() => <Service/>, host); } catch (error) { host.replaceChildren(...fallback); throw error; }
}
