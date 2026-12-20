mod cache;
mod identity;
mod labels;

use std::cell::{Cell, RefCell};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

use crate::dom;
use crate::runtime;

const LIVE_PROTOCOLS: &[&str] = &["3-ws", "3-sse", "hints-ws", "hints-sse"];
const FOCUS_KEYS: &[&str] = &[
    "Tab",
    "Escape",
    "Enter",
    " ",
    "ArrowLeft",
    "ArrowRight",
    "ArrowUp",
    "ArrowDown",
    "Home",
    "End",
    "PageUp",
    "PageDown",
    "ContextMenu",
    "F10",
];
const EDITING_SELECTOR: &str = "input, textarea, select, [contenteditable]";

thread_local! {
    static PLURAL_CACHE: RefCell<(Option<String>, Option<JsValue>)> =
        const { RefCell::new((None, None)) };
    static FOCUS_INIT: Cell<bool> = const { Cell::new(false) };
    static SHELL_LISTENERS: RefCell<Vec<JsValue>> = const { RefCell::new(Vec::new()) };
}

fn call_ui_checked(name: &str, args: &[JsValue]) -> Result<JsValue, JsValue> {
    let ui = dom::ui();
    let func_val = dom::get(&ui, name);
    let func = func_val
        .dyn_ref::<js_sys::Function>()
        .ok_or_else(|| js_sys::TypeError::new(&format!("RondclaveUi.{name} is not a function")))?;
    let arr = js_sys::Array::new_with_length(args.len() as u32);
    for (idx, arg) in args.iter().enumerate() {
        arr.set(idx as u32, arg.clone());
    }
    js_sys::Reflect::apply(func, &ui, &arr)
}

fn call_member(obj_name: &str, method: &str, args: &[JsValue]) -> JsValue {
    let target = runtime::read(obj_name);
    let func_val = dom::get(&target, method);
    let Some(func) = func_val.dyn_ref::<js_sys::Function>() else {
        wasm_bindgen::throw_val(
            js_sys::TypeError::new(&format!("{obj_name}.{method} is not a function")).into(),
        );
    };
    let arr = js_sys::Array::new_with_length(args.len() as u32);
    for (idx, arg) in args.iter().enumerate() {
        arr.set(idx as u32, arg.clone());
    }
    match js_sys::Reflect::apply(func, &target, &arr) {
        Ok(val) => val,
        Err(err) => wasm_bindgen::throw_val(err),
    }
}

pub(crate) fn to_js_string(value: &JsValue) -> Result<js_sys::JsString, JsValue> {
    if let Some(s) = value.dyn_ref::<js_sys::JsString>() {
        return Ok(s.clone());
    }
    if value.is_undefined() {
        return Ok(js_sys::JsString::from("undefined"));
    }
    if value.is_null() {
        return Ok(js_sys::JsString::from("null"));
    }
    if let Some(b) = value.as_bool() {
        return Ok(js_sys::JsString::from(if b { "true" } else { "false" }));
    }
    if let Some(n) = value.as_f64() {
        return js_sys::Number::from(n).to_string_with_radix(10);
    }
    let string_fn = js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str("String"))?
        .dyn_into::<js_sys::Function>()
        .map_err(|_| js_sys::TypeError::new("String is not a function"))?;
    let coerced = string_fn.call1(&JsValue::UNDEFINED, value)?;
    coerced
        .dyn_into::<js_sys::JsString>()
        .map_err(|_| js_sys::TypeError::new("String() did not return a string").into())
}

pub(crate) fn js_string(value: &JsValue) -> Result<String, JsValue> {
    if let Some(s) = value.as_string() {
        return Ok(s);
    }
    Ok(String::from(to_js_string(value)?))
}

fn run_once_thunk(f: impl FnOnce() -> JsValue + 'static) -> JsValue {
    let cb = Closure::once_into_js(f);
    runtime::invoke("run", &[cb])
}

