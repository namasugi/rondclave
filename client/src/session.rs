mod boot;
mod push;

use std::cell::RefCell;

use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlButtonElement, HtmlElement, HtmlInputElement};

use crate::dom::{call, document, get, set, t};
use crate::runtime::{id, invoke, read, try_invoke};

pub(crate) type LabelCb = RcLabelCb;
pub(crate) struct RcLabelCb {
    cb: RefCell<Option<Closure<dyn FnMut() -> JsValue>>>,
}

impl RcLabelCb {
    pub(crate) const fn new() -> Self {
        Self {
            cb: RefCell::new(None),
        }
    }

    pub(crate) fn set_ui_label(&self, node: &Element, key: String) {
        let closure = Closure::wrap(
            Box::new(move || JsValue::from_str(&t(&key))) as Box<dyn FnMut() -> JsValue>
        );
        let _ = try_invoke(
            "setUiLabel",
            &[node.clone().into(), closure.as_ref().clone()],
        );
        // Replace only after setUiLabel has synchronously swapped uiLabels.set(node, ...).
        *self.cb.borrow_mut() = Some(closure);
    }
}

thread_local! {
    static END_SESSION_MSG: RefCell<Option<Closure<dyn FnMut() -> JsValue>>> =
        const { RefCell::new(None) };
}

pub(crate) fn is_nullish(v: &JsValue) -> bool {
    v.is_null() || v.is_undefined()
}

pub(crate) fn is_strict_true(v: &JsValue) -> bool {
    v.as_bool() == Some(true)
}

pub(crate) fn is_truthy(v: &JsValue) -> bool {
    v.is_truthy()
}

pub(crate) fn is_owner() -> bool {
    is_truthy(&invoke("isOwner", &[]))
}

pub(crate) fn same_js(a: &JsValue, b: &JsValue) -> bool {
    js_sys::Object::is(a, b)
}

pub(crate) fn same_session(session: &JsValue) -> bool {
    same_js(&read("sessionVersion"), session)
}

pub(crate) fn err_status(err: &JsValue) -> Option<f64> {
    if is_nullish(err) {
        None
    } else {
        get(err, "status").as_f64()
    }
}

pub(crate) fn err_code(err: &JsValue) -> Option<String> {
    if is_nullish(err) {
        None
    } else {
        get(err, "code").as_string()
    }
}

pub(crate) fn end_session_with_key(key: &'static str) {
    let closure =
        Closure::wrap(Box::new(move || JsValue::from_str(&t(key))) as Box<dyn FnMut() -> JsValue>);
    let _ = try_invoke("endSession", &[closure.as_ref().clone()]);
    END_SESSION_MSG.with(|slot| {
        *slot.borrow_mut() = Some(closure);
    });
}

pub(crate) fn end_session_explain(err: JsValue) {
    let closure = Closure::wrap(Box::new(move || {
        try_invoke("explain", std::slice::from_ref(&err)).unwrap_or(JsValue::UNDEFINED)
    }) as Box<dyn FnMut() -> JsValue>);
    let _ = try_invoke("endSession", &[closure.as_ref().clone()]);
    END_SESSION_MSG.with(|slot| {
        *slot.borrow_mut() = Some(closure);
    });
}

pub(crate) fn end_session_plain() {
    let _ = try_invoke("endSession", &[]);
}

pub(crate) fn set_hidden(el: &Element, hidden: bool) {
    if let Some(html) = el.dyn_ref::<HtmlElement>() {
        html.set_hidden(hidden);
    } else {
        set(el.as_ref(), "hidden", &JsValue::from_bool(hidden));
    }
}

pub(crate) fn set_disabled(el: &Element, disabled: bool) {
    if let Some(btn) = el.dyn_ref::<HtmlButtonElement>() {
        btn.set_disabled(disabled);
    } else if let Some(input) = el.dyn_ref::<HtmlInputElement>() {
        input.set_disabled(disabled);
    } else {
        set(el.as_ref(), "disabled", &JsValue::from_bool(disabled));
    }
}

pub(crate) fn is_disabled(el: &Element) -> bool {
    if let Some(btn) = el.dyn_ref::<HtmlButtonElement>() {
        btn.disabled()
    } else if let Some(input) = el.dyn_ref::<HtmlInputElement>() {
        input.disabled()
    } else {
        is_truthy(&get(el.as_ref(), "disabled"))
    }
}

pub(crate) fn set_checked(el: &Element, checked: bool) {
    if let Some(input) = el.dyn_ref::<HtmlInputElement>() {
        input.set_checked(checked);
    } else {
        set(el.as_ref(), "checked", &JsValue::from_bool(checked));
    }
}

pub(crate) fn is_checked(el: &Element) -> bool {
    if let Some(input) = el.dyn_ref::<HtmlInputElement>() {
        input.checked()
    } else {
        is_truthy(&get(el.as_ref(), "checked"))
    }
}

