use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{
    Element, Event, EventTarget, FocusEvent, HtmlButtonElement, HtmlDialogElement, HtmlElement,
    HtmlInputElement, HtmlOptionElement, HtmlSelectElement, KeyboardEvent, MouseEvent,
    MutationObserver, MutationObserverInit,
};

use super::catalog::{filter_indices, load_catalog, CatalogItem};
use super::{
    call_fn, el, icon, language, lookup_category, quantity, run_action, t, try_call_fn, EmojiState,
    CATEGORIES,
};
use crate::dom;

const BLOCK_SIZE: usize = 96;

#[derive(Clone, Copy, PartialEq, Eq)]
enum LoadState {
    Loading,
    Failed,
    Ready,
}

thread_local! {
    static NEXT_PICKER_ID: RefCell<u64> = const { RefCell::new(1) };
    static ACTIVE_PICKERS: RefCell<HashMap<u64, Rc<RefCell<PickerState>>>> =
        RefCell::new(HashMap::new());
}

struct EventListener {
    target: EventTarget,
    event: &'static str,
    closure: Option<Closure<dyn FnMut(Event)>>,
}

impl EventListener {
    fn new(
        target: &EventTarget,
        event: &'static str,
        once: bool,
        handler: impl FnMut(Event) + 'static,
    ) -> Self {
        let closure = Closure::wrap(Box::new(handler) as Box<dyn FnMut(Event)>);
        if once {
            let opts = web_sys::AddEventListenerOptions::new();
            opts.set_once(true);
            let _ = target.add_event_listener_with_callback_and_add_event_listener_options(
                event,
                closure.as_ref().unchecked_ref(),
                &opts,
            );
        } else {
            let _ =
                target.add_event_listener_with_callback(event, closure.as_ref().unchecked_ref());
        }
        Self {
            target: target.clone(),
            event,
            closure: Some(closure),
        }
    }

    fn detach(&mut self) -> Option<Closure<dyn FnMut(Event)>> {
        let closure = self.closure.take()?;
        let _ = self
            .target
            .remove_event_listener_with_callback(self.event, closure.as_ref().unchecked_ref());
        Some(closure)
    }
}

impl Drop for EventListener {
    fn drop(&mut self) {
        let _ = self.detach();
    }
}

fn detach_listeners(listeners: Vec<EventListener>) -> Vec<Closure<dyn FnMut(Event)>> {
    let mut closures = Vec::with_capacity(listeners.len());
    for mut listener in listeners {
        if let Some(closure) = listener.detach() {
            closures.push(closure);
        }
    }
    closures
}

fn defer_drop<T: 'static>(value: T) {
    wasm_bindgen_futures::spawn_local(async move {
        drop(value);
    });
}

struct PickerState {
    id: u64,
    emoji_state: Rc<RefCell<EmojiState>>,
    trigger: JsValue,
    origin_trigger: Rc<RefCell<Option<JsValue>>>,
    pressed: JsValue,
    choose: JsValue,
    dismiss: JsValue,
    dialog: HtmlDialogElement,
    query: HtmlInputElement,
    cancel: HtmlButtonElement,
    category: HtmlSelectElement,
    count: Element,
    grid: Element,
    motion: JsValue,
    close_cb: Option<JsValue>,
    closed: js_sys::Promise,
    settle: Option<js_sys::Function>,
    locale_observer: Option<MutationObserver>,
    locale_cb: Option<Closure<dyn FnMut()>>,
    data: Option<Rc<Vec<CatalogItem>>>,
    matches: Vec<usize>,
    load_state: LoadState,
    closed_done: bool,
    event_listeners: Vec<EventListener>,
    button_listeners: Vec<EventListener>,
    reload_listener: Option<EventListener>,
}

impl Drop for PickerState {
    fn drop(&mut self) {
        if let Some(obs) = self.locale_observer.take() {
            obs.disconnect();
        }
        *self.origin_trigger.borrow_mut() = None;
        for mut listener in self.event_listeners.drain(..) {
            let _ = listener.detach();
        }
        for mut listener in self.button_listeners.drain(..) {
            let _ = listener.detach();
        }
        if let Some(mut listener) = self.reload_listener.take() {
            let _ = listener.detach();
        }
    }
}

fn match_media_matches(query: &str) -> bool {
    let win = dom::get(&js_sys::global(), "matchMedia");
    if !win.is_function() {
        return false;
    }
    let mql = call_fn(&win, &[JsValue::from_str(query)]);
    dom::get(&mql, "matches").is_truthy()
}