fn is_valid_version(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut i = 0;
    for part in 0..3 {
        let start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == start {
            return false;
        }
        if part < 2 {
            if i >= bytes.len() || bytes[i] != b'.' {
                return false;
            }
            i += 1;
        }
    }
    let rest = &bytes[i..];
    if rest.len() > 38 {
        return false;
    }
    rest.iter()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b'-'))
}

#[wasm_bindgen(js_name = "shellById")]
pub fn shell_by_id(id: JsValue) -> Result<Option<web_sys::Element>, JsValue> {
    if id.is_null() || id.is_undefined() {
        return Ok(None);
    }
    let key = js_string(&id)?;
    Ok(dom::document().get_element_by_id(&key))
}

#[wasm_bindgen(js_name = "shellAll")]
pub fn shell_all(selector: JsValue) -> Result<web_sys::NodeList, JsValue> {
    let sel = js_string(&selector)?;
    dom::document().query_selector_all(&sel)
}

#[wasm_bindgen]
pub struct LocalDate {
    options: JsValue,
    language: Option<String>,
    format: Option<JsValue>,
}

#[wasm_bindgen]
impl LocalDate {
    #[wasm_bindgen(js_name = "format")]
    pub fn format(&mut self, value: JsValue) -> Result<JsValue, JsValue> {
        let lang = crate::i18n::locale_js();
        if self.language.as_deref() != Some(lang.as_str()) {
            self.language = Some(lang);
            self.format = Some(crate::i18n::date_time(self.options.clone()));
        }
        let fmt = self.format.as_ref().expect("format initialized");
        let func = dom::get(fmt, "format")
            .dyn_into::<js_sys::Function>()
            .map_err(|_| js_sys::TypeError::new("format is not a function"))?;
        func.call1(fmt, &value)
    }
}

#[wasm_bindgen(js_name = "localDate")]
pub fn local_date(options: JsValue) -> LocalDate {
    LocalDate {
        options,
        language: None,
        format: None,
    }
}

#[wasm_bindgen(js_name = "pluralRule")]
pub fn plural_rule(count: JsValue) -> Result<JsValue, JsValue> {
    let lang = crate::i18n::locale_js();
    let rules = PLURAL_CACHE.with(|cache| -> Result<JsValue, JsValue> {
        let mut guard = cache.borrow_mut();
        if guard.0.as_deref() != Some(lang.as_str()) {
            let intl = js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str("Intl"))?;
            let ctor = js_sys::Reflect::get(&intl, &JsValue::from_str("PluralRules"))?
                .dyn_into::<js_sys::Function>()?;
            let instance =
                js_sys::Reflect::construct(&ctor, &js_sys::Array::of1(&lang.clone().into()))?;
            *guard = (Some(lang), Some(instance.clone()));
            Ok(instance)
        } else {
            Ok(guard.1.clone().expect("plural rules initialized"))
        }
    })?;
    let select = dom::get(&rules, "select")
        .dyn_into::<js_sys::Function>()
        .map_err(|_| js_sys::TypeError::new("PluralRules.select is not a function"))?;
    select.call1(&rules, &count)
}

