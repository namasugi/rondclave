use crate::saved::{
    api_call, append_nodes, array_or_empty, button_async, button_sync, el, explain,
    focus_js_no_scroll, focus_no_scroll, format_number, format_time_label, has_me, is_nullish,
    is_truthy, js_error, js_string, next_version, read_num, replace_children, set_data,
    settings_route, slice_last_utf16, static_thunk,
};
use crate::{dom, runtime};
use std::cell::{Cell, RefCell};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{future_to_promise, JsFuture};

thread_local! {
    static LOCK_ONCHANGE: RefCell<Option<Closure<dyn FnMut() -> js_sys::Promise>>> =
        const { RefCell::new(None) };
    static SESSION_DISMISS_CB: RefCell<Option<Closure<dyn FnMut()>>> =
        const { RefCell::new(None) };
    static SESSION_DISMISS_RESTORE: RefCell<Option<JsValue>> =
        const { RefCell::new(None) };
    static BULK_REVOKE_CB: RefCell<Option<Closure<dyn FnMut()>>> =
        const { RefCell::new(None) };
    static BULK_OTHERS_COUNT: Cell<usize> = const { Cell::new(0) };
}

pub(crate) fn init_security_controls() {
    if let Some(window) = web_sys::window() {
        dom::listen(window.as_ref(), "storage", |event| {
            let Ok(storage_event) = event.dyn_into::<web_sys::StorageEvent>() else {
                return;
            };
            let lock_pref = js_string(&runtime::read("lockPreference"));
            let key = storage_event.key();
            if let Some(ref k) = key {
                if k != &lock_pref {
                    return;
                }
            }
            let enabled = storage_event.new_value().as_deref() == Some("on");
            runtime::write("lockEnabled", &JsValue::from_bool(enabled));
            runtime::invoke("renderLock", &[]);
            runtime::write("reopen", &JsValue::UNDEFINED);
            if has_me() || is_truthy(&runtime::read("screenKey")) {
                runtime::invoke("endSession", &[static_thunk("security.changedElsewhere")]);
            }
        });
    }

    let lock_control = runtime::read("lockControl");
    let onchange_cb = Closure::wrap(Box::new(|| {
        future_to_promise(async move {
            handle_lock_change().await;
            Ok(JsValue::UNDEFINED)
        })
    }) as Box<dyn FnMut() -> js_sys::Promise>);
    dom::set(&lock_control, "onchange", onchange_cb.as_ref());
    LOCK_ONCHANGE.with(|slot| *slot.borrow_mut() = Some(onchange_cb));

    let dismiss_cb = Closure::wrap(Box::new(|| {
        let restore = SESSION_DISMISS_RESTORE
            .with(|slot| slot.borrow_mut().take())
            .unwrap_or(JsValue::UNDEFINED);
        close_session_confirm(restore);
    }) as Box<dyn FnMut()>);
    let session_confirm = runtime::read("sessionConfirm");
    let dialog = dom::get(&session_confirm, "dialog");
    let layer_cb = Closure::wrap(Box::new(|| {
        initiate_session_dismiss();
    }) as Box<dyn FnMut()>);
    SESSION_DISMISS_CB.with(|slot| *slot.borrow_mut() = Some(dismiss_cb));
    runtime::invoke("bindLayer", &[dialog, layer_cb.as_ref().clone()]);
    // Keep the layer callback owned for the lifetime of the singleton dialog.
    LAYER_BIND_CB.with(|slot| *slot.borrow_mut() = Some(layer_cb));

    let bulk_cb = Closure::wrap(Box::new(|| {
        let count = BULK_OTHERS_COUNT.with(|c| c.get());
        let trigger = runtime::id("sessions-revoke-others");
        let opts = runtime::obj(&[
            ("bulk", JsValue::TRUE),
            ("count", JsValue::from_f64(count as f64)),
            ("trigger", trigger.into()),
        ]);
        open_session_confirm(opts);
    }) as Box<dyn FnMut()>);
    BULK_REVOKE_CB.with(|slot| *slot.borrow_mut() = Some(bulk_cb));
}

