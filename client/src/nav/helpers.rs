use js_sys::{Array, Function};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Animation, Element, EventTarget, HtmlDialogElement, HtmlElement};

use crate::dom;

thread_local! {
    static LISTENERS_SYM: js_sys::Symbol = js_sys::Symbol::for_("rondclave.listeners.v1");
}

pub fn is_truthy(val: &JsValue) -> bool {
    if val.is_null() || val.is_undefined() || val.is_falsy() {
        return false;
    }
    val.is_truthy()
}

pub fn el(tag: &str, class_name: &str, text: Option<&str>) -> HtmlElement {
    let elem = dom::document()
        .create_element(tag)
        .expect("create element")
        .unchecked_into::<HtmlElement>();
    if !class_name.is_empty() {
        elem.set_class_name(class_name);
    }
    if let Some(t) = text {
        elem.set_text_content(Some(t));
    }
    elem
}

pub fn focus_no_scroll(target: &Element) {
    if let Some(html) = target.dyn_ref::<HtmlElement>() {
        let opts = web_sys::FocusOptions::new();
        opts.set_prevent_scroll(true);
        let _ = html.focus_with_options(&opts);
    }
}

pub fn focus(target: &Element) {
    if let Some(html) = target.dyn_ref::<HtmlElement>() {
        let _ = html.focus();
    }
}

pub fn has_animate(target: &Element) -> bool {
    dom::get(target.as_ref(), "animate").is_function()
}

pub fn animate_el(target: &Element, frames: &Array, options: &JsValue) -> Option<Animation> {
    let func_val = dom::get(target.as_ref(), "animate");
    let func = func_val.dyn_ref::<Function>()?;
    let res = func.call2(target.as_ref(), frames.as_ref(), options).ok()?;
    res.dyn_into::<Animation>().ok()
}

pub fn cancel_js_animation(anim: &JsValue) {
    if is_truthy(anim) {
        dom::call(anim, "cancel", &[]);
    }
}

pub fn animation_finished(anim: &JsValue) -> bool {
    dom::get(anim, "playState").as_string().as_deref() == Some("finished")
}

pub fn optional_call(obj: &JsValue, name: &str, args: &[JsValue]) -> JsValue {
    if !obj.is_object() || obj.is_null() {
        return JsValue::UNDEFINED;
    }
    let func_val = dom::get(obj, name);
    let Some(func) = func_val.dyn_ref::<Function>() else {
        return JsValue::UNDEFINED;
    };
    let arr = Array::new_with_length(args.len() as u32);
    for (idx, arg) in args.iter().enumerate() {
        arr.set(idx as u32, arg.clone());
    }
    js_sys::Reflect::apply(func, obj, &arr).unwrap_or(JsValue::UNDEFINED)
}

pub fn media_matches(name: &str) -> bool {
    let mql = crate::runtime::read(name);
    dom::get(&mql, "matches").as_bool().unwrap_or(false)
}

pub fn dialog_is_open(elem: &Element) -> bool {
    elem.dyn_ref::<HtmlDialogElement>()
        .map(|d| d.open())
        .unwrap_or(false)
}

pub fn has_open_dialog() -> bool {
    dom::document()
        .query_selector("dialog[open]")
        .ok()
        .flatten()
        .is_some()
}

pub fn has_open_non_drawer_dialog() -> bool {
    dom::document()
        .query_selector("dialog[open]:not(#room-drawer)")
        .ok()
        .flatten()
        .is_some()
}

pub fn store_listener_on_target(target: &EventTarget, listener: &JsValue) {
    LISTENERS_SYM.with(|sym| {
        let key: &JsValue = sym.as_ref();
        let arr = match js_sys::Reflect::get(target.as_ref(), key) {
            Ok(val) if Array::is_array(&val) => val.unchecked_into::<Array>(),
            _ => {
                let fresh = Array::new();
                let _ = js_sys::Reflect::set(target.as_ref(), key, fresh.as_ref());
                fresh
            }
        };
        arr.push(listener);
    });
}

pub fn listen_capture(
    target: &EventTarget,
    event: &str,
    handler: impl FnMut(web_sys::Event) + 'static,
) {
    let closure = Closure::wrap(Box::new(handler) as Box<dyn FnMut(web_sys::Event)>);
    let js_fn = closure.into_js_value();
    if let Some(func) = js_fn.dyn_ref::<Function>() {
        let _ = target.add_event_listener_with_callback_and_bool(event, func, true);
        store_listener_on_target(target, &js_fn);
    }
}

pub fn set_onclick(target: &Element, handler: impl FnMut(web_sys::Event) + 'static) {
    let closure = Closure::wrap(Box::new(handler) as Box<dyn FnMut(web_sys::Event)>);
    let js_fn = closure.into_js_value();
    dom::set(target.as_ref(), "onclick", &js_fn);
}

pub fn set_oncancel(target: &Element, handler: impl FnMut(web_sys::Event) + 'static) {
    let closure = Closure::wrap(Box::new(handler) as Box<dyn FnMut(web_sys::Event)>);
    let js_fn = closure.into_js_value();
    dom::set(target.as_ref(), "oncancel", &js_fn);
}

pub fn set_onpointerdown(target: &Element, handler: impl FnMut(web_sys::Event) + 'static) {
    let closure = Closure::wrap(Box::new(handler) as Box<dyn FnMut(web_sys::Event)>);
    let js_fn = closure.into_js_value();
    dom::set(target.as_ref(), "onpointerdown", &js_fn);
}

pub fn set_style(target: &Element, prop: &str, value: &str) {
    if let Some(html) = target.dyn_ref::<HtmlElement>() {
        let _ = html.style().set_property(prop, value);
    }
}

pub fn remove_style(target: &Element, prop: &str) {
    if let Some(html) = target.dyn_ref::<HtmlElement>() {
        let _ = html.style().remove_property(prop);
    }
}

pub fn bump_page_version() {
    let v = crate::runtime::read("pageVersion").as_f64().unwrap_or(0.0) + 1.0;
    crate::runtime::write("pageVersion", &JsValue::from_f64(v));
}

pub fn js_string_or_empty(val: &JsValue) -> String {
    if is_truthy(val) {
        val.as_string().unwrap_or_default()
    } else {
        String::new()
    }
}
