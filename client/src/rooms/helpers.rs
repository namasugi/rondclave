use std::cell::{Cell, RefCell};
use std::rc::Rc;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

use crate::dom;
use crate::runtime;

thread_local! {
    static OWNED_CLOSURES_SYM: js_sys::Symbol = js_sys::Symbol::for_("rondclave.rooms.closures.v1");
}

pub fn window() -> web_sys::Window {
    web_sys::window().expect("window should exist")
}

pub fn document() -> web_sys::Document {
    dom::document()
}

pub fn el(tag: &str, cls: &str, text: Option<&str>) -> web_sys::Element {
    let element = document()
        .create_element(tag)
        .expect("createElement should succeed");
    if !cls.is_empty() {
        element.set_class_name(cls);
    }
    if let Some(t) = text {
        element.set_text_content(Some(t));
    }
    element
}

/// Keep a closure alive for the lifetime of a DOM node or EventTarget without
/// leaking it via `Closure::forget`.
pub fn store_on_target(target: &JsValue, value: &JsValue) {
    OWNED_CLOSURES_SYM.with(|sym| {
        let key: &JsValue = sym.as_ref();
        let arr = match js_sys::Reflect::get(target, key) {
            Ok(val) if js_sys::Array::is_array(&val) => val.unchecked_into::<js_sys::Array>(),
            _ => {
                let fresh = js_sys::Array::new();
                let _ = js_sys::Reflect::set(target, key, fresh.as_ref());
                fresh
            }
        };
        arr.push(value);
    });
}

pub fn listen_opt(
    target: &web_sys::EventTarget,
    event: &str,
    capture: bool,
    passive: bool,
    handler: impl FnMut(web_sys::Event) + 'static,
) {
    let closure = Closure::wrap(Box::new(handler) as Box<dyn FnMut(web_sys::Event)>);
    let js_fn = closure.into_js_value();
    if let Some(func) = js_fn.dyn_ref::<js_sys::Function>() {
        let opts = web_sys::AddEventListenerOptions::new();
        opts.set_capture(capture);
        if passive {
            opts.set_passive(true);
        }
        let _ = target
            .add_event_listener_with_callback_and_add_event_listener_options(event, func, &opts);
        store_on_target(target.as_ref(), &js_fn);
    }
}

pub fn listen(
    target: &web_sys::EventTarget,
    event: &str,
    handler: impl FnMut(web_sys::Event) + 'static,
) {
    dom::listen(target, event, handler);
}

pub fn set_on_event(
    target: &web_sys::Element,
    event: &str,
    handler: impl FnMut(web_sys::Event) + 'static,
) {
    let closure = Closure::wrap(Box::new(handler) as Box<dyn FnMut(web_sys::Event)>);
    let js_fn = closure.into_js_value();
    if let Some(func) = js_fn.dyn_ref::<js_sys::Function>() {
        let prop = format!("on{event}");
        dom::set(target.as_ref(), &prop, func.as_ref());
        store_on_target(target.as_ref(), &js_fn);
    }
}

fn js_set_timeout(cb: &js_sys::Function, timeout_ms: i32) -> Result<JsValue, JsValue> {
    let win: JsValue = window().into();
    let func_val = js_sys::Reflect::get(&win, &JsValue::from_str("setTimeout"))?;
    let func = func_val
        .dyn_ref::<js_sys::Function>()
        .ok_or_else(|| JsValue::from(js_sys::TypeError::new("setTimeout is not a function")))?;
    func.call2(&win, cb.as_ref(), &JsValue::from_f64(timeout_ms as f64))
}

fn js_clear_timeout(handle: &JsValue) {
    if handle.is_undefined() || handle.is_null() {
        return;
    }
    let win: JsValue = window().into();
    if let Ok(func_val) = js_sys::Reflect::get(&win, &JsValue::from_str("clearTimeout")) {
        if let Some(func) = func_val.dyn_ref::<js_sys::Function>() {
            let _ = func.call1(&win, handle);
        }
    }
}

/// Owned one-shot timeout handle that drops its closure on cancel or firing.
type TimeoutSlot = Rc<RefCell<Option<Closure<dyn FnMut()>>>>;

pub struct TimeoutHandle {
    id: JsValue,
    cancelled: Rc<Cell<bool>>,
    running: Rc<Cell<bool>>,
    _closure: TimeoutSlot,
}

