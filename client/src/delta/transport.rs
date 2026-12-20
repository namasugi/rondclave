use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{future_to_promise, spawn_local};

use super::expiry::{clear_session_expiry, store_delta_expiry};
use super::rooms::{
    accept_delta_message, accept_delta_rooms, apply_delta_person, refresh_edited_window_impl,
};
use super::timers::{
    clear_named_timeout, clear_peer_timeout, clear_ws_handlers, install_ws_handlers,
    set_named_timeout, set_peer_timeout, TimerSlot,
};
use super::{
    abort_all_requests, await_thenable, bump_global, construct_global, delta_room, dom,
    end_session, get_el, is_delta_admission, is_hex_32, is_safe_integer, is_visible,
    js_bool_default_false, js_eq, js_now, js_number, js_random, nullish_default, run_task, runtime,
    try_call_method, DELTA_HEARTBEAT_MS, DELTA_TIMEOUT_MS, MAX_DELTA_FRAME_LEN, MAX_PENDING_DELTAS,
};

fn is_current_peer(peer: &JsValue) -> bool {
    js_eq(&runtime::read("deltaPeer"), peer)
}

fn purge_retained_state() {
    bump_global("sessionVersion");
    bump_global("syncVersion");
    abort_all_requests();
    let _ = runtime::try_invoke("closeProfileEditor", &[]);
    let _ = dom::call(&runtime::read("roomManagement"), "reset", &[]);
    let rooms = runtime::read("rooms");
    let _ = runtime::invoke("discardAccess", &[rooms, JsValue::TRUE]);
    runtime::write("rooms", &js_sys::Array::new().into());
    runtime::write("roomsRevision", &JsValue::UNDEFINED);
    runtime::write("watchState", &JsValue::UNDEFINED);
    let _ = runtime::invoke("drawRooms", &[]);
}

pub(crate) fn stop_delta(reset: bool) {
    bump_global("deltaAttempt");
    clear_named_timeout(TimerSlot::Retry, "deltaRetry");
    clear_named_timeout(TimerSlot::Scope, "deltaScopeTimer");
    let peer = runtime::read("deltaPeer");
    runtime::write("deltaPeer", &JsValue::UNDEFINED);
    if peer.is_truthy() {
        clear_peer_timeout(TimerSlot::PeerHealth, &peer, "health");
        clear_peer_timeout(TimerSlot::PeerScopeAck, &peer, "scopeAck");
        clear_peer_timeout(TimerSlot::PeerFlush, &peer, "flush");
        let frames = dom::get(&peer, "frames");
        if frames.is_truthy() {
            dom::set(&frames, "length", &JsValue::from_f64(0.0));
        }
        dom::set(&peer, "watch", &JsValue::NULL);
        let socket = dom::get(&peer, "socket");
        if socket.is_truthy() {
            let _ = dom::call(&socket, "close", &[]);
        }
        clear_ws_handlers();
        let abort = dom::get(&peer, "abort");
        if abort.is_truthy() {
            let _ = dom::call(&abort, "abort", &[]);
        }
    }
    if reset {
        clear_session_expiry();
        let _ = runtime::try_invoke("clearRoomPresence", &[runtime::read("active")]);
        clear_named_timeout(TimerSlot::Quota, "deltaQuotaTimer");
        runtime::write("scopeClockRefresh", &JsValue::FALSE);
        runtime::write("overflowFallback", &JsValue::FALSE);
        runtime::write("overflowRoom", &JsValue::UNDEFINED);
        runtime::write("deltaFailures", &JsValue::from_f64(0.0));
    }
}

pub(crate) fn retry_delta(delay: &JsValue) {
    if !is_visible()
        || !runtime::read("deltaEnabled").is_truthy()
        || runtime::read("passkeyRekey").is_truthy()
        || runtime::read("deltaRetry").is_truthy()
        || runtime::read("deltaPeer").is_truthy()
    {
        return;
    }
    let attempt = runtime::read("deltaAttempt");
    let failures = runtime::read("deltaFailures").as_f64().unwrap_or(0.0);
    runtime::write("deltaFailures", &JsValue::from_f64(failures + 1.0));
    let backoff = 30_000.0_f64.min(1_000.0 * 2.0_f64.powf(failures.min(5.0)));
    let wait_ms = if delay.is_null() || delay.is_undefined() {
        backoff + js_random() * 350.0
    } else {
        js_number(delay)
    };
    set_named_timeout(TimerSlot::Retry, "deltaRetry", wait_ms, move || {
        spawn_local(async move {
            retry_delta_tick(attempt).await;
        });
    });
}

