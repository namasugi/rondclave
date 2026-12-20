mod confirm;
mod drag;

use std::cell::RefCell;
use std::rc::Rc;

use js_sys::{Array, Function, Number, Object, Reflect};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{future_to_promise, JsFuture};
use web_sys::{
    AddEventListenerOptions, Element, Event, EventTarget, FocusOptions, HtmlElement,
    HtmlFormElement, HtmlOptionElement, HtmlSelectElement,
};

use crate::dom::{document, get, set, t};
use crate::runtime::{find, id, invoke, read, try_invoke, write};

const HIDDEN_ON_END: &[&str] = &["bookmarks-more", "mentions-more", "sessions-revoke-others"];

const CLEARED_ON_END: &[&str] = &[
    "title",
    "description",
    "results",
    "identity-name",
    "identity-id",
    "speakers",
    "speaker-count",
    "turn-segments",
    "turn-count",
    "search-info",
    "roster",
    "identity-role",
    "usage",
    "pause-info",
    "draft-files",
    "file-error",
    "bookmarks-list",
    "bookmarks-status",
    "mentions-list",
    "mentions-status",
    "key-list",
    "session-list",
    "sessions-status",
];

pub(crate) fn is_truthy(val: &JsValue) -> bool {
    val.is_truthy()
}

pub(crate) fn is_nullish(val: &JsValue) -> bool {
    val.is_null() || val.is_undefined()
}

pub(crate) fn call_method(obj: &JsValue, name: &str, args: &[JsValue]) -> JsValue {
    let func_val = get(obj, name);
    let func = func_val
        .dyn_ref::<Function>()
        .unwrap_or_else(|| wasm_bindgen::throw_str(&format!("{name} is not a function")));
    let arr = Array::new_with_length(args.len() as u32);
    for (idx, arg) in args.iter().enumerate() {
        arr.set(idx as u32, arg.clone());
    }
    match Reflect::apply(func, obj, &arr) {
        Ok(val) => val,
        Err(err) => wasm_bindgen::throw_val(err),
    }
}

pub(crate) fn call_opt_method(obj: &JsValue, name: &str, args: &[JsValue]) -> JsValue {
    if is_nullish(obj) {
        return JsValue::UNDEFINED;
    }
    call_method(obj, name, args)
}

pub(crate) fn el_with(tag: &str, cls: &str, text: Option<&str>) -> Element {
    let element = document()
        .create_element(tag)
        .expect("create_element should succeed");
    if !cls.is_empty() {
        element.set_class_name(cls);
    }
    if let Some(value) = text {
        element.set_text_content(Some(value));
    }
    element
}

pub(crate) fn set_hidden(el: &Element, hidden: bool) {
    if let Some(html) = el.dyn_ref::<HtmlElement>() {
        html.set_hidden(hidden);
    } else {
        set(el.as_ref(), "hidden", &JsValue::from_bool(hidden));
    }
}

pub(crate) fn is_hidden(el: &Element) -> bool {
    if let Some(html) = el.dyn_ref::<HtmlElement>() {
        html.hidden()
    } else {
        is_truthy(&get(el.as_ref(), "hidden"))
    }
}

pub(crate) fn listen_opts(
    target: &EventTarget,
    event: &str,
    capture: bool,
    passive: Option<bool>,
    handler: impl FnMut(Event) + 'static,
) {
    let closure = Closure::wrap(Box::new(handler) as Box<dyn FnMut(Event)>);
    let js_fn = closure.into_js_value();
    if let Some(func) = js_fn.dyn_ref::<Function>() {
        let opts = AddEventListenerOptions::new();
        opts.set_capture(capture);
        if let Some(p) = passive {
            opts.set_passive(p);
        }
        let _ = target
            .add_event_listener_with_callback_and_add_event_listener_options(event, func, &opts);
        store_listener_on_target(target, &js_fn);
    }
}

fn store_listener_on_target(target: &EventTarget, listener: &JsValue) {
    let sym = js_sys::Symbol::for_("rondclave.listeners.v1");
    let key: &JsValue = sym.as_ref();
    let arr = match Reflect::get(target.as_ref(), key) {
        Ok(val) if Array::is_array(&val) => val.unchecked_into::<Array>(),
        _ => {
            let fresh = Array::new();
            let _ = Reflect::set(target.as_ref(), key, fresh.as_ref());
            fresh
        }
    };
    arr.push(listener);
}

fn inc(name: &str) {
    let next = read(name).as_f64().unwrap_or(0.0) + 1.0;
    write(name, &JsValue::from_f64(next));
}