pub(crate) fn assign_obj(target: &js_sys::Object, source: &JsValue) {
    if source.is_object() && !source.is_null() {
        let _ = js_sys::Object::assign(target, source.unchecked_ref());
    }
}

pub(crate) fn set_onclick(el: &Element, handler: impl FnMut(web_sys::Event) + 'static) {
    set_prop_handler(el, "onclick", handler);
}

pub(crate) fn set_prop_handler(
    el: &Element,
    prop: &str,
    handler: impl FnMut(web_sys::Event) + 'static,
) {
    let closure = Closure::wrap(Box::new(handler) as Box<dyn FnMut(web_sys::Event)>);
    set(el.as_ref(), prop, closure.as_ref());
    let key = js_sys::Symbol::for_("rondclave.listeners.v1");
    let js_fn = closure.into_js_value();
    let arr = match js_sys::Reflect::get(el.as_ref(), key.as_ref()) {
        Ok(val) if js_sys::Array::is_array(&val) => val.unchecked_into::<js_sys::Array>(),
        _ => {
            let fresh = js_sys::Array::new();
            let _ = js_sys::Reflect::set(el.as_ref(), key.as_ref(), fresh.as_ref());
            fresh
        }
    };
    arr.push(&js_fn);
}

pub(crate) fn is_thenable(val: &JsValue) -> bool {
    val.is_instance_of::<js_sys::Promise>()
        || (val.is_object() && !val.is_null() && get(val, "then").is_function())
}

pub(crate) async fn call_method_async(
    obj: &JsValue,
    name: &str,
    args: &[JsValue],
) -> Result<JsValue, JsValue> {
    let func_val = get(obj, name);
    let Some(func) = func_val.dyn_ref::<js_sys::Function>() else {
        return Err(js_sys::TypeError::new(&format!("{name} is not a function")).into());
    };
    let arr = js_sys::Array::new_with_length(args.len() as u32);
    for (idx, arg) in args.iter().enumerate() {
        arr.set(idx as u32, arg.clone());
    }
    let val = js_sys::Reflect::apply(func, obj, &arr)?;
    if is_thenable(&val) {
        wasm_bindgen_futures::JsFuture::from(js_sys::Promise::resolve(&val)).await
    } else {
        Ok(val)
    }
}

pub(crate) fn call_method_try(
    obj: &JsValue,
    name: &str,
    args: &[JsValue],
) -> Result<JsValue, JsValue> {
    let func_val = get(obj, name);
    let Some(func) = func_val.dyn_ref::<js_sys::Function>() else {
        return Err(js_sys::TypeError::new(&format!("{name} is not a function")).into());
    };
    let arr = js_sys::Array::new_with_length(args.len() as u32);
    for (idx, arg) in args.iter().enumerate() {
        arr.set(idx as u32, arg.clone());
    }
    js_sys::Reflect::apply(func, obj, &arr)
}

pub(crate) fn run_async(
    control: Option<&Element>,
    fut: impl std::future::Future<Output = Result<(), JsValue>> + 'static,
) -> js_sys::Promise {
    let cb = Closure::once(move || {
        wasm_bindgen_futures::future_to_promise(async move {
            fut.await?;
            Ok(JsValue::UNDEFINED)
        })
    });
    let res = match control {
        Some(el) => try_invoke("run", &[cb.as_ref().clone(), el.clone().into()]),
        None => try_invoke("run", &[cb.as_ref().clone()]),
    };
    drop(cb);
    match res {
        Ok(val) => js_sys::Promise::resolve(&val),
        Err(err) => js_sys::Promise::reject(&err),
    }
}

pub(crate) fn settings_route() -> Option<String> {
    let sv = read("settingsView");
    call(&sv, "route", &[]).as_string()
}

pub(crate) fn window() -> web_sys::Window {
    web_sys::window().expect("window should exist")
}

pub(crate) fn push_sw_url() -> Result<String, JsValue> {
    let origin = window().location().origin()?;
    Ok(web_sys::Url::new_with_base("/push-sw.js", &origin)?.href())
}

pub(crate) fn id_el(name: &str) -> Element {
    id(name)
}

pub(crate) fn doc() -> web_sys::Document {
    document()
}

#[wasm_bindgen(js_name = "start")]
pub fn start() -> js_sys::Promise {
    wasm_bindgen_futures::future_to_promise(boot::start_inner())
}

#[wasm_bindgen(js_name = "passkeyRequest")]
pub fn passkey_request(op: JsValue, args: JsValue, mode: JsValue) -> js_sys::Promise {
    wasm_bindgen_futures::future_to_promise(boot::passkey_request_inner(op, args, mode))
}

#[wasm_bindgen(js_name = "createAuth")]
pub fn create_auth() -> JsValue {
    boot::create_auth_inner()
}

#[wasm_bindgen(js_name = "mountWebPush")]
pub fn mount_web_push() -> JsValue {
    push::mount_web_push()
}

#[wasm_bindgen(js_name = "initSessionLogout")]
pub fn init_session_logout() {
    boot::init_logout_inner();
}