thread_local! {
    static LAYER_BIND_CB: RefCell<Option<Closure<dyn FnMut()>>> = const { RefCell::new(None) };
}

fn initiate_session_dismiss() {
    let session_confirm = runtime::read("sessionConfirm");
    let dialog: web_sys::HtmlDialogElement = dom::get(&session_confirm, "dialog").unchecked_into();
    if is_truthy(&dom::get(&session_confirm, "closing")) || !dialog.open() {
        return;
    }
    let pending = runtime::read("sessionConfirmPending");
    let restore = if is_nullish(&pending) {
        JsValue::UNDEFINED
    } else {
        dom::get(&pending, "trigger")
    };
    SESSION_DISMISS_RESTORE.with(|slot| *slot.borrow_mut() = Some(restore));
    let cb = SESSION_DISMISS_CB.with(|slot| {
        slot.borrow()
            .as_ref()
            .map(|c| c.as_ref().clone())
            .unwrap_or(JsValue::UNDEFINED)
    });
    dom::call(&session_confirm, "dismiss", &[cb]);
}

async fn handle_lock_change() {
    let lock_control: web_sys::HtmlSelectElement = runtime::read("lockControl").unchecked_into();
    if !has_me()
        || is_truthy(&runtime::read("changingLock"))
        || is_truthy(&runtime::read("passkeyRekey"))
    {
        runtime::invoke("renderLock", &[]);
        return;
    }
    let enabled = lock_control.value() == "on";
    if enabled == is_truthy(&runtime::read("lockEnabled")) {
        return;
    }
    let settings_view = runtime::read("settingsView");
    if enabled && !supports_device_lock() {
        dom::call(
            &settings_view,
            "keyStatus",
            &[static_thunk("security.unsupportedDevice")],
        );
        runtime::invoke("renderLock", &[]);
        return;
    }

    let current = next_version("sessionVersion");
    runtime::invoke("closeProfileEditor", &[]);
    runtime::invoke("stopLive", &[]);
    abort_active_requests();
    runtime::invoke("dropCache", &[]);
    runtime::write("changingLock", &JsValue::TRUE);
    lock_control.set_disabled(true);

    let lock_pref = js_string(&runtime::read("lockPreference"));
    let outcome: Result<(), JsValue> = async {
        if enabled {
            set_local_storage(&lock_pref, "on")?;
            runtime::write("lockEnabled", &JsValue::TRUE);
        }
        let viewer = runtime::invoke("viewer", &[]);
        let payload = runtime::obj(&[("enabled", JsValue::from_bool(enabled)), ("viewer", viewer)]);
        let result = api_call("session_lock", Some(payload)).await?;
        if read_num("sessionVersion") != current {
            return Ok(());
        }
        if is_nullish(&result) || dom::get(&result, "locked").as_bool() != Some(enabled) {
            return Err(js_error("lock"));
        }
        runtime::invoke(
            "acceptScreenKey",
            &[result.clone(), JsValue::from_bool(enabled)],
        );
        let me_now = runtime::read("me");
        if is_truthy(&me_now) {
            let push_session = dom::get(&result, "push_session");
            if push_session.is_string() {
                dom::set(&me_now, "push_session", &push_session);
            }
        }
        if !enabled {
            set_local_storage(&lock_pref, "off")?;
        }
        runtime::write("lockEnabled", &JsValue::from_bool(enabled));
        let status_key = if enabled { "security.willLock" } else { "" };
        dom::call(&settings_view, "keyStatus", &[static_thunk(status_key)]);
        dom::call(&runtime::read("auth"), "changed", &[]);
        Ok(())
    }
    .await;

    if outcome.is_err() && read_num("sessionVersion") == current {
        runtime::invoke("endSession", &[static_thunk("security.lockUnconfirmed")]);
    }
    runtime::write("changingLock", &JsValue::FALSE);
    lock_control.set_disabled(false);
    runtime::invoke("renderLock", &[]);
    if has_me() {
        runtime::invoke("resumeLive", &[]);
    }
}