fn js_to_vec(iterable: &JsValue) -> Vec<JsValue> {
    let mut out = Vec::new();
    if is_nullish(iterable) {
        return out;
    }
    if let Ok(Some(iter)) = js_sys::try_iter(iterable) {
        for item in iter.flatten() {
            out.push(item);
        }
    }
    out
}

fn js_value_to_string(val: &JsValue) -> String {
    if let Some(s) = val.as_string() {
        return s;
    }
    if is_nullish(val) {
        return String::new();
    }
    if let Some(string_fn) = get(&js_sys::global(), "String").dyn_ref::<Function>() {
        if let Ok(converted) = Reflect::apply(string_fn, &JsValue::UNDEFINED, &Array::of1(val)) {
            if let Some(s) = converted.as_string() {
                return s;
            }
        }
    }
    String::new()
}

fn same_value(a: &JsValue, b: &JsValue) -> bool {
    a == b
}

fn same_viewer_check(screen_hidden: bool, id_val: &JsValue, role: &JsValue, gen: &JsValue) -> bool {
    if !is_truthy(&read("screenKey")) || screen_hidden {
        return false;
    }
    let me = read("me");
    if is_nullish(&me) {
        return false;
    }
    same_value(&get(&me, "id"), id_val)
        && same_value(&get(&me, "role"), role)
        && Number::is_safe_integer(gen)
        && same_value(&get(&me, "generation"), gen)
}

fn can_write(room: &JsValue) -> bool {
    is_truthy(&invoke("canWrite", std::slice::from_ref(room)))
}

fn should_refresh_muse() -> bool {
    is_truthy(&read("me"))
        && call_opt_method(&read("people"), "selectedView", &[])
            .as_string()
            .as_deref()
            == Some("connect")
        && read("activeConnectMethod").as_string().as_deref() == Some("muse")
        && call_opt_method(&read("settingsView"), "route", &[])
            .as_string()
            .as_deref()
            == Some("agents")
}

#[wasm_bindgen(js_name = "endSession")]
pub fn end_session(message: JsValue) {
    let doc = document();
    write("reopen", &JsValue::UNDEFINED);
    call_method(&read("roomManagement"), "reset", &[]);
    invoke("closeQuickSwitcher", &[JsValue::FALSE]);
    call_method(
        &read("layersView"),
        "resetQuickSwitcher",
        &[Array::new().into()],
    );
    call_opt_method(&read("sessionConfirm"), "close", &[]);
    let active = read("active");
    invoke("closeEmojiDialog", std::slice::from_ref(&active));
    invoke("clearInbox", &[]);
    invoke("clearManagement", &[]);
    invoke("flushTypingIdle", &[]);
    invoke("clearRoomPresence", std::slice::from_ref(&active));
    invoke("stopLive", &[]);
    invoke("clearSessionExpiry", &[]);

    write("bookmarksCursor", &JsValue::UNDEFINED);
    write("mentionsCursor", &JsValue::UNDEFINED);
    write("pinsCursor", &JsValue::UNDEFINED);
    inc("pinsVersion");
    inc("bookmarksVersion");
    inc("mentionsVersion");
    inc("sessionVersionSeq");

    call_method(
        &read("chatShell"),
        "setPinnedCount",
        &[JsValue::from_f64(0.0)],
    );
    write("deltaEnabled", &JsValue::FALSE);
    write("presenceSupported", &JsValue::FALSE);
    write("aiSeenSupported", &JsValue::FALSE);
    write("hintTransport", &JsValue::UNDEFINED);
    write("passkeyRekey", &JsValue::UNDEFINED);
    call_opt_method(&read("museReauthAbort"), "abort", &[]);
    write("museReauthAbort", &JsValue::UNDEFINED);
    write("screenKey", &JsValue::from_str(""));
    invoke("dropCache", &[]);
    inc("sessionVersion");
    inc("syncVersion");
    inc("rosterVersion");
    inc("controlVersion");

    let requests = read("requests");
    for req in js_to_vec(&requests) {
        call_method(&req, "abort", &[]);
    }
    call_method(&requests, "clear", &[]);

    write("me", &JsValue::UNDEFINED);
    write("control", &JsValue::UNDEFINED);
    write("active", &JsValue::UNDEFINED);
    write("createAttempt", &JsValue::UNDEFINED);
    write("requestedPause", &JsValue::UNDEFINED);
    inc("rosterGeneration");
    write("roster", &JsValue::NULL);

    invoke("resetProfileForm", &[]);
    call_method(&read("visiblePortraits"), "disconnect", &[]);
    call_method(&read("profiles"), "clear", &[]);

    if let Ok(images) = doc.query_selector_all(".profile-image") {
        for i in 0..images.length() {
            if let Some(node) = images.item(i) {
                if let Some(el) = node.dyn_ref::<Element>() {
                    el.remove();
                }
            }
        }
    }
    id("avatar-current").replace_children_with_node_0();
    if let Ok(Some(avatar)) = id("identity").query_selector(".avatar") {
        let _ = avatar.remove_attribute("data-avatar-id");
    }

    let object_urls = read("objectURLs");
    for url in js_to_vec(&object_urls) {
        invoke("release", &[url]);
    }

    write("controlBusy", &JsValue::FALSE);
    write("controlKnown", &JsValue::FALSE);
    write("creating", &JsValue::FALSE);
    call_method(&read("drafts"), "clear", &[]);
    write("rooms", &Array::new().into());
    write("roomsRevision", &JsValue::UNDEFINED);
    write("watchState", &JsValue::UNDEFINED);
    invoke("clearNotice", &[]);
    invoke("controlNote", &[JsValue::from_str("")]);
    call_method(&read("peopleConfirm"), "reset", &[]);
    invoke("unmountMusePanel", &[]);
    call_method(&read("people"), "reset", &[]);
    invoke("clearToken", &[]);
    invoke("resetRoomKeys", &[]);
    invoke("clearAccess", &[]);
    call_method(&read("appUpdate"), "reset", &[]);
    invoke(
        "showBadge",
        &[JsValue::from_f64(0.0), JsValue::from_f64(0.0)],
    );
    call_method(&read("sidebarView"), "setControl", &[]);
    invoke("setSidebarSearch", &[JsValue::FALSE]);
    inc("keyVersion");

    if let Ok(forms) = doc.query_selector_all("form") {
        for i in 0..forms.length() {
            if let Some(node) = forms.item(i) {
                if let Some(form) = node.dyn_ref::<HtmlFormElement>() {
                    form.reset();
                }
            }
        }
    }

    invoke("roomHint", &[]);
    for elem_id in HIDDEN_ON_END {
        set_hidden(&id(elem_id), true);
    }
    for elem_id in CLEARED_ON_END {
        id(elem_id).replace_children_with_node_0();
    }

    invoke("editRoom", &[JsValue::FALSE]);
    invoke("navigate", &[JsValue::from_str("welcome")]);
    let app = id("app");
    set_hidden(&app, true);
    set_hidden(&id("gate"), false);
    let _ = app.remove_attribute("data-role");
    call_method(&read("auth"), "clear", &[message]);
}

