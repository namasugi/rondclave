use std::collections::{HashMap, HashSet};
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{future_to_promise, spawn_local};

use super::expiry::schedule_quota_witness;
use super::{
    await_thenable, bump_global, dom, ensure_map_prop, get_el, is_hex_32, is_safe_integer,
    js_assign, js_bool_default_false, js_eq, js_error, js_json_stringify, js_number, map_get,
    map_has, map_set, map_size, nullish_default, run_task, runtime,
};

fn validate_rooms_array(updates: &JsValue) -> Result<js_sys::Array, JsValue> {
    if !js_sys::Array::is_array(updates) {
        return Err(js_error("rooms"));
    }
    let arr = updates.unchecked_ref::<js_sys::Array>();
    for idx in 0..arr.length() {
        let room = arr.get(idx);
        let id = dom::get(&room, "id").as_string().unwrap_or_default();
        let visibility = dom::get(&room, "visibility")
            .as_string()
            .unwrap_or_default();
        let can_write = dom::get(&room, "can_write");
        let last_seq = dom::get(&room, "last_seq");
        let unread = dom::get(&room, "unread");
        if !is_hex_32(&id)
            || !matches!(visibility.as_str(), "private" | "open")
            || can_write.as_bool().is_none()
            || !is_safe_integer(&last_seq)
            || !is_safe_integer(&unread)
        {
            return Err(js_error("rooms"));
        }
    }
    Ok(arr.clone())
}

fn compare_rooms(a: &JsValue, b: &JsValue) -> std::cmp::Ordering {
    let pinned_diff = js_number(&dom::get(b, "pinned")) - js_number(&dom::get(a, "pinned"));
    if pinned_diff != 0.0 && !pinned_diff.is_nan() {
        return if pinned_diff < 0.0 {
            std::cmp::Ordering::Less
        } else {
            std::cmp::Ordering::Greater
        };
    }
    let seq_diff = js_number(&dom::get(b, "last_seq")) - js_number(&dom::get(a, "last_seq"));
    if seq_diff != 0.0 && !seq_diff.is_nan() {
        return if seq_diff < 0.0 {
            std::cmp::Ordering::Less
        } else {
            std::cmp::Ordering::Greater
        };
    }
    let a_id = dom::get(a, "id");
    let b_id = dom::get(b, "id");
    if let Some(cmp) = dom::call(&a_id, "localeCompare", std::slice::from_ref(&b_id)).as_f64() {
        if cmp < 0.0 {
            return std::cmp::Ordering::Less;
        } else if cmp > 0.0 {
            return std::cmp::Ordering::Greater;
        }
        return std::cmp::Ordering::Equal;
    }
    let a_str = a_id.as_string().unwrap_or_default();
    let b_str = b_id.as_string().unwrap_or_default();
    a_str.cmp(&b_str)
}