async fn retry_delta_tick(attempt: JsValue) {
    runtime::write("deltaRetry", &JsValue::NULL);
    if !is_visible()
        || runtime::read("deltaPeer").is_truthy()
        || !runtime::read("deltaEnabled").is_truthy()
        || runtime::read("passkeyRekey").is_truthy()
        || !js_eq(&attempt, &runtime::read("deltaAttempt"))
    {
        return;
    }
    let expected = runtime::invoke("viewer", &[]);
    let snapshot = runtime::invoke("syncWatch", &[runtime::read("active")]);
    let watch = if snapshot.is_truthy() {
        dom::get(&snapshot, "watch")
    } else {
        JsValue::UNDEFINED
    };
    let req_body = runtime::obj(&[
        ("scope", expected.clone()),
        ("rooms_revision", runtime::read("roomsRevision")),
        ("watch", watch),
    ]);
    match runtime::request("api", &[JsValue::from_str("browser_sync"), req_body]).await {
        Ok(init) => {
            if !js_eq(&attempt, &runtime::read("deltaAttempt"))
                || !is_visible()
                || runtime::read("deltaPeer").is_truthy()
            {
                return;
            }
            let person = dom::get(&init, "person");
            if !js_eq(&dom::get(&person, "id"), &dom::get(&expected, "id"))
                || !js_eq(&dom::get(&person, "role"), &dom::get(&expected, "role"))
            {
                let _ = end_session(false);
                return;
            }
            if !is_safe_integer(&dom::get(&person, "generation")) {
                if js_eq(&attempt, &runtime::read("deltaAttempt")) {
                    retry_delta(&JsValue::UNDEFINED);
                }
                return;
            }
            let live_proto = dom::get(&init, "live_protocol");
            let hinted = runtime::invoke("hintFor", &[live_proto]);
            let next_hint = nullish_default(&hinted, runtime::read("hintTransport"));
            runtime::write("hintTransport", &next_hint);
            let pres = JsValue::from_bool(js_eq(
                &dom::get(&init, "presence_supported"),
                &JsValue::TRUE,
            ));
            runtime::write("presenceSupported", &pres);
            runtime::write("aiSeenSupported", &pres);
            let _ = dom::call(
                &runtime::read("appUpdate"),
                "observe",
                &[dom::get(&person, "web_release")],
            );
            let can_stream = runtime::invoke("canStream", std::slice::from_ref(&init)).is_truthy();
            let overflow = js_eq(&dom::get(&init, "rooms_overflow"), &JsValue::TRUE);
            if !can_stream || overflow || runtime::read("overflowFallback").is_truthy() {
                downgrade_delta_impl(&person, &attempt).await;
                return;
            }
            if !js_eq(
                &dom::get(&person, "generation"),
                &dom::get(&expected, "generation"),
            ) {
                bump_global("sessionVersion");
                bump_global("syncVersion");
                abort_all_requests();
                let _ = dom::call(&runtime::read("roomManagement"), "reset", &[]);
                let rooms = runtime::read("rooms");
                let _ = runtime::invoke("discardAccess", &[rooms, JsValue::TRUE]);
                runtime::write("rooms", &js_sys::Array::new().into());
                runtime::write("roomsRevision", &JsValue::UNDEFINED);
                runtime::write("watchState", &JsValue::UNDEFINED);
                let me = runtime::read("me");
                dom::set(&me, "generation", &dom::get(&person, "generation"));
                let _ = runtime::invoke("drawRooms", &[]);
            }
            store_delta_expiry(&init);
            if dom::get(&person, "push_supported").as_bool().is_some() {
                let me = runtime::read("me");
                let rotated = !js_eq(
                    &dom::get(&me, "push_session"),
                    &dom::get(&person, "push_session"),
                );
                for key in ["push_supported", "push_session", "push_account"] {
                    dom::set(&me, key, &dom::get(&person, key));
                }
                if rotated {
                    let wp = runtime::read("webPush");
                    let _ = dom::call(&wp, "reconcile", &[]);
                }
            }
            let active = runtime::read("active");
            if snapshot.is_truthy()
                && js_eq(&dom::get(&snapshot, "view"), &active)
                && js_eq(
                    &dom::get(&snapshot, "pageVersion"),
                    &runtime::read("pageVersion"),
                )
            {
                let init_watch = dom::get(&init, "watch");
                let archive_closed = dom::get(&active, "archive").is_truthy()
                    && js_eq(
                        &dom::get(&dom::get(&init_watch, "data"), "archive_current"),
                        &JsValue::FALSE,
                    );
                if archive_closed {
                    let _ = runtime::invoke("dropCache", &[]);
                    let _ = runtime::invoke("navigate", &[JsValue::from_str("welcome")]);
                    let msg = JsValue::from_str(&dom::t("room.archiveClosed"));
                    let _ = runtime::invoke("notice", &[msg]);
                } else {
                    match runtime::request("applySyncWatch", &[init_watch, snapshot]).await {
                        Ok(_) => {}
                        Err(_) => {
                            if js_eq(&attempt, &runtime::read("deltaAttempt")) {
                                retry_delta(&JsValue::UNDEFINED);
                            }
                            return;
                        }
                    }
                }
            }
            if js_eq(&attempt, &runtime::read("deltaAttempt"))
                && is_visible()
                && !runtime::read("deltaPeer").is_truthy()
            {
                launch_delta(&init);
            }
        }
        Err(err) => {
            if !js_eq(&attempt, &runtime::read("deltaAttempt")) {
                return;
            }
            let status = dom::get(&err, "status");
            if js_eq(&status, &JsValue::from_f64(404.0))
                || js_eq(&status, &JsValue::from_f64(403.0))
            {
                if let Ok(person) =
                    runtime::request("api", &[JsValue::from_str("chat_whoami")]).await
                {
                    if js_eq(&dom::get(&person, "id"), &dom::get(&expected, "id"))
                        && js_eq(&dom::get(&person, "role"), &dom::get(&expected, "role"))
                    {
                        let next_hint = nullish_default(
                            &dom::get(&person, "hint_transport"),
                            runtime::read("hintTransport"),
                        );
                        runtime::write("hintTransport", &next_hint);
                    }
                    downgrade_delta_impl(&person, &attempt).await;
                    return;
                }
            }
            if js_eq(&attempt, &runtime::read("deltaAttempt")) {
                retry_delta(&JsValue::UNDEFINED);
            }
        }
    }
}

