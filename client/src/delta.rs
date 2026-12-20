mod expiry;
mod rooms;
mod timers;
mod transport;

use std::cell::RefCell;
use std::future::Future;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

use crate::dom;
use crate::runtime;

pub(crate) const MAX_PENDING_DELTAS: usize = 48;
pub(crate) const DELTA_HEARTBEAT_MS: f64 = 45_000.0;
pub(crate) const DELTA_TIMEOUT_MS: f64 = 12_000.0;
pub(crate) const MAX_TIMEOUT_MS: f64 = 2_147_483_647.0;
pub(crate) const MAX_SESSION_TTL_S: f64 = 90.0 * 86_400.0 + 3_600.0;
pub(crate) const MAX_DELTA_FRAME_LEN: usize = 274_432;
pub(crate) const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

thread_local! {
    static MSG_SESSION_EXPIRED: RefCell<Option<JsValue>> = const { RefCell::new(None) };
    static MSG_SESSION_CHANGED: RefCell<Option<JsValue>> = const { RefCell::new(None) };
}

pub(crate) fn js_now() -> f64 {
    let date = runtime::read("Date");
    dom::call(&date, "now", &[])
        .as_f64()
        .unwrap_or_else(js_sys::Date::now)
}

pub(crate) fn js_random() -> f64 {
    let math = runtime::read("Math");
    dom::call(&math, "random", &[])
        .as_f64()
        .unwrap_or_else(js_sys::Math::random)
}

pub(crate) fn is_visible() -> bool {
    runtime::try_invoke("visible", &[])
        .map(|val| val.is_truthy())
        .unwrap_or(false)
}

pub(crate) fn is_safe_integer(val: &JsValue) -> bool {
    val.as_f64()
        .map(|n| n.is_finite() && n.fract() == 0.0 && n.abs() <= MAX_SAFE_INTEGER)
        .unwrap_or(false)
}

