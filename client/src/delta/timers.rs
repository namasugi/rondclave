use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

use crate::dom;
use crate::runtime;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TimerSlot {
    Expiry,
    Retry,
    Scope,
    Quota,
    PeerHealth,
    PeerScopeAck,
    PeerFlush,
}

struct LiveTimer {
    id: u64,
    slot: TimerSlot,
    closure: Closure<dyn FnMut()>,
}

struct WsHandlers {
    socket: JsValue,
    _onopen: Closure<dyn FnMut()>,
    _onmessage: Closure<dyn FnMut(JsValue)>,
    _onclose: Closure<dyn FnMut(JsValue)>,
    _onerror: Closure<dyn FnMut()>,
}

thread_local! {
    static NEXT_TIMER_ID: RefCell<u64> = const { RefCell::new(1) };
    static LIVE_TIMERS: RefCell<Vec<LiveTimer>> = const { RefCell::new(Vec::new()) };
    static RUNNING_TIMERS: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
    static RETIRED_TIMERS: RefCell<Vec<Closure<dyn FnMut()>>> = const { RefCell::new(Vec::new()) };

    static WS_DEPTH: RefCell<u32> = const { RefCell::new(0) };
    static LIVE_WS: RefCell<Option<WsHandlers>> = const { RefCell::new(None) };
    static RETIRED_WS: RefCell<Vec<WsHandlers>> = const { RefCell::new(Vec::new()) };
}

fn sweep_retired_timers() {
    let can_sweep = RUNNING_TIMERS.with(|r| r.borrow().is_empty());
    if can_sweep {
        RETIRED_TIMERS.with(|retired| retired.borrow_mut().clear());
    }
}

fn sweep_retired_ws() {
    let can_sweep = WS_DEPTH.with(|d| *d.borrow() == 0);
    if can_sweep {
        RETIRED_WS.with(|retired| retired.borrow_mut().clear());
    }
}

fn js_set_timeout(cb: &js_sys::Function, ms: f64) -> JsValue {
    runtime::try_invoke("setTimeout", &[cb.clone().into(), JsValue::from_f64(ms)])
        .unwrap_or(JsValue::UNDEFINED)
}

fn js_clear_timeout(handle: &JsValue) {
    if handle.is_null() || handle.is_undefined() {
        return;
    }
    let _ = runtime::try_invoke("clearTimeout", std::slice::from_ref(handle));
}

fn clear_slot_entry(slot: TimerSlot) {
    let can_drop = RUNNING_TIMERS.with(|r| r.borrow().is_empty());
    let removed: Vec<LiveTimer> = LIVE_TIMERS.with(|timers| {
        let mut list = timers.borrow_mut();
        let mut out = Vec::new();
        let mut idx = 0;
        while idx < list.len() {
            let is_running = RUNNING_TIMERS.with(|r| r.borrow().contains(&list[idx].id));
            if list[idx].slot == slot && !is_running {
                out.push(list.swap_remove(idx));
            } else {
                idx += 1;
            }
        }
        out
    });
    if !can_drop {
        RETIRED_TIMERS.with(|retired| {
            let mut pool = retired.borrow_mut();
            for entry in removed {
                pool.push(entry.closure);
            }
        });
    }
}

pub(crate) fn clear_named_timeout(slot: TimerSlot, global_name: &str) {
    sweep_retired_timers();
    let handle = runtime::read(global_name);
    js_clear_timeout(&handle);
    clear_slot_entry(slot);
    runtime::write(global_name, &JsValue::NULL);
}

pub(crate) fn clear_peer_timeout(slot: TimerSlot, peer: &JsValue, prop: &str) {
    sweep_retired_timers();
    let handle = dom::get(peer, prop);
    js_clear_timeout(&handle);
    clear_slot_entry(slot);
    dom::set(peer, prop, &JsValue::NULL);
}

