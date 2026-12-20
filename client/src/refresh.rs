use crate::dom::{call, document, get, set};
use crate::runtime;
use std::cell::RefCell;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

mod live;
mod presence;
mod sync;
mod watch;

#[allow(unused_imports)]
pub use live::{connect_live, invalidate, resume_live, stop_live, visible};
#[allow(unused_imports)]
pub use presence::{
    apply_presence_frame, clear_room_presence, flush_typing_idle, presence_item_node, pulse_typing,
    render_presence_bar, schedule_presence_cleanup, send_presence_state,
};
#[allow(unused_imports)]
pub use sync::{refresh, refresh_view};
#[allow(unused_imports)]
pub use watch::{apply_sync_watch, sync_receipt_counts, sync_watch};

const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

thread_local! {
    static SESSION_CHANGED_CB: RefCell<Option<Closure<dyn Fn() -> String>>> = const { RefCell::new(None) };
}

#[wasm_bindgen(js_name = initRefresh)]
pub fn init_refresh() {
    live::install_listeners();
}

pub(crate) fn truthy(val: &JsValue) -> bool {
    if val.is_undefined() || val.is_null() {
        return false;
    }
    if let Some(b) = val.as_bool() {
        return b;
    }
    if let Some(n) = val.as_f64() {
        return n != 0.0 && !n.is_nan();
    }
    if let Some(s) = val.as_string() {
        return !s.is_empty();
    }
    true
}

pub(crate) fn strict_eq(a: &JsValue, b: &JsValue) -> bool {
    if let (Some(na), Some(nb)) = (a.as_f64(), b.as_f64()) {
        return na == nb;
    }
    if let (Some(sa), Some(sb)) = (a.as_string(), b.as_string()) {
        return sa == sb;
    }
    if let (Some(ba), Some(bb)) = (a.as_bool(), b.as_bool()) {
        return ba == bb;
    }
    if a.is_null() {
        return b.is_null();
    }
    if a.is_undefined() {
        return b.is_undefined();
    }
    js_sys::Object::is(a, b)
}

pub(crate) fn is_safe_integer(val: &JsValue) -> bool {
    let Some(n) = val.as_f64() else {
        return false;
    };
    n.is_finite() && n.fract() == 0.0 && n.abs() <= MAX_SAFE_INTEGER
}

pub(crate) fn as_safe_int(val: &JsValue) -> Option<i64> {
    if !is_safe_integer(val) {
        return None;
    }
    val.as_f64().map(|n| n as i64)
}

pub(crate) fn js_number(val: &JsValue) -> f64 {
    if val.is_undefined() {
        return f64::NAN;
    }
    if val.is_null() {
        return 0.0;
    }
    if let Some(n) = val.as_f64() {
        return n;
    }
    if let Some(b) = val.as_bool() {
        return if b { 1.0 } else { 0.0 };
    }
    if let Some(s) = val.as_string() {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return 0.0;
        }
        return js_sys::Number::from(val.clone()).value_of();
    }
    js_sys::Number::from(val.clone()).value_of()
}

