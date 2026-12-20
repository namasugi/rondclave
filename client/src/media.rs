mod thumbnail;
mod viewer;

use std::cell::RefCell;

use js_sys::{Object, Promise};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;

use viewer::Showing;

struct MediaState {
    thumbnail_queue: Promise,
    showing: Option<Showing>,
    handle: Option<JsValue>,
    pagehide_attached: bool,
}

impl MediaState {
    fn new() -> Self {
        Self {
            thumbnail_queue: Promise::resolve(&JsValue::UNDEFINED),
            showing: None,
            handle: None,
            pagehide_attached: false,
        }
    }
}

thread_local! {
    static STATE: RefCell<MediaState> = RefCell::new(MediaState::new());
}

pub(crate) const MAX_FILE_BYTES: f64 = 20.0 * 1024.0 * 1024.0;
pub(crate) const MAX_THUMB_BYTES: u32 = 32_768;

pub(crate) fn is_image_type(mime: &str) -> bool {
    matches!(
        mime,
        "image/png" | "image/jpeg" | "image/webp" | "image/gif"
    )
}

pub(crate) fn t(key: &str, fallback: &str) -> String {
    let val = crate::dom::t(key);
    if val == key {
        fallback.to_string()
    } else {
        val
    }
}

pub(crate) fn tr(key: &str, fallback: &str, args: &[(&str, JsValue)]) -> String {
    let val = crate::dom::tr(key, args);
    if val == key {
        fallback.to_string()
    } else {
        val
    }
}

pub(crate) fn language() -> String {
    let ui = crate::dom::ui();
    if !ui.is_null() && !ui.is_undefined() {
        let loc = crate::dom::call(&ui, "locale", &[]);
        if let Some(s) = loc.as_string() {
            if !s.is_empty() {
                return s;
            }
        }
    }
    if let Some(doc_el) = crate::dom::document().document_element() {
        if let Some(lang) = doc_el.get_attribute("lang") {
            if !lang.is_empty() {
                return lang;
            }
        }
    }
    "ja".to_string()
}

pub(crate) fn sanitize_name(raw: &str) -> String {
    let base = if raw.is_empty() { "image" } else { raw };
    base.chars()
        .map(|c| match c {
            '\u{0000}'..='\u{001f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}'
            | '/'
            | '\\' => '_',
            _ => c,
        })
        .collect()
}

fn ensure_pagehide_listener() {
    let should_attach = STATE.with(|state| {
        let mut st = state.borrow_mut();
        if st.pagehide_attached {
            false
        } else {
            st.pagehide_attached = true;
            true
        }
    });
    if should_attach {
        if let Some(win) = web_sys::window() {
            let target: &web_sys::EventTarget = win.as_ref();
            crate::dom::listen(target, "pagehide", |_ev| {
                close();
            });
        }
    }
}

pub(crate) fn close() {
    let showing = STATE.with(|state| state.borrow_mut().showing.take());
    if let Some(s) = showing {
        s.close();
    }
}

#[wasm_bindgen(js_name = "createMedia")]
pub fn create_media() -> JsValue {
    ensure_pagehide_listener();
    if let Some(existing) = STATE.with(|state| state.borrow().handle.clone()) {
        return existing;
    }

    let obj = Object::new();

    let thumb_fn = Closure::wrap(Box::new(|file: JsValue, bytes: JsValue| -> Promise {
        thumbnail::thumbnail(file, bytes)
    }) as Box<dyn FnMut(JsValue, JsValue) -> Promise>);
    crate::dom::set(&obj, "thumbnail", thumb_fn.as_ref());
    let _ = thumb_fn.into_js_value();

    let open_fn = Closure::wrap(Box::new(|opts: JsValue| {
        viewer::open(opts);
    }) as Box<dyn FnMut(JsValue)>);
    crate::dom::set(&obj, "open", open_fn.as_ref());
    let _ = open_fn.into_js_value();

    let close_fn = Closure::wrap(Box::new(|| {
        close();
    }) as Box<dyn FnMut()>);
    crate::dom::set(&obj, "close", close_fn.as_ref());
    let _ = close_fn.into_js_value();

    let frozen: JsValue = Object::freeze(&obj).into();
    STATE.with(|state| {
        state.borrow_mut().handle = Some(frozen.clone());
    });
    frozen
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_name_replaces_controls_bidi_and_slashes() {
        assert_eq!(sanitize_name(""), "image");
        assert_eq!(sanitize_name("旅.png"), "旅.png");
        assert_eq!(
            sanitize_name("a/b\\c\0\x1f\u{202e}d\u{2066}e"),
            "a_b_c___d_e"
        );
    }

    #[test]
    fn image_types_match_exact_set() {
        assert!(is_image_type("image/png"));
        assert!(is_image_type("image/jpeg"));
        assert!(is_image_type("image/webp"));
        assert!(is_image_type("image/gif"));
        assert!(!is_image_type("image/jpg"));
        assert!(!is_image_type("image/svg+xml"));
    }
}
