use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

use crate::{dom, runtime};

use super::helpers::{
    append_node, bind_ui_label, el, error_status, focus_default, focus_prevent_scroll, get_bool,
    get_opt_str, get_str, icon, ink_motion, input_value, is_conflict_error, is_disabled, is_hex64,
    is_inert, is_owner, is_valid_agent_id, js_error, make_button, permission_label, person_label,
    promise_void, public_id, replace_children_empty, scroll_into_view_block, set_disabled,
    set_form_ink, set_hidden, set_inert, set_input_value, set_ui_label, set_ui_label_clear,
    set_ui_label_with_controls, strict_eq,
};

fn room_info_visible() -> bool {
    get_bool(&runtime::read("roomInfo"), "visible")
}

pub fn can_manage_room() -> bool {
    if !is_owner() {
        return false;
    }
    let active = runtime::read("active");
    if !active.is_truthy() {
        return false;
    }
    let room = dom::get(&active, "room");
    !get_bool(&room, "archived")
}

pub fn editing_room(edit: &JsValue) -> bool {
    if !edit.is_truthy() {
        return false;
    }
    let current = runtime::read("roomEdit");
    if !strict_eq(edit, &current) {
        return false;
    }
    let active = runtime::read("active");
    let view = dom::get(edit, "view");
    if !strict_eq(&active, &view) {
        return false;
    }
    if !can_manage_room() || !room_info_visible() {
        return false;
    }
    !is_inert(&runtime::id("room-info"))
}

pub fn permission_button(id: &str) -> Option<web_sys::Element> {
    let list = dom::document()
        .query_selector_all("#room-participants [data-seat]")
        .ok()?;
    let len = list.length();
    for i in 0..len {
        let Some(node) = list.item(i) else {
            continue;
        };
        let Ok(el) = node.dyn_into::<web_sys::Element>() else {
            continue;
        };
        if el.get_attribute("data-seat").as_deref() == Some(id) {
            return Some(el);
        }
    }
    None
}

pub fn close_room_editor(restore: bool) {
    let edit = runtime::read("roomEdit");
    if !edit.is_truthy() {
        return;
    }
    let trigger_val = dom::get(&edit, "trigger");
    let trigger = trigger_val.dyn_into::<web_sys::Element>().ok();
    let invite = get_bool(&edit, "invite");
    let panel_val = dom::get(&edit, "panel");
    let panel = panel_val.dyn_into::<web_sys::Element>().ok();

    runtime::write("roomEdit", &JsValue::NULL);

    if let Some(ref t) = trigger {
        let _ = t.set_attribute("aria-expanded", "false");
    }
    if invite {
        if let Some(ref p) = panel {
            set_hidden(p, true);
            set_inert(p, false);
        }
        let search = runtime::id("seat-search");
        set_hidden(&search, true);
        set_input_value(&search, "");
        set_ui_label_clear(&runtime::id("seat-feedback"));
        replace_children_empty(&runtime::id("seats"));
        let muse = runtime::id("room-muse-seat");
        replace_children_empty(&muse);
        set_hidden(&muse, true);
    } else {
        if let Some(ref t) = trigger {
            let _ = t.remove_attribute("aria-controls");
        }
        if let Some(ref p) = panel {
            p.remove();
        }
    }
    if restore {
        let target = match trigger {
            Some(ref t) if t.is_connected() => t.clone(),
            _ => runtime::id("room-invite"),
        };
        focus_prevent_scroll(&target);
    }
}

