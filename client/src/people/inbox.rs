use std::cell::RefCell;
use std::collections::HashMap;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

use crate::dom::{self, call, get, set};
use crate::runtime;

use super::confirm_ask;
use super::util::*;

thread_local! {
    static AGENT_INBOX: RefCell<Option<JsValue>> = const { RefCell::new(None) };
    static AGENT_INBOX_REQUEST: RefCell<u32> = const { RefCell::new(0) };
    static AGENT_WEBHOOK: RefCell<Option<JsValue>> = const { RefCell::new(None) };
    static WEBHOOK_TURN: RefCell<u32> = const { RefCell::new(0) };
}

fn current_inbox() -> Option<JsValue> {
    AGENT_INBOX.with(|c| c.borrow().clone())
}

fn set_current_inbox(v: Option<JsValue>) {
    AGENT_INBOX.with(|c| *c.borrow_mut() = v);
}

fn next_inbox_request() -> u32 {
    AGENT_INBOX_REQUEST.with(|c| {
        let mut n = c.borrow_mut();
        *n = n.wrapping_add(1);
        *n
    })
}

fn is_inbox_request(turn: u32) -> bool {
    AGENT_INBOX_REQUEST.with(|c| *c.borrow() == turn)
}

fn current_webhook() -> Option<JsValue> {
    AGENT_WEBHOOK.with(|c| c.borrow().clone())
}

fn set_current_webhook(v: Option<JsValue>) {
    AGENT_WEBHOOK.with(|c| *c.borrow_mut() = v);
}

fn next_webhook_turn() -> u32 {
    WEBHOOK_TURN.with(|c| {
        let mut n = c.borrow_mut();
        *n = n.wrapping_add(1);
        *n
    })
}

fn is_webhook_turn(turn: u32) -> bool {
    WEBHOOK_TURN.with(|c| *c.borrow() == turn)
}

pub fn clear_webhook_secret() {
    set_value(&runtime::id("generic-webhook-secret"), "");
    set_prop_hidden(&runtime::id("generic-webhook-issued"), true);
}

pub fn clear_webhook_editor() {
    let _ = next_webhook_turn();
    set_current_webhook(None);
    let details = runtime::id("generic-webhook");
    set_prop_hidden(&details, true);
    set(details.as_ref(), "open", &JsValue::FALSE);
    let form = runtime::id("generic-webhook-form");
    call(form.as_ref(), "reset", &[]);
    set_prop_inert(&form, false);
    let scope = runtime::id("generic-webhook-scope");
    set_prop_inert(&scope, false);
    set_prop_hidden(&scope, true);
    replace_children_empty(&runtime::id("generic-webhook-rooms"));
    set_prop_disabled(&runtime::id("generic-webhook-remove"), true);
    clear_webhook_secret();
}

pub fn webhook_status(key: String, vars: JsValue) {
    set_ui_label_fn(&runtime::id("generic-webhook-state"), move || {
        if vars.is_undefined() || vars.is_null() {
            dom::t(&key)
        } else {
            let entries = js_sys::Object::entries(vars.unchecked_ref());
            let mut pairs = Vec::with_capacity(entries.length() as usize);
            for i in 0..entries.length() {
                let entry: js_sys::Array = entries.get(i).unchecked_into();
                if let Some(k) = entry.get(0).as_string() {
                    pairs.push((k, entry.get(1)));
                }
            }
            let refs: Vec<(&str, JsValue)> =
                pairs.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
            dom::tr(&key, &refs)
        }
    });
}

fn webhook_status_plain(key: &str) {
    webhook_status(key.to_string(), JsValue::UNDEFINED);
}

fn webhook_status_origin(key: &str, origin: JsValue) {
    webhook_status(key.to_string(), runtime::obj(&[("origin", origin)]));
}

