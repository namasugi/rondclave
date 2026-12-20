use std::cell::{Cell, RefCell};
use std::rc::Rc;

use js_sys::{Array, Function, Map};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{
    Element, Event, EventInit, HtmlDetailsElement, HtmlDialogElement, HtmlElement,
    HtmlInputElement, KeyboardEvent, MouseEvent,
};

use crate::dom;
use crate::runtime;

mod helpers;
mod room_info;
pub(crate) mod settings;

use helpers::{
    bump_page_version, dialog_is_open, focus, focus_no_scroll, has_open_dialog,
    has_open_non_drawer_dialog, is_truthy, js_string_or_empty, listen_capture, media_matches,
    optional_call, set_oncancel, set_onclick, set_onpointerdown,
};

use room_info::{reset_room_title, room_info_reset, room_info_settle, room_info_visible};
use settings::{
    close_management, current_settings_route, go_back_settings, settings_back_reveal,
    settings_back_settle, settings_back_settling, show_management,
};

thread_local! {
    static LAST_TOUCH_STOP: Cell<f64> = const { Cell::new(f64::NEG_INFINITY) };
    static NAV_INSTALLED: Cell<bool> = const { Cell::new(false) };
    static PENDING_SEARCH_APPLY: RefCell<Option<bool>> = const { RefCell::new(None) };
    static SEARCH_APPLY_CB: RefCell<Option<Closure<dyn FnMut()>>> = const { RefCell::new(None) };
}

#[wasm_bindgen(js_name = clearToken)]
pub fn clear_token() {
    let token = runtime::id("token").unchecked_into::<HtmlInputElement>();
    token.set_value("");
    runtime::id("token-heading").set_text_content(Some(""));
    runtime::id("command").set_text_content(Some(""));
    let issued = runtime::id("issued").unchecked_into::<HtmlElement>();
    if let Ok(Some(details)) = issued.query_selector("details") {
        details
            .unchecked_into::<HtmlDetailsElement>()
            .set_open(false);
    }
    issued.set_hidden(true);
}

#[wasm_bindgen(js_name = bindLayer)]
pub fn bind_layer(dialog: Element, dismiss: Function) {
    let outside = Rc::new(Cell::new(false));
    let dismiss_cancel = dismiss.clone();
    set_oncancel(&dialog, move |e| {
        e.prevent_default();
        let _ = dismiss_cancel.call0(&JsValue::UNDEFINED);
    });
    let dialog_down = dialog.clone();
    let outside_down = outside.clone();
    set_onpointerdown(&dialog, move |e| {
        let same = e
            .target()
            .map(|t| js_sys::Object::is(t.as_ref(), dialog_down.as_ref()))
            .unwrap_or(false);
        outside_down.set(same);
    });
    let dialog_click = dialog.clone();
    let outside_click = outside;
    set_onclick(&dialog, move |e| {
        let same = e
            .target()
            .map(|t| js_sys::Object::is(t.as_ref(), dialog_click.as_ref()))
            .unwrap_or(false);
        if outside_click.get() && same {
            let _ = dismiss.call0(&JsValue::UNDEFINED);
        }
    });
}

#[wasm_bindgen(js_name = placeAlert)]
pub fn place_alert() {
    let inbox = runtime::id("notifications");
    let management = runtime::id("management");
    let create_dialog = runtime::id("create-dialog");
    let target_id = if dialog_is_open(&inbox) {
        "inbox-grip"
    } else if dialog_is_open(&management) {
        "manage-grip"
    } else if dialog_is_open(&create_dialog) {
        "create-grip"
    } else {
        "control-note"
    };
    let target = runtime::id(target_id);
    let alert = runtime::id("alert");
    let _ = target.after_with_node_1(alert.as_ref());
}