pub(crate) async fn downgrade_delta_impl(person: &JsValue, attempt: &JsValue) {
    if !js_eq(attempt, &runtime::read("deltaAttempt"))
        || !is_visible()
        || !runtime::read("deltaEnabled").is_truthy()
        || !runtime::read("me").is_truthy()
    {
        return;
    }
    let me = runtime::read("me");
    if !js_eq(&dom::get(person, "id"), &dom::get(&me, "id"))
        || !js_eq(&dom::get(person, "role"), &dom::get(&me, "role"))
        || !is_safe_integer(&dom::get(person, "generation"))
    {
        let _ = end_session(false);
        return;
    }
    let desired = nullish_default(&runtime::read("overflowRoom"), delta_room());
    stop_delta(true);
    runtime::write("deltaEnabled", &JsValue::FALSE);
    runtime::write("presenceSupported", &JsValue::FALSE);
    runtime::write("aiSeenSupported", &JsValue::FALSE);
    bump_global("syncVersion");
    let rooms = runtime::read("rooms");
    let _ = runtime::invoke("discardAccess", &[rooms, JsValue::TRUE]);
    runtime::write("rooms", &js_sys::Array::new().into());
    runtime::write("roomsRevision", &JsValue::UNDEFINED);
    runtime::write("watchState", &JsValue::UNDEFINED);
    let _ = runtime::invoke("drawRooms", &[]);
    let session = runtime::read("sessionVersion");
    let _ = runtime::request("run", &[runtime::read("refresh")]).await;
    if runtime::read("me").is_truthy() && !runtime::read("deltaEnabled").is_truthy() {
        let mut target_room = None;
        if js_eq(&session, &runtime::read("sessionVersion")) && !runtime::read("active").is_truthy()
        {
            let rooms_now = runtime::read("rooms");
            if js_sys::Array::is_array(&rooms_now) {
                let arr = rooms_now.unchecked_ref::<js_sys::Array>();
                for idx in 0..arr.length() {
                    let candidate = arr.get(idx);
                    if js_eq(&dom::get(&candidate, "id"), &desired) {
                        target_room = Some(candidate);
                        break;
                    }
                }
            }
        }
        if let Some(room) = target_room {
            run_task(async move {
                let val = runtime::try_invoke("openRoom", &[room])?;
                await_thenable(val).await
            })
            .await;
        }
        let _ = runtime::invoke("connectLive", &[]);
    }
}

pub(crate) fn lose_delta(peer: &JsValue, purge: bool, session: bool, overflow: bool) {
    if !is_current_peer(peer) {
        return;
    }
    if session {
        let _ = end_session(true);
        return;
    }
    stop_delta(false);
    if overflow {
        runtime::write("overflowFallback", &JsValue::TRUE);
        runtime::write("overflowRoom", &delta_room());
    }
    if purge && runtime::read("me").is_truthy() {
        purge_retained_state();
    }
    retry_delta(&JsValue::UNDEFINED);
}