#[wasm_bindgen(js_name = "initShellFocusTracking")]
pub fn init_shell_focus_tracking() {
    let already = FOCUS_INIT.with(|flag| {
        if flag.get() {
            true
        } else {
            flag.set(true);
            false
        }
    });
    if already {
        return;
    }
    let doc = dom::document();
    let Some(root) = doc.document_element() else {
        return;
    };

    let capture_passive = web_sys::AddEventListenerOptions::new();
    capture_passive.set_capture(true);
    capture_passive.set_passive(true);

    let capture_only = web_sys::AddEventListenerOptions::new();
    capture_only.set_capture(true);

    let root_pointer = root.clone();
    let pointerdown = Closure::wrap(Box::new(move |e: web_sys::Event| {
        if !e.is_trusted() {
            return;
        }
        let pointer_type = e
            .dyn_ref::<web_sys::PointerEvent>()
            .map(|pe| pe.pointer_type())
            .or_else(|| dom::get(e.as_ref(), "pointerType").as_string())
            .unwrap_or_default();
        if !pointer_type.is_empty() {
            let mode = if pointer_type == "mouse" {
                "mouse"
            } else {
                "touch"
            };
            let _ = root_pointer.set_attribute("data-focus-input", mode);
        }
    }) as Box<dyn FnMut(web_sys::Event)>);

    let root_touch = root.clone();
    let touchstart = Closure::wrap(Box::new(move |e: web_sys::Event| {
        if e.is_trusted() {
            let _ = root_touch.set_attribute("data-focus-input", "touch");
        }
    }) as Box<dyn FnMut(web_sys::Event)>);

    let root_key = root;
    let keydown = Closure::wrap(Box::new(move |e: web_sys::Event| {
        if !e.is_trusted() {
            return;
        }
        let Ok(ke) = e.dyn_into::<web_sys::KeyboardEvent>() else {
            return;
        };
        if ke.is_composing() || ke.alt_key() || ke.ctrl_key() || ke.meta_key() {
            return;
        }
        let key = ke.key();
        if !FOCUS_KEYS.contains(&key.as_str()) {
            return;
        }
        let editing = ke
            .target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
            .and_then(|el| el.closest(EDITING_SELECTOR).ok().flatten())
            .is_some();
        if key == "Tab" || !editing {
            let _ = root_key.set_attribute("data-focus-input", "keyboard");
        }
    }) as Box<dyn FnMut(web_sys::Event)>);

    let _ = doc.add_event_listener_with_callback_and_add_event_listener_options(
        "pointerdown",
        pointerdown.as_ref().unchecked_ref(),
        &capture_passive,
    );
    let _ = doc.add_event_listener_with_callback_and_add_event_listener_options(
        "touchstart",
        touchstart.as_ref().unchecked_ref(),
        &capture_passive,
    );
    let _ = doc.add_event_listener_with_callback_and_add_event_listener_options(
        "keydown",
        keydown.as_ref().unchecked_ref(),
        &capture_only,
    );

    SHELL_LISTENERS.with(|list| {
        let mut guard = list.borrow_mut();
        guard.push(pointerdown.into_js_value());
        guard.push(touchstart.into_js_value());
        guard.push(keydown.into_js_value());
    });
}

#[wasm_bindgen(js_name = "liveProtocol")]
pub fn live_protocol(res: JsValue) -> Result<JsValue, JsValue> {
    let headers = js_sys::Reflect::get(&res, &JsValue::from_str("headers"))?;
    let get_fn = js_sys::Reflect::get(&headers, &JsValue::from_str("get"))?
        .dyn_into::<js_sys::Function>()
        .map_err(|_| js_sys::TypeError::new("headers.get is not a function"))?;
    let declared = get_fn.call1(&headers, &JsValue::from_str("X-Rondclave-Live"))?;
    if let Some(s) = declared.as_string() {
        if LIVE_PROTOCOLS.contains(&s.as_str()) {
            return Ok(JsValue::from_str(&s));
        }
    }
    Ok(JsValue::NULL)
}

#[wasm_bindgen(js_name = "hintFor")]
pub fn hint_for(protocol: JsValue) -> Result<JsValue, JsValue> {
    if protocol.is_null() || protocol.is_undefined() {
        return Ok(JsValue::UNDEFINED);
    }
    let ends_with = |suffix: &str| -> Result<bool, JsValue> {
        if let Some(s) = protocol.as_string() {
            Ok(s.ends_with(suffix))
        } else {
            let func = js_sys::Reflect::get(&protocol, &JsValue::from_str("endsWith"))?
                .dyn_into::<js_sys::Function>()
                .map_err(|_| js_sys::TypeError::new("protocol.endsWith is not a function"))?;
            Ok(func
                .call1(&protocol, &JsValue::from_str(suffix))?
                .is_truthy())
        }
    };
    if ends_with("-sse")? {
        Ok(JsValue::from_str("sse"))
    } else if ends_with("-ws")? {
        Ok(JsValue::from_str("ws"))
    } else {
        Ok(JsValue::UNDEFINED)
    }
}