#[wasm_bindgen(js_name = initCreateMotion)]
pub fn init_create_motion() -> JsValue {
    let create = runtime::id("create");
    let grip = runtime::id("create-grip");
    let create_dialog = runtime::id("create-dialog");
    let shade = create_dialog
        .query_selector(".layer-shade")
        .ok()
        .flatten()
        .map(JsValue::from)
        .unwrap_or(JsValue::NULL);
    let blocked =
        Closure::wrap(Box::new(|| runtime::read("creating")) as Box<dyn FnMut() -> JsValue>)
            .into_js_value();
    let origin =
        Closure::wrap(Box::new(|| runtime::id("add-room").into()) as Box<dyn FnMut() -> JsValue>)
            .into_js_value();
    let opts = runtime::obj(&[
        ("scroll", create.clone().into()),
        ("shade", shade),
        ("blocked", blocked),
        ("origin", origin),
        ("mark", runtime::id("create-mark").into()),
        ("entryTitle", runtime::id("create-title").into()),
    ]);
    runtime::invoke(
        "sheetMotion",
        &[
            create.into(),
            grip.into(),
            runtime::read("dismissCreate"),
            opts,
        ],
    )
}

#[wasm_bindgen(js_name = initInboxMotion)]
pub fn init_inbox_motion() -> JsValue {
    let card = runtime::id("inbox-card");
    let grip = runtime::id("inbox-grip");
    let inbox = runtime::id("notifications");
    let mark = runtime::id("inbox-title")
        .query_selector(".icon")
        .ok()
        .flatten()
        .map(JsValue::from)
        .unwrap_or(JsValue::NULL);
    let origin =
        Closure::wrap(Box::new(|| runtime::read("inboxTrigger")) as Box<dyn FnMut() -> JsValue>)
            .into_js_value();
    let opts = runtime::obj(&[
        ("scroll", runtime::id("inbox-scroll").into()),
        ("shade", runtime::id("inbox-shade").into()),
        ("anchor", inbox.into()),
        ("origin", origin),
        ("mark", mark),
        ("entryTitle", runtime::id("inbox-title-label").into()),
    ]);
    runtime::invoke(
        "sheetMotion",
        &[card.into(), grip.into(), runtime::read("closeInbox"), opts],
    )
}

#[wasm_bindgen(js_name = initManageMotion)]
pub fn init_manage_motion() -> JsValue {
    let card = runtime::id("manage-card");
    let grip = runtime::id("manage-grip");
    let management = runtime::id("management");
    let shade = management
        .query_selector(".layer-shade")
        .ok()
        .flatten()
        .map(JsValue::from)
        .unwrap_or(JsValue::NULL);
    let origin = Closure::wrap(
        Box::new(|| runtime::id("sidebar-manage").into()) as Box<dyn FnMut() -> JsValue>
    )
    .into_js_value();
    let can_back = Closure::wrap(Box::new(|| {
        let route = current_settings_route();
        let people = runtime::read("people");
        !route.is_empty()
            && route != "settings"
            && !settings_back_settling()
            && !is_truthy(&dom::get(&people, "settling"))
    }) as Box<dyn FnMut() -> bool>)
    .into_js_value();
    let preview = Closure::wrap(Box::new(|distance: f64| {
        let people = runtime::read("people");
        if is_truthy(&dom::call(&people, "canBack", &[])) {
            dom::call(&people, "preview", &[distance.into()]);
        } else {
            settings_back_reveal(distance);
        }
    }) as Box<dyn FnMut(f64)>)
    .into_js_value();
    let settle = Closure::wrap(Box::new(|accepted: bool| {
        let people = runtime::read("people");
        if is_truthy(&dom::call(&people, "canBack", &[])) {
            dom::call(&people, "settle", &[accepted.into()]);
        } else {
            settings_back_settle(accepted);
        }
    }) as Box<dyn FnMut(bool)>)
    .into_js_value();
    let back = runtime::obj(&[("preview", preview), ("settle", settle)]);
    let opts = runtime::obj(&[
        ("scroll", card.clone().into()),
        ("shade", shade),
        ("origin", origin),
        ("mark", runtime::id("settings-mark").into()),
        ("entryTitle", runtime::id("settings-title-label").into()),
        ("canBack", can_back),
        ("back", back),
    ]);
    let close_fn = Closure::wrap(Box::new(close_management) as Box<dyn FnMut()>).into_js_value();
    runtime::invoke("sheetMotion", &[card.into(), grip.into(), close_fn, opts])
}

