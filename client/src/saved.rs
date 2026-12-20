mod lists;
mod security;
mod switcher;

use crate::{dom, runtime};
use std::cell::RefCell;
use std::collections::HashMap;
use std::future::Future;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;

type StaticThunk = Closure<dyn FnMut() -> JsValue>;

thread_local! {
    static STATIC_THUNKS: RefCell<HashMap<&'static str, StaticThunk>> =
        RefCell::new(HashMap::new());
}

#[wasm_bindgen(js_name = "initSavedControls")]
pub fn init_saved_controls() {
    lists::init_list_controls();
    switcher::init_switcher_controls();
    security::init_security_controls();
}

pub(crate) fn is_truthy(v: &JsValue) -> bool {
    v.is_truthy()
}

pub(crate) fn is_nullish(v: &JsValue) -> bool {
    v.is_null() || v.is_undefined()
}

pub(crate) fn js_string(v: &JsValue) -> String {
    if is_nullish(v) {
        return String::new();
    }
    if let Some(s) = v.as_string() {
        return s;
    }
    if let Some(string_fn) = dom::get(&js_sys::global(), "String").dyn_ref::<js_sys::Function>() {
        if let Ok(converted) =
            js_sys::Reflect::apply(string_fn, &JsValue::UNDEFINED, &js_sys::Array::of1(v))
        {
            if let Some(s) = converted.as_string() {
                return s;
            }
        }
    }
    String::new()
}

pub(crate) fn js_num(v: &JsValue) -> f64 {
    v.as_f64().unwrap_or(0.0)
}

pub(crate) fn read_num(name: &str) -> f64 {
    js_num(&runtime::read(name))
}

pub(crate) fn next_version(name: &str) -> f64 {
    let next = read_num(name) + 1.0;
    runtime::write(name, &JsValue::from_f64(next));
    next
}

pub(crate) fn js_error(message: &str) -> JsValue {
    js_sys::Error::new(message).into()
}

pub(crate) fn has_me() -> bool {
    is_truthy(&runtime::read("me"))
}

pub(crate) fn chat_shell_page() -> String {
    let shell = runtime::read("chatShell");
    dom::call(&shell, "page", &[])
        .as_string()
        .unwrap_or_default()
}

pub(crate) fn settings_route() -> String {
    let view = runtime::read("settingsView");
    dom::call(&view, "route", &[])
        .as_string()
        .unwrap_or_default()
}

pub(crate) fn static_thunk(key: &'static str) -> JsValue {
    STATIC_THUNKS.with(|map| {
        let mut map = map.borrow_mut();
        let entry = map.entry(key).or_insert_with(|| {
            Closure::wrap(Box::new(move || {
                if key.is_empty() {
                    JsValue::from_str("")
                } else {
                    JsValue::from_str(&dom::t(key))
                }
            }) as Box<dyn FnMut() -> JsValue>)
        });
        entry.as_ref().clone()
    })
}

pub(crate) fn el(tag: &str, cls: &str, text: Option<&str>) -> web_sys::Element {
    let node = dom::document()
        .create_element(tag)
        .expect("createElement should succeed");
    if !cls.is_empty() {
        node.set_class_name(cls);
    }
    if let Some(t) = text {
        node.set_text_content(Some(t));
    }
    node
}

pub(crate) fn button_sync(
    label: &str,
    cls: &str,
    mut handler: impl FnMut(web_sys::HtmlButtonElement) + 'static,
) -> web_sys::HtmlButtonElement {
    let btn: web_sys::HtmlButtonElement =
        el("button", cls, (!label.is_empty()).then_some(label)).unchecked_into();
    btn.set_type("button");
    let btn_clone = btn.clone();
    dom::listen(btn.as_ref(), "click", move |_| {
        let session = read_num("sessionVersion");
        btn_clone.set_disabled(true);
        let caught = catch_sync(|| handler(btn_clone.clone()));
        if let Err(err) = caught {
            if read_num("sessionVersion") == session {
                let msg = explain(&err);
                runtime::invoke("notice", &[msg.into()]);
            }
        }
        btn_clone.set_disabled(false);
    });
    btn
}

fn catch_sync(f: impl FnOnce()) -> Result<(), JsValue> {
    f();
    Ok(())
}

pub(crate) fn button_async<F>(
    label: &str,
    cls: &str,
    mut handler: impl FnMut(web_sys::HtmlButtonElement) -> F + 'static,
) -> web_sys::HtmlButtonElement
where
    F: Future<Output = Result<(), JsValue>> + 'static,
{
    let btn: web_sys::HtmlButtonElement =
        el("button", cls, (!label.is_empty()).then_some(label)).unchecked_into();
    btn.set_type("button");
    let btn_clone = btn.clone();
    dom::listen(btn.as_ref(), "click", move |_| {
        let b = btn_clone.clone();
        let fut = handler(b.clone());
        spawn_local(run_with_button(Some(b), fut));
    });
    btn
}

pub(crate) async fn run_with_button<F>(btn: Option<web_sys::HtmlButtonElement>, fut: F)
where
    F: Future<Output = Result<(), JsValue>>,
{
    let session = read_num("sessionVersion");
    if let Some(ref b) = btn {
        b.set_disabled(true);
    }
    let result = fut.await;
    if let Err(err) = result {
        if read_num("sessionVersion") == session {
            let msg = explain(&err);
            runtime::invoke("notice", &[msg.into()]);
        }
    }
    if let Some(ref b) = btn {
        b.set_disabled(false);
    }
}

pub(crate) fn icon(name: &str) -> web_sys::Element {
    runtime::invoke("icon", &[JsValue::from_str(name)]).unchecked_into()
}

