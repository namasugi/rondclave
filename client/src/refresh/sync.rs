use super::live::visible;
use super::watch::{apply_sync_watch_inner, sync_watch};
use super::{
    call_method, call_method_async, collection_size, end_session_changed, ignore_result_promise,
    is_hex64, is_safe_integer, iter_values, js_error, js_number, json_stringify_opt, opt_get,
    read_rooms_list, strict_eq, truthy,
};
use crate::dom::{get, set};
use crate::runtime;
use std::cell::RefCell;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

thread_local! {
    static REFRESH_TAIL: RefCell<Option<js_sys::Promise>> = const { RefCell::new(None) };
}

fn current_refresh_tail() -> js_sys::Promise {
    REFRESH_TAIL.with(|cell| {
        if let Some(p) = cell.borrow().clone() {
            return p;
        }
        let js = runtime::read("refreshTail");
        if js.is_instance_of::<js_sys::Promise>() {
            js.unchecked_into::<js_sys::Promise>()
        } else {
            js_sys::Promise::resolve(&JsValue::UNDEFINED)
        }
    })
}

fn set_refresh_tail(tail: js_sys::Promise) {
    REFRESH_TAIL.with(|cell| {
        *cell.borrow_mut() = Some(tail.clone());
    });
    runtime::write("refreshTail", tail.as_ref());
}

fn bump_version(name: &str) -> f64 {
    let next = js_number(&runtime::read(name)).trunc();
    let val = if next.is_finite() { next + 1.0 } else { 1.0 };
    runtime::write(name, &JsValue::from_f64(val));
    val
}

fn is_valid_room_entry(room: &JsValue) -> bool {
    let vis = opt_get(room, "visibility");
    let vis_ok = matches!(vis.as_string().as_deref(), Some("private") | Some("open"));
    vis_ok && opt_get(room, "can_write").as_bool().is_some()
}

fn find_room_by_id(rooms: &js_sys::Array, target_id: &JsValue) -> Option<JsValue> {
    for i in 0..rooms.length() {
        let room = rooms.get(i);
        if strict_eq(&opt_get(&room, "id"), target_id) {
            return Some(room);
        }
    }
    None
}

fn room_list_has_id(list: &js_sys::Array, id: &JsValue) -> bool {
    for i in 0..list.length() {
        if strict_eq(&opt_get(&list.get(i), "id"), id) {
            return true;
        }
    }
    false
}

#[wasm_bindgen(js_name = refresh)]
pub fn refresh() -> js_sys::Promise {
    let session = runtime::read("sessionVersion");
    let prev = current_refresh_tail();
    let next = wasm_bindgen_futures::future_to_promise(async move {
        let _ = wasm_bindgen_futures::JsFuture::from(prev).await;
        if strict_eq(&session, &runtime::read("sessionVersion")) {
            refresh_view_inner().await
        } else {
            Ok(JsValue::from_bool(false))
        }
    });
    let next_for_tail = next.clone();
    let tail = wasm_bindgen_futures::future_to_promise(async move {
        let _ = wasm_bindgen_futures::JsFuture::from(next_for_tail).await;
        Ok(JsValue::UNDEFINED)
    });
    set_refresh_tail(tail);
    next
}

#[wasm_bindgen(js_name = refreshView)]
pub fn refresh_view() -> js_sys::Promise {
    wasm_bindgen_futures::future_to_promise(async move { refresh_view_inner().await })
}