fn supports_device_lock() -> bool {
    let Some(window) = web_sys::window() else {
        return false;
    };
    let secure = is_truthy(&dom::get(window.as_ref(), "isSecureContext"));
    let has_pkc = is_truthy(&dom::get(window.as_ref(), "PublicKeyCredential"));
    let has_creds = is_truthy(&dom::get(window.navigator().as_ref(), "credentials"));
    secure && has_pkc && has_creds
}

fn abort_active_requests() {
    let requests = runtime::read("requests");
    if let Ok(Some(iter)) = js_sys::try_iter(&requests) {
        for req in iter.flatten() {
            dom::call(&req, "abort", &[]);
        }
    }
}

fn set_local_storage(key: &str, value: &str) -> Result<(), JsValue> {
    let storage = web_sys::window()
        .ok_or_else(|| js_error("window"))?
        .local_storage()?
        .ok_or_else(|| js_error("storage"))?;
    storage.set_item(key, value)
}

#[wasm_bindgen(js_name = "loadKeys")]
pub fn load_keys() -> js_sys::Promise {
    future_to_promise(async move {
        load_keys_impl().await;
        Ok(JsValue::UNDEFINED)
    })
}

async fn load_keys_impl() {
    if settings_route() != "settings-security" || !has_me() {
        return;
    }
    let version = next_version("keyVersion");
    match api_call("my_passkeys", None).await {
        Ok(res) => {
            if read_num("keyVersion") != version || settings_route() != "settings-security" {
                return;
            }
            let list = array_or_empty(&res);
            let total = list.length();
            let mut nodes: Vec<web_sys::Node> = Vec::with_capacity(total as usize);
            for key in list.iter() {
                let row = el("div", "access-row key-row", None);
                let details = el("div", "", None);
                let key_id = dom::get(&key, "id");
                let label = format!("…{}", slice_last_utf16(&js_string(&key_id), 6));
                let is_current = is_truthy(&dom::get(&key, "current"));
                let title_text = if is_current {
                    dom::tr(
                        "security.currentKey",
                        &[("name", JsValue::from_str(&label))],
                    )
                } else {
                    label.clone()
                };
                let strong = el("strong", "", Some(&title_text));
                let mut meta_parts = vec![dom::tr(
                    "security.keyCreated",
                    &[(
                        "date",
                        JsValue::from_str(&format_time_label(&dom::get(&key, "created_at"))),
                    )],
                )];
                let last_used = dom::get(&key, "last_used_at");
                if is_truthy(&last_used) {
                    meta_parts.push(dom::tr(
                        "security.keyLastUsed",
                        &[("date", JsValue::from_str(&format_time_label(&last_used)))],
                    ));
                }
                let meta = el("p", "", Some(&meta_parts.join(" · ")));
                append_nodes(&details, &[strong.as_ref(), meta.as_ref()]);
                append_nodes(&row, &[details.as_ref()]);
                if !is_current && total > 1 {
                    let rm_label = label.clone();
                    let rm_id = key_id.clone();
                    let remove_btn = button_async(
                        &dom::t("common.delete"),
                        "mini danger remove-passkey",
                        move |_| {
                            let rm_label = rm_label.clone();
                            let rm_id = rm_id.clone();
                            async move {
                                let prompt = dom::tr(
                                    "security.removePrompt",
                                    &[("name", JsValue::from_str(&rm_label))],
                                );
                                let confirmed = web_sys::window()
                                    .and_then(|w| w.confirm_with_message(&prompt).ok())
                                    .unwrap_or(false);
                                if !confirmed {
                                    return Ok(());
                                }
                                let result = api_call(
                                    "remove_passkey",
                                    Some(runtime::obj(&[("id", rm_id)])),
                                )
                                .await?;
                                if is_nullish(&result)
                                    || dom::get(&result, "ok").as_bool() != Some(true)
                                {
                                    return Err(js_error("remove"));
                                }
                                dom::call(
                                    &runtime::read("settingsView"),
                                    "keyStatus",
                                    &[static_thunk("security.passkeyRemoved")],
                                );
                                let both =
                                    js_sys::Array::of2(&load_keys(), &load_sessions(Some(false)));
                                let _ = JsFuture::from(js_sys::Promise::all(&both)).await;
                                Ok(())
                            }
                        },
                    );
                    append_nodes(&row, &[remove_btn.as_ref()]);
                }
                nodes.push(row.into());
            }
            replace_children(&runtime::id("key-list"), &nodes);
        }
        Err(error) => {
            if dom::get(&error, "code").as_string().as_deref() == Some("PASSKEY_SAVING") {
                return;
            }
            if read_num("keyVersion") == version && settings_route() == "settings-security" {
                let msg = el("p", "danger", Some(&dom::t("security.passkeysUnavailable")));
                replace_children(&runtime::id("key-list"), &[msg.into()]);
            }
        }
    }
}

