use crate::surface::math::{parse_float_or_zero, Rect};
use js_sys::{Array, Function, Object, Reflect};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{CssStyleDeclaration, Document, Element, Event, EventTarget, MediaQueryList, Window};

pub const SVG_NS: &str = "http://www.w3.org/2000/svg";

pub fn window() -> Option<Window> {
    web_sys::window()
}

pub fn document() -> Option<Document> {
    window().and_then(|w| w.document())
}

pub fn performance_now() -> f64 {
    window()
        .and_then(|w| w.performance())
        .map(|p| p.now())
        .unwrap_or(0.0)
}

pub fn reduced_media() -> Option<MediaQueryList> {
    window()
        .and_then(|w| w.match_media("(prefers-reduced-motion: reduce)").ok())
        .flatten()
}

pub fn is_reduced(reduced: Option<&MediaQueryList>) -> bool {
    reduced.map(|m| m.matches()).unwrap_or(false)
}

pub fn doc_hidden() -> bool {
    document().map(|d| d.hidden()).unwrap_or(false)
}

pub fn css_supports(property: &str, value: &str) -> bool {
    web_sys::css::supports_with_value(property, value).unwrap_or(false)
}

pub fn get_prop(obj: &JsValue, key: &str) -> JsValue {
    if obj.is_null() || obj.is_undefined() {
        return JsValue::UNDEFINED;
    }
    Reflect::get(obj, &JsValue::from_str(key)).unwrap_or(JsValue::UNDEFINED)
}

pub fn set_prop(obj: &JsValue, key: &str, val: &JsValue) {
    let _ = Reflect::set(obj, &JsValue::from_str(key), val);
}

pub fn set_fn(obj: &Object, name: &str, f: &JsValue) {
    let _ = Reflect::set(obj, &JsValue::from_str(name), f);
}

pub fn call_method(obj: &JsValue, name: &str, args: &[JsValue]) -> JsValue {
    if obj.is_null() || obj.is_undefined() {
        return JsValue::UNDEFINED;
    }
    let val = get_prop(obj, name);
    let Some(func) = val.dyn_ref::<Function>() else {
        return JsValue::UNDEFINED;
    };
    let arr = Array::new();
    for a in args {
        arr.push(a);
    }
    func.apply(obj, &arr).unwrap_or(JsValue::UNDEFINED)
}

pub fn is_truthy(val: &JsValue) -> bool {
    val.is_truthy()
}

pub fn as_opt_f64(val: &JsValue) -> Option<f64> {
    if val.is_null() || val.is_undefined() {
        None
    } else {
        val.as_f64()
    }
}

pub fn opt_arg_f64(val: &JsValue, default: f64) -> f64 {
    if val.is_undefined() {
        default
    } else if val.is_null() {
        0.0
    } else {
        val.as_f64().unwrap_or(f64::NAN)
    }
}

pub fn read_rect(val: &JsValue) -> Option<Rect> {
    if val.is_null() || val.is_undefined() {
        return None;
    }
    let left = get_prop(val, "left").as_f64()?;
    let top = get_prop(val, "top").as_f64()?;
    let width = get_prop(val, "width").as_f64()?;
    let height = get_prop(val, "height").as_f64()?;
    let right = get_prop(val, "right").as_f64().unwrap_or(left + width);
    let bottom = get_prop(val, "bottom").as_f64().unwrap_or(top + height);
    let r = Rect {
        left,
        top,
        right,
        bottom,
        width,
        height,
    };
    if r.is_valid() {
        Some(r)
    } else {
        None
    }
}

pub fn element_rect(el: &Element) -> Rect {
    let dr = el.get_bounding_client_rect();
    Rect {
        left: dr.left(),
        top: dr.top(),
        right: dr.right(),
        bottom: dr.bottom(),
        width: dr.width(),
        height: dr.height(),
    }
}

pub fn element_valid_rect(el: &Element) -> Option<Rect> {
    let r = element_rect(el);
    if r.is_valid() {
        Some(r)
    } else {
        None
    }
}

pub fn rect_to_js(r: Rect) -> JsValue {
    let obj = Object::new();
    set_prop(&obj, "left", &JsValue::from_f64(r.left));
    set_prop(&obj, "top", &JsValue::from_f64(r.top));
    set_prop(&obj, "right", &JsValue::from_f64(r.right));
    set_prop(&obj, "bottom", &JsValue::from_f64(r.bottom));
    set_prop(&obj, "width", &JsValue::from_f64(r.width));
    set_prop(&obj, "height", &JsValue::from_f64(r.height));
    obj.into()
}

