use std::cell::RefCell;

use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlElement, MediaQueryList, Node};

use crate::dom::{call, get, set, t};
use crate::runtime::{invoke, obj, read, request, try_invoke, write};

use super::{
    assign_obj, call_method_async, doc, end_session_explain, end_session_plain,
    end_session_with_key, err_code, err_status, id_el, is_nullish, is_owner, is_strict_true,
    is_truthy, run_async, same_js, same_session, set_disabled, set_hidden, set_onclick, window,
};

thread_local! {
    static INVALIDATE_CB: RefCell<Option<Closure<dyn FnMut()>>> = const { RefCell::new(None) };
}

fn is_valid_role(person: &JsValue) -> bool {
    if is_nullish(person) {
        return false;
    }
    matches!(
        get(person, "role").as_string().as_deref(),
        Some("owner" | "member")
    )
}

fn is_passkey_rejection(err: &JsValue) -> bool {
    let Some(status) = err_status(err) else {
        return false;
    };
    let Some(code) = err_code(err) else {
        return false;
    };
    match status as i32 {
        400 if status == 400.0 => matches!(code.as_str(), "INVALID_INPUT" | "TOO_LONG"),
        401 if status == 401.0 => code == "UNAUTHORIZED",
        403 if status == 403.0 => matches!(code.as_str(), "FORBIDDEN" | "REAUTH_REQUIRED"),
        409 if status == 409.0 => code == "CONFLICT",
        429 if status == 429.0 => code == "RATE_LIMITED",
        _ => false,
    }
}

fn replace_identity_avatar(me_id: &JsValue) -> Result<(), JsValue> {
    let identity = id_el("identity");
    if let Ok(Some(avatar)) = identity.query_selector(".avatar") {
        let node = try_invoke("portrait", std::slice::from_ref(me_id))?;
        if let Some(el) = node.dyn_ref::<Node>() {
            avatar.replace_with_with_node_1(el)?;
        }
    }
    let current = id_el("avatar-current");
    let node = try_invoke("portrait", std::slice::from_ref(me_id))?;
    if let Some(el) = node.dyn_ref::<Node>() {
        current.replace_children_with_node_1(el);
    }
    Ok(())
}

fn scrub_update_room_state() {
    let Ok(history) = window().history() else {
        return;
    };
    let Ok(previous) = history.state() else {
        return;
    };
    if is_nullish(&previous) || !is_truthy(&get(&previous, "rclvUpdateRoom")) {
        return;
    }
    let next = js_sys::Object::new();
    assign_obj(&next, &previous);
    let _ = js_sys::Reflect::delete_property(next.as_ref(), &JsValue::from_str("rclvUpdateRoom"));
    let _ = js_sys::Reflect::delete_property(next.as_ref(), &JsValue::from_str("until"));
    let payload: JsValue = if js_sys::Object::keys(&next).length() > 0 {
        next.into()
    } else {
        JsValue::NULL
    };
    let _ = history.replace_state(&payload, "");
}