pub(crate) fn is_hex64(val: &JsValue) -> bool {
    let Some(s) = val.as_string() else {
        return false;
    };
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(crate) fn person_id_valid(id: &str) -> bool {
    let len = id.len();
    (1..=48).contains(&len)
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub(crate) fn has_own(obj: &JsValue, key: &str) -> bool {
    if !obj.is_object() || obj.is_null() {
        return false;
    }
    let key_js = JsValue::from_str(key);
    !js_sys::Object::get_own_property_descriptor::<js_sys::Object>(obj.unchecked_ref(), &key_js)
        .is_undefined()
}

pub(crate) fn is_plain_object_or_non_null_object(val: &JsValue) -> bool {
    val.is_object() && !val.is_null() && !val.is_function()
}

pub(crate) fn opt_get(obj: &JsValue, key: &str) -> JsValue {
    if obj.is_null() || obj.is_undefined() {
        JsValue::UNDEFINED
    } else {
        get(obj, key)
    }
}

pub(crate) fn map_get(map: &JsValue, key: &JsValue) -> JsValue {
    if map.is_null() || map.is_undefined() {
        return JsValue::UNDEFINED;
    }
    if let Some(m) = map.dyn_ref::<js_sys::Map>() {
        m.get(key)
    } else {
        call(map, "get", std::slice::from_ref(key))
    }
}

pub(crate) fn map_set(map: &JsValue, key: &JsValue, val: &JsValue) {
    if map.is_null() || map.is_undefined() {
        return;
    }
    if let Some(m) = map.dyn_ref::<js_sys::Map>() {
        m.set(key, val);
    } else {
        let _ = call(map, "set", &[key.clone(), val.clone()]);
    }
}

pub(crate) fn map_delete(map: &JsValue, key: &JsValue) {
    if map.is_null() || map.is_undefined() {
        return;
    }
    if let Some(m) = map.dyn_ref::<js_sys::Map>() {
        m.delete(key);
    } else {
        let _ = call(map, "delete", std::slice::from_ref(key));
    }
}

pub(crate) fn collection_size(col: &JsValue) -> u32 {
    if col.is_null() || col.is_undefined() {
        return 0;
    }
    if let Some(m) = col.dyn_ref::<js_sys::Map>() {
        return m.size();
    }
    if let Some(s) = col.dyn_ref::<js_sys::Set>() {
        return s.size();
    }
    get(col, "size").as_f64().unwrap_or(0.0).max(0.0) as u32
}

pub(crate) fn iter_values(col: &JsValue) -> Vec<JsValue> {
    if col.is_null() || col.is_undefined() {
        return Vec::new();
    }
    let iter_val = call(col, "values", &[]);
    let source = if iter_val.is_undefined() {
        col.clone()
    } else {
        iter_val
    };
    let mut out = Vec::new();
    if let Ok(Some(iter)) = js_sys::try_iter(&source) {
        for val in iter.flatten() {
            out.push(val);
        }
    }
    out
}

pub(crate) fn iter_entries(col: &JsValue) -> Vec<(JsValue, JsValue)> {
    if col.is_null() || col.is_undefined() {
        return Vec::new();
    }
    let iter_val = call(col, "entries", &[]);
    let mut out = Vec::new();
    if let Ok(Some(iter)) = js_sys::try_iter(&iter_val) {
        for pair in iter.flatten() {
            let arr = js_sys::Array::from(&pair);
            out.push((arr.get(0), arr.get(1)));
        }
    }
    out
}

pub(crate) fn json_stringify_opt(val: &JsValue) -> Option<String> {
    if val.is_undefined() {
        return None;
    }
    js_sys::JSON::stringify(val)
        .ok()
        .and_then(|s| s.as_string())
}

pub(crate) fn js_error(msg: &str) -> JsValue {
    js_sys::Error::new(msg).into()
}

pub(crate) fn ignore_promise(val: JsValue) {
    let is_thenable = val.is_instance_of::<js_sys::Promise>()
        || (val.is_object() && !val.is_null() && get(&val, "then").is_function());
    if is_thenable {
        let promise = js_sys::Promise::resolve(&val);
        wasm_bindgen_futures::spawn_local(async move {
            let _ = wasm_bindgen_futures::JsFuture::from(promise).await;
        });
    }
}

pub(crate) fn ignore_result_promise(res: Result<JsValue, JsValue>) {
    if let Ok(val) = res {
        ignore_promise(val);
    }
}

pub(crate) fn session_changed_fn() -> JsValue {
    SESSION_CHANGED_CB.with(|cell| {
        let mut guard = cell.borrow_mut();
        if guard.is_none() {
            *guard = Some(Closure::wrap(
                Box::new(|| crate::dom::t("auth.sessionChanged")) as Box<dyn Fn() -> String>,
            ));
        }
        guard.as_ref().unwrap().as_ref().clone()
    })
}

pub(crate) fn end_session_changed() -> JsValue {
    runtime::invoke("endSession", &[session_changed_fn()])
}

pub(crate) fn window() -> web_sys::Window {
    web_sys::window().expect("window should exist")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TimerSlot {
    Live,
    Retry,
    TypingIdle,
}

struct LiveTimer {
    id: u64,
    slot: Option<TimerSlot>,
    handle: JsValue,
    closure: Closure<dyn FnMut()>,
}

thread_local! {
    static NEXT_TIMER_ID: RefCell<u64> = const { RefCell::new(1) };
    static LIVE_TIMERS: RefCell<Vec<LiveTimer>> = const { RefCell::new(Vec::new()) };
    static RUNNING_TIMERS: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
    static RETIRED_TIMERS: RefCell<Vec<Closure<dyn FnMut()>>> = const { RefCell::new(Vec::new()) };
}

fn is_running_timer(id: u64) -> bool {
    RUNNING_TIMERS.with(|r| r.borrow().contains(&id))
}

fn sweep_retired_timers() {
    let can_sweep = RUNNING_TIMERS.with(|r| r.borrow().is_empty());
    if can_sweep {
        RETIRED_TIMERS.with(|retired| retired.borrow_mut().clear());
    }
}

fn retire_matching_timers(pred: impl Fn(&LiveTimer) -> bool) {
    let removed: Vec<LiveTimer> = LIVE_TIMERS.with(|timers| {
        let mut list = timers.borrow_mut();
        let mut out = Vec::new();
        let mut idx = 0;
        while idx < list.len() {
            if pred(&list[idx]) && !is_running_timer(list[idx].id) {
                out.push(list.swap_remove(idx));
            } else {
                idx += 1;
            }
        }
        out
    });
    let in_callback = RUNNING_TIMERS.with(|r| !r.borrow().is_empty());
    if in_callback {
        RETIRED_TIMERS.with(|retired| {
            let mut pool = retired.borrow_mut();
            for entry in removed {
                pool.push(entry.closure);
            }
        });
    }
}

fn call_global_set_timeout(cb: &JsValue, delay_ms: f64) -> JsValue {
    let global = js_sys::global();
    let Ok(func_val) = js_sys::Reflect::get(&global, &JsValue::from_str("setTimeout")) else {
        return JsValue::NULL;
    };
    let Some(func) = func_val.dyn_ref::<js_sys::Function>() else {
        return JsValue::NULL;
    };
    let delay = if delay_ms.is_finite() {
        delay_ms.max(0.0)
    } else {
        0.0
    };
    let args = js_sys::Array::of2(cb, &JsValue::from_f64(delay));
    match js_sys::Reflect::apply(func, &global, &args) {
        Ok(handle) if !handle.is_null() && !handle.is_undefined() => handle,
        _ => JsValue::NULL,
    }
}

fn call_global_clear_timeout(id: &JsValue) {
    if id.is_null() || id.is_undefined() {
        return;
    }
    let global = js_sys::global();
    if let Ok(func_val) = js_sys::Reflect::get(&global, &JsValue::from_str("clearTimeout")) {
        if let Some(func) = func_val.dyn_ref::<js_sys::Function>() {
            let args = js_sys::Array::of1(id);
            let _ = js_sys::Reflect::apply(func, &global, &args);
        }
    }
}

pub(crate) fn clear_timeout_js(id: &JsValue) {
    sweep_retired_timers();
    if id.is_null() || id.is_undefined() {
        return;
    }
    call_global_clear_timeout(id);
    retire_matching_timers(|entry| js_sys::Object::is(&entry.handle, id));
}

pub(crate) fn clear_named_timeout(slot: TimerSlot, global_name: &str) {
    sweep_retired_timers();
    let handle = runtime::read(global_name);
    call_global_clear_timeout(&handle);
    let stale_handles: Vec<JsValue> = LIVE_TIMERS.with(|timers| {
        timers
            .borrow()
            .iter()
            .filter(|e| {
                e.slot == Some(slot)
                    && !is_running_timer(e.id)
                    && !e.handle.is_null()
                    && !e.handle.is_undefined()
            })
            .map(|e| e.handle.clone())
            .collect()
    });
    for stale in stale_handles {
        if !js_sys::Object::is(&stale, &handle) {
            call_global_clear_timeout(&stale);
        }
    }
    retire_matching_timers(|entry| {
        entry.slot == Some(slot)
            || (!handle.is_null()
                && !handle.is_undefined()
                && js_sys::Object::is(&entry.handle, &handle))
    });
    runtime::write(global_name, &JsValue::NULL);
}

#[allow(dead_code)]
pub(crate) fn set_timeout_cb(cb: &Closure<dyn FnMut()>, delay_ms: f64) -> JsValue {
    call_global_set_timeout(cb.as_ref(), delay_ms)
}

fn schedule_timeout(
    slot: Option<TimerSlot>,
    delay_ms: f64,
    f: impl FnOnce() + 'static,
) -> (u64, JsValue) {
    sweep_retired_timers();
    if let Some(s) = slot {
        let stale: Vec<JsValue> = LIVE_TIMERS.with(|timers| {
            timers
                .borrow()
                .iter()
                .filter(|e| {
                    e.slot == Some(s)
                        && !is_running_timer(e.id)
                        && !e.handle.is_null()
                        && !e.handle.is_undefined()
                })
                .map(|e| e.handle.clone())
                .collect()
        });
        for h in stale {
            call_global_clear_timeout(&h);
        }
        retire_matching_timers(|entry| entry.slot == Some(s));
    }
    let timer_id = NEXT_TIMER_ID.with(|next| {
        let mut guard = next.borrow_mut();
        let id = *guard;
        *guard += 1;
        id
    });
    let task = std::rc::Rc::new(RefCell::new(Some(Box::new(f) as Box<dyn FnOnce()>)));
    let task_for_cb = task.clone();
    let closure = Closure::wrap(Box::new(move || {
        RUNNING_TIMERS.with(|r| r.borrow_mut().push(timer_id));
        let cb = task_for_cb.borrow_mut().take();
        if let Some(run) = cb {
            run();
        }
        let finished = LIVE_TIMERS.with(|timers| {
            let mut list = timers.borrow_mut();
            list.iter()
                .position(|entry| entry.id == timer_id)
                .map(|pos| list.swap_remove(pos))
        });
        let stack_now_empty = RUNNING_TIMERS.with(|r| {
            let mut stack = r.borrow_mut();
            if let Some(pos) = stack.iter().rposition(|id| *id == timer_id) {
                stack.remove(pos);
            }
            stack.is_empty()
        });
        RETIRED_TIMERS.with(|retired| {
            let mut pool = retired.borrow_mut();
            if stack_now_empty {
                pool.clear();
            }
            if let Some(entry) = finished {
                pool.push(entry.closure);
            }
        });
    }) as Box<dyn FnMut()>);
    let js_cb = closure.as_ref().clone();
    LIVE_TIMERS.with(|timers| {
        timers.borrow_mut().push(LiveTimer {
            id: timer_id,
            slot,
            handle: JsValue::UNDEFINED,
            closure,
        });
    });
    let handle = call_global_set_timeout(&js_cb, delay_ms);
    if handle.is_null() || handle.is_undefined() {
        retire_matching_timers(|entry| entry.id == timer_id);
        task.borrow_mut().take();
        return (timer_id, JsValue::NULL);
    }
    LIVE_TIMERS.with(|timers| {
        let mut list = timers.borrow_mut();
        if let Some(entry) = list.iter_mut().find(|e| e.id == timer_id) {
            entry.handle = handle.clone();
        }
    });
    (timer_id, handle)
}

fn timer_still_live(timer_id: u64) -> bool {
    LIVE_TIMERS.with(|timers| timers.borrow().iter().any(|e| e.id == timer_id))
}

pub(crate) fn set_named_timeout(
    slot: TimerSlot,
    global_name: &str,
    delay_ms: f64,
    f: impl FnOnce() + 'static,
) {
    clear_named_timeout(slot, global_name);
    let (timer_id, handle) = schedule_timeout(Some(slot), delay_ms, f);
    if timer_still_live(timer_id) {
        runtime::write(global_name, &handle);
    }
}

pub(crate) fn set_prop_timeout(
    target: &JsValue,
    prop: &str,
    delay_ms: f64,
    f: impl FnOnce() + 'static,
) {
    let old = get(target, prop);
    clear_timeout_js(&old);
    set(target, prop, &JsValue::NULL);
    let (timer_id, handle) = schedule_timeout(None, delay_ms, f);
    if timer_still_live(timer_id) {
        set(target, prop, &handle);
    }
}

pub(crate) fn document_hidden() -> bool {
    document().hidden()
}

pub(crate) fn document_visibility_state() -> String {
    get(document().as_ref(), "visibilityState")
        .as_string()
        .unwrap_or_default()
}

pub(crate) fn navigator_online() -> bool {
    let nav = window().navigator();
    let online = get(nav.as_ref(), "onLine");
    online.as_bool() != Some(false)
}

pub(crate) fn location_protocol() -> String {
    window().location().protocol().unwrap_or_default()
}

pub(crate) fn location_host() -> String {
    window().location().host().unwrap_or_default()
}

pub(crate) fn read_rooms_list() -> js_sys::Array {
    let val = runtime::read("rooms");
    if js_sys::Array::is_array(&val) {
        val.unchecked_into::<js_sys::Array>()
    } else {
        js_sys::Array::new()
    }
}

pub(crate) fn call_method(obj: &JsValue, method: &str, args: &[JsValue]) -> JsValue {
    call(obj, method, args)
}

pub(crate) async fn call_method_async(
    obj: &JsValue,
    method: &str,
    args: &[JsValue],
) -> Result<JsValue, JsValue> {
    let func_val = get(obj, method);
    let Some(func) = func_val.dyn_ref::<js_sys::Function>() else {
        return Err(js_sys::TypeError::new(&format!("{method} is not a function")).into());
    };
    let arr = js_sys::Array::new_with_length(args.len() as u32);
    for (idx, arg) in args.iter().enumerate() {
        arr.set(idx as u32, arg.clone());
    }
    let val = js_sys::Reflect::apply(func, obj, &arr)?;
    let is_thenable = val.is_instance_of::<js_sys::Promise>()
        || (val.is_object() && !val.is_null() && get(&val, "then").is_function());
    if is_thenable {
        wasm_bindgen_futures::JsFuture::from(js_sys::Promise::resolve(&val)).await
    } else {
        Ok(val)
    }
}

pub(crate) fn ensure_map_prop(obj: &JsValue, key: &str) -> JsValue {
    let existing = get(obj, key);
    if existing.is_null() || existing.is_undefined() {
        let fresh: JsValue = js_sys::Map::new().into();
        set(obj, key, &fresh);
        fresh
    } else {
        existing
    }
}
