use std::cell::RefCell;

use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::future_to_promise;
use web_sys::{Element, HtmlDialogElement};

use super::management::{draw_management_requests, replace_management_requests};
use super::{
    api_call, app_update_available, confirm_dialog, document_hidden, element_by_id, err_code,
    focus_no_scroll, inbox_closing, inbox_open, input_value, is_disabled, is_owner,
    is_safe_integer, is_strict_eq, js_error, js_type_error, notice_text, offset_height, run_future,
    select_input, session_version, set_disabled, set_hidden, set_readonly, settings_route,
};
use crate::dom::{self, document, get, set, t, tr};
use crate::runtime::{find, invoke, obj, read, request, write};

thread_local! {
    static PENDING_REQUESTS: RefCell<Vec<(String, JsValue)>> = const { RefCell::new(Vec::new()) };
}

pub(crate) fn pending_len() -> usize {
    PENDING_REQUESTS.with(|list| list.borrow().len())
}

fn pending_values_array() -> js_sys::Array {
    let arr = js_sys::Array::new();
    PENDING_REQUESTS.with(|list| {
        for (_, val) in list.borrow().iter() {
            arr.push(val);
        }
    });
    arr
}

fn bump_inbox_version() -> f64 {
    let next = read("inboxVersion").as_f64().unwrap_or(0.0) + 1.0;
    write("inboxVersion", &JsValue::from_f64(next));
    next
}

fn current_inbox_version() -> f64 {
    read("inboxVersion").as_f64().unwrap_or(0.0)
}

fn current_management_count() -> JsValue {
    read("managementCount")
}

fn show_modal(dialog: &Element) {
    if let Some(d) = dialog.dyn_ref::<HtmlDialogElement>() {
        let _ = d.show_modal();
    } else {
        dom::call(dialog.as_ref(), "showModal", &[]);
    }
}

fn close_dialog(dialog: &Element) {
    if let Some(d) = dialog.dyn_ref::<HtmlDialogElement>() {
        d.close();
    } else {
        dom::call(dialog.as_ref(), "close", &[]);
    }
}

pub(crate) fn open_inbox(event: &JsValue) {
    if !read("me").is_truthy() || (!is_owner() && !app_update_available()) || inbox_open() {
        return;
    }
    let trigger = get(event, "currentTarget");
    write("inboxTrigger", &trigger);
    let source = invoke("surfacePress", &[trigger]);
    invoke("closeActions", &[]);
    invoke("closeMentions", &[]);
    invoke("dismissSwipe", &[]);
    invoke("clearNotice", &[]);
    let grip = element_by_id("inbox-grip");
    let alert = element_by_id("alert");
    let _ = grip.after_with_node_1(&alert);
    element_by_id("inbox-scroll").set_scroll_top(0);
    let inbox = read("inbox");
    show_modal(inbox.unchecked_ref());
    let _ = load_inbox();
    dom::call(
        &read("inboxMotion"),
        "open",
        &[
            get(&source, "box"),
            get(&source, "ink"),
            get(&source, "keyboard"),
        ],
    );
}

pub(crate) fn close_inbox() {
    if !inbox_open() || inbox_closing() {
        return;
    }
    bump_inbox_version();
    let cb = Closure::once_into_js(|| {
        let trigger = read("inboxTrigger");
        clear_inbox();
        let has_rects = if trigger.is_null() || trigger.is_undefined() {
            false
        } else {
            let rects = dom::call(&trigger, "getClientRects", &[]);
            get(&rects, "length").is_truthy()
        };
        if has_rects {
            if let Some(el) = trigger.dyn_ref::<Element>() {
                focus_no_scroll(el);
            } else {
                let opts = obj(&[("preventScroll", JsValue::from_bool(true))]);
                dom::call(&trigger, "focus", &[opts]);
            }
        } else if super::dialog_open(read("management").unchecked_ref()) {
            focus_no_scroll(&element_by_id("close-manage"));
        } else if get(&read("phone"), "matches").is_truthy() {
            focus_no_scroll(&element_by_id("open-drawer"));
        } else {
            focus_no_scroll(&element_by_id("bell"));
        }
        if settings_route().as_deref() == Some("agents") {
            run_future(
                async {
                    request("loadAgents", &[]).await?;
                    Ok(())
                },
                None,
            );
        }
        let active = read("active");
        if active.is_truthy() {
            run_future(
                async move {
                    request("mark", &[active]).await?;
                    Ok(())
                },
                None,
            );
        }
    });
    dom::call(&read("inboxMotion"), "close", &[cb]);
}