pub(crate) fn accept_delta_rooms(updates: &JsValue, replace: bool) -> Result<(), JsValue> {
    let updates_arr = validate_rooms_array(updates)?;
    let previous = runtime::read("rooms");
    let current = if replace {
        let current_ids: HashSet<String> = (0..updates_arr.length())
            .filter_map(|i| dom::get(&updates_arr.get(i), "id").as_string())
            .collect();
        let removed = js_sys::Array::new();
        if js_sys::Array::is_array(&previous) {
            let prev_arr = previous.unchecked_ref::<js_sys::Array>();
            for idx in 0..prev_arr.length() {
                let candidate = prev_arr.get(idx);
                let id = dom::get(&candidate, "id").as_string().unwrap_or_default();
                if !current_ids.contains(&id) {
                    removed.push(&candidate);
                }
            }
        }
        let next: JsValue = updates_arr.into();
        runtime::write("rooms", &next);
        let room_order = runtime::read("roomOrder");
        let _ = dom::call(&room_order, "prune", std::slice::from_ref(&next));
        if removed.length() > 0 {
            let _ = runtime::invoke("discardAccess", &[removed.into()]);
        }
        next
    } else {
        let mut by_id: HashMap<String, JsValue> = HashMap::new();
        if js_sys::Array::is_array(&previous) {
            let prev_arr = previous.unchecked_ref::<js_sys::Array>();
            for idx in 0..prev_arr.length() {
                let room = prev_arr.get(idx);
                if let Some(id) = dom::get(&room, "id").as_string() {
                    by_id.insert(id, room);
                }
            }
        }
        for idx in 0..updates_arr.length() {
            let room = updates_arr.get(idx);
            if let Some(id) = dom::get(&room, "id").as_string() {
                by_id.insert(id, room);
            }
        }
        let mut merged: Vec<JsValue> = by_id.into_values().collect();
        merged.sort_by(compare_rooms);
        let next_arr = js_sys::Array::new_with_length(merged.len() as u32);
        for (idx, room) in merged.into_iter().enumerate() {
            next_arr.set(idx as u32, room);
        }
        let next: JsValue = next_arr.into();
        runtime::write("rooms", &next);
        next
    };

    let rooms_el = get_el("rooms");
    let empty = dom::get(&rooms_el, "childElementCount")
        .as_f64()
        .unwrap_or(0.0)
        == 0.0;
    if empty || js_json_stringify(&previous) != js_json_stringify(&current) {
        let _ = runtime::invoke("drawRooms", &[]);
        let qs = runtime::read("quickSwitcherDialog");
        if dom::get(&qs, "open").is_truthy() {
            let displayed = dom::call(
                &runtime::read("roomOrder"),
                "display",
                std::slice::from_ref(&current),
            );
            let _ = dom::call(
                &runtime::read("layersView"),
                "setQuickSwitcherRooms",
                &[displayed],
            );
        }
    }

    let active = runtime::read("active");
    if active.is_truthy() && !dom::get(&active, "archive").is_truthy() {
        let active_id = dom::get(&active, "id");
        let cur_arr = current.unchecked_ref::<js_sys::Array>();
        let mut found = None;
        for idx in 0..cur_arr.length() {
            let room = cur_arr.get(idx);
            if js_eq(&dom::get(&room, "id"), &active_id) {
                found = Some(room);
                break;
            }
        }
        if let Some(live) = found {
            let active_room = dom::get(&active, "room");
            let live_pins =
                nullish_default(&dom::get(&live, "pinned_count"), JsValue::from_f64(0.0));
            let active_pins = nullish_default(
                &dom::get(&active_room, "pinned_count"),
                JsValue::from_f64(0.0),
            );
            let pin_changed = !js_eq(&live_pins, &active_pins);
            if !js_eq(&dom::get(&live, "name"), &dom::get(&active_room, "name"))
                || !js_eq(&dom::get(&live, "topic"), &dom::get(&active_room, "topic"))
                || pin_changed
            {
                let _ = runtime::invoke("updateRoomMeta", std::slice::from_ref(&live));
            }
            let write_changed = runtime::invoke("canWrite", std::slice::from_ref(&live))
                .is_truthy()
                != runtime::invoke("canWrite", &[active_room]).is_truthy();
            dom::set(&active, "room", &live);
            if pin_changed {
                let _ = runtime::try_invoke("loadRoomPinIds", std::slice::from_ref(&active));
                if dom::get(&runtime::read("roomInfo"), "visible").is_truthy() {
                    let _ = runtime::try_invoke("loadRoomPins", &[]);
                }
            }
            if write_changed {
                let can_w = runtime::invoke("canWrite", &[live]).is_truthy();
                let composer = get_el("composer");
                dom::set(&composer, "hidden", &JsValue::from_bool(!can_w));
                let access = if can_w { "writer" } else { "reader" };
                let _ = dom::call(
                    &runtime::read("chatShell"),
                    "setAccess",
                    &[JsValue::from_str(access)],
                );
                let _ = runtime::invoke("updateComposer", &[]);
            }
        }
    }
    Ok(())
}