#[wasm_bindgen(js_name = initSearchLaunch)]
pub fn init_search_launch() -> JsValue {
    let surface = dom::get(&js_sys::global(), "RondclaveSurface");
    let tools = runtime::id("sidebar-tools");
    let tray = runtime::id("sidebar-search");
    let toggle = runtime::id("sidebar-search-toggle");
    let group = Array::of2(&runtime::id("sidebar-manage"), &runtime::id("add-room"));
    optional_call(
        &surface,
        "search",
        &[tools.into(), tray.into(), toggle.into(), group.into()],
    )
}

#[wasm_bindgen(js_name = surfacePress)]
pub fn surface_press(button: Element) -> JsValue {
    let rect = button.get_bounding_client_rect();
    let surface = dom::get(&js_sys::global(), "RondclaveSurface");
    let icon = button
        .query_selector(".icon")
        .ok()
        .flatten()
        .map(JsValue::from)
        .unwrap_or(JsValue::NULL);
    let ink = optional_call(&surface, "ink", &[icon]);
    let focus_root = runtime::read("focusRoot");
    let keyboard = dom::get(&dom::get(&focus_root, "dataset"), "focusInput")
        .as_string()
        .as_deref()
        == Some("keyboard");
    runtime::obj(&[
        ("box", rect.into()),
        ("ink", ink),
        ("keyboard", keyboard.into()),
    ])
}

#[wasm_bindgen(js_name = toolbarPress)]
pub fn toolbar_press(button: Element) -> JsValue {
    let source = surface_press(button.clone());
    let search_launch = runtime::read("searchLaunch");
    if !is_truthy(&dom::get(&source, "keyboard")) {
        let surface = dom::get(&js_sys::global(), "RondclaveSurface");
        let footprint = optional_call(&search_launch, "footprint", &[]);
        let lift = optional_call(&surface, "toolbarLift", &[button.clone().into(), footprint]);
        dom::set(&source, "lift", &lift);
    }
    optional_call(&search_launch, "finish", &[]);
    let filter = runtime::id("filter").unchecked_into::<HtmlInputElement>();
    if filter.value().trim().is_empty() {
        set_sidebar_search(false, Some(false), Some(false));
    }
    focus_no_scroll(&button);
    source
}

fn apply_sidebar_search(open: bool) {
    let sidebar = runtime::id("sidebar");
    let tray = runtime::id("sidebar-search");
    let _ = sidebar.toggle_attribute_with_force("data-searching", open);
    if !open {
        if let Some(active) = dom::document().active_element() {
            if tray.contains(Some(active.as_ref())) {
                if let Some(html) = active.dyn_ref::<HtmlElement>() {
                    let _ = html.blur();
                }
            }
        }
    }
    dom::call(
        &runtime::read("sidebarView"),
        "setSearchOpen",
        &[open.into()],
    );
}