pub(crate) fn wire_inbox_controls() {
    let close_btn = element_by_id("close-inbox");
    dom::listen(close_btn.unchecked_ref(), "click", |_| {
        close_inbox();
    });

    let refresh_btn = element_by_id("refresh-inbox");
    dom::listen(refresh_btn.unchecked_ref(), "click", |event| {
        let target = event
            .current_target()
            .and_then(|t| t.dyn_into::<Element>().ok());
        let p1 = load_inbox();
        let p2 = match crate::runtime::try_invoke("checkControl", &[]) {
            Ok(v) => js_sys::Promise::resolve(&v),
            Err(e) => js_sys::Promise::reject(&e),
        };
        let all = js_sys::Promise::all(&js_sys::Array::of2(&p1, &p2));
        run_future(
            async move {
                wasm_bindgen_futures::JsFuture::from(all).await?;
                Ok(())
            },
            target,
        );
    });
}

pub(crate) fn show_badge(count: &JsValue, management: &JsValue) {
    let count_num = count.as_f64().unwrap_or(-1.0);
    if !js_sys::Number::is_safe_integer(count) || count_num < 0.0 {
        return;
    }
    let owner = is_owner();
    let pending_val = if owner { count_num } else { 0.0 };
    write("pendingInvites", &JsValue::from_f64(pending_val));

    let mgmt_arg = if management.is_undefined() {
        current_management_count()
    } else {
        management.clone()
    };
    let mgmt_num = mgmt_arg.as_f64().unwrap_or(-1.0);
    let mgmt_val = if owner && js_sys::Number::is_safe_integer(&mgmt_arg) && mgmt_num >= 0.0 {
        mgmt_num
    } else {
        0.0
    };
    write("managementCount", &JsValue::from_f64(mgmt_val));
    draw_badge();
}

pub(crate) fn draw_badge() {
    let update = app_update_available();
    let pending = read("pendingInvites").as_f64().unwrap_or(0.0)
        + read("managementCount").as_f64().unwrap_or(0.0);
    let badge = obj(&[
        ("pending", JsValue::from_f64(pending)),
        ("update", JsValue::from_bool(update)),
        ("owner", JsValue::from_bool(is_owner())),
    ]);
    set_hidden(&element_by_id("review-invites"), pending == 0.0);
    dom::call(
        &read("sidebarView"),
        "setBadge",
        std::slice::from_ref(&badge),
    );
    dom::call(&read("chatShell"), "setBadge", &[badge]);
}

pub(crate) fn clear_inbox() {
    dom::call(&read("inboxMotion"), "reset", &[]);
    close_dialog(read("inbox").unchecked_ref());
    invoke("clearNotice", &[]);
    invoke("placeAlert", &[]);
    write("inboxTrigger", &JsValue::NULL);
    bump_inbox_version();
    PENDING_REQUESTS.with(|list| list.borrow_mut().clear());
    replace_management_requests(Vec::new());
    element_by_id("management-request-list").set_text_content(None);
    let status = element_by_id("management-notice-status");
    status.set_text_content(Some(""));
    set_hidden(&status, true);
    super::management::clear_management_token();
    set_hidden(&element_by_id("management-notices"), true);
    dom::call(&read("layersView"), "clearInbox", &[]);
}

pub(crate) fn update_inbox() {
    let pending = JsValue::from_f64(pending_len() as f64);
    let mgmt = JsValue::from_f64(super::management::management_request_count() as f64);
    show_badge(&pending, &mgmt);
    dom::call(
        &read("layersView"),
        "setPending",
        &[pending_values_array().into()],
    );
}

