use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

use crate::dom::{self, call, get, set};
use crate::runtime;

use super::confirm_ask;
use super::inbox::clear_agent_inbox;
use super::util::*;

pub fn participant_name(p: &JsValue) -> String {
    let display = get_str(p, "display_name");
    let public_id = as_js_string(&runtime::invoke("publicID", std::slice::from_ref(p)));
    format!("{display} (@{public_id})")
}

pub fn paint_people_profile(p: &JsValue, compact: bool) -> JsValue {
    let profile = runtime::id("people-profile");
    if !is_truthy(p) {
        set_prop_hidden(&profile, true);
        let _ = profile.remove_attribute("data-compact");
        replace_children_empty(&profile);
        return JsValue::UNDEFINED;
    }
    set_prop_hidden(&profile, false);
    let _ = profile.toggle_attribute_with_force("data-compact", compact);

    let pid = get_str(p, "id");
    let mut block = profile.first_element_child();
    let needs_rebuild = match &block {
        None => true,
        Some(el) => get_data(el, "agentId").as_deref() != Some(pid.as_str()),
    };
    if needs_rebuild {
        let next = make_el("div", "people-profile-body", None);
        set_data(&next, "agentId", &pid);
        let summary = make_el("div", "agent-summary", None);
        let meta = make_el("div", "people-profile-meta", None);
        let bdi = make_el("bdi", "", None);
        let muted = make_el("p", "muted", None);
        append_nodes(&meta, &[bdi.into(), muted.into()]);
        let strong = make_el("strong", "", None);
        append_nodes(&summary, &[strong.into(), meta.into()]);
        let avatar = runtime::invoke("portrait", &[JsValue::from_str(&pid)]);
        let actions = make_el("div", "agent-actions", None);
        append_nodes(&next, &[avatar, summary.into(), actions.into()]);
        replace_children(&profile, &[next.clone().into()]);
        block = Some(next);
    }
    let block = block.expect("profile block must exist");
    let summary = block
        .query_selector(".agent-summary")
        .ok()
        .flatten()
        .expect("agent-summary must exist");
    let name = summary
        .query_selector("strong")
        .ok()
        .flatten()
        .expect("strong must exist");
    set(name.as_ref(), "dir", &JsValue::from_str("auto"));
    let display_name = get_str(p, "display_name");
    if get_text(&name) != display_name {
        set_text(&name, &display_name);
        set(name.as_ref(), "title", &JsValue::from_str(&display_name));
    }
    let id_text = format!(
        "@{}",
        as_js_string(&runtime::invoke("publicID", std::slice::from_ref(p)))
    );
    let address = summary
        .query_selector("bdi")
        .ok()
        .flatten()
        .expect("bdi must exist");
    if get_text(&address) != id_text {
        set_text(&address, &id_text);
        set(address.as_ref(), "title", &JsValue::from_str(&id_text));
    }
    let activity = summary
        .query_selector("p")
        .ok()
        .flatten()
        .expect("activity p must exist");
    let role_val = get(p, "role");
    let disabled_val = JsValue::from_bool(get_bool(p, "disabled"));
    let last_seen_val = get(p, "last_seen_at");
    let key_arr = js_sys::Array::of3(&role_val, &disabled_val, &last_seen_val);
    let activity_key = json_stringify(key_arr.as_ref());
    if get_data(&activity, "label").as_deref() != Some(activity_key.as_str()) {
        set_data(&activity, "label", &activity_key);
        let p_clone = p.clone();
        set_ui_label_fn(&activity, move || {
            if get(&p_clone, "role").as_string().as_deref() == Some("member") {
                dom::t("participants.members")
            } else if get_bool(&p_clone, "disabled") {
                dom::t("participants.disabled")
            } else {
                let seen = get(&p_clone, "last_seen_at");
                if is_truthy(&seen) {
                    let date = runtime::invoke("timeLabel", &[seen]);
                    dom::tr("participants.lastSeen", &[("date", date)])
                } else {
                    String::new()
                }
            }
        });
    }
    let badge = summary.query_selector(".people-agent-type").ok().flatten();
    if get(p, "role").as_string().as_deref() != Some("agent") {
        if let Some(b) = badge {
            b.remove();
        }
    } else {
        let agent_type = get(p, "agent_type");
        let kind = if is_truthy(&agent_type) {
            as_js_string(&agent_type)
        } else {
            String::new()
        };
        let needs_badge = match &badge {
            None => true,
            Some(b) => get_data(b, "kind").as_deref() != Some(kind.as_str()),
        };
        if needs_badge {
            if let Some(b) = badge {
                b.remove();
            }
            let next_badge: web_sys::Element =
                runtime::invoke("agentTypeBadge", &[agent_type]).unchecked_into();
            set_data(&next_badge, "kind", &kind);
            call(activity.as_ref(), "before", &[next_badge.into()]);
        }
    }
    let actions = block
        .query_selector(".agent-actions")
        .ok()
        .flatten()
        .expect("agent-actions must exist");
    let has_name_form = block
        .query_selector(".agent-name-form")
        .ok()
        .flatten()
        .is_some();
    set_prop_hidden(&actions, compact || has_name_form);
    block.into()
}