pub fn paint_webhook(value: &JsValue) {
    set_current_webhook(Some(value.clone()));
    let person = people_person();
    let me = runtime::read("me");
    let policy = runtime::invoke("connectionPolicy", &[person.clone(), me]);
    let setup = get(&policy, "setup");
    let legacy = get(&policy, "legacy");
    let setup_webhook = is_truthy(&call(&setup, "has", &[JsValue::from_str("webhook")]));
    let legacy_webhook = is_truthy(&call(&legacy, "has", &[JsValue::from_str("webhook")]));
    set_prop_hidden(
        &runtime::id("generic-webhook"),
        !is_truthy(value) || !(setup_webhook || legacy_webhook),
    );
    if !is_truthy(value) {
        return;
    }
    let available = get_bool(value, "available");
    let compatible = get_bool(value, "compatible");
    let verified = get_bool(value, "verified");
    let origin = get(value, "origin");
    let has_origin = is_truthy(&origin);
    let form = runtime::id("generic-webhook-form");
    set_prop_hidden(&form, !available || !compatible || !setup_webhook);
    set_prop_hidden(&runtime::id("generic-webhook-test"), !has_origin);
    let remove = runtime::id("generic-webhook-remove");
    set_prop_hidden(&remove, !has_origin);
    set_prop_disabled(&remove, get_prop_bool(&form, "inert"));

    let scope = runtime::id("generic-webhook-scope");
    let scope_hidden = !(available && compatible && verified);
    set_prop_hidden(&scope, scope_hidden);
    let options = runtime::id("generic-webhook-rooms");
    if scope_hidden {
        replace_children_empty(&options);
    } else {
        let rooms_val = get(value, "rooms");
        let rooms_arr = to_array(&rooms_val).unwrap_or_default();
        let mut nodes = Vec::with_capacity(rooms_arr.length() as usize);
        for i in 0..rooms_arr.length() {
            let room = rooms_arr.get(i);
            let label = dom::document().create_element("label").unwrap();
            let check = dom::document().create_element("input").unwrap();
            set(check.as_ref(), "type", &JsValue::from_str("checkbox"));
            set(check.as_ref(), "value", &get(&room, "id"));
            set(
                check.as_ref(),
                "checked",
                &JsValue::from_bool(get_bool(&room, "approved")),
            );
            let text = dom::document().create_text_node(&format!(" {}", get_str(&room, "name")));
            append_nodes(&label, &[check.into(), text.into()]);
            nodes.push(label.into());
        }
        replace_children(&options, &nodes);
    }

    let agent_type = get(&person, "agent_type").as_string();
    let kind_val = get(value, "agent_kind");
    let kind = if is_truthy(&kind_val) {
        as_js_string(&kind_val)
    } else if matches!(agent_type.as_deref(), Some("claude_code" | "codex")) {
        agent_type.unwrap()
    } else {
        "other".to_string()
    };
    set_value(&runtime::id("generic-webhook-kind"), &kind);

    if !available {
        webhook_status_plain("webhook.unavailable");
    } else if !compatible {
        webhook_status_plain("webhook.subscribeFirst");
    } else if has_origin {
        let key = if get_bool(value, "paused") {
            "webhook.paused"
        } else if verified {
            "webhook.active"
        } else {
            "webhook.awaitingProbe"
        };
        webhook_status_origin(key, origin);
    } else {
        webhook_status_plain("webhook.empty");
    }
}

