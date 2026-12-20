use js_sys::{Array, Function, Object, Reflect};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{
    AddEventListenerOptions, CssStyleDeclaration, Document, DomRect, Element, Event, EventTarget,
    FocusOptions, HtmlElement, MediaQueryList, Node, Window,
};

use crate::dom;
use crate::runtime;

thread_local! {
    static LISTENERS_SYM: js_sys::Symbol = js_sys::Symbol::for_("rondclave.gestures.listeners.v1");
    static ON_HANDLERS_SYM: js_sys::Symbol = js_sys::Symbol::for_("rondclave.gestures.handlers.v1");
}

pub fn window() -> Window {
    web_sys::window().expect("window should exist")
}

pub fn doc() -> Document {
    dom::document()
}

pub fn js_strict_eq(a: &JsValue, b: &JsValue) -> bool {
    if a.is_undefined() || b.is_undefined() {
        return a.is_undefined() && b.is_undefined();
    }
    if a.is_null() || b.is_null() {
        return a.is_null() && b.is_null();
    }
    if let (Some(sa), Some(sb)) = (a.as_string(), b.as_string()) {
        return sa == sb;
    }
    if let (Some(na), Some(nb)) = (a.as_f64(), b.as_f64()) {
        return na == nb;
    }
    if let (Some(ba), Some(bb)) = (a.as_bool(), b.as_bool()) {
        return ba == bb;
    }
    js_sys::Object::is(a, b)
}

pub fn has_js_len(val: &JsValue) -> bool {
    if val.is_null() || val.is_undefined() {
        return false;
    }
    dom::get(val, "length").as_f64().unwrap_or(0.0) > 0.0
}

pub fn js_len(val: &JsValue) -> f64 {
    if val.is_null() || val.is_undefined() {
        return 0.0;
    }
    dom::get(val, "length").as_f64().unwrap_or(0.0)
}

pub fn js_num(val: &JsValue) -> f64 {
    if val.is_null() || val.is_undefined() {
        return f64::NAN;
    }
    if let Some(n) = val.as_f64() {
        return n;
    }
    if let Some(b) = val.as_bool() {
        return if b { 1.0 } else { 0.0 };
    }
    if let Some(num_fn) = dom::get(&js_sys::global(), "Number").dyn_ref::<Function>() {
        if let Ok(converted) = Reflect::apply(num_fn, &JsValue::UNDEFINED, &Array::of1(val)) {
            if let Some(n) = converted.as_f64() {
                return n;
            }
        }
    }
    f64::NAN
}

pub fn inner_width() -> f64 {
    window()
        .inner_width()
        .ok()
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0)
}

pub fn match_media(query: &str) -> Option<MediaQueryList> {
    window().match_media(query).ok().flatten()
}

pub fn matches_query(query: &str) -> bool {
    match_media(query).map(|m| m.matches()).unwrap_or(false)
}

pub fn phone_matches() -> bool {
    let phone = runtime::read("phone");
    dom::get(&phone, "matches").is_truthy()
}

pub fn reduced_motion() -> bool {
    matches_query("(prefers-reduced-motion: reduce)")
}

pub fn selection_is_collapsed() -> bool {
    let Ok(Some(sel)) = window().get_selection() else {
        return false;
    };
    sel.is_collapsed()
}

pub fn viewport_scale() -> f64 {
    let vp = runtime::read("viewport");
    if vp.is_null() || vp.is_undefined() {
        return f64::NAN;
    }
    dom::get(&vp, "scale").as_f64().unwrap_or(f64::NAN)
}

pub fn element_from_point(x: f64, y: f64) -> Option<Element> {
    doc().element_from_point(x as f32, y as f32)
}

pub fn target_element(event: &Event) -> Option<Element> {
    let target = event.target()?;
    if let Ok(el) = target.clone().dyn_into::<Element>() {
        return Some(el);
    }
    target.dyn_into::<Node>().ok()?.parent_element()
}

pub fn closest(el: &Element, selector: &str) -> Option<Element> {
    el.closest(selector).ok().flatten()
}

pub fn matches_selector(el: &Element, selector: &str) -> bool {
    el.matches(selector).unwrap_or(false)
}

pub fn query_selector(root: &Element, selector: &str) -> Option<Element> {
    root.query_selector(selector).ok().flatten()
}

pub fn doc_query_selector(selector: &str) -> Option<Element> {
    doc().query_selector(selector).ok().flatten()
}

pub fn element_rect(el: &Element) -> DomRect {
    el.get_bounding_client_rect()
}

