use std::cell::RefCell;

use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{
    AddEventListenerOptions, Element, FocusOptions, HtmlElement, ResizeObserver,
    ScrollIntoViewOptions, ScrollLogicalPosition,
};

use crate::{dom, runtime};

mod actions;
mod receipts;
mod window;

use receipts::{mark, schedule_reads};
use window::back_to_archive;

const SVG_NS: &str = "http://www.w3.org/2000/svg";

struct SpotlightBlur {
    target: Element,
    closure: Closure<dyn FnMut()>,
}

#[derive(Default)]
struct ReadsHandlers {
    spotlight_timer: Option<f64>,
    spotlight_timeout_cb: Option<Closure<dyn FnMut()>>,
    spotlight_blur: Option<SpotlightBlur>,
    read_timer: Option<f64>,
    read_timeout_cb: Option<Closure<dyn FnMut()>>,
    mark_active_fn: Option<Closure<dyn FnMut() -> js_sys::Promise>>,
    mark_read_all_fn: Option<Closure<dyn FnMut() -> js_sys::Promise>>,
    resize_cb: Option<Closure<dyn FnMut(js_sys::Array)>>,
    resize_observer: Option<ResizeObserver>,
    read_all_onclick: Option<Closure<dyn FnMut()>>,
    archive_return_onclick: Option<Closure<dyn FnMut()>>,
}

thread_local! {
    static HANDLERS: RefCell<ReadsHandlers> = RefCell::new(ReadsHandlers::default());
}

pub(crate) fn is_active(view: &JsValue) -> bool {
    js_sys::Object::is(&runtime::read("active"), view)
}

pub(crate) fn is_undefined_or_null(value: &JsValue) -> bool {
    value.is_undefined() || value.is_null()
}

pub(crate) fn is_safe_integer(value: &JsValue) -> bool {
    js_sys::Number::is_safe_integer(value)
}

pub(crate) fn to_js_number(value: &JsValue) -> f64 {
    if let Some(n) = value.as_f64() {
        return n;
    }
    if value.is_null() {
        return 0.0;
    }
    if value.is_undefined() {
        return f64::NAN;
    }
    if let Some(b) = value.as_bool() {
        return if b { 1.0 } else { 0.0 };
    }
    f64::from(js_sys::Number::from(value.clone()))
}

pub(crate) fn nullish_num(value: &JsValue, fallback: f64) -> f64 {
    if is_undefined_or_null(value) {
        fallback
    } else {
        to_js_number(value)
    }
}

pub(crate) fn strict_eq(a: &JsValue, b: &JsValue) -> bool {
    if a.is_null() && b.is_null() {
        return true;
    }
    if a.is_undefined() && b.is_undefined() {
        return true;
    }
    if let (Some(x), Some(y)) = (a.as_f64(), b.as_f64()) {
        return x == y;
    }
    if let (Some(x), Some(y)) = (a.as_string(), b.as_string()) {
        return x == y;
    }
    if let (Some(x), Some(y)) = (a.as_bool(), b.as_bool()) {
        return x == y;
    }
    if (a.is_object() || a.is_function() || a.is_symbol())
        && (b.is_object() || b.is_function() || b.is_symbol())
    {
        return js_sys::Object::is(a, b);
    }
    false
}

pub(crate) fn js_str(value: &JsValue) -> String {
    match crate::shell::js_string(value) {
        Ok(s) => s,
        Err(err) => wasm_bindgen::throw_val(err),
    }
}

pub(crate) fn el(tag: &str, cls: &str, text: Option<&str>) -> Element {
    let element = dom::document()
        .create_element(tag)
        .expect("create_element should succeed");
    if !cls.is_empty() {
        element.set_class_name(cls);
    }
    if let Some(content) = text {
        element.set_text_content(Some(content));
    }
    element
}

pub(crate) fn svg_el(tag: &str) -> Element {
    dom::document()
        .create_element_ns(Some(SVG_NS), tag)
        .expect("create_element_ns should succeed")
}

