use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{spawn_local, JsFuture};
use web_sys::Element;

use super::{
    action_button, api_call, clear_ui_label, el, element_by_id, input_value, is_disabled,
    is_hex_64, is_owner, is_safe_integer, is_strict_eq, js_error, js_slice_prefix, js_string,
    notice_text, permission_label, promise_call_method, replace_children_empty, reset_form,
    run_future, scroll_into_view_nearest, select_input, set_disabled, set_form_ink_confirm,
    set_hidden, set_input_value, settings_route, time_label,
};
use crate::dom::{self, get, t, tr};
use crate::runtime::{invoke, obj, read, request, write};

const CLEARED_ACCESS_IDS: &[&str] = &["invites", "members", "grant-person", "grant-room", "roster"];

pub(crate) fn clear_invite() {
    write("inviteId", &JsValue::UNDEFINED);
    set_input_value(&element_by_id("invite-url"), "");
    element_by_id("invite-detail").set_text_content(Some(""));
    set_hidden(&element_by_id("invite-issued"), true);
    set_disabled(&element_by_id("invite-create"), false);
    reset_form(&element_by_id("invite"));
}

pub(crate) fn clear_access() {
    clear_invite();
    invoke("clearAgentInbox", &[]);
    replace_children_empty("inbox-agent");
    set_hidden(&element_by_id("agent-inbox"), true);
    write("accessSnapshot", &JsValue::from_str(""));
    write("grants", &JsValue::UNDEFINED);
    write("grantRoster", &js_sys::Array::new().into());
    set_hidden(&element_by_id("membership"), true);
    set_hidden(&element_by_id("grant-note"), true);
    set_hidden(&element_by_id("grant"), true);
    for id in CLEARED_ACCESS_IDS {
        replace_children_empty(id);
    }
    clear_ui_label(&element_by_id("grant-info"));
    let save_grant = element_by_id("save-grant");
    set_form_ink_confirm(&save_grant, "permission.save");
    set_disabled(&save_grant, true);
}

pub(crate) fn wire_invite_controls() {
    let dismiss = element_by_id("dismiss-invite");
    dom::listen(dismiss.unchecked_ref(), "click", |_| {
        clear_invite();
    });

    let copy = element_by_id("copy-invite");
    dom::listen(copy.unchecked_ref(), "click", |_| {
        if !read("inviteId").is_truthy() {
            return;
        }
        let invite_url = element_by_id("invite-url");
        let text = input_value(&invite_url);
        let Some(promise) = super::start_clipboard_write(&text) else {
            select_input(&invite_url);
            notice_text(&t("participants.copyInviteManually"));
            return;
        };
        spawn_local(async move {
            match JsFuture::from(promise).await {
                Ok(_) => {
                    invoke("pulseInk", &[element_by_id("copy-invite").into()]);
                    notice_text(&t("participants.inviteCopied"));
                }
                Err(_) => {
                    select_input(&invite_url);
                    notice_text(&t("participants.copyInviteManually"));
                }
            }
        });
    });

    let form = element_by_id("invite");
    dom::listen(form.unchecked_ref(), "submit", |event| {
        event.prevent_default();
        let create_btn = element_by_id("invite-create");
        if !is_owner() || read("inviteId").is_truthy() || is_disabled(&create_btn) {
            return;
        }
        let version = read("pageVersion");
        let permission = input_value(&element_by_id("invite-permission"));
        set_disabled(&create_btn, true);
        run_future(
            async move {
                let res: Result<(), JsValue> = async {
                    let result = api_call(
                        "admin_invite",
                        Some(obj(&[("permission", JsValue::from_str(&permission))])),
                    )
                    .await?;
                    if !is_strict_eq(&read("pageVersion"), &version)
                        || settings_route().as_deref() != Some("agents")
                    {
                        return Ok(());
                    }
                    let id_val = get(&result, "id");
                    let token_val = get(&result, "token");
                    let expires_val = get(&result, "expires");
                    let token_ok = token_val.as_string().is_some_and(|s| is_hex_64(&s));
                    if !id_val.is_truthy() || !token_ok || !is_safe_integer(&expires_val) {
                        return Err(js_error("invite"));
                    }
                    let token = token_val.as_string().unwrap_or_default();
                    write("inviteId", &id_val);
                    let origin = web_sys::window()
                        .and_then(|w| w.location().origin().ok())
                        .unwrap_or_default();
                    set_input_value(
                        &element_by_id("invite-url"),
                        &format!("{origin}/invite#{token}"),
                    );
                    let perm_val = permission_label(&JsValue::from_str(&permission));
                    let detail = [
                        js_slice_prefix(&id_val, 6),
                        js_string(&perm_val),
                        tr(
                            "participants.inviteExpires",
                            &[("date", time_label(&expires_val))],
                        ),
                        t("participants.inviteIssuedHint"),
                    ]
                    .join(" · ");
                    element_by_id("invite-detail").set_text_content(Some(&detail));
                    let issued = element_by_id("invite-issued");
                    set_hidden(&issued, false);
                    scroll_into_view_nearest(&issued);
                    request("loadAgents", &[]).await?;
                    Ok(())
                }
                .await;
                set_disabled(
                    &element_by_id("invite-create"),
                    read("inviteId").is_truthy(),
                );
                res
            },
            None,
        );
    });
}

