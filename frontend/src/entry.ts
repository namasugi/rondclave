export { mountSettings, settingsPages } from "./settings";
export { mountSidebar } from "./sidebar";
export { applyLocaleToDocument, dateTime, languageNames, locale, number, quantity, t } from "./i18n";
export { mountChatShell } from "./chat-shell";
export { mountAuth } from "./auth";
export { mountRoomInfo } from "./room-info";
export { mountFeed } from "./feed";
export { mountLayers } from "./layers";
export { agentTypes, agentTypeGlyph, agentTypeLabel } from "./agent-type";
export { formActionGlyph } from "./ink-action";
import { render } from "@solidjs/web";
import { MuseServicePanel, type MusePanelHandle, type MuseServicePanelProps } from "./muse/service-panel";
import { locale } from "./i18n";

export function mountMusePanel(
  target: HTMLElement,
  props: Omit<MuseServicePanelProps, "mode" | "onHandle" | "locale">,
): { unmount: () => void; refresh: () => void; clear: () => void } {
  let handle: MusePanelHandle | undefined;
  const dispose = render(
    () => MuseServicePanel({
      ...props,
      mode: "embedded",
      idPrefix: props.idPrefix ?? "muse-",
      locale,
      autoRefresh: false,
      onHandle: h => { handle = h; },
    }),
    target,
  );
  return {
    unmount: () => { handle?.clear(); dispose(); },
    refresh: () => handle?.refresh(),
    clear: () => handle?.clear(),
  };
}