pub(crate) fn set_hidden(el: &Element, hidden: bool) {
    if let Some(html) = el.dyn_ref::<HtmlElement>() {
        html.set_hidden(hidden);
    } else if hidden {
        let _ = el.set_attribute("hidden", "");
    } else {
        let _ = el.remove_attribute("hidden");
    }
}

pub(crate) fn focus_no_scroll(el: &Element) {
    if let Some(html) = el.dyn_ref::<HtmlElement>() {
        let opts = FocusOptions::new();
        opts.set_prevent_scroll(true);
        let _ = html.focus_with_options(&opts);
    }
}

pub(crate) fn find_room(room_id: &JsValue) -> Option<JsValue> {
    let rooms = runtime::read("rooms");
    let arr = rooms.dyn_ref::<js_sys::Array>()?;
    for i in 0..arr.length() {
        let room = arr.get(i);
        if strict_eq(&dom::get(&room, "id"), room_id) {
            return Some(room);
        }
    }
    None
}

pub(crate) fn me_id() -> JsValue {
    dom::get(&runtime::read("me"), "id")
}

pub(crate) fn map_get(map: &JsValue, key: &JsValue) -> JsValue {
    if let Some(m) = map.dyn_ref::<js_sys::Map>() {
        m.get(key)
    } else {
        dom::call(map, "get", std::slice::from_ref(key))
    }
}

pub(crate) fn map_has(map: &JsValue, key: &JsValue) -> bool {
    if let Some(m) = map.dyn_ref::<js_sys::Map>() {
        m.has(key)
    } else {
        dom::call(map, "has", std::slice::from_ref(key)).is_truthy()
    }
}

pub(crate) fn map_set(map: &JsValue, key: &JsValue, val: &JsValue) {
    if let Some(m) = map.dyn_ref::<js_sys::Map>() {
        m.set(key, val);
    } else {
        dom::call(map, "set", &[key.clone(), val.clone()]);
    }
}

pub(crate) fn map_delete(map: &JsValue, key: &JsValue) {
    if let Some(m) = map.dyn_ref::<js_sys::Map>() {
        m.delete(key);
    } else {
        dom::call(map, "delete", std::slice::from_ref(key));
    }
}

pub(crate) fn map_values_vec(map: &JsValue) -> Vec<JsValue> {
    let mut out = Vec::new();
    let iter = dom::call(map, "values", &[]);
    if iter.is_null() || iter.is_undefined() {
        return out;
    }
    loop {
        let step = dom::call(&iter, "next", &[]);
        if dom::get(&step, "done").is_truthy() {
            break;
        }
        out.push(dom::get(&step, "value"));
    }
    out
}

pub(crate) fn map_values_array(map: &JsValue) -> JsValue {
    let arr = js_sys::Array::new();
    for val in map_values_vec(map) {
        arr.push(&val);
    }
    arr.into()
}

pub(crate) fn map_keys_vec(map: &JsValue) -> Vec<JsValue> {
    let mut out = Vec::new();
    let iter = dom::call(map, "keys", &[]);
    if iter.is_null() || iter.is_undefined() {
        return out;
    }
    loop {
        let step = dom::call(&iter, "next", &[]);
        if dom::get(&step, "done").is_truthy() {
            break;
        }
        out.push(dom::get(&step, "value"));
    }
    out
}

pub(crate) fn map_entries_vec(map: &JsValue) -> Vec<(JsValue, JsValue)> {
    let mut out = Vec::new();
    let iter = dom::call(map, "entries", &[]);
    if iter.is_null() || iter.is_undefined() {
        return out;
    }
    loop {
        let step = dom::call(&iter, "next", &[]);
        if dom::get(&step, "done").is_truthy() {
            break;
        }
        let pair = dom::get(&step, "value");
        if let Some(arr) = pair.dyn_ref::<js_sys::Array>() {
            out.push((arr.get(0), arr.get(1)));
        }
    }
    out
}