pub async fn update_webhook_inner(action: String) -> Result<(), JsValue> {
    let inbox_agent = runtime::id("inbox-agent");
    let id = get_value(&inbox_agent);
    let Some(initial) = current_webhook().filter(is_truthy) else {
        return Ok(());
    };
    let form = runtime::id("generic-webhook-form");
    if id.is_empty()
        || get_prop_bool(&form, "inert")
        || !is_owner()
        || settings_view_route() != "agents"
    {
        return Ok(());
    }
    let field = runtime::id("generic-webhook-url");
    if action == "set" {
        let policy = runtime::invoke("connectionPolicy", &[people_person(), runtime::read("me")]);
        let setup = get(&policy, "setup");
        if !is_truthy(&call(&setup, "has", &[JsValue::from_str("webhook")])) {
            return Ok(());
        }
    }
    let origin = get(&initial, "origin");
    if action == "set"
        && is_truthy(&origin)
        && !confirm_ask(
            Some(runtime::id("generic-webhook-save").as_ref()),
            &dom::t("common.save"),
            &dom::t("webhook.title"),
            &dom::t("webhook.replacePrompt"),
            false,
        )
        .await
    {
        return Ok(());
    }
    if action == "remove"
        && !confirm_ask(
            Some(runtime::id("generic-webhook-remove").as_ref()),
            &dom::t("common.remove"),
            &dom::t("webhook.title"),
            &dom::t("webhook.removePrompt"),
            true,
        )
        .await
    {
        return Ok(());
    }

    let args = runtime::obj(&[
        ("id", JsValue::from_str(&id)),
        ("action", JsValue::from_str(&action)),
        ("expected", get(&initial, "generation")),
    ]);
    if action == "set" {
        let url_trimmed = get_value(&field).trim().to_string();
        set(&args, "receiver_url", &JsValue::from_str(&url_trimmed));
        set(
            &args,
            "agent_kind",
            &JsValue::from_str(&get_value(&runtime::id("generic-webhook-kind"))),
        );
    }
    if action == "enable" {
        set(&args, "expected_scope", &get(&initial, "scope"));
        let checked = query_all("#generic-webhook-rooms input:checked");
        let rooms_arr = js_sys::Array::new_with_length(checked.len() as u32);
        for (idx, input) in checked.iter().enumerate() {
            rooms_arr.set(idx as u32, JsValue::from_str(&get_value(input)));
        }
        set(&args, "rooms", rooms_arr.as_ref());
        let trigger = runtime::id("generic-webhook-scope")
            .query_selector("button[type=submit]")
            .ok()
            .flatten();
        let prompt = dom::tr(
            "webhook.confirmScope",
            &[
                ("origin", origin),
                ("count", JsValue::from_f64(rooms_arr.length() as f64)),
            ],
        );
        if !confirm_ask(
            trigger.as_ref().map(|e| e.as_ref()),
            &dom::t("webhook.applyScope"),
            &dom::t("webhook.title"),
            &prompt,
            false,
        )
        .await
        {
            return Ok(());
        }
    }

    let still_same_webhook = current_webhook()
        .as_ref()
        .map(|w| strict_eq(w, &initial))
        .unwrap_or(false);
    if !still_same_webhook
        || get_value(&runtime::id("inbox-agent")) != id
        || people_selected_view() != "inbox"
        || !is_owner()
        || settings_view_route().is_empty()
        || get_prop_bool(&form, "inert")
    {
        return Ok(());
    }

    let turn = next_webhook_turn();
    let session = runtime::read("sessionVersion");
    let scope = runtime::id("generic-webhook-scope");
    let remove = runtime::id("generic-webhook-remove");
    set_prop_inert(&form, true);
    set_prop_inert(&scope, true);
    set_prop_disabled(&remove, true);
    webhook_status_plain("common.checking");

    let outcome: Result<(), JsValue> = async {
        let result = runtime::request("api", &[JsValue::from_str("admin_webhook"), args]).await?;
        let get_args = runtime::obj(&[
            ("id", JsValue::from_str(&id)),
            ("action", JsValue::from_str("get")),
        ]);
        let next = runtime::request("api", &[JsValue::from_str("admin_webhook"), get_args]).await?;
        if !is_webhook_turn(turn)
            || !strict_eq(&runtime::read("sessionVersion"), &session)
            || !is_owner()
            || get_value(&runtime::id("inbox-agent")) != id
            || settings_view_route() != "agents"
        {
            return Ok(());
        }
        match action.as_str() {
            "test" => {
                if get(&result, "verified").as_bool() != Some(true) || !get_bool(&next, "verified")
                {
                    return Err(throw_error("webhook"));
                }
                paint_webhook(&next);
                webhook_status_plain("webhook.delivered");
            }
            "enable" => {
                if get(&result, "ok").as_bool() != Some(true) {
                    return Err(throw_error("webhook"));
                }
                paint_webhook(&next);
                webhook_status_plain("webhook.scopeSaved");
            }
            "remove" => {
                if get(&result, "ok").as_bool() != Some(true) {
                    return Err(throw_error("webhook"));
                }
                clear_webhook_secret();
                paint_webhook(&next);
                let _ = edit_agent_inbox();
            }
            _ => {
                let secret = get(&result, "signing_secret");
                let gen = get(&result, "generation");
                let orig = get(&result, "origin");
                if !is_hex_64(&secret) || !is_hex_64(&gen) || orig.as_string().is_none() {
                    return Err(throw_error("webhook"));
                }
                paint_webhook(&next);
                set_value(&field, "");
                let _ = edit_agent_inbox();
                let details_open = get_prop_bool(&runtime::id("generic-webhook"), "open");
                if strict_eq(&get(&next, "generation"), &gen)
                    && details_open
                    && !is_document_hidden()
                {
                    set(
                        runtime::id("generic-webhook-secret").as_ref(),
                        "value",
                        &secret,
                    );
                    set_prop_hidden(&runtime::id("generic-webhook-issued"), false);
                    focus_no_scroll(&runtime::id("generic-webhook-copy"));
                }
            }
        }
        Ok(())
    }
    .await;

    if let Err(err) = outcome {
        if is_webhook_turn(turn) && strict_eq(&runtime::read("sessionVersion"), &session) {
            match get(&err, "code").as_string().as_deref() {
                Some("CALLBACK_FAILED") => webhook_status_plain("webhook.failed"),
                Some("CONFLICT") => webhook_status_plain("webhook.conflict"),
                _ => {
                    let msg = runtime::invoke("explain", &[err]);
                    runtime::invoke("notice", &[msg]);
                }
            }
        }
    }
    if is_webhook_turn(turn) {
        set_prop_inert(&form, false);
        set_prop_inert(&scope, false);
        set_prop_disabled(&remove, false);
    }
    Ok(())
}