pub(crate) async fn apply_delta_frame_impl(peer: &JsValue, frame: &JsValue) -> Result<(), JsValue> {
    let ftype = dom::get(frame, "type").as_string().unwrap_or_default();
    if ftype == "session" {
        lose_delta(peer, false, true, false);
        return Ok(());
    }
    if ftype == "reset" {
        lose_delta(peer, true, false, false);
        return Ok(());
    }
    let v = dom::get(frame, "value");
    let frame_room = dom::get(frame, "room");
    let active = runtime::read("active");
    let peer_socket = dom::get(peer, "socket");
    let peer_request = dom::get(peer, "request");

    if peer_socket.is_truthy() && matches!(ftype.as_str(), "scope" | "snapshot") {
        let req_id_ok = js_eq(&dom::get(&peer_request, "id"), &dom::get(&v, "request"));
        let req_room_ok = js_eq(&dom::get(&peer_request, "room"), &frame_room);
        let req_view_ok = frame_room.is_null() || js_eq(&dom::get(&peer_request, "view"), &active);
        if !req_id_ok || !req_room_ok || !req_view_ok {
            return Ok(());
        }
    }
    if !peer_socket.is_truthy()
        && ftype == "snapshot"
        && dom::get(&peer_request, "room").is_truthy()
        && !js_eq(&dom::get(&peer_request, "view"), &active)
    {
        return Ok(());
    }
    let me = runtime::read("me");
    if !v.is_truthy() || !js_eq(&dom::get(&v, "generation"), &dom::get(&me, "generation")) {
        lose_delta(peer, true, false, false);
        return Ok(());
    }
    let release = runtime::invoke("releaseFrom", &[dom::get(frame, "release")]);
    if release.is_truthy() {
        let build = dom::get(&release, "build");
        if !js_eq(&dom::get(peer, "release"), &build) {
            dom::set(peer, "release", &build);
            let _ = dom::call(&runtime::read("appUpdate"), "observe", &[release]);
        }
    }
    let v_rooms = dom::get(&v, "rooms");
    if v_rooms.is_truthy() {
        accept_delta_rooms(&v_rooms, true)?;
    }
    let v_room_updates = dom::get(&v, "room_updates");
    if v_room_updates.is_truthy() {
        accept_delta_rooms(&v_room_updates, false)?;
    }
    let v_person = dom::get(&v, "person");
    if v_person.is_truthy() {
        apply_delta_person(&v_person)?;
    }
    let active_now = runtime::read("active");
    if active_now.is_truthy() && dom::get(&active_now, "archive").is_truthy() {
        let archive_state = dom::get(&v, "archive_state");
        if js_eq(
            &dom::get(&archive_state, "room_id"),
            &dom::get(&active_now, "id"),
        ) && !js_eq(
            &dom::get(&archive_state, "version"),
            &dom::get(&dom::get(&active_now, "archive"), "version"),
        ) {
            let _ = runtime::invoke("dropCache", &[]);
            let _ = runtime::invoke("navigate", &[JsValue::from_str("welcome")]);
            let msg = JsValue::from_str(&dom::t("room.archiveClosed"));
            let _ = runtime::invoke("notice", &[msg]);
        }
    }
    let deleted_seq = dom::get(&v, "deleted_seq");
    if is_safe_integer(&deleted_seq) {
        let set = js_sys::Set::new(&JsValue::UNDEFINED);
        set.add(&deleted_seq);
        let _ = runtime::invoke("applyDeletions", &[set.into()]);
    }
    let deleted_agent = dom::get(&v, "deleted_agent");
    if deleted_agent.is_string() {
        let _ = runtime::invoke("applyDeletedAgent", &[deleted_agent]);
        let route = dom::call(&runtime::read("settingsView"), "route", &[]);
        if js_eq(&route, &JsValue::from_str("agents"))
            && runtime::invoke("isOwner", &[]).is_truthy()
        {
            let _ = runtime::try_invoke("loadAgents", &[]);
        }
    }
    if dom::get(&v, "sessions").is_truthy() {
        let route = dom::call(&runtime::read("settingsView"), "route", &[]);
        if js_eq(&route, &JsValue::from_str("settings-security")) {
            let _ = runtime::try_invoke("loadSessions", &[]);
        }
    }

    let view = runtime::read("active");
    if !view.is_truthy()
        || dom::get(&view, "archive").is_truthy()
        || !js_eq(&frame_room, &dom::get(&view, "id"))
    {
        return Ok(());
    }
    let v_watch = dom::get(&v, "watch");
    let peer_watch = dom::get(peer, "watch");
    if v_watch.is_truthy() && js_eq(&dom::get(&peer_watch, "view"), &view) {
        let _ = runtime::request("applySyncWatch", &[v_watch, peer_watch]).await?;
    }
    if !is_current_peer(peer) || !js_eq(&runtime::read("active"), &view) {
        return Ok(());
    }
    let pending_edits = dom::get(&view, "pendingEdits");
    if dom::get(&pending_edits, "size").as_f64().unwrap_or(0.0) > 0.0
        && !dom::get(&view, "pending").is_truthy()
        && dom::get(&view, "loaded").is_truthy()
    {
        let next_view = view.clone();
        spawn_local(async move {
            refresh_edited_window_impl(&next_view).await;
        });
    }
    let v_page = dom::get(&v, "page");
    if v_page.is_truthy() {
        let messages = dom::get(&v_page, "messages");
        let latest = if js_sys::Array::is_array(&messages) {
            let arr = messages.unchecked_ref::<js_sys::Array>();
            if arr.length() > 0 {
                nullish_default(
                    &dom::get(&arr.get(arr.length() - 1), "seq"),
                    JsValue::from_f64(0.0),
                )
            } else {
                JsValue::from_f64(0.0)
            }
        } else {
            JsValue::from_f64(0.0)
        };
        let latest_num = js_number(&latest);
        let view_last = js_number(&dom::get(&view, "last"));
        let can_render = !dom::get(&view, "historical").is_truthy()
            && !dom::get(&view, "newer").is_truthy()
            && !runtime::read("replyAlignment").is_truthy()
            && (!dom::get(&view, "loaded").is_truthy()
                || runtime::invoke("atBottom", &[]).is_truthy());
        if can_render {
            let _ = runtime::invoke("validatePage", &[v_page.clone(), dom::get(&view, "id")]);
            if latest_num > view_last || !dom::get(&view, "loaded").is_truthy() {
                dom::set(&view, "older", &dom::get(&v_page, "has_more"));
                dom::set(&view, "newer", &JsValue::FALSE);
                let _ = runtime::invoke("renderWindow", &[view.clone(), messages]);
                dom::set(&view, "loaded", &JsValue::TRUE);
                let after = dom::get(&view, "afterBaseline");
                if view.is_object() {
                    let _ = js_sys::Reflect::delete_property(
                        view.unchecked_ref::<js_sys::Object>(),
                        &JsValue::from_str("afterBaseline"),
                    );
                }
                if let Some(after_fn) = after.dyn_ref::<js_sys::Function>() {
                    let _ = after_fn.call0(&JsValue::UNDEFINED);
                }
                let feed = get_el("feed");
                let scroll_height = dom::get(&feed, "scrollHeight");
                dom::set(&feed, "scrollTop", &scroll_height);
                let feed_box = runtime::invoke("feedBox", &[]);
                dom::set(&view, "box", &feed_box);
                let _ = runtime::invoke("syncLatest", std::slice::from_ref(&view));
                let mark_view = view.clone();
                spawn_local(run_task(async move {
                    let val = runtime::try_invoke("mark", &[mark_view])?;
                    await_thenable(val).await
                }));
            }
        } else if latest_num > view_last {
            dom::set(&view, "newer", &JsValue::TRUE);
            let newer = get_el("newer");
            dom::set(&newer, "hidden", &JsValue::FALSE);
            let _ = runtime::invoke("syncLatest", std::slice::from_ref(&view));
        }
    }
    let v_people = dom::get(&v, "people");
    if v_people.is_truthy() {
        let _ = runtime::invoke("acceptParticipants", &[v_people, dom::get(&view, "id")]);
    }
    let v_profiles = dom::get(&v, "profiles");
    if js_sys::Array::is_array(&v_profiles) {
        let arr = v_profiles.unchecked_ref::<js_sys::Array>();
        let ids = js_sys::Array::new_with_length(arr.length());
        for idx in 0..arr.length() {
            let p = arr.get(idx);
            let pid = dom::get(&p, "id");
            let avatar = nullish_default(&dom::get(&p, "avatar_version"), JsValue::NULL);
            let _ = runtime::invoke("setProfile", &[pid.clone(), avatar]);
            ids.set(idx, pid);
        }
        let _ = runtime::invoke("syncDisplayNames", &[view.clone(), v_profiles, ids.into()]);
    }
    let v_message = dom::get(&v, "message");
    if v_message.is_truthy() {
        accept_delta_message(&view, &v_message);
    }
    let v_receipts = dom::get(&v, "receipts");
    let v_ai_receipts = dom::get(&v, "ai_receipts");
    if v_receipts.is_truthy() || v_ai_receipts.is_truthy() {
        let _ = runtime::invoke("syncReceiptCounts", &[view, v_receipts, v_ai_receipts]);
    }
    if matches!(ftype.as_str(), "scope" | "snapshot") {
        dom::set(peer, "scoped", &frame_room);
        schedule_delta_scope();
    }
    Ok(())
}