pub fn detail(p: &JsValue) {
    if !is_truthy(p) {
        return;
    }
    let block_val = paint_people_profile(p, false);
    let Ok(block) = block_val.dyn_into::<web_sys::Element>() else {
        return;
    };
    let revoke = runtime::id("people-revoke-member");
    let role = get(p, "role").as_string();
    let is_agent = role.as_deref() == Some("agent");
    let available = is_agent && !get_bool(p, "disabled");
    set_prop_hidden(&runtime::id("people-connect-open"), !available);

    let me = runtime::read("me");
    let connect = runtime::invoke("connectionPolicy", &[p.clone(), me]);
    let setup = get(&connect, "setup");
    let legacy = get(&connect, "legacy");
    let has_inbox = is_truthy(&call(&setup, "has", &[JsValue::from_str("inbox")]))
        || is_truthy(&call(&legacy, "has", &[JsValue::from_str("inbox")]))
        || is_truthy(&call(&legacy, "has", &[JsValue::from_str("webhook")]));
    let inbox_open = runtime::id("people-inbox-open");
    set_prop_hidden(&inbox_open, !available || !has_inbox);
    set_onclick(&inbox_open, |_| {
        let people = runtime::read("people");
        call(&people, "openInboxFromDetail", &[]);
    });

    let disabled_val = get(p, "disabled");
    set_prop_hidden(
        &runtime::id("people-permissions-open"),
        is_true_or_one(&disabled_val),
    );
    set_prop_hidden(&revoke, role.as_deref() != Some("member"));
    let p_revoke = p.clone();
    let revoke_btn = revoke.clone();
    set_onclick(&revoke, move |_| {
        let p_inner = p_revoke.clone();
        let b = revoke_btn.clone();
        wasm_bindgen_futures::spawn_local(async move {
            run_with_button(
                Some(&b),
                change_member_inner(p_inner, "none".to_string(), Some(b.clone())),
            )
            .await;
        });
    });

    let actions = block
        .query_selector(".agent-actions")
        .ok()
        .flatten()
        .expect("agent-actions must exist");
    let key = if is_agent {
        if get_bool(p, "disabled") {
            "true".to_string()
        } else {
            "false".to_string()
        }
    } else {
        String::new()
    };
    if get_data(&actions, "mode").as_deref() == Some(key.as_str()) {
        return;
    }
    set_data(&actions, "mode", &key);
    replace_children_empty(&actions);
    if !is_agent {
        return;
    }

    let pid = get_str(p, "id");
    let block_edit = block.clone();
    let pid_edit = pid.clone();
    let edit = make_button(
        &dom::t("participants.editAgentName"),
        "mini edit-agent-name",
        move || {
            runtime::invoke(
                "editAgentName",
                &[block_edit.clone().into(), JsValue::from_str(&pid_edit)],
            );
        },
    );
    let pid_acc = pid.clone();
    set_form_ink(
        &edit,
        || dom::t("participants.editAgentName"),
        Some("edit"),
        Some(Box::new(move || {
            dom::tr(
                "participants.editNamedAgent",
                &[("id", JsValue::from_str(&pid_acc))],
            )
        })),
    );

    let block_type = block;
    let pid_type = pid;
    let edit_type = make_button("", "mini edit-agent-type", move || {
        runtime::invoke(
            "editAgentType",
            &[block_type.clone().into(), JsValue::from_str(&pid_type)],
        );
    });
    set_form_ink(&edit_type, || dom::t("agentType.edit"), Some("type"), None);
    append_nodes(&actions, &[edit.into(), edit_type.into()]);

    if available {
        let p_disable = p.clone();
        let disable = make_button_async(
            &dom::t("participants.disable"),
            "mini danger disable-agent",
            move |btn| change_agent_inner(p_disable.clone(), "revoke".to_string(), Some(btn)),
        );
        set_ui_label_fn(&disable, || dom::t("participants.disable"));
        append_nodes(&actions, &[disable.into()]);
    } else {
        let p_remove = p.clone();
        let remove = make_button_async(
            &dom::t("participants.deleteAgent"),
            "mini danger delete-agent",
            move |btn| {
                let current = people_person();
                let target = if is_truthy(&current) {
                    current
                } else {
                    p_remove.clone()
                };
                delete_agent_inner(target, Some(btn))
            },
        );
        set_ui_label_fn(&remove, || dom::t("participants.deleteAgent"));
        let rotate = rotate_agent_button(p);
        append_nodes(&actions, &[rotate.into(), remove.into()]);
    }
}

