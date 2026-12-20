mod account;
mod avatar;
mod participants;
mod portraits;

use crate::{dom, runtime};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

pub(crate) use avatar::has_pending_avatar;
pub use avatar::update_profile_form;
pub use portraits::{set_profile, sync_profiles};

thread_local! {
    static UI_LABEL_CB_SYM: js_sys::Symbol = js_sys::Symbol::for_("rondclave.profile.uiLabelCb.v1");
}

#[wasm_bindgen(js_name = initProfile)]
pub fn init_profile() {
    avatar::init_avatar();
    account::init_account();
}

pub(crate) fn is_sha256_hex(val: &JsValue) -> bool {
    let Some(s) = val.as_string() else {
        return false;
    };
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(crate) fn is_strict_eq(a: &JsValue, b: &JsValue) -> bool {
    if a.is_null() && b.is_null() {
        return true;
    }
    if a.is_undefined() && b.is_undefined() {
        return true;
    }
    if let (Some(na), Some(nb)) = (a.as_f64(), b.as_f64()) {
        return na == nb;
    }
    if let (Some(sa), Some(sb)) = (a.as_string(), b.as_string()) {
        return sa == sb;
    }
    if let (Some(ba), Some(bb)) = (a.as_bool(), b.as_bool()) {
        return ba == bb;
    }
    js_sys::Object::is(a, b)
}

pub(crate) fn js_f64_or_zero(val: &JsValue) -> f64 {
    val.as_f64().unwrap_or(0.0)
}

pub(crate) fn bump_global_counter(name: &str) -> f64 {
    let next = js_f64_or_zero(&runtime::read(name)) + 1.0;
    runtime::write(name, &JsValue::from_f64(next));
    next
}

pub(crate) fn el(tag: &str, cls: &str) -> web_sys::Element {
    let element = dom::document()
        .create_element(tag)
        .expect("create element should succeed");
    if !cls.is_empty() {
        element.set_class_name(cls);
    }
    element
}

pub(crate) fn query_all(selector: &str) -> Vec<web_sys::Element> {
    let Ok(list) = dom::document().query_selector_all(selector) else {
        return Vec::new();
    };
    let len = list.length();
    let mut out = Vec::with_capacity(len as usize);
    for i in 0..len {
        if let Some(node) = list.item(i) {
            if let Ok(el) = node.dyn_into::<web_sys::Element>() {
                out.push(el);
            }
        }
    }
    out
}

pub(crate) fn focus_no_scroll(el: &web_sys::Element) {
    if let Ok(html) = el.clone().dyn_into::<web_sys::HtmlElement>() {
        let opts = web_sys::FocusOptions::new();
        opts.set_prevent_scroll(true);
        let _ = html.focus_with_options(&opts);
    }
}

pub(crate) fn focus_plain(el: &web_sys::Element) {
    if let Ok(html) = el.clone().dyn_into::<web_sys::HtmlElement>() {
        let _ = html.focus();
    }
}

pub(crate) fn is_hidden(el: &web_sys::Element) -> bool {
    dom::get(el.as_ref(), "hidden").is_truthy()
}

pub(crate) fn set_hidden(el: &web_sys::Element, hidden: bool) {
    dom::set(el.as_ref(), "hidden", &JsValue::from_bool(hidden));
}

pub(crate) fn is_disabled(el: &web_sys::Element) -> bool {
    dom::get(el.as_ref(), "disabled").is_truthy()
}

pub(crate) fn set_disabled(el: &web_sys::Element, disabled: bool) {
    dom::set(el.as_ref(), "disabled", &JsValue::from_bool(disabled));
}

pub(crate) fn is_inert(el: &web_sys::Element) -> bool {
    dom::get(el.as_ref(), "inert").is_truthy()
}

pub(crate) fn set_inert(el: &web_sys::Element, inert: bool) {
    dom::set(el.as_ref(), "inert", &JsValue::from_bool(inert));
}

pub(crate) fn set_ui_label_clear(node: &web_sys::Element) {
    UI_LABEL_CB_SYM.with(|sym| {
        let _ = js_sys::Reflect::set(node.as_ref(), sym.as_ref(), &JsValue::UNDEFINED);
    });
    runtime::invoke("setUiLabel", &[node.clone().into()]);
}

pub(crate) fn set_ui_label(node: &web_sys::Element, message: impl FnMut() -> String + 'static) {
    let mut message = message;
    let closure = Closure::wrap(
        Box::new(move || JsValue::from_str(&message())) as Box<dyn FnMut() -> JsValue>
    );
    let cb = closure.into_js_value();
    UI_LABEL_CB_SYM.with(|sym| {
        let _ = js_sys::Reflect::set(node.as_ref(), sym.as_ref(), &cb);
    });
    runtime::invoke("setUiLabel", &[node.clone().into(), cb]);
}

pub(crate) fn listen_with_options(
    target: &web_sys::EventTarget,
    event: &str,
    passive: bool,
    handler: impl FnMut(web_sys::Event) + 'static,
) {
    let closure = Closure::wrap(Box::new(handler) as Box<dyn FnMut(web_sys::Event)>);
    let js_fn = closure.into_js_value();
    if let Some(func) = js_fn.dyn_ref::<js_sys::Function>() {
        let opts = web_sys::AddEventListenerOptions::new();
        opts.set_passive(passive);
        let _ = target
            .add_event_listener_with_callback_and_add_event_listener_options(event, func, &opts);
        let sym = js_sys::Symbol::for_("rondclave.listeners.v1");
        let arr = match js_sys::Reflect::get(target.as_ref(), sym.as_ref()) {
            Ok(val) if js_sys::Array::is_array(&val) => val.unchecked_into::<js_sys::Array>(),
            _ => {
                let fresh = js_sys::Array::new();
                let _ = js_sys::Reflect::set(target.as_ref(), sym.as_ref(), fresh.as_ref());
                fresh
            }
        };
        arr.push(&js_fn);
    }
}

pub(crate) fn profiles_map() -> Option<js_sys::Map> {
    runtime::read("profiles").dyn_into::<js_sys::Map>().ok()
}

pub(crate) fn avatar_types_has(mime: &JsValue) -> bool {
    let types = runtime::read("avatarTypes");
    dom::call(&types, "has", std::slice::from_ref(mime)).is_truthy()
}

pub(crate) fn release_url(url: &JsValue) {
    if !url.is_undefined() && !url.is_null() {
        runtime::invoke("release", std::slice::from_ref(url));
    }
}

pub(crate) fn object_url(blob: &JsValue) -> JsValue {
    runtime::invoke("objectURL", std::slice::from_ref(blob))
}

pub(crate) fn swallow_promise(promise: js_sys::Promise) {
    wasm_bindgen_futures::spawn_local(async move {
        let _ = wasm_bindgen_futures::JsFuture::from(promise).await;
    });
}
