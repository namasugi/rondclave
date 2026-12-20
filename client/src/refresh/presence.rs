use super::{
    call_method, clear_named_timeout, clear_timeout_js, collection_size, document_visibility_state,
    ignore_result_promise, iter_entries, iter_values, js_number, map_delete, map_get, map_set,
    opt_get, set_named_timeout, set_prop_timeout, strict_eq, truthy, TimerSlot,
};
use crate::dom::{document, get, set};
use crate::runtime;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

const TYPING_PULSE_MS: f64 = 3000.0;
const TYPING_IDLE_MS: f64 = 4500.0;

fn create_span(class_name: &str, text: Option<&str>) -> web_sys::Element {
    let el = document()
        .create_element("span")
        .expect("span element should be created");
    if !class_name.is_empty() {
        el.set_class_name(class_name);
    }
    if let Some(t) = text {
        el.set_text_content(Some(t));
    }
    el
}

fn create_presence_icon(icon_id: &str) -> web_sys::Element {
    let ns = "http://www.w3.org/2000/svg";
    let svg = document()
        .create_element_ns(Some(ns), "svg")
        .expect("svg element should be created");
    let use_el = document()
        .create_element_ns(Some(ns), "use")
        .expect("use element should be created");
    let _ = svg.set_attribute("class", "icon presence-icon");
    let _ = svg.set_attribute("aria-hidden", "true");
    let _ = use_el.set_attribute("href", &format!("#{icon_id}"));
    let _ = svg.append_child(&use_el);
    svg
}

#[wasm_bindgen(js_name = sendPresenceState)]
pub fn send_presence_state(room_id: JsValue, state: JsValue) {
    if !truthy(&room_id) || !truthy(&runtime::read("me")) {
        return;
    }
    ignore_result_promise(runtime::try_invoke(
        "api",
        &[
            JsValue::from_str("chat_presence"),
            runtime::obj(&[("room_id", room_id), ("state", state)]),
        ],
    ));
}

#[wasm_bindgen(js_name = flushTypingIdle)]
pub fn flush_typing_idle() {
    clear_named_timeout(TimerSlot::TypingIdle, "typingIdleTimer");
    let room_id = runtime::read("typingRoomId");
    if !truthy(&room_id) {
        return;
    }
    runtime::write("typingRoomId", &JsValue::NULL);
    runtime::write("typingSentAt", &JsValue::from_f64(0.0));
    if truthy(&runtime::read("me"))
        && truthy(&runtime::read("deltaEnabled"))
        && truthy(&runtime::read("presenceSupported"))
    {
        send_presence_state(room_id, JsValue::from_str("idle"));
    }
}

#[wasm_bindgen(js_name = pulseTyping)]
pub fn pulse_typing() {
    let active = runtime::read("active");
    if !truthy(&runtime::read("me"))
        || !truthy(&active)
        || truthy(&opt_get(&active, "archive"))
        || !truthy(&runtime::invoke("canWrite", &[get(&active, "room")]))
        || !truthy(&runtime::read("deltaEnabled"))
        || !truthy(&runtime::read("presenceSupported"))
        || document_visibility_state() != "visible"
    {
        return;
    }

    let body_el = runtime::id("body");
    let body_val = get(body_el.as_ref(), "value")
        .as_string()
        .unwrap_or_default();
    if body_val.trim().is_empty() {
        flush_typing_idle();
        return;
    }

    let now = js_sys::Date::now();
    let typing_room_id = runtime::read("typingRoomId");
    let active_id = get(&active, "id");
    let typing_sent_at = js_number(&runtime::read("typingSentAt"));
    let sent_at = if typing_sent_at.is_finite() {
        typing_sent_at
    } else {
        0.0
    };

    if !strict_eq(&typing_room_id, &active_id) || now - sent_at >= TYPING_PULSE_MS {
        if truthy(&typing_room_id) && !strict_eq(&typing_room_id, &active_id) {
            send_presence_state(typing_room_id, JsValue::from_str("idle"));
        }
        runtime::write("typingRoomId", &active_id);
        runtime::write("typingSentAt", &JsValue::from_f64(now));
        send_presence_state(active_id, JsValue::from_str("typing"));
    }

    set_named_timeout(
        TimerSlot::TypingIdle,
        "typingIdleTimer",
        TYPING_IDLE_MS,
        flush_typing_idle,
    );
}

#[wasm_bindgen(js_name = clearRoomPresence)]
pub fn clear_room_presence(view: JsValue) {
    let target = if view.is_undefined() {
        runtime::read("active")
    } else {
        view
    };
    if truthy(&target) {
        clear_timeout_js(&get(&target, "presenceTimer"));
        set(&target, "presenceTimer", &JsValue::NULL);
        set(&target, "presenceRenderKey", &JsValue::from_str(""));
        let presence = get(&target, "presence");
        if truthy(&presence) {
            call_method(&presence, "clear", &[]);
        }
    }
    if let Some(bar) = runtime::find("presence-bar") {
        if let Ok(html_bar) = bar.dyn_into::<web_sys::HtmlElement>() {
            html_bar.set_hidden(true);
            html_bar.replace_children_with_node_0();
        }
    }
}