pub(crate) fn flush_delta(peer: &JsValue) {
    let frames = dom::get(peer, "frames");
    let len = dom::get(&frames, "length").as_f64().unwrap_or(0.0);
    if !is_current_peer(peer)
        || !is_visible()
        || dom::get(peer, "resumeProof").is_truthy()
        || dom::get(peer, "flushing").is_truthy()
        || dom::get(peer, "flush").is_truthy()
        || len <= 0.0
    {
        return;
    }
    let owned = peer.clone();
    set_peer_timeout(TimerSlot::PeerFlush, peer, "flush", 32.0, move || {
        spawn_local(async move {
            dom::set(&owned, "flush", &JsValue::NULL);
            if !is_current_peer(&owned) || !is_visible() {
                return;
            }
            let active = runtime::read("active");
            let reacting_size = dom::get(&dom::get(&active, "reacting"), "size")
                .as_f64()
                .unwrap_or(0.0);
            if dom::get(&active, "loading").is_truthy()
                || dom::get(&active, "pending").is_truthy()
                || reacting_size > 0.0
            {
                flush_delta(&owned);
                return;
            }
            dom::set(&owned, "flushing", &JsValue::TRUE);
            let mut failed = false;
            while is_current_peer(&owned) && is_visible() {
                let q = dom::get(&owned, "frames");
                if dom::get(&q, "length").as_f64().unwrap_or(0.0) <= 0.0 {
                    break;
                }
                let frame = dom::call(&q, "shift", &[]);
                if apply_delta_frame_impl(&owned, &frame).await.is_err() {
                    failed = true;
                    break;
                }
            }
            if failed {
                lose_delta(&owned, false, false, false);
            }
            dom::set(&owned, "flushing", &JsValue::FALSE);
            flush_delta(&owned);
        });
    });
}

pub(crate) fn receive_delta(peer: &JsValue, raw: &JsValue) {
    if !is_current_peer(peer) {
        return;
    }
    let Some(raw_str) = raw.as_string() else {
        lose_delta(peer, false, false, false);
        return;
    };
    if raw_str.encode_utf16().count() > MAX_DELTA_FRAME_LEN {
        lose_delta(peer, false, false, false);
        return;
    }
    dom::set(peer, "last", &JsValue::from_f64(js_now()));
    if raw_str == "rclv-delta-pong/v3" {
        dom::set(peer, "resumeProof", &JsValue::FALSE);
        dom::set(peer, "awaitingPong", &JsValue::FALSE);
        schedule_delta_health(peer, false);
        flush_delta(peer);
        return;
    }
    let Ok(frame) = js_sys::JSON::parse(&raw_str) else {
        lose_delta(peer, false, false, false);
        return;
    };
    let ftype = dom::get(&frame, "type").as_string().unwrap_or_default();
    if ftype == "presence" {
        if dom::get(peer, "presence").is_truthy() {
            let _ = runtime::invoke("applyPresenceFrame", &[frame]);
        }
        return;
    }
    let room = dom::get(&frame, "room");
    let room_ok = room.is_null() || room.as_string().map(|s| is_hex_32(&s)).unwrap_or(false);
    let cursor = dom::get(&frame, "cursor").as_f64();
    let peer_cursor = dom::get(peer, "cursor").as_f64().unwrap_or(f64::NAN);
    let type_ok = matches!(
        ftype.as_str(),
        "snapshot" | "scope" | "delta" | "reset" | "session" | "overflow"
    );
    let first_ok = peer_cursor != 0.0 || matches!(ftype.as_str(), "snapshot" | "overflow");
    if !frame.is_truthy() || !type_ok || !room_ok || cursor != Some(peer_cursor + 1.0) || !first_ok
    {
        lose_delta(peer, false, false, false);
        return;
    }
    let next_cursor = peer_cursor + 1.0;
    dom::set(peer, "cursor", &JsValue::from_f64(next_cursor));
    if ftype == "overflow" {
        lose_delta(peer, true, false, true);
        return;
    }
    if ftype == "session" {
        lose_delta(peer, false, true, false);
        return;
    }
    if ftype == "reset" {
        lose_delta(peer, true, false, false);
        return;
    }
    if dom::get(peer, "socket").is_truthy() && matches!(ftype.as_str(), "scope" | "snapshot") {
        let req = dom::get(peer, "request");
        let val = dom::get(&frame, "value");
        let matches_scope = js_eq(&dom::get(&req, "id"), &dom::get(&val, "request"))
            && js_eq(&dom::get(&req, "room"), &room);
        if ftype == "snapshot" && !matches_scope {
            lose_delta(peer, false, false, false);
            return;
        }
        if matches_scope {
            clear_peer_timeout(TimerSlot::PeerScopeAck, peer, "scopeAck");
        }
    }
    if next_cursor == 1.0 {
        runtime::write("deltaFailures", &JsValue::from_f64(0.0));
        dom::set(peer, "scoped", &room);
    }
    let frames = dom::get(peer, "frames");
    if dom::get(&frames, "length").as_f64().unwrap_or(0.0) >= MAX_PENDING_DELTAS as f64 {
        lose_delta(peer, false, false, false);
        return;
    }
    let _ = dom::call(&frames, "push", &[frame]);
    if !dom::get(peer, "awaitingPong").is_truthy() {
        schedule_delta_health(peer, false);
    }
    flush_delta(peer);
    if next_cursor == 1.0 {
        schedule_delta_scope();
    }
}

