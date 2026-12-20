use super::{
    call_method, clear_named_timeout, collection_size, document_hidden, js_number, location_host,
    location_protocol, navigator_online, opt_get, set_named_timeout, strict_eq, truthy, window,
    TimerSlot,
};
use crate::dom::{document, get, listen, set};
use crate::runtime;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

struct StreamHandlers {
    stream: JsValue,
    _onopen: Closure<dyn FnMut()>,
    _onmessage: Closure<dyn FnMut(web_sys::MessageEvent)>,
    _onerror: Closure<dyn FnMut()>,
    _onclose: Option<Closure<dyn FnMut()>>,
}

struct StreamDepthGuard;

impl StreamDepthGuard {
    fn enter() -> Self {
        STREAM_DEPTH.with(|d| *d.borrow_mut() += 1);
        Self
    }
}

impl Drop for StreamDepthGuard {
    fn drop(&mut self) {
        STREAM_DEPTH.with(|d| {
            let mut depth = d.borrow_mut();
            *depth = depth.saturating_sub(1);
        });
    }
}

thread_local! {
    static LISTENERS_INSTALLED: Cell<bool> = const { Cell::new(false) };
    static REFRESH_ONCLICK_CB: RefCell<Option<Closure<dyn FnMut()>>> = const { RefCell::new(None) };
    static STREAM_DEPTH: RefCell<u32> = const { RefCell::new(0) };
    static STREAM_HANDLERS: RefCell<Option<StreamHandlers>> = const { RefCell::new(None) };
    static RETIRED_STREAMS: RefCell<Vec<StreamHandlers>> = const { RefCell::new(Vec::new()) };
}

fn sweep_retired_streams() {
    let can_sweep = STREAM_DEPTH.with(|d| *d.borrow() == 0);
    if can_sweep {
        RETIRED_STREAMS.with(|retired| retired.borrow_mut().clear());
    }
}

fn retire_stream_handlers() {
    sweep_retired_streams();
    let old = STREAM_HANDLERS.with(|cell| cell.borrow_mut().take());
    if let Some(handlers) = old {
        clear_stream_callbacks(&handlers.stream);
        let in_callback = STREAM_DEPTH.with(|d| *d.borrow() > 0);
        if in_callback {
            RETIRED_STREAMS.with(|retired| retired.borrow_mut().push(handlers));
        }
    }
}

fn set_dirty(val: bool) {
    runtime::write("dirty", &JsValue::from_bool(val));
}

fn is_dirty() -> bool {
    truthy(&runtime::read("dirty"))
}

fn set_refreshing(val: bool) {
    runtime::write("refreshing", &JsValue::from_bool(val));
}

fn is_refreshing() -> bool {
    truthy(&runtime::read("refreshing"))
}

fn get_failures() -> i32 {
    let n = js_number(&runtime::read("failures"));
    if n.is_finite() {
        n.max(0.0) as i32
    } else {
        0
    }
}

fn set_failures(val: i32) {
    runtime::write("failures", &JsValue::from_f64(val as f64));
}

fn clear_stream_callbacks(obj: &JsValue) {
    if obj.is_null() || obj.is_undefined() {
        return;
    }
    set(obj, "onopen", &JsValue::NULL);
    set(obj, "onmessage", &JsValue::NULL);
    set(obj, "onerror", &JsValue::NULL);
    set(obj, "onclose", &JsValue::NULL);
}