impl TimeoutHandle {
    pub fn cancel(self) {
        self.cancelled.set(true);
        js_clear_timeout(&self.id);
        // Never drop the active closure synchronously while its callback is running.
        let old = if self.running.get() {
            None
        } else {
            self._closure
                .try_borrow_mut()
                .ok()
                .and_then(|mut g| g.take())
        };
        drop(old);
    }
}

pub fn set_timeout(ms: i32, mut handler: impl FnMut() + 'static) -> TimeoutHandle {
    let slot: TimeoutSlot = Rc::new(RefCell::new(None));
    let cancelled = Rc::new(Cell::new(false));
    let running = Rc::new(Cell::new(false));
    let slot_cb = slot.clone();
    let cancelled_cb = cancelled.clone();
    let running_cb = running.clone();
    let closure = Closure::wrap(Box::new(move || {
        if cancelled_cb.get() {
            let old = slot_cb.try_borrow_mut().ok().and_then(|mut g| g.take());
            drop(old);
            return;
        }
        cancelled_cb.set(true);
        running_cb.set(true);
        handler();
        running_cb.set(false);
        // Release after returning so we never hold a borrow while dropping the closure.
        let old = slot_cb.try_borrow_mut().ok().and_then(|mut g| g.take());
        drop(old);
    }) as Box<dyn FnMut()>);
    let id = match js_set_timeout(closure.as_ref().unchecked_ref(), ms) {
        Ok(val) => {
            if !cancelled.get() {
                if let Ok(mut g) = slot.try_borrow_mut() {
                    *g = Some(closure);
                }
            }
            val
        }
        Err(_) => {
            cancelled.set(true);
            drop(closure);
            JsValue::UNDEFINED
        }
    };
    TimeoutHandle {
        id,
        cancelled,
        running,
        _closure: slot,
    }
}

pub fn make_fn0(handler: impl FnMut() + 'static) -> JsValue {
    Closure::wrap(Box::new(handler) as Box<dyn FnMut()>).into_js_value()
}

pub fn make_fn0_ret(handler: impl FnMut() -> JsValue + 'static) -> JsValue {
    Closure::wrap(Box::new(handler) as Box<dyn FnMut() -> JsValue>).into_js_value()
}

pub fn icon(id: &str) -> web_sys::Element {
    let val = runtime::invoke("icon", &[JsValue::from_str(id)]);
    val.dyn_into::<web_sys::Element>()
        .unwrap_or_else(|_| el("span", "", None))
}

/// Exact replica of app.js `button(label, cls, fn)`:
/// `const b = el('button', cls, label); b.type = 'button'; b.onclick = () => run(fn, b); return b;`
pub fn button(
    label: &str,
    cls: &str,
    on_click: impl FnMut() + 'static,
) -> web_sys::HtmlButtonElement {
    let b = el("button", cls, Some(label)).unchecked_into::<web_sys::HtmlButtonElement>();
    b.set_type("button");
    let fn_js = make_fn0(on_click);
    let b_ref = b.clone();
    let b_js: JsValue = b.clone().into();
    // Attach the action callback to the button so its lifetime matches the node.
    store_on_target(&b_js, &fn_js);
    let click_handler = Closure::wrap(Box::new(move |_e: web_sys::Event| {
        let _ = runtime::try_invoke("run", &[fn_js.clone(), b_ref.clone().into()]);
    }) as Box<dyn FnMut(web_sys::Event)>);
    let click_js = click_handler.into_js_value();
    b.set_onclick(click_js.dyn_ref::<js_sys::Function>());
    store_on_target(&b_js, &click_js);
    b
}

pub fn all_selector(selector: &str) -> Vec<web_sys::Element> {
    let Ok(list) = document().query_selector_all(selector) else {
        return Vec::new();
    };
    let len = list.length();
    let mut out = Vec::with_capacity(len as usize);
    for i in 0..len {
        if let Some(el) = list
            .item(i)
            .and_then(|n| n.dyn_into::<web_sys::Element>().ok())
        {
            out.push(el);
        }
    }
    out
}