#[wasm_bindgen(js_name = setSidebarSearch)]
pub fn set_sidebar_search(open: bool, return_focus: Option<bool>, animate: Option<bool>) {
    let return_focus = return_focus.unwrap_or(false);
    let animate = animate.unwrap_or(!open);
    let sidebar = runtime::id("sidebar");
    let filter = runtime::id("filter").unchecked_into::<HtmlInputElement>();
    let changed = open != sidebar.has_attribute("data-searching");
    if !changed {
        if open {
            focus_no_scroll(filter.as_ref());
        }
        return;
    }

    let search_launch = runtime::read("searchLaunch");
    if animate && is_truthy(&search_launch) {
        PENDING_SEARCH_APPLY.with(|cell| *cell.borrow_mut() = Some(open));
        let cb = SEARCH_APPLY_CB.with(|cell| {
            let mut slot = cell.borrow_mut();
            let closure = slot.get_or_insert_with(|| {
                Closure::wrap(Box::new(|| {
                    if let Some(target_open) = PENDING_SEARCH_APPLY.with(|c| c.borrow_mut().take())
                    {
                        apply_sidebar_search(target_open);
                    }
                }) as Box<dyn FnMut()>)
            });
            closure.as_ref().clone()
        });
        dom::call(&search_launch, "move", &[open.into(), cb]);
    } else {
        optional_call(&search_launch, "finish", &[]);
        apply_sidebar_search(open);
    }

    if open {
        // Keep focus in the original trusted tap so iOS can open the keyboard now.
        focus_no_scroll(filter.as_ref());
    } else {
        if return_focus {
            focus_no_scroll(&runtime::id("sidebar-search-toggle"));
        }
        filter.set_value("");
        let init = EventInit::new();
        init.set_bubbles(true);
        if let Ok(evt) = Event::new_with_event_init_dict("input", &init) {
            let _ = filter.dispatch_event(&evt);
        }
    }
}

#[wasm_bindgen(js_name = navigate)]
pub fn navigate(next: &str, _room: JsValue, _seq: JsValue, options: JsValue) {
    let keep_drawer = dom::get(&options, "keepDrawer").as_bool().unwrap_or(false);
    let drawer = runtime::id("room-drawer").unchecked_into::<HtmlDialogElement>();
    let stay_in_drawer = keep_drawer && (next == "room" || next == "welcome") && drawer.open();
    reset_room_title();
    dom::call(&runtime::read("roomManagement"), "close", &[JsValue::FALSE]);
    let from_drawer =
        !stay_in_drawer && is_truthy(&dom::call(&runtime::read("roomDrawer"), "reset", &[]));
    bump_page_version();
    dom::call(&runtime::read("postDeletion"), "reset", &[]);

    let prev_active = runtime::read("active");
    runtime::invoke("closeEmojiDialog", std::slice::from_ref(&prev_active));
    runtime::invoke("dismissSwipe", &[]);
    runtime::invoke("stopReplyGesture", &[]);
    runtime::invoke("clearReplyAlignment", &[]);
    let media = dom::get(&js_sys::global(), "RondclaveMedia");
    optional_call(&media, "close", &[]);
    runtime::invoke("closeAttachmentMenu", &[]);
    runtime::invoke("closeMentions", &[]);
    runtime::invoke("flushTypingIdle", &[]);
    runtime::invoke("clearRoomPresence", std::slice::from_ref(&prev_active));
    runtime::invoke("releasePreviews", std::slice::from_ref(&prev_active));
    dom::call(&runtime::read("feedView"), "clear", &[]);

    if is_truthy(&prev_active) && !is_truthy(&dom::get(&prev_active, "archive")) {
        let draft = dom::get(&prev_active, "draft");
        if is_truthy(&draft)
            && !is_truthy(&dom::get(&draft, "body"))
            && !is_truthy(&dom::get(&draft, "reply"))
            && !is_truthy(&dom::get(&draft, "quote"))
            && dom::get(&dom::get(&draft, "files"), "length")
                .as_f64()
                .unwrap_or(0.0)
                == 0.0
            && !is_truthy(&dom::get(&draft, "attempt"))
        {
            let drafts = runtime::read("drafts");
            let room_id = dom::get(&prev_active, "id");
            if let Some(map) = drafts.dyn_ref::<Map>() {
                map.delete(&room_id);
            } else {
                dom::call(&drafts, "delete", &[room_id]);
            }
        }
    }

    runtime::write("active", &JsValue::NULL);
    runtime::id("archive-return")
        .unchecked_into::<HtmlElement>()
        .set_hidden(true);
    runtime::id("open-drawer")
        .unchecked_into::<HtmlElement>()
        .set_hidden(false);
    runtime::id("peek-mobile")
        .unchecked_into::<HtmlElement>()
        .set_hidden(false);
    let speaker_history = runtime::id("speaker-history").unchecked_into::<HtmlDetailsElement>();
    speaker_history.set_open(false);
    speaker_history.set_hidden(true);

    room_info_reset();
    dom::call(&runtime::read("roomInfoView"), "clearRoom", &[]);
    dom::call(&runtime::read("chatShell"), "setPinnedCount", &[0.into()]);
    let _ = runtime::id("split").set_attribute("data-page", next);
    dom::call(
        &runtime::read("chatShell"),
        "show",
        &[JsValue::from_str(next)],
    );
    dom::call(
        &runtime::read("sidebarView"),
        "setActivePage",
        &[JsValue::from_str(next)],
    );
    if !stay_in_drawer
        && media_matches("phone")
        && next != "welcome"
        && !runtime::id("create")
            .unchecked_into::<HtmlElement>()
            .hidden()
    {
        runtime::invoke("editRoom", &[JsValue::FALSE]);
    }
    runtime::invoke("drawRooms", &[]);
    if next != "room" && is_truthy(&runtime::read("deltaEnabled")) {
        runtime::invoke("scheduleDeltaScope", &[]);
    }
    if next == "search" {
        focus(&runtime::id("query"));
    } else if from_drawer && next != "room" {
        if let Ok(Some(h1)) = runtime::id(next).query_selector("h1") {
            focus_no_scroll(&h1);
        }
    }
}