pub(crate) fn install_listeners() {
    if let Some(refresh_btn) = runtime::find("refresh") {
        let cb = Closure::wrap(Box::new(|| {
            let btn: JsValue = runtime::find("refresh")
                .map(JsValue::from)
                .unwrap_or(JsValue::NULL);
            let _ = runtime::try_invoke("run", &[runtime::read("refresh"), btn]);
        }) as Box<dyn FnMut()>);
        if let Ok(html_btn) = refresh_btn.dyn_into::<web_sys::HtmlElement>() {
            html_btn.set_onclick(Some(cb.as_ref().unchecked_ref()));
            REFRESH_ONCLICK_CB.with(|cell| {
                *cell.borrow_mut() = Some(cb);
            });
        }
    }

    if LISTENERS_INSTALLED.with(|flag| flag.replace(true)) {
        return;
    }

    listen(document().as_ref(), "visibilitychange", |_| {
        resume_live();
    });

    listen(window().as_ref(), "online", |_| {
        resume_live();
    });

    listen(window().as_ref(), "offline", |_| {
        if truthy(&runtime::read("deltaEnabled")) {
            runtime::invoke("stopDelta", &[]);
        } else {
            stop_live();
        }
        let next_ctrl = js_number(&runtime::read("controlVersion"));
        let val = if next_ctrl.is_finite() {
            next_ctrl + 1.0
        } else {
            1.0
        };
        runtime::write("controlVersion", &JsValue::from_f64(val));
        if !truthy(&runtime::read("controlBusy")) {
            runtime::invoke("unknownControl", &[]);
        }
    });
}

#[wasm_bindgen(js_name = visible)]
pub fn visible() -> bool {
    truthy(&runtime::read("me")) && !document_hidden() && navigator_online()
}

#[wasm_bindgen(js_name = invalidate)]
pub fn invalidate(delay: JsValue) {
    if !visible() || truthy(&runtime::read("deltaEnabled")) {
        return;
    }
    set_dirty(true);
    let has_timer = truthy(&runtime::read("liveTimer"));
    if is_refreshing() || has_timer {
        return;
    }
    let delay_ms = if delay.is_undefined() {
        180.0
    } else {
        let n = js_number(&delay);
        if n.is_finite() {
            n
        } else {
            0.0
        }
    };

    set_named_timeout(TimerSlot::Live, "liveTimer", delay_ms, || {
        runtime::write("liveTimer", &JsValue::NULL);
        if !visible() {
            return;
        }
        let active = runtime::read("active");
        if !truthy(&opt_get(&active, "archive"))
            && (truthy(&opt_get(&active, "loading"))
                || truthy(&opt_get(&active, "pending"))
                || collection_size(&opt_get(&active, "reacting")) > 0)
        {
            invalidate(JsValue::UNDEFINED);
            return;
        }
        set_dirty(false);
        set_refreshing(true);
        wasm_bindgen_futures::spawn_local(async move {
            let _ = runtime::request("run", &[runtime::read("refresh")]).await;
            set_refreshing(false);
            if is_dirty() {
                invalidate(JsValue::UNDEFINED);
            }
        });
    });
}

#[wasm_bindgen(js_name = stopLive)]
pub fn stop_live() {
    runtime::invoke("stopDelta", &[JsValue::from_bool(true)]);
    clear_named_timeout(TimerSlot::Live, "liveTimer");
    clear_named_timeout(TimerSlot::Retry, "retryTimer");
    set_dirty(false);
    let old = runtime::read("stream");
    runtime::write("stream", &JsValue::NULL);
    clear_stream_callbacks(&old);
    retire_stream_handlers();
    if truthy(&old) {
        call_method(&old, "close", &[]);
    }
}

fn schedule_retry() {
    if !visible() {
        return;
    }
    let f = get_failures();
    set_failures(f + 1);
    let delay = 30_000.0_f64.min(1_000.0 * 2.0_f64.powi(f.min(5)));
    let jitter = js_sys::Math::random() * 500.0;
    set_named_timeout(TimerSlot::Retry, "retryTimer", delay + jitter, || {
        runtime::write("retryTimer", &JsValue::NULL);
        connect_live();
    });
}

