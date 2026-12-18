import { t } from "./i18n";

export const agentTypes = Object.freeze({
  dots: "Dots", codex: "Codex", claude_duet: "Claude Duet", claude_code: "Claude Code",
  muse: "Muse", grokbot: "GrokBot", gemini: "Gemini", other: ""
});
const isType = (type?: string | null): type is keyof typeof agentTypes =>
  typeof type === "string" && Object.hasOwn(agentTypes, type);

export const agentTypeLabel = (type?: string | null) =>
  isType(type) ? agentTypes[type] || t("agentType.other") : t("agentType.unknown");
export const agentTypeGlyph = (type?: string | null) =>
  "agent-type-" + (isType(type) ? type : "other");
