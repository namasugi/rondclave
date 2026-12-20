use std::collections::HashMap;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

use crate::dom::{self, call, get};
use crate::runtime;

use super::inbox::draw_inbox_agents;
use super::util::*;

pub fn draw_access(access: &JsValue, agents: &JsValue) -> Result<(), JsValue> {
    let invites_val = get(access, "invites");
    let members_val = get(access, "members");
    let rules_val = get(access, "grants");
    let (Some(invites), Some(members), Some(rules)) = (
        to_array(&invites_val),
        to_array(&members_val),
        to_array(&rules_val),
    ) else {
        return Err(throw_error("access"));
    };

    let invite_id = runtime::read("inviteId");
    if is_truthy(&invite_id) {
        let mut still_issued = false;
        for i in 0..invites.length() {
            let item = invites.get(i);
            if strict_eq(&get(&item, "id"), &invite_id)
                && get(&item, "status").as_string().as_deref() == Some("issued")
            {
                still_issued = true;
                break;
            }
        }
        if !still_issued {
            runtime::invoke("clearInvite", &[]);
        }
    }

    let inbox_dlg = runtime::read("inbox");
    if !get_bool(&inbox_dlg, "open") {
        let mut pending = 0u32;
        for i in 0..invites.length() {
            let item = invites.get(i);
            if get(&item, "status").as_string().as_deref() == Some("pending") {
                pending += 1;
            }
        }
        runtime::invoke("showBadge", &[JsValue::from_f64(pending as f64)]);
    }

    let roster = js_sys::Array::new();
    for i in 0..members.length() {
        roster.push(&members.get(i));
    }
    if let Some(agents_arr) = to_array(agents) {
        for i in 0..agents_arr.length() {
            let a = agents_arr.get(i);
            if !get_bool(&a, "disabled") {
                let entry = runtime::obj(&[
                    ("id", get(&a, "id")),
                    ("display_name", get(&a, "display_name")),
                    ("permission", JsValue::from_str("write")),
                    ("agent", JsValue::TRUE),
                ]);
                roster.push(&entry);
            }
        }
    }

    let rooms_val = runtime::read("rooms");
    let rooms = to_array(&rooms_val).unwrap_or_default();
    let room_ids = js_sys::Array::new_with_length(rooms.length());
    for i in 0..rooms.length() {
        room_ids.set(i, get(&rooms.get(i), "id"));
    }
    room_ids.sort();

    let snap_arr = js_sys::Array::of3(access, roster.as_ref(), room_ids.as_ref());
    let snapshot = json_stringify(snap_arr.as_ref());
    if runtime::read("accessSnapshot").as_string().as_deref() == Some(snapshot.as_str()) {
        return Ok(());
    }
    runtime::write("accessSnapshot", &JsValue::from_str(&snapshot));
    runtime::write("grants", rules.as_ref());
    runtime::write("grantRoster", roster.as_ref());
    draw_inbox_agents(roster.as_ref());

    let issued_nodes = js_sys::Array::new();
    for i in 0..invites.length() {
        let item = invites.get(i);
        if get(&item, "status").as_string().as_deref() == Some("issued") {
            let node = runtime::invoke("issuedLink", &[item]);
            issued_nodes.push(&node);
        }
    }
    let invites_el = runtime::id("invites");
    call(
        invites_el.as_ref(),
        "replaceChildren",
        &issued_nodes.to_vec(),
    );
    let invites_heading = runtime::id("people-links-heading");
    let no_invites = invites_el.child_element_count() == 0;
    set_prop_hidden(&invites_heading, no_invites);
    set_prop_hidden(&runtime::id("people-no-links"), !no_invites);

    let grant_empty = rooms.length() == 0 || roster.length() == 0;
    set_prop_hidden(&runtime::id("grant-note"), grant_empty);
    set_prop_hidden(&runtime::id("grant"), grant_empty);

    let grant_room = runtime::id("grant-room");
    let grant_person = runtime::id("grant-person");
    let prev_room_id = get_value(&grant_room);
    let prev_person_id = get_value(&grant_person);

    let mut room_opts = Vec::with_capacity(rooms.length() as usize + 1);
    room_opts.push(ui_option(|| dom::t("participants.selectRoom"), ""));
    for i in 0..rooms.length() {
        let r = rooms.get(i);
        let rid = get_str(&r, "id");
        room_opts.push(ui_option(
            move || {
                dom::tr(
                    "sidebar.roomLabel",
                    &[
                        ("scope", JsValue::from_str(&scope_label(&r))),
                        ("name", get(&r, "name")),
                    ],
                )
            },
            &rid,
        ));
    }
    replace_children(&grant_room, &room_opts);

    let mut name_counts: HashMap<String, usize> = HashMap::new();
    for i in 0..roster.length() {
        let p = roster.get(i);
        let dn = get_str(&p, "display_name");
        *name_counts.entry(dn).or_insert(0) += 1;
    }

    let mut person_opts = Vec::with_capacity(roster.length() as usize + 1);
    person_opts.push(ui_option(|| dom::t("participants.selectPerson"), ""));
    for i in 0..roster.length() {
        let p = roster.get(i);
        let pid = get_str(&p, "id");
        let dn = get_str(&p, "display_name");
        let dup = name_counts.get(&dn).copied().unwrap_or(0) > 1;
        let is_agent = get_bool(&p, "agent");
        person_opts.push(ui_option(
            move || {
                let gap = if current_locale() == "ja" {
                    "・"
                } else {
                    " · "
                };
                let mut out = String::new();
                if is_agent {
                    out.push_str(&dom::t("common.agent"));
                    out.push_str(gap);
                }
                out.push_str(&dn);
                if dup {
                    out.push_str(gap);
                    out.push('@');
                    out.push_str(&as_js_string(&runtime::invoke(
                        "publicID",
                        std::slice::from_ref(&p),
                    )));
                }
                out
            },
            &pid,
        ));
    }
    replace_children(&grant_person, &person_opts);

    let has_prev_room = (0..rooms.length())
        .any(|i| get(&rooms.get(i), "id").as_string().as_deref() == Some(prev_room_id.as_str()));
    if has_prev_room {
        set_value(&grant_room, &prev_room_id);
    }
    let has_prev_person = (0..roster.length())
        .any(|i| get(&roster.get(i), "id").as_string().as_deref() == Some(prev_person_id.as_str()));
    if has_prev_person {
        set_value(&grant_person, &prev_person_id);
    }
    update_grant(&JsValue::UNDEFINED);
    Ok(())
}