#[wasm_bindgen(js_name = "timeLabel")]
pub fn time_label(seconds: JsValue) -> String {
    format_time_label(&seconds)
}

#[wasm_bindgen(js_name = "closeSessionConfirm")]
pub fn close_session_confirm(restore_target: JsValue) {
    runtime::write("sessionConfirmPending", &JsValue::UNDEFINED);
    dom::call(&runtime::read("sessionConfirm"), "close", &[]);
    if is_truthy(&restore_target) && is_truthy(&dom::get(&restore_target, "isConnected")) {
        focus_js_no_scroll(&restore_target);
    }
}

#[wasm_bindgen(js_name = "openSessionConfirm")]
pub fn open_session_confirm(opts: JsValue) {
    let session_confirm = runtime::read("sessionConfirm");
    let dialog: web_sys::HtmlDialogElement = dom::get(&session_confirm, "dialog").unchecked_into();
    if dialog.open() {
        return;
    }
    let bulk = is_truthy(&dom::get(&opts, "bulk"));
    let session = dom::get(&opts, "session");
    let label = dom::get(&opts, "label");
    let count = dom::get(&opts, "count");
    let trigger = dom::get(&opts, "trigger");
    let source = if is_truthy(&trigger) {
        dom::call(&trigger, "getBoundingClientRect", &[])
    } else {
        JsValue::UNDEFINED
    };
    if let Some(title_el) = runtime::find("session-confirm-title") {
        title_el.set_text_content(Some(&dom::t(if bulk {
            "security.revokeOthersTitle"
        } else {
            "security.revokeTitle"
        })));
    }
    let pending = runtime::obj(&[
        ("bulk", JsValue::from_bool(bulk)),
        ("session", session),
        ("trigger", trigger),
    ]);
    runtime::write("sessionConfirmPending", &pending);

    let cancel_btn = button_sync(&dom::t("common.cancel"), "quiet", |_| {
        initiate_session_dismiss();
    });
    let confirm_label = dom::t(if bulk {
        "security.signOutOthers"
    } else {
        "security.signOutDevice"
    });
    let confirm_btn = button_async(&confirm_label, "delete-commit", |_| async move {
        let sc = runtime::read("sessionConfirm");
        let req = runtime::read("sessionConfirmPending");
        if !is_truthy(&req) || is_truthy(&dom::get(&sc, "closing")) {
            return Ok(());
        }
        let req_bulk = is_truthy(&dom::get(&req, "bulk"));
        let req_session = dom::get(&req, "session");
        let req_trigger = dom::get(&req, "trigger");
        let row_index = find_session_row_index(&req_trigger);
        close_session_confirm(JsValue::UNDEFINED);

        let status_el = runtime::id("sessions-status");
        let outcome: Result<(), JsValue> = async {
            if req_bulk {
                let res = api_call("revoke_other_sessions", Some(runtime::obj(&[]))).await?;
                if is_nullish(&res) || dom::get(&res, "ok").as_bool() != Some(true) {
                    return Err(js_error("revoke"));
                }
                status_el.set_text_content(Some(&dom::t("security.othersRevoked")));
            } else {
                let res = api_call(
                    "revoke_session",
                    Some(runtime::obj(&[("id", dom::get(&req_session, "id"))])),
                )
                .await?;
                if is_nullish(&res) || dom::get(&res, "ok").as_bool() != Some(true) {
                    return Err(js_error("revoke"));
                }
                status_el.set_text_content(Some(&dom::t("security.sessionRevoked")));
            }
            load_sessions_impl(true).await;

            let doc = dom::document();
            let buttons = doc.query_selector_all("#session-list .revoke-session").ok();
            let button_len = buttons.as_ref().map(|b| b.length()).unwrap_or(0);
            let bulk_btn: web_sys::HtmlButtonElement =
                runtime::id("sessions-revoke-others").unchecked_into();
            let heading = runtime::id("sessions-heading");
            let next_focus: Option<web_sys::Element> = if !req_bulk && button_len > 0 {
                let idx = row_index.max(0).min(button_len as i32 - 1) as u32;
                buttons
                    .and_then(|b| b.get(idx))
                    .and_then(|n| n.dyn_into().ok())
            } else if !bulk_btn.hidden() {
                Some(bulk_btn.into())
            } else {
                Some(heading.clone())
            };
            if let Some(target) = next_focus {
                if target == heading {
                    if let Some(html) = target.dyn_ref::<web_sys::HtmlElement>() {
                        html.set_tab_index(-1);
                    }
                }
                focus_no_scroll(&target);
            }
            Ok(())
        }
        .await;

        if let Err(e) = outcome {
            status_el.set_text_content(Some(&explain(&e)));
        }
        Ok(())
    });

    let panel: web_sys::Element = dom::get(&session_confirm, "panel").unchecked_into();
    replace_children(&panel, &[cancel_btn.clone().into(), confirm_btn.into()]);
    let prompt_text = if bulk {
        dom::tr(
            "security.revokeOthersConfirm",
            &[("count", format_number(&count))],
        )
    } else {
        dom::tr("security.revokeConfirm", &[("name", label)])
    };
    dom::call(
        &session_confirm,
        "show",
        &[
            JsValue::from_str(&prompt_text),
            JsValue::from_str(&dom::t("security.revokeWarning")),
            cancel_btn.into(),
            source,
        ],
    );
}