pub fn query_all(root: &web_sys::Element, selector: &str) -> Vec<web_sys::Element> {
    let Ok(list) = root.query_selector_all(selector) else {
        return Vec::new();
    };
    let len = list.length();
    let mut out = Vec::with_capacity(len as usize);
    for i in 0..len {
        if let Some(el) = list
            .item(i)
            .and_then(|n| n.dyn_into::<web_sys::Element>().ok())
        {
            out.push(el);
        }
    }
    out
}

pub fn focus_no_scroll(el: &web_sys::Element) {
    if let Some(html) = el.dyn_ref::<web_sys::HtmlElement>() {
        let opts = web_sys::FocusOptions::new();
        opts.set_prevent_scroll(true);
        let _ = html.focus_with_options(&opts);
    }
}

pub fn focus_plain(el: &web_sys::Element) {
    if let Some(html) = el.dyn_ref::<web_sys::HtmlElement>() {
        let _ = html.focus();
    }
}

pub fn has_client_rects(el: &web_sys::Element) -> bool {
    el.get_client_rects().length() > 0
}

pub fn dialog_open(el: &web_sys::Element) -> bool {
    el.dyn_ref::<web_sys::HtmlDialogElement>()
        .map(|d| d.open())
        .unwrap_or(false)
}

pub fn dialog_close(el: &web_sys::Element) {
    if let Some(d) = el.dyn_ref::<web_sys::HtmlDialogElement>() {
        if d.open() {
            d.close();
        }
    }
}

pub fn dialog_show_modal(el: &web_sys::Element) {
    if let Some(d) = el.dyn_ref::<web_sys::HtmlDialogElement>() {
        if !d.open() {
            let _ = d.show_modal();
        }
    }
}

pub fn set_hidden(el: &web_sys::Element, hidden: bool) {
    if let Some(html) = el.dyn_ref::<web_sys::HtmlElement>() {
        html.set_hidden(hidden);
    } else if hidden {
        let _ = el.set_attribute("hidden", "");
    } else {
        let _ = el.remove_attribute("hidden");
    }
}

pub fn is_hidden(el: &web_sys::Element) -> bool {
    if let Some(html) = el.dyn_ref::<web_sys::HtmlElement>() {
        html.hidden()
    } else {
        el.has_attribute("hidden")
    }
}

pub fn replace_children_slice(parent: &web_sys::Element, nodes: &[web_sys::Node]) {
    let arr = js_sys::Array::new_with_length(nodes.len() as u32);
    for (i, n) in nodes.iter().enumerate() {
        arr.set(i as u32, n.clone().into());
    }
    let _ = js_sys::Reflect::apply(
        &js_sys::Reflect::get(parent.as_ref(), &JsValue::from_str("replaceChildren"))
            .unwrap_or(JsValue::UNDEFINED)
            .unchecked_into::<js_sys::Function>(),
        parent.as_ref(),
        &arr,
    );
}

pub fn replace_children_empty(parent: &web_sys::Element) {
    replace_children_slice(parent, &[]);
}

pub fn append_nodes(parent: &web_sys::Element, nodes: &[web_sys::Node]) {
    for n in nodes {
        let _ = parent.append_child(n);
    }
}

pub fn get_dataset(el: &web_sys::Element, key: &str) -> Option<String> {
    el.dyn_ref::<web_sys::HtmlElement>()
        .and_then(|h| h.dataset().get(key))
}

pub fn set_dataset(el: &web_sys::Element, key: &str, value: &str) {
    if let Some(h) = el.dyn_ref::<web_sys::HtmlElement>() {
        let _ = h.dataset().set(key, value);
    }
}

pub fn str_prop(obj: &JsValue, key: &str) -> Option<String> {
    dom::get(obj, key).as_string()
}

pub fn bool_prop(obj: &JsValue, key: &str) -> Option<bool> {
    dom::get(obj, key).as_bool()
}

pub fn is_truthy(val: &JsValue) -> bool {
    val.is_truthy()
}

pub fn is_safe_integer(val: &JsValue) -> bool {
    js_sys::Number::is_safe_integer(val)
}

pub fn has_own_str(obj: &JsValue, key: &str) -> bool {
    if obj.is_null() || obj.is_undefined() || !obj.is_object() {
        return false;
    }
    !js_sys::Object::get_own_property_descriptor(
        obj.unchecked_ref::<js_sys::Object>(),
        &JsValue::from_str(key),
    )
    .is_undefined()
}