pub fn client_rects_len(el: &Element) -> u32 {
    el.get_client_rects().length()
}

pub fn is_connected(node: &Node) -> bool {
    node.is_connected()
}

pub fn focus_no_scroll(el: &Element) {
    if let Some(html) = el.dyn_ref::<HtmlElement>() {
        let opts = FocusOptions::new();
        opts.set_prevent_scroll(true);
        let _ = html.focus_with_options(&opts);
    }
}

pub fn document_hidden() -> bool {
    doc().hidden()
}

pub fn root_has_attr(name: &str) -> bool {
    let root = runtime::read("root");
    if let Some(el) = root.dyn_ref::<Element>() {
        return el.has_attribute(name);
    }
    doc()
        .document_element()
        .map(|el| el.has_attribute(name))
        .unwrap_or(false)
}

pub fn html_el_has_attr(name: &str) -> bool {
    doc()
        .document_element()
        .map(|el| el.has_attribute(name))
        .unwrap_or(false)
}

pub fn active_element() -> Option<Element> {
    doc().active_element()
}

pub fn el_style(el: &Element) -> Option<CssStyleDeclaration> {
    if let Some(html) = el.dyn_ref::<HtmlElement>() {
        return Some(html.style());
    }
    dom::get(el.as_ref(), "style")
        .dyn_into::<CssStyleDeclaration>()
        .ok()
}

pub fn computed_style(el: &Element) -> Option<CssStyleDeclaration> {
    window().get_computed_style(el).ok().flatten()
}

pub fn parse_float_or_nan(s: &str) -> f64 {
    js_sys::parse_float(s)
}

pub fn parse_seq_from_id(id: &str) -> f64 {
    let Some(rest) = id.get(4..) else {
        return f64::NAN;
    };
    if rest.is_empty() {
        return f64::NAN;
    }
    js_num(&JsValue::from_str(rest))
}

pub fn map_get(map: &JsValue, key: &JsValue) -> JsValue {
    if map.is_null() || map.is_undefined() {
        return JsValue::UNDEFINED;
    }
    dom::call(map, "get", std::slice::from_ref(key))
}

pub fn set_has(set: &JsValue, key: &JsValue) -> bool {
    if set.is_null() || set.is_undefined() {
        return false;
    }
    dom::call(set, "has", std::slice::from_ref(key)).is_truthy()
}

pub fn set_add(set: &JsValue, key: &JsValue) {
    if set.is_null() || set.is_undefined() {
        return;
    }
    let _ = dom::call(set, "add", std::slice::from_ref(key));
}

pub fn set_delete(set: &JsValue, key: &JsValue) {
    if set.is_null() || set.is_undefined() {
        return;
    }
    let _ = dom::call(set, "delete", std::slice::from_ref(key));
}

pub fn make_el(tag: &str, cls: &str, text: Option<&str>) -> Element {
    let el = doc()
        .create_element(tag)
        .expect("create_element should succeed");
    if !cls.is_empty() {
        el.set_class_name(cls);
    }
    if let Some(t) = text {
        el.set_text_content(Some(t));
    }
    el
}

pub fn make_icon(id: &str) -> Element {
    let ns = Some("http://www.w3.org/2000/svg");
    let svg = doc()
        .create_element_ns(ns, "svg")
        .expect("create SVGElement should succeed");
    let use_el = doc()
        .create_element_ns(ns, "use")
        .expect("create SVGUseElement should succeed");
    let _ = svg.set_attribute("class", "icon");
    let _ = svg.set_attribute("aria-hidden", "true");
    let _ = use_el.set_attribute("href", &format!("#{id}"));
    let _ = svg.append_child(&use_el);
    svg
}

pub fn animate_el(el: &Element, keyframes: &JsValue, options: &JsValue) -> Option<JsValue> {
    let fn_val = dom::get(el.as_ref(), "animate");
    let func = fn_val.dyn_ref::<Function>()?;
    let args = Array::of2(keyframes, options);
    Reflect::apply(func, el.as_ref(), &args).ok()
}

pub fn assign_style_object(el: &Element, props: &JsValue) {
    let Some(style) = el_style(el) else {
        return;
    };
    if !props.is_object() || props.is_null() {
        return;
    }
    let keys = Object::keys(props.unchecked_ref::<Object>());
    for i in 0..keys.length() {
        let key_val = keys.get(i);
        if let Some(key) = key_val.as_string() {
            let val = Reflect::get(props, &key_val).unwrap_or(JsValue::UNDEFINED);
            let _ = Reflect::set(style.as_ref(), &key_val, &val);
            if key.starts_with("--") {
                if let Some(s) = val.as_string() {
                    let _ = style.set_property(&key, &s);
                }
            }
        }
    }
}