#[wasm_bindgen(js_name = "returnTarget")]
pub fn return_target() -> JsValue {
    let viewer = invoke("viewer", &[]);
    let viewer_id = get(&viewer, "id");
    let viewer_role = get(&viewer, "role");
    let viewer_gen = get(&viewer, "generation");

    let active = read("active");
    let room_id = get(&active, "id");
    let draft = get(&active, "draft");
    let initial_text = if is_truthy(&get(&active, "loaded"))
        && can_write(&get(&active, "room"))
        && !is_truthy(&get(&draft, "sending"))
        && !is_truthy(&get(&draft, "attempt"))
    {
        get(&draft, "body")
    } else {
        JsValue::from_str("")
    };

    let text = Rc::new(RefCell::new(initial_text));
    let forget_text_ref = Rc::clone(&text);
    let forget_text_cb = Closure::wrap(Box::new(move || {
        *forget_text_ref.borrow_mut() = JsValue::from_str("");
    }) as Box<dyn FnMut()>);

    let open_text_ref = Rc::clone(&text);
    let open_cb = Closure::wrap(Box::new(move || -> js_sys::Promise {
        let viewer_id = viewer_id.clone();
        let viewer_role = viewer_role.clone();
        let viewer_gen = viewer_gen.clone();
        let room_id = room_id.clone();
        let text_cell = Rc::clone(&open_text_ref);

        future_to_promise(async move {
            let doc = document();
            let page = call_method(&read("chatShell"), "page", &[]);
            if is_truthy(&read("active"))
                || page.as_string().as_deref() != Some("welcome")
                || !same_viewer_check(doc.hidden(), &viewer_id, &viewer_role, &viewer_gen)
            {
                return Ok(JsValue::UNDEFINED);
            }

            let rooms = read("rooms");
            let room = js_to_vec(&rooms)
                .into_iter()
                .find(|r| same_value(&get(r, "id"), &room_id));
            let Some(room) = room else {
                return Ok(JsValue::UNDEFINED);
            };

            let session = read("sessionVersion");
            let loading = try_invoke("openRoom", &[room])?;
            let view = read("active");
            if let Ok(promise) = loading.dyn_into::<js_sys::Promise>() {
                JsFuture::from(promise).await?;
            }

            let restore_session = session.clone();
            let restore_view = view.clone();
            let restore_id = viewer_id.clone();
            let restore_role = viewer_role.clone();
            let restore_gen = viewer_gen.clone();
            let restore_room_id = room_id.clone();
            let restore_text = Rc::clone(&text_cell);

            let restore_draft = move || {
                let current_active = read("active");
                let current_draft = get(&restore_view, "draft");
                let body_val = find("body")
                    .map(|el| get(el.as_ref(), "value"))
                    .unwrap_or(JsValue::UNDEFINED);
                let captured = restore_text.borrow().clone();

                if !same_value(&restore_session, &read("sessionVersion"))
                    || !same_viewer_check(
                        document().hidden(),
                        &restore_id,
                        &restore_role,
                        &restore_gen,
                    )
                    || is_nullish(&restore_view)
                    || !is_truthy(&get(&restore_view, "loaded"))
                    || !same_value(&restore_view, &current_active)
                    || !same_value(&get(&restore_view, "id"), &restore_room_id)
                    || !can_write(&get(&restore_view, "room"))
                    || is_truthy(&get(&current_draft, "sending"))
                    || is_truthy(&get(&current_draft, "attempt"))
                    || is_truthy(&body_val)
                    || !is_truthy(&captured)
                {
                    return;
                }
                set(id("body").as_ref(), "value", &captured);
                invoke("updateComposer", &[]);
            };

            if is_truthy(&read("deltaEnabled"))
                && !is_nullish(&view)
                && !is_truthy(&get(&view, "loaded"))
                && same_value(&view, &read("active"))
            {
                let cb = Closure::wrap(Box::new(restore_draft) as Box<dyn FnMut()>);
                set(&view, "afterBaseline", &cb.into_js_value());
            } else {
                restore_draft();
            }

            Ok(JsValue::UNDEFINED)
        })
    }) as Box<dyn FnMut() -> js_sys::Promise>);

    let handle = Object::new();
    set(&handle, "forgetText", &forget_text_cb.into_js_value());
    set(&handle, "open", &open_cb.into_js_value());
    handle.into()
}