pub fn open_room_editor(trigger: web_sys::Element, id: JsValue) {
    let current = runtime::read("roomEdit");
    if !can_manage_room() || !room_info_visible() || get_bool(&current, "saving") {
        return;
    }
    let toggle = trigger.get_attribute("aria-expanded").as_deref() == Some("true");
    close_room_editor(toggle);
    if toggle {
        return;
    }
    set_ui_label_clear(&runtime::id("participant-change"));
    focus_prevent_scroll(&trigger);
    let invite = id.is_null() || id.is_undefined();
    let panel = if invite {
        runtime::id("room-invitation")
    } else {
        el("div", "seat-disclosure", None)
    };
    let status = if invite {
        runtime::id("seat-feedback")
    } else {
        el("p", "seat-status", None)
    };
    if !invite {
        let _ = status.set_attribute("role", "status");
        panel.set_id("room-permission");
        append_node(&panel, status.as_ref());
        if let Ok(Some(li)) = trigger.closest("li") {
            append_node(&li, panel.as_ref());
        }
        let _ = trigger.set_attribute("aria-controls", &panel.id());
    }
    set_hidden(&panel, false);
    let _ = trigger.set_attribute("aria-expanded", "true");
    let active = runtime::read("active");
    let edit = runtime::obj(&[
        ("view", active),
        ("id", id),
        ("invite", JsValue::from_bool(invite)),
        ("trigger", trigger.into()),
        ("panel", panel.clone().into()),
        ("status", status.into()),
    ]);
    runtime::write("roomEdit", &edit);
    let _ = load_room_seats(edit);
    let frames = runtime::obj(&[
        ("opacity", js_sys::Array::of2(&0.into(), &1.into()).into()),
        (
            "translate",
            js_sys::Array::of2(&"0 -7px".into(), &"0".into()).into(),
        ),
        (
            "scale",
            js_sys::Array::of2(&".98".into(), &"1".into()).into(),
        ),
    ]);
    ink_motion(&panel, frames, 185.0);
}

pub fn room_muse_candidate(value: &JsValue) -> JsValue {
    if !value.is_truthy() {
        return JsValue::NULL;
    }
    let status = get_str(value, "status");
    if !matches!(
        status.as_str(),
        "available" | "pending" | "active" | "paused"
    ) {
        return JsValue::NULL;
    }
    let permission = get_str(value, "permission");
    if !matches!(permission.as_str(), "none" | "read" | "write") {
        return JsValue::NULL;
    }
    let Some(agent_id) = get_opt_str(value, "agent_id") else {
        return JsValue::NULL;
    };
    if !is_valid_agent_id(&agent_id) {
        return JsValue::NULL;
    }
    let invite_val = dom::get(value, "invite_id");
    let invite_is_null = invite_val.is_null();
    let invite_valid = if invite_is_null {
        true
    } else if let Some(s) = invite_val.as_string() {
        is_hex64(&s)
    } else {
        false
    };
    if !invite_valid {
        return JsValue::NULL;
    }
    if status == "available" && !invite_is_null {
        return JsValue::NULL;
    }
    if matches!(status.as_str(), "pending" | "active") && invite_is_null {
        return JsValue::NULL;
    }
    value.clone()
}

pub fn draw_room_muse(edit: &JsValue, restore: bool) {
    let panel = runtime::id("room-muse-seat");
    let value = dom::get(edit, "muse");
    set_hidden(&panel, !value.is_truthy());
    replace_children_empty(&panel);
    if !value.is_truthy() {
        return;
    }
    let status = get_str(&value, "status");
    let permission = get_str(&value, "permission");
    let invite_id = dom::get(&value, "invite_id");

    let text = el("p", "seat-status", None);
    let _ = text.set_attribute("role", "status");
    let status_key = format!("room.muse.{status}");
    set_ui_label(&text, move || dom::t(&status_key));

    let buttons = el("div", "actions", None);
    let make = |label: &str, perm: Option<&str>| {
        let btn: web_sys::HtmlButtonElement = el("button", "mini", None).unchecked_into();
        btn.set_type("button");
        let key = format!("room.muse.{label}");
        set_ui_label(btn.as_ref(), move || dom::t(&key));
        btn.set_disabled(get_bool(edit, "saving"));
        let edit_c = edit.clone();
        let value_c = value.clone();
        let perm_c = perm.map(JsValue::from_str).unwrap_or(JsValue::NULL);
        dom::listen(btn.as_ref(), "click", move |_| {
            let _ = mutate_room_muse(edit_c.clone(), value_c.clone(), perm_c.clone());
        });
        append_node(&buttons, btn.as_ref());
    };
    if status == "available" {
        if permission == "none" {
            make("read", Some("read"));
            make("write", Some("write"));
        } else {
            make("join", Some(&permission));
        }
    } else if invite_id.is_truthy() {
        make("cancel", None);
    }
    if status == "paused" {
        let review: web_sys::HtmlAnchorElement = el("a", "mini", None).unchecked_into();
        review.set_href("/connectors/muse/regular/service");
        set_ui_label(review.as_ref(), || dom::t("room.muse.settings"));
        append_node(&buttons, review.as_ref());
    }
    append_node(&panel, text.as_ref());
    append_node(&panel, buttons.as_ref());
    if restore {
        focus_prevent_scroll(&panel);
    }
}