pub fn has_active_host_binding(p: &JsValue) -> bool {
    let host = get(p, "connection_host");
    if !is_object(&host) {
        return false;
    }
    ["muse", "muse_regular", "dots_wake", "scheduled"]
        .iter()
        .any(|k| get(&host, k).as_bool() == Some(true))
}

pub fn apply_deleted_agent(agent_id: &JsValue) {
    let Some(id_str) = is_non_empty_string(agent_id) else {
        return;
    };
    runtime::invoke("invalidateProfile", std::slice::from_ref(agent_id));
    let view = runtime::read("active");
    if is_truthy(&get(&view, "loaded")) {
        let mut changed_speakers = false;
        let entries = get(&view, "entries");
        if let Ok(Some(iter)) = js_sys::try_iter(&call(&entries, "values", &[])) {
            for item in iter {
                let Ok(msg) = item else { continue };
                let seq = get_str(&msg, "seq");
                let row = runtime::find(&format!("msg-{seq}"));
                let author = get(&msg, "author");
                if get(&author, "id").as_string().as_deref() == Some(id_str.as_str())
                    && !get_bool(&author, "deleted")
                {
                    set(&author, "deleted", &JsValue::TRUE);
                    let names = get(&view, "names");
                    if is_truthy(&names) {
                        call(&names, "delete", std::slice::from_ref(agent_id));
                    }
                    let handles = get(&view, "handles");
                    if is_truthy(&handles) {
                        call(&handles, "delete", std::slice::from_ref(agent_id));
                    }
                    changed_speakers = true;
                    if let Some(row_el) = row.as_ref() {
                        if get(&msg, "kind").as_string().as_deref() != Some("deleted") {
                            let _ = row_el.class_list().add_1("deleted-author");
                            if let Ok(Some(avatar)) =
                                row_el.query_selector(".message-line > .avatar")
                            {
                                let repl = runtime::invoke(
                                    "portrait",
                                    &[agent_id.clone(), JsValue::TRUE, JsValue::TRUE],
                                );
                                call(avatar.as_ref(), "replaceWith", &[repl]);
                            }
                            if let Ok(Some(meta)) = row_el.query_selector(".meta") {
                                if meta
                                    .query_selector(".author-deleted-badge")
                                    .ok()
                                    .flatten()
                                    .is_none()
                                {
                                    let badge = runtime::invoke("deletedAccountBadge", &[]);
                                    if let Ok(Some(name)) = meta.query_selector("[data-display-id]")
                                    {
                                        call(name.as_ref(), "after", &[badge]);
                                    } else {
                                        call(meta.as_ref(), "prepend", &[badge]);
                                    }
                                }
                            }
                            if let Ok(Some(mention)) = row_el.query_selector(".author-mention") {
                                if let Some(first) = mention.first_element_child() {
                                    call(mention.as_ref(), "replaceWith", &[first.into()]);
                                }
                            }
                        }
                    }
                }
                let reference = get(&msg, "reference");
                let ref_author = get(&reference, "author");
                if get(&ref_author, "id").as_string().as_deref() == Some(id_str.as_str())
                    && !get_bool(&ref_author, "deleted")
                {
                    set(&ref_author, "deleted", &JsValue::TRUE);
                    if let Some(row_el) = row.as_ref() {
                        if let Ok(Some(q)) = row_el.query_selector(".quote") {
                            let label =
                                runtime::invoke("referenceLabel", &[view.clone(), msg.clone()]);
                            set_text(&q, &as_js_string(&label));
                        }
                    }
                }
            }
        }

        if changed_speakers {
            if let Ok(Some(iter)) = js_sys::try_iter(&call(&entries, "values", &[])) {
                for item in iter {
                    let Ok(msg) = item else { continue };
                    let reply_to = get(&msg, "reply_to");
                    let ref_id = if is_truthy(&reply_to) {
                        reply_to
                    } else {
                        get(&msg, "quote_of")
                    };
                    if !is_truthy(&ref_id) {
                        continue;
                    }
                    let from_entries = call(&entries, "get", &[ref_id]);
                    let ref_msg = if is_truthy(&from_entries) {
                        from_entries
                    } else {
                        get(&msg, "reference")
                    };
                    let ref_author = get(&ref_msg, "author");
                    if get(&ref_author, "id").as_string().as_deref() == Some(id_str.as_str()) {
                        let seq = get_str(&msg, "seq");
                        if let Some(row_el) = runtime::find(&format!("msg-{seq}")) {
                            if let Ok(Some(q)) = row_el.query_selector(".quote") {
                                let label =
                                    runtime::invoke("referenceLabel", &[view.clone(), msg.clone()]);
                                set_text(&q, &as_js_string(&label));
                            }
                        }
                    }
                }
            }
            if !get_bool(&view, "archive") {
                let speakers = js_sys::Map::new();
                if let Ok(Some(iter)) = js_sys::try_iter(&call(&entries, "values", &[])) {
                    for item in iter {
                        let Ok(msg) = item else { continue };
                        let author = get(&msg, "author");
                        let key = get(&author, "id");
                        let existing = speakers.get(&key);
                        if is_truthy(&existing) {
                            let next = get(&existing, "count").as_f64().unwrap_or(0.0) + 1.0;
                            set(&existing, "count", &JsValue::from_f64(next));
                        } else {
                            let entry =
                                runtime::obj(&[("person", author), ("count", JsValue::from(1))]);
                            speakers.set(&key, &entry);
                        }
                    }
                }
                let size = get(&entries, "size");
                runtime::invoke("showSpeakers", &[speakers.into(), size]);
            }
        }

        let pinned_val = get(&view, "pinnedItems");
        if let Some(pinned) = to_array(&pinned_val) {
            let mut has_match = false;
            for i in 0..pinned.length() {
                let item = pinned.get(i);
                if get(&item, "authorId").as_string().as_deref() == Some(id_str.as_str())
                    && !get_bool(&item, "authorDeleted")
                {
                    has_match = true;
                    break;
                }
            }
            if has_match {
                let updated = js_sys::Array::new_with_length(pinned.length());
                for i in 0..pinned.length() {
                    let item = pinned.get(i);
                    if get(&item, "authorId").as_string().as_deref() == Some(id_str.as_str()) {
                        let copy = js_sys::Object::new();
                        let _ = js_sys::Object::assign(&copy, item.unchecked_ref());
                        set(copy.as_ref(), "authorDeleted", &JsValue::TRUE);
                        updated.set(i, copy.into());
                    } else {
                        updated.set(i, item);
                    }
                }
                set(&view, "pinnedItems", updated.as_ref());
                let room = get(&view, "room");
                let pinned_count = get(&room, "pinned_count");
                let count = if pinned_count.is_null() || pinned_count.is_undefined() {
                    JsValue::from_f64(updated.length() as f64)
                } else {
                    pinned_count
                };
                let pins_cursor = JsValue::from_bool(is_truthy(&runtime::read("pinsCursor")));
                let can_pin = runtime::invoke("canPin", &[room]);
                let room_info = runtime::read("roomInfoView");
                call(
                    &room_info,
                    "setPins",
                    &[
                        updated.into(),
                        count,
                        pins_cursor,
                        can_pin,
                        JsValue::from_str("idle"),
                    ],
                );
            }
        }
    }

    let mut active_draft_changed = false;
    let drafts = runtime::read("drafts");
    let active_draft = get(&view, "draft");
    if let Ok(Some(iter)) = js_sys::try_iter(&call(&drafts, "values", &[])) {
        for item in iter {
            let Ok(draft) = item else { continue };
            let mut changed = false;
            let reply_author = get(&get(&draft, "reply"), "author");
            if get(&reply_author, "id").as_string().as_deref() == Some(id_str.as_str()) {
                set(&reply_author, "deleted", &JsValue::TRUE);
                changed = true;
            }
            let quote_author = get(&get(&draft, "quote"), "author");
            if get(&quote_author, "id").as_string().as_deref() == Some(id_str.as_str()) {
                set(&quote_author, "deleted", &JsValue::TRUE);
                changed = true;
            }
            if changed && strict_eq(&draft, &active_draft) {
                active_draft_changed = true;
            }
        }
    }
    if active_draft_changed {
        runtime::invoke("updateComposer", &[]);
    }
}