fn match_media(query: &str) -> JsValue {
    let win = dom::get(&js_sys::global(), "matchMedia");
    if !win.is_function() {
        return JsValue::UNDEFINED;
    }
    call_fn(&win, &[JsValue::from_str(query)])
}

fn attach_event(
    picker: &mut PickerState,
    target: &EventTarget,
    event: &'static str,
    handler: impl FnMut(Event) + 'static,
) {
    picker
        .event_listeners
        .push(EventListener::new(target, event, false, handler));
}

fn attach_event_once(
    picker: &mut PickerState,
    target: &EventTarget,
    event: &'static str,
    handler: impl FnMut(Event) + 'static,
) {
    picker
        .event_listeners
        .push(EventListener::new(target, event, true, handler));
}

fn label_emoji(btn: &Element, item: &CatalogItem) {
    let japanese = language() == "ja" || item.english.is_empty();
    let title = if japanese { &item.label } else { &item.english };
    let _ = btn.set_attribute("lang", if japanese { "ja" } else { "en" });
    let _ = btn.set_attribute("title", title);
    let _ = btn.set_attribute("aria-label", &format!("{} {title}", item.glyph));
}

fn is_pressed(pressed: &JsValue, glyph: &str) -> bool {
    if pressed.is_null() || pressed.is_undefined() {
        return false;
    }
    dom::call(pressed, "has", &[JsValue::from_str(glyph)]).is_truthy()
}

fn result_count(len: usize) -> String {
    quantity("sidebar.results", len)
}

fn refresh_locale(state_rc: &Rc<RefCell<PickerState>>) {
    let st = state_rc.borrow();
    if st.closed_done {
        return;
    }
    let _ = st
        .dialog
        .set_attribute("aria-label", &t("emoji.title", "リアクションを選ぶ"));
    let search_label = t("emoji.search", "絵文字を検索");
    st.query.set_placeholder(&search_label);
    let _ = st.query.set_attribute("aria-label", &search_label);
    let _ = st
        .cancel
        .set_attribute("aria-label", &t("common.close", "閉じる"));
    let _ = st
        .grid
        .set_attribute("aria-label", &t("emoji.label", "絵文字"));
    let _ = st
        .category
        .set_attribute("aria-label", &t("emoji.categories", "絵文字の種類"));

    let options = st.category.children();
    if let Some(first) = options.item(0) {
        first.set_text_content(Some(&t("common.all", "すべて")));
    }
    for i in 1..options.length() {
        if let Some(opt_node) = options.item(i) {
            if let Some(opt) = opt_node.dyn_ref::<HtmlOptionElement>() {
                let value = opt.value();
                if let Some((key, fallback)) = lookup_category(&value) {
                    opt.set_text_content(Some(&t(key, fallback)));
                }
            }
        }
    }

    match st.load_state {
        LoadState::Loading => {
            st.count
                .set_text_content(Some(&t("common.loading", "読み込み中…")));
        }
        LoadState::Failed => {
            if let Some(first) = st.grid.first_element_child() {
                first.set_text_content(Some(&t(
                    "emoji.loadFailed",
                    "絵文字を読み込めませんでした。",
                )));
            }
            if let Some(last) = st.grid.last_element_child() {
                last.set_text_content(Some(&t("common.reload", "再読み込み")));
            }
        }
        LoadState::Ready => {
            st.count
                .set_text_content(Some(&result_count(st.matches.len())));
            if st.matches.is_empty() {
                if let Some(first) = st.grid.first_element_child() {
                    first.set_text_content(Some(&t("emoji.noResults", "絵文字が見つかりません。")));
                }
            } else if let Some(ref data) = st.data {
                let children = st.grid.children();
                for i in 0..children.length() {
                    if let (Some(btn), Some(&item_idx)) =
                        (children.item(i), st.matches.get(i as usize))
                    {
                        if let Some(item) = data.get(item_idx) {
                            label_emoji(&btn, item);
                        }
                    }
                }
            }
        }
    }
}