pub fn mutate_room_muse(edit: JsValue, value: JsValue, permission: JsValue) -> js_sys::Promise {
    promise_void(async move {
        if !editing_room(&edit)
            || !strict_eq(&dom::get(&edit, "muse"), &value)
            || get_bool(&edit, "saving")
            || get_bool(&edit, "loading")
        {
            return;
        }
        let cancel = permission.is_null();
        let has_invite = dom::get(&value, "invite_id").is_truthy();
        let status = get_str(&value, "status");
        if if cancel {
            !has_invite
        } else {
            status != "available"
        } {
            return;
        }
        let op = if cancel { "cancel" } else { "invite" };
        let room_id = dom::get(&dom::get(&edit, "view"), "id");
        dom::set(&edit, "saving", &JsValue::TRUE);
        draw_room_muse(&edit, true);

        let path = format!("/connectors/muse/wake/v2/{op}");
        let body = if cancel {
            runtime::obj(&[
                ("room_id", room_id.clone()),
                ("invite_id", dom::get(&value, "invite_id")),
            ])
        } else {
            runtime::obj(&[
                ("room_id", room_id.clone()),
                ("permission", permission),
                ("expected_permission", dom::get(&value, "permission")),
            ])
        };
        let opts = runtime::obj(&[("checkSessionOnDenied", JsValue::TRUE)]);
        let res = runtime::request("request", &[JsValue::from_str(&path), body, opts]).await;
        let ok = match res {
            Ok(ref result) => {
                let invited = dom::get(result, "invited");
                strict_eq(&invited, &JsValue::from_bool(!cancel))
            }
            Err(_) => false,
        };
        if !ok && editing_room(&edit) {
            set_ui_label(&runtime::id("participant-change"), || {
                dom::t("room.muse.unknown")
            });
        }
        dom::set(&edit, "saving", &JsValue::FALSE);
        if editing_room(&edit) {
            let _ = wasm_bindgen_futures::JsFuture::from(load_room_seats(edit.clone())).await;
            if editing_room(&edit) {
                let _ = runtime::request("participants", &[JsValue::TRUE, room_id]).await;
            }
        }
    })
}

fn valid_seat(p: &JsValue, me_id: &str) -> bool {
    if !p.is_object() || p.is_null() {
        return false;
    }
    let role = get_str(p, "role");
    if !matches!(role.as_str(), "member" | "agent") {
        return false;
    }
    let permission = get_str(p, "permission");
    if !matches!(permission.as_str(), "none" | "read" | "write") {
        return false;
    }
    let Some(id) = get_opt_str(p, "id") else {
        return false;
    };
    if id.is_empty() || id == me_id {
        return false;
    }
    let Some(display_name) = get_opt_str(p, "display_name") else {
        return false;
    };
    if display_name.is_empty() {
        return false;
    }
    let handle = dom::get(p, "handle");
    handle.is_null() || handle.is_undefined() || handle.is_string()
}