pub async fn delete_agent_inner(
    p: JsValue,
    trigger: Option<web_sys::Element>,
) -> Result<(), JsValue> {
    if is_truthy(&runtime::read("agentBusy"))
        || !is_owner()
        || get(&p, "role").as_string().as_deref() != Some("agent")
        || !get_bool(&p, "disabled")
    {
        return Ok(());
    }
    let id = get_str(&p, "id");
    let name = participant_name(&p);
    let mut warning = dom::tr(
        "participants.deleteAgentWarning",
        &[("id", JsValue::from_str(&id))],
    );
    if has_active_host_binding(&p) {
        warning.push('\n');
        warning.push_str(&dom::t("participants.deleteAgentHostWarning"));
    }
    if !confirm_ask(
        trigger.as_ref().map(|e| e.as_ref()),
        &dom::t("participants.deleteAgent"),
        &name,
        &warning,
        true,
    )
    .await
    {
        return Ok(());
    }
    let fresh = people_person();
    if get(&fresh, "id").as_string().as_deref() != Some(id.as_str())
        || !get_bool(&fresh, "disabled")
        || is_truthy(&runtime::read("agentBusy"))
        || !is_owner()
    {
        return Ok(());
    }
    runtime::write("agentBusy", &JsValue::TRUE);
    let outcome = async {
        let payload = runtime::obj(&[
            ("id", JsValue::from_str(&id)),
            ("confirm_id", JsValue::from_str(&id)),
        ]);
        let result =
            runtime::request("api", &[JsValue::from_str("admin_delete_agent"), payload]).await?;
        if get(&result, "id").as_string().as_deref() != Some(id.as_str())
            || get(&result, "deleted").as_bool() != Some(true)
        {
            notice(&dom::t("participants.changeUnconfirmed"));
            return Ok(());
        }
        let next_gen = runtime::read("rosterGeneration").as_f64().unwrap_or(0.0) + 1.0;
        runtime::write("rosterGeneration", &JsValue::from_f64(next_gen));
        runtime::write("roster", &JsValue::NULL);
        runtime::invoke("invalidateProfile", &[JsValue::from_str(&id)]);
        let inbox_agent = runtime::id("inbox-agent");
        if get_value(&inbox_agent) == id {
            clear_agent_inbox();
            set_value(&inbox_agent, "");
        }
        apply_deleted_agent(&JsValue::from_str(&id));
        runtime::request("loadAgents", &[]).await?;
        if settings_view_route() == "agents" {
            let next_focus = runtime::id("roster")
                .query_selector(".people-row")
                .ok()
                .flatten()
                .or_else(|| runtime::find("people-add-open"));
            if let Some(el) = next_focus {
                focus_no_scroll(&el);
            }
        }
        notice(&dom::tr(
            "participants.agentDeleted",
            &[("name", JsValue::from_str(&name))],
        ));
        Ok(())
    }
    .await;
    runtime::write("agentBusy", &JsValue::FALSE);
    outcome
}