pub(crate) fn invite_info(invite: &JsValue, title: &JsValue) -> Element {
    let info = el("div", "invite-note", None);
    let heading = el("strong", "", Some(&js_string(title)));
    let perm = js_string(&permission_label(&get(invite, "permission")));
    let expires = tr(
        "participants.inviteExpires",
        &[("date", time_label(&get(invite, "expires")))],
    );
    let detail = el("p", "", Some(&format!("{perm} · {expires}")));
    let _ = info.append_with_node_2(&heading, &detail);
    info
}

pub(crate) fn issued_link(invite: JsValue) -> Element {
    let row = el("div", "access-row invite-row", None);
    let invite_id_val = get(&invite, "id");
    let title = tr(
        "participants.inviteIssued",
        &[("id", JsValue::from_str(&js_slice_prefix(&invite_id_val, 6)))],
    );
    let info = invite_info(&invite, &JsValue::from_str(&title));
    let revoke_label = t("participants.inviteRevoke");
    let title_ref = title.clone();
    let btn = action_button(
        &revoke_label,
        "mini danger cancel-invite",
        move |target_btn| {
            let invite = invite.clone();
            let title_ref = title_ref.clone();
            Box::pin(async move {
                if !is_owner() {
                    return Ok(());
                }
                let ask_title = t("participants.inviteRevoke");
                let ask_prompt = tr(
                    "participants.inviteRevokePrompt",
                    &[("name", JsValue::from_str(&title_ref))],
                );
                let confirmed = JsFuture::from(promise_call_method(
                    &read("peopleConfirm"),
                    "ask",
                    &[
                        target_btn.into(),
                        JsValue::from_str(&ask_title),
                        JsValue::from_str(&title_ref),
                        JsValue::from_str(&ask_prompt),
                        JsValue::from_bool(true),
                    ],
                )?)
                .await?;
                if !confirmed.is_truthy() {
                    return Ok(());
                }
                let id_val = get(&invite, "id");
                let outcome: Result<(), JsValue> = async {
                    let result = api_call(
                        "admin_cancel_invite",
                        Some(obj(&[
                            ("id", id_val.clone()),
                            ("status", JsValue::from_str("issued")),
                        ])),
                    )
                    .await?;
                    if get(&result, "ok").as_bool() != Some(true) {
                        return Err(js_error("cancel"));
                    }
                    if is_strict_eq(&id_val, &read("inviteId")) {
                        clear_invite();
                    }
                    notice_text(&t("participants.inviteRevoked"));
                    Ok(())
                }
                .await;
                if settings_route().as_deref() == Some("agents") {
                    request("loadAgents", &[]).await?;
                }
                outcome
            })
        },
    );
    let _ = row.append_with_node_2(&info, &btn);
    row
}