pub(crate) fn set_has(set: &JsValue, key: &JsValue) -> bool {
    if is_undefined_or_null(set) {
        return false;
    }
    if let Some(s) = set.dyn_ref::<js_sys::Set>() {
        s.has(key)
    } else {
        dom::call(set, "has", std::slice::from_ref(key)).is_truthy()
    }
}

pub(crate) fn set_add(set: &JsValue, key: &JsValue) {
    if let Some(s) = set.dyn_ref::<js_sys::Set>() {
        s.add(key);
    } else {
        dom::call(set, "add", std::slice::from_ref(key));
    }
}

pub(crate) fn set_delete(set: &JsValue, key: &JsValue) {
    if let Some(s) = set.dyn_ref::<js_sys::Set>() {
        s.delete(key);
    } else {
        dom::call(set, "delete", std::slice::from_ref(key));
    }
}

pub(crate) fn copy_own_props(dest: &JsValue, src: &JsValue) {
    if !src.is_object() || src.is_null() {
        return;
    }
    let src_obj = src.unchecked_ref::<js_sys::Object>();
    let keys = js_sys::Object::keys(src_obj);
    for i in 0..keys.length() {
        let key = keys.get(i);
        let desc = js_sys::Object::get_own_property_descriptor(src_obj, &key);
        if dom::get(&desc, "enumerable").is_truthy() {
            if let Ok(val) = js_sys::Reflect::get(src, &key) {
                let _ = js_sys::Reflect::set(dest, &key, &val);
            }
        }
    }
}

pub(crate) fn clear_timeout(id: f64) {
    if let Some(win) = web_sys::window() {
        dom::clear_timeout(&win, id);
    }
}

pub(crate) fn set_timeout(cb: &js_sys::Function, delay_ms: i32) -> Option<f64> {
    let win = web_sys::window()?;
    dom::set_timeout(&win, cb, delay_ms).ok()
}

fn clear_spotlight_blur_listener(handlers: &mut ReadsHandlers) {
    if let Some(blur) = handlers.spotlight_blur.take() {
        let _ = blur
            .target
            .remove_event_listener_with_callback("blur", blur.closure.as_ref().unchecked_ref());
    }
}

#[wasm_bindgen(js_name = clearPostSpotlight)]
pub fn clear_post_spotlight() {
    HANDLERS.with(|cell| {
        let mut handlers = cell.borrow_mut();
        if let Some(id) = handlers.spotlight_timer.take() {
            clear_timeout(id);
        }
        clear_spotlight_blur_listener(&mut handlers);
    });
    runtime::write("postSpotlightTimer", &JsValue::UNDEFINED);
    if let Some(messages) = runtime::find("messages") {
        if let Ok(Some(focused)) = messages.query_selector(".message.focused") {
            let _ = focused.class_list().remove_1("focused");
        }
    }
}