pub(crate) fn schedule_delta_health(peer: &JsValue, probe: bool) {
    if !is_current_peer(peer) {
        return;
    }
    clear_peer_timeout(TimerSlot::PeerHealth, peer, "health");
    if !is_visible() {
        return;
    }
    let socket = dom::get(peer, "socket");
    let ws_open = dom::get(&runtime::read("WebSocket"), "OPEN")
        .as_f64()
        .unwrap_or(1.0);
    let cursor = dom::get(peer, "cursor").as_f64().unwrap_or(0.0);
    if probe
        && socket.is_truthy()
        && dom::get(&socket, "readyState").as_f64() == Some(ws_open)
        && cursor > 0.0
    {
        if dom::get(peer, "awaitingPong").is_truthy() {
            lose_delta(peer, false, false, false);
            return;
        }
        dom::set(peer, "awaitingPong", &JsValue::TRUE);
        if try_call_method(&socket, "send", &[JsValue::from_str("rclv-delta-ping/v3")]).is_err() {
            lose_delta(peer, false, false, false);
            return;
        }
        let owned = peer.clone();
        set_peer_timeout(
            TimerSlot::PeerHealth,
            peer,
            "health",
            DELTA_TIMEOUT_MS,
            move || {
                if dom::get(&owned, "awaitingPong").is_truthy() {
                    lose_delta(&owned, false, false, false);
                }
            },
        );
        return;
    }
    let max = if socket.is_truthy() {
        DELTA_HEARTBEAT_MS
    } else {
        40_000.0
    };
    let elapsed = js_now() - dom::get(peer, "last").as_f64().unwrap_or(0.0);
    if !socket.is_truthy() && elapsed > max {
        lose_delta(peer, false, false, false);
        return;
    }
    let delay = if cursor == 0.0 {
        DELTA_TIMEOUT_MS
    } else {
        100.0_f64.max(max - elapsed)
    };
    let owned = peer.clone();
    set_peer_timeout(TimerSlot::PeerHealth, peer, "health", delay, move || {
        if dom::get(&owned, "cursor").as_f64().unwrap_or(0.0) == 0.0 {
            lose_delta(&owned, false, false, false);
            return;
        }
        if dom::get(&owned, "socket").is_truthy() {
            schedule_delta_health(&owned, true);
        } else if js_now() - dom::get(&owned, "last").as_f64().unwrap_or(0.0) >= max {
            lose_delta(&owned, false, false, false);
        } else {
            schedule_delta_health(&owned, false);
        }
    });
}

pub(crate) fn new_delta_peer() -> JsValue {
    runtime::obj(&[
        ("cursor", JsValue::from_f64(0.0)),
        ("frames", js_sys::Array::new().into()),
        ("scoped", JsValue::NULL),
        ("last", JsValue::from_f64(js_now())),
        ("next", JsValue::from_f64(0.0)),
        ("presence", runtime::read("presenceSupported")),
    ])
}

pub(crate) fn launch_delta(init: &JsValue) {
    if !runtime::read("deltaEnabled").is_truthy()
        || !is_visible()
        || runtime::read("passkeyRekey").is_truthy()
        || runtime::read("deltaPeer").is_truthy()
    {
        return;
    }
    let proto = dom::get(init, "live_protocol")
        .as_string()
        .unwrap_or_default();
    if proto == "3-sse" {
        let room = delta_room();
        spawn_local(async move {
            launch_native_delta_impl(&room).await;
        });
        return;
    }
    if proto != "3-ws" {
        return;
    }
    let admission = dom::get(init, "live_admission")
        .as_string()
        .unwrap_or_default();
    let window_ws = dom::get(&runtime::read("window"), "WebSocket");
    if !is_delta_admission(&admission) || !window_ws.is_truthy() {
        let person = dom::get(init, "person");
        let attempt = runtime::read("deltaAttempt");
        spawn_local(async move {
            downgrade_delta_impl(&person, &attempt).await;
        });
        return;
    }
    let peer = new_delta_peer();
    let location = runtime::read("location");
    let scheme = if dom::get(&location, "protocol").as_string().as_deref() == Some("https:") {
        "wss://"
    } else {
        "ws://"
    };
    let host = dom::get(&location, "host").as_string().unwrap_or_default();
    let url = format!("{scheme}{host}/ws/live");
    let protocols = js_sys::Array::of2(
        &JsValue::from_str("rclv-delta-v3"),
        &JsValue::from_str(&admission),
    );
    let socket = match construct_global("WebSocket", &[JsValue::from_str(&url), protocols.into()]) {
        Ok(sock) => sock,
        Err(_) => {
            retry_delta(&JsValue::UNDEFINED);
            return;
        }
    };
    dom::set(&peer, "socket", &socket);
    runtime::write("deltaPeer", &peer);

    let p_open = peer.clone();
    let p_msg = peer.clone();
    let p_close = peer.clone();
    let p_err = peer.clone();
    install_ws_handlers(
        &socket,
        move || {
            if is_current_peer(&p_open) {
                let room = delta_room();
                let view = if room.is_truthy() {
                    runtime::read("active")
                } else {
                    JsValue::NULL
                };
                send_delta_scope(&p_open, &room, &view);
            }
        },
        move |event| {
            receive_delta(&p_msg, &dom::get(&event, "data"));
        },
        move |event| {
            let code = dom::get(&event, "code").as_f64().unwrap_or(0.0);
            let purge = code == 4002.0 || code == 4003.0;
            let session = code == 4001.0;
            let overflow = code == 4003.0;
            lose_delta(&p_close, purge, session, overflow);
        },
        move || {
            lose_delta(&p_err, false, false, false);
        },
    );
    schedule_delta_health(&peer, false);
}

