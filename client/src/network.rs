mod control;
mod request;

use std::cell::RefCell;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{future_to_promise, JsFuture};

use crate::dom;
use crate::runtime;

pub(crate) const LOCK_PREFERENCE: &str = "rondclave.returnLock";

thread_local! {
    static MSG_SESSION_EXPIRED: RefCell<Option<JsValue>> = const { RefCell::new(None) };
    static MSG_SESSION_CHANGED: RefCell<Option<JsValue>> = const { RefCell::new(None) };
}

pub(crate) fn js_error(message: &str) -> JsValue {
    js_sys::Error::new(message).into()
}

pub(crate) fn js_type_error(message: &str) -> JsValue {
    js_sys::TypeError::new(message).into()
}

pub(crate) fn error_with_code(message: &str, code: &JsValue, status: Option<u16>) -> JsValue {
    let err = js_sys::Error::new(message);
    dom::set(err.as_ref(), "code", code);
    if let Some(code_num) = status {
        dom::set(err.as_ref(), "status", &JsValue::from_f64(code_num as f64));
    }
    err.into()
}

pub(crate) fn is_hex_64(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(crate) fn is_valid_ttl_token(value: &str) -> bool {
    let bytes = value.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 8
        && (b'1'..=b'9').contains(&bytes[0])
        && bytes[1..].iter().all(|b| b.is_ascii_digit())
}

pub(crate) fn js_to_string(val: &JsValue) -> String {
    if let Some(s) = val.as_string() {
        return s;
    }
    if let Ok(ctor) = js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str("String")) {
        if let Some(f) = ctor.dyn_ref::<js_sys::Function>() {
            if let Ok(res) = f.call1(&JsValue::UNDEFINED, val) {
                if let Some(s) = res.as_string() {
                    return s;
                }
            }
        }
    }
    String::new()
}

pub(crate) fn js_to_number(val: &JsValue) -> f64 {
    if let Some(n) = val.as_f64() {
        return n;
    }
    if let Ok(ctor) = js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str("Number")) {
        if let Some(f) = ctor.dyn_ref::<js_sys::Function>() {
            if let Ok(res) = f.call1(&JsValue::UNDEFINED, val) {
                return res.as_f64().unwrap_or(f64::NAN);
            }
        }
    }
    f64::NAN
}

pub(crate) fn try_call_method(
    obj: &JsValue,
    name: &str,
    args: &[JsValue],
) -> Result<JsValue, JsValue> {
    let func_val = js_sys::Reflect::get(obj, &JsValue::from_str(name))?;
    let func = func_val
        .dyn_ref::<js_sys::Function>()
        .ok_or_else(|| js_type_error(&format!("{name} is not a function")))?;
    let arr = js_sys::Array::new_with_length(args.len() as u32);
    for (idx, arg) in args.iter().enumerate() {
        arr.set(idx as u32, arg.clone());
    }
    js_sys::Reflect::apply(func, obj, &arr)
}

pub(crate) fn format_js_locale(val: &JsValue, max_fraction_digits: Option<u32>) -> String {
    let loc = runtime::invoke("locale", &[]);
    if let Ok(num_ctor) = js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str("Number")) {
        if let Ok(proto) = js_sys::Reflect::get(&num_ctor, &JsValue::from_str("prototype")) {
            if let Ok(to_locale_val) =
                js_sys::Reflect::get(&proto, &JsValue::from_str("toLocaleString"))
            {
                if let Some(to_locale_fn) = to_locale_val.dyn_ref::<js_sys::Function>() {
                    let args = match max_fraction_digits {
                        Some(max) => {
                            let opts = runtime::obj(&[(
                                "maximumFractionDigits",
                                JsValue::from_f64(max as f64),
                            )]);
                            js_sys::Array::of2(&loc, &opts)
                        }
                        None => js_sys::Array::of1(&loc),
                    };
                    let target = if val.as_f64().is_some() {
                        val.clone()
                    } else {
                        JsValue::from_f64(js_to_number(val))
                    };
                    if let Ok(res) = js_sys::Reflect::apply(to_locale_fn, &target, &args) {
                        if let Some(s) = res.as_string() {
                            return s;
                        }
                    }
                }
            }
        }
    }
    js_to_string(val)
}

pub(crate) fn format_number_locale(value: f64, max_fraction_digits: Option<u32>) -> String {
    format_js_locale(&JsValue::from_f64(value), max_fraction_digits)
}

pub(crate) fn error_message_for_code(code: &JsValue) -> String {
    let errors = runtime::read("errors");
    if errors.is_object() && !errors.is_null() {
        let is_own = js_sys::Reflect::get_own_property_descriptor(
            errors.unchecked_ref::<js_sys::Object>(),
            code,
        )
        .map(|desc| !desc.is_undefined())
        .unwrap_or(false);
        if is_own {
            if let Ok(key_val) = js_sys::Reflect::get(&errors, code) {
                if let Some(key) = key_val.as_string() {
                    return dom::t(&key);
                }
            }
        }
    }
    dom::t("error.serverUnknown")
}