fn on_control_click(event: Event) {
    let control_btn = runtime::id("control");
    let task = Closure::once_into_js(move || {
        wasm_bindgen_futures::future_to_promise(async move {
            if is_truthy(&runtime::read("controlBusy"))
                || !is_truthy(&runtime::invoke("isOwner", &[]))
            {
                return Ok(JsValue::UNDEFINED);
            }
            let control_known = is_truthy(&runtime::read("controlKnown"));
            let control = runtime::read("control");
            let desired = !control_known || !is_truthy(&dom::get(&control, "manual"));
            let is_touch = dom::get(event.as_ref(), "pointerType")
                .as_string()
                .as_deref()
                == Some("touch")
                || dom::get(
                    &dom::get(event.as_ref(), "sourceCapabilities"),
                    "firesTouchEvents",
                )
                .as_bool()
                .unwrap_or(false);
            if is_touch {
                let ts = event.time_stamp();
                let last = LAST_TOUCH_STOP.with(|c| c.get());
                if !desired && ts - last < 550.0 {
                    return Ok(JsValue::UNDEFINED);
                }
                if desired {
                    LAST_TOUCH_STOP.with(|c| c.set(ts));
                }
            }
            runtime::write("controlBusy", &JsValue::TRUE);
            let next_ver = runtime::read("controlVersion").as_f64().unwrap_or(0.0) + 1.0;
            runtime::write("controlVersion", &JsValue::from_f64(next_ver));
            runtime::invoke("clearNotice", &[]);
            runtime::write("requestedPause", &JsValue::from_bool(desired));
            let status = runtime::id("status");
            status.set_text_content(Some(&dom::t("common.checking")));
            status.set_class_name("unknown");
            runtime::invoke("controlNote", &["".into()]);

            let epoch = dom::get(&control, "epoch");
            let payload = runtime::obj(&[("paused", desired.into()), ("epoch", epoch)]);
            match runtime::request("api", &["admin_control".into(), payload]).await {
                Ok(state) if dom::get(&state, "manual").as_bool() == Some(desired) => {
                    runtime::invoke("showControl", &[state]);
                }
                _ => {
                    runtime::invoke("unknownControl", &[]);
                }
            }
            runtime::write("controlBusy", &JsValue::FALSE);
            if !is_truthy(&runtime::read("controlKnown")) {
                let _ = runtime::request("checkControl", &[]).await;
            }
            Ok(JsValue::UNDEFINED)
        })
    });
    runtime::invoke("run", &[task, control_btn.into()]);
}