#[wasm_bindgen(js_name = schedulePresenceCleanup)]
pub fn schedule_presence_cleanup(view: JsValue) {
    if !truthy(&view) {
        return;
    }
    clear_timeout_js(&get(&view, "presenceTimer"));
    set(&view, "presenceTimer", &JsValue::NULL);
    let presence = get(&view, "presence");
    if collection_size(&presence) == 0 {
        return;
    }
    let now = js_sys::Date::now();
    let mut soonest = f64::INFINITY;
    let mut expired = Vec::<JsValue>::new();
    for (id, entry) in iter_entries(&presence) {
        let expires_at = js_number(&opt_get(&entry, "expiresAt"));
        if expires_at <= now {
            expired.push(id);
        } else if expires_at < soonest {
            soonest = expires_at;
        }
    }
    for id in expired {
        map_delete(&presence, &id);
    }
    if soonest.is_finite() {
        let view_for_cb = view.clone();
        set_prop_timeout(
            &view,
            "presenceTimer",
            (soonest - now).max(0.0),
            move || {
                if !strict_eq(&runtime::read("active"), &view_for_cb) {
                    return;
                }
                schedule_presence_cleanup(view_for_cb.clone());
                render_presence_bar(view_for_cb);
            },
        );
    }
}

#[wasm_bindgen(js_name = presenceItemNode)]
pub fn presence_item_node(kind: JsValue, state: JsValue, text: JsValue) -> web_sys::Element {
    let kind_str = kind.as_string().unwrap_or_default();
    let state_str = if truthy(&state) {
        state.as_string()
    } else {
        None
    };
    let text_str = text.as_string().unwrap_or_default();
    build_presence_item(&kind_str, state_str.as_deref(), &text_str)
}

fn build_presence_item(kind: &str, state: Option<&str>, text: &str) -> web_sys::Element {
    let item = create_span("presence-item", None);
    let _ = item.set_attribute("data-kind", kind);
    if let Some(st) = state {
        let _ = item.set_attribute("data-state", st);
    }
    let glyph = create_presence_icon(if kind == "ai" {
        "ai-thinking-icon"
    } else {
        "typing-icon"
    });
    let label = create_span("presence-text", Some(text));
    let _ = item.append_child(&glyph);
    let _ = item.append_child(&label);
    item
}

fn presence_name_of(view: &JsValue, entry: &JsValue) -> JsValue {
    let id = get(entry, "id");
    let names = get(view, "names");
    let mapped = map_get(&names, &id);
    if truthy(&mapped) {
        return mapped;
    }
    let name = get(entry, "name");
    if truthy(&name) {
        return name;
    }
    id
}