pub fn clear_agent_inbox() {
    let _ = next_inbox_request();
    set_current_inbox(None);
    clear_webhook_editor();
    set_prop_inert(&runtime::id("generic-webhook-form"), false);
    let form = runtime::id("inbox-form");
    set_prop_hidden(&form, true);
    set_prop_hidden(&runtime::id("reload-inbox"), true);
    set_prop_inert(&form, false);
    set_prop_disabled(&runtime::id("inbox-agent"), false);
    call(form.as_ref(), "reset", &[]);
    replace_children_empty(&runtime::id("inbox-mode"));
    replace_children_empty(&runtime::id("inbox-rooms"));
    set_text(&runtime::id("inbox-note"), "");
}

pub fn draw_inbox_agents(roster: &JsValue) {
    if !is_owner() || get(&runtime::read("me"), "inbox_supported").as_bool() != Some(true) {
        return;
    }
    let Some(roster_arr) = to_array(roster) else {
        return;
    };
    let mut agents = Vec::new();
    for i in 0..roster_arr.length() {
        let p = roster_arr.get(i);
        if get_bool(&p, "agent") {
            agents.push(p);
        }
    }
    let picker = runtime::id("inbox-agent");
    let selected = get_value(&picker);
    set_prop_hidden(&runtime::id("agent-inbox"), agents.is_empty());

    let mut opts = Vec::with_capacity(agents.len() + 1);
    opts.push(new_option(&dom::t("participants.selectAi"), ""));
    for p in &agents {
        let pid = get_str(p, "id");
        let label = format!("{} (@{pid})", get_str(p, "display_name"));
        opts.push(new_option(&label, &pid));
    }
    replace_children(&picker, &opts);

    if !agents
        .iter()
        .any(|p| get(p, "id").as_string().as_deref() == Some(selected.as_str()))
    {
        clear_agent_inbox();
        return;
    }
    set_value(&picker, &selected);
    if !get_prop_disabled(&picker) {
        wasm_bindgen_futures::spawn_local(async move {
            let _ = request_agent_inbox_inner(JsValue::NULL, true).await;
        });
    }
}