pub(crate) async fn start_inner() -> Result<JsValue, JsValue> {
    if is_truthy(&read("lockEnabled")) && (!is_truthy(&read("screenKey")) || doc().hidden()) {
        return Ok(invoke("leaveScreen", &[]));
    }
    invoke("renderLock", &[]);
    let session = read("sessionVersion");
    set_disabled(&id_el("passkey-login"), true);

    let outcome: Result<(), JsValue> = async {
        let first;
        let person;
        match request("api", &[JsValue::from_str("browser_sync")]).await {
            Ok(sync) => {
                if is_nullish(&sync) {
                    return Err(js_sys::TypeError::new(
                        "Cannot read properties of null/undefined (reading 'person')",
                    )
                    .into());
                }
                person = get(&sync, "person");
                first = sync;
            }
            Err(err) => {
                let status = err_status(&err);
                if status != Some(404.0) && status != Some(403.0) {
                    return Err(err);
                }
                first = JsValue::UNDEFINED;
                person = request("api", &[JsValue::from_str("chat_whoami")]).await?;
            }
        }
        if !same_session(&session) {
            return Ok(());
        }
        if !is_valid_role(&person) || !is_truthy(&get(&person, "id")) {
            return Err(js_sys::Error::new("session").into());
        }

        write("me", &person);

        let hint = if is_nullish(&first) {
            JsValue::UNDEFINED
        } else {
            try_invoke("hintFor", &[get(&first, "live_protocol")])?
        };
        let hint_transport = if !is_nullish(&hint) {
            hint
        } else {
            get(&person, "hint_transport")
        };
        write("hintTransport", &hint_transport);

        let presence = JsValue::from_bool(is_strict_true(&get(&first, "presence_supported")));
        write("presenceSupported", &presence);
        write("aiSeenSupported", &presence);

        let delta = is_truthy(&try_invoke("canStream", std::slice::from_ref(&first))?)
            && get(&first, "rooms_overflow").as_bool() != Some(true);
        write("deltaEnabled", &JsValue::from_bool(delta));

        if is_truthy(&first) && delta {
            try_invoke("storeDeltaExpiry", std::slice::from_ref(&first))?;
            try_invoke("scheduleQuotaWitness", std::slice::from_ref(&person))?;
        }

        let wp = read("webPush");
        let _ = call(&wp, "reconcile", &[]);

        try_invoke("showControl", std::slice::from_ref(&person))?;
        let owner = is_owner();
        let pending_count = if owner {
            get(&person, "pending_count")
        } else {
            JsValue::from_f64(0.0)
        };
        let mgmt_count = if owner {
            let raw = get(&person, "management_pending_count");
            if is_nullish(&raw) {
                JsValue::from_f64(0.0)
            } else {
                raw
            }
        } else {
            JsValue::from_f64(0.0)
        };
        try_invoke("showBadge", &[pending_count, mgmt_count])?;

        let app_update = read("appUpdate");
        let _ = call(&app_update, "observe", &[get(&person, "web_release")]);

        let app_el = id_el("app");
        if let Some(role) = get(&person, "role").as_string() {
            if let Some(html) = app_el.dyn_ref::<HtmlElement>() {
                let _ = html.dataset().set("role", &role);
            } else {
                let _ = app_el.set_attribute("data-role", &role);
            }
        }

        if let Ok(nodes) = doc().query_selector_all("[data-owner]") {
            let len = nodes.length();
            for i in 0..len {
                if let Some(node) = nodes.get(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                    set_hidden(&node, !owner);
                }
            }
        }

        let me_val = read("me");
        let me_id = get(&me_val, "id");
        replace_identity_avatar(&me_id)?;
        let avatar_version = {
            let raw = get(&me_val, "avatar_version");
            if is_nullish(&raw) {
                JsValue::NULL
            } else {
                raw
            }
        };
        try_invoke("setProfile", &[me_id, avatar_version])?;
        try_invoke("displayAccount", std::slice::from_ref(&person))?;
        try_invoke("navigate", &[JsValue::from_str("welcome")])?;
        set_disabled(&id_el("control"), !owner);
        set_hidden(&id_el("gate"), true);
        set_hidden(&app_el, false);

        let phone = read("phone");
        let phone_matches = phone
            .dyn_ref::<MediaQueryList>()
            .map(|m| m.matches())
            .unwrap_or_else(|| is_truthy(&get(&phone, "matches")));
        if phone_matches {
            let drawer = read("roomDrawer");
            let _ = call(&drawer, "initial", &[]);
        }

        let has_rooms = is_truthy(&first) && is_truthy(&get(&first, "rooms"));
        let overflow = get(&first, "rooms_overflow");
        if has_rooms && !is_truthy(&overflow) {
            try_invoke("acceptDeltaRooms", &[get(&first, "rooms"), JsValue::TRUE])?;
            write("roomsRevision", &get(&first, "rooms_revision"));
        } else if is_truthy(&first) && overflow.as_bool() == Some(true) {
            let viewer = try_invoke("viewer", &[])?;
            let room_list = request(
                "api",
                &[
                    JsValue::from_str("chat_list_rooms"),
                    obj(&[("viewer", viewer)]),
                ],
            )
            .await?;
            if !same_session(&session) || !is_truthy(&read("me")) {
                return Ok(());
            }
            try_invoke("acceptDeltaRooms", &[room_list, JsValue::TRUE])?;
        } else {
            let refresh_fn = read("refresh");
            request("run", &[refresh_fn]).await?;
        }

        if !same_session(&session) || !is_truthy(&read("me")) {
            return Ok(());
        }

        scrub_update_room_state();

        let target = read("reopen");
        write("reopen", &JsValue::UNDEFINED);
        if is_truthy(&target) {
            let open_fn = get(&target, "open");
            request("run", &[open_fn]).await?;
        }

        call_method_async(&read("webPush"), "resolve", &[]).await?;
        if is_truthy(&read("deltaEnabled")) {
            try_invoke("launchDelta", &[first])?;
        } else {
            try_invoke("connectLive", &[])?;
        }
        Ok(())
    }
    .await;

    if let Err(err) = outcome {
        if same_session(&session) {
            if err_status(&err) == Some(401.0) || err_code(&err).as_deref() == Some("UNAUTHORIZED")
            {
                end_session_plain();
            } else {
                end_session_explain(err);
            }
        }
    }
    Ok(JsValue::UNDEFINED)
}