pub(crate) fn known_method(invite: &JsValue) -> bool {
    let method = get(invite, "method");
    let sso = get(invite, "sso");
    if method.as_string().as_deref() == Some("code") {
        return !sso.is_truthy();
    }
    if method.as_string().as_deref() != Some("sso") || !sso.is_truthy() {
        return false;
    }
    let provider = get(&sso, "provider");
    let Some(provider_str) = provider.as_string() else {
        return false;
    };
    if provider_str.is_empty() {
        return false;
    }
    let email = get(&sso, "email");
    let email_ok = email.is_null() || email.is_undefined() || email.is_string();
    let verified = get(&sso, "email_verified");
    let verified_ok = verified.is_null() || verified.is_undefined() || verified.as_bool().is_some();
    email_ok && verified_ok
}

fn is_valid_pending_invite(invite: &JsValue) -> bool {
    if get(invite, "status").as_string().as_deref() != Some("pending") {
        return false;
    }
    if !get(invite, "id").is_truthy() {
        return false;
    }
    if !known_method(invite) {
        return false;
    }
    if !get(invite, "display_name").is_truthy() {
        return false;
    }
    let perm = get(invite, "permission").as_string();
    if !matches!(perm.as_deref(), Some("read") | Some("write")) {
        return false;
    }
    let expires = get(invite, "expires");
    if !is_safe_integer(&expires) {
        return false;
    }
    let ms = expires.as_f64().unwrap_or(f64::NAN) * 1000.0;
    let time = js_sys::Date::new(&JsValue::from_f64(ms)).value_of();
    time.is_finite()
}

pub(crate) fn load_inbox() -> js_sys::Promise {
    if !is_owner() || !inbox_open() || inbox_closing() || document_hidden() {
        return js_sys::Promise::resolve(&JsValue::UNDEFINED);
    }
    let version = bump_inbox_version();
    let status_empty = find("inbox-status")
        .and_then(|el| el.text_content())
        .unwrap_or_default()
        .is_empty();
    if pending_len() == 0 && status_empty {
        dom::call(
            &read("layersView"),
            "setInboxStatus",
            &[JsValue::from_str("common.checking")],
        );
    }
    future_to_promise(async move {
        let result: Result<(), JsValue> = async {
            let p_access = match crate::runtime::try_invoke(
                "api",
                &[
                    JsValue::from_str("admin_access"),
                    obj(&[("pending_only", JsValue::from_bool(true))]),
                ],
            ) {
                Ok(v) => js_sys::Promise::resolve(&v),
                Err(e) => js_sys::Promise::reject(&e),
            };
            let p_managed =
                match crate::runtime::try_invoke("api", &[JsValue::from_str("admin_management")]) {
                    Ok(v) => js_sys::Promise::resolve(&v),
                    Err(e) => js_sys::Promise::reject(&e),
                };
            let pair = wasm_bindgen_futures::JsFuture::from(js_sys::Promise::all(
                &js_sys::Array::of2(&p_access, &p_managed),
            ))
            .await?;
            if current_inbox_version() != version || !inbox_open() || !is_owner() {
                return Ok(());
            }
            let pair_arr: js_sys::Array = pair.unchecked_into();
            let access = pair_arr.get(0);
            let managed = pair_arr.get(1);
            let invites_val = get(&access, "invites");
            if !js_sys::Array::is_array(&invites_val) {
                return Err(js_error("inbox"));
            }
            let invites: js_sys::Array = invites_val.unchecked_into();
            let mut invite_items = Vec::with_capacity(invites.length() as usize);
            for i in 0..invites.length() {
                let item = invites.get(i);
                if !is_valid_pending_invite(&item) {
                    return Err(js_error("inbox"));
                }
                invite_items.push(item);
            }
            let previous_height = offset_height(&element_by_id("inbox-card"));
            let current_ids: std::collections::HashSet<String> = invite_items
                .iter()
                .filter_map(|item| get(item, "id").as_string())
                .collect();
            PENDING_REQUESTS.with(|list| {
                let mut map = list.borrow_mut();
                map.retain(|(id, _)| current_ids.contains(id));
                for invite in &invite_items {
                    let Some(id) = get(invite, "id").as_string() else {
                        continue;
                    };
                    if let Some((_, existing)) = map.iter_mut().find(|(k, _)| k == &id) {
                        let existing_sso = get(existing, "sso");
                        if existing_sso.is_truthy() {
                            let new_sso = js_sys::Object::new();
                            let _ = js_sys::Object::assign(&new_sso, existing_sso.unchecked_ref());
                            let label = get(&get(invite, "sso"), "provider_label");
                            set(new_sso.as_ref(), "provider_label", &label);

                            let updated = js_sys::Object::new();
                            let _ = js_sys::Object::assign(&updated, existing.unchecked_ref());
                            set(updated.as_ref(), "sso", new_sso.as_ref());
                            *existing = updated.into();
                        }
                    } else {
                        map.push((id, invite.clone()));
                    }
                }
            });
            let managed_pending = get(&managed, "pending");
            if !js_sys::Array::is_array(&managed_pending) {
                return Err(js_error("management"));
            }
            let managed_arr: js_sys::Array = managed_pending.unchecked_into();
            let mut next_mgmt = Vec::with_capacity(managed_arr.length() as usize);
            for i in 0..managed_arr.length() {
                next_mgmt.push(managed_arr.get(i));
            }
            replace_management_requests(next_mgmt);
            draw_management_requests();
            update_inbox();
            dom::call(
                &read("inboxMotion"),
                "resize",
                &[JsValue::from_f64(previous_height)],
            );
            Ok(())
        }
        .await;
        if result.is_err() && current_inbox_version() == version {
            dom::call(
                &read("layersView"),
                "setInboxStatus",
                &[JsValue::from_str("notice.requestsUnavailable")],
            );
        }
        Ok(JsValue::UNDEFINED)
    })
}