pub fn rotate_agent_button(p: &JsValue) -> web_sys::Element {
    let p_click = p.clone();
    let change = make_button_async("", "mini rotate-agent", move |btn| {
        change_agent_inner(p_click.clone(), "rotate".to_string(), Some(btn))
    });
    let p_label = p.clone();
    set_ui_label_fn(&change, move || {
        dom::t(if get_bool(&p_label, "disabled") {
            "participants.enable"
        } else {
            "participants.rotateToken"
        })
    });
    change
}

pub fn local_token_action(p: &JsValue) {
    let p_click = p.clone();
    let change = make_button_async("", "mini rotate-agent", move |btn| {
        let current = people_person();
        let target = if is_truthy(&current) {
            current
        } else {
            p_click.clone()
        };
        change_agent_inner(target, "rotate".to_string(), Some(btn))
    });
    change.set_id("http-rotate-token");
    set_ui_label_fn(&change, || dom::t("httpApi.rotateToken"));
    replace_children(&runtime::id("people-local-actions"), &[change.into()]);
}

pub async fn change_agent_inner(
    p: JsValue,
    op: String,
    trigger: Option<web_sys::Element>,
) -> Result<(), JsValue> {
    let id = get_str(&p, "id");
    let disabled = get_bool(&p, "disabled");
    let name = participant_name(&p);
    if op == "rotate" && !disabled {
        if !confirm_ask(
            trigger.as_ref().map(|e| e.as_ref()),
            &dom::t("httpApi.rotateToken"),
            &name,
            &dom::tr("httpApi.rotateConfirm", &[("id", JsValue::from_str(&id))]),
            true,
        )
        .await
        {
            return Ok(());
        }
    } else {
        let me = runtime::read("me");
        let warning = if get_bool(&me, "inbox_supported") && !disabled {
            format!("\n{}", dom::t("participants.inboxClearedWarning"))
        } else {
            String::new()
        };
        let (action, message) = if op == "revoke" {
            ("participants.disable", "participants.disablePrompt")
        } else if disabled {
            ("participants.enable", "participants.enablePrompt")
        } else {
            ("participants.rotateToken", "participants.rotatePrompt")
        };
        let prompt = format!(
            "{}{warning}",
            dom::tr(message, &[("id", JsValue::from_str(&id))])
        );
        if !confirm_ask(
            trigger.as_ref().map(|e| e.as_ref()),
            &dom::t(action),
            &name,
            &prompt,
            op == "revoke",
        )
        .await
        {
            return Ok(());
        }
    }
    let fresh = people_person();
    if get(&fresh, "id").as_string().as_deref() != Some(id.as_str())
        || !strict_eq(&get(&fresh, "disabled"), &get(&p, "disabled"))
    {
        return Ok(());
    }
    let args = runtime::obj(&[("id", JsValue::from_str(&id))]);
    runtime::request("manage", &[JsValue::from_str(&op), args]).await?;
    Ok(())
}