pub fn show_agent_inbox(data: &JsValue) -> Result<(), JsValue> {
    let inbox_agent = runtime::id("inbox-agent");
    let id_val = get(data, "id");
    let version = get(data, "version");
    let enabled = get(data, "enabled").as_bool();
    let mode = get(data, "mode").as_string();
    let ai_mentions = get(data, "ai_mentions").as_bool();
    let dispatch_available = get(data, "dispatch_available").as_bool();
    let max_per_minute = get(data, "max_per_minute");
    let batch_delay_s = get(data, "batch_delay_s");
    let data_rooms_val = get(data, "rooms");
    let available_val = get(data, "available_rooms");

    let valid = id_val.as_string().as_deref() == Some(get_value(&inbox_agent).as_str())
        && version.as_string().is_some()
        && enabled.is_some()
        && matches!(mode.as_deref(), Some("poll" | "notify"))
        && ai_mentions.is_some()
        && dispatch_available.is_some()
        && is_int_in(&max_per_minute, 1.0, 60.0)
        && is_int_in(&batch_delay_s, 0.0, 60.0)
        && is_array(&data_rooms_val)
        && is_array(&available_val);
    if !valid {
        return Err(throw_error("inbox"));
    }

    let data_rooms = data_rooms_val.unchecked_into::<js_sys::Array>();
    let available = available_val.unchecked_into::<js_sys::Array>();
    let rooms_global = runtime::read("rooms");
    let all_rooms = to_array(&rooms_global).unwrap_or_default();
    let mut choices = Vec::new();
    for i in 0..all_rooms.length() {
        let r = all_rooms.get(i);
        if array_includes(&available, &get(&r, "id")) {
            choices.push(r);
        }
    }
    for i in 0..data_rooms.length() {
        let rid = data_rooms.get(i);
        if !choices.iter().any(|r| strict_eq(&get(r, "id"), &rid)) {
            return Err(throw_error("inbox rooms"));
        }
    }

    let mode_el = runtime::id("inbox-mode");
    replace_children(
        &mode_el,
        &[
            new_option(&dom::t("participants.inboxOff"), "off"),
            new_option(&dom::t("participants.inboxNotify"), "on"),
        ],
    );
    let webhook_has_origin = current_webhook()
        .map(|w| is_truthy(&get(&w, "origin")))
        .unwrap_or(false);
    let notifications_on = match get(data, "notifications_on").as_bool() {
        Some(v) => v,
        None => {
            enabled.unwrap_or(false) && (mode.as_deref() == Some("notify") || webhook_has_origin)
        }
    };
    set_value(&mode_el, if notifications_on { "on" } else { "off" });
    set_value(
        &runtime::id("inbox-mentions"),
        if ai_mentions.unwrap_or(false) {
            "on"
        } else {
            "off"
        },
    );
    set(runtime::id("inbox-rate").as_ref(), "value", &max_per_minute);
    set(runtime::id("inbox-delay").as_ref(), "value", &batch_delay_s);

    let mut name_counts: HashMap<String, usize> = HashMap::new();
    for r in &choices {
        *name_counts.entry(get_str(r, "name")).or_insert(0) += 1;
    }
    let rooms_el = runtime::id("inbox-rooms");
    let mut nodes = Vec::with_capacity(choices.len());
    for room in &choices {
        let label = make_el("label", "", None);
        let check = make_el("input", "", None);
        let rid = get(room, "id");
        let rid_str = as_js_string(&rid);
        set(check.as_ref(), "type", &JsValue::from_str("checkbox"));
        set(check.as_ref(), "value", &rid);
        set(
            check.as_ref(),
            "checked",
            &JsValue::from_bool(array_includes(&data_rooms, &rid)),
        );
        let rname = get_str(room, "name");
        let suffix = if name_counts.get(&rname).copied().unwrap_or(0) > 1 {
            let tail: Vec<char> = rid_str.chars().collect();
            let start = tail.len().saturating_sub(6);
            let s: String = tail[start..].iter().collect();
            format!("・{s}")
        } else {
            String::new()
        };
        let bdi = make_el("bdi", "", Some(&format!("{rname}{suffix}")));
        let small = make_el("small", "", Some(&scope_label(room)));
        append_nodes(&label, &[check.into(), bdi.into(), small.into()]);
        nodes.push(label.into());
    }
    replace_children(&rooms_el, &nodes);
    if choices.is_empty() {
        let empty = make_el("p", "", Some(&dom::t("participants.inboxNoAllowedRoom")));
        append_nodes(&rooms_el, &[empty.into()]);
    }

    let copy = js_sys::Object::new();
    let _ = js_sys::Object::assign(&copy, data.unchecked_ref());
    set(
        copy.as_ref(),
        "notifications_on",
        &JsValue::from_bool(notifications_on),
    );
    set_current_inbox(Some(copy.into()));
    set_prop_hidden(&runtime::id("inbox-form"), false);
    let _ = edit_agent_inbox();
    Ok(())
}