fn append_block(state_rc: &Rc<RefCell<PickerState>>) {
    let weak = Rc::downgrade(state_rc);
    let (grid, offset, items_to_add, pressed) = {
        let st = state_rc.borrow();
        if st.closed_done {
            return;
        }
        let Some(ref data) = st.data else {
            return;
        };
        let offset = st.grid.child_element_count() as usize;
        if offset >= st.matches.len() {
            return;
        }
        let end = (offset + BLOCK_SIZE).min(st.matches.len());
        let mut slice = Vec::with_capacity(end - offset);
        for &idx in &st.matches[offset..end] {
            if let Some(item) = data.get(idx) {
                slice.push(item.clone());
            }
        }
        (st.grid.clone(), offset, slice, st.pressed.clone())
    };

    let frag = dom::document().create_document_fragment();
    let mut new_listeners = Vec::with_capacity(items_to_add.len());
    for item in &items_to_add {
        let b: HtmlButtonElement = el("button", "plain emoji", Some(&item.glyph)).unchecked_into();
        b.set_type("button");
        b.set_tab_index(-1);
        let _ = b.set_attribute("data-emoji", &item.glyph);
        label_emoji(b.as_ref(), item);
        let _ = b.set_attribute(
            "aria-pressed",
            if is_pressed(&pressed, &item.glyph) {
                "true"
            } else {
                "false"
            },
        );

        let weak_btn = weak.clone();
        let glyph = item.glyph.clone();
        let b_ref = b.clone();
        let click_listener = EventListener::new(b.as_ref(), "click", false, move |ev: Event| {
            let btn = ev
                .current_target()
                .and_then(|t| t.dyn_into::<HtmlButtonElement>().ok());
            let weak_run = weak_btn.clone();
            let glyph_run = glyph.clone();
            let b_arg = b_ref.clone();
            run_action(btn, || {
                let Some(rc) = weak_run.upgrade() else {
                    return Ok(JsValue::UNDEFINED);
                };
                let (skip, choose, closed) = {
                    let st = rc.borrow();
                    (
                        st.closed_done || dom::get(&st.motion, "closing").is_truthy(),
                        st.choose.clone(),
                        st.closed.clone(),
                    )
                };
                if skip {
                    return Ok(JsValue::UNDEFINED);
                }
                dismiss_picker(&rc);
                try_call_fn(
                    &choose,
                    &[JsValue::from_str(&glyph_run), closed.into(), b_arg.into()],
                )
            });
        });
        new_listeners.push(click_listener);
        let _ = frag.append_child(&b);
    }

    let _ = grid.append_child(&frag);
    let rejected_listeners = {
        let mut st = state_rc.borrow_mut();
        if st.closed_done {
            new_listeners
        } else {
            st.button_listeners.extend(new_listeners);
            if offset == 0 && !st.matches.is_empty() {
                if let Some(first) = st.grid.first_element_child() {
                    if let Some(html) = first.dyn_ref::<HtmlElement>() {
                        html.set_tab_index(0);
                    }
                }
            }
            Vec::new()
        }
    };
    if !rejected_listeners.is_empty() {
        let detached = detach_listeners(rejected_listeners);
        if !detached.is_empty() {
            defer_drop(detached);
        }
    }
}

fn filter(state_rc: &Rc<RefCell<PickerState>>) {
    let (has_matches, old_buttons, old_reload) = {
        let mut st = state_rc.borrow_mut();
        if st.closed_done {
            return;
        }
        let Some(data) = st.data.clone() else {
            return;
        };
        let query_val = st.query.value();
        let cat_val = st.category.value();
        let matches = filter_indices(&data, &query_val, &cat_val);
        let count_text = result_count(matches.len());
        let has_matches = !matches.is_empty();
        st.matches = matches;
        st.count.set_text_content(Some(&count_text));
        st.grid.replace_children_with_node_0();
        st.grid.set_scroll_top(0);
        let old_buttons = std::mem::take(&mut st.button_listeners);
        let old_reload = st.reload_listener.take();
        if !has_matches {
            let empty = el(
                "p",
                "",
                Some(&t("emoji.noResults", "絵文字が見つかりません。")),
            );
            let _ = st.grid.append_child(&empty);
        }
        (has_matches, old_buttons, old_reload)
    };
    // Remove DOM listeners synchronously before deferring closure drops so any
    // reentrant filter triggered from a button/reload click unwinds safely.
    let mut detached = detach_listeners(old_buttons);
    if let Some(mut reload) = old_reload {
        if let Some(closure) = reload.detach() {
            detached.push(closure);
        }
    }
    if !detached.is_empty() {
        defer_drop(detached);
    }
    if has_matches {
        append_block(state_rc);
    }
}

fn update_pressed(state_rc: &Rc<RefCell<PickerState>>, next: JsValue) {
    let (grid, pressed) = {
        let mut st = state_rc.borrow_mut();
        if st.closed_done {
            return;
        }
        st.pressed = next.clone();
        (st.grid.clone(), next)
    };
    if let Ok(nodes) = grid.query_selector_all(".emoji") {
        for i in 0..nodes.length() {
            if let Some(el) = nodes.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                let glyph = el.get_attribute("data-emoji").unwrap_or_default();
                let _ = el.set_attribute(
                    "aria-pressed",
                    if is_pressed(&pressed, &glyph) {
                        "true"
                    } else {
                        "false"
                    },
                );
            }
        }
    }
}