pub fn is_owner() -> bool {
    runtime::try_invoke("isOwner", &[])
        .map(|v| v.is_truthy())
        .unwrap_or(false)
}

pub fn me() -> JsValue {
    runtime::read("me")
}

pub fn session_version() -> f64 {
    runtime::read("sessionVersion").as_f64().unwrap_or(0.0)
}

pub fn page_version() -> f64 {
    runtime::read("pageVersion").as_f64().unwrap_or(0.0)
}

pub fn explain(err: &JsValue) -> String {
    runtime::try_invoke("explain", std::slice::from_ref(err))
        .ok()
        .and_then(|v| v.as_string())
        .unwrap_or_else(|| dom::t("error.connectionUnconfirmed"))
}

pub fn notice(text: &str) {
    let _ = runtime::try_invoke("notice", &[JsValue::from_str(text)]);
}

pub fn clear_notice() {
    let _ = runtime::try_invoke("clearNotice", &[]);
}

pub fn place_alert() {
    let _ = runtime::try_invoke("placeAlert", &[]);
}

pub fn parse_float_or(raw: &str, fallback: f64) -> f64 {
    let v = js_sys::Number::parse_float(raw);
    if v.is_nan() {
        fallback
    } else {
        v
    }
}

pub fn clamp(p: f64, min: f64, max: f64) -> f64 {
    f64::max(min, f64::min(max, p))
}

pub fn css_escape(value: &str) -> String {
    let css = dom::get(&js_sys::global(), "CSS");
    let escaped = dom::call(&css, "escape", &[JsValue::from_str(value)]);
    escaped.as_string().unwrap_or_else(|| value.to_string())
}

pub fn json_eq(a: &JsValue, b: &JsValue) -> bool {
    let sa = js_sys::JSON::stringify(a).ok().and_then(|s| s.as_string());
    let sb = js_sys::JSON::stringify(b).ok().and_then(|s| s.as_string());
    sa == sb
}

pub fn open_dialog_exists(selector: &str) -> bool {
    document().query_selector(selector).ok().flatten().is_some()
}

pub fn is_same_js(a: &JsValue, b: &JsValue) -> bool {
    js_sys::Object::is(a, b)
}

pub fn set_form_ink(node: &web_sys::Element, key: &'static str, mark: &str) {
    let cb = make_fn0_ret(move || JsValue::from_str(&dom::t(key)));
    // Store the callback on the node so WeakMap lifetime matches the node.
    store_on_target(node.as_ref(), &cb);
    let _ = runtime::try_invoke(
        "setFormInk",
        &[node.clone().into(), cb, JsValue::from_str(mark)],
    );
}

pub fn is_element_disabled(el: &web_sys::Element) -> bool {
    if let Some(b) = el.dyn_ref::<web_sys::HtmlButtonElement>() {
        b.disabled()
    } else if let Some(i) = el.dyn_ref::<web_sys::HtmlInputElement>() {
        i.disabled()
    } else {
        el.has_attribute("disabled")
    }
}

pub fn set_element_disabled(el: &web_sys::Element, disabled: bool) {
    if let Some(b) = el.dyn_ref::<web_sys::HtmlButtonElement>() {
        b.set_disabled(disabled);
    } else if let Some(i) = el.dyn_ref::<web_sys::HtmlInputElement>() {
        i.set_disabled(disabled);
    } else if disabled {
        let _ = el.set_attribute("disabled", "");
    } else {
        let _ = el.remove_attribute("disabled");
    }
}

pub fn make_error(msg: &str) -> JsValue {
    js_sys::Error::new(msg).into()
}

pub fn err_code_is(err: &JsValue, codes: &[&str]) -> bool {
    match str_prop(err, "code") {
        Some(c) => codes.iter().any(|k| *k == c),
        None => false,
    }
}

pub fn err_status(err: &JsValue) -> Option<f64> {
    let s = dom::get(err, "status");
    if s.is_null() || s.is_undefined() {
        return None;
    }
    let n = s.as_f64()?;
    if n == 0.0 || n.is_nan() {
        None
    } else {
        Some(n)
    }
}

pub fn api_err_status_raw(err: &JsValue) -> Option<f64> {
    dom::get(err, "status").as_f64()
}

pub fn element_from_point(x: f64, y: f64) -> Option<web_sys::Element> {
    document().element_from_point(x as f32, y as f32)
}