pub(crate) fn is_hex_32(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(crate) fn is_delta_admission(value: &str) -> bool {
    value.len() == 113
        && value.starts_with("rcd3_")
        && value.as_bytes()[5..]
            .iter()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
}

pub(crate) fn js_eq(a: &JsValue, b: &JsValue) -> bool {
    if let (Some(an), Some(bn)) = (a.as_f64(), b.as_f64()) {
        return an == bn;
    }
    js_sys::Object::is(a, b)
}

pub(crate) fn js_bool_default_false(val: &JsValue) -> bool {
    if val.is_undefined() {
        false
    } else {
        val.is_truthy()
    }
}

pub(crate) fn nullish_default(val: &JsValue, fallback: JsValue) -> JsValue {
    if val.is_null() || val.is_undefined() {
        fallback
    } else {
        val.clone()
    }
}

pub(crate) fn js_number(val: &JsValue) -> f64 {
    if let Some(n) = val.as_f64() {
        return n;
    }
    if let Some(b) = val.as_bool() {
        return if b { 1.0 } else { 0.0 };
    }
    let ctor = runtime::read("Number");
    if let Some(func) = ctor.dyn_ref::<js_sys::Function>() {
        if let Ok(res) = func.call1(&JsValue::UNDEFINED, val) {
            return res.as_f64().unwrap_or(f64::NAN);
        }
    }
    f64::NAN
}

pub(crate) fn js_json_stringify(val: &JsValue) -> Option<String> {
    js_sys::JSON::stringify(val)
        .ok()
        .and_then(|s| s.as_string())
}

pub(crate) fn js_error(msg: &str) -> JsValue {
    js_sys::Error::new(msg).into()
}

pub(crate) fn js_assign(target: &JsValue, source: &JsValue) {
    if target.is_object() && !target.is_null() && source.is_object() && !source.is_null() {
        let _ = js_sys::Object::assign(
            target.unchecked_ref::<js_sys::Object>(),
            source.unchecked_ref::<js_sys::Object>(),
        );
    }
}

pub(crate) fn bump_global(name: &str) -> f64 {
    let next = runtime::read(name).as_f64().unwrap_or(0.0) + 1.0;
    runtime::write(name, &JsValue::from_f64(next));
    next
}

pub(crate) fn abort_all_requests() {
    let requests = runtime::read("requests");
    if let Ok(Some(iter)) = js_sys::try_iter(&requests) {
        for item in iter.flatten() {
            let _ = dom::call(&item, "abort", &[]);
        }
    }
}

pub(crate) fn get_el(id: &str) -> JsValue {
    runtime::invoke("$", &[JsValue::from_str(id)])
}

pub(crate) fn session_message_callback(expired: bool) -> JsValue {
    let (key, slot) = if expired {
        ("auth.sessionExpired", &MSG_SESSION_EXPIRED)
    } else {
        ("auth.sessionChanged", &MSG_SESSION_CHANGED)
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

pub(crate) fn end_session(expired: bool) -> JsValue {
    let cb = session_message_callback(expired);
    runtime::try_invoke("endSession", &[cb]).unwrap_or(JsValue::UNDEFINED)
}

pub(crate) fn try_call_method(
    obj: &JsValue,
    name: &str,
    args: &[JsValue],
) -> Result<JsValue, JsValue> {
    let func_val = js_sys::Reflect::get(obj, &JsValue::from_str(name))?;
    let Some(func) = func_val.dyn_ref::<js_sys::Function>() else {
        return Err(js_sys::TypeError::new(&format!("{name} is not a function")).into());
    };
    let arr = js_sys::Array::new_with_length(args.len() as u32);
    for (idx, arg) in args.iter().enumerate() {
        arr.set(idx as u32, arg.clone());
    }
    js_sys::Reflect::apply(func, obj, &arr)
}

pub(crate) fn construct_global(name: &str, args: &[JsValue]) -> Result<JsValue, JsValue> {
    let ctor_val = runtime::read(name);
    let Some(ctor) = ctor_val.dyn_ref::<js_sys::Function>() else {
        return Err(js_sys::TypeError::new(&format!("{name} is not a constructor")).into());
    };
    let arr = js_sys::Array::new_with_length(args.len() as u32);
    for (idx, arg) in args.iter().enumerate() {
        arr.set(idx as u32, arg.clone());
    }
    js_sys::Reflect::construct(ctor, &arr)
}

pub(crate) async fn await_thenable(val: JsValue) -> Result<JsValue, JsValue> {
    let is_thenable = val.is_instance_of::<js_sys::Promise>()
        || (val.is_object()
            && !val.is_null()
            && js_sys::Reflect::get(&val, &JsValue::from_str("then"))
                .map(|then| then.is_function())
                .unwrap_or(false));
    if is_thenable {
        wasm_bindgen_futures::JsFuture::from(js_sys::Promise::resolve(&val)).await
    } else {
        Ok(val)
    }
}

pub(crate) async fn run_task(fut: impl Future<Output = Result<JsValue, JsValue>>) {
    let session = runtime::read("sessionVersion");
    if let Err(err) = fut.await {
        if js_eq(&session, &runtime::read("sessionVersion")) {
            let msg = runtime::invoke("explain", &[err]);
            let _ = runtime::try_invoke("notice", &[msg]);
        }
    }
}

pub(crate) fn map_get(map: &JsValue, key: &JsValue) -> JsValue {
    dom::call(map, "get", std::slice::from_ref(key))
}

pub(crate) fn map_has(map: &JsValue, key: &JsValue) -> bool {
    dom::call(map, "has", std::slice::from_ref(key)).is_truthy()
}

pub(crate) fn map_set(map: &JsValue, key: &JsValue, val: &JsValue) {
    let _ = dom::call(map, "set", &[key.clone(), val.clone()]);
}

pub(crate) fn map_size(map: &JsValue) -> usize {
    if map.is_null() || map.is_undefined() {
        return 0;
    }
    dom::get(map, "size").as_f64().unwrap_or(0.0).max(0.0) as usize
}

pub(crate) fn ensure_map_prop(obj: &JsValue, prop: &str) -> JsValue {
    let existing = dom::get(obj, prop);
    if !existing.is_null() && !existing.is_undefined() {
        return existing;
    }
    let fresh: JsValue = js_sys::Map::new().into();
    dom::set(obj, prop, &fresh);
    fresh
}

pub(crate) fn delta_room() -> JsValue {
    let active = runtime::read("active");
    if active.is_null() || active.is_undefined() || dom::get(&active, "archive").is_truthy() {
        return JsValue::NULL;
    }
    nullish_default(&dom::get(&active, "id"), JsValue::NULL)
}

#[wasm_bindgen(js_name = "deltaRoom")]
pub fn delta_room_export() -> JsValue {
    delta_room()
}
