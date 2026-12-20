mod agent_forms;
mod helpers;
mod room_editor;

use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

use crate::{dom, runtime};

use helpers::{
    get_bool, get_str, increment_global_u32, input_value, is_disabled, is_hex64, is_hidden,
    is_owner, notice, participant_name, permission_label, replace_children_empty, run_with_button,
    scroll_into_view_block, set_hidden, set_input_value, strict_eq,
};

const CLEAR_ON_DISCARD: [&str; 10] = [
    "title",
    "description",
    "messages",
    "reply-label",
    "speakers",
    "speaker-count",
    "turn-count",
    "turn-segments",
    "draft-files",
    "file-error",
];

#[wasm_bindgen(js_name = initKeys)]
pub fn init_keys() {
    let grant_form = runtime::id("grant");
    dom::listen(grant_form.as_ref(), "submit", |event| {
        event.prevent_default();
        let save_grant = runtime::id("save-grant");
        if !is_owner() || is_disabled(&save_grant) {
            return;
        }
        let target_arg = runtime::obj(&[("target", runtime::id("grant-permission").into())]);
        let target = runtime::invoke("updateGrant", &[target_arg]);
        if !target.is_truthy() || is_disabled(&save_grant) {
            return;
        }
        let room = dom::get(&target, "room");
        let person = dom::get(&target, "person");
        let permission = get_str(&target, "permission");
        let me = runtime::read("me");
        let warning = if get_bool(&me, "inbox_supported")
            && get_bool(&person, "agent")
            && permission == "none"
        {
            format!("\n{}", dom::t("permission.inboxCleanup"))
        } else {
            String::new()
        };
        let prior = runtime::read("accessSnapshot");
        let name = participant_name(&person);
        let room_name = get_str(&room, "name");
        let perm_label = permission_label(&permission);
        let prompt = format!(
            "{}{}",
            dom::tr(
                "permission.changeNamed",
                &[
                    ("name", JsValue::from_str(&name)),
                    ("room", JsValue::from_str(&room_name)),
                    ("permission", JsValue::from_str(&perm_label)),
                ],
            ),
            warning
        );
        let heading = save_grant.text_content().unwrap_or_default();
        let is_revoke = permission == "none";

        wasm_bindgen_futures::spawn_local(async move {
            let people_confirm = runtime::read("peopleConfirm");
            let ask_res = dom::call(
                &people_confirm,
                "ask",
                &[
                    save_grant.clone().into(),
                    JsValue::from_str(&heading),
                    JsValue::from_str(&name),
                    JsValue::from_str(&prompt),
                    JsValue::from_bool(is_revoke),
                ],
            );
            let confirmed =
                wasm_bindgen_futures::JsFuture::from(js_sys::Promise::resolve(&ask_res))
                    .await
                    .map(|v| v.is_truthy())
                    .unwrap_or(false);
            if !confirmed {
                return;
            }
            let room_id = dom::get(&room, "id");
            let person_id = dom::get(&person, "id");
            let selected_view = dom::call(&runtime::read("people"), "selectedView", &[]);
            if !strict_eq(&prior, &runtime::read("accessSnapshot"))
                || selected_view.as_string().as_deref() != Some("permissions")
                || input_value(&runtime::id("grant-room"))
                    != room_id.as_string().unwrap_or_default()
                || input_value(&runtime::id("grant-person"))
                    != person_id.as_string().unwrap_or_default()
                || !is_owner()
            {
                return;
            }
            let _ = wasm_bindgen_futures::JsFuture::from(run_with_button(
                move || {
                    wasm_bindgen_futures::future_to_promise(async move {
                        let payload = runtime::obj(&[
                            ("room_id", room_id),
                            ("id", person_id),
                            ("permission", JsValue::from_str(&permission)),
                        ]);
                        let result =
                            runtime::request("api", &[JsValue::from_str("admin_grant"), payload])
                                .await?;
                        if !strict_eq(&dom::get(&result, "ok"), &JsValue::TRUE) {
                            return Err(helpers::js_error("grant"));
                        }
                        runtime::write("roster", &JsValue::NULL);
                        notice(&dom::t("permission.updated"));
                        let _ = runtime::request("loadAgents", &[]).await?;
                        Ok(JsValue::UNDEFINED)
                    })
                },
                Some(save_grant),
            ))
            .await;
            let _ = runtime::invoke("updateGrant", &[]);
        });
    });

    let room_invite = runtime::id("room-invite");
    dom::listen(room_invite.as_ref(), "click", |_| {
        room_editor::open_room_editor(runtime::id("room-invite"), JsValue::UNDEFINED);
    });

    let seat_search = runtime::id("seat-search");
    dom::listen(seat_search.as_ref(), "input", |_| {
        let edit = runtime::read("roomEdit");
        if room_editor::editing_room(&edit)
            && get_bool(&edit, "invite")
            && !get_bool(&edit, "saving")
        {
            room_editor::draw_invitees(&edit);
        }
    });
}