#[wasm_bindgen(js_name = "leaveScreen")]
pub fn leave_screen() {
    let me = read("me");
    let target = if is_truthy(&me) {
        let active = read("active");
        if is_truthy(&active) {
            return_target()
        } else {
            active
        }
    } else {
        read("reopen")
    };
    set_hidden(&id("app"), true);
    let message_cb = Closure::wrap(
        Box::new(|| JsValue::from_str(&t("security.locked"))) as Box<dyn FnMut() -> JsValue>
    );
    end_session(message_cb.into_js_value());
    write("reopen", &target);
}

#[wasm_bindgen(js_name = "installOrderLifecycle")]
pub fn install_order_lifecycle() {
    let doc = document();
    let win = web_sys::window().expect("window should exist");

    if let Some(target) = doc.dyn_ref::<EventTarget>() {
        listen_opts(target, "visibilitychange", true, None, |_event| {
            let hidden = document().hidden();
            if hidden {
                invoke("flushTypingIdle", &[]);
                invoke("clearMusePanel", &[]);
                call_opt_method(&read("museReauthAbort"), "abort", &[]);
            } else if should_refresh_muse() {
                call_opt_method(&read("musePanelHandle"), "refresh", &[]);
            }
            let locked = is_truthy(&read("lockEnabled")) || is_truthy(&read("changingLock"));
            let has_session = is_truthy(&read("me")) || is_truthy(&read("screenKey"));
            if hidden && locked && has_session {
                leave_screen();
            }
        });
    }

    if let Some(target) = win.dyn_ref::<EventTarget>() {
        listen_opts(target, "pagehide", false, None, |_event| {
            invoke("flushTypingIdle", &[]);
            invoke("clearMusePanel", &[]);
            call_opt_method(&read("museReauthAbort"), "abort", &[]);
            let locked = is_truthy(&read("lockEnabled")) || is_truthy(&read("changingLock"));
            if locked {
                leave_screen();
                call_opt_method(&read("reopen"), "forgetText", &[]);
            } else {
                end_session(JsValue::UNDEFINED);
            }
        });

        listen_opts(target, "pageshow", false, None, |event| {
            if is_truthy(&get(event.as_ref(), "persisted")) {
                let _ = invoke("start", &[]);
                if should_refresh_muse() {
                    call_opt_method(&read("musePanelHandle"), "refresh", &[]);
                }
            }
        });
    }
}