pub fn load_room_seats(edit: JsValue) -> js_sys::Promise {
    promise_void(async move {
        if !editing_room(&edit) || get_bool(&edit, "loading") {
            return;
        }
        dom::set(&edit, "loading", &JsValue::TRUE);
        let status_el: web_sys::Element = dom::get(&edit, "status").unchecked_into();
        set_ui_label(&status_el, || dom::t("common.loading"));
        let room_id = dom::get(&dom::get(&edit, "view"), "id");
        let invite = get_bool(&edit, "invite");

        let payload = if invite {
            runtime::obj(&[
                ("room_id", room_id.clone()),
                ("include_muse_invite", JsValue::TRUE),
            ])
        } else {
            runtime::obj(&[("room_id", room_id.clone())])
        };

        let result =
            match runtime::request("api", &[JsValue::from_str("admin_access"), payload]).await {
                Ok(res) => {
                    if !editing_room(&edit) {
                        dom::set(&edit, "loading", &JsValue::FALSE);
                        return;
                    }
                    let me_id = get_str(&runtime::read("me"), "id");
                    let seats_val = dom::get(&res, "seats");
                    let valid = strict_eq(&dom::get(&res, "room_id"), &room_id)
                        && js_sys::Array::is_array(&seats_val)
                        && {
                            let arr = seats_val.unchecked_ref::<js_sys::Array>();
                            (0..arr.length()).all(|i| valid_seat(&arr.get(i), &me_id))
                        };
                    if valid {
                        Ok(res)
                    } else {
                        Err(js_error("room seats"))
                    }
                }
                Err(err) => Err(err),
            };

        match result {
            Ok(res) => {
                let seats = dom::get(&res, "seats").unchecked_into::<js_sys::Array>();
                if invite {
                    let muse = room_muse_candidate(&dom::get(&res, "muse_invite"));
                    let muse_agent_id = if muse.is_truthy() {
                        get_opt_str(&muse, "agent_id")
                    } else {
                        None
                    };
                    dom::set(&edit, "muse", &muse);
                    draw_room_muse(&edit, false);
                    let candidates = js_sys::Array::new();
                    for i in 0..seats.length() {
                        let p = seats.get(i);
                        if get_str(&p, "permission") == "none" {
                            let pid = get_opt_str(&p, "id");
                            if muse_agent_id.is_none() || pid != muse_agent_id {
                                candidates.push(&p);
                            }
                        }
                    }
                    dom::set(&edit, "candidates", candidates.as_ref());
                    draw_invitees(&edit);
                } else {
                    let edit_id = dom::get(&edit, "id");
                    let mut found = None;
                    for i in 0..seats.length() {
                        let p = seats.get(i);
                        if strict_eq(&dom::get(&p, "id"), &edit_id)
                            && get_str(&p, "permission") != "none"
                        {
                            found = Some(p);
                            break;
                        }
                    }
                    let trigger_connected = dom::get(&edit, "trigger")
                        .dyn_into::<web_sys::Element>()
                        .map(|t| t.is_connected())
                        .unwrap_or(false);
                    if let (Some(person), true) = (found, trigger_connected) {
                        set_ui_label_clear(&status_el);
                        let form = room_seat_form(&edit, &person);
                        if let Ok(panel) = dom::get(&edit, "panel").dyn_into::<web_sys::Element>() {
                            append_node(&panel, form.as_ref());
                        }
                        let frames = runtime::obj(&[
                            ("opacity", js_sys::Array::of2(&0.into(), &1.into()).into()),
                            (
                                "translate",
                                js_sys::Array::of2(&"0 -5px".into(), &"0".into()).into(),
                            ),
                        ]);
                        ink_motion(&form, frames, 170.0);
                        scroll_into_view_block(&form, "nearest");
                    } else {
                        close_room_editor(true);
                        set_ui_label(&runtime::id("participant-change"), || {
                            dom::t("room.membersChanged")
                        });
                        let _ = runtime::request("participants", &[JsValue::TRUE, room_id]).await;
                    }
                }
            }
            Err(error) => {
                if editing_room(&edit) {
                    if invite {
                        dom::set(&edit, "muse", &JsValue::NULL);
                        draw_room_muse(&edit, false);
                    }
                    let edit_retry = edit.clone();
                    let retry = make_button("", "mini", move || {
                        if let Ok(trigger) =
                            dom::get(&edit_retry, "trigger").dyn_into::<web_sys::Element>()
                        {
                            focus_prevent_scroll(&trigger);
                        }
                        load_room_seats(edit_retry.clone()).into()
                    });
                    set_ui_label(&retry, || dom::t("common.retry"));
                    let key = if invite {
                        "room.inviteeSearchFailed"
                    } else {
                        "permission.loadFailed"
                    };
                    set_ui_label_with_controls(&status_el, move || dom::t(key), &[retry.into()]);
                    if error_status(&error) == Some(404.0) {
                        let _ = runtime::invoke("invalidate", &[JsValue::from_f64(0.0)]);
                    }
                }
            }
        }
        dom::set(&edit, "loading", &JsValue::FALSE);
    })
}

