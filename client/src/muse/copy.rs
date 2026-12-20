//! Locale resolution and message formatting for Muse UI.

use std::cell::RefCell;
use std::rc::Rc;

use js_sys::{Array, Function, Reflect};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};

use super::messages::{
    lookup, select_text, LANG_EN, LANG_ES, LANG_JA, LANG_PT_BR, LANG_ZH_HANS, LANG_ZH_HANT,
};
use super::shared::ListenerGuard;

pub const LOCALE_KEY: &str = "rondclave.locale.v1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Locale {
    En,
    Ja,
    ZhHans,
    ZhHant,
    Es,
    PtBr,
}

impl Locale {
    pub fn as_str(self) -> &'static str {
        match self {
            Locale::En => "en",
            Locale::Ja => "ja",
            Locale::ZhHans => "zh-Hans",
            Locale::ZhHant => "zh-Hant",
            Locale::Es => "es",
            Locale::PtBr => "pt-BR",
        }
    }

    pub fn column(self) -> usize {
        match self {
            Locale::En => LANG_EN,
            Locale::Ja => LANG_JA,
            Locale::ZhHans => LANG_ZH_HANS,
            Locale::ZhHant => LANG_ZH_HANT,
            Locale::Es => LANG_ES,
            Locale::PtBr => LANG_PT_BR,
        }
    }

    pub fn from_code(value: &str) -> Option<Self> {
        match value {
            "en" => Some(Locale::En),
            "ja" => Some(Locale::Ja),
            "zh-Hans" => Some(Locale::ZhHans),
            "zh-Hant" => Some(Locale::ZhHant),
            "es" => Some(Locale::Es),
            "pt-BR" => Some(Locale::PtBr),
            _ => None,
        }
    }
}

fn device_locale(tags: &[String]) -> Locale {
    let intl = Reflect::get(&js_sys::global(), &JsValue::from_str("Intl")).ok();
    let locale_ctor = intl
        .as_ref()
        .and_then(|v| Reflect::get(v, &JsValue::from_str("Locale")).ok())
        .and_then(|v| {
            if v.is_function() {
                Some(Function::from(v))
            } else {
                None
            }
        });

    for tag in tags {
        let Some(ctor) = &locale_ctor else {
            // Simple fallback if Intl.Locale is unavailable.
            let lower = tag.to_ascii_lowercase();
            let base = lower.split('-').next().unwrap_or("");
            match base {
                "en" => return Locale::En,
                "ja" => return Locale::Ja,
                "es" => return Locale::Es,
                "pt" => return Locale::PtBr,
                "zh" => {
                    if lower.contains("hant") {
                        return Locale::ZhHant;
                    }
                    if lower.contains("hans") {
                        return Locale::ZhHans;
                    }
                    if lower.contains("-tw") || lower.contains("-hk") || lower.contains("-mo") {
                        return Locale::ZhHant;
                    }
                    return Locale::ZhHans;
                }
                _ => continue,
            }
        };

        let args = Array::of1(&JsValue::from_str(tag));
        let Ok(parsed) = Reflect::construct(ctor, &args) else {
            continue;
        };
        let language = Reflect::get(&parsed, &JsValue::from_str("language"))
            .ok()
            .and_then(|v| v.as_string())
            .unwrap_or_default();
        let script = Reflect::get(&parsed, &JsValue::from_str("script"))
            .ok()
            .and_then(|v| v.as_string());
        let region = Reflect::get(&parsed, &JsValue::from_str("region"))
            .ok()
            .and_then(|v| v.as_string());

        match language.as_str() {
            "en" => return Locale::En,
            "ja" => return Locale::Ja,
            "es" => return Locale::Es,
            "pt" => return Locale::PtBr,
            "zh" => {
                if script.as_deref() == Some("Hant") {
                    return Locale::ZhHant;
                }
                if script.as_deref() == Some("Hans") {
                    return Locale::ZhHans;
                }
                if script.is_some() {
                    continue;
                }
                return if matches!(region.as_deref(), Some("TW" | "HK" | "MO")) {
                    Locale::ZhHant
                } else {
                    Locale::ZhHans
                };
            }
            _ => {}
        }
    }
    Locale::En
}

pub fn read_preference() -> Option<Locale> {
    let storage = web_sys::window()?.local_storage().ok()??;
    let raw = storage.get_item(LOCALE_KEY).ok()??;
    Locale::from_code(&raw)
}