#[wasm_bindgen(js_name = focusPost)]
pub fn focus_post(seq: JsValue) {
    let _ = runtime::invoke("clearReplyAlignment", &[]);
    let Some(target) = runtime::find(&format!("msg-{}", js_str(&seq))) else {
        return;
    };
    clear_post_spotlight();
    let _ = target.class_list().add_1("focused");
    let opts = ScrollIntoViewOptions::new();
    opts.set_block(ScrollLogicalPosition::Center);
    target.scroll_into_view_with_scroll_into_view_options(&opts);

    let active = runtime::read("active");
    if active.is_truthy() {
        let following = at_bottom() && !dom::get(&active, "historical").is_truthy();
        dom::set(&active, "following", &JsValue::from_bool(following));
    }

    let focus_root = runtime::read("focusRoot");
    let focus_input = dom::get(&dom::get(&focus_root, "dataset"), "focusInput");
    if focus_input.as_string().as_deref() == Some("keyboard") {
        if let Some(html) = target.dyn_ref::<HtmlElement>() {
            html.set_tab_index(-1);
        }
        focus_no_scroll(&target);
        if dom::document().active_element().as_ref() == Some(&target) {
            let target_clone = target.clone();
            let closure = Closure::wrap(Box::new(move || {
                let _ = target_clone.class_list().remove_1("focused");
                HANDLERS.with(|cell| {
                    if let Ok(mut handlers) = cell.try_borrow_mut() {
                        handlers.spotlight_blur = None;
                    }
                });
            }) as Box<dyn FnMut()>);
            let opts = AddEventListenerOptions::new();
            opts.set_once(true);
            let _ = target.add_event_listener_with_callback_and_add_event_listener_options(
                "blur",
                closure.as_ref().unchecked_ref(),
                &opts,
            );
            HANDLERS.with(|cell| {
                cell.borrow_mut().spotlight_blur = Some(SpotlightBlur { target, closure });
            });
            return;
        }
    }

    HANDLERS.with(|cell| {
        let mut handlers = cell.borrow_mut();
        let cb = handlers.spotlight_timeout_cb.get_or_insert_with(|| {
            Closure::wrap(Box::new(clear_post_spotlight) as Box<dyn FnMut()>)
        });
        if let Some(id) = set_timeout(cb.as_ref().unchecked_ref(), 1100) {
            handlers.spotlight_timer = Some(id);
            runtime::write("postSpotlightTimer", &JsValue::from_f64(id));
        }
    });
}

#[wasm_bindgen(js_name = atBottom)]
pub fn at_bottom() -> bool {
    let f = runtime::id("feed");
    let scroll_top = to_js_number(&dom::get(f.as_ref(), "scrollTop"));
    (f.scroll_height() as f64) - (f.client_height() as f64) - scroll_top < 32.0
}

#[wasm_bindgen(js_name = hasNewerPosts)]
pub fn has_newer_posts(view: JsValue) -> bool {
    if dom::get(&view, "newer").is_truthy() {
        return true;
    }
    let head = if dom::get(&view, "archive").is_truthy() {
        dom::get(&view, "archiveHead")
    } else {
        find_room(&dom::get(&view, "id"))
            .map(|room| dom::get(&room, "last_seq"))
            .unwrap_or(JsValue::UNDEFINED)
    };
    let last = dom::get(&view, "last");
    to_js_number(&head) > to_js_number(&last)
}

#[wasm_bindgen(js_name = syncLatest)]
pub fn sync_latest(view: JsValue) {
    let view = if view.is_undefined() {
        runtime::read("active")
    } else {
        view
    };
    if !is_active(&view) {
        return;
    }
    let button = runtime::id("latest");
    let feed = runtime::id("feed");
    let loaded = dom::get(&view, "loaded").is_truthy();
    let show = if loaded {
        if has_newer_posts(view.clone()) {
            true
        } else if dom::get(&view, "last").is_truthy() {
            runtime::id("messages")
                .last_element_child()
                .map(|last| {
                    last.get_bounding_client_rect().bottom()
                        > feed.get_bounding_client_rect().bottom() + 1.0
                })
                .unwrap_or(false)
        } else {
            false
        }
    } else {
        false
    };
    if !show && dom::document().active_element().as_ref() == Some(&button) {
        focus_no_scroll(&feed);
    }
    set_hidden(&button, !show);
}

#[wasm_bindgen(js_name = feedBox)]
pub fn feed_box() -> String {
    let feed = runtime::id("feed");
    format!(
        "{}:{}:{}",
        feed.client_width(),
        feed.client_height(),
        feed.scroll_height()
    )
}

fn trigger_mark_active() {
    HANDLERS.with(|cell| {
        let mut handlers = cell.borrow_mut();
        let func = handlers.mark_active_fn.get_or_insert_with(|| {
            Closure::wrap(Box::new(|| {
                let active = runtime::read("active");
                mark(active, JsValue::UNDEFINED)
            }) as Box<dyn FnMut() -> js_sys::Promise>)
        });
        let _ = runtime::try_invoke("run", &[func.as_ref().clone()]);
    });
}