pub fn store_listener_on_target(target: &EventTarget, listener: &JsValue) {
    LISTENERS_SYM.with(|sym| {
        let key: &JsValue = sym.as_ref();
        let arr = match Reflect::get(target.as_ref(), key) {
            Ok(val) if Array::is_array(&val) => val.unchecked_into::<Array>(),
            _ => {
                let fresh = Array::new();
                let _ = Reflect::set(target.as_ref(), key, fresh.as_ref());
                fresh
            }
        };
        arr.push(listener);
    });
}

pub fn listen_opts(
    target: &EventTarget,
    event: &str,
    capture: bool,
    passive: Option<bool>,
    handler: impl FnMut(Event) + 'static,
) {
    let closure = Closure::wrap(Box::new(handler) as Box<dyn FnMut(Event)>);
    let js_fn = closure.into_js_value();
    if let Some(func) = js_fn.dyn_ref::<Function>() {
        let opts = AddEventListenerOptions::new();
        opts.set_capture(capture);
        if let Some(p) = passive {
            opts.set_passive(p);
        }
        let _ = target
            .add_event_listener_with_callback_and_add_event_listener_options(event, func, &opts);
        store_listener_on_target(target, &js_fn);
    }
}

pub fn set_on_prop(target: &EventTarget, prop: &str, handler: impl FnMut(Event) + 'static) {
    let closure = Closure::wrap(Box::new(handler) as Box<dyn FnMut(Event)>);
    let js_fn = closure.into_js_value();
    let _ = Reflect::set(target.as_ref(), &JsValue::from_str(prop), &js_fn);
    ON_HANDLERS_SYM.with(|sym| {
        let key: &JsValue = sym.as_ref();
        let map = match Reflect::get(target.as_ref(), key) {
            Ok(val) if val.is_object() && !val.is_null() => val,
            _ => {
                let fresh = Object::new();
                let _ = Reflect::set(target.as_ref(), key, fresh.as_ref());
                fresh.into()
            }
        };
        let _ = Reflect::set(&map, &JsValue::from_str(prop), &js_fn);
    });
}

pub fn listen_media_change(media: &MediaQueryList, handler: impl FnMut(Event) + 'static) {
    listen_opts(media.as_ref(), "change", false, None, handler);
}

pub fn performance_now() -> f64 {
    window().performance().map(|p| p.now()).unwrap_or(0.0)
}

pub fn dialog_is_open(dialog: &Element) -> bool {
    dom::get(dialog.as_ref(), "open").is_truthy()
}

pub fn dialog_show_modal(dialog: &Element) {
    let _ = dom::call(dialog.as_ref(), "showModal", &[]);
}

pub fn dialog_close(dialog: &Element) {
    let _ = dom::call(dialog.as_ref(), "close", &[]);
}

pub fn any_open_dialog_except_drawer() -> bool {
    doc_query_selector("dialog[open]:not(#room-drawer)").is_some()
}

pub fn can_write(room: &JsValue) -> bool {
    runtime::try_invoke("canWrite", std::slice::from_ref(room))
        .map(|v| v.is_truthy())
        .unwrap_or(false)
}

pub fn math_hypot(dx: f64, dy: f64) -> f64 {
    dx.hypot(dy)
}

pub fn is_js_whitespace(c: char) -> bool {
    c.is_whitespace() || c == '\u{FEFF}'
}

pub fn normalize_snippet(body: &str) -> String {
    let mut out = String::new();
    let mut in_ws = false;
    let mut started = false;
    let mut count = 0usize;
    let mut truncated = false;

    for c in body.chars() {
        if is_js_whitespace(c) {
            if started {
                in_ws = true;
            }
            continue;
        }
        if in_ws {
            if count >= 108 {
                truncated = true;
                break;
            }
            out.push(' ');
            count += 1;
            in_ws = false;
        }
        if count >= 108 {
            truncated = true;
            break;
        }
        out.push(c);
        count += 1;
        started = true;
    }

    if truncated {
        out.push('…');
    }
    out
}

pub fn js_error(msg: &str) -> JsValue {
    js_sys::Error::new(msg).into()
}

pub fn set_of_one(val: &JsValue) -> JsValue {
    let set = js_sys::Set::new(&JsValue::UNDEFINED);
    set.add(val);
    set.into()
}

pub fn node_contains_el(container: &Element, el: &Element) -> bool {
    container.contains(Some(el.as_ref()))
}