fn close_picker(state_rc: &Rc<RefCell<PickerState>>) {
    let (
        id,
        is_connected,
        dialog,
        motion,
        observer,
        locale_cb,
        event_listeners,
        button_listeners,
        reload_listener,
        origin_trigger,
        dismiss,
        trigger,
        settle,
    ) = {
        let mut st = state_rc.borrow_mut();
        if st.closed_done {
            return;
        }
        st.closed_done = true;
        st.close_cb = None;
        st.data = None;
        st.matches.clear();
        (
            st.id,
            st.dialog.is_connected(),
            st.dialog.clone(),
            std::mem::replace(&mut st.motion, JsValue::UNDEFINED),
            st.locale_observer.take(),
            st.locale_cb.take(),
            std::mem::take(&mut st.event_listeners),
            std::mem::take(&mut st.button_listeners),
            st.reload_listener.take(),
            st.origin_trigger.clone(),
            std::mem::replace(&mut st.dismiss, JsValue::UNDEFINED),
            std::mem::replace(&mut st.trigger, JsValue::UNDEFINED),
            st.settle.take(),
        )
    };

    *origin_trigger.borrow_mut() = None;
    if let Some(obs) = observer {
        obs.disconnect();
    }

    // Remove every registered DOM listener (including once `close`) synchronously
    // before calling dialog.close()/remove() or dropping any Rust Closure.
    let mut detached = detach_listeners(event_listeners);
    detached.extend(detach_listeners(button_listeners));
    if let Some(mut reload) = reload_listener {
        if let Some(closure) = reload.detach() {
            detached.push(closure);
        }
    }

    let _ = dom::call(&motion, "reset", &[]);
    if is_connected {
        dialog.close();
        dialog.remove();
        let _ = call_fn(&dismiss, &[]);
        if dom::get(&trigger, "isConnected").is_truthy() {
            let opts = js_sys::Object::new();
            dom::set(opts.as_ref(), "preventScroll", &JsValue::from_bool(true));
            let _ = dom::call(&trigger, "focus", &[opts.into()]);
        }
        if let Some(resolve) = settle {
            let _ = resolve.call0(&JsValue::UNDEFINED);
        }
    }

    // Defer dropping PickerState and detached Closures until the current JS call stack unwinds.
    let removed = ACTIVE_PICKERS.with(|map| map.borrow_mut().remove(&id));
    if !detached.is_empty() || locale_cb.is_some() || removed.is_some() {
        defer_drop((detached, locale_cb, removed));
    }
}

fn dismiss_picker(state_rc: &Rc<RefCell<PickerState>>) {
    let (motion, close_js) = {
        let st = state_rc.borrow();
        if st.closed_done {
            return;
        }
        (st.motion.clone(), st.close_cb.clone())
    };
    if dom::get(&motion, "close").is_function() {
        if let Some(close_fn) = close_js {
            let _ = dom::call(&motion, "close", &[close_fn]);
            return;
        }
    }
    close_picker(state_rc);
}