pub fn update_grant(event: &JsValue) -> JsValue {
    let grant_room_val = get_value(&runtime::id("grant-room"));
    let grant_person_val = get_value(&runtime::id("grant-person"));

    let rooms_val = runtime::read("rooms");
    let rooms = to_array(&rooms_val).unwrap_or_default();
    let room = (0..rooms.length())
        .map(|i| rooms.get(i))
        .find(|r| get(r, "id").as_string().as_deref() == Some(grant_room_val.as_str()));

    let roster_val = runtime::read("grantRoster");
    let roster = to_array(&roster_val).unwrap_or_default();
    let person = (0..roster.length())
        .map(|i| roster.get(i))
        .find(|p| get(p, "id").as_string().as_deref() == Some(grant_person_val.as_str()));

    let selector = runtime::id("grant-permission");
    let save = runtime::id("save-grant");
    set_prop_disabled(&save, true);

    let grants_val = runtime::read("grants");
    let disabled = !is_truthy(&grants_val) || room.is_none() || person.is_none();
    set_prop_disabled(&selector, disabled);
    let info = runtime::id("grant-info");
    if disabled {
        set_value(&selector, "none");
        set_form_ink(&save, || dom::t("permission.save"), Some("confirm"), None);
        if rooms.length() == 0 {
            set_ui_label_fn(&info, || dom::t("permission.roomFirst"));
        } else if roster.length() == 0 {
            set_ui_label_fn(&info, || dom::t("permission.participantFirst"));
        } else {
            clear_ui_label(&info);
        }
        return JsValue::UNDEFINED;
    }

    let room = room.unwrap();
    let person = person.unwrap();
    let pid = get(&person, "id");
    let rid = get(&room, "id");
    let grants = to_array(&grants_val).unwrap_or_default();
    let explicit = (0..grants.length())
        .map(|i| grants.get(i))
        .find(|g| strict_eq(&get(g, "id"), &pid) && strict_eq(&get(g, "room_id"), &rid));
    let has_explicit = explicit.is_some();
    let current = match explicit {
        Some(g) => {
            let perm = get(&g, "permission");
            if is_truthy(&perm) {
                as_js_string(&perm)
            } else if get(&room, "visibility").as_string().as_deref() == Some("open") {
                get_str(&person, "permission")
            } else {
                "none".to_string()
            }
        }
        None if get(&room, "visibility").as_string().as_deref() == Some("open") => {
            get_str(&person, "permission")
        }
        None => "none".to_string(),
    };

    let target = get(event, "target");
    let sel_js: JsValue = selector.clone().into();
    if !strict_eq(&target, &sel_js) {
        set_value(&selector, &current);
    }
    let permission = get_value(&selector);
    set_prop_disabled(&save, permission.is_empty() || permission == current);
    let new_seat = current == "none" && permission != "none";
    set_form_ink(
        &save,
        move || {
            dom::t(if new_seat {
                "room.inviteHere"
            } else {
                "permission.save"
            })
        },
        if new_seat { None } else { Some("confirm") },
        None,
    );
    let current_for_label = current;
    set_ui_label_fn(&info, move || {
        if new_seat {
            dom::t("room.historyFromInvite")
        } else {
            dom::tr(
                if has_explicit {
                    "permission.override"
                } else {
                    "permission.default"
                },
                &[(
                    "permission",
                    JsValue::from_str(&permission_label(&current_for_label)),
                )],
            )
        }
    });
    runtime::obj(&[
        ("room", room),
        ("person", person),
        ("permission", JsValue::from_str(&permission)),
    ])
}

pub fn bind_grant_controls() {
    for id in ["grant-room", "grant-person", "grant-permission"] {
        let el = runtime::id(id);
        set_onchange(&el, |ev| {
            let val: JsValue = ev.unchecked_into();
            update_grant(&val);
        });
    }
}