#[wasm_bindgen(js_name = "canStream")]
pub fn can_stream(init: JsValue) -> bool {
    if init.is_null() || init.is_undefined() {
        return false;
    }
    matches!(
        dom::get(&init, "live_protocol").as_string().as_deref(),
        Some("3-sse") | Some("3-ws")
    )
}

#[wasm_bindgen(js_name = "releaseFrom")]
pub fn release_from(mut value: JsValue) -> JsValue {
    if let Some(s) = value.as_string() {
        match js_sys::JSON::parse(&s) {
            Ok(parsed) => value = parsed,
            Err(_) => return JsValue::NULL,
        }
    }
    if value.is_null() || value.is_undefined() {
        return JsValue::NULL;
    }
    let Some(version) = dom::get(&value, "version").as_string() else {
        return JsValue::NULL;
    };
    let build = dom::get(&value, "build");
    if is_valid_version(&version) && cache::is_hex_64(&build) {
        value
    } else {
        JsValue::NULL
    }
}

#[wasm_bindgen(js_name = "mountShellViews")]
pub fn mount_shell_views() -> Result<JsValue, JsValue> {
    crate::i18n::apply_locale_to_document();
    labels::init_observer();

    let gate = runtime::id("gate");
    let auth_view = call_ui_checked("mountAuth", &[gate.into()])?;

    let main_el = runtime::id("split")
        .query_selector("main")?
        .ok_or_else(|| js_sys::Error::new("missing #split main"))?;
    let chat_shell = call_ui_checked("mountChatShell", &[main_el.into()])?;

    let feed_callbacks = runtime::obj(&[
        ("populate", runtime::read("populatePost")),
        ("relabel", runtime::read("localizePost")),
    ]);
    let feed_view = call_ui_checked(
        "mountFeed",
        &[runtime::id("messages").into(), feed_callbacks],
    )?;

    let decide_cb = Closure::wrap(
        Box::new(|invite: JsValue, accept: JsValue, controls: JsValue| {
            run_once_thunk(move || runtime::invoke("decideRequest", &[invite, accept, controls]))
        }) as Box<dyn FnMut(JsValue, JsValue, JsValue) -> JsValue>,
    );
    let select_quick_cb =
        Closure::wrap(
            Box::new(|item: JsValue| runtime::invoke("selectQuickSwitcherItem", &[item]))
                as Box<dyn FnMut(JsValue) -> JsValue>,
        );
    let close_quick_cb =
        Closure::wrap(
            Box::new(|| runtime::invoke("closeQuickSwitcher", &[JsValue::TRUE]))
                as Box<dyn FnMut() -> JsValue>,
        );

    let layer_hosts = runtime::obj(&[
        ("notifications", runtime::id("notifications").into()),
        ("create", runtime::id("create-dialog").into()),
        ("avatar", runtime::id("avatar-menu").into()),
        ("quickSwitcher", runtime::id("quick-switcher").into()),
    ]);
    let layer_actions = runtime::obj(&[
        ("decide", decide_cb.into_js_value()),
        ("selectQuickItem", select_quick_cb.into_js_value()),
        ("closeQuickSwitcher", close_quick_cb.into_js_value()),
    ]);
    let layers_view = call_ui_checked("mountLayers", &[layer_hosts, layer_actions])?;

    let settings_pages = dom::get(&dom::ui(), "settingsPages");
    let open_settings_cb =
        Closure::wrap(
            Box::new(|next: JsValue| runtime::invoke("showManagement", &[next]))
                as Box<dyn FnMut(JsValue) -> JsValue>,
        );
    let close_settings_cb = Closure::wrap(
        Box::new(|| runtime::invoke("closeManagement", &[])) as Box<dyn FnMut() -> JsValue>
    );
    let back_settings_cb = Closure::wrap(
        Box::new(|| runtime::invoke("goBackSettings", &[])) as Box<dyn FnMut() -> JsValue>
    );
    let open_archive_cb =
        Closure::wrap(
            Box::new(|id: JsValue| call_member("roomManagement", "openArchive", &[id]))
                as Box<dyn FnMut(JsValue) -> JsValue>,
        );
    let archive_menu_cb = Closure::wrap(Box::new(|id: JsValue, trigger: JsValue| {
        call_member("roomManagement", "open", &[id, trigger, JsValue::TRUE])
    }) as Box<dyn FnMut(JsValue, JsValue) -> JsValue>);
    let restore_archive_cb = Closure::wrap(Box::new(|id: JsValue, trigger: JsValue| {
        let _ = call_member("roomManagement", "restoreArchive", &[id, trigger]);
    }) as Box<dyn FnMut(JsValue, JsValue)>);
    let reload_archive_cb = Closure::wrap(Box::new(|| {
        let _ = call_member("roomManagement", "loadArchived", &[]);
    }) as Box<dyn FnMut()>);

    let settings_actions = runtime::obj(&[
        ("open", open_settings_cb.into_js_value()),
        ("close", close_settings_cb.into_js_value()),
        ("back", back_settings_cb.into_js_value()),
        ("openArchive", open_archive_cb.into_js_value()),
        ("archiveMenu", archive_menu_cb.into_js_value()),
        ("restoreArchive", restore_archive_cb.into_js_value()),
        ("reloadArchive", reload_archive_cb.into_js_value()),
    ]);
    let settings_view = call_ui_checked(
        "mountSettings",
        &[runtime::id("management").into(), settings_actions],
    )?;

    let avatar_cb = Closure::wrap(
        Box::new(|id: JsValue| -> Result<web_sys::Element, JsValue> {
            identity::portrait(id, JsValue::UNDEFINED, JsValue::UNDEFINED)
        }) as Box<dyn FnMut(JsValue) -> Result<web_sys::Element, JsValue>>,
    );
    let edit_room_cb = Closure::wrap(Box::new(|trigger: JsValue, id: JsValue| {
        runtime::invoke("openRoomEditor", &[trigger, id])
    }) as Box<dyn FnMut(JsValue, JsValue) -> JsValue>);
    let reload_participants_cb =
        Closure::wrap(Box::new(|| runtime::invoke("loadRoomParticipants", &[]))
            as Box<dyn FnMut() -> JsValue>);
    let jump_pin_cb =
        Closure::wrap(
            Box::new(|seq: JsValue| runtime::invoke("jumpToPinnedMessage", &[seq]))
                as Box<dyn FnMut(JsValue) -> JsValue>,
        );
    let unpin_cb = Closure::wrap(Box::new(|seq: JsValue, trigger: JsValue| {
        let _ = run_once_thunk(move || {
            let active = runtime::read("active");
            let target = runtime::obj(&[("seq", seq)]);
            runtime::invoke("togglePin", &[active, target, JsValue::FALSE, trigger])
        });
    }) as Box<dyn FnMut(JsValue, JsValue)>);
    let load_more_pins_cb = Closure::wrap(Box::new(|| {
        let _ = run_once_thunk(|| runtime::invoke("loadRoomPins", &[JsValue::TRUE]));
    }) as Box<dyn FnMut()>);
    let reload_pins_cb = Closure::wrap(Box::new(|| {
        let _ = run_once_thunk(|| runtime::invoke("loadRoomPins", &[JsValue::FALSE]));
    }) as Box<dyn FnMut()>);

    let room_info_actions = runtime::obj(&[
        ("avatar", avatar_cb.into_js_value()),
        ("edit", edit_room_cb.into_js_value()),
        ("reload", reload_participants_cb.into_js_value()),
        ("jumpPin", jump_pin_cb.into_js_value()),
        ("unpin", unpin_cb.into_js_value()),
        ("loadMorePins", load_more_pins_cb.into_js_value()),
        ("reloadPins", reload_pins_cb.into_js_value()),
    ]);
    let room_info_view = call_ui_checked(
        "mountRoomInfo",
        &[runtime::id("room-info").into(), room_info_actions],
    )?;

    let open_room_cb = Closure::wrap(Box::new(|label: JsValue, id: JsValue| {
        call_member("roomDrawer", "openLabel", &[label, id])
    }) as Box<dyn FnMut(JsValue, JsValue) -> JsValue>);
    let open_menu_cb = Closure::wrap(Box::new(|button: JsValue, id: JsValue| {
        call_member("roomManagement", "open", &[id, button])
    }) as Box<dyn FnMut(JsValue, JsValue) -> JsValue>);
    let open_bookmarks_cb = Closure::wrap(Box::new(|| {
        let _ = runtime::invoke("openBookmarks", &[]);
    }) as Box<dyn FnMut()>);
    let open_mentions_cb = Closure::wrap(Box::new(|| {
        let _ = runtime::invoke("openMentions", &[]);
    }) as Box<dyn FnMut()>);

    let sidebar_actions = runtime::obj(&[
        ("openRoom", open_room_cb.into_js_value()),
        ("openMenu", open_menu_cb.into_js_value()),
        ("openBookmarks", open_bookmarks_cb.into_js_value()),
        ("openMentions", open_mentions_cb.into_js_value()),
    ]);
    let sidebar_view = call_ui_checked(
        "mountSidebar",
        &[
            runtime::id("sidebar").into(),
            runtime::id("room-drawer").into(),
            sidebar_actions,
        ],
    )?;

    Ok(runtime::obj(&[
        ("authView", auth_view),
        ("chatShell", chat_shell),
        ("feedView", feed_view),
        ("layersView", layers_view),
        ("settingsPages", settings_pages),
        ("settingsView", settings_view),
        ("roomInfoView", room_info_view),
        ("sidebarView", sidebar_view),
    ]))
}