pub(crate) fn set_disabled(el: &JsValue, disabled: bool) {
    if let Some(btn) = el.dyn_ref::<web_sys::HtmlButtonElement>() {
        btn.set_disabled(disabled);
    } else if let Some(input) = el.dyn_ref::<web_sys::HtmlInputElement>() {
        input.set_disabled(disabled);
    } else if let Some(select) = el.dyn_ref::<web_sys::HtmlSelectElement>() {
        select.set_disabled(disabled);
    } else if let Some(fs) = el.dyn_ref::<web_sys::HtmlFieldSetElement>() {
        fs.set_disabled(disabled);
    } else {
        dom::set(el, "disabled", &JsValue::from_bool(disabled));
    }
}

pub(crate) fn session_message_callback(slot_expired: bool) -> JsValue {
    let key = if slot_expired {
        "auth.sessionExpired"
    } else {
        "auth.sessionChanged"
    };
    let slot = if slot_expired {
        &MSG_SESSION_EXPIRED
    } else {
        &MSG_SESSION_CHANGED
    };
    slot.with(|cell| {
        let mut guard = cell.borrow_mut();
        if let Some(existing) = guard.as_ref() {
            return existing.clone();
        }
        let cb = Closure::wrap(Box::new(move || dom::t(key)) as Box<dyn FnMut() -> String>);
        let js_fn = cb.into_js_value();
        *guard = Some(js_fn.clone());
        js_fn
    })
}

pub(crate) fn accept_screen_key_impl(result: &JsValue, enabled: bool) -> Result<(), JsValue> {
    let key_val = dom::get(result, "screen_key");
    if enabled {
        let Some(key) = key_val.as_string() else {
            return Err(js_error("lock"));
        };
        if !is_hex_64(&key) {
            return Err(js_error("lock"));
        }
        runtime::write("screenKey", &JsValue::from_str(&key));
    } else {
        runtime::write("screenKey", &JsValue::from_str(""));
    }
    if result.is_null() || result.is_undefined() {
        return Err(js_type_error("Cannot convert undefined or null to object"));
    }
    if result.is_object() {
        let _ = js_sys::Reflect::delete_property(
            result.unchecked_ref::<js_sys::Object>(),
            &JsValue::from_str("screen_key"),
        );
    }
    Ok(())
}

pub(crate) fn explain_val(err: &JsValue) -> Result<String, JsValue> {
    let code = js_sys::Reflect::get(err, &JsValue::from_str("code"))?;
    if code.is_string() {
        Ok(error_message_for_code(&code))
    } else {
        Ok(dom::t("error.connectionUnconfirmed"))
    }
}

#[wasm_bindgen(js_name = "initLock")]
pub fn init_lock() {
    let storage = web_sys::window().and_then(|w| w.local_storage().ok().flatten());
    match storage.and_then(|s| s.get_item(LOCK_PREFERENCE).ok()) {
        Some(value) => {
            let enabled = value.as_deref() == Some("on");
            runtime::write("lockEnabled", &JsValue::from_bool(enabled));
        }
        None => {
            let control = runtime::read("lockControl");
            set_disabled(&control, true);
        }
    }
}

#[wasm_bindgen(js_name = "renderLock")]
pub fn render_lock() {
    let control = runtime::read("lockControl");
    let enabled = runtime::read("lockEnabled").is_truthy();
    let value = if enabled { "on" } else { "off" };
    if let Some(select) = control.dyn_ref::<web_sys::HtmlSelectElement>() {
        select.set_value(value);
    } else {
        dom::set(&control, "value", &JsValue::from_str(value));
    }
}

#[wasm_bindgen(js_name = "acceptScreenKey")]
pub fn accept_screen_key(result: JsValue, enabled: JsValue) -> Result<(), JsValue> {
    accept_screen_key_impl(&result, enabled.is_truthy())
}

#[wasm_bindgen(js_name = "explain")]
pub fn explain(err: JsValue) -> Result<String, JsValue> {
    explain_val(&err)
}

#[wasm_bindgen(js_name = "run")]
pub fn run(f: JsValue, button: JsValue) -> js_sys::Promise {
    let session = runtime::read("sessionVersion");
    let has_button = button.is_truthy();
    if has_button {
        set_disabled(&button, true);
    }
    let sync_result = match f.dyn_ref::<js_sys::Function>() {
        Some(func) => func.call0(&JsValue::UNDEFINED),
        None => Err(js_type_error("fn is not a function")),
    };
    future_to_promise(async move {
        let outcome = match sync_result {
            Ok(val) => {
                if dom::get(&val, "then").is_function() {
                    JsFuture::from(js_sys::Promise::resolve(&val)).await
                } else {
                    Ok(val)
                }
            }
            Err(err) => Err(err),
        };
        let mut final_result = Ok(JsValue::UNDEFINED);
        if let Err(err) = outcome {
            if session == runtime::read("sessionVersion") {
                match explain_val(&err) {
                    Ok(msg) => {
                        if let Err(notice_err) = runtime::try_invoke("notice", &[msg.into()]) {
                            final_result = Err(notice_err);
                        }
                    }
                    Err(explain_err) => {
                        final_result = Err(explain_err);
                    }
                }
            }
        }
        if has_button {
            set_disabled(&button, false);
        }
        final_result
    })
}
