import { applyDocumentLocale, readPreference, resolveLocale } from "./preferences";

applyDocumentLocale(resolveLocale(readPreference()));