pub(crate) fn deleted_account_badge() -> web_sys::Element {
    runtime::invoke("deletedAccountBadge", &[]).unchecked_into()
}

pub(crate) fn public_id(person: &JsValue) -> String {
    js_string(&runtime::invoke("publicID", std::slice::from_ref(person)))
}

pub(crate) fn explain(err: &JsValue) -> String {
    js_string(&runtime::invoke("explain", std::slice::from_ref(err)))
}

pub(crate) fn format_number(value: &JsValue) -> JsValue {
    runtime::invoke("number", std::slice::from_ref(value))
}

pub(crate) fn quantity(key: &str, count: u32) -> String {
    js_string(&runtime::invoke(
        "quantity",
        &[JsValue::from_str(key), JsValue::from_f64(count as f64)],
    ))
}

pub(crate) fn format_stamp(date_value: &JsValue) -> String {
    let date = js_sys::Date::new(date_value);
    let stamp = runtime::read("stamp");
    js_string(&dom::call(&stamp, "format", &[date.into()]))
}

pub(crate) fn format_time_label(seconds: &JsValue) -> String {
    let ms = js_num(seconds) * 1000.0;
    format_stamp(&JsValue::from_f64(ms))
}

pub(crate) fn collapse_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_ws = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !out.is_empty() {
                in_ws = true;
            }
        } else {
            if in_ws {
                out.push(' ');
                in_ws = false;
            }
            out.push(ch);
        }
    }
    out
}

pub(crate) fn message_snippet(msg: &JsValue, quote_fallback: bool) -> String {
    let body = js_string(&dom::get(msg, "body"));
    let collapsed = collapse_whitespace(&body);
    if !collapsed.is_empty() {
        return collapsed;
    }
    let attachments = dom::get(msg, "attachments");
    if js_sys::Array::is_array(&attachments) {
        let first = js_sys::Array::from(&attachments).get(0);
        let name = dom::get(&first, "name");
        if is_truthy(&name) {
            return js_string(&name);
        }
    }
    if quote_fallback
        && (is_truthy(&dom::get(msg, "quote_of")) || is_truthy(&dom::get(msg, "reply_to")))
    {
        return dom::t("message.quotedPost");
    }
    dom::tr("message.numbered", &[("number", dom::get(msg, "seq"))])
}

pub(crate) fn find_room(room_id: &JsValue) -> Option<JsValue> {
    let rooms = runtime::read("rooms");
    if !js_sys::Array::is_array(&rooms) {
        return None;
    }
    let arr = js_sys::Array::from(&rooms);
    arr.iter()
        .find(|item| js_sys::Object::is(&dom::get(item, "id"), room_id))
}

pub(crate) fn array_or_empty(value: &JsValue) -> js_sys::Array {
    if js_sys::Array::is_array(value) {
        value.clone().unchecked_into()
    } else {
        js_sys::Array::new()
    }
}

pub(crate) fn assign_object(target: &JsValue, source: &JsValue) {
    if let (Some(t), Some(s)) = (
        target.dyn_ref::<js_sys::Object>(),
        source.dyn_ref::<js_sys::Object>(),
    ) {
        let _ = js_sys::Object::assign(t, s);
    }
}

pub(crate) async fn api_call(op: &str, args: Option<JsValue>) -> Result<JsValue, JsValue> {
    match args {
        Some(data) => runtime::request("api", &[JsValue::from_str(op), data]).await,
        None => runtime::request("api", &[JsValue::from_str(op)]).await,
    }
}

pub(crate) fn set_data(el: &web_sys::Element, key: &str, value: &str) {
    if let Some(html) = el.dyn_ref::<web_sys::HtmlElement>() {
        let _ = html.dataset().set(key, value);
    }
}

pub(crate) fn append_nodes(parent: &web_sys::Element, nodes: &[&web_sys::Node]) {
    let args = js_sys::Array::new_with_length(nodes.len() as u32);
    for (idx, node) in nodes.iter().enumerate() {
        args.set(idx as u32, (*node).clone().into());
    }
    if let Some(append_fn) = dom::get(parent.as_ref(), "append").dyn_ref::<js_sys::Function>() {
        let _ = js_sys::Reflect::apply(append_fn, parent.as_ref(), &args);
    }
}

pub(crate) fn replace_children(parent: &web_sys::Element, nodes: &[web_sys::Node]) {
    let args = js_sys::Array::new_with_length(nodes.len() as u32);
    for (idx, node) in nodes.iter().enumerate() {
        args.set(idx as u32, node.clone().into());
    }
    if let Some(rc_fn) = dom::get(parent.as_ref(), "replaceChildren").dyn_ref::<js_sys::Function>()
    {
        let _ = js_sys::Reflect::apply(rc_fn, parent.as_ref(), &args);
    }
}

pub(crate) fn focus_no_scroll(el: &web_sys::Element) {
    if let Some(html) = el.dyn_ref::<web_sys::HtmlElement>() {
        let opts = web_sys::FocusOptions::new();
        opts.set_prevent_scroll(true);
        let _ = html.focus_with_options(&opts);
    }
}

pub(crate) fn focus_js_no_scroll(target: &JsValue) {
    if let Some(el) = target.dyn_ref::<web_sys::Element>() {
        focus_no_scroll(el);
    }
}

pub(crate) fn slice_last_utf16(value: &str, count: usize) -> String {
    let units: Vec<u16> = value.encode_utf16().collect();
    if units.len() <= count {
        return value.to_string();
    }
    String::from_utf16_lossy(&units[units.len() - count..])
}