pub fn resolve_locale() -> Locale {
    if let Some(pref) = read_preference() {
        return pref;
    }
    let Some(win) = web_sys::window() else {
        return Locale::En;
    };
    let nav = win.navigator();
    let langs = nav.languages();
    let mut tags = Vec::new();
    for i in 0..langs.length() {
        if let Some(s) = langs.get(i).as_string() {
            tags.push(s);
        }
    }
    if tags.is_empty() {
        if let Some(lang) = nav.language() {
            tags.push(lang);
        }
    }
    device_locale(&tags)
}

/// For embedded mode inside the main Rondclave app, prefer the app's active locale.
pub fn embedded_locale() -> Locale {
    let ui = crate::dom::ui();
    if ui.is_object() {
        let loc_prop = crate::dom::get(&ui, "locale");
        if loc_prop.is_function() {
            let f = Function::from(loc_prop);
            if let Ok(val) = f.call0(&ui) {
                if let Some(code) = val.as_string().and_then(|s| Locale::from_code(&s)) {
                    return code;
                }
            }
        } else if let Some(code) = loc_prop.as_string().and_then(|s| Locale::from_code(&s)) {
            return code;
        }
    }
    resolve_locale()
}

pub fn msg_for(lang: Locale, key: &str, values: &[(&str, &str)]) -> String {
    let Some(row) = lookup(key) else {
        return key.to_string();
    };
    let content = row.get(lang.column()).copied().unwrap_or(row[0]);
    if values.is_empty() {
        return content.to_string();
    }
    let mut out = String::with_capacity(content.len() + 16);
    let bytes = content.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'{' {
            let start = i + 1;
            if start < bytes.len() && bytes[start].is_ascii_alphabetic() {
                let mut end = start + 1;
                while end < bytes.len()
                    && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_')
                {
                    end += 1;
                }
                if end < bytes.len() && bytes[end] == b'}' {
                    let name = &content[start..end];
                    if let Some((_, val)) = values.iter().find(|(k, _)| *k == name) {
                        out.push_str(val);
                        i = end + 1;
                        continue;
                    }
                }
            }
        }
        let ch = content[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Expose `globalThis.rclvMuseSelectText` for `web/select.js` on standalone pages.
pub struct SelectTextGuard {
    _closure: Closure<dyn FnMut(JsValue) -> JsValue>,
}

impl SelectTextGuard {
    pub fn install(current_locale: Rc<RefCell<Locale>>) -> Self {
        let closure = Closure::wrap(Box::new(move |key: JsValue| -> JsValue {
            let Some(key) = key.as_string() else {
                return JsValue::UNDEFINED;
            };
            let lang = *current_locale.borrow();
            match select_text(lang.column(), &key) {
                Some(text) => JsValue::from_str(text),
                None => JsValue::UNDEFINED,
            }
        }) as Box<dyn FnMut(JsValue) -> JsValue>);
        let _ = Reflect::set(
            &js_sys::global(),
            &JsValue::from_str("rclvMuseSelectText"),
            closure.as_ref().unchecked_ref(),
        );
        Self { _closure: closure }
    }
}

impl Drop for SelectTextGuard {
    fn drop(&mut self) {
        let _ = Reflect::set(
            &js_sys::global(),
            &JsValue::from_str("rclvMuseSelectText"),
            &JsValue::UNDEFINED,
        );
    }
}

/// Listen for `storage` and `languagechange` on standalone Muse pages.
pub fn listen_standalone_locale(on_change: impl FnMut() + 'static) -> Vec<ListenerGuard> {
    let Some(win) = web_sys::window() else {
        return Vec::new();
    };
    let target: web_sys::EventTarget = win.clone().into();
    let cb = Rc::new(RefCell::new(on_change));
    let cb_storage = cb.clone();
    let storage_guard = ListenerGuard::new(target.clone(), "storage", move |ev| {
        if let Ok(sev) = ev.dyn_into::<web_sys::StorageEvent>() {
            let key = sev.key();
            if key.is_none() || key.as_deref() == Some(LOCALE_KEY) {
                (cb_storage.borrow_mut())();
            }
        }
    });
    let lang_guard = ListenerGuard::new(target, "languagechange", move |_| {
        (cb.borrow_mut())();
    });
    vec![storage_guard, lang_guard]
}
