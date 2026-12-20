use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

use crate::{dom, runtime};

pub(crate) fn el(tag: &str, cls: &str, text: Option<&str>) -> web_sys::Element {
    let element = dom::document()
        .create_element(tag)
        .expect("create element should succeed");
    if !cls.is_empty() {
        element.set_class_name(cls);
    }
    if let Some(txt) = text {
        element.set_text_content(Some(txt));
    }
    element
}

pub(crate) fn get_str(obj: &JsValue, key: &str) -> String {
    dom::get(obj, key).as_string().unwrap_or_default()
}

pub(crate) fn get_opt_str(obj: &JsValue, key: &str) -> Option<String> {
    dom::get(obj, key).as_string()
}

pub(crate) fn get_bool(obj: &JsValue, key: &str) -> bool {
    dom::get(obj, key).is_truthy()
}

pub(crate) fn is_owner() -> bool {
    runtime::invoke("isOwner", &[]).is_truthy()
}

pub(crate) fn strict_eq(a: &JsValue, b: &JsValue) -> bool {
    if a.is_null() && b.is_null() {
        return true;
    }
    if a.is_undefined() && b.is_undefined() {
        return true;
    }
    if let (Some(an), Some(bn)) = (a.as_f64(), b.as_f64()) {
        return an == bn;
    }
    js_sys::Object::is(a, b)
}

pub(crate) fn increment_global_u32(name: &str) -> f64 {
    let current = runtime::read(name).as_f64().unwrap_or(0.0);
    let next = current + 1.0;
    runtime::write(name, &JsValue::from_f64(next));
    next
}

pub(crate) fn set_inert(el: &web_sys::Element, inert: bool) {
    dom::set(el.as_ref(), "inert", &JsValue::from_bool(inert));
}

pub(crate) fn is_inert(el: &web_sys::Element) -> bool {
    dom::get(el.as_ref(), "inert").is_truthy()
}

pub(crate) fn set_hidden(el: &web_sys::Element, hidden: bool) {
    if let Some(html) = el.dyn_ref::<web_sys::HtmlElement>() {
        html.set_hidden(hidden);
    } else {
        dom::set(el.as_ref(), "hidden", &JsValue::from_bool(hidden));
    }
}

pub(crate) fn is_hidden(el: &web_sys::Element) -> bool {
    dom::get(el.as_ref(), "hidden").is_truthy()
}

pub(crate) fn input_value(el: &web_sys::Element) -> String {
    if let Some(input) = el.dyn_ref::<web_sys::HtmlInputElement>() {
        return input.value();
    }
    if let Some(select) = el.dyn_ref::<web_sys::HtmlSelectElement>() {
        return select.value();
    }
    if let Some(textarea) = el.dyn_ref::<web_sys::HtmlTextAreaElement>() {
        return textarea.value();
    }
    get_str(el.as_ref(), "value")
}

pub(crate) fn set_input_value(el: &web_sys::Element, val: &str) {
    if let Some(input) = el.dyn_ref::<web_sys::HtmlInputElement>() {
        input.set_value(val);
    } else if let Some(select) = el.dyn_ref::<web_sys::HtmlSelectElement>() {
        select.set_value(val);
    } else if let Some(textarea) = el.dyn_ref::<web_sys::HtmlTextAreaElement>() {
        textarea.set_value(val);
    } else {
        dom::set(el.as_ref(), "value", &JsValue::from_str(val));
    }
}

pub(crate) fn is_disabled(el: &web_sys::Element) -> bool {
    dom::get(el.as_ref(), "disabled").is_truthy()
}

pub(crate) fn set_disabled(el: &web_sys::Element, disabled: bool) {
    dom::set(el.as_ref(), "disabled", &JsValue::from_bool(disabled));
}

pub(crate) fn replace_children_empty(el: &web_sys::Element) {
    el.replace_children_with_node_0();
}

pub(crate) fn focus_prevent_scroll(el: &web_sys::Element) {
    if let Some(html) = el.dyn_ref::<web_sys::HtmlElement>() {
        let opts = web_sys::FocusOptions::new();
        opts.set_prevent_scroll(true);
        let _ = html.focus_with_options(&opts);
    }
}

pub(crate) fn focus_default(el: &web_sys::Element) {
    if let Some(html) = el.dyn_ref::<web_sys::HtmlElement>() {
        let _ = html.focus();
    }
}

pub(crate) fn scroll_into_view_block(el: &web_sys::Element, block: &str) {
    let opts = runtime::obj(&[("block", JsValue::from_str(block))]);
    let _ = dom::call(el.as_ref(), "scrollIntoView", &[opts]);
}

pub(crate) fn permission_label(permission: &str) -> String {
    let labels = runtime::read("permissionLabels");
    get_str(&labels, permission)
}

pub(crate) fn participant_name(person: &JsValue) -> String {
    runtime::invoke("participantName", std::slice::from_ref(person))
        .as_string()
        .unwrap_or_default()
}

pub(crate) fn public_id(person: &JsValue) -> String {
    runtime::invoke("publicID", std::slice::from_ref(person))
        .as_string()
        .unwrap_or_default()
}

pub(crate) fn person_label(person: &JsValue) -> String {
    format!(
        "{} (@{})",
        get_str(person, "display_name"),
        public_id(person)
    )
}

pub(crate) fn explain(error: &JsValue) -> String {
    runtime::invoke("explain", std::slice::from_ref(error))
        .as_string()
        .unwrap_or_default()
}

pub(crate) fn notice(msg: &str) {
    let _ = runtime::invoke("notice", &[JsValue::from_str(msg)]);
}