pub async fn change_member_inner(
    p: JsValue,
    permission: String,
    trigger: Option<web_sys::Element>,
) -> Result<(), JsValue> {
    let person_label = participant_name(&p);
    let remove = permission == "none";
    let question = if remove {
        dom::tr(
            "participants.revokeMemberPrompt",
            &[("name", JsValue::from_str(&person_label))],
        )
    } else {
        dom::tr(
            "participants.changeDefaultPrompt",
            &[
                ("name", JsValue::from_str(&person_label)),
                (
                    "permission",
                    JsValue::from_str(&permission_label(&permission)),
                ),
            ],
        )
    };
    let label = dom::t(if remove {
        "participants.revokeMember"
    } else {
        "permission.save"
    });
    if !confirm_ask(
        trigger.as_ref().map(|e| e.as_ref()),
        &label,
        &person_label,
        &question,
        remove,
    )
    .await
    {
        return Ok(());
    }
    let fresh = people_person();
    let pid = get_str(&p, "id");
    if get(&fresh, "id").as_string().as_deref() != Some(pid.as_str())
        || !strict_eq(&get(&fresh, "permission"), &get(&p, "permission"))
    {
        return Ok(());
    }
    let payload = runtime::obj(&[
        ("id", JsValue::from_str(&pid)),
        ("permission", JsValue::from_str(&permission)),
    ]);
    let result = runtime::request("api", &[JsValue::from_str("admin_member"), payload]).await?;
    if get(&result, "ok").as_bool() != Some(true) {
        return Err(throw_error("membership"));
    }
    runtime::write("roster", &JsValue::NULL);
    notice(&dom::t(if remove {
        "participants.memberRevoked"
    } else {
        "participants.defaultChanged"
    }));
    runtime::request("loadAgents", &[]).await?;
    Ok(())
}