fn on_global_keydown(event: Event) {
    let Ok(e) = event.dyn_into::<KeyboardEvent>() else {
        return;
    };
    if !is_truthy(&runtime::read("me"))
        || e.is_composing()
        || is_truthy(&runtime::read("composing"))
        || e.default_prevented()
    {
        return;
    }
    let sidebar = runtime::id("sidebar");
    let raw_key = e.key();
    if raw_key == "Escape"
        && sidebar.has_attribute("data-searching")
        && !has_open_non_drawer_dialog()
    {
        e.prevent_default();
        set_sidebar_search(false, Some(true), Some(false));
        return;
    }
    let key = raw_key.to_lowercase();
    let mod_key = e.meta_key() || e.ctrl_key();
    if mod_key
        && ((key == "j" && !e.shift_key() && !e.alt_key())
            || (key == "k" && e.shift_key() && !e.alt_key()))
        && !has_open_non_drawer_dialog()
    {
        e.prevent_default();
        runtime::invoke("openQuickSwitcher", &[]);
        return;
    }
    if !room_info_visible()
        && mod_key
        && !e.shift_key()
        && !e.alt_key()
        && key == "k"
        && !has_open_non_drawer_dialog()
    {
        e.prevent_default();
        let drawer = runtime::id("room-drawer").unchecked_into::<HtmlDialogElement>();
        if media_matches("phone") && !drawer.open() {
            runtime::id("open-drawer")
                .unchecked_into::<HtmlElement>()
                .click();
        }
        if !media_matches("phone") || drawer.open() {
            set_sidebar_search(true, Some(false), Some(false));
        }
        return;
    }
    if has_open_dialog() {
        return;
    }
    if raw_key == "Escape" {
        let attach_menu = runtime::read("attachmentMenu");
        if !is_truthy(&dom::get(&attach_menu, "hidden")) {
            e.prevent_default();
            runtime::invoke("closeAttachmentMenu", &[JsValue::TRUE]);
            return;
        }
        let candidates_len = dom::get(&runtime::read("candidates"), "length")
            .as_f64()
            .unwrap_or(0.0);
        let active = runtime::read("active");
        if candidates_len > 0.0 {
            runtime::invoke("closeMentions", &[]);
        } else if is_truthy(&runtime::read("swipe")) {
            runtime::invoke("dismissSwipe", &[]);
        } else if is_truthy(&dom::get(&active, "editingSeq")) {
            runtime::invoke("closeMessageEditor", &[JsValue::TRUE]);
        } else if dom::document()
            .query_selector(".action-menu")
            .ok()
            .flatten()
            .is_some()
        {
            runtime::invoke("closeActions", &[JsValue::TRUE]);
        } else if is_truthy(&runtime::read("roomEdit")) {
            runtime::invoke("closeRoomEditor", &[JsValue::TRUE]);
        } else if room_info_visible() {
            room_info_settle(false);
        } else if is_truthy(&dom::get(&active, "archive")) {
            e.prevent_default();
            runtime::invoke("backToArchive", &[active]);
        } else if !runtime::id("create")
            .unchecked_into::<HtmlElement>()
            .hidden()
        {
            runtime::invoke("dismissCreate", &[]);
        } else if let Some(focused) = dom::document().active_element() {
            if focused.matches("input,textarea").unwrap_or(false) {
                if let Some(html) = focused.dyn_ref::<HtmlElement>() {
                    let _ = html.blur();
                }
            }
        }
    }
}