pub fn matches_selector(el: &web_sys::Element, sel: &str) -> bool {
    el.matches(sel).unwrap_or(false)
}

pub fn closest(el: &web_sys::Element, sel: &str) -> Option<web_sys::Element> {
    el.closest(sel).ok().flatten()
}

pub fn prefers_reduced_motion() -> bool {
    window()
        .match_media("(prefers-reduced-motion: reduce)")
        .ok()
        .flatten()
        .map(|m| m.matches())
        .unwrap_or(false)
}

pub fn selection_is_collapsed() -> bool {
    window()
        .get_selection()
        .ok()
        .flatten()
        .map(|s| s.is_collapsed())
        .unwrap_or(true)
}

pub fn copy_fields(dst: &JsValue, src: &JsValue) {
    if src.is_null() || src.is_undefined() || !src.is_object() {
        return;
    }
    let keys = js_sys::Object::keys(src.unchecked_ref::<js_sys::Object>());
    for i in 0..keys.length() {
        let key = keys.get(i);
        if let Ok(val) = js_sys::Reflect::get(src, &key) {
            let _ = js_sys::Reflect::set(dst, &key, &val);
        }
    }
}

pub fn in_app_swipe_area(x: f64) -> bool {
    runtime::try_invoke("inAppSwipeArea", &[JsValue::from_f64(x)])
        .map(|v| v.is_truthy())
        .unwrap_or(false)
}

pub fn archive_state() -> JsValue {
    let settings = runtime::read("settingsView");
    dom::call(&settings, "archiveState", &[])
}

pub fn update_archive(patch: JsValue) {
    let settings = runtime::read("settingsView");
    dom::call(&settings, "updateArchive", &[patch]);
}

pub fn settings_route() -> String {
    let settings = runtime::read("settingsView");
    dom::call(&settings, "route", &[])
        .as_string()
        .unwrap_or_default()
}

pub fn js_rooms_array() -> js_sys::Array {
    let val = runtime::read("rooms");
    if js_sys::Array::is_array(&val) {
        val.unchecked_into::<js_sys::Array>()
    } else {
        js_sys::Array::new()
    }
}

pub fn object_find_by_id(arr: &js_sys::Array, id: &str) -> Option<JsValue> {
    for i in 0..arr.length() {
        let item = arr.get(i);
        if str_prop(&item, "id").as_deref() == Some(id) {
            return Some(item);
        }
    }
    None
}

pub fn run_refresh_bg() {
    let cb =
        Closure::once_into_js(|| runtime::try_invoke("refresh", &[]).unwrap_or(JsValue::UNDEFINED));
    let _ = runtime::try_invoke("run", &[cb]);
}

pub fn is_valid_archived_list(list: &JsValue) -> bool {
    if !js_sys::Array::is_array(list) {
        return false;
    }
    let arr: &js_sys::Array = list.unchecked_ref();
    let seen = js_sys::Set::new(&JsValue::UNDEFINED);
    for i in 0..arr.length() {
        let room = arr.get(i);
        if room.is_null() || room.is_undefined() || !room.is_object() {
            return false;
        }
        if bool_prop(&room, "archived") != Some(true)
            || bool_prop(&room, "can_manage") != Some(true)
        {
            return false;
        }
        let Some(id) = str_prop(&room, "id") else {
            return false;
        };
        if str_prop(&room, "name").is_none() {
            return false;
        }
        let ver = dom::get(&room, "room_version");
        if !is_safe_integer(&ver) || ver.as_f64().unwrap_or(-1.0) < 0.0 {
            return false;
        }
        seen.add(&JsValue::from_str(&id));
    }
    seen.size() == arr.length()
}

pub fn event_target_element(e: &web_sys::Event) -> Option<web_sys::Element> {
    e.target()
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
}

pub fn event_target_node(e: &web_sys::Event) -> Option<web_sys::Node> {
    e.target().and_then(|t| t.dyn_into::<web_sys::Node>().ok())
}

pub fn active_element() -> Option<web_sys::Element> {
    document().active_element()
}

pub fn contains_node(container: &web_sys::Element, target: Option<&web_sys::Node>) -> bool {
    match target {
        Some(n) => container.contains(Some(n)),
        None => false,
    }
}