pub fn draw_invitees(edit: &JsValue) {
    let candidates_val = dom::get(edit, "candidates");
    if !candidates_val.is_truthy() {
        return;
    }
    let candidates = candidates_val.unchecked_into::<js_sys::Array>();
    let field = runtime::id("seat-search");
    let list = runtime::id("seats");
    let field_value = input_value(&field);
    set_hidden(&field, candidates.length() < 7 && field_value.is_empty());
    let query = field_value.trim().to_lowercase();

    let rows = js_sys::Array::new();
    for i in 0..candidates.length() {
        let person = candidates.get(i);
        let haystack = format!(
            "{} @{}",
            get_str(&person, "display_name"),
            public_id(&person)
        )
        .to_lowercase();
        if !haystack.contains(&query) {
            continue;
        }
        let row = el("li", "", None);
        let role = get_str(&person, "role");
        let _ = row.set_attribute("data-role", &role);

        let action: web_sys::HtmlButtonElement = el("button", "seat-pick", None).unchecked_into();
        action.set_type("button");
        let _ = action.set_attribute("aria-expanded", "false");
        let caption = dom::document().create_text_node("");
        append_node(action.as_ref(), caption.as_ref());
        let icon_node = icon("down-icon");
        if let Ok(n) = icon_node.dyn_into::<web_sys::Node>() {
            append_node(action.as_ref(), &n);
        }

        let action_label = action.clone();
        let caption_label = caption.clone();
        let person_label_val = person.clone();
        bind_ui_label(action.as_ref(), move || {
            caption_label.set_data(&dom::t("common.chooseLabel"));
            let name = person_label(&person_label_val);
            let aria = dom::tr(
                "room.pickParticipant",
                &[("name", JsValue::from_str(&name))],
            );
            let _ = action_label.set_attribute("aria-label", &aria);
        });

        let item = runtime::invoke("inviteePerson", &[person.clone(), action.clone().into()]);
        if let Ok(node) = item.dyn_into::<web_sys::Node>() {
            append_node(&row, &node);
        }

        let edit_c = edit.clone();
        let person_c = person.clone();
        let list_c = list.clone();
        let row_c = row.clone();
        let action_c = action.clone();
        dom::listen(action.as_ref(), "click", move |_| {
            if !editing_room(&edit_c) || get_bool(&edit_c, "saving") {
                return;
            }
            let was_open = action_c.get_attribute("aria-expanded").as_deref() == Some("true");
            if let Ok(Some(choices)) = list_c.query_selector(".seat-choices") {
                choices.remove();
            }
            if let Ok(Some(previous)) = list_c.query_selector(".seat-pick[aria-expanded=true]") {
                let _ = previous.set_attribute("aria-expanded", "false");
                let _ = previous.remove_attribute("aria-controls");
            }
            if was_open {
                return;
            }
            let form = room_seat_form(&edit_c, &person_c);
            form.set_id("room-invite-options");
            let _ = action_c.set_attribute("aria-controls", &form.id());
            let _ = action_c.set_attribute("aria-expanded", "true");
            append_node(&row_c, form.as_ref());
            let frames = runtime::obj(&[
                ("opacity", js_sys::Array::of2(&0.into(), &1.into()).into()),
                (
                    "translate",
                    js_sys::Array::of2(&"0 -5px".into(), &"0".into()).into(),
                ),
            ]);
            ink_motion(&form, frames, 170.0);
            scroll_into_view_block(&form, "nearest");
        });

        rows.push(row.as_ref());
    }

    list.replace_children_with_node_0();
    for i in 0..rows.length() {
        if let Ok(node) = rows.get(i).dyn_into::<web_sys::Node>() {
            append_node(&list, &node);
        }
    }

    let status_el: web_sys::Element = dom::get(edit, "status").unchecked_into();
    let has_muse = dom::get(edit, "muse").is_truthy();
    if rows.length() > 0 || (query.is_empty() && has_muse) {
        set_ui_label_clear(&status_el);
    } else {
        let key = if query.is_empty() {
            "room.noInvitees"
        } else {
            "room.noMatchingInvitees"
        };
        set_ui_label(&status_el, move || dom::t(key));
    }
}