#[wasm_bindgen(js_name = canManageRoom)]
pub fn can_manage_room() -> bool {
    room_editor::can_manage_room()
}

#[wasm_bindgen(js_name = editingRoom)]
pub fn editing_room(edit: JsValue) -> bool {
    room_editor::editing_room(&edit)
}

#[wasm_bindgen(js_name = permissionButton)]
pub fn permission_button(id: String) -> JsValue {
    room_editor::permission_button(&id)
        .map(JsValue::from)
        .unwrap_or(JsValue::UNDEFINED)
}

#[wasm_bindgen(js_name = closeRoomEditor)]
pub fn close_room_editor(restore: JsValue) {
    room_editor::close_room_editor(restore.is_truthy());
}

#[wasm_bindgen(js_name = openRoomEditor)]
pub fn open_room_editor(trigger: web_sys::Element, id: JsValue) {
    room_editor::open_room_editor(trigger, id);
}

#[wasm_bindgen(js_name = roomMuseCandidate)]
pub fn room_muse_candidate(value: JsValue) -> JsValue {
    room_editor::room_muse_candidate(&value)
}

#[wasm_bindgen(js_name = drawRoomMuse)]
pub fn draw_room_muse(edit: JsValue, restore: JsValue) {
    room_editor::draw_room_muse(&edit, restore.is_truthy());
}

#[wasm_bindgen(js_name = mutateRoomMuse)]
pub fn mutate_room_muse(edit: JsValue, value: JsValue, permission: JsValue) -> js_sys::Promise {
    room_editor::mutate_room_muse(edit, value, permission)
}

#[wasm_bindgen(js_name = loadRoomSeats)]
pub fn load_room_seats(edit: JsValue) -> js_sys::Promise {
    room_editor::load_room_seats(edit)
}

#[wasm_bindgen(js_name = drawInvitees)]
pub fn draw_invitees(edit: JsValue) {
    room_editor::draw_invitees(&edit);
}

#[wasm_bindgen(js_name = roomSeatForm)]
pub fn room_seat_form(edit: JsValue, person: JsValue) -> web_sys::Element {
    room_editor::room_seat_form(&edit, &person)
}

#[wasm_bindgen(js_name = saveRoomSeat)]
pub fn save_room_seat(
    edit: JsValue,
    person: JsValue,
    form: web_sys::Element,
    permission: String,
) -> js_sys::Promise {
    room_editor::save_room_seat(edit, person, form, permission)
}

#[wasm_bindgen(js_name = discardAccess)]
pub fn discard_access(removed: JsValue, changed: JsValue) {
    let changed = changed.is_truthy();
    let _ = runtime::invoke("dropCache", &[]);
    increment_global_u32("pageVersion");
    increment_global_u32("rosterGeneration");
    runtime::write("roster", &JsValue::NULL);
    let _ = runtime::invoke("closeMentions", &[]);

    let drafts = runtime::read("drafts");
    let active = runtime::read("active");
    let active_id = if active.is_truthy() {
        dom::get(&active, "id")
    } else {
        JsValue::UNDEFINED
    };
    let mut active_removed = false;

    if let Ok(Some(iter)) = js_sys::try_iter(&removed) {
        for item in iter {
            let Ok(room) = item else {
                continue;
            };
            let room_id = dom::get(&room, "id");
            if active.is_truthy() && strict_eq(&room_id, &active_id) {
                active_removed = true;
            }
            let draft = dom::call(&drafts, "get", std::slice::from_ref(&room_id));
            if draft.is_truthy() {
                let _ = runtime::invoke("discardFiles", &[draft]);
            }
            let _ = dom::call(&drafts, "delete", &[room_id]);
        }
    }

    replace_children_empty(&runtime::id("results"));
    runtime::id("search-info").set_text_content(Some(""));

    if active.is_truthy() && !changed && !active_removed {
        return;
    }
    if active.is_truthy() {
        let opts = runtime::obj(&[("keepDrawer", JsValue::TRUE)]);
        let _ = runtime::invoke(
            "navigate",
            &[
                JsValue::from_str("welcome"),
                JsValue::UNDEFINED,
                JsValue::UNDEFINED,
                opts,
            ],
        );
        if !changed {
            notice(&dom::t("room.accessLost"));
        }
    }
    set_input_value(&runtime::id("body"), "");
    for id in CLEAR_ON_DISCARD {
        replace_children_empty(&runtime::id(id));
    }
}

#[wasm_bindgen(js_name = showInitialAgentToken)]
pub fn show_initial_agent_token(agent_type: JsValue) -> bool {
    matches!(
        agent_type.as_string().as_deref(),
        Some("dots" | "codex" | "claude_duet" | "claude_code" | "other")
    )
}

