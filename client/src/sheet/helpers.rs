use crate::dom::{call, document, get, set};
use js_sys::{Array, Function, Number, Object, Reflect, Symbol};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{
    AddEventListenerOptions, CssStyleDeclaration, Element, Event, EventTarget, MediaQueryList,
    Window,
};

thread_local! {
    static LISTENERS_SYM: Symbol = Symbol::for_("rondclave.listeners.v1");
}

pub fn window() -> Window {
    web_sys::window().expect("window should exist")
}

pub fn surface() -> JsValue {
    get(&js_sys::global(), "RondclaveSurface")
}

pub fn js_num_str(value: f64) -> String {
    let normalized = if value == 0.0 { 0.0 } else { value };
    String::from(
        Number::from(normalized)
            .to_string_with_radix(10)
            .unwrap_or_else(|_| js_sys::JsString::from(normalized.to_string())),
    )
}

pub fn px(value: f64) -> String {
    let mut s = js_num_str(value);
    s.push_str("px");
    s
}

pub fn is_nonzero_finite(value: f64) -> bool {
    value != 0.0 && !value.is_nan()
}

pub fn parse_css_float(raw: &str) -> f64 {
    let s = raw.trim_start();
    if s.is_empty() {
        return 0.0;
    }
    let bytes = s.as_bytes();
    let mut i = 0;
    if bytes[i] == b'+' || bytes[i] == b'-' {
        i += 1;
    }
    let mut has_digit = false;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        has_digit = true;
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            has_digit = true;
            i += 1;
        }
    }
    if !has_digit {
        return 0.0;
    }
    let mut end = i;
    if i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
        let mut j = i + 1;
        if j < bytes.len() && (bytes[j] == b'+' || bytes[j] == b'-') {
            j += 1;
        }
        let mut has_exp = false;
        while j < bytes.len() && bytes[j].is_ascii_digit() {
            has_exp = true;
            j += 1;
        }
        if has_exp {
            end = j;
        }
    }
    s[..end].parse::<f64>().unwrap_or(0.0)
}

pub fn pixels(value: &str, size: f64) -> f64 {
    let num = parse_css_float(value);
    if value.ends_with('%') {
        num * (size / 100.0)
    } else {
        num
    }
}

pub fn computed_style(el: &Element) -> Option<CssStyleDeclaration> {
    window().get_computed_style(el).ok().flatten()
}

pub fn style_prop(style: &Option<CssStyleDeclaration>, name: &str) -> String {
    style
        .as_ref()
        .and_then(|s| s.get_property_value(name).ok())
        .unwrap_or_default()
}

pub fn is_hidden(el: &Element) -> bool {
    get(el.as_ref(), "hidden").is_truthy()
}

pub fn has_animate(el: &Element) -> bool {
    get(el.as_ref(), "animate").is_function()
}

pub fn animate_el(el: &Element, keyframes: &JsValue, options: &JsValue) -> JsValue {
    call(
        el.as_ref(),
        "animate",
        &[keyframes.clone(), options.clone()],
    )
}

pub fn cancel_anim(anim: &JsValue) {
    if !anim.is_null() && !anim.is_undefined() {
        let _ = call(anim, "cancel", &[]);
    }
}

pub fn closest_el(el: &Element, selector: &str) -> Option<Element> {
    el.closest(selector).ok().flatten()
}

pub fn closest_js(el: &Element, selector: &str) -> JsValue {
    match closest_el(el, selector) {
        Some(found) => found.into(),
        None => JsValue::NULL,
    }
}

pub fn opt_fn(val: JsValue) -> Option<Function> {
    val.dyn_into::<Function>().ok()
}

pub fn opt_el(val: JsValue) -> Option<Element> {
    val.dyn_into::<Element>().ok()
}

pub fn call_bool(func: &Option<Function>) -> bool {
    let Some(f) = func else {
        return false;
    };
    f.call0(&JsValue::UNDEFINED)
        .map(|v| v.is_truthy())
        .unwrap_or(false)
}

pub fn doc_hidden() -> bool {
    document().hidden()
}

pub fn selection_collapsed() -> bool {
    window()
        .get_selection()
        .ok()
        .flatten()
        .is_some_and(|sel| sel.is_collapsed())
}

pub fn root_zoomed() -> bool {
    document()
        .document_element()
        .is_some_and(|el| el.has_attribute("data-zoomed"))
}

pub fn client_xy(point: &JsValue) -> (f64, f64) {
    let x = get(point, "clientX").as_f64().unwrap_or(0.0);
    let y = get(point, "clientY").as_f64().unwrap_or(0.0);
    (x, y)
}

pub fn obj_with(fields: &[(&str, JsValue)]) -> Object {
    let o = Object::new();
    for (k, v) in fields {
        set(o.as_ref(), k, v);
    }
    o
}

pub fn spread_with(base: &JsValue, fields: &[(&str, JsValue)]) -> Object {
    let out = Object::new();
    if let Some(src) = base.dyn_ref::<Object>() {
        let _ = Object::assign(&out, src);
    }
    for (k, v) in fields {
        set(out.as_ref(), k, v);
    }
    out
}

pub fn arr2(a: &JsValue, b: &JsValue) -> JsValue {
    let arr = Array::new_with_length(2);
    arr.set(0, a.clone());
    arr.set(1, b.clone());
    arr.into()
}

pub fn arr3(a: &JsValue, b: &JsValue, c: &JsValue) -> JsValue {
    let arr = Array::new_with_length(3);
    arr.set(0, a.clone());
    arr.set(1, b.clone());
    arr.set(2, c.clone());
    arr.into()
}

pub fn set_getter(obj: &Object, name: &str, getter: &Function) {
    let desc = Object::new();
    set(desc.as_ref(), "get", getter.as_ref());
    set(desc.as_ref(), "enumerable", &JsValue::TRUE);
    set(desc.as_ref(), "configurable", &JsValue::TRUE);
    let _ = Object::define_property(obj, &JsValue::from_str(name), &desc);
}

pub fn set_method(obj: &Object, name: &str, func: &JsValue) {
    set(obj.as_ref(), name, func);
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

pub fn toolbar_frame_inner(rect: &JsValue, source: &JsValue, x: &JsValue, y: &JsValue) -> JsValue {
    let surf = surface();
    if surf.is_null() || surf.is_undefined() {
        return JsValue::UNDEFINED;
    }
    let x_arg = if x.is_undefined() {
        JsValue::from_f64(0.0)
    } else {
        x.clone()
    };
    let y_arg = if y.is_undefined() {
        x_arg.clone()
    } else {
        y.clone()
    };
    let frame = call(
        &surf,
        "frame",
        &[rect.clone(), source.clone(), x_arg.clone(), y_arg],
    );
    if !frame.is_truthy() {
        return frame;
    }
    let radius = if x_arg.is_truthy() { "8%" } else { "30%" };
    spread_with(&frame, &[("borderRadius", JsValue::from_str(radius))]).into()
}

pub fn reduced_motion_query() -> Option<MediaQueryList> {
    window()
        .match_media("(prefers-reduced-motion: reduce)")
        .ok()
        .flatten()
}

pub fn is_reduced(query: &Option<MediaQueryList>) -> bool {
    query.as_ref().is_some_and(|q| q.matches())
}
