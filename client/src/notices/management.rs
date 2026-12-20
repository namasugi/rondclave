use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{future_to_promise, JsFuture};
use web_sys::Element;

use super::inbox::{load_inbox, update_inbox};
use super::{
    action_button, api_call, clipboard_write_text, css_escape, el, element_by_id, err_code,
    err_status_truthy, focus_no_scroll, inbox_closing, inbox_open, input_value, is_hex_64,
    is_hidden, is_owner, is_strict_eq, js_error, js_string, notice_text, offset_height,
    permission_label, promise_call_method, run_future, select_input, session_version, set_disabled,
    set_hidden, set_input_value, set_ui_label, stamp_format,
};
use crate::dom::{self, get, t, tr};
use crate::runtime::{invoke, obj, read, request, write};

thread_local! {
    static MANAGEMENT_IN_FLIGHT: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
    static MANAGEMENT_REQUESTS: RefCell<Vec<JsValue>> = const { RefCell::new(Vec::new()) };
}

pub(crate) fn replace_management_requests(requests: Vec<JsValue>) {
    let arr = js_sys::Array::new_with_length(requests.len() as u32);
    for (idx, item) in requests.iter().enumerate() {
        arr.set(idx as u32, item.clone());
    }
    write("managementNoticeRequests", arr.as_ref());
    MANAGEMENT_REQUESTS.with(|cell| {
        *cell.borrow_mut() = requests;
    });
}

pub(crate) fn management_request_count() -> usize {
    MANAGEMENT_REQUESTS.with(|cell| cell.borrow().len())
}

fn management_in_flight_len() -> usize {
    MANAGEMENT_IN_FLIGHT.with(|cell| cell.borrow().len())
}

pub(crate) fn management_status(key: JsValue) {
    let status = element_by_id("management-notice-status");
    let key_str = if key.is_truthy() {
        key.as_string()
    } else {
        None
    };
    set_hidden(&status, key_str.is_none());
    set_ui_label(&status, move || {
        key_str.as_deref().map(t).unwrap_or_default()
    });
}

pub(crate) fn clear_management_token() {
    set_input_value(&element_by_id("management-token"), "");
    set_ui_label(&element_by_id("management-token-heading"), || {
        t("participants.issuedToken")
    });
    set_hidden(&element_by_id("management-issued"), true);
}

pub(crate) fn wire_management_controls() {
    let dismiss = element_by_id("management-dismiss");
    dom::listen(dismiss.unchecked_ref(), "click", |_| {
        clear_management_token();
        draw_management_requests();
        focus_no_scroll(&element_by_id("close-inbox"));
    });

    let copy = element_by_id("management-copy");
    dom::listen(copy.unchecked_ref(), "click", |event| {
        let field = element_by_id("management-token");
        let value = input_value(&field);
        if value.is_empty() {
            return;
        }
        let target = event
            .current_target()
            .and_then(|t| t.dyn_into::<Element>().ok());
        run_future(
            async move {
                match clipboard_write_text(&value).await {
                    Ok(()) => notice_text(&t("common.copied")),
                    Err(_) => {
                        focus_no_scroll(&field);
                        select_input(&field);
                    }
                }
                Ok(())
            },
            target,
        );
    });
}