pub async fn request_agent_inbox_inner(changes: JsValue, refresh: bool) -> Result<(), JsValue> {
    let inbox_agent = runtime::id("inbox-agent");
    let id = get_value(&inbox_agent);
    let has_changes = is_truthy(&changes);
    if !has_changes && !refresh {
        clear_agent_inbox();
    }
    if id.is_empty()
        || !is_owner()
        || get(&runtime::read("me"), "inbox_supported").as_bool() != Some(true)
        || get_prop_disabled(&inbox_agent)
    {
        return Ok(());
    }
    let turn = next_inbox_request();
    set_prop_hidden(&runtime::id("reload-inbox"), true);
    let form = runtime::id("inbox-form");
    let save_btn = runtime::id("save-inbox");
    let note = runtime::id("inbox-note");
    if has_changes {
        set_prop_inert(&form, true);
        set_prop_disabled(&inbox_agent, true);
        set_prop_disabled(&save_btn, true);
        set_text(&note, &dom::t("common.saving"));
    } else if current_inbox().is_none() {
        set_text(&note, &dom::t("common.loading"));
    }

    let outcome: Result<(), JsValue> = async {
        let payload = js_sys::Object::new();
        set(payload.as_ref(), "id", &JsValue::from_str(&id));
        if is_object(&changes) {
            let _ = js_sys::Object::assign(&payload, changes.unchecked_ref());
        }
        let data =
            runtime::request("api", &[JsValue::from_str("admin_inbox"), payload.into()]).await?;
        let wh_args = runtime::obj(&[
            ("id", JsValue::from_str(&id)),
            ("action", JsValue::from_str("get")),
        ]);
        let generic = runtime::request("api", &[JsValue::from_str("admin_webhook"), wh_args])
            .await
            .unwrap_or(JsValue::UNDEFINED);
        if !is_inbox_request(turn) {
            return Ok(());
        }
        if refresh {
            let prev_inbox = current_inbox().unwrap_or(JsValue::UNDEFINED);
            let prev_wh = current_webhook().unwrap_or(JsValue::UNDEFINED);
            if json_stringify(&data) == json_stringify(&prev_inbox)
                && json_stringify(&generic) == json_stringify(&prev_wh)
            {
                return Ok(());
            }
        }
        paint_webhook(&generic);
        show_agent_inbox(&data)?;
        if has_changes && !same_subscription(&data, &changes) {
            return Err(throw_error("inbox save"));
        }
        if has_changes {
            set_text(&note, &dom::t("participants.inboxSaved"));
        }
        Ok(())
    }
    .await;

    if let Err(err) = outcome {
        if !is_inbox_request(turn) {
            return Ok(());
        }
        clear_agent_inbox();
        let text = if get(&err, "code").as_string().as_deref() == Some("CONFLICT") {
            dom::t("participants.inboxStale")
        } else {
            as_js_string(&runtime::invoke("explain", &[err]))
        };
        set_text(&note, &text);
        set_prop_hidden(&runtime::id("reload-inbox"), false);
    }
    if is_inbox_request(turn) {
        set_prop_inert(&form, false);
        set_prop_disabled(&inbox_agent, false);
    }
    Ok(())
}

fn rooms_match(a_rooms: &JsValue, b_rooms: &JsValue) -> bool {
    let (Some(a), Some(b)) = (to_array(a_rooms), to_array(b_rooms)) else {
        return false;
    };
    if a.length() != b.length() {
        return false;
    }
    for i in 0..a.length() {
        if !array_includes(&b, &a.get(i)) {
            return false;
        }
    }
    true
}

pub fn same_subscription(a: &JsValue, b: &JsValue) -> bool {
    let b_notify = get(b, "notify");
    if let Some(notify) = b_notify.as_bool() {
        let a_notify = get(a, "notifications_on")
            .as_bool()
            .unwrap_or_else(|| get_bool(a, "enabled"));
        if a_notify != notify {
            return false;
        }
        let b_rooms = get(b, "rooms");
        let same_rooms = !is_array(&b_rooms) || rooms_match(&get(a, "rooms"), &b_rooms);
        if !same_rooms {
            return false;
        }
        if !notify {
            return true;
        }
        return strict_eq(&get(a, "ai_mentions"), &get(b, "ai_mentions"))
            && strict_eq(&get(a, "max_per_minute"), &get(b, "max_per_minute"))
            && strict_eq(&get(a, "batch_delay_s"), &get(b, "batch_delay_s"));
    }
    let a_enabled = get_bool(a, "enabled");
    let b_enabled = get_bool(b, "enabled");
    a_enabled == b_enabled
        && (!a_enabled
            || (strict_eq(&get(a, "mode"), &get(b, "mode"))
                && strict_eq(&get(a, "ai_mentions"), &get(b, "ai_mentions"))
                && strict_eq(&get(a, "max_per_minute"), &get(b, "max_per_minute"))
                && strict_eq(&get(a, "batch_delay_s"), &get(b, "batch_delay_s"))
                && rooms_match(&get(a, "rooms"), &get(b, "rooms"))))
}