fn trigger_mark_read_all() {
    let read_all = runtime::id("read-all");
    HANDLERS.with(|cell| {
        let mut handlers = cell.borrow_mut();
        let func = handlers.mark_read_all_fn.get_or_insert_with(|| {
            Closure::wrap(Box::new(|| {
                let active = runtime::read("active");
                mark(active, JsValue::TRUE)
            }) as Box<dyn FnMut() -> js_sys::Promise>)
        });
        let _ = runtime::try_invoke("run", &[func.as_ref().clone(), read_all.into()]);
    });
}

#[wasm_bindgen(js_name = installReads)]
pub fn install_reads() -> JsValue {
    let doc = dom::document();

    // messageFeed.addEventListener('pointerdown', clearPostSpotlight, { capture: true, passive: true });
    let message_feed = runtime::read("messageFeed");
    if let Some(target) = message_feed.dyn_ref::<web_sys::EventTarget>() {
        let cb =
            Closure::wrap(Box::new(|_e: web_sys::Event| clear_post_spotlight())
                as Box<dyn FnMut(web_sys::Event)>);
        let opts = AddEventListenerOptions::new();
        opts.set_capture(true);
        opts.set_passive(true);
        let _ = target.add_event_listener_with_callback_and_add_event_listener_options(
            "pointerdown",
            cb.as_ref().unchecked_ref(),
            &opts,
        );
        store_listener_on_target(target, cb.into_js_value());
    }

    // document.addEventListener('visibilitychange', scheduleReads);
    dom::listen(doc.as_ref(), "visibilitychange", |_| schedule_reads());

    // document.addEventListener('close', scheduleReads, true);
    {
        let cb = Closure::wrap(
            Box::new(|_e: web_sys::Event| schedule_reads()) as Box<dyn FnMut(web_sys::Event)>
        );
        let _ = doc.add_event_listener_with_callback_and_bool(
            "close",
            cb.as_ref().unchecked_ref(),
            true,
        );
        store_listener_on_target(doc.as_ref(), cb.into_js_value());
    }

    // $('read-all').onclick = () => run(() => mark(active, true), $('read-all'));
    if let Some(read_all) =
        runtime::find("read-all").and_then(|el| el.dyn_into::<HtmlElement>().ok())
    {
        let cb = Closure::wrap(Box::new(trigger_mark_read_all) as Box<dyn FnMut()>);
        read_all.set_onclick(Some(cb.as_ref().unchecked_ref()));
        HANDLERS.with(|cell| {
            cell.borrow_mut().read_all_onclick = Some(cb);
        });
    }

    // $('feed').addEventListener('scroll', ..., { passive: true });
    if let Some(feed) = runtime::find("feed") {
        let cb = Closure::wrap(Box::new(|_e: web_sys::Event| {
            let active = runtime::read("active");
            if !dom::get(&active, "loaded").is_truthy() {
                return;
            }
            schedule_reads();
            sync_latest(JsValue::UNDEFINED);
            let reply_alignment = runtime::read("replyAlignment");
            let current_box = feed_box();
            let active_box = dom::get(&active, "box").as_string();
            if reply_alignment.is_truthy() {
                let top = to_js_number(&dom::get(&reply_alignment, "top"));
                let feed_el = runtime::id("feed");
                let scroll_top = to_js_number(&dom::get(feed_el.as_ref(), "scrollTop"));
                if active_box.as_deref() != Some(current_box.as_str())
                    || (scroll_top - top).abs() <= 2.0
                {
                    return;
                }
                let _ = runtime::invoke("clearReplyAlignment", &[]);
            }
            if dom::get(&active, "following").is_truthy()
                && active_box.as_deref() != Some(current_box.as_str())
            {
                return;
            }
            let following = at_bottom() && !dom::get(&active, "historical").is_truthy();
            dom::set(&active, "following", &JsValue::from_bool(following));
            if following {
                trigger_mark_active();
            }
        }) as Box<dyn FnMut(web_sys::Event)>);
        let opts = AddEventListenerOptions::new();
        opts.set_passive(true);
        let _ = feed.add_event_listener_with_callback_and_add_event_listener_options(
            "scroll",
            cb.as_ref().unchecked_ref(),
            &opts,
        );
        store_listener_on_target(feed.as_ref(), cb.into_js_value());
    }

    // $('archive-return').onclick = () => backToArchive(active);
    if let Some(archive_btn) =
        runtime::find("archive-return").and_then(|el| el.dyn_into::<HtmlElement>().ok())
    {
        let cb = Closure::wrap(Box::new(|| {
            back_to_archive(runtime::read("active"), JsValue::UNDEFINED);
        }) as Box<dyn FnMut()>);
        archive_btn.set_onclick(Some(cb.as_ref().unchecked_ref()));
        HANDLERS.with(|cell| {
            cell.borrow_mut().archive_return_onclick = Some(cb);
        });
    }

    // const followLayout = new ResizeObserver(...)
    let resize_cb = Closure::wrap(Box::new(|_entries: js_sys::Array| {
        let active = runtime::read("active");
        if !active.is_truthy() {
            return;
        }
        schedule_reads();
        let composer = runtime::id("composer");
        let split = runtime::id("split");
        let menu_space = (composer.get_bounding_client_rect().top()
            - split.get_bounding_client_rect().top()
            - 2.0)
            .max(0.0);
        if let Some(mention_opts) =
            runtime::find("mention-options").and_then(|el| el.dyn_into::<HtmlElement>().ok())
        {
            let _ = mention_opts
                .style()
                .set_property("--menu-space", &format!("{menu_space}px"));
        }
        let reply_alignment = runtime::read("replyAlignment");
        let loaded = dom::get(&active, "loaded").is_truthy();
        let pending = dom::get(&active, "pending").is_truthy();
        let pinned_here = js_sys::Object::is(&dom::get(&reply_alignment, "view"), &active);
        if !loaded || (pending && !pinned_here) {
            return;
        }
        if reply_alignment.is_truthy() {
            let _ = runtime::invoke("alignReply", &[]);
        } else if dom::get(&active, "following").is_truthy()
            && !dom::get(&active, "historical").is_truthy()
        {
            let feed = runtime::id("feed");
            feed.set_scroll_top(feed.scroll_height());
        }
        dom::set(&active, "box", &JsValue::from_str(&feed_box()));
        sync_latest(JsValue::UNDEFINED);
    }) as Box<dyn FnMut(js_sys::Array)>);

    let observer = ResizeObserver::new(resize_cb.as_ref().unchecked_ref())
        .expect("ResizeObserver::new should succeed");
    observer.observe(&runtime::id("feed"));
    observer.observe(&runtime::id("messages"));
    observer.observe(&runtime::id("composer"));
    let observer_js: JsValue = observer.clone().into();
    HANDLERS.with(|cell| {
        let mut handlers = cell.borrow_mut();
        handlers.resize_cb = Some(resize_cb);
        handlers.resize_observer = Some(observer);
    });
    observer_js
}

fn store_listener_on_target(target: &web_sys::EventTarget, listener: JsValue) {
    let key = js_sys::Symbol::for_("rondclave.reads.listeners.v1");
    let arr = match js_sys::Reflect::get(target.as_ref(), key.as_ref()) {
        Ok(val) if js_sys::Array::is_array(&val) => val.unchecked_into::<js_sys::Array>(),
        _ => {
            let fresh = js_sys::Array::new();
            let _ = js_sys::Reflect::set(target.as_ref(), key.as_ref(), fresh.as_ref());
            fresh
        }
    };
    arr.push(&listener);
}