pub(crate) async fn passkey_request_inner(
    op: JsValue,
    args: JsValue,
    mode: JsValue,
) -> Result<JsValue, JsValue> {
    let op_str = op.as_string().unwrap_or_default();
    let mode_str = mode.as_string().unwrap_or_default();
    let path = format!("/auth/{op_str}");
    let check_session = op_str == "finish" && (mode_str == "add" || mode_str == "confirm_add");

    let send = |rekey: JsValue| {
        let opts = obj(&[
            ("checkSessionOnDenied", JsValue::from_bool(check_session)),
            ("rekey", rekey),
        ]);
        let path = path.clone();
        let args = args.clone();
        async move { request("request", &[JsValue::from_str(&path), args, opts]).await }
    };

    if op_str != "finish"
        || mode_str != "add"
        || !is_truthy(&read("deltaEnabled"))
        || !is_truthy(&read("me"))
    {
        return send(JsValue::UNDEFINED).await;
    }

    let rotation: JsValue = js_sys::Object::new().into();
    write("passkeyRekey", &rotation);
    let next_epoch = read("passkeyEpoch").as_f64().unwrap_or(0.0) + 1.0;
    write("passkeyEpoch", &JsValue::from_f64(next_epoch));
    let _ = try_invoke("stopDelta", &[]);
    let _ = try_invoke("dropCache", &[]);

    let res = match send(rotation.clone()).await {
        Ok(result) => {
            if get(&result, "status").as_string().as_deref() != Some("signed_in") {
                let err: JsValue = js_sys::Error::new("rekey").into();
                if same_js(&read("passkeyRekey"), &rotation) && !is_passkey_rejection(&err) {
                    end_session_with_key("auth.resultUnconfirmed");
                }
                Err(err)
            } else {
                Ok(result)
            }
        }
        Err(error) => {
            if same_js(&read("passkeyRekey"), &rotation) && !is_passkey_rejection(&error) {
                end_session_with_key("auth.resultUnconfirmed");
            }
            Err(error)
        }
    };

    if same_js(&read("passkeyRekey"), &rotation) {
        write("passkeyRekey", &JsValue::UNDEFINED);
        let _ = try_invoke("retryDelta", &[JsValue::from_f64(0.0)]);
    }

    res
}

pub(crate) fn create_auth_inner() -> JsValue {
    let auth_view = read("authView");
    let settings_view = read("settingsView");
    let labels = js_sys::Object::new();
    assign_obj(&labels, &auth_view);
    set(
        labels.as_ref(),
        "passkey",
        &get(&settings_view, "passkeyLabel"),
    );
    set(
        labels.as_ref(),
        "passkeyStatus",
        &get(&settings_view, "keyStatus"),
    );

    let invalidate = Closure::wrap(Box::new(|| {
        write("reopen", &JsValue::UNDEFINED);
        if is_truthy(&read("me")) {
            end_session_with_key("auth.changedElsewhere");
        }
    }) as Box<dyn FnMut()>);
    let invalidate_val = invalidate.as_ref().clone();
    INVALIDATE_CB.with(|slot| {
        *slot.borrow_mut() = Some(invalidate);
    });

    let opts = obj(&[
        ("locale", read("locale")),
        ("labels", labels.into()),
        ("$", read("$")),
        ("icon", read("icon")),
        ("explain", read("explain")),
        ("request", read("passkeyRequest")),
        ("start", read("start")),
        ("loadKeys", read("loadKeys")),
        ("invalidate", invalidate_val),
    ]);
    invoke("bindPasskeys", &[opts])
}

pub(crate) fn init_logout_inner() {
    let logout_btn = id_el("logout");
    let logout_ref = logout_btn.clone();
    set_onclick(&logout_btn, move |_| {
        let btn = logout_ref.clone();
        let _ = run_async(Some(&btn), async move {
            if is_truthy(&read("passkeyRekey")) {
                let _ = try_invoke("notice", &[JsValue::from_str(&t("security.savingPasskey"))]);
                return Ok(());
            }
            let outcome: Result<(), JsValue> = async {
                let wp = read("webPush");
                let device = call(&wp, "device", &[]);
                let me = read("me");
                let payload = if is_truthy(&device) && is_truthy(&get(&me, "push_session")) {
                    obj(&[
                        ("push_device", device),
                        ("viewer", call(&wp, "binding", &[])),
                    ])
                } else {
                    obj(&[])
                };
                let result = request("api", &[JsValue::from_str("logout"), payload]).await?;
                if !is_strict_true(&get(&result, "ok")) {
                    return Err(js_sys::Error::new("logout").into());
                }
                let _ = call(&read("webPush"), "localOff", &[]);
                let _ = call(&read("auth"), "changed", &[]);
                end_session_plain();
                Ok(())
            }
            .await;
            if outcome.is_err() {
                if !is_truthy(&read("me")) {
                    return Ok(());
                }
                request("checkControl", &[]).await?;
                let _ = try_invoke(
                    "notice",
                    &[JsValue::from_str(&t("auth.signOutUnconfirmed"))],
                );
            }
            Ok(())
        });
    });
}