pub(crate) fn is_older_edit(candidate: &JsValue, current: &JsValue) -> bool {
    if !current.is_truthy() {
        return false;
    }
    if !candidate.is_truthy() {
        return true;
    }
    let c_date = runtime::invoke("parseTimestamp", std::slice::from_ref(candidate));
    let k_date = runtime::invoke("parseTimestamp", std::slice::from_ref(current));
    if !c_date.is_truthy() || !k_date.is_truthy() {
        return false;
    }
    match (
        dom::call(&c_date, "getTime", &[]).as_f64(),
        dom::call(&k_date, "getTime", &[]).as_f64(),
    ) {
        (Some(c), Some(k)) => c < k,
        _ => false,
    }
}

fn seq_msg_id(seq: &JsValue) -> String {
    if let Some(n) = seq.as_f64() {
        if n.is_finite() && n.fract() == 0.0 {
            return format!("msg-{}", n as i64);
        }
        return format!("msg-{n}");
    }
    format!("msg-{}", seq.as_string().unwrap_or_default())
}

pub(crate) async fn refresh_edited_window_impl(view: &JsValue) {
    if !view.is_truthy()
        || !js_eq(view, &runtime::read("active"))
        || dom::get(view, "archive").is_truthy()
        || !dom::get(view, "loaded").is_truthy()
        || dom::get(view, "pending").is_truthy()
        || map_size(&dom::get(view, "pendingEdits")) == 0
    {
        return;
    }
    if dom::get(view, "editingRefreshBusy").is_truthy() {
        return;
    }
    dom::set(view, "editingRefreshBusy", &JsValue::TRUE);
    let pending = dom::get(view, "pendingEdits");
    let mut targets: Vec<(JsValue, JsValue)> = Vec::new();
    if let Ok(Some(iter)) = js_sys::try_iter(&dom::call(&pending, "entries", &[])) {
        for entry in iter.flatten() {
            if js_sys::Array::is_array(&entry) {
                let pair = entry.unchecked_ref::<js_sys::Array>();
                targets.push((pair.get(0), pair.get(1)));
            }
        }
    }
    let _ = dom::call(&pending, "clear", &[]);
    let handled = ensure_map_prop(view, "handledEdits");

    let run_result: Result<bool, JsValue> = async {
        let mut sorted: Vec<JsValue> = targets.iter().map(|(seq, _)| seq.clone()).collect();
        sorted.sort_by(|a, b| {
            let diff = js_number(b) - js_number(a);
            if diff < 0.0 {
                std::cmp::Ordering::Less
            } else if diff > 0.0 {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        });
        let covered = js_sys::Set::new(&JsValue::UNDEFINED);
        let entries = dom::get(view, "entries");
        for target_seq in sorted {
            if covered.has(&target_seq) || !js_eq(&runtime::read("active"), view) {
                continue;
            }
            let before_seq = JsValue::from_f64(js_number(&target_seq) + 1.0);
            let opts = runtime::obj(&[("before_seq", before_seq.clone())]);
            let res = runtime::request("readRoomPage", &[view.clone(), opts]).await?;
            if !res.is_truthy() || !js_eq(&runtime::read("active"), view) {
                return Ok(false);
            }
            let _ = runtime::invoke(
                "validatePage",
                &[
                    res.clone(),
                    dom::get(view, "id"),
                    JsValue::from_f64(0.0),
                    before_seq,
                ],
            );
            let messages = dom::get(&res, "messages");
            let msg_arr = messages.unchecked_ref::<js_sys::Array>();
            for idx in 0..msg_arr.length() {
                let msg = msg_arr.get(idx);
                let msg_seq = dom::get(&msg, "seq");
                covered.add(&msg_seq);
                let prior = map_get(&entries, &msg_seq);
                let kind = dom::get(&msg, "kind").as_string().unwrap_or_default();
                let msg_edited = dom::get(&msg, "edited_at");
                if prior.is_truthy()
                    && kind != "deleted"
                    && !is_older_edit(&msg_edited, &dom::get(&prior, "edited_at"))
                {
                    let body_changed = !js_eq(&dom::get(&prior, "body"), &dom::get(&msg, "body"));
                    let edit_changed = !js_eq(&dom::get(&prior, "edited_at"), &msg_edited);
                    let mentions_changed = js_json_stringify(&dom::get(&prior, "mentions"))
                        != js_json_stringify(&dom::get(&msg, "mentions"));
                    if body_changed || edit_changed || mentions_changed {
                        js_assign(&prior, &msg);
                        let _ = runtime::invoke("patchMessageInPlace", &[view.clone(), prior]);
                    }
                }
                if kind == "text" && !is_older_edit(&msg_edited, &map_get(&handled, &msg_seq)) {
                    let msg_body = dom::get(&msg, "body");
                    if let Ok(Some(iter)) = js_sys::try_iter(&dom::call(&entries, "values", &[])) {
                        for other in iter.flatten() {
                            let reference = dom::get(&other, "reference");
                            if reference.is_truthy()
                                && !dom::get(&reference, "deleted").is_truthy()
                                && js_eq(&dom::get(&reference, "seq"), &msg_seq)
                                && !js_eq(&dom::get(&reference, "body"), &msg_body)
                            {
                                dom::set(&reference, "body", &msg_body);
                                let row = get_el(&seq_msg_id(&dom::get(&other, "seq")));
                                if row.is_truthy() {
                                    let q = dom::call(
                                        &row,
                                        "querySelector",
                                        &[JsValue::from_str(".quote")],
                                    );
                                    if q.is_truthy() {
                                        let label = runtime::invoke(
                                            "referenceLabel",
                                            &[view.clone(), other],
                                        );
                                        dom::set(&q, "textContent", &label);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if msg_arr.length() == 0 {
                break;
            }
        }
        for (seq, edited_at) in &targets {
            if !is_older_edit(edited_at, &map_get(&handled, seq)) {
                map_set(&handled, seq, edited_at);
            }
        }
        Ok(true)
    }
    .await;

    if run_result.is_err() {
        let pending_after = dom::get(view, "pendingEdits");
        for (seq, edited_at) in &targets {
            if !map_has(&handled, seq) {
                map_set(&pending_after, seq, edited_at);
            }
        }
    }

    dom::set(view, "editingRefreshBusy", &JsValue::FALSE);
    if js_eq(&runtime::read("active"), view) && map_size(&dom::get(view, "pendingEdits")) > 0 {
        let next_view = view.clone();
        spawn_local(async move {
            refresh_edited_window_impl(&next_view).await;
        });
    }
}

pub(crate) fn accept_delta_message(view: &JsValue, msg: &JsValue) {
    if !js_eq(view, &runtime::read("active"))
        || !dom::get(view, "loaded").is_truthy()
        || dom::get(view, "archive").is_truthy()
        || !js_eq(&dom::get(msg, "room_id"), &dom::get(view, "id"))
    {
        return;
    }
    let single = js_sys::Array::of1(msg);
    let page = runtime::obj(&[("messages", single.into()), ("has_more", JsValue::FALSE)]);
    let _ = runtime::invoke("validatePage", &[page, dom::get(view, "id")]);

    let entries = dom::get(view, "entries");
    let seq = dom::get(msg, "seq");
    let prior = map_get(&entries, &seq);
    let view_last = js_number(&dom::get(view, "last"));
    let msg_seq_num = js_number(&seq);
    let kind = dom::get(msg, "kind").as_string().unwrap_or_default();

    if kind == "deleted" {
        let deleted = js_sys::Set::new(&JsValue::UNDEFINED);
        deleted.add(&seq);
        let _ = runtime::invoke("applyDeletions", &[deleted.into()]);
        if !prior.is_truthy() && msg_seq_num > view_last {
            let _ = runtime::invoke("syncLatest", std::slice::from_ref(view));
        }
        return;
    }

    if !prior.is_truthy() && msg_seq_num > view_last && kind == "text" {
        let author_id = dom::get(&dom::get(msg, "author"), "id");
        let presence = dom::get(view, "presence");
        if author_id.is_truthy()
            && presence.is_truthy()
            && dom::call(&presence, "delete", &[author_id]).is_truthy()
        {
            let _ = runtime::invoke("schedulePresenceCleanup", std::slice::from_ref(view));
            let _ = runtime::invoke("renderPresenceBar", std::slice::from_ref(view));
        }
    }

    if prior.is_truthy() {
        if js_json_stringify(&prior) == js_json_stringify(msg) {
            return;
        }
        let old = js_sys::Object::new().into();
        js_assign(&old, &prior);
        dom::set(&old, "reactions", &dom::get(msg, "reactions"));
        if js_json_stringify(&old) == js_json_stringify(msg) {
            dom::set(&prior, "reactions", &dom::get(msg, "reactions"));
            let _ = runtime::invoke("updateReactions", &[view.clone(), prior]);
            return;
        }
        if kind == "text"
            && (!js_eq(&dom::get(&prior, "body"), &dom::get(msg, "body"))
                || !js_eq(&dom::get(&prior, "edited_at"), &dom::get(msg, "edited_at"))
                || js_json_stringify(&dom::get(&prior, "mentions"))
                    != js_json_stringify(&dom::get(msg, "mentions")))
        {
            let reactions_changed = js_json_stringify(&dom::get(&prior, "reactions"))
                != js_json_stringify(&dom::get(msg, "reactions"));
            js_assign(&prior, msg);
            let edited_at = dom::get(&prior, "edited_at");
            if edited_at.is_truthy() {
                let handled = ensure_map_prop(view, "handledEdits");
                map_set(&handled, &dom::get(&prior, "seq"), &edited_at);
            }
            let _ = runtime::invoke("patchMessageInPlace", &[view.clone(), prior.clone()]);
            if reactions_changed {
                let _ = runtime::invoke("updateReactions", &[view.clone(), prior]);
            }
            return;
        }
    } else if msg_seq_num <= view_last {
        return;
    } else {
        let reply_alignment = runtime::read("replyAlignment");
        let reply_matches =
            reply_alignment.is_truthy() && js_eq(&dom::get(&reply_alignment, "view"), view);
        if dom::get(view, "historical").is_truthy()
            || dom::get(view, "newer").is_truthy()
            || reply_matches
            || !runtime::invoke("atBottom", &[]).is_truthy()
        {
            dom::set(view, "newer", &JsValue::TRUE);
            let newer = get_el("newer");
            dom::set(&newer, "hidden", &JsValue::FALSE);
            let _ = runtime::invoke("syncLatest", std::slice::from_ref(view));
            return;
        }
    }

    let feed = get_el("feed");
    let feed_top = dom::get(&dom::call(&feed, "getBoundingClientRect", &[]), "top")
        .as_f64()
        .unwrap_or(0.0);
    let mut anchored: Option<JsValue> = None;
    let articles = runtime::invoke("all", &[JsValue::from_str("#messages article")]);
    if let Ok(Some(iter)) = js_sys::try_iter(&articles) {
        for row in iter.flatten() {
            let bottom = dom::get(&dom::call(&row, "getBoundingClientRect", &[]), "bottom")
                .as_f64()
                .unwrap_or(f64::NAN);
            if bottom > feed_top {
                anchored = Some(row);
                break;
            }
        }
    }
    let top = anchored
        .as_ref()
        .and_then(|row| dom::get(&dom::call(row, "getBoundingClientRect", &[]), "top").as_f64());
    let follow = !prior.is_truthy() && dom::get(view, "following").is_truthy();

    let mut rows: Vec<JsValue> = Vec::new();
    if let Ok(Some(iter)) = js_sys::try_iter(&dom::call(&entries, "values", &[])) {
        for row in iter.flatten() {
            if !js_eq(&dom::get(&row, "seq"), &seq) {
                rows.push(row);
            }
        }
    }
    rows.push(msg.clone());
    rows.sort_by(|a, b| {
        let diff = js_number(&dom::get(a, "seq")) - js_number(&dom::get(b, "seq"));
        if diff < 0.0 {
            std::cmp::Ordering::Less
        } else if diff > 0.0 {
            std::cmp::Ordering::Greater
        } else {
            std::cmp::Ordering::Equal
        }
    });
    let window_size = runtime::read("WINDOW_SIZE")
        .as_f64()
        .unwrap_or(0.0)
        .max(0.0) as usize;
    if !dom::get(view, "older").is_truthy() && rows.len() > window_size {
        dom::set(view, "older", &JsValue::TRUE);
    }
    let start = if window_size == 0 || rows.len() <= window_size {
        0
    } else {
        rows.len() - window_size
    };
    let sliced = js_sys::Array::new_with_length((rows.len() - start) as u32);
    for (idx, row) in rows[start..].iter().enumerate() {
        sliced.set(idx as u32, row.clone());
    }
    let _ = runtime::invoke("renderWindow", &[view.clone(), sliced.into()]);
    if follow {
        let scroll_height = dom::get(&feed, "scrollHeight");
        dom::set(&feed, "scrollTop", &scroll_height);
    } else if let (Some(anchor_top), Some(anchor_row)) = (top, anchored) {
        if let Some(id) = dom::get(&anchor_row, "id")
            .as_string()
            .filter(|s| !s.is_empty())
        {
            let refreshed = get_el(&id);
            if refreshed.is_truthy() {
                let new_top = dom::get(&dom::call(&refreshed, "getBoundingClientRect", &[]), "top")
                    .as_f64()
                    .unwrap_or(anchor_top);
                let cur_scroll = dom::get(&feed, "scrollTop").as_f64().unwrap_or(0.0);
                dom::set(
                    &feed,
                    "scrollTop",
                    &JsValue::from_f64(cur_scroll + (new_top - anchor_top)),
                );
            }
        }
    }
    let feed_box = runtime::invoke("feedBox", &[]);
    dom::set(view, "box", &feed_box);
    let _ = runtime::invoke("syncLatest", std::slice::from_ref(view));
    let mark_view = view.clone();
    spawn_local(run_task(async move {
        let val = runtime::try_invoke("mark", &[mark_view])?;
        await_thenable(val).await
    }));
}

pub(crate) fn apply_delta_person(person: &JsValue) -> Result<(), JsValue> {
    let me = runtime::read("me");
    if !js_eq(&dom::get(person, "id"), &dom::get(&me, "id"))
        || !js_eq(&dom::get(person, "role"), &dom::get(&me, "role"))
        || !js_eq(
            &dom::get(person, "generation"),
            &dom::get(&me, "generation"),
        )
    {
        return Err(js_error("session"));
    }
    schedule_quota_witness(person);
    let _ = runtime::invoke("displayAccount", std::slice::from_ref(person));
    if !runtime::read("controlBusy").is_truthy() {
        bump_global("controlVersion");
        let _ = runtime::invoke("showControl", std::slice::from_ref(person));
    }
    if runtime::invoke("isOwner", &[]).is_truthy()
        && !dom::get(&runtime::read("inbox"), "open").is_truthy()
    {
        let pending = dom::get(person, "pending_count");
        let mgmt = nullish_default(
            &dom::get(person, "management_pending_count"),
            JsValue::from_f64(0.0),
        );
        let _ = runtime::invoke("showBadge", &[pending, mgmt]);
    }
    Ok(())
}

#[wasm_bindgen(js_name = "acceptDeltaRooms")]
pub fn accept_delta_rooms_export(updates: JsValue, replace: JsValue) -> Result<(), JsValue> {
    accept_delta_rooms(&updates, js_bool_default_false(&replace))
}

#[wasm_bindgen(js_name = "isOlderEdit")]
pub fn is_older_edit_export(candidate: JsValue, current: JsValue) -> bool {
    is_older_edit(&candidate, &current)
}

#[wasm_bindgen(js_name = "refreshEditedWindow")]
pub fn refresh_edited_window_export(view: JsValue) -> js_sys::Promise {
    future_to_promise(async move {
        refresh_edited_window_impl(&view).await;
        Ok(JsValue::UNDEFINED)
    })
}

#[wasm_bindgen(js_name = "acceptDeltaMessage")]
pub fn accept_delta_message_export(view: JsValue, msg: JsValue) {
    accept_delta_message(&view, &msg);
}

#[wasm_bindgen(js_name = "applyDeltaPerson")]
pub fn apply_delta_person_export(person: JsValue) -> Result<(), JsValue> {
    apply_delta_person(&person)
}