pub fn edit_agent_inbox() -> JsValue {
    let Some(inbox) = current_inbox() else {
        return JsValue::UNDEFINED;
    };
    let notify_on = get_value(&runtime::id("inbox-mode")) == "on";
    let ai_mentions = get_value(&runtime::id("inbox-mentions")) == "on";
    let limit = runtime::id("inbox-rate");
    let wait = runtime::id("inbox-delay");
    let max_per_minute = get(&limit, "valueAsNumber");
    let batch_delay_s = get(&wait, "valueAsNumber");
    let checked = query_all("#inbox-rooms input:checked");
    let selected = js_sys::Array::new_with_length(checked.len() as u32);
    for (idx, input) in checked.iter().enumerate() {
        selected.set(idx as u32, JsValue::from_str(&get_value(input)));
    }
    let has_rooms = to_array(&get(&inbox, "available_rooms"))
        .map(|a| a.length() > 0)
        .unwrap_or(false);
    set_prop_hidden(&runtime::id("inbox-options"), !notify_on && !has_rooms);
    let mentions = runtime::id("inbox-mentions");
    set_prop_disabled(&mentions, !notify_on);
    if let Ok(Some(row)) = mentions.closest(".access-row") {
        set_prop_hidden(&row, !notify_on);
    }
    set_prop_disabled(&limit, !notify_on);
    set_prop_disabled(&wait, !notify_on);
    if let Ok(Some(row)) = limit.closest(".access-row") {
        set_prop_hidden(&row, !notify_on);
    }

    let webhook_has_origin = current_webhook()
        .map(|w| is_truthy(&get(&w, "origin")))
        .unwrap_or(false);
    let method_key = if !notify_on {
        "participants.inboxOffHint"
    } else if webhook_has_origin {
        "participants.inboxWebhookHint"
    } else if get_bool(&inbox, "dispatch_available") {
        "participants.inboxNotifyHint"
    } else {
        "participants.inboxPollHint"
    };
    set_text(&runtime::id("inbox-method"), &dom::t(method_key));

    let wait_valid = is_truthy(&get(&get(&wait, "validity"), "valid"));
    let limit_valid = is_truthy(&get(&get(&limit, "validity"), "valid"));
    let issue = if selected.length() > 128 {
        dom::t("participants.inboxRoomLimit")
    } else if notify_on && !wait_valid {
        dom::t("participants.inboxDelayInvalid")
    } else if notify_on && !limit_valid {
        dom::t("participants.inboxRateInvalid")
    } else {
        String::new()
    };
    set_text(&runtime::id("inbox-note"), &issue);

    let changes = if notify_on {
        runtime::obj(&[
            ("notify", JsValue::TRUE),
            ("rooms", selected.clone().into()),
            ("ai_mentions", JsValue::from_bool(ai_mentions)),
            ("max_per_minute", max_per_minute),
            ("batch_delay_s", batch_delay_s),
        ])
    } else {
        runtime::obj(&[
            ("notify", JsValue::FALSE),
            ("rooms", selected.clone().into()),
        ])
    };
    let save_btn = runtime::id("save-inbox");
    let disabled = same_subscription(&inbox, &changes)
        || !issue.is_empty()
        || (notify_on && selected.length() == 0);
    set_prop_disabled(&save_btn, disabled);
    if disabled {
        JsValue::UNDEFINED
    } else {
        changes
    }
}