pub(crate) fn draw_management_requests() {
    let root = element_by_id("management-request-list");
    let children = root.children();
    let mut rows: HashMap<String, Element> = HashMap::new();
    for i in 0..children.length() {
        if let Some(row) = children.item(i) {
            if let Some(req_id) = row.get_attribute("data-request") {
                rows.insert(req_id, row);
            }
        }
    }
    let requests: Vec<JsValue> = MANAGEMENT_REQUESTS.with(|cell| cell.borrow().clone());
    let in_flight = management_in_flight_len() > 0;
    let issued_hidden = is_hidden(&element_by_id("management-issued"));

    for req in &requests {
        let req_id = get(req, "id").as_string().unwrap_or_default();
        let args = get(req, "args");
        let invite = get(req, "action").as_string().as_deref() == Some("invite_agent");
        let from = format!(
            "{} (@{})",
            js_string(&get(req, "manager_name")),
            js_string(&get(req, "agent_id"))
        );
        let target = format!("@{}", js_string(&get(&args, "id")));
        let hint = if invite {
            get(&args, "display_name")
        } else {
            let room_name = get(&args, "room_name");
            if room_name.is_truthy() {
                room_name
            } else {
                get(&args, "room_id")
            }
        };
        let expected_perm = get(&args, "expected_permission");
        let next_perm = get(&args, "permission");
        let label_fn = {
            let from = from.clone();
            let target = target.clone();
            let hint = hint.clone();
            let expected_perm = expected_perm.clone();
            let next_perm = next_perm.clone();
            move || {
                let key = if invite {
                    "aiManagement.inviteRequest"
                } else {
                    "aiManagement.accessRequest"
                };
                tr(
                    key,
                    &[
                        ("from", JsValue::from_str(&from)),
                        ("target", JsValue::from_str(&target)),
                        ("hint", hint.clone()),
                        ("before", permission_label(&expected_perm)),
                        ("after", permission_label(&next_perm)),
                    ],
                )
            }
        };

        let row = if let Some(existing) = rows.remove(&req_id) {
            if let Ok(Some(desc)) = existing.query_selector(".management-description") {
                set_ui_label(&desc, label_fn);
            }
            existing
        } else {
            let row = el("article", "access-block management-request", None);
            let _ = row.set_attribute("data-request", &req_id);
            let description = el("p", "management-description", None);
            set_ui_label(&description, label_fn);
            let controls = el("div", "row", None);

            let req_reject = req.clone();
            let reject = action_button("", "mini", move |_| {
                let r = req_reject.clone();
                Box::pin(async move {
                    JsFuture::from(decide_management_request(r, false)).await?;
                    Ok(())
                })
            });
            let req_approve = req.clone();
            let approve = action_button("", "primary", move |_| {
                let r = req_approve.clone();
                Box::pin(async move {
                    JsFuture::from(decide_management_request(r, true)).await?;
                    Ok(())
                })
            });
            let _ = reject.set_attribute("data-decision", "reject");
            let _ = approve.set_attribute("data-decision", "approve");
            set_ui_label(&approve, || t("notice.approve"));
            set_ui_label(&reject, || t("notice.reject"));
            let _ = controls.append_with_node_2(&reject, &approve);
            let _ = row.append_with_node_2(&description, &controls);
            let _ = root.append_child(&row);
            row
        };

        if let Ok(buttons) = row.query_selector_all("button") {
            for i in 0..buttons.length() {
                if let Some(btn) = buttons.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                    let is_approve =
                        btn.get_attribute("data-decision").as_deref() == Some("approve");
                    set_disabled(&btn, in_flight || (is_approve && !issued_hidden && invite));
                }
            }
        }
    }

    for leftover in rows.into_values() {
        leftover.remove();
    }

    let status_hidden = is_hidden(&element_by_id("management-notice-status"));
    let shown = !requests.is_empty() || !issued_hidden || !status_hidden;
    set_hidden(&element_by_id("management-notices"), !is_owner() || !shown);
}

