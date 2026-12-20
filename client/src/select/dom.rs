use std::marker::PhantomData;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{
    AddEventListenerOptions, Document, Element, Event, EventTarget, FocusOptions,
    HtmlOptionElement, HtmlSelectElement, Node, Window,
};

const SVG_NS: &str = "http://www.w3.org/2000/svg";

thread_local! {
    static SELECT_LISTENERS_SYM: js_sys::Symbol = js_sys::Symbol::for_("rondclave.select.listeners.v1");
}

pub(crate) struct ValueProp {
    pub(crate) key: &'static str,
    pub(crate) get: JsValue,
    pub(crate) set: js_sys::Function,
}

enum RefInner<T> {
    Weak(JsValue),
    Strong(T),
}

pub(crate) struct ElRef<T: JsCast + Clone> {
    inner: RefInner<T>,
    _marker: PhantomData<T>,
}

impl<T: JsCast + Clone> ElRef<T> {
    pub(crate) fn new(el: &T) -> Self {
        let ctor = js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str("WeakRef"));
        if let Ok(ctor) = ctor {
            if let Some(ctor_fn) = ctor.dyn_ref::<js_sys::Function>() {
                let args = js_sys::Array::of1(el.as_ref());
                if let Ok(weak) = js_sys::Reflect::construct(ctor_fn, &args) {
                    return Self {
                        inner: RefInner::Weak(weak),
                        _marker: PhantomData,
                    };
                }
            }
        }
        Self {
            inner: RefInner::Strong(el.clone()),
            _marker: PhantomData,
        }
    }

    pub(crate) fn deref(&self) -> Option<T> {
        match &self.inner {
            RefInner::Weak(weak) => call(weak, "deref", &[]).dyn_into::<T>().ok(),
            RefInner::Strong(el) => Some(el.clone()),
        }
    }
}

pub(crate) fn window() -> Option<Window> {
    web_sys::window()
}

pub(crate) fn document() -> Document {
    crate::dom::document()
}

pub(crate) fn get(obj: &JsValue, key: &str) -> JsValue {
    crate::dom::get(obj, key)
}

pub(crate) fn set(obj: &JsValue, key: &str, val: &JsValue) {
    crate::dom::set(obj, key, val);
}

pub(crate) fn call(obj: &JsValue, name: &str, args: &[JsValue]) -> JsValue {
    crate::dom::call(obj, name, args)
}

pub(crate) fn is_function(val: &JsValue) -> bool {
    val.is_function()
}

pub(crate) fn geometry() -> Option<JsValue> {
    let win = window()?;
    let val = get(win.as_ref(), "RondclaveSurface");
    if val.is_null() || val.is_undefined() {
        None
    } else {
        Some(val)
    }
}

pub(crate) fn translate(key: &str, fallback: &str) -> String {
    let global = js_sys::global();
    let ui = get(&global, "RondclaveUi");
    if !ui.is_null() && !ui.is_undefined() && is_function(&get(&ui, "t")) {
        let res = call(&ui, "t", &[JsValue::from_str(key)]);
        if !res.is_null() && !res.is_undefined() {
            if let Some(text) = res.as_string() {
                return text;
            }
        }
    }
    let muse_fn_val = get(&global, "rclvMuseSelectText");
    if let Some(muse_fn) = muse_fn_val.dyn_ref::<js_sys::Function>() {
        if let Ok(res) = muse_fn.call1(&global, &JsValue::from_str(key)) {
            if !res.is_null() && !res.is_undefined() {
                if let Some(text) = res.as_string() {
                    return text;
                }
            }
        }
    }
    fallback.to_string()
}

pub(crate) fn clamp(n: f64, min: f64, max: f64) -> f64 {
    n.min(max).max(min)
}

pub(crate) fn fold(value: &str) -> String {
    let js_str = JsValue::from_str(value);
    let normalized = call(&js_str, "normalize", &[JsValue::from_str("NFKC")]);
    let lowered = call(&normalized, "toLocaleLowerCase", &[]);
    lowered.as_string().unwrap_or_else(|| value.to_lowercase())
}

pub(crate) fn eligible(option: &HtmlOptionElement) -> bool {
    !option.hidden() && option.closest("optgroup[hidden]").ok().flatten().is_none()
}

pub(crate) fn is_option_disabled(option: &HtmlOptionElement) -> bool {
    option.disabled()
        || option
            .closest("optgroup[disabled]")
            .ok()
            .flatten()
            .is_some()
}

pub(crate) fn is_field_disabled(field: &HtmlSelectElement) -> bool {
    field.matches(":disabled").unwrap_or(false)
}

pub(crate) fn select_options(field: &HtmlSelectElement) -> Vec<HtmlOptionElement> {
    let options = get(field.as_ref(), "options");
    if options.is_null() || options.is_undefined() {
        return Vec::new();
    }
    let len = get(&options, "length").as_f64().unwrap_or(0.0) as u32;
    let mut out = Vec::with_capacity(len as usize);
    for i in 0..len {
        if let Ok(opt) =
            call(&options, "item", &[JsValue::from_f64(i as f64)]).dyn_into::<HtmlOptionElement>()
        {
            out.push(opt);
        }
    }
    out
}

