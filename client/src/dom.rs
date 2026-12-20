use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

type LocaleHandler = Rc<RefCell<Box<dyn FnMut()>>>;

struct LocaleEntry {
    id: u64,
    root: RootRef,
    was_connected: bool,
    handler: LocaleHandler,
}

enum RootRef {
    Weak(JsValue),
    Strong(web_sys::Element),
}

impl RootRef {
    fn new(el: &web_sys::Element) -> Self {
        let ctor = js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str("WeakRef"));
        if let Ok(ctor) = ctor {
            if let Some(ctor_fn) = ctor.dyn_ref::<js_sys::Function>() {
                let args = js_sys::Array::of1(el.as_ref());
                if let Ok(weak) = js_sys::Reflect::construct(ctor_fn, &args) {
                    return Self::Weak(weak);
                }
            }
        }
        Self::Strong(el.clone())
    }

    fn deref(&self) -> Option<web_sys::Element> {
        match self {
            Self::Weak(weak) => {
                let val = call(weak, "deref", &[]);
                val.dyn_into::<web_sys::Element>().ok()
            }
            Self::Strong(el) => Some(el.clone()),
        }
    }
}

thread_local! {
    static NEXT_LOCALE_ID: RefCell<u64> = const { RefCell::new(1) };
    static LOCALE_ENTRIES: RefCell<Vec<LocaleEntry>> = const { RefCell::new(Vec::new()) };
    static LISTENERS_SYM: js_sys::Symbol = js_sys::Symbol::for_("rondclave.listeners.v1");
}

pub fn t(key: &str) -> String {
    crate::i18n::t_plain(key)
}

pub fn tr(key: &str, args: &[(&str, JsValue)]) -> String {
    crate::i18n::t_args(key, args)
}

pub fn document() -> web_sys::Document {
    web_sys::window()
        .expect("window should exist")
        .document()
        .expect("document should exist")
}

pub fn get(obj: &JsValue, key: &str) -> JsValue {
    if obj.is_null() || obj.is_undefined() {
        return JsValue::UNDEFINED;
    }
    js_sys::Reflect::get(obj, &JsValue::from_str(key)).unwrap_or(JsValue::UNDEFINED)
}

pub fn set(obj: &JsValue, key: &str, val: &JsValue) {
    if obj.is_null() || obj.is_undefined() {
        return;
    }
    let _ = js_sys::Reflect::set(obj, &JsValue::from_str(key), val);
}

pub fn call(obj: &JsValue, name: &str, args: &[JsValue]) -> JsValue {
    let func_val = get(obj, name);
    let Some(func) = func_val.dyn_ref::<js_sys::Function>() else {
        return JsValue::UNDEFINED;
    };
    let arr = js_sys::Array::new_with_length(args.len() as u32);
    for (idx, arg) in args.iter().enumerate() {
        arr.set(idx as u32, arg.clone());
    }
    js_sys::Reflect::apply(func, obj, &arr).unwrap_or(JsValue::UNDEFINED)
}

pub fn ui() -> JsValue {
    get(&js_sys::global(), "RondclaveUi")
}

pub fn set_timeout(win: &web_sys::Window, cb: &js_sys::Function, ms: i32) -> Result<f64, JsValue> {
    let func_val = js_sys::Reflect::get(win.as_ref(), &JsValue::from_str("setTimeout"))?;
    let func = func_val
        .dyn_into::<js_sys::Function>()
        .map_err(|_| JsValue::from_str("setTimeout is not a function"))?;
    let id = func.call2(win.as_ref(), cb.as_ref(), &JsValue::from(ms))?;
    id.as_f64()
        .ok_or_else(|| JsValue::from_str("setTimeout did not return a number"))
}

pub fn clear_timeout(win: &web_sys::Window, id: f64) {
    if let Ok(func_val) = js_sys::Reflect::get(win.as_ref(), &JsValue::from_str("clearTimeout")) {
        if let Some(func) = func_val.dyn_ref::<js_sys::Function>() {
            let _ = func.call1(win.as_ref(), &JsValue::from_f64(id));
        }
    }
}

pub fn listen(
    target: &web_sys::EventTarget,
    event: &str,
    handler: impl FnMut(web_sys::Event) + 'static,
) {
    let closure = Closure::wrap(Box::new(handler) as Box<dyn FnMut(web_sys::Event)>);
    let js_fn = closure.into_js_value();
    if let Some(func) = js_fn.dyn_ref::<js_sys::Function>() {
        let _ = target.add_event_listener_with_callback(event, func);
        store_listener_on_target(target, &js_fn);
    }
}

fn store_listener_on_target(target: &web_sys::EventTarget, listener: &JsValue) {
    LISTENERS_SYM.with(|sym| {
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

pub fn on_locale(root: &web_sys::Element, handler: impl FnMut() + 'static) {
    crate::i18n::ensure_listeners();
    let id = NEXT_LOCALE_ID.with(|next| {
        let mut guard = next.borrow_mut();
        let id = *guard;
        *guard += 1;
        id
    });
    let entry = LocaleEntry {
        id,
        root: RootRef::new(root),
        was_connected: root.is_connected(),
        handler: Rc::new(RefCell::new(Box::new(handler))),
    };
    LOCALE_ENTRIES.with(|entries| {
        entries.borrow_mut().push(entry);
    });
}

#[wasm_bindgen(js_name = "notifyLocale")]
pub fn notify_locale() {
    crate::i18n::ensure_listeners();
    let snapshot: Vec<(u64, web_sys::Element, LocaleHandler)> = LOCALE_ENTRIES.with(|entries| {
        let mut list = entries.borrow_mut();
        let mut live = Vec::with_capacity(list.len());
        list.retain_mut(|entry| {
            let Some(el) = entry.root.deref() else {
                return false;
            };
            if el.is_connected() {
                entry.was_connected = true;
                live.push((entry.id, el, entry.handler.clone()));
                true
            } else {
                // Keep entries that were never mounted yet; prune entries that were detached.
                !entry.was_connected
            }
        });
        live
    });

    let mut detached_ids = Vec::new();
    for (id, el, handler) in snapshot {
        if !el.is_connected() {
            detached_ids.push(id);
            continue;
        }
        if let Ok(mut cb) = handler.try_borrow_mut() {
            cb();
        }
        if !el.is_connected() {
            detached_ids.push(id);
        }
    }

    if !detached_ids.is_empty() {
        LOCALE_ENTRIES.with(|entries| {
            entries
                .borrow_mut()
                .retain(|entry| !detached_ids.contains(&entry.id));
        });
    }
}