pub(crate) fn decide_request(invite: JsValue, accept: bool, controls: &JsValue) -> js_sys::Promise {
    if controls.is_null() || controls.is_undefined() {
        return js_sys::Promise::reject(&js_type_error("controls must be an object"));
    }
    let row_val = get(controls, "row");
    let number_val = get(controls, "number");
    let approve_val = get(controls, "approve");
    let reject_val = get(controls, "reject");

    let row_connected = row_val
        .dyn_ref::<Element>()
        .map(|el| el.is_connected())
        .unwrap_or_else(|| get(&row_val, "isConnected").is_truthy());
    let approve_disabled = approve_val
        .dyn_ref::<Element>()
        .map(is_disabled)
        .unwrap_or_else(|| get(&approve_val, "disabled").is_truthy());

    if !is_owner() || !inbox_open() || inbox_closing() || !row_connected || approve_disabled {
        return js_sys::Promise::resolve(&JsValue::UNDEFINED);
    }

    let name_val = get(&invite, "display_name");
    let perm_val = get(&invite, "permission");
    let question = if accept {
        let perm_label = t(if perm_val.as_string().as_deref() == Some("read") {
            "permission.read"
        } else {
            "permission.write"
        });
        tr(
            "notice.approvePrompt",
            &[
                ("name", name_val.clone()),
                ("permission", perm_label.into()),
            ],
        )
    } else {
        tr("notice.rejectPrompt", &[("name", name_val.clone())])
    };
    let sso = get(&invite, "sso");
    let caution =
        if accept && sso.is_truthy() && get(&sso, "email_verified").as_bool() != Some(true) {
            let key = if get(&sso, "email").is_truthy() {
                "notice.approvalUnverifiedEmail"
            } else {
                "notice.approvalNoEmail"
            };
            format!("{}\n", t(key))
        } else {
            String::new()
        };
    if !confirm_dialog(&format!("{caution}{question}")) {
        return js_sys::Promise::resolve(&JsValue::UNDEFINED);
    }

    let session = session_version();
    if let Some(el) = approve_val.dyn_ref::<Element>() {
        set_disabled(el, true);
    } else {
        set(&approve_val, "disabled", &JsValue::from_bool(true));
    }
    if let Some(el) = reject_val.dyn_ref::<Element>() {
        set_disabled(el, true);
    } else {
        set(&reject_val, "disabled", &JsValue::from_bool(true));
    }
    let has_number = number_val.is_truthy();
    if has_number {
        if let Some(el) = number_val.dyn_ref::<Element>() {
            set_readonly(el, true);
        } else {
            set(&number_val, "readOnly", &JsValue::from_bool(true));
        }
    }

    future_to_promise(async move {
        let outcome: Result<(), JsValue> = async {
            let id_val = get(&invite, "id");
            if accept {
                let payload = if has_number {
                    let conf = number_val
                        .dyn_ref::<Element>()
                        .map(input_value)
                        .map(JsValue::from)
                        .unwrap_or_else(|| get(&number_val, "value"));
                    obj(&[("id", id_val.clone()), ("confirmation", conf)])
                } else {
                    obj(&[("id", id_val.clone()), ("method", JsValue::from_str("sso"))])
                };
                let result = api_call("admin_approve", Some(payload)).await?;
                if !is_strict_eq(&session_version(), &session) || !is_owner() {
                    return Ok(());
                }
                if !get(&result, "id").is_truthy()
                    || !is_strict_eq(&get(&result, "permission"), &perm_val)
                    || !is_strict_eq(&get(&result, "display_name"), &name_val)
                {
                    return Err(js_error("approval"));
                }
                write("roster", &JsValue::NULL);
            } else {
                let result = api_call(
                    "admin_cancel_invite",
                    Some(obj(&[
                        ("id", id_val.clone()),
                        ("status", JsValue::from_str("pending")),
                    ])),
                )
                .await?;
                if !is_strict_eq(&session_version(), &session) || !is_owner() {
                    return Ok(());
                }
                if get(&result, "ok").as_bool() != Some(true) {
                    return Err(js_error("reject"));
                }
            }
            bump_inbox_version();
            if inbox_open() {
                let previous_height = offset_height(&element_by_id("inbox-card"));
                if let Some(id_str) = id_val.as_string() {
                    PENDING_REQUESTS.with(|list| {
                        list.borrow_mut().retain(|(k, _)| k != &id_str);
                    });
                }
                update_inbox();
                dom::call(
                    &read("inboxMotion"),
                    "resize",
                    &[JsValue::from_f64(previous_height)],
                );
                let inbox_el = read("inbox");
                let active_el = document().active_element();
                let contains_active = match (inbox_el.dyn_ref::<Element>(), active_el) {
                    (Some(box_el), Some(act)) => box_el.contains(Some(&act)),
                    (Some(_), None) => false,
                    _ => false,
                };
                if !contains_active {
                    focus_no_scroll(&element_by_id("close-inbox"));
                }
            }
            notice_text(&t(if accept {
                "notice.approved"
            } else {
                "notice.rejected"
            }));
            Ok(())
        }
        .await;

        let post_catch: Result<(), JsValue> = match outcome {
            Ok(()) => Ok(()),
            Err(err) => {
                if !is_strict_eq(&session_version(), &session) || !is_owner() {
                    Ok(())
                } else if err_code(&err).as_deref() != Some("INVALID_INPUT")
                    || !accept
                    || !has_number
                {
                    Err(err)
                } else {
                    let connected = row_val
                        .dyn_ref::<Element>()
                        .map(|el| el.is_connected())
                        .unwrap_or_else(|| get(&row_val, "isConnected").is_truthy());
                    if connected {
                        if let Some(el) = number_val.dyn_ref::<Element>() {
                            select_input(el);
                        } else {
                            dom::call(&number_val, "select", &[]);
                        }
                    }
                    notice_text(&t("notice.codeMismatch"));
                    Ok(())
                }
            }
        };

        let mut finally_err = None;
        if is_strict_eq(&session_version(), &session) && is_owner() {
            if inbox_open() {
                if let Err(e) = wasm_bindgen_futures::JsFuture::from(load_inbox()).await {
                    finally_err = Some(e);
                }
            } else if settings_route().as_deref() == Some("agents") {
                if let Err(e) = request("loadAgents", &[]).await {
                    finally_err = Some(e);
                }
            } else if let Err(e) = request("checkControl", &[]).await {
                finally_err = Some(e);
            }
        }
        if let Some(el) = approve_val.dyn_ref::<Element>() {
            set_disabled(el, false);
        } else {
            set(&approve_val, "disabled", &JsValue::from_bool(false));
        }
        if let Some(el) = reject_val.dyn_ref::<Element>() {
            set_disabled(el, false);
        } else {
            set(&reject_val, "disabled", &JsValue::from_bool(false));
        }
        if has_number {
            if let Some(el) = number_val.dyn_ref::<Element>() {
                set_readonly(el, false);
            } else {
                set(&number_val, "readOnly", &JsValue::from_bool(false));
            }
        }
        if let Some(e) = finally_err {
            return Err(e);
        }
        post_catch.map(|()| JsValue::UNDEFINED)
    })
}