pub(crate) fn icon(id: &str) -> JsValue {
    runtime::invoke("icon", &[JsValue::from_str(id)])
}

pub(crate) fn set_ui_label_clear(node: &web_sys::Element) {
    let _ = runtime::invoke("setUiLabel", &[node.clone().into()]);
}

pub(crate) fn set_ui_label(node: &web_sys::Element, message: impl FnMut() -> String + 'static) {
    let mut message = message;
    let cb = Closure::wrap(
        Box::new(move || JsValue::from_str(&message())) as Box<dyn FnMut() -> JsValue>
    )
    .into_js_value();
    let _ = runtime::invoke("setUiLabel", &[node.clone().into(), cb]);
}

pub(crate) fn set_ui_label_with_controls(
    node: &web_sys::Element,
    message: impl FnMut() -> String + 'static,
    controls: &[JsValue],
) {
    let mut message = message;
    let cb = Closure::wrap(
        Box::new(move || JsValue::from_str(&message())) as Box<dyn FnMut() -> JsValue>
    )
    .into_js_value();
    let mut args = Vec::with_capacity(2 + controls.len());
    args.push(node.clone().into());
    args.push(cb);
    args.extend(controls.iter().cloned());
    let _ = runtime::invoke("setUiLabel", &args);
}

pub(crate) fn bind_ui_label(node: &web_sys::Element, apply: impl FnMut() + 'static) {
    let cb = Closure::wrap(Box::new(apply) as Box<dyn FnMut()>).into_js_value();
    let _ = runtime::invoke("bindUiLabel", &[node.clone().into(), cb]);
}

pub(crate) fn set_form_ink(
    node: &web_sys::Element,
    message: impl FnMut() -> String + 'static,
    mark: Option<&str>,
) {
    let mut message = message;
    let cb = Closure::wrap(
        Box::new(move || JsValue::from_str(&message())) as Box<dyn FnMut() -> JsValue>
    )
    .into_js_value();
    match mark {
        Some(m) => {
            let _ = runtime::invoke(
                "setFormInk",
                &[node.clone().into(), cb, JsValue::from_str(m)],
            );
        }
        None => {
            let _ = runtime::invoke("setFormInk", &[node.clone().into(), cb]);
        }
    }
}

pub(crate) fn ui_option(message: impl FnMut() -> String + 'static, value: &str) -> JsValue {
    let mut message = message;
    let cb = Closure::wrap(
        Box::new(move || JsValue::from_str(&message())) as Box<dyn FnMut() -> JsValue>
    )
    .into_js_value();
    runtime::invoke("uiOption", &[cb, JsValue::from_str(value)])
}

pub(crate) fn make_button(
    label: &str,
    cls: &str,
    on_click: impl FnMut() -> JsValue + 'static,
) -> web_sys::Element {
    let cb = Closure::wrap(Box::new(on_click) as Box<dyn FnMut() -> JsValue>).into_js_value();
    runtime::invoke(
        "button",
        &[JsValue::from_str(label), JsValue::from_str(cls), cb],
    )
    .unchecked_into()
}

pub(crate) fn ink_motion(node: &web_sys::Element, frames: JsValue, duration: f64) {
    let _ = runtime::invoke(
        "inkMotion",
        &[node.clone().into(), frames, JsValue::from_f64(duration)],
    );
}

pub(crate) fn is_valid_agent_id(value: &str) -> bool {
    let len = value.len();
    (1..=48).contains(&len)
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

pub(crate) fn is_hex64(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(crate) fn request_animation_frame_once(callback: impl FnOnce() + 'static) {
    let Some(window) = web_sys::window() else {
        return;
    };
    type RafSlot = Rc<RefCell<Option<Closure<dyn FnMut()>>>>;
    let slot: RafSlot = Rc::new(RefCell::new(None));
    let slot_cb = slot.clone();
    let mut cb_opt = Some(callback);
    let closure = Closure::wrap(Box::new(move || {
        if let Some(cb) = cb_opt.take() {
            cb();
        }
        let _ = slot_cb.borrow_mut().take();
    }) as Box<dyn FnMut()>);
    let _ = window.request_animation_frame(closure.as_ref().unchecked_ref());
    *slot.borrow_mut() = Some(closure);
}

pub(crate) fn js_error(message: &str) -> JsValue {
    js_sys::Error::new(message).into()
}

pub(crate) fn is_conflict_error(error: &JsValue) -> bool {
    get_str(error, "code") == "CONFLICT"
}

pub(crate) fn error_status(error: &JsValue) -> Option<f64> {
    dom::get(error, "status").as_f64()
}

pub(crate) fn promise_void<F>(fut: F) -> js_sys::Promise
where
    F: std::future::Future<Output = ()> + 'static,
{
    wasm_bindgen_futures::future_to_promise(async move {
        fut.await;
        Ok(JsValue::UNDEFINED)
    })
}

pub(crate) fn run_with_button<F>(
    fut_factory: F,
    button: Option<web_sys::Element>,
) -> js_sys::Promise
where
    F: FnOnce() -> js_sys::Promise + 'static,
{
    let cb = Closure::once_into_js(move || -> JsValue { fut_factory().into() });
    let btn_arg = button.map(JsValue::from).unwrap_or(JsValue::UNDEFINED);
    match runtime::try_invoke("run", &[cb, btn_arg]) {
        Ok(val) => js_sys::Promise::resolve(&val),
        Err(err) => js_sys::Promise::reject(&err),
    }
}

pub(crate) fn append_node(parent: &web_sys::Element, child: &web_sys::Node) {
    let _ = parent.append_child(child);
}