pub(crate) fn decide_management_request(req: JsValue, approve: bool) -> js_sys::Promise {
    if !is_owner() || !inbox_open() || inbox_closing() || management_in_flight_len() > 0 {
        return js_sys::Promise::resolve(&JsValue::UNDEFINED);
    }
    let is_invite = get(&req, "action").as_string().as_deref() == Some("invite_agent");
    if approve && is_invite && !is_hidden(&element_by_id("management-issued")) {
        return js_sys::Promise::resolve(&JsValue::UNDEFINED);
    }
    let session = session_version();
    let height = offset_height(&element_by_id("inbox-card"));
    let req_id = get(&req, "id").as_string().unwrap_or_default();
    MANAGEMENT_IN_FLIGHT.with(|cell| {
        cell.borrow_mut().insert(req_id.clone());
    });
    management_status(JsValue::from_str("common.checking"));
    draw_management_requests();

    future_to_promise(async move {
        let outcome: Result<(), JsValue> = async {
            let r = api_call(
                "admin_decide_management",
                Some(obj(&[
                    ("request_id", get(&req, "id")),
                    ("approve", JsValue::from_bool(approve)),
                ])),
            )
            .await?;
            if !is_owner() || !is_strict_eq(&session_version(), &session) {
                return Ok(());
            }
            if !inbox_open() || inbox_closing() {
                if approve && is_invite && get(&r, "token").is_truthy() {
                    notice_text(&t("participants.tokenDiscarded"));
                }
                return Ok(());
            }
            if approve && is_invite {
                let expected_id = get(&get(&req, "args"), "id");
                let token_val = get(&r, "token");
                let token_ok = token_val.as_string().is_some_and(|s| is_hex_64(&s));
                if !is_strict_eq(&get(&r, "id"), &expected_id) || !token_ok {
                    return Err(js_error("invite"));
                }
                let heading_id = get(&r, "id");
                set_ui_label(&element_by_id("management-token-heading"), move || {
                    tr("participants.namedToken", &[("id", heading_id.clone())])
                });
                set_input_value(
                    &element_by_id("management-token"),
                    &token_val.as_string().unwrap_or_default(),
                );
                set_hidden(&element_by_id("management-issued"), false);
                focus_no_scroll(&element_by_id("management-copy"));
            } else {
                if get(&r, "ok").as_bool() != Some(true) {
                    return Err(js_error("management"));
                }
                focus_no_scroll(&element_by_id("close-inbox"));
            }
            let target_id = get(&req, "id");
            let filtered: Vec<JsValue> = MANAGEMENT_REQUESTS.with(|cell| {
                cell.borrow()
                    .iter()
                    .filter(|item| !is_strict_eq(&get(item, "id"), &target_id))
                    .cloned()
                    .collect()
            });
            replace_management_requests(filtered);
            management_status(JsValue::from_str(if approve {
                "aiManagement.applied"
            } else {
                "notice.rejected"
            }));
            update_inbox();
            Ok(())
        }
        .await;

        if let Err(error) = outcome {
            if is_strict_eq(&session_version(), &session)
                && is_owner()
                && inbox_open()
                && !inbox_closing()
            {
                let key = match err_code(&error).as_deref() {
                    Some("CONFLICT" | "NOT_FOUND" | "FORBIDDEN") => "aiManagement.stale",
                    _ if !err_status_truthy(&error) => "aiManagement.unconfirmed",
                    _ => "common.generalError",
                };
                management_status(JsValue::from_str(key));
            }
        }

        MANAGEMENT_IN_FLIGHT.with(|cell| {
            cell.borrow_mut().remove(&req_id);
        });
        let mut finally_err = None;
        if is_strict_eq(&session_version(), &session) && is_owner() {
            if inbox_open() && !inbox_closing() {
                draw_management_requests();
                dom::call(&read("inboxMotion"), "resize", &[JsValue::from_f64(height)]);
                if let Err(e) = JsFuture::from(load_inbox()).await {
                    finally_err = Some(e);
                }
            } else if let Err(e) = request("checkControl", &[]).await {
                finally_err = Some(e);
            }
        }
        if let Some(e) = finally_err {
            return Err(e);
        }
        Ok(JsValue::UNDEFINED)
    })
}