#[wasm_bindgen(js_name = "isOwner")]
pub fn is_owner() -> bool {
    let me = runtime::read("me");
    if me.is_null() || me.is_undefined() {
        return false;
    }
    dom::get(&me, "role").as_string().as_deref() == Some("owner")
}

#[wasm_bindgen(js_name = "canWrite")]
pub fn can_write(room: JsValue) -> bool {
    if room.is_null() || room.is_undefined() {
        return false;
    }
    dom::get(&room, "can_write").as_bool() == Some(true) && !dom::get(&room, "archived").is_truthy()
}

#[wasm_bindgen(js_name = "scope")]
pub fn scope(room: JsValue) -> Result<String, JsValue> {
    if room.is_null() || room.is_undefined() {
        return Err(js_sys::TypeError::new("Cannot read properties of null (room)").into());
    }
    if dom::get(&room, "visibility").as_string().as_deref() == Some("private") {
        Ok(dom::t("room.private"))
    } else {
        Ok(dom::t("room.open"))
    }
}

#[wasm_bindgen(js_name = "el")]
pub fn el(tag: JsValue, cls: JsValue, text: JsValue) -> Result<web_sys::Element, JsValue> {
    let tag_str = js_string(&tag)?;
    let element = dom::document().create_element(&tag_str)?;
    if cls.is_truthy() {
        element.set_class_name(&js_string(&cls)?);
    }
    if !text.is_null() && !text.is_undefined() {
        element.set_text_content(Some(&js_string(&text)?));
    }
    Ok(element)
}