fn find_session_row_index(trigger: &JsValue) -> i32 {
    let Some(el) = trigger.dyn_ref::<web_sys::Element>() else {
        return -1;
    };
    if el.closest(".session-row").ok().flatten().is_none() {
        return -1;
    }
    let Ok(buttons) = dom::document().query_selector_all("#session-list .revoke-session") else {
        return -1;
    };
    for idx in 0..buttons.length() {
        if let Some(node) = buttons.get(idx) {
            if js_sys::Object::is(node.as_ref(), trigger) {
                return idx as i32;
            }
        }
    }
    -1
}

#[wasm_bindgen(js_name = "loadSessions")]
pub fn load_sessions(keep_status: Option<bool>) -> js_sys::Promise {
    let keep_status = keep_status.unwrap_or(false);
    future_to_promise(async move {
        load_sessions_impl(keep_status).await;
        Ok(JsValue::UNDEFINED)
    })
}

async fn load_sessions_impl(keep_status: bool) {
    if settings_route() != "settings-security" || !has_me() {
        return;
    }
    let version = next_version("sessionVersionSeq");
    match api_call("my_sessions", Some(runtime::obj(&[]))).await {
        Ok(res) => {
            if read_num("sessionVersionSeq") != version || settings_route() != "settings-security" {
                return;
            }
            if !keep_status {
                runtime::id("sessions-status").set_text_content(Some(""));
            }
            let list = if is_nullish(&res) {
                js_sys::Array::new()
            } else {
                array_or_empty(&dom::get(&res, "sessions"))
            };
            let mut nodes: Vec<web_sys::Node> = Vec::with_capacity(list.length() as usize);
            let mut others_count = 0usize;
            for s in list.iter() {
                let is_current = is_truthy(&dom::get(&s, "current"));
                if !is_current {
                    others_count += 1;
                }
                let row = el("div", "access-row session-row", None);
                let _ = row.set_attribute("role", "listitem");
                set_data(&row, "sessionId", &js_string(&dom::get(&s, "id")));
                if is_current {
                    set_data(&row, "current", "");
                }

                let details = el("div", "", None);
                let passkey_id = dom::get(&s, "passkey_id");
                let passkey_label = if is_truthy(&passkey_id) {
                    format!("…{}", slice_last_utf16(&js_string(&passkey_id), 6))
                } else {
                    dom::t("security.sessionUnknownKey")
                };
                let title_line = el("div", "session-title", None);
                let strong = el("strong", "", Some(&passkey_label));
                append_nodes(&title_line, &[strong.as_ref()]);
                if is_current {
                    let badge = el(
                        "span",
                        "session-badge",
                        Some(&dom::t("security.thisDevice")),
                    );
                    append_nodes(&title_line, &[badge.as_ref()]);
                }
                let mut meta_parts = vec![
                    dom::tr(
                        "security.sessionCreated",
                        &[(
                            "date",
                            JsValue::from_str(&format_time_label(&dom::get(&s, "created_at"))),
                        )],
                    ),
                    dom::tr(
                        "security.sessionExpires",
                        &[(
                            "date",
                            JsValue::from_str(&format_time_label(&dom::get(&s, "expires"))),
                        )],
                    ),
                ];
                if is_truthy(&dom::get(&s, "screen_locked")) {
                    meta_parts.push(dom::t("security.sessionLocked"));
                }
                if is_truthy(&dom::get(&s, "push_active")) {
                    meta_parts.push(dom::t("security.sessionPush"));
                }
                let meta = el("p", "", Some(&meta_parts.join(" · ")));
                append_nodes(&details, &[title_line.as_ref(), meta.as_ref()]);
                append_nodes(&row, &[details.as_ref()]);

                if !is_current {
                    let s_clone = s.clone();
                    let label_clone = passkey_label.clone();
                    let revoke_btn = button_sync(
                        &dom::t("security.signOutDevice"),
                        "mini danger revoke-session",
                        move |btn| {
                            let opts = runtime::obj(&[
                                ("bulk", JsValue::FALSE),
                                ("session", s_clone.clone()),
                                ("label", JsValue::from_str(&label_clone)),
                                ("trigger", btn.into()),
                            ]);
                            open_session_confirm(opts);
                        },
                    );
                    let _ = revoke_btn.set_attribute(
                        "aria-label",
                        &dom::tr(
                            "security.revokeSessionNamed",
                            &[("name", JsValue::from_str(&passkey_label))],
                        ),
                    );
                    append_nodes(&row, &[revoke_btn.as_ref()]);
                }
                nodes.push(row.into());
            }

            replace_children(&runtime::id("session-list"), &nodes);
            let bulk_btn: web_sys::HtmlButtonElement =
                runtime::id("sessions-revoke-others").unchecked_into();
            bulk_btn.set_hidden(others_count == 0);
            BULK_OTHERS_COUNT.with(|c| c.set(others_count));
            BULK_REVOKE_CB.with(|slot| {
                if let Some(ref cb) = *slot.borrow() {
                    bulk_btn.set_onclick(Some(cb.as_ref().unchecked_ref()));
                }
            });
        }
        Err(error) => {
            if dom::get(&error, "code").as_string().as_deref() == Some("PASSKEY_SAVING") {
                return;
            }
            if read_num("sessionVersionSeq") == version && settings_route() == "settings-security" {
                runtime::id("session-list").replace_children_with_node_0();
                let bulk_btn: web_sys::HtmlButtonElement =
                    runtime::id("sessions-revoke-others").unchecked_into();
                bulk_btn.set_hidden(true);
                runtime::id("sessions-status")
                    .set_text_content(Some(&dom::t("security.sessionsUnavailable")));
            }
        }
    }
}