#[wasm_bindgen(js_name = connectLive)]
pub fn connect_live() {
    if truthy(&runtime::read("stream")) || !visible() {
        return;
    }
    let hint = runtime::read("hintTransport");
    let protocol = location_protocol();
    let cloud = if truthy(&hint) {
        hint.as_string().as_deref() == Some("ws")
    } else {
        protocol == "https:"
    };

    let win = window();
    if cloud {
        if !truthy(&get(win.as_ref(), "WebSocket")) {
            return;
        }
    } else if !truthy(&get(win.as_ref(), "EventSource")) {
        return;
    }

    let current: JsValue = if cloud {
        let scheme = if protocol == "https:" {
            "wss://"
        } else {
            "ws://"
        };
        let url = format!("{scheme}{}/ws", location_host());
        match web_sys::WebSocket::new(&url) {
            Ok(ws) => ws.into(),
            Err(_) => {
                schedule_retry();
                return;
            }
        }
    } else {
        match web_sys::EventSource::new("/events") {
            Ok(es) => es.into(),
            Err(_) => {
                schedule_retry();
                return;
            }
        }
    };

    retire_stream_handlers();
    runtime::write("stream", &current);
    let opened = Rc::new(Cell::new(false));

    let current_open = current.clone();
    let opened_open = opened.clone();
    let onopen = Closure::wrap(Box::new(move || {
        let _guard = StreamDepthGuard::enter();
        if !strict_eq(&runtime::read("stream"), &current_open) {
            return;
        }
        opened_open.set(true);
        set_failures(0);
        invalidate(JsValue::UNDEFINED);
    }) as Box<dyn FnMut()>);

    let current_msg = current.clone();
    let onmessage = Closure::wrap(Box::new(move |event: web_sys::MessageEvent| {
        let _guard = StreamDepthGuard::enter();
        if strict_eq(&runtime::read("stream"), &current_msg)
            && event.data().as_string().as_deref() == Some("update")
        {
            invalidate(JsValue::UNDEFINED);
        }
    }) as Box<dyn FnMut(web_sys::MessageEvent)>);

    let current_err = current.clone();
    let opened_err = opened.clone();
    let lost_fn = Rc::new(move || {
        if !strict_eq(&runtime::read("stream"), &current_err) {
            return;
        }
        runtime::write("stream", &JsValue::NULL);
        clear_stream_callbacks(&current_err);
        retire_stream_handlers();
        call_method(&current_err, "close", &[]);
        if opened_err.get() {
            invalidate(JsValue::UNDEFINED);
        }
        schedule_retry();
    });

    let lost_err = lost_fn.clone();
    let onerror = Closure::wrap(Box::new(move || {
        let _guard = StreamDepthGuard::enter();
        lost_err();
    }) as Box<dyn FnMut()>);

    let onclose = if cloud {
        let lost_close = lost_fn.clone();
        Some(Closure::wrap(Box::new(move || {
            let _guard = StreamDepthGuard::enter();
            lost_close();
        }) as Box<dyn FnMut()>))
    } else {
        None
    };

    set(&current, "onopen", onopen.as_ref());
    set(&current, "onmessage", onmessage.as_ref());
    set(&current, "onerror", onerror.as_ref());
    if let Some(ref close_cb) = onclose {
        set(&current, "onclose", close_cb.as_ref());
    }

    STREAM_HANDLERS.with(|cell| {
        *cell.borrow_mut() = Some(StreamHandlers {
            stream: current,
            _onopen: onopen,
            _onmessage: onmessage,
            _onerror: onerror,
            _onclose: onclose,
        });
    });
}

#[wasm_bindgen(js_name = resumeLive)]
pub fn resume_live() {
    if !document_hidden()
        && truthy(&runtime::read("me"))
        && truthy(&runtime::read("deltaExpiryDeadline"))
    {
        runtime::invoke("armSessionExpiry", &[runtime::read("sessionVersion")]);
    }
    if truthy(&runtime::read("deltaEnabled")) {
        runtime::invoke("resumeDelta", &[]);
        return;
    }
    stop_live();
    if !visible() {
        return;
    }
    set_failures(0);
    connect_live();
    invalidate(JsValue::from_f64(0.0));
}