#[wasm_bindgen(js_name = initNav)]
pub fn init_nav() {
    if NAV_INSTALLED.with(|c| c.replace(true)) {
        return;
    }

    set_onclick(&runtime::id("control"), on_control_click);

    let management = runtime::id("management");
    let create_dialog = runtime::id("create-dialog");
    let inbox = runtime::id("notifications");

    let close_manage_fn =
        Closure::wrap(Box::new(close_management) as Box<dyn FnMut()>).into_js_value();
    bind_layer(management.clone(), close_manage_fn.unchecked_into());
    set_oncancel(&management, |e| {
        e.prevent_default();
        let route = current_settings_route();
        if !route.is_empty() && route != "settings" {
            go_back_settings();
        } else {
            close_management();
        }
    });

    if let Ok(dismiss_create) = runtime::read("dismissCreate").dyn_into::<Function>() {
        bind_layer(create_dialog, dismiss_create);
    }
    if let Ok(close_inbox) = runtime::read("closeInbox").dyn_into::<Function>() {
        bind_layer(inbox, close_inbox);
    }

    room_info::install_room_title_listeners();

    set_onclick(&runtime::id("home"), |_| {
        let page = js_string_or_empty(&dom::call(&runtime::read("chatShell"), "page", &[]));
        if page == "welcome" {
            dom::call(&runtime::read("roomDrawer"), "close", &[]);
            return;
        }
        navigate(
            "welcome",
            JsValue::UNDEFINED,
            JsValue::UNDEFINED,
            JsValue::UNDEFINED,
        );
    });

    let open_inbox = runtime::read("openInbox");
    dom::set(runtime::id("bell").as_ref(), "onclick", &open_inbox);
    dom::set(
        runtime::id("review-invites").as_ref(),
        "onclick",
        &open_inbox,
    );

    if let Ok(buttons) = dom::document().query_selector_all("#sidebar [data-open]") {
        for i in 0..buttons.length() {
            let Some(node) = buttons.item(i) else {
                continue;
            };
            let Ok(btn) = node.dyn_into::<Element>() else {
                continue;
            };
            let btn_clone = btn.clone();
            set_onclick(&btn, move |_| {
                let target = dom::get(&dom::get(btn_clone.as_ref(), "dataset"), "open")
                    .as_string()
                    .unwrap_or_default();
                let source = toolbar_press(btn_clone.clone());
                show_management(&target, source, Some(true));
            });
        }
    }

    set_onclick(&runtime::id("drawer-fold"), |_| {
        dom::call(&runtime::read("roomDrawer"), "close", &[]);
    });

    let sidebar_tools = runtime::id("sidebar-tools");
    let sidebar_filter = runtime::id("filter").unchecked_into::<HtmlInputElement>();
    let filter_for_mousedown = sidebar_filter.clone();
    dom::listen(sidebar_tools.as_ref(), "mousedown", move |e| {
        let Ok(me) = e.dyn_into::<MouseEvent>() else {
            return;
        };
        if me.button() != 0 {
            return;
        }
        let is_filter_focused = dom::document()
            .active_element()
            .map(|el| js_sys::Object::is(el.as_ref(), filter_for_mousedown.as_ref()))
            .unwrap_or(false);
        if !is_filter_focused {
            return;
        }
        let hit_button = me
            .target()
            .and_then(|t| t.dyn_into::<Element>().ok())
            .and_then(|el| el.closest("button").ok().flatten())
            .is_some();
        if hit_button {
            me.prevent_default();
        }
    });

    let filter_for_blur = sidebar_filter.clone();
    dom::listen(sidebar_filter.as_ref(), "blur", move |_| {
        if filter_for_blur.value().trim().is_empty() {
            set_sidebar_search(false, Some(false), Some(true));
        }
    });

    listen_capture(sidebar_tools.as_ref(), "keydown", |e| {
        if let Ok(ke) = e.dyn_into::<KeyboardEvent>() {
            if ke.key() == "Tab" {
                optional_call(&runtime::read("searchLaunch"), "finish", &[]);
            }
        }
    });

    set_onclick(&runtime::id("sidebar-search-toggle"), |_| {
        let open = !runtime::id("sidebar").has_attribute("data-searching");
        let focus_root = runtime::read("focusRoot");
        let animate = dom::get(&dom::get(&focus_root, "dataset"), "focusInput")
            .as_string()
            .as_deref()
            != Some("keyboard");
        set_sidebar_search(open, Some(!open), Some(animate));
    });

    dom::listen(runtime::id("filter-form").as_ref(), "submit", |e| {
        e.prevent_default();
    });

    let doc = dom::document();
    dom::listen(doc.as_ref(), "keydown", on_global_keydown);
}