#[wasm_bindgen(js_name = "drawRooms")]
pub fn draw_rooms() {
    let rooms = read("rooms");
    if drag::defer_draw(&rooms) {
        return;
    }

    let doc = document();
    let list = id("rooms");
    let active_el = doc.active_element();
    let focus_id = active_el
        .as_ref()
        .and_then(|el| el.closest(".room-tile").ok().flatten())
        .and_then(|tile| tile.get_attribute("data-room-id"));
    let focus_type = if active_el
        .as_ref()
        .is_some_and(|el| el.matches(".room-more").unwrap_or(false))
    {
        ".room-more"
    } else {
        ".room-link"
    };

    let selector_el = id("export-room");
    let selector = selector_el
        .dyn_ref::<HtmlSelectElement>()
        .expect("export-room should be a select element");
    let previous = selector.value();

    let rooms_vec = js_to_vec(&rooms);
    let options = Array::new_with_length(rooms_vec.len() as u32);
    let mut has_previous = false;
    for (idx, room) in rooms_vec.iter().enumerate() {
        let name = js_value_to_string(&get(room, "name"));
        let room_id = js_value_to_string(&get(room, "id"));
        if room_id == previous {
            has_previous = true;
        }
        let option = HtmlOptionElement::new_with_text_and_value(&name, &room_id)
            .expect("option creation should succeed");
        options.set(idx as u32, option.into());
    }
    if let Some(replace_fn) = get(selector.as_ref(), "replaceChildren").dyn_ref::<Function>() {
        let _ = Reflect::apply(replace_fn, selector.as_ref(), &options);
    }
    if has_previous {
        selector.set_value(&previous);
    }

    let markdown = id("markdown");
    let disabled = rooms_vec.is_empty() || selector.disabled();
    set(markdown.as_ref(), "disabled", &JsValue::from_bool(disabled));

    let ordered = drag::display_vec(&rooms);
    let active = read("active");
    let active_id = if is_nullish(&active) {
        JsValue::UNDEFINED
    } else {
        get(&active, "id")
    };
    let room_drawer = read("roomDrawer");
    let room_management = read("roomManagement");

    let items = Array::new_with_length(ordered.len() as u32);
    for (index, room) in ordered.iter().enumerate() {
        let pinned = get(room, "pinned").as_bool() == Some(true);
        let same_group = |peer: &JsValue| get(peer, "pinned").as_bool() == Some(pinned);
        let has_prev = index > 0 && same_group(&ordered[index - 1]);
        let has_next = index + 1 < ordered.len() && same_group(&ordered[index + 1]);
        let ink = if !is_nullish(&active_id) && same_value(&get(room, "id"), &active_id) {
            call_method(&room_drawer, "currentInk", &[])
        } else {
            JsValue::UNDEFINED
        };
        let has_menu = is_truthy(&call_method(
            &room_management,
            "available",
            std::slice::from_ref(room),
        ));

        let entry = Object::new();
        set(&entry, "room", room);
        set(&entry, "readOnly", &JsValue::from_bool(!can_write(room)));
        set(&entry, "ink", &ink);
        set(
            &entry,
            "hasNeighbor",
            &JsValue::from_bool(has_prev || has_next),
        );
        set(&entry, "hasMenu", &JsValue::from_bool(has_menu));
        items.set(index as u32, entry.into());
    }
    call_method(&read("sidebarView"), "update", &[items.into()]);

    if let Some(ref target_id) = focus_id {
        if !is_hidden(&list) {
            let mut found_tile = None;
            if let Ok(tiles) = list.query_selector_all(".room-tile") {
                for i in 0..tiles.length() {
                    if let Some(node) = tiles.item(i) {
                        if let Some(tile) = node.dyn_ref::<Element>() {
                            if tile.get_attribute("data-room-id").as_deref()
                                == Some(target_id.as_str())
                            {
                                found_tile = Some(tile.clone());
                                break;
                            }
                        }
                    }
                }
            }
            if let Some(tile) = found_tile {
                let target = tile
                    .query_selector(focus_type)
                    .ok()
                    .flatten()
                    .or_else(|| tile.query_selector(".room-link").ok().flatten());
                if let Some(target) = target {
                    let is_current = doc
                        .active_element()
                        .is_some_and(|cur| cur.is_same_node(Some(target.as_ref())));
                    if !is_current {
                        if let Some(html) = target.dyn_ref::<HtmlElement>() {
                            let opts = FocusOptions::new();
                            opts.set_prevent_scroll(true);
                            let _ = html.focus_with_options(&opts);
                        }
                    }
                }
            }
        }
    }

    call_method(&room_management, "reconcile", &[]);
}