fn selected_permission(form: &web_sys::Element) -> String {
    if let Ok(Some(checked)) = form.query_selector("input[name='permission']:checked") {
        if let Ok(input) = checked.dyn_into::<web_sys::HtmlInputElement>() {
            return input.value();
        }
    }
    String::new()
}

pub fn room_seat_form(edit: &JsValue, person: &JsValue) -> web_sys::Element {
    let invite = get_bool(edit, "invite");
    let current_permission = get_str(person, "permission");
    let label_text = person_label(person);
    let form = el("form", "seat-choices", None);
    let form_label = form.clone();
    let key = if invite {
        "room.inviteNamed"
    } else {
        "permission.named"
    };
    bind_ui_label(&form, move || {
        let aria = dom::tr(key, &[("name", JsValue::from_str(&label_text))]);
        let _ = form_label.set_attribute("aria-label", &aria);
    });

    let choices = el("fieldset", "seat-options", None);
    let choices_label = choices.clone();
    bind_ui_label(&choices, move || {
        let _ = choices_label.set_attribute("aria-label", &dom::t("permission.room"));
    });

    for value in ["read", "write"] {
        let option = el("label", "", None);
        let radio: web_sys::HtmlInputElement = el("input", "", None).unchecked_into();
        radio.set_type("radio");
        radio.set_name("permission");
        radio.set_value(value);
        let expected = if invite {
            "read"
        } else {
            current_permission.as_str()
        };
        radio.set_checked(value == expected);
        let val_s = value;
        set_ui_label(&option, move || permission_label(val_s));
        let _ = option.prepend_with_node_1(radio.as_ref());
        append_node(&choices, option.as_ref());
    }

    let footer = el("div", "row seat-footer", None);
    let submit = el("button", "primary", None);
    let submit_key = if invite {
        "room.inviteSubmit"
    } else {
        "common.save"
    };
    let submit_mark = if invite { None } else { Some("confirm") };
    set_form_ink(&submit, move || dom::t(submit_key), submit_mark);
    set_disabled(&submit, !invite);

    let form_change = form.clone();
    let submit_change = submit.clone();
    let current_perm_change = current_permission.clone();
    dom::listen(form.as_ref(), "change", move |_| {
        let selected = selected_permission(&form_change);
        set_disabled(&submit_change, selected == current_perm_change);
    });

    let edit_sub = edit.clone();
    let person_sub = person.clone();
    let form_sub = form.clone();
    let submit_sub = submit.clone();
    let current_perm_sub = current_permission.clone();
    dom::listen(form.as_ref(), "submit", move |event| {
        event.prevent_default();
        let permission = selected_permission(&form_sub);
        if !is_disabled(&submit_sub)
            && matches!(permission.as_str(), "read" | "write")
            && permission != current_perm_sub
        {
            let _ = save_room_seat(
                edit_sub.clone(),
                person_sub.clone(),
                form_sub.clone(),
                permission,
            );
        }
    });

    let secondary = if invite {
        el("p", "", None)
    } else {
        let edit_rm = edit.clone();
        let person_rm = person.clone();
        let form_rm = form.clone();
        make_button("", "danger remove-seat", move || {
            save_room_seat(
                edit_rm.clone(),
                person_rm.clone(),
                form_rm.clone(),
                "none".to_string(),
            )
            .into()
        })
    };
    let sec_key = if invite {
        "room.historyFromInvite"
    } else {
        "room.removeSeat"
    };
    set_ui_label(&secondary, move || dom::t(sec_key));
    append_node(&footer, secondary.as_ref());
    append_node(&footer, submit.as_ref());
    append_node(&form, choices.as_ref());
    append_node(&form, footer.as_ref());
    form
}