pub(crate) async fn refresh_view_inner() -> Result<JsValue, JsValue> {
    if !visible() {
        return Ok(JsValue::UNDEFINED);
    }
    let version = bump_version("syncVersion");
    let control_read = if truthy(&runtime::read("controlBusy")) {
        None
    } else {
        Some(bump_version("controlVersion"))
    };
    let badge_version = runtime::read("inboxVersion");
    let profile_read = runtime::read("accountVersion");
    let old_scope = runtime::invoke("viewer", &[]);
    let snapshot = sync_watch(runtime::read("active"));

    let mut resume_room = JsValue::UNDEFINED;
    let mut resume_page = JsValue::UNDEFINED;
    let mut legacy = false;

    let fetch_res: Result<(JsValue, JsValue, bool), (bool, JsValue)> = async {
        let result = match runtime::request(
            "api",
            &[
                JsValue::from_str("browser_sync"),
                runtime::obj(&[
                    ("scope", old_scope.clone()),
                    ("rooms_revision", runtime::read("roomsRevision")),
                    ("watch", opt_get(&snapshot, "watch")),
                ]),
            ],
        )
        .await
        {
            Ok(res) => res,
            Err(err) => {
                let status = opt_get(&err, "status").as_f64();
                if status != Some(404.0) && status != Some(403.0) {
                    return Err((false, err));
                }
                legacy = true;
                let person =
                    match runtime::request("api", &[JsValue::from_str("chat_whoami")]).await {
                        Ok(p) => p,
                        Err(e) => return Err((false, e)),
                    };
                let me = runtime::read("me");
                if !strict_eq(&opt_get(&person, "id"), &opt_get(&me, "id"))
                    || !strict_eq(&opt_get(&person, "role"), &opt_get(&me, "role"))
                {
                    return Err((true, end_session_changed()));
                }
                runtime::obj(&[("person", person)])
            }
        };

        let me = runtime::read("me");
        if js_number(&runtime::read("syncVersion")) != version || !truthy(&me) {
            return Err((true, JsValue::UNDEFINED));
        }

        let person = get(&result, "person");
        if !strict_eq(&opt_get(&person, "id"), &opt_get(&me, "id"))
            || !strict_eq(&opt_get(&person, "role"), &opt_get(&me, "role"))
        {
            return Err((true, end_session_changed()));
        }

        let person_gen = get(&person, "generation");
        if !is_safe_integer(&person_gen) {
            return Err((false, js_error("session")));
        }

        if !legacy {
            let ps = get(&result, "presence_supported");
            if ps.as_bool().is_some() {
                runtime::write("aiSeenSupported", &ps);
            }
        }

        if let Some(cr) = control_read {
            if js_number(&runtime::read("controlVersion")) == cr {
                if strict_eq(&profile_read, &runtime::read("accountVersion")) {
                    runtime::invoke("displayAccount", std::slice::from_ref(&person));
                }
                let app_update = runtime::read("appUpdate");
                call_method(&app_update, "observe", &[get(&person, "web_release")]);
                runtime::invoke("showControl", std::slice::from_ref(&person));
                let inbox = runtime::read("inbox");
                let settings_view = runtime::read("settingsView");
                if truthy(&runtime::invoke("isOwner", &[]))
                    && strict_eq(&badge_version, &runtime::read("inboxVersion"))
                    && !truthy(&opt_get(&inbox, "open"))
                    && call_method(&settings_view, "route", &[])
                        .as_string()
                        .as_deref()
                        != Some("agents")
                {
                    let mgmt = get(&person, "management_pending_count");
                    let mgmt_arg = if mgmt.is_null() || mgmt.is_undefined() {
                        JsValue::from_f64(0.0)
                    } else {
                        mgmt
                    };
                    runtime::invoke("showBadge", &[get(&person, "pending_count"), mgmt_arg]);
                }
            }
        }

        if !strict_eq(&person_gen, &opt_get(&old_scope, "generation")) {
            bump_version("sessionVersion");
            let requests = runtime::read("requests");
            for req in iter_values(&requests) {
                call_method(&req, "abort", &[]);
            }
            runtime::write("me", &person);
            runtime::write("roomsRevision", &JsValue::UNDEFINED);
            runtime::write("watchState", &JsValue::UNDEFINED);
            runtime::invoke("closeProfileEditor", &[]);
            resume_room = opt_get(&runtime::read("active"), "id");
            runtime::invoke(
                "discardAccess",
                &[runtime::read("rooms"), JsValue::from_bool(true)],
            );
            let empty: JsValue = js_sys::Array::new().into();
            runtime::write("rooms", &empty);
            runtime::invoke("drawRooms", &[]);
            resume_page = runtime::read("pageVersion");
        }

        let rooms_revision = runtime::read("roomsRevision");
        let list = if legacy {
            let fetched = runtime::request("api", &[JsValue::from_str("chat_list_rooms")])
                .await
                .map_err(|e| (false, e))?;
            let confirmed = runtime::request("api", &[JsValue::from_str("chat_whoami")])
                .await
                .map_err(|e| (false, e))?;
            if !strict_eq(&opt_get(&confirmed, "id"), &opt_get(&person, "id"))
                || !strict_eq(&opt_get(&confirmed, "role"), &opt_get(&person, "role"))
                || !strict_eq(&opt_get(&confirmed, "generation"), &person_gen)
            {
                return Err((true, end_session_changed()));
            }
            fetched
        } else if get(&result, "rooms_overflow").as_bool() == Some(true) {
            let current_viewer = runtime::invoke("viewer", &[]);
            runtime::request(
                "api",
                &[
                    JsValue::from_str("chat_list_rooms"),
                    runtime::obj(&[("viewer", current_viewer)]),
                ],
            )
            .await
            .map_err(|e| (false, e))?
        } else if get(&result, "rooms").is_null()
            && strict_eq(&get(&result, "rooms_revision"), &rooms_revision)
            && truthy(&rooms_revision)
        {
            runtime::read("rooms")
        } else {
            get(&result, "rooms")
        };

        if js_number(&runtime::read("syncVersion")) != version || !truthy(&runtime::read("me")) {
            return Err((true, JsValue::UNDEFINED));
        }

        if !js_sys::Array::is_array(&list) {
            return Err((false, js_error("rooms")));
        }
        let list_arr = list.clone().unchecked_into::<js_sys::Array>();
        for i in 0..list_arr.length() {
            if !is_valid_room_entry(&list_arr.get(i)) {
                return Err((false, js_error("rooms")));
            }
        }
        let rev = get(&result, "rooms_revision");
        let next_rev = if is_hex64(&rev) {
            rev
        } else {
            JsValue::UNDEFINED
        };
        runtime::write("roomsRevision", &next_rev);

        Ok((result, list, legacy))
    }
    .await;

    let (result, list, legacy) = match fetch_res {
        Ok(tuple) => tuple,
        Err((true, val)) => return Ok(val),
        Err((false, err)) => {
            if let Some(cr) = control_read {
                if js_number(&runtime::read("controlVersion")) == cr
                    && js_number(&runtime::read("syncVersion")) == version
                {
                    runtime::invoke("unknownControl", &[]);
                }
            }
            return Err(err);
        }
    };

    let current_rooms = read_rooms_list();
    let list_arr = list.clone().unchecked_into::<js_sys::Array>();
    let rooms_el_empty = runtime::id("rooms").child_element_count() == 0;
    let same_ref = strict_eq(&list, &runtime::read("rooms"));
    let needs_redraw = rooms_el_empty
        || (!same_ref && json_stringify_opt(&runtime::read("rooms")) != json_stringify_opt(&list));
    if needs_redraw {
        let removed = js_sys::Array::new();
        for i in 0..current_rooms.length() {
            let r = current_rooms.get(i);
            if !room_list_has_id(&list_arr, &opt_get(&r, "id")) {
                removed.push(&r);
            }
        }
        runtime::write("rooms", &list);
        let room_order = runtime::read("roomOrder");
        call_method(&room_order, "prune", std::slice::from_ref(&list));
        if removed.length() > 0 {
            runtime::invoke("discardAccess", &[removed.into()]);
        }
        runtime::invoke("drawRooms", &[]);
    }

    if truthy(&resume_room) && strict_eq(&resume_page, &runtime::read("pageVersion")) {
        let rooms_now = read_rooms_list();
        if let Some(room) = find_room_by_id(&rooms_now, &resume_room) {
            return runtime::request("openRoom", &[room]).await;
        }
        runtime::invoke(
            "notice",
            &[JsValue::from_str(&crate::dom::t("room.accessLost"))],
        );
    }

    if !visible() {
        return Ok(JsValue::UNDEFINED);
    }

    let room_mgmt = runtime::read("roomManagement");
    call_method(&room_mgmt, "refreshSearch", &[]);

    let inbox = runtime::read("inbox");
    let settings_view = runtime::read("settingsView");
    if truthy(&opt_get(&inbox, "open")) {
        runtime::request("loadInbox", &[]).await?;
    } else {
        match call_method(&settings_view, "route", &[])
            .as_string()
            .as_deref()
        {
            Some("agents") => {
                runtime::request("loadAgents", &[]).await?;
            }
            Some("settings-security") => {
                runtime::request("loadKeys", &[]).await?;
                runtime::request("loadSessions", &[]).await?;
            }
            Some("settings-archive") => {
                call_method_async(&room_mgmt, "loadArchived", &[]).await?;
            }
            _ => {}
        }
    }

    if js_number(&runtime::read("syncVersion")) != version || !truthy(&runtime::read("me")) {
        return Ok(JsValue::UNDEFINED);
    }

    let view = runtime::read("active");
    if truthy(&opt_get(&view, "archive")) {
        if legacy {
            let _ = runtime::request(
                "readRoomPage",
                &[
                    view,
                    runtime::obj(&[("after_seq", JsValue::from_f64(super::MAX_SAFE_INTEGER))]),
                    JsValue::from_f64(1.0),
                ],
            )
            .await;
        } else if strict_eq(&opt_get(&snapshot, "view"), &view)
            && strict_eq(
                &runtime::read("pageVersion"),
                &get(&snapshot, "pageVersion"),
            )
            && get(&opt_get(&get(&result, "watch"), "data"), "archive_current").as_bool()
                == Some(false)
        {
            runtime::invoke(
                "backToArchive",
                &[
                    view,
                    JsValue::from_str(&crate::dom::t("room.archiveClosed")),
                ],
            );
        } else {
            apply_sync_watch_inner(get(&result, "watch"), snapshot).await?;
        }
        return Ok(JsValue::UNDEFINED);
    }

    if !truthy(&view) {
        if legacy {
            return runtime::request("pollReactions", &[view]).await;
        }
        return apply_sync_watch_inner(get(&result, "watch"), snapshot).await;
    }

    let rooms_now = read_rooms_list();
    let Some(room) = find_room_by_id(&rooms_now, &get(&view, "id")) else {
        return Ok(JsValue::UNDEFINED);
    };

    let view_room = get(&view, "room");
    let write_changed = !strict_eq(
        &runtime::invoke("canWrite", std::slice::from_ref(&room)),
        &runtime::invoke("canWrite", std::slice::from_ref(&view_room)),
    );
    let not_loaded = !truthy(&get(&view, "loaded")) && !truthy(&get(&view, "loading"));
    if write_changed || not_loaded {
        return runtime::request(
            "openRoom",
            &[
                room,
                get(&view, "target"),
                runtime::obj(&[("keepDrawer", JsValue::from_bool(true))]),
            ],
        )
        .await;
    }

    let room_pins = get(&room, "pinned_count");
    let old_pins = get(&view_room, "pinned_count");
    let pin_a = if room_pins.is_null() || room_pins.is_undefined() {
        JsValue::from_f64(0.0)
    } else {
        room_pins
    };
    let pin_b = if old_pins.is_null() || old_pins.is_undefined() {
        JsValue::from_f64(0.0)
    } else {
        old_pins
    };
    let pin_changed = !strict_eq(&pin_a, &pin_b);
    if !strict_eq(&get(&room, "name"), &get(&view_room, "name"))
        || !strict_eq(&get(&room, "topic"), &get(&view_room, "topic"))
        || pin_changed
    {
        runtime::invoke("updateRoomMeta", std::slice::from_ref(&room));
    }
    set(&view, "room", &room);
    if pin_changed {
        ignore_result_promise(runtime::try_invoke(
            "loadRoomPinIds",
            std::slice::from_ref(&view),
        ));
        if truthy(&opt_get(&runtime::read("roomInfo"), "visible")) {
            ignore_result_promise(runtime::try_invoke("loadRoomPins", &[]));
        }
    }

    if legacy {
        ignore_result_promise(runtime::try_invoke(
            "participants",
            &[JsValue::from_bool(true)],
        ));
        runtime::request("pollReactions", std::slice::from_ref(&view)).await?;
    } else {
        apply_sync_watch_inner(get(&result, "watch"), snapshot).await?;
    }

    if !strict_eq(&runtime::read("active"), &view) {
        return Ok(JsValue::UNDEFINED);
    }
    if collection_size(&get(&view, "pendingEdits")) > 0
        && !truthy(&get(&view, "pending"))
        && truthy(&get(&view, "loaded"))
    {
        runtime::request("refreshEditedWindow", std::slice::from_ref(&view)).await?;
        if !strict_eq(&runtime::read("active"), &view) {
            return Ok(JsValue::UNDEFINED);
        }
    }

    if js_number(&get(&room, "last_seq")) > js_number(&get(&view, "last")) {
        runtime::request(
            "moveWindow",
            &[
                view.clone(),
                JsValue::from_bool(false),
                JsValue::from_bool(true),
            ],
        )
        .await?;
    }
    runtime::invoke("scheduleReads", &[]);
    runtime::request("mark", std::slice::from_ref(&view)).await?;
    runtime::invoke("syncLatest", &[view]);
    Ok(JsValue::UNDEFINED)
}