pub fn delegated_permission(p: &JsValue) {
    let section = runtime::id("people-app-management");
    let root = runtime::id("people-management-toggle");
    let hidden = get(p, "role").as_string().as_deref() != Some("agent") || get_bool(p, "disabled");
    set_prop_hidden(&section, hidden);
    let enabled = is_true_or_one(&get(p, "management_enabled"));
    let pid = get_str(p, "id");
    let key = if hidden {
        String::new()
    } else {
        format!("{pid}/{enabled}")
    };
    let first = root.first_element_child();
    if let Some(el) = first.as_ref() {
        if get_data(el, "state").as_deref() == Some(key.as_str()) {
            return;
        }
    } else if key.is_empty() {
        return;
    }
    replace_children_empty(&root);
    if !key.is_empty() {
        let toggle: web_sys::Element = runtime::invoke(
            "managementToggle",
            &[JsValue::from_str(&pid), JsValue::from_bool(enabled)],
        )
        .unchecked_into();
        set_data(&toggle, "state", &key);
        append_nodes(&root, &[toggle.into()]);
    }
}

pub fn default_permission(p: &JsValue) {
    let node = runtime::id("people-default-permission");
    let key = if get(p, "role").as_string().as_deref() == Some("member") {
        let arr = js_sys::Array::of2(&get(p, "id"), &get(p, "permission"));
        json_stringify(arr.as_ref())
    } else {
        String::new()
    };
    if get_data(&node, "member").as_deref() == Some(key.as_str()) {
        return;
    }
    set_data(&node, "member", &key);
    replace_children_empty(&node);
    set_prop_hidden(&node, key.is_empty());
    if key.is_empty() {
        return;
    }
    let selector = make_el("select", "member-permission", None);
    for mode in ["read", "write"] {
        let opt = ui_option(move || permission_label(mode), mode);
        call(selector.as_ref(), "add", &[opt]);
    }
    let current_perm = get_str(p, "permission");
    set_value(&selector, &current_perm);
    let label = make_el("label", "", None);
    set_ui_label_with_control(&label, || dom::t("permission.defaultOpen"), &selector);

    let p_save = p.clone();
    let sel_save = selector.clone();
    let save = make_button_async("", "save-member", move |btn| {
        change_member_inner(p_save.clone(), get_value(&sel_save), Some(btn))
    });
    set_form_ink(&save, || dom::t("permission.save"), Some("confirm"), None);
    set_prop_disabled(&save, true);

    let sel_change = selector.clone();
    let save_change = save.clone();
    set_onchange(&selector, move |_| {
        set_prop_disabled(&save_change, get_value(&sel_change) == current_perm);
    });
    let row = make_el("div", "access-row", None);
    append_nodes(&row, &[label.into(), save.into()]);
    append_nodes(&node, &[row.into()]);
}