pub fn save_room_seat(
    edit: JsValue,
    person: JsValue,
    form: web_sys::Element,
    permission: String,
) -> js_sys::Promise {
    promise_void(async move {
        if !editing_room(&edit) || !form.is_connected() || get_bool(&edit, "saving") {
            return;
        }
        let view = dom::get(&edit, "view");
        let room_id = dom::get(&view, "id");
        let room = dom::get(&view, "room");
        let room_name = get_str(&room, "name");
        let invite = get_bool(&edit, "invite");
        let label = person_label(&person);
        let prompt_key = if permission == "none" {
            "room.removeSeatPrompt"
        } else if invite {
            "room.inviteSeatPrompt"
        } else {
            "permission.changeNamed"
        };
        let change = dom::tr(
            prompt_key,
            &[
                ("name", JsValue::from_str(&label)),
                ("room", JsValue::from_str(&room_name)),
                (
                    "permission",
                    JsValue::from_str(&permission_label(&permission)),
                ),
            ],
        );
        let me = runtime::read("me");
        let warning = if get_bool(&me, "inbox_supported")
            && get_str(&person, "role") == "agent"
            && permission == "none"
        {
            format!("\n{}", dom::t("permission.inboxCleanup"))
        } else {
            String::new()
        };
        let full_prompt = format!("{change}{warning}");
        let confirmed = web_sys::window()
            .and_then(|w| w.confirm_with_message(&full_prompt).ok())
            .unwrap_or(false);
        if !confirmed {
            return;
        }
        dom::set(&edit, "saving", &JsValue::TRUE);
        if let Ok(panel) = dom::get(&edit, "panel").dyn_into::<web_sys::Element>() {
            set_inert(&panel, true);
        }

        let person_id = dom::get(&person, "id");
        let person_name = get_str(&person, "display_name");
        let expected_permission = dom::get(&person, "permission");
        let payload = runtime::obj(&[
            ("room_id", room_id.clone()),
            ("id", person_id.clone()),
            ("permission", JsValue::from_str(&permission)),
            ("expected_permission", expected_permission),
        ]);

        let message =
            match runtime::request("api", &[JsValue::from_str("admin_grant"), payload]).await {
                Ok(result) => {
                    if strict_eq(&dom::get(&result, "ok"), &JsValue::TRUE) {
                        if invite {
                            ("room.seatInvited", Some(person_name))
                        } else if permission == "none" {
                            ("room.seatRemoved", Some(person_name))
                        } else {
                            ("permission.changedFor", Some(person_name))
                        }
                    } else {
                        ("permission.saveUnconfirmed", None)
                    }
                }
                Err(error) => {
                    if is_conflict_error(&error) {
                        ("permission.conflict", None)
                    } else {
                        ("permission.saveUnconfirmed", None)
                    }
                }
            };

        if strict_eq(&runtime::read("roomEdit"), &edit) {
            if let Ok(panel) = dom::get(&edit, "panel").dyn_into::<web_sys::Element>() {
                set_inert(&panel, false);
            }
        }
        if !strict_eq(&runtime::read("active"), &view) || !can_manage_room() || !room_info_visible()
        {
            return;
        }
        let restore = strict_eq(&runtime::read("roomEdit"), &edit);
        if restore {
            close_room_editor(true);
        }
        if !runtime::read("roomEdit").is_truthy() {
            let (key, name_opt) = message;
            set_ui_label(&runtime::id("participant-change"), move || match name_opt {
                Some(ref name) => dom::tr(key, &[("name", JsValue::from_str(name))]),
                None => dom::t(key),
            });
        }
        let focus = dom::document().active_element();
        let _ = runtime::request("participants", &[JsValue::TRUE, room_id]).await;
        let current_focus = dom::document().active_element();
        let body_el: Option<web_sys::Element> = dom::document().body().map(|b| b.unchecked_into());
        let focus_unchanged = match (&current_focus, &focus, &body_el) {
            (Some(cf), Some(f), _) if cf == f => true,
            (Some(cf), _, Some(b)) if cf == b => true,
            (None, None, _) => true,
            _ => false,
        };
        if restore
            && strict_eq(&runtime::read("active"), &view)
            && room_info_visible()
            && !runtime::read("roomEdit").is_truthy()
            && focus_unchanged
        {
            let target = person_id
                .as_string()
                .and_then(|id| permission_button(&id))
                .unwrap_or_else(|| runtime::id("room-invite"));
            focus_default(&target);
        }
    })
}