pub fn bind_webhook_controls() {
    set_onsubmit(&runtime::id("generic-webhook-form"), |ev| {
        ev.prevent_default();
        wasm_bindgen_futures::spawn_local(async {
            run_with_button(None, update_webhook_inner("set".to_string())).await;
        });
    });
    set_onsubmit(&runtime::id("generic-webhook-scope"), |ev| {
        ev.prevent_default();
        wasm_bindgen_futures::spawn_local(async {
            run_with_button(None, update_webhook_inner("enable".to_string())).await;
        });
    });
    set_onclick(&runtime::id("generic-webhook-test"), |_| {
        wasm_bindgen_futures::spawn_local(async {
            run_with_button(None, update_webhook_inner("test".to_string())).await;
        });
    });
    set_onclick(&runtime::id("generic-webhook-remove"), |_| {
        wasm_bindgen_futures::spawn_local(async {
            run_with_button(None, update_webhook_inner("remove".to_string())).await;
        });
    });
    set_ontoggle(&runtime::id("generic-webhook"), |_| {
        if !get_prop_bool(&runtime::id("generic-webhook"), "open") {
            clear_webhook_secret();
        }
    });
    set_onclick(&runtime::id("generic-webhook-dismiss"), |_| {
        clear_webhook_secret();
    });
    let copy_btn = runtime::id("generic-webhook-copy");
    set_onclick(&copy_btn, move |ev| {
        let field = runtime::id("generic-webhook-secret");
        let val = get_value(&field);
        if val.is_empty() {
            return;
        }
        let btn = ev
            .current_target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok());
        // Start clipboard write synchronously during the trusted click gesture.
        let nav = web_sys::window().unwrap().navigator();
        let clip = get(nav.as_ref(), "clipboard");
        let write_fn = get(&clip, "writeText").dyn_into::<js_sys::Function>().ok();
        let promise = write_fn.and_then(|f| {
            f.call1(&clip, &JsValue::from_str(&val))
                .ok()
                .map(|v| js_sys::Promise::resolve(&v))
        });
        wasm_bindgen_futures::spawn_local(async move {
            run_with_button(btn.as_ref(), async move {
                let copied = match promise {
                    Some(p) => wasm_bindgen_futures::JsFuture::from(p).await.is_ok(),
                    None => false,
                };
                if copied {
                    notice(&dom::t("common.copied"));
                } else {
                    call(field.as_ref(), "focus", &[]);
                    call(field.as_ref(), "select", &[]);
                }
                Ok(())
            })
            .await;
        });
    });
    dom::listen(dom::document().as_ref(), "visibilitychange", |_| {
        if is_document_hidden() {
            clear_webhook_secret();
        }
    });
}

pub fn bind_inbox_controls() {
    set_onchange(&runtime::id("inbox-agent"), |_| {
        wasm_bindgen_futures::spawn_local(async {
            let _ = request_agent_inbox_inner(JsValue::UNDEFINED, false).await;
        });
    });
    set_onclick(&runtime::id("reload-inbox"), |_| {
        wasm_bindgen_futures::spawn_local(async {
            let _ = request_agent_inbox_inner(JsValue::UNDEFINED, false).await;
        });
    });
    set_oninput(&runtime::id("inbox-form"), |_| {
        let _ = edit_agent_inbox();
    });
    set_onsubmit(&runtime::id("inbox-form"), |ev| {
        ev.prevent_default();
        let inbox_agent = runtime::id("inbox-agent");
        let Some(initial) = current_inbox() else {
            return;
        };
        if !is_owner()
            || get(&initial, "id").as_string().as_deref() != Some(get_value(&inbox_agent).as_str())
            || get_prop_disabled(&inbox_agent)
        {
            return;
        }
        let changes = edit_agent_inbox();
        if !is_truthy(&changes) {
            return;
        }
        wasm_bindgen_futures::spawn_local(async move {
            let initial_enabled = get_bool(&initial, "enabled");
            let next_rooms = get(&changes, "rooms");
            let removed_any = if initial_enabled && is_array(&next_rooms) {
                let prev_rooms = to_array(&get(&initial, "rooms")).unwrap_or_default();
                let next_arr = next_rooms.unchecked_into::<js_sys::Array>();
                (0..prev_rooms.length()).any(|i| !array_includes(&next_arr, &prev_rooms.get(i)))
            } else {
                false
            };
            if removed_any {
                let id_str = get_str(&initial, "id");
                let prompt = dom::tr(
                    "participants.inboxClearPrompt",
                    &[
                        ("id", JsValue::from_str(&id_str)),
                        (
                            "rooms",
                            JsValue::from_str(&dom::t("participants.inboxRemovedRooms")),
                        ),
                    ],
                );
                if !confirm_ask(
                    Some(runtime::id("save-inbox").as_ref()),
                    &dom::t("participants.inboxSave"),
                    &format!("@{id_str}"),
                    &prompt,
                    true,
                )
                .await
                {
                    return;
                }
            }
            let same_ref = current_inbox()
                .as_ref()
                .map(|c| strict_eq(c, &initial))
                .unwrap_or(false);
            if !same_ref || people_selected_view() != "inbox" || !is_owner() {
                return;
            }
            let payload = js_sys::Object::new();
            let _ = js_sys::Object::assign(&payload, changes.unchecked_ref());
            set(payload.as_ref(), "version", &get(&initial, "version"));
            let _ = request_agent_inbox_inner(payload.into(), false).await;
        });
    });
}