#[wasm_bindgen(js_name = manage)]
pub fn manage(op: String, data: JsValue) -> js_sys::Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if runtime::read("agentBusy").is_truthy() || !is_owner() {
            return Ok(JsValue::UNDEFINED);
        }
        if !is_hidden(&runtime::id("issued")) {
            notice(&dom::t("participants.saveTokenFirst"));
            return Ok(JsValue::UNDEFINED);
        }
        let origin_page = runtime::read("pageVersion");
        let token_type = if op == "add" {
            dom::get(&data, "agent_type")
        } else {
            let person = dom::call(&runtime::read("people"), "person", &[]);
            if person.is_truthy() {
                dom::get(&person, "agent_type")
            } else {
                JsValue::UNDEFINED
            }
        };
        let is_http_rotate = op == "rotate"
            && dom::call(&runtime::read("people"), "selectedView", &[])
                .as_string()
                .as_deref()
                == Some("connect")
            && runtime::read("activeConnectMethod").as_string().as_deref() == Some("http");
        let should_reveal = if op == "add" {
            show_initial_agent_token(token_type.clone())
        } else {
            is_http_rotate || show_initial_agent_token(token_type.clone())
        };

        runtime::write("agentBusy", &JsValue::TRUE);
        let outcome = async {
            let api_op = format!("admin_{op}");
            let result = runtime::request("api", &[JsValue::from_str(&api_op), data.clone()]).await?;
            increment_global_u32("rosterGeneration");
            runtime::write("roster", &JsValue::NULL);
            let data_id = dom::get(&data, "id");
            if op == "revoke" {
                let _ = runtime::invoke("invalidateProfile", std::slice::from_ref(&data_id));
            }
            let result_id = dom::get(&result, "id");
            let token_val = dom::get(&result, "token");
            let token_ok = op == "revoke"
                || token_val
                    .as_string()
                    .map(|t| is_hex64(&t))
                    .unwrap_or(false);
            if !strict_eq(&result_id, &data_id) || !token_ok {
                notice(&dom::t("participants.changeUnconfirmed"));
                return Ok::<JsValue, JsValue>(JsValue::UNDEFINED);
            }
            if op != "add" {
                reset_legacy_room_keys();
                let inbox_agent = runtime::id("inbox-agent");
                if input_value(&inbox_agent) == data_id.as_string().unwrap_or_default() {
                    let _ = runtime::invoke("clearAgentInbox", &[]);
                    set_input_value(&inbox_agent, "");
                }
            }
            if let Some(token) = token_val.as_string() {
                if !token.is_empty() && should_reveal {
                    let route = dom::call(&runtime::read("settingsView"), "route", &[]);
                    let hidden = dom::document().hidden();
                    if route.as_string().as_deref() != Some("agents")
                        || !strict_eq(&runtime::read("pageVersion"), &origin_page)
                        || hidden
                    {
                        notice(&dom::t("participants.tokenDiscarded"));
                    } else {
                        let id_str = result_id.as_string().unwrap_or_default();
                        runtime::id("token-heading").set_text_content(Some(&dom::tr(
                            "participants.namedToken",
                            &[("id", result_id.clone())],
                        )));
                        let origin = web_sys::window()
                            .map(|w| {
                                let loc = w.location();
                                let protocol = loc.protocol().unwrap_or_default();
                                let hostname = loc.hostname().unwrap_or_default();
                                let raw_origin = loc.origin().unwrap_or_default();
                                if protocol == "http:" && hostname == "localhost" {
                                    raw_origin.replacen("localhost", "127.0.0.1", 1)
                                } else {
                                    raw_origin
                                }
                            })
                            .unwrap_or_default();
                        let scheduled = token_type.as_string().as_deref() == Some("claude_duet");
                        let command = if scheduled {
                            dom::t("agentType.pollHint")
                        } else {
                            format!(
                                "rclv mcp --agent {id_str} --url {origin} --credential-file /path/to/agent-{id_str}.token"
                            )
                        };
                        runtime::id("command").set_text_content(Some(&command));
                        set_input_value(&runtime::id("token"), &token);
                        let issued = runtime::id("issued");
                        set_hidden(&issued, false);
                        scroll_into_view_block(&issued, "center");
                    }
                }
            }
            if op == "add" {
                if let Ok(form) = runtime::id("add-agent").dyn_into::<web_sys::HtmlFormElement>() {
                    form.reset();
                }
            }
            let _ = runtime::request("loadAgents", &[]).await?;
            Ok(JsValue::UNDEFINED)
        }
        .await;
        runtime::write("agentBusy", &JsValue::FALSE);
        outcome
    })
}

#[wasm_bindgen(js_name = editAgentName)]
pub fn edit_agent_name(line: web_sys::Element, id: String) {
    agent_forms::edit_agent_name(line, id);
}

#[wasm_bindgen(js_name = editAgentType)]
pub fn edit_agent_type(line: web_sys::Element, id: String) {
    agent_forms::edit_agent_type(line, id);
}

#[wasm_bindgen(js_name = resetLegacyRoomKeys)]
pub fn reset_legacy_room_keys() {
    increment_global_u32("roomKeySerial");
    set_hidden(&runtime::id("http-legacy-room-keys"), true);
    replace_children_empty(&runtime::id("http-legacy-room-key-list"));
}