pub(crate) fn set_slot_timeout(slot: TimerSlot, ms: f64, f: impl FnOnce() + 'static) -> JsValue {
    sweep_retired_timers();
    clear_slot_entry(slot);
    let timer_id = NEXT_TIMER_ID.with(|next| {
        let mut guard = next.borrow_mut();
        let id = *guard;
        *guard += 1;
        id
    });
    let callback = Rc::new(RefCell::new(Some(Box::new(f) as Box<dyn FnOnce()>)));
    let callback_ref = callback.clone();
    let closure = Closure::wrap(Box::new(move || {
        RUNNING_TIMERS.with(|r| r.borrow_mut().push(timer_id));
        let task = callback_ref.borrow_mut().take();
        if let Some(run) = task {
            run();
        }
        RUNNING_TIMERS.with(|r| {
            let mut stack = r.borrow_mut();
            if let Some(pos) = stack.iter().rposition(|id| *id == timer_id) {
                stack.remove(pos);
            }
        });
        let finished = LIVE_TIMERS.with(|timers| {
            let mut list = timers.borrow_mut();
            list.iter()
                .position(|entry| entry.id == timer_id)
                .map(|pos| list.swap_remove(pos))
        });
        if let Some(entry) = finished {
            RETIRED_TIMERS.with(|retired| retired.borrow_mut().push(entry.closure));
        }
    }) as Box<dyn FnMut()>);
    let js_fn = closure.as_ref().unchecked_ref::<js_sys::Function>().clone();
    LIVE_TIMERS.with(|timers| {
        timers.borrow_mut().push(LiveTimer {
            id: timer_id,
            slot,
            closure,
        });
    });
    js_set_timeout(&js_fn, ms)
}

pub(crate) fn set_named_timeout(
    slot: TimerSlot,
    global_name: &str,
    ms: f64,
    f: impl FnOnce() + 'static,
) {
    let old = runtime::read(global_name);
    js_clear_timeout(&old);
    let handle = set_slot_timeout(slot, ms, f);
    runtime::write(global_name, &handle);
}

pub(crate) fn set_peer_timeout(
    slot: TimerSlot,
    peer: &JsValue,
    prop: &str,
    ms: f64,
    f: impl FnOnce() + 'static,
) {
    let old = dom::get(peer, prop);
    js_clear_timeout(&old);
    let handle = set_slot_timeout(slot, ms, f);
    dom::set(peer, prop, &handle);
}

pub(crate) fn install_ws_handlers(
    socket: &JsValue,
    mut onopen: impl FnMut() + 'static,
    mut onmessage: impl FnMut(JsValue) + 'static,
    mut onclose: impl FnMut(JsValue) + 'static,
    mut onerror: impl FnMut() + 'static,
) {
    clear_ws_handlers();
    let onopen_cb = Closure::wrap(Box::new(move || {
        WS_DEPTH.with(|d| *d.borrow_mut() += 1);
        onopen();
        WS_DEPTH.with(|d| *d.borrow_mut() -= 1);
    }) as Box<dyn FnMut()>);
    let onmessage_cb = Closure::wrap(Box::new(move |event: JsValue| {
        WS_DEPTH.with(|d| *d.borrow_mut() += 1);
        onmessage(event);
        WS_DEPTH.with(|d| *d.borrow_mut() -= 1);
    }) as Box<dyn FnMut(JsValue)>);
    let onclose_cb = Closure::wrap(Box::new(move |event: JsValue| {
        WS_DEPTH.with(|d| *d.borrow_mut() += 1);
        onclose(event);
        WS_DEPTH.with(|d| *d.borrow_mut() -= 1);
    }) as Box<dyn FnMut(JsValue)>);
    let onerror_cb = Closure::wrap(Box::new(move || {
        WS_DEPTH.with(|d| *d.borrow_mut() += 1);
        onerror();
        WS_DEPTH.with(|d| *d.borrow_mut() -= 1);
    }) as Box<dyn FnMut()>);

    dom::set(socket, "onopen", onopen_cb.as_ref());
    dom::set(socket, "onmessage", onmessage_cb.as_ref());
    dom::set(socket, "onclose", onclose_cb.as_ref());
    dom::set(socket, "onerror", onerror_cb.as_ref());

    LIVE_WS.with(|cell| {
        *cell.borrow_mut() = Some(WsHandlers {
            socket: socket.clone(),
            _onopen: onopen_cb,
            _onmessage: onmessage_cb,
            _onclose: onclose_cb,
            _onerror: onerror_cb,
        });
    });
}

pub(crate) fn clear_ws_handlers() {
    sweep_retired_ws();
    let old = LIVE_WS.with(|cell| cell.borrow_mut().take());
    if let Some(handlers) = old {
        dom::set(&handlers.socket, "onopen", &JsValue::NULL);
        dom::set(&handlers.socket, "onmessage", &JsValue::NULL);
        dom::set(&handlers.socket, "onclose", &JsValue::NULL);
        dom::set(&handlers.socket, "onerror", &JsValue::NULL);
        let in_callback = WS_DEPTH.with(|d| *d.borrow() > 0);
        if in_callback {
            RETIRED_WS.with(|retired| retired.borrow_mut().push(handlers));
        }
    }
}