pub(crate) async fn launch_native_delta_impl(room: &JsValue) {
    if !runtime::read("deltaEnabled").is_truthy()
        || !is_visible()
        || runtime::read("passkeyRekey").is_truthy()
    {
        return;
    }
    let peer = new_delta_peer();
    let Ok(abort) = construct_global("AbortController", &[]) else {
        return;
    };
    let view = runtime::read("active");
    dom::set(&peer, "abort", &abort);
    let req_view = if room.is_truthy() {
        view.clone()
    } else {
        JsValue::NULL
    };
    dom::set(
        &peer,
        "request",
        &runtime::obj(&[("room", room.clone()), ("view", req_view)]),
    );
    let watch = if room.is_truthy() {
        runtime::invoke("syncWatch", &[view])
    } else {
        JsValue::NULL
    };
    dom::set(&peer, "watch", &watch);
    runtime::write("deltaPeer", &peer);
    schedule_delta_health(&peer, false);

    let headers = runtime::obj(&[("Content-Type", JsValue::from_str("application/json"))]);
    let screen_key = runtime::read("screenKey");
    if screen_key.is_truthy() {
        dom::set(&headers, "X-Rondclave-Screen", &screen_key);
    }

    let early_return: bool = async {
        let watch_payload = if watch.is_truthy() {
            dom::get(&watch, "watch")
        } else {
            JsValue::UNDEFINED
        };
        let body = runtime::obj(&[("room", room.clone()), ("watch", watch_payload)]);
        if dom::get(&peer, "presence").is_truthy() {
            dom::set(&body, "presence", &JsValue::TRUE);
        }
        let body_str = match js_sys::JSON::stringify(&body) {
            Ok(s) => s.into(),
            Err(_) => return false,
        };
        let init = runtime::obj(&[
            ("method", JsValue::from_str("POST")),
            ("credentials", JsValue::from_str("same-origin")),
            ("headers", headers),
            ("cache", JsValue::from_str("no-store")),
            ("redirect", JsValue::from_str("error")),
            ("signal", dom::get(&abort, "signal")),
            ("body", body_str),
        ]);
        let res = match runtime::request("fetch", &[JsValue::from_str("/events/live"), init]).await
        {
            Ok(r) => r,
            Err(_) => return false,
        };
        if !is_current_peer(&peer) {
            return true;
        }
        let status = dom::get(&res, "status").as_f64().unwrap_or(0.0);
        if status == 401.0 {
            lose_delta(&peer, false, true, false);
            return true;
        }
        if status == 413.0 {
            lose_delta(&peer, true, false, true);
            return true;
        }
        if status == 409.0 || status == 403.0 || status == 404.0 {
            lose_delta(&peer, status == 409.0, false, false);
            return true;
        }
        let content_type = dom::call(
            &dom::get(&res, "headers"),
            "get",
            &[JsValue::from_str("Content-Type")],
        )
        .as_string();
        let body_stream = dom::get(&res, "body");
        if !dom::get(&res, "ok").is_truthy()
            || content_type.as_deref() != Some("text/event-stream")
            || !body_stream.is_truthy()
        {
            lose_delta(&peer, false, false, false);
            return true;
        }
        let reader = match try_call_method(&body_stream, "getReader", &[]) {
            Ok(r) => r,
            Err(_) => return false,
        };
        let decoder = match construct_global(
            "TextDecoder",
            &[
                JsValue::from_str("utf-8"),
                runtime::obj(&[("fatal", JsValue::TRUE)]),
            ],
        ) {
            Ok(d) => d,
            Err(_) => {
                let cancel = dom::call(&reader, "cancel", &[]);
                let _ = await_thenable(cancel).await;
                return false;
            }
        };
        let mut buffer = String::new();
        let mut aborted_early = false;
        while is_current_peer(&peer) {
            let chunk = match try_call_method(&reader, "read", &[]) {
                Ok(p) => match await_thenable(p).await {
                    Ok(c) => c,
                    Err(_) => break,
                },
                Err(_) => break,
            };
            if dom::get(&chunk, "done").is_truthy() {
                break;
            }
            let value = dom::get(&chunk, "value");
            let decoded = match try_call_method(
                &decoder,
                "decode",
                &[value, runtime::obj(&[("stream", JsValue::TRUE)])],
            ) {
                Ok(s) => match s.as_string() {
                    Some(text) => text,
                    None => break,
                },
                Err(_) => break,
            };
            buffer.push_str(&decoded);
            let mut stream_err = false;
            while let Some(end) = buffer.find("\n\n") {
                let event = buffer[..end].to_string();
                buffer.drain(..end + 2);
                if !event.starts_with("data: ") || event.contains('\n') {
                    stream_err = true;
                    break;
                }
                let payload = JsValue::from_str(&event[6..]);
                receive_delta(&peer, &payload);
                if !is_current_peer(&peer) {
                    aborted_early = true;
                    break;
                }
            }
            if aborted_early || stream_err || buffer.encode_utf16().count() > MAX_DELTA_FRAME_LEN {
                break;
            }
        }
        let cancel = dom::call(&reader, "cancel", &[]);
        let _ = await_thenable(cancel).await;
        aborted_early
    }
    .await;

    if !early_return {
        lose_delta(&peer, false, false, false);
    }
}

pub(crate) fn schedule_delta_scope() {
    clear_named_timeout(TimerSlot::Scope, "deltaScopeTimer");
    set_named_timeout(TimerSlot::Scope, "deltaScopeTimer", 0.0, || {
        runtime::write("deltaScopeTimer", &JsValue::NULL);
        let peer = runtime::read("deltaPeer");
        let room = delta_room();
        let view = if room.is_truthy() {
            runtime::read("active")
        } else {
            JsValue::NULL
        };
        if !peer.is_truthy() || !dom::get(&peer, "cursor").is_truthy() || !is_visible() {
            return;
        }
        let refresh = runtime::read("scopeClockRefresh").is_truthy();
        let req = dom::get(&peer, "request");
        let already_matches = if req.is_truthy() {
            js_eq(&dom::get(&req, "room"), &room) && js_eq(&dom::get(&req, "view"), &view)
        } else {
            js_eq(&dom::get(&peer, "scoped"), &room)
        };
        if !refresh && already_matches {
            return;
        }
        runtime::write("scopeClockRefresh", &JsValue::FALSE);
        if !dom::get(&peer, "socket").is_truthy() {
            stop_delta(false);
            spawn_local(async move {
                launch_native_delta_impl(&room).await;
            });
            return;
        }
        send_delta_scope(&peer, &room, &view);
    });
}

