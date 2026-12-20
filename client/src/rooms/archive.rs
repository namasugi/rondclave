use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

use crate::dom;
use crate::rooms::helpers;
use crate::rooms::menu::find;
use crate::rooms::state::{ArchiveFocus, RestoreAttempt, SharedState};
use crate::runtime;

pub fn archive_page(_state: &SharedState) -> bool {
    if !helpers::is_owner() {
        return false;
    }
    let management = runtime::read("management");
    if !dom::get(&management, "open").is_truthy() {
        return false;
    }
    if helpers::settings_route() != "settings-archive" {
        return false;
    }
    let manage_motion = runtime::read("manageMotion");
    !dom::get(&manage_motion, "closing").is_truthy()
}

pub fn restore_archive_focus(state: &SharedState) {
    let focus = state.borrow_mut().archive_focus.take();
    let Some(ArchiveFocus { room, scroll }) = focus else {
        return;
    };
    if let Some(content) = runtime::find("settings-archive")
        .and_then(|el| el.query_selector(".content").ok().flatten())
    {
        content.set_scroll_top(scroll as i32);
    }
    let (archive_list, archive_title) = {
        let s = state.borrow();
        (s.archive_list.clone(), s.archive_title.clone())
    };
    let escaped = helpers::css_escape(&room);
    let sel = format!(r#"[data-room-id="{escaped}"] .archive-view"#);
    let target = archive_list
        .query_selector(&sel)
        .ok()
        .flatten()
        .unwrap_or(archive_title);
    helpers::focus_plain(&target);
}

pub fn focus_archive_on_return(state: &SharedState, target: JsValue) {
    if target.is_null() || target.is_undefined() {
        state.borrow_mut().archive_focus = None;
    } else {
        let room = helpers::str_prop(&target, "room").unwrap_or_default();
        let scroll = dom::get(&target, "scroll").as_f64().unwrap_or(0.0);
        state.borrow_mut().archive_focus = Some(ArchiveFocus { room, scroll });
    }
    if archive_page(state)
        && helpers::str_prop(&helpers::archive_state(), "load").as_deref() == Some("loaded")
    {
        restore_archive_focus(state);
    }
}

pub fn open_archive(state: &SharedState, id: &str) {
    let Some(room) = find(id, true) else {
        return;
    };
    let blocked = {
        let s = state.borrow();
        s.busy || s.context.is_some() || s.restoring.is_some()
    };
    if !archive_page(state) || helpers::bool_prop(&room, "archived") != Some(true) || blocked {
        return;
    }

    let active = runtime::read("active");
    let live = if active.is_truthy() && !dom::get(&active, "archive").is_truthy() {
        Some(active.clone())
    } else {
        None
    };

    let anchor_seq = match live.as_ref() {
        Some(l) if !dom::get(l, "following").is_truthy() => {
            let top = runtime::id("feed").get_bounding_client_rect().top();
            runtime::find("messages")
                .map(|m| helpers::query_all(&m, "article"))
                .unwrap_or_default()
                .into_iter()
                .find(|row| row.get_bounding_client_rect().bottom() > top)
                .map(|row| {
                    let id_str = row.id();
                    let sliced = id_str.get(4..).unwrap_or("");
                    js_sys::Number::parse_float(sliced)
                })
        }
        _ => None,
    };

    let return_room = live
        .as_ref()
        .map(|l| dom::get(l, "id"))
        .filter(|v| !v.is_null() && !v.is_undefined())
        .unwrap_or_else(|| dom::get(&dom::get(&active, "archive"), "returnRoom"));

    let return_seq = match anchor_seq {
        Some(seq) => JsValue::from_f64(seq),
        None => live
            .as_ref()
            .map(|l| dom::get(l, "target"))
            .filter(|v| !v.is_null() && !v.is_undefined())
            .unwrap_or_else(|| dom::get(&dom::get(&active, "archive"), "returnSeq")),
    };

    let scroll = runtime::find("settings-archive")
        .and_then(|el| el.query_selector(".content").ok().flatten())
        .map(|c| c.scroll_top() as f64)
        .unwrap_or(0.0);

    let session = helpers::session_version();
    let archive = runtime::obj(&[
        ("room", dom::get(&room, "id")),
        ("version", dom::get(&room, "room_version")),
        ("session", JsValue::from_f64(session)),
        ("returnRoom", return_room),
        ("returnSeq", return_seq),
        ("scroll", JsValue::from_f64(scroll)),
    ]);

    let settings_back = runtime::read("settingsBack");
    dom::call(&settings_back, "reset", &[]);

    let manage_motion = runtime::read("manageMotion");
    let room_clone = room.clone();
    let cb = Closure::once_into_js(move || {
        if helpers::settings_route() != "settings-archive"
            || session != helpers::session_version()
            || !helpers::is_owner()
        {
            return;
        }
        let _ = runtime::try_invoke("clearManagement", &[]);
        let opts = runtime::obj(&[("archive", archive)]);
        let _ = runtime::try_invoke("openRoom", &[room_clone, JsValue::UNDEFINED, opts]);
    });
    dom::call(&manage_motion, "close", &[cb]);
}

pub fn leave_archive(state: &SharedState) {
    let mut s = state.borrow_mut();
    s.archive_version += 1;
    s.archive_focus = None;
    drop(s);
    helpers::update_archive(runtime::obj(&[
        ("rows", js_sys::Array::new().into()),
        ("load", JsValue::from_str("loading")),
        ("feedback", JsValue::UNDEFINED),
    ]));
}

pub async fn load_archived(state: &SharedState) {
    if !archive_page(state) {
        return;
    }
    let initial = helpers::str_prop(&helpers::archive_state(), "load");
    let archive_title = state.borrow().archive_title.clone();
    let archive_list = state.borrow().archive_list.clone();

    if initial.as_deref() == Some("failed") {
        let active = helpers::active_element();
        if runtime::find("archived-rooms")
            .map(|el| helpers::contains_node(&el, active.as_deref()))
            .unwrap_or(false)
        {
            helpers::focus_no_scroll(&archive_title);
        }
        helpers::update_archive(runtime::obj(&[("load", JsValue::from_str("loading"))]));
    }

    let version = {
        let mut s = state.borrow_mut();
        s.archive_version += 1;
        s.archive_version
    };
    let session = helpers::session_version();
    let is_current = |st: &SharedState| -> bool {
        session == helpers::session_version()
            && version == st.borrow().archive_version
            && archive_page(st)
    };

    match runtime::request("api", &[JsValue::from_str("admin_archived_rooms")]).await {
        Ok(list) if helpers::is_valid_archived_list(&list) => {
            if !is_current(state) {
                return;
            }
            let previous = helpers::archive_state();
            let prev_loaded = helpers::str_prop(&previous, "load").as_deref() == Some("loaded");
            let prev_rows = dom::get(&previous, "rows");
            if !prev_loaded || !helpers::json_eq(&list, &prev_rows) {
                let focused = helpers::active_element()
                    .and_then(|el| helpers::closest(&el, ".archived-room"));
                helpers::update_archive(runtime::obj(&[
                    ("rows", list),
                    ("load", JsValue::from_str("loaded")),
                ]));
                if let Some(f) = focused {
                    if !f.is_connected() {
                        helpers::focus_no_scroll(&archive_title);
                    }
                }
            }
            restore_archive_focus(state);
        }
        _ => {
            if !is_current(state) {
                return;
            }
            let active = helpers::active_element();
            if helpers::contains_node(&archive_list, active.as_deref()) {
                helpers::focus_no_scroll(&archive_title);
            }
            helpers::update_archive(runtime::obj(&[
                ("rows", js_sys::Array::new().into()),
                ("load", JsValue::from_str("failed")),
            ]));
            restore_archive_focus(state);
        }
    }
}

pub async fn restore_archive(state: &SharedState, id: &str, trigger: &web_sys::Element) {
    let Some(room) = find(id, true) else {
        return;
    };
    let blocked = {
        let s = state.borrow();
        s.busy || s.context.is_some() || s.restoring.is_some()
    };
    let closest_id = helpers::closest(trigger, ".archived-room")
        .and_then(|el| helpers::get_dataset(&el, "roomId"));
    if !archive_page(state)
        || helpers::bool_prop(&room, "archived") != Some(true)
        || !helpers::is_truthy(&dom::get(&room, "can_manage"))
        || blocked
        || !trigger.is_connected()
        || closest_id.as_deref() != Some(id)
    {
        return;
    }

    let attempt = {
        let mut s = state.borrow_mut();
        let token = s.alloc_token();
        let a = RestoreAttempt {
            token,
            session: helpers::session_version(),
            page: helpers::page_version(),
        };
        s.restoring = Some(a);
        a
    };
    let is_valid = |st: &SharedState| -> bool {
        st.borrow().restoring == Some(attempt)
            && attempt.session == helpers::session_version()
            && helpers::is_owner()
    };
    let is_here = |st: &SharedState| -> bool {
        is_valid(st) && attempt.page == helpers::page_version() && archive_page(st)
    };

    let rows_val = dom::get(&helpers::archive_state(), "rows");
    let row_index = if js_sys::Array::is_array(&rows_val) {
        let arr: &js_sys::Array = rows_val.unchecked_ref();
        let mut found = -1isize;
        for i in 0..arr.length() {
            if helpers::is_same_js(&arr.get(i), &room) {
                found = i as isize;
                break;
            }
        }
        found
    } else {
        -1
    };

    let status = runtime::id("archive-status");
    let resume_focus = helpers::active_element()
        .map(|el| helpers::is_same_js(el.as_ref(), trigger.as_ref()))
        .unwrap_or(false);
    if resume_focus {
        helpers::focus_no_scroll(&status);
    }
    helpers::update_archive(runtime::obj(&[
        ("pending", JsValue::from_str(id)),
        ("feedback", JsValue::UNDEFINED),
    ]));

    let room_version = dom::get(&room, "room_version");
    let args = runtime::obj(&[
        ("room_id", JsValue::from_str(id)),
        ("archived", JsValue::from_bool(false)),
        ("expected_version", room_version.clone()),
    ]);

    let mut confirmed = false;
    let mut feedback: Option<String>;

    match runtime::request("api", &[JsValue::from_str("admin_archive_room"), args]).await {
        Ok(res) if helpers::bool_prop(&res, "ok") == Some(true) => {
            confirmed = true;
            feedback = Some("room.restored".to_string());
            if is_here(state) {
                state.borrow_mut().archive_version += 1;
                let current_rows = dom::get(&helpers::archive_state(), "rows");
                let next_rows = js_sys::Array::new();
                if js_sys::Array::is_array(&current_rows) {
                    let arr: &js_sys::Array = current_rows.unchecked_ref();
                    for i in 0..arr.length() {
                        let entry = arr.get(i);
                        let same_id = helpers::str_prop(&entry, "id").as_deref() == Some(id);
                        let same_ver =
                            helpers::is_same_js(&dom::get(&entry, "room_version"), &room_version);
                        if !(same_id && same_ver) {
                            next_rows.push(&entry);
                        }
                    }
                }
                helpers::update_archive(runtime::obj(&[("rows", next_rows.into())]));
            }
        }
        Ok(_) => {
            // Throw 'unconfirmed restore' -> !error.status
            feedback = Some("archive.restoreUnconfirmed".to_string());
        }
        Err(error) => {
            let errors = runtime::read("errors");
            let code = helpers::str_prop(&error, "code");
            let raw_status = helpers::err_status(&error);
            if helpers::err_code_is(&error, &["CONFLICT", "NOT_FOUND"]) {
                feedback = Some("archive.restoreChanged".to_string());
            } else if raw_status.map(|s| s >= 500.0).unwrap_or(true) {
                feedback = Some("archive.restoreUnconfirmed".to_string());
            } else if let Some(c) = code {
                if helpers::has_own_str(&errors, &c) {
                    feedback = helpers::str_prop(&errors, &c);
                } else {
                    feedback = Some("archive.restoreFailed".to_string());
                }
            } else {
                feedback = Some("archive.restoreFailed".to_string());
            }
        }
    }

    if !is_valid(state) {
        return;
    }

    match runtime::request("refresh", &[]).await {
        Ok(_) => {
            if is_here(state) && confirmed {
                let current = helpers::archive_state();
                let load_failed = helpers::str_prop(&current, "load").as_deref() == Some("failed");
                if load_failed {
                    feedback = Some("room.savedNoRefresh".to_string());
                } else {
                    let rooms = helpers::js_rooms_array();
                    let in_rooms = helpers::object_find_by_id(&rooms, id).is_some();
                    let arch_rows = dom::get(&current, "rows");
                    let still_archived = if js_sys::Array::is_array(&arch_rows) {
                        helpers::object_find_by_id(arch_rows.unchecked_ref(), id).is_some()
                    } else {
                        false
                    };
                    if !in_rooms || still_archived {
                        feedback = Some("archive.restoreChanged".to_string());
                    }
                }
            }
        }
        Err(_) => {
            if is_here(state) {
                load_archived(state).await;
            }
            if confirmed {
                feedback = Some("room.savedNoRefresh".to_string());
            }
        }
    }

    if is_valid(state) {
        let same_page = is_here(state);
        state.borrow_mut().restoring = None;
        let patch = if same_page {
            let fb_val = match feedback {
                Some(ref f) => JsValue::from_str(f),
                None => JsValue::UNDEFINED,
            };
            runtime::obj(&[("pending", JsValue::UNDEFINED), ("feedback", fb_val)])
        } else {
            runtime::obj(&[("pending", JsValue::UNDEFINED)])
        };
        helpers::update_archive(patch);

        let focused_on_status = helpers::active_element()
            .map(|el| helpers::is_same_js(el.as_ref(), status.as_ref()))
            .unwrap_or(false);
        if same_page && resume_focus && focused_on_status {
            let (archive_list, archive_title) = {
                let s = state.borrow();
                (s.archive_list.clone(), s.archive_title.clone())
            };
            let rows = helpers::query_all(&archive_list, ".archived-room");
            let same = rows
                .iter()
                .find(|r| helpers::get_dataset(r, "roomId").as_deref() == Some(id))
                .and_then(|r| r.query_selector(".archive-restore").ok().flatten());
            let fallback = if !rows.is_empty() {
                let idx = if row_index < 0 {
                    0
                } else {
                    (row_index as usize).min(rows.len() - 1)
                };
                rows[idx].query_selector(".archive-view").ok().flatten()
            } else {
                None
            };
            let target = same.or(fallback).unwrap_or(archive_title);
            helpers::focus_no_scroll(&target);
        }
    }
}