pub(crate) fn management_toggle(id: JsValue, enabled: bool) -> Element {
    let expected = if enabled { "true" } else { "false" };
    let action_key = if enabled {
        "people.removeManagement"
    } else {
        "people.allowManagement"
    };
    let toggle = action_button("", "mini agent-management-toggle", move |toggle| {
        let id = id.clone();
        Box::pin(async move {
            if !is_owner()
                || !toggle.is_connected()
                || toggle.get_attribute("aria-pressed").as_deref() != Some(expected)
            {
                return Ok(());
            }
            if !enabled {
                let person = dom::call(&read("people"), "person", &[]);
                let display_name = if person.is_truthy() {
                    invoke("participantName", &[person])
                } else {
                    JsValue::from_str(&format!("@{}", js_string(&id)))
                };
                let prompt = tr("aiManagement.enablePrompt", &[("id", id.clone())]);
                let confirmed = JsFuture::from(promise_call_method(
                    &read("peopleConfirm"),
                    "ask",
                    &[
                        toggle.clone().into(),
                        JsValue::from_str(&t(action_key)),
                        display_name,
                        JsValue::from_str(&prompt),
                    ],
                )?)
                .await?;
                if !confirmed.is_truthy() {
                    return Ok(());
                }
            }
            let current_person = dom::call(&read("people"), "person", &[]);
            if !is_owner()
                || !toggle.is_connected()
                || !is_strict_eq(&get(&current_person, "id"), &id)
                || toggle.get_attribute("aria-pressed").as_deref() != Some(expected)
            {
                return Ok(());
            }
            match api_call(
                "admin_set_agent_management",
                Some(obj(&[
                    ("id", id.clone()),
                    ("enabled", JsValue::from_bool(!enabled)),
                ])),
            )
            .await
            {
                Ok(next) => {
                    if !is_strict_eq(&get(&next, "id"), &id)
                        || get(&next, "enabled").as_bool() != Some(!enabled)
                    {
                        return Err(js_error("management"));
                    }
                    let next_enabled = !enabled;
                    let _ = toggle
                        .set_attribute("aria-pressed", if next_enabled { "true" } else { "false" });
                    notice_text(&t(if next_enabled {
                        "aiManagement.enabled"
                    } else {
                        "aiManagement.disabled"
                    }));
                    request("loadAgents", &[]).await?;
                    if toggle.is_connected() {
                        focus_no_scroll(&toggle);
                    } else {
                        let escaped = css_escape(&js_string(&id));
                        let selector =
                            format!("[data-agent-id=\"{escaped}\"] .agent-management-toggle");
                        if let Ok(Some(next_toggle)) =
                            element_by_id("people-profile").query_selector(&selector)
                        {
                            focus_no_scroll(&next_toggle);
                        }
                    }
                    Ok(())
                }
                Err(e) => {
                    if err_code(&e).as_deref() == Some("REAUTH_REQUIRED") {
                        notice_text(&t("aiManagement.reauth"));
                        return Ok(());
                    }
                    Err(e)
                }
            }
        })
    });
    set_ui_label(&toggle, move || t(action_key));
    let _ = toggle.set_attribute("aria-describedby", "people-app-description");
    let _ = toggle.set_attribute("aria-pressed", expected);
    toggle
}

pub(crate) fn draw_management_audit(recent: &JsValue) {
    let list = element_by_id("management-audit-list");
    list.set_text_content(None);
    let rows_arr = if js_sys::Array::is_array(recent) {
        recent.clone().unchecked_into::<js_sys::Array>()
    } else {
        js_sys::Array::new()
    };
    if rows_arr.length() == 0 {
        let empty = el("p", "", None);
        set_ui_label(&empty, || t("aiManagement.auditEmpty"));
        let _ = list.append_child(&empty);
        return;
    }
    for i in 0..rows_arr.length() {
        let event = rows_arr.get(i);
        let action_key = match get(&event, "action").as_string().as_deref() {
            Some("enable") => Some("enabled"),
            Some("disable") => Some("disabled"),
            Some("invite_agent") => Some("eventInvite"),
            Some("room_access") => Some("eventRequest"),
            Some("approve") => Some("applied"),
            Some("reject") => Some("eventReject"),
            Some("manage_rename_room") => Some("eventRename"),
            Some("manage_archive_room") => Some("eventArchive"),
            Some("manage_agent_room_access") => Some("eventGrant"),
            _ => None,
        };
        let actor = format!("@{}", js_string(&get(&event, "actor_id")));
        let fallback_action = get(&event, "action");
        let target = get(&event, "target");
        let created_at = get(&event, "created_at");
        let row = el("p", "management-audit-row", None);
        set_ui_label(&row, move || {
            let action_val = match action_key {
                Some(key) => JsValue::from_str(&t(&format!("aiManagement.{key}"))),
                None => fallback_action.clone(),
            };
            tr(
                "aiManagement.auditEntry",
                &[
                    ("actor", JsValue::from_str(&actor)),
                    ("action", action_val),
                    ("target", target.clone()),
                    ("date", stamp_format(&created_at)),
                ],
            )
        });
        let _ = list.append_child(&row);
    }
}