fn populate(state_rc: Rc<RefCell<PickerState>>) -> js_sys::Promise {
    let emoji_state = {
        let mut st = state_rc.borrow_mut();
        if st.closed_done {
            return js_sys::Promise::resolve(&JsValue::UNDEFINED);
        }
        st.load_state = LoadState::Loading;
        st.count
            .set_text_content(Some(&t("common.loading", "読み込み中…")));
        st.emoji_state.clone()
    };

    let (ready_data, promise) = {
        let mut est = emoji_state.borrow_mut();
        if let Some(data) = est.catalog_data.clone() {
            (Some(data), None)
        } else if let Some(existing) = est.catalog_promise.clone() {
            (None, Some(existing))
        } else {
            let palette = est.palette.clone();
            let est_for_task = emoji_state.clone();
            let p = wasm_bindgen_futures::future_to_promise(async move {
                match load_catalog(&palette).await {
                    Ok(items) => {
                        est_for_task.borrow_mut().catalog_data = Some(Rc::new(items));
                        Ok(JsValue::UNDEFINED)
                    }
                    Err(err) => {
                        est_for_task.borrow_mut().catalog_promise = None;
                        Err(err)
                    }
                }
            });
            est.catalog_promise = Some(p.clone());
            (None, Some(p))
        }
    };

    if let Some(data) = ready_data {
        let is_open = {
            let mut st = state_rc.borrow_mut();
            if st.closed_done {
                return js_sys::Promise::resolve(&JsValue::UNDEFINED);
            }
            st.data = Some(data);
            st.load_state = LoadState::Ready;
            st.dialog.open()
        };
        if is_open {
            filter(&state_rc);
        }
        return js_sys::Promise::resolve(&JsValue::UNDEFINED);
    }

    let Some(load_promise) = promise else {
        return js_sys::Promise::resolve(&JsValue::UNDEFINED);
    };

    let weak = Rc::downgrade(&state_rc);
    wasm_bindgen_futures::future_to_promise(async move {
        let res = wasm_bindgen_futures::JsFuture::from(load_promise).await;
        let Some(rc) = weak.upgrade() else {
            return Ok(JsValue::UNDEFINED);
        };
        match res {
            Err(_) => {
                let is_open = {
                    let st = rc.borrow();
                    st.dialog.open() && !st.closed_done
                };
                if !is_open {
                    return Ok(JsValue::UNDEFINED);
                }
                let reload_btn: HtmlButtonElement =
                    el("button", "mini", Some(&t("common.reload", "再読み込み"))).unchecked_into();
                reload_btn.set_type("button");
                let weak_reload = Rc::downgrade(&rc);
                let reload_listener =
                    EventListener::new(reload_btn.as_ref(), "click", false, move |ev: Event| {
                        let btn = ev
                            .current_target()
                            .and_then(|t| t.dyn_into::<HtmlButtonElement>().ok());
                        let weak_inner = weak_reload.clone();
                        run_action(btn, || {
                            let Some(rc) = weak_inner.upgrade() else {
                                return Ok(JsValue::UNDEFINED);
                            };
                            Ok(populate(rc).into())
                        });
                    });
                let stale_listeners = {
                    let mut st = rc.borrow_mut();
                    if st.closed_done {
                        vec![reload_listener]
                    } else {
                        st.load_state = LoadState::Failed;
                        st.count.set_text_content(Some(""));
                        let msg = el(
                            "p",
                            "",
                            Some(&t("emoji.loadFailed", "絵文字を読み込めませんでした。")),
                        );
                        st.grid.replace_children_with_node_2(&msg, &reload_btn);
                        let mut stale = std::mem::take(&mut st.button_listeners);
                        if let Some(old_reload) = st.reload_listener.replace(reload_listener) {
                            stale.push(old_reload);
                        }
                        stale
                    }
                };
                if !stale_listeners.is_empty() {
                    let detached = detach_listeners(stale_listeners);
                    if !detached.is_empty() {
                        defer_drop(detached);
                    }
                }
            }
            Ok(_) => {
                let data = emoji_state.borrow().catalog_data.clone();
                let is_open = {
                    let mut st = rc.borrow_mut();
                    if st.closed_done {
                        return Ok(JsValue::UNDEFINED);
                    }
                    st.data = data;
                    st.load_state = LoadState::Ready;
                    st.dialog.open()
                };
                if is_open {
                    filter(&rc);
                }
            }
        }
        Ok(JsValue::UNDEFINED)
    })
}