#[wasm_bindgen(js_name = renderPresenceBar)]
pub fn render_presence_bar(view: JsValue) {
    let Some(bar_el) = runtime::find("presence-bar") else {
        return;
    };
    let Ok(bar) = bar_el.dyn_into::<web_sys::HtmlElement>() else {
        return;
    };

    let presence = opt_get(&view, "presence");
    if !truthy(&view)
        || !strict_eq(&runtime::read("active"), &view)
        || truthy(&opt_get(&view, "archive"))
        || collection_size(&presence) == 0
    {
        if truthy(&view) {
            set(&view, "presenceRenderKey", &JsValue::from_str(""));
        }
        if !bar.hidden() || bar.child_element_count() > 0 {
            bar.set_hidden(true);
            bar.replace_children_with_node_0();
        }
        return;
    }

    let mut ais = Vec::<(f64, JsValue)>::new();
    let mut humans = Vec::<(f64, JsValue)>::new();
    for entry in iter_values(&presence) {
        let updated = js_number(&get(&entry, "updatedAt"));
        let sort_key = if updated.is_finite() { updated } else { 0.0 };
        if get(&entry, "kind").as_string().as_deref() == Some("ai") {
            ais.push((sort_key, entry));
        } else {
            humans.push((sort_key, entry));
        }
    }
    ais.sort_by(|a, b| b.0.total_cmp(&a.0));
    humans.sort_by(|a, b| b.0.total_cmp(&a.0));

    let mut parts = Vec::<web_sys::Element>::new();
    match ais.len() {
        0 => {}
        1 => {
            let entry = &ais[0].1;
            let state = get(entry, "state").as_string().unwrap_or_default();
            let key = if state == "working" {
                "presence.aiWorking"
            } else {
                "presence.aiThinking"
            };
            let text = crate::dom::tr(key, &[("name", presence_name_of(&view, entry))]);
            parts.push(build_presence_item("ai", Some(&state), &text));
        }
        2 => {
            let all_thinking = ais
                .iter()
                .all(|(_, a)| get(a, "state").as_string().as_deref() == Some("thinking"));
            let (key, state) = if all_thinking {
                ("presence.aiTwoThinking", "thinking")
            } else {
                ("presence.aiTwoWorking", "working")
            };
            let text = crate::dom::tr(
                key,
                &[
                    ("a", presence_name_of(&view, &ais[0].1)),
                    ("b", presence_name_of(&view, &ais[1].1)),
                ],
            );
            parts.push(build_presence_item("ai", Some(state), &text));
        }
        n => {
            let count = crate::i18n::format_number((n - 1) as f64);
            let text = crate::dom::tr(
                "presence.aiMany",
                &[
                    ("a", presence_name_of(&view, &ais[0].1)),
                    ("count", JsValue::from_str(&count)),
                ],
            );
            parts.push(build_presence_item("ai", Some("working"), &text));
        }
    }

    if !humans.is_empty() {
        if !parts.is_empty() {
            let sep = create_span("presence-sep", Some("·"));
            let _ = sep.set_attribute("aria-hidden", "true");
            parts.push(sep);
        }
        let text = match humans.len() {
            1 => crate::dom::tr(
                "presence.typing",
                &[("name", presence_name_of(&view, &humans[0].1))],
            ),
            2 => crate::dom::tr(
                "presence.typingTwo",
                &[
                    ("a", presence_name_of(&view, &humans[0].1)),
                    ("b", presence_name_of(&view, &humans[1].1)),
                ],
            ),
            n => {
                let count = crate::i18n::format_number((n - 1) as f64);
                crate::dom::tr(
                    "presence.typingMany",
                    &[
                        ("a", presence_name_of(&view, &humans[0].1)),
                        ("count", JsValue::from_str(&count)),
                    ],
                )
            }
        };
        parts.push(build_presence_item("human", Some("typing"), &text));
    }

    let key_parts: Vec<String> = parts
        .iter()
        .map(|p| {
            let kind = p.get_attribute("data-kind").unwrap_or_default();
            let state = p.get_attribute("data-state").unwrap_or_default();
            let text = p.text_content().unwrap_or_default();
            format!("{kind}:{state}:{text}")
        })
        .collect();
    let render_key = format!("{}@{}", key_parts.join("|"), crate::i18n::locale_js());
    let should_hide = parts.is_empty();
    let current_key = get(&view, "presenceRenderKey")
        .as_string()
        .unwrap_or_default();
    if render_key == current_key && bar.hidden() == should_hide {
        return;
    }

    set(&view, "presenceRenderKey", &JsValue::from_str(&render_key));
    let args: Vec<JsValue> = parts.iter().map(|n| n.clone().into()).collect();
    let _ = crate::dom::call(bar.as_ref(), "replaceChildren", &args);
    bar.set_hidden(should_hide);
}

#[wasm_bindgen(js_name = applyPresenceFrame)]
pub fn apply_presence_frame(frame: JsValue) {
    let view = runtime::read("active");
    if !truthy(&view) || truthy(&opt_get(&view, "archive")) {
        return;
    }
    if !strict_eq(&opt_get(&frame, "room"), &get(&view, "id")) {
        return;
    }
    let items = get(&frame, "items");
    if !js_sys::Array::is_array(&items) {
        return;
    }
    let items_arr = items.unchecked_into::<js_sys::Array>();
    let now = js_sys::Date::now();
    let prev_raw = get(&view, "presence");
    let prev: JsValue = if truthy(&prev_raw) {
        prev_raw
    } else {
        js_sys::Map::new().into()
    };
    let next = js_sys::Map::new();
    let next_js: JsValue = next.into();
    let me_id = opt_get(&runtime::read("me"), "id");

    for i in 0..items_arr.length() {
        let item = items_arr.get(i);
        if !truthy(&item) {
            continue;
        }
        let id = get(&item, "id");
        if !id.is_string() || strict_eq(&id, &me_id) {
            continue;
        }
        let raw_ttl = js_number(&get(&item, "ttl_ms"));
        let ttl = if raw_ttl.is_finite() {
            raw_ttl.clamp(0.0, 60_000.0)
        } else {
            0.0
        };
        if ttl == 0.0 {
            continue;
        }
        let old = map_get(&prev, &id);
        let role_is_agent = get(&item, "role").as_string().as_deref() == Some("agent");
        let kind = if role_is_agent { "ai" } else { "human" };
        let raw_state = get(&item, "state");
        let state = if truthy(&raw_state) {
            raw_state.clone()
        } else if role_is_agent {
            JsValue::from_str("thinking")
        } else {
            JsValue::from_str("typing")
        };
        let display_name = get(&item, "display_name");
        let handle = get(&item, "handle");
        let name = if truthy(&display_name) {
            display_name
        } else if truthy(&handle) {
            handle
        } else {
            id.clone()
        };
        let updated_at = if truthy(&old) && strict_eq(&get(&old, "state"), &raw_state) {
            get(&old, "updatedAt")
        } else {
            JsValue::from_f64(now)
        };
        let entry = runtime::obj(&[
            ("id", id.clone()),
            ("kind", JsValue::from_str(kind)),
            ("state", state),
            ("name", name),
            ("expiresAt", JsValue::from_f64(now + ttl)),
            ("updatedAt", updated_at),
        ]);
        map_set(&next_js, &id, &entry);
    }

    set(&view, "presence", &next_js);
    schedule_presence_cleanup(view.clone());
    render_presence_bar(view);
}