pub(crate) fn select_option_at(field: &HtmlSelectElement, index: i32) -> Option<HtmlOptionElement> {
    if index < 0 {
        return None;
    }
    let options = get(field.as_ref(), "options");
    if options.is_null() || options.is_undefined() {
        return None;
    }
    call(&options, "item", &[JsValue::from_f64(index as f64)])
        .dyn_into::<HtmlOptionElement>()
        .ok()
}

pub(crate) fn same_node(a: Option<&Node>, b: Option<&Node>) -> bool {
    match (a, b) {
        (Some(x), Some(y)) => x.is_same_node(Some(y)),
        _ => false,
    }
}

pub(crate) fn icon(d: &str) -> Element {
    let doc = document();
    let svg = doc
        .create_element_ns(Some(SVG_NS), "svg")
        .expect("svg element should be created");
    let _ = svg.set_attribute("viewBox", "0 0 20 20");
    let _ = svg.set_attribute("aria-hidden", "true");
    let path = doc
        .create_element_ns(Some(SVG_NS), "path")
        .expect("svg path should be created");
    let _ = path.set_attribute("d", d);
    let _ = svg.append_child(&path);
    svg
}

pub(crate) fn focus_prevent_scroll(el: &web_sys::HtmlElement) {
    let opts = FocusOptions::new();
    opts.set_prevent_scroll(true);
    let _ = el.focus_with_options(&opts);
}

pub(crate) fn focus_el(el: &web_sys::HtmlElement) {
    let _ = el.focus();
}

pub(crate) fn now_ms() -> f64 {
    window()
        .and_then(|w| w.performance())
        .map(|p| p.now())
        .unwrap_or_else(js_sys::Date::now)
}

pub(crate) fn queue_microtask(f: impl FnOnce() + 'static) {
    let cb = Closure::once_into_js(f);
    call(&js_sys::global(), "queueMicrotask", &[cb]);
}

pub(crate) fn listen_with_options(
    target: &EventTarget,
    event: &str,
    capture: bool,
    passive: bool,
    handler: impl Fn(Event) + 'static,
) {
    let closure = Closure::wrap(Box::new(handler) as Box<dyn Fn(Event)>);
    let js_fn = closure.into_js_value();
    if let Some(func) = js_fn.dyn_ref::<js_sys::Function>() {
        let opts = AddEventListenerOptions::new();
        opts.set_capture(capture);
        opts.set_passive(passive);
        let _ = target
            .add_event_listener_with_callback_and_add_event_listener_options(event, func, &opts);
        store_listener_on_target(target, &js_fn);
    }
}

fn store_listener_on_target(target: &EventTarget, listener: &JsValue) {
    SELECT_LISTENERS_SYM.with(|sym| {
        let key: &JsValue = sym.as_ref();
        let arr = match js_sys::Reflect::get(target.as_ref(), key) {
            Ok(val) if js_sys::Array::is_array(&val) => val.unchecked_into::<js_sys::Array>(),
            _ => {
                let fresh = js_sys::Array::new();
                let _ = js_sys::Reflect::set(target.as_ref(), key, fresh.as_ref());
                fresh
            }
        };
        arr.push(listener);
    });
}

pub(crate) fn value_properties() -> Vec<ValueProp> {
    let global = js_sys::global();
    let ctor = get(&global, "HTMLSelectElement");
    let proto = get(&ctor, "prototype");
    let object_ctor = get(&global, "Object");
    let mut out = Vec::new();
    for key in ["value", "selectedIndex"] {
        let desc = call(
            &object_ctor,
            "getOwnPropertyDescriptor",
            &[proto.clone(), JsValue::from_str(key)],
        );
        if desc.is_null() || desc.is_undefined() {
            continue;
        }
        let getter = get(&desc, "get");
        let setter_val = get(&desc, "set");
        let Some(setter) = setter_val.dyn_into::<js_sys::Function>().ok() else {
            continue;
        };
        out.push(ValueProp {
            key,
            get: getter,
            set: setter,
        });
    }
    out
}

pub(crate) fn define_value_property(
    field: &HtmlSelectElement,
    key: &str,
    getter: &JsValue,
    setter: &JsValue,
) {
    let descriptor = js_sys::Object::new();
    set(&descriptor, "configurable", &JsValue::TRUE);
    set(&descriptor, "get", getter);
    set(&descriptor, "set", setter);
    let object_ctor = get(&js_sys::global(), "Object");
    let _ = call(
        &object_ctor,
        "defineProperty",
        &[
            JsValue::from(field.clone()),
            JsValue::from_str(key),
            descriptor.into(),
        ],
    );
}