pub(crate) fn open(emoji_state: Rc<RefCell<EmojiState>>, options: JsValue) -> JsValue {
    let trigger = dom::get(&options, "trigger");
    let pressed = dom::get(&options, "pressed");
    let choose = dom::get(&options, "choose");
    let dismiss = dom::get(&options, "dismiss");
    let sheet_motion = dom::get(&options, "sheetMotion");

    let source = dom::call(&trigger, "getBoundingClientRect", &[]);

    let dialog: HtmlDialogElement = el("dialog", "", None).unchecked_into();
    dialog.set_id("emoji-dialog");
    let _ = dialog.set_attribute("aria-label", &t("emoji.title", "リアクションを選ぶ"));

    let row = el("div", "row grip emoji-grip", None);

    let query: HtmlInputElement = el("input", "", None).unchecked_into();
    query.set_type("search");
    query.set_id("emoji-search");
    let search_placeholder = t("emoji.search", "絵文字を検索");
    query.set_placeholder(&search_placeholder);
    let _ = query.set_attribute("aria-label", &search_placeholder);
    query.set_autocomplete("off");
    query.set_spellcheck(false);
    query.set_max_length(80);

    let cancel: HtmlButtonElement = el("button", "plain emoji-close", None).unchecked_into();
    cancel.set_type("button");
    let _ = cancel.append_child(&icon("close-icon"));
    let _ = cancel.set_attribute("aria-label", &t("common.close", "閉じる"));

    if match_media_matches("(pointer: coarse)") {
        let _ = cancel.set_attribute("autofocus", "");
    } else {
        let _ = query.set_attribute("autofocus", "");
    }
    let _ = row.append_child(&query);
    let _ = row.append_child(&cancel);

    let bar = el("div", "row emoji-bar", None);
    let category: HtmlSelectElement = el("select", "", None).unchecked_into();
    let _ = category.set_attribute("aria-label", &t("emoji.categories", "絵文字の種類"));
    let all_opt =
        HtmlOptionElement::new_with_text_and_value(&t("common.all", "すべて"), "").expect("option");
    let _ = category.add_with_html_option_element(&all_opt);
    for &(value, key, fallback) in CATEGORIES {
        let opt =
            HtmlOptionElement::new_with_text_and_value(&t(key, fallback), value).expect("option");
        let _ = category.add_with_html_option_element(&opt);
    }

    let count = el("span", "", Some(&t("common.loading", "読み込み中…")));
    let _ = count.set_attribute("role", "status");
    let _ = bar.append_child(&category);
    let _ = bar.append_child(&count);

    let grid = el("div", "emoji-results", None);
    let _ = grid.set_attribute("role", "group");
    let _ = grid.set_attribute("aria-label", &t("emoji.label", "絵文字"));

    let _ = dialog.append_child(&row);
    let _ = dialog.append_child(&bar);
    let _ = dialog.append_child(&grid);
    if let Some(body) = dom::document().body() {
        let _ = body.append_child(&dialog);
    }

    let mut settle_fn = None;
    let closed = js_sys::Promise::new(&mut |resolve, _reject| {
        settle_fn = Some(resolve);
    });

    let picker_id = NEXT_PICKER_ID.with(|next| {
        let mut guard = next.borrow_mut();
        let id = *guard;
        *guard += 1;
        id
    });

    let origin_trigger = Rc::new(RefCell::new(Some(trigger.clone())));
    let state_rc = Rc::new(RefCell::new(PickerState {
        id: picker_id,
        emoji_state,
        trigger: trigger.clone(),
        origin_trigger: origin_trigger.clone(),
        pressed,
        choose,
        dismiss,
        dialog: dialog.clone(),
        query: query.clone(),
        cancel: cancel.clone(),
        category: category.clone(),
        count: count.clone(),
        grid: grid.clone(),
        motion: JsValue::UNDEFINED,
        close_cb: None,
        closed,
        settle: settle_fn,
        locale_observer: None,
        locale_cb: None,
        data: None,
        matches: Vec::new(),
        load_state: LoadState::Loading,
        closed_done: false,
        event_listeners: Vec::new(),
        button_listeners: Vec::new(),
        reload_listener: None,
    }));

    ACTIVE_PICKERS.with(|map| {
        map.borrow_mut().insert(picker_id, state_rc.clone());
    });

    let weak = Rc::downgrade(&state_rc);

    // Callbacks handed to external sheetMotion use Weak/cleared handles so
    // late or post-reset invocations cannot touch a dropped Rust closure or
    // retain PickerState / trigger DOM nodes.
    let close_cb = {
        let w = weak.clone();
        Closure::wrap(Box::new(move || {
            if let Some(rc) = w.upgrade() {
                close_picker(&rc);
            }
        }) as Box<dyn FnMut()>)
        .into_js_value()
    };
    let dismiss_cb = {
        let w = weak.clone();
        Closure::wrap(Box::new(move || {
            if let Some(rc) = w.upgrade() {
                dismiss_picker(&rc);
            }
        }) as Box<dyn FnMut()>)
        .into_js_value()
    };
    let origin_cb = {
        let orig = origin_trigger;
        Closure::wrap(
            Box::new(move || orig.borrow().clone().unwrap_or(JsValue::UNDEFINED))
                as Box<dyn FnMut() -> JsValue>,
        )
        .into_js_value()
    };

    let mobile = match_media("(max-width: 470px)");
    let motion_opts = js_sys::Object::new();
    dom::set(motion_opts.as_ref(), "mobile", &mobile);
    dom::set(motion_opts.as_ref(), "scroll", grid.as_ref());
    dom::set(motion_opts.as_ref(), "origin", &origin_cb);
    let motion = call_fn(
        &sheet_motion,
        &[
            dialog.clone().into(),
            row.into(),
            dismiss_cb,
            motion_opts.into(),
        ],
    );

    {
        let mut st = state_rc.borrow_mut();
        st.motion = motion.clone();
        st.close_cb = Some(close_cb);

        // cancel.onclick
        let w_cancel = weak.clone();
        attach_event(&mut st, cancel.as_ref(), "click", move |ev: Event| {
            let btn = ev
                .current_target()
                .and_then(|t| t.dyn_into::<HtmlButtonElement>().ok());
            let w = w_cancel.clone();
            run_action(btn, || {
                if let Some(rc) = w.upgrade() {
                    dismiss_picker(&rc);
                }
                Ok(JsValue::UNDEFINED)
            });
        });

        // dialog.oncancel
        let w_dcancel = weak.clone();
        attach_event(&mut st, dialog.as_ref(), "cancel", move |ev: Event| {
            ev.prevent_default();
            if let Some(rc) = w_dcancel.upgrade() {
                dismiss_picker(&rc);
            }
        });

        // dialog.onclick (backdrop click outside rect)
        let w_dclick = weak.clone();
        let dialog_ref = dialog.clone();
        attach_event(&mut st, dialog.as_ref(), "click", move |ev: Event| {
            let Some(target) = ev.target() else {
                return;
            };
            if !js_sys::Object::is(target.as_ref(), dialog_ref.as_ref()) {
                return;
            }
            let Ok(me) = ev.dyn_into::<MouseEvent>() else {
                return;
            };
            let r = dialog_ref.get_bounding_client_rect();
            let x = me.client_x() as f64;
            let y = me.client_y() as f64;
            if x < r.left() || x > r.right() || y < r.top() || y > r.bottom() {
                if let Some(rc) = w_dclick.upgrade() {
                    dismiss_picker(&rc);
                }
            }
        });

        // dialog close event (once)
        let w_dclose = weak.clone();
        attach_event_once(&mut st, dialog.as_ref(), "close", move |_| {
            if let Some(rc) = w_dclose.upgrade() {
                close_picker(&rc);
            }
        });

        // category.onchange
        let w_cat = weak.clone();
        let q_cat = query.clone();
        attach_event(&mut st, category.as_ref(), "change", move |_| {
            q_cat.set_value("");
            if let Some(rc) = w_cat.upgrade() {
                filter(&rc);
            }
        });

        // query.oninput
        let w_input = weak.clone();
        let c_input = category.clone();
        attach_event(&mut st, query.as_ref(), "input", move |_| {
            c_input.set_value("");
            if let Some(rc) = w_input.upgrade() {
                filter(&rc);
            }
        });

        // grid.onscroll
        let w_scroll = weak.clone();
        attach_event(&mut st, grid.as_ref(), "scroll", move |_| {
            let Some(rc) = w_scroll.upgrade() else {
                return;
            };
            let should_append = {
                let st = rc.borrow();
                if st.closed_done {
                    false
                } else {
                    let count = st.grid.child_element_count() as usize;
                    count < st.matches.len()
                        && (st.grid.scroll_height() as f64
                            - st.grid.scroll_top() as f64
                            - st.grid.client_height() as f64)
                            < 200.0
                }
            };
            if should_append {
                append_block(&rc);
            }
        });

        // query.onkeydown
        let w_qkey = weak.clone();
        let q_ref = query.clone();
        let g_ref = grid.clone();
        attach_event(&mut st, query.as_ref(), "keydown", move |ev: Event| {
            let Ok(kev) = ev.dyn_into::<KeyboardEvent>() else {
                return;
            };
            if kev.is_composing() || kev.key_code() == 229 {
                return;
            }
            let key = kev.key();
            if key == "Escape" {
                kev.prevent_default();
                if let Some(rc) = w_qkey.upgrade() {
                    dismiss_picker(&rc);
                }
                return;
            }
            let has_matches = w_qkey.upgrade().is_some_and(|rc| {
                let st = rc.borrow();
                !st.closed_done && !st.matches.is_empty()
            });
            if !has_matches {
                return;
            }
            if key == "ArrowDown" {
                kev.prevent_default();
                if let Some(first) = g_ref.first_element_child() {
                    if let Some(html) = first.dyn_ref::<HtmlElement>() {
                        let _ = html.focus();
                    }
                }
            } else if key == "Enter" && !q_ref.value().trim().is_empty() {
                kev.prevent_default();
                if let Some(first) = g_ref.first_element_child() {
                    if let Some(html) = first.dyn_ref::<HtmlElement>() {
                        html.click();
                    }
                }
            }
        });

        // grid.onfocusin
        let w_focus = weak.clone();
        let g_focus = grid.clone();
        attach_event(&mut st, grid.as_ref(), "focusin", move |ev: Event| {
            let active = w_focus.upgrade().is_some_and(|rc| !rc.borrow().closed_done);
            if !active {
                return;
            }
            let Ok(fe) = ev.dyn_into::<FocusEvent>() else {
                return;
            };
            let Some(target) = fe.target().and_then(|t| t.dyn_into::<Element>().ok()) else {
                return;
            };
            if !target.matches(".emoji").unwrap_or(false) {
                return;
            }
            if let Ok(Some(prev)) = g_focus.query_selector("[tabindex=\"0\"]") {
                let _ = prev.set_attribute("tabindex", "-1");
            }
            if let Some(html) = target.dyn_ref::<HtmlElement>() {
                html.set_tab_index(0);
            }
        });

        // grid.onkeydown
        let w_gkey = weak.clone();
        let q_gkey = query.clone();
        let g_gkey = grid.clone();
        attach_event(&mut st, grid.as_ref(), "keydown", move |ev: Event| {
            let Ok(kev) = ev.dyn_into::<KeyboardEvent>() else {
                return;
            };
            if kev.alt_key() || kev.ctrl_key() || kev.meta_key() {
                return;
            }
            let Some(target) = kev.target().and_then(|t| t.dyn_into::<Element>().ok()) else {
                return;
            };
            if !target.matches(".emoji").unwrap_or(false) {
                return;
            }
            let cols = web_sys::window()
                .and_then(|w| w.get_computed_style(&g_gkey).ok().flatten())
                .and_then(|s| s.get_property_value("grid-template-columns").ok())
                .map(|v| v.split(' ').count().max(1) as i32)
                .unwrap_or(1);
            let step = match kev.key().as_str() {
                "ArrowLeft" => -1,
                "ArrowRight" => 1,
                "ArrowDown" => cols,
                "ArrowUp" => -cols,
                _ => return,
            };
            kev.prevent_default();
            let children = g_gkey.children();
            let mut pos = -1i32;
            for i in 0..children.length() {
                if let Some(child) = children.item(i) {
                    if js_sys::Object::is(child.as_ref(), target.as_ref()) {
                        pos = i as i32;
                        break;
                    }
                }
            }
            if pos < 0 {
                return;
            }
            let index = pos + step;
            if index < 0 {
                let _ = q_gkey.focus();
                return;
            }
            if (index as u32) >= g_gkey.child_element_count() {
                if let Some(rc) = w_gkey.upgrade() {
                    if rc.borrow().closed_done {
                        return;
                    }
                    append_block(&rc);
                }
            }
            if let Some(next_el) = g_gkey.children().item(index as u32) {
                if let Some(html) = next_el.dyn_ref::<HtmlElement>() {
                    let _ = html.focus();
                }
            }
        });

        // localeObserver on documentElement lang attribute
        let w_loc = weak.clone();
        let locale_cb = Closure::wrap(Box::new(move || {
            if let Some(rc) = w_loc.upgrade() {
                refresh_locale(&rc);
            }
        }) as Box<dyn FnMut()>);
        if let Ok(observer) = MutationObserver::new(locale_cb.as_ref().unchecked_ref()) {
            if let Some(doc_el) = dom::document().document_element() {
                let obs_opts = MutationObserverInit::new();
                obs_opts.set_attributes(true);
                obs_opts.set_attribute_filter(&js_sys::Array::of1(&JsValue::from_str("lang")));
                let _ = observer.observe_with_options(&doc_el, &obs_opts);
            }
            st.locale_observer = Some(observer);
            st.locale_cb = Some(locale_cb);
        }
    }

    let _ = dialog.show_modal();
    let _ = dom::call(&motion, "open", &[source]);
    let _ = populate(state_rc);

    let handle = js_sys::Object::new();
    {
        let w = weak.clone();
        let close_fn = Closure::wrap(Box::new(move || {
            if let Some(rc) = w.upgrade() {
                close_picker(&rc);
            }
        }) as Box<dyn FnMut()>);
        dom::set(handle.as_ref(), "close", &close_fn.into_js_value());
    }
    {
        let w = weak;
        let update_fn = Closure::wrap(Box::new(move |next: JsValue| {
            if let Some(rc) = w.upgrade() {
                update_pressed(&rc, next);
            }
        }) as Box<dyn FnMut(JsValue)>);
        dom::set(handle.as_ref(), "update", &update_fn.into_js_value());
    }
    handle.into()
}