pub(crate) fn send_delta_scope(peer: &JsValue, room: &JsValue, view: &JsValue) {
    let next = dom::get(peer, "next").as_f64().unwrap_or(0.0) + 1.0;
    let request = JsValue::from_f64(next);
    dom::set(peer, "next", &request);
    dom::set(
        peer,
        "request",
        &runtime::obj(&[
            ("id", request.clone()),
            ("room", room.clone()),
            ("view", view.clone()),
        ]),
    );
    let watch = if room.is_truthy() {
        runtime::invoke("syncWatch", std::slice::from_ref(view))
    } else {
        JsValue::NULL
    };
    dom::set(peer, "watch", &watch);
    let socket = dom::get(peer, "socket");
    let send_res: Result<(), JsValue> = (|| {
        let watch_payload = if watch.is_truthy() {
            dom::get(&watch, "watch")
        } else {
            JsValue::UNDEFINED
        };
        let msg = runtime::obj(&[
            ("type", JsValue::from_str("scope")),
            ("request", request.clone()),
            ("room", room.clone()),
            ("watch", watch_payload),
        ]);
        if dom::get(peer, "presence").is_truthy() {
            dom::set(&msg, "presence", &JsValue::TRUE);
        }
        let encoded = js_sys::JSON::stringify(&msg)?;
        let _ = try_call_method(&socket, "send", &[encoded.into()])?;
        Ok(())
    })();
    if send_res.is_err() {
        lose_delta(peer, false, false, false);
        return;
    }
    let owned = peer.clone();
    set_peer_timeout(
        TimerSlot::PeerScopeAck,
        peer,
        "scopeAck",
        DELTA_TIMEOUT_MS,
        move || {
            let cur_req = dom::get(&owned, "request");
            if is_current_peer(&owned) && js_eq(&dom::get(&cur_req, "id"), &request) {
                lose_delta(&owned, false, false, false);
            }
        },
    );
}

pub(crate) fn resume_delta() {
    let peer = runtime::read("deltaPeer");
    if !is_visible() {
        if peer.is_truthy() {
            clear_peer_timeout(TimerSlot::PeerHealth, &peer, "health");
            dom::set(&peer, "awaitingPong", &JsValue::FALSE);
            let proof = dom::get(&peer, "socket").is_truthy()
                && dom::get(&peer, "cursor").as_f64().unwrap_or(0.0) > 0.0;
            dom::set(&peer, "resumeProof", &JsValue::from_bool(proof));
        }
        return;
    }
    if !peer.is_truthy() {
        retry_delta(&JsValue::from_f64(0.0));
        return;
    }
    if !dom::get(&peer, "awaitingPong").is_truthy() {
        let probe = dom::get(&peer, "socket").is_truthy();
        schedule_delta_health(&peer, probe);
    }
    flush_delta(&peer);
    schedule_delta_scope();
}

#[wasm_bindgen(js_name = "stopDelta")]
pub fn stop_delta_export(reset: JsValue) {
    stop_delta(js_bool_default_false(&reset));
}

#[wasm_bindgen(js_name = "retryDelta")]
pub fn retry_delta_export(delay: JsValue) {
    retry_delta(&delay);
}

#[wasm_bindgen(js_name = "downgradeDelta")]
pub fn downgrade_delta_export(person: JsValue, attempt: JsValue) -> js_sys::Promise {
    future_to_promise(async move {
        downgrade_delta_impl(&person, &attempt).await;
        Ok(JsValue::UNDEFINED)
    })
}

#[wasm_bindgen(js_name = "loseDelta")]
pub fn lose_delta_export(peer: JsValue, options: JsValue) -> Result<(), JsValue> {
    if options.is_null() {
        return Err(js_sys::TypeError::new("Cannot destructure property 'purge' of 'null'").into());
    }
    let (purge, session, overflow) = if options.is_undefined() {
        (false, false, false)
    } else {
        (
            dom::get(&options, "purge").is_truthy(),
            dom::get(&options, "session").is_truthy(),
            dom::get(&options, "overflow").is_truthy(),
        )
    };
    lose_delta(&peer, purge, session, overflow);
    Ok(())
}

#[wasm_bindgen(js_name = "applyDeltaFrame")]
pub fn apply_delta_frame_export(peer: JsValue, frame: JsValue) -> js_sys::Promise {
    future_to_promise(async move {
        apply_delta_frame_impl(&peer, &frame).await?;
        Ok(JsValue::UNDEFINED)
    })
}

#[wasm_bindgen(js_name = "flushDelta")]
pub fn flush_delta_export(peer: JsValue) {
    flush_delta(&peer);
}

#[wasm_bindgen(js_name = "receiveDelta")]
pub fn receive_delta_export(peer: JsValue, raw: JsValue) {
    receive_delta(&peer, &raw);
}

#[wasm_bindgen(js_name = "scheduleDeltaHealth")]
pub fn schedule_delta_health_export(peer: JsValue, probe: JsValue) {
    schedule_delta_health(&peer, js_bool_default_false(&probe));
}

#[wasm_bindgen(js_name = "newDeltaPeer")]
pub fn new_delta_peer_export() -> JsValue {
    new_delta_peer()
}

#[wasm_bindgen(js_name = "launchDelta")]
pub fn launch_delta_export(init: JsValue) {
    launch_delta(&init);
}

#[wasm_bindgen(js_name = "launchNativeDelta")]
pub fn launch_native_delta_export(room: JsValue) -> js_sys::Promise {
    future_to_promise(async move {
        launch_native_delta_impl(&room).await;
        Ok(JsValue::UNDEFINED)
    })
}

#[wasm_bindgen(js_name = "scheduleDeltaScope")]
pub fn schedule_delta_scope_export() {
    schedule_delta_scope();
}

#[wasm_bindgen(js_name = "sendDeltaScope")]
pub fn send_delta_scope_export(peer: JsValue, room: JsValue, view: JsValue) {
    send_delta_scope(&peer, &room, &view);
}

#[wasm_bindgen(js_name = "resumeDelta")]
pub fn resume_delta_export() {
    resume_delta();
}