pub fn computed_style(el: &Element) -> Option<CssStyleDeclaration> {
    window()
        .and_then(|w| w.get_computed_style(el).ok())
        .flatten()
}

pub fn style_decl(el: &Element) -> Option<CssStyleDeclaration> {
    let s = get_prop(el.as_ref(), "style");
    s.dyn_into::<CssStyleDeclaration>().ok()
}

pub fn set_style_prop(el: &Element, name: &str, value: &str) {
    if let Some(s) = style_decl(el) {
        let _ = s.set_property(name, value);
    }
}

pub fn remove_style_prop(el: &Element, name: &str) {
    if let Some(s) = style_decl(el) {
        let _ = s.remove_property(name);
    }
}

pub fn get_style_prop(el: &Element, name: &str) -> String {
    style_decl(el)
        .and_then(|s| s.get_property_value(name).ok())
        .unwrap_or_default()
}

pub fn get_computed_prop(el: &Element, name: &str) -> String {
    computed_style(el)
        .and_then(|s| s.get_property_value(name).ok())
        .unwrap_or_default()
}

pub fn computed_color(el: &Element) -> String {
    get_computed_prop(el, "color")
}

pub fn computed_float(el: &Element, name: &str) -> f64 {
    parse_float_or_zero(&get_computed_prop(el, name))
}

pub fn set_dataset(el: &Element, attr_name: &str, value: &str) {
    let _ = el.set_attribute(attr_name, value);
}

pub fn remove_dataset(el: &Element, attr_name: &str) {
    let _ = el.remove_attribute(attr_name);
}

pub fn toggle_attr(el: &Element, name: &str, force: bool) {
    if force {
        let _ = el.set_attribute(name, "");
    } else {
        let _ = el.remove_attribute(name);
    }
}

pub fn create_html(tag: &str) -> Option<Element> {
    document().and_then(|d| d.create_element(tag).ok())
}

pub fn create_svg(tag: &str) -> Option<Element> {
    document().and_then(|d| d.create_element_ns(Some(SVG_NS), tag).ok())
}

pub fn prepend_el(parent: &Element, child: &Element) {
    let _ = parent.prepend_with_node_1(child.as_ref());
}

pub fn append_el(parent: &Element, child: &Element) {
    let _ = parent.append_with_node_1(child.as_ref());
}

pub fn clone_element_deep(el: &Element) -> Option<Element> {
    el.clone_node_with_deep(true)
        .ok()
        .and_then(|n| n.dyn_into::<Element>().ok())
}

pub fn is_open_dialog(val: &JsValue) -> bool {
    if val.is_null() || val.is_undefined() {
        return false;
    }
    get_prop(val, "open").as_bool().unwrap_or(false)
}

pub fn offset_width(el: &Element) -> f64 {
    get_prop(el.as_ref(), "offsetWidth").as_f64().unwrap_or(0.0)
}

pub fn animate_el(el: &Element, keyframes: &Array, options: &Object) -> JsValue {
    let animate = get_prop(el.as_ref(), "animate");
    let Some(func) = animate.dyn_ref::<Function>() else {
        return JsValue::UNDEFINED;
    };
    func.call2(el.as_ref(), keyframes.as_ref(), options.as_ref())
        .unwrap_or(JsValue::UNDEFINED)
}

pub fn has_animate(el: &Element) -> bool {
    get_prop(el.as_ref(), "animate").is_function()
}

pub fn cancel_animation(anim: &JsValue) {
    if anim.is_null() || anim.is_undefined() {
        return;
    }
    let _ = call_method(anim, "cancel", &[]);
}

/// Owns a DOM event listener and removes it automatically when dropped.
pub struct ListenerGuard {
    target: EventTarget,
    event: &'static str,
    closure: Option<Closure<dyn FnMut(Event)>>,
}

impl ListenerGuard {
    pub fn attach(
        target: EventTarget,
        event: &'static str,
        handler: impl FnMut(Event) + 'static,
    ) -> Self {
        let closure = Closure::wrap(Box::new(handler) as Box<dyn FnMut(Event)>);
        let _ = target.add_event_listener_with_callback(event, closure.as_ref().unchecked_ref());
        Self {
            target,
            event,
            closure: Some(closure),
        }
    }
}

impl Drop for ListenerGuard {
    fn drop(&mut self) {
        if let Some(closure) = self.closure.take() {
            let _ = self
                .target
                .remove_event_listener_with_callback(self.event, closure.as_ref().unchecked_ref());
        }
    }
}
