use std::future::Future;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

use crate::dom::{self, call, get, set};
use crate::runtime;

pub fn is_object(v: &JsValue) -> bool {
    v.is_object() && !v.is_null()
}

pub fn strict_eq(a: &JsValue, b: &JsValue) -> bool {
    if let (Some(x), Some(y)) = (a.as_f64(), b.as_f64()) {
        return x == y;
    }
    js_sys::Object::is(a, b)
}

pub fn is_truthy(v: &JsValue) -> bool {
    v.is_truthy()
}

pub fn is_true_or_one(v: &JsValue) -> bool {
    v.as_bool() == Some(true) || v.as_f64() == Some(1.0)
}

pub fn is_non_empty_string(v: &JsValue) -> Option<String> {
    let s = v.as_string()?;
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

pub fn as_js_string(v: &JsValue) -> String {
    match crate::shell::js_string(v) {
        Ok(s) => s,
        Err(err) => wasm_bindgen::throw_val(err),
    }
}

pub fn get_str(obj: &JsValue, key: &str) -> String {
    as_js_string(&get(obj, key))
}

pub fn get_bool(obj: &JsValue, key: &str) -> bool {
    is_truthy(&get(obj, key))
}

pub fn is_array(v: &JsValue) -> bool {
    js_sys::Array::is_array(v)
}

pub fn to_array(v: &JsValue) -> Option<js_sys::Array> {
    if is_array(v) {
        Some(v.clone().unchecked_into())
    } else {
        None
    }
}

pub fn is_hex_64(v: &JsValue) -> bool {
    let Some(s) = v.as_string() else {
        return false;
    };
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub fn is_int_in(v: &JsValue, min: f64, max: f64) -> bool {
    let Some(n) = v.as_f64() else {
        return false;
    };
    n.is_finite() && n.fract() == 0.0 && n >= min && n <= max
}

pub fn throw_error(msg: &str) -> JsValue {
    js_sys::Error::new(msg).into()
}

pub fn json_stringify(v: &JsValue) -> String {
    js_sys::JSON::stringify(v)
        .map(|s| s.into())
        .unwrap_or_default()
}

pub fn array_includes(arr: &js_sys::Array, value: &JsValue) -> bool {
    for idx in 0..arr.length() {
        if strict_eq(&arr.get(idx), value) {
            return true;
        }
    }
    false
}

pub fn set_prop_hidden(el: &web_sys::Element, hidden: bool) {
    set(el.as_ref(), "hidden", &JsValue::from_bool(hidden));
}

pub fn get_prop_disabled(el: &web_sys::Element) -> bool {
    get_prop_bool(el, "disabled")
}

pub fn set_prop_disabled(el: &web_sys::Element, disabled: bool) {
    set(el.as_ref(), "disabled", &JsValue::from_bool(disabled));
}

pub fn set_prop_inert(el: &web_sys::Element, inert: bool) {
    set(el.as_ref(), "inert", &JsValue::from_bool(inert));
}

pub fn get_prop_bool(el: &web_sys::Element, prop: &str) -> bool {
    is_truthy(&get(el.as_ref(), prop))
}

pub fn get_value(el: &web_sys::Element) -> String {
    get_str(el.as_ref(), "value")
}

pub fn set_value(el: &web_sys::Element, value: &str) {
    set(el.as_ref(), "value", &JsValue::from_str(value));
}

pub fn set_text(el: &web_sys::Element, text: &str) {
    el.set_text_content(Some(text));
}

pub fn get_text(el: &web_sys::Element) -> String {
    el.text_content().unwrap_or_default()
}

pub fn get_data(el: &web_sys::Element, key: &str) -> Option<String> {
    let ds = get(el.as_ref(), "dataset");
    get(&ds, key).as_string()
}

pub fn set_data(el: &web_sys::Element, key: &str, value: &str) {
    let ds = get(el.as_ref(), "dataset");
    set(&ds, key, &JsValue::from_str(value));
}

pub fn replace_children_empty(el: &web_sys::Element) {
    call(el.as_ref(), "replaceChildren", &[]);
}

pub fn replace_children(el: &web_sys::Element, nodes: &[JsValue]) {
    call(el.as_ref(), "replaceChildren", nodes);
}

pub fn append_nodes(el: &web_sys::Element, nodes: &[JsValue]) {
    call(el.as_ref(), "append", nodes);
}

pub fn focus_no_scroll(el: &web_sys::Element) {
    let opts = runtime::obj(&[("preventScroll", JsValue::TRUE)]);
    call(el.as_ref(), "focus", &[opts]);
}

pub fn make_el(tag: &str, cls: &str, text: Option<&str>) -> web_sys::Element {
    let args: Vec<JsValue> = match text {
        Some(t) => vec![
            JsValue::from_str(tag),
            JsValue::from_str(cls),
            JsValue::from_str(t),
        ],
        None if !cls.is_empty() => vec![JsValue::from_str(tag), JsValue::from_str(cls)],
        None => vec![JsValue::from_str(tag)],
    };
    runtime::invoke("el", &args).unchecked_into()
}

pub fn set_ui_label_fn(node: &web_sys::Element, handler: impl FnMut() -> String + 'static) {
    let closure = Closure::wrap(Box::new(handler) as Box<dyn FnMut() -> String>);
    let js_fn = closure.into_js_value();
    runtime::invoke("setUiLabel", &[node.clone().into(), js_fn]);
}

pub fn set_ui_label_with_control(
    node: &web_sys::Element,
    handler: impl FnMut() -> String + 'static,
    control: &web_sys::Element,
) {
    let closure = Closure::wrap(Box::new(handler) as Box<dyn FnMut() -> String>);
    let js_fn = closure.into_js_value();
    runtime::invoke(
        "setUiLabel",
        &[node.clone().into(), js_fn, control.clone().into()],
    );
}

pub fn clear_ui_label(node: &web_sys::Element) {
    runtime::invoke("setUiLabel", &[node.clone().into(), JsValue::UNDEFINED]);
}

pub fn set_form_ink(
    node: &web_sys::Element,
    message: impl FnMut() -> String + 'static,
    mark: Option<&str>,
    accessible: Option<Box<dyn FnMut() -> String>>,
) {
    let msg_fn = Closure::wrap(Box::new(message) as Box<dyn FnMut() -> String>).into_js_value();
    let mark_val = match mark {
        Some(m) => JsValue::from_str(m),
        None => JsValue::UNDEFINED,
    };
    let mut args = vec![node.clone().into(), msg_fn, mark_val];
    if let Some(acc) = accessible {
        let acc_fn = Closure::wrap(acc).into_js_value();
        args.push(acc_fn);
    }
    runtime::invoke("setFormInk", &args);
}

pub fn ui_option(label: impl FnMut() -> String + 'static, value: &str) -> JsValue {
    let label_fn = Closure::wrap(Box::new(label) as Box<dyn FnMut() -> String>).into_js_value();
    runtime::invoke("uiOption", &[label_fn, JsValue::from_str(value)])
}

pub fn new_option(text: &str, value: &str) -> JsValue {
    let opt = web_sys::HtmlOptionElement::new_with_text_and_value(text, value)
        .expect("Option constructor should succeed");
    opt.into()
}

pub fn make_button(label: &str, cls: &str, handler: impl FnMut() + 'static) -> web_sys::Element {
    let cb = Closure::wrap(Box::new(handler) as Box<dyn FnMut()>).into_js_value();
    runtime::invoke(
        "button",
        &[JsValue::from_str(label), JsValue::from_str(cls), cb],
    )
    .unchecked_into()
}

pub fn make_button_async<F, Fut>(label: &str, cls: &str, mut handler: F) -> web_sys::Element
where
    F: FnMut(web_sys::Element) -> Fut + 'static,
    Fut: Future<Output = Result<(), JsValue>> + 'static,
{
    let btn = make_el("button", cls, Some(label));
    set(btn.as_ref(), "type", &JsValue::from_str("button"));
    let btn_ref = btn.clone();
    let cb = Closure::wrap(Box::new(move || {
        let fut = handler(btn_ref.clone());
        let b = btn_ref.clone();
        wasm_bindgen_futures::spawn_local(async move {
            run_with_button(Some(&b), fut).await;
        });
    }) as Box<dyn FnMut()>)
    .into_js_value();
    set(btn.as_ref(), "onclick", &cb);
    btn
}

pub fn set_onclick(el: &web_sys::Element, handler: impl FnMut(web_sys::Event) + 'static) {
    let cb = Closure::wrap(Box::new(handler) as Box<dyn FnMut(web_sys::Event)>).into_js_value();
    set(el.as_ref(), "onclick", &cb);
}

pub fn set_onchange(el: &web_sys::Element, handler: impl FnMut(web_sys::Event) + 'static) {
    let cb = Closure::wrap(Box::new(handler) as Box<dyn FnMut(web_sys::Event)>).into_js_value();
    set(el.as_ref(), "onchange", &cb);
}

pub fn set_oninput(el: &web_sys::Element, handler: impl FnMut(web_sys::Event) + 'static) {
    let cb = Closure::wrap(Box::new(handler) as Box<dyn FnMut(web_sys::Event)>).into_js_value();
    set(el.as_ref(), "oninput", &cb);
}

pub fn set_onsubmit(el: &web_sys::Element, handler: impl FnMut(web_sys::Event) + 'static) {
    let cb = Closure::wrap(Box::new(handler) as Box<dyn FnMut(web_sys::Event)>).into_js_value();
    set(el.as_ref(), "onsubmit", &cb);
}

pub fn set_ontoggle(el: &web_sys::Element, handler: impl FnMut(web_sys::Event) + 'static) {
    let cb = Closure::wrap(Box::new(handler) as Box<dyn FnMut(web_sys::Event)>).into_js_value();
    set(el.as_ref(), "ontoggle", &cb);
}

pub async fn run_with_button(
    btn: Option<&web_sys::Element>,
    fut: impl Future<Output = Result<(), JsValue>>,
) {
    let session = runtime::read("sessionVersion");
    if let Some(b) = btn {
        set_prop_disabled(b, true);
    }
    if let Err(err) = fut.await {
        if strict_eq(&runtime::read("sessionVersion"), &session) {
            let msg = runtime::invoke("explain", &[err]);
            runtime::invoke("notice", &[msg]);
        }
    }
    if let Some(b) = btn {
        set_prop_disabled(b, false);
    }
}

pub fn permission_label(permission: &str) -> String {
    let labels = runtime::read("permissionLabels");
    get_str(&labels, permission)
}

pub fn is_owner() -> bool {
    is_truthy(&runtime::invoke("isOwner", &[]))
}

pub fn settings_view_route() -> String {
    let view = runtime::read("settingsView");
    as_js_string(&call(&view, "route", &[]))
}

pub fn people_person() -> JsValue {
    let people = runtime::read("people");
    call(&people, "person", &[])
}

pub fn people_selected_view() -> String {
    let people = runtime::read("people");
    as_js_string(&call(&people, "selectedView", &[]))
}

pub fn is_document_hidden() -> bool {
    dom::document().hidden()
}

pub fn query_all(selector: &str) -> Vec<web_sys::Element> {
    let Ok(list) = dom::document().query_selector_all(selector) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(list.length() as usize);
    for idx in 0..list.length() {
        if let Some(node) = list.item(idx) {
            if let Ok(el) = node.dyn_into::<web_sys::Element>() {
                out.push(el);
            }
        }
    }
    out
}

pub fn notice(text: &str) {
    runtime::invoke("notice", &[JsValue::from_str(text)]);
}

pub fn scope_label(room: &JsValue) -> String {
    as_js_string(&runtime::invoke("scope", std::slice::from_ref(room)))
}

pub fn current_locale() -> String {
    as_js_string(&runtime::invoke("locale", &[]))
}
