use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Document, Element, Event, Node, Text};

use crate::dom;

const SVG_NS: &str = "http://www.w3.org/2000/svg";

#[derive(Clone, Copy, PartialEq, Eq)]
enum RoomRole {
    Owner,
    Member,
    Agent,
    Other,
}

impl RoomRole {
    fn from_str(s: &str) -> Self {
        match s {
            "owner" => Self::Owner,
            "member" => Self::Member,
            "agent" => Self::Agent,
            _ => Self::Other,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Member => "member",
            Self::Agent => "agent",
            Self::Other => "member",
        }
    }

    fn order(self) -> u8 {
        match self {
            Self::Owner => 0,
            Self::Member => 1,
            Self::Agent => 2,
            Self::Other => 3,
        }
    }

    fn label_key(self) -> &'static str {
        match self {
            Self::Owner => "common.owner",
            Self::Member => "common.member",
            Self::Agent => "common.agent",
            Self::Other => "common.member",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RosterState {
    Idle,
    Loading,
    Error,
}

impl RosterState {
    fn from_js(val: &JsValue) -> Self {
        match val.as_string().as_deref() {
            Some("loading") => Self::Loading,
            Some("error") => Self::Error,
            _ => Self::Idle,
        }
    }
}

#[derive(Clone)]
struct Participant {
    id: String,
    handle: String,
    display_name: String,
    role: RoomRole,
    role_raw: String,
    agent_type: JsValue,
}

impl Participant {
    fn from_js(val: &JsValue) -> Option<Self> {
        let id = dom::get(val, "id").as_string()?;
        let handle = dom::get(val, "handle").as_string().unwrap_or_default();
        let display_name = dom::get(val, "display_name")
            .as_string()
            .unwrap_or_default();
        let role_raw = dom::get(val, "role").as_string().unwrap_or_default();
        let role = RoomRole::from_str(&role_raw);
        let agent_type = dom::get(val, "agent_type");
        Some(Self {
            id,
            handle,
            display_name,
            role,
            role_raw,
            agent_type,
        })
    }

    fn public_id(&self) -> &str {
        if self.handle.is_empty() {
            &self.id
        } else {
            &self.handle
        }
    }
}

#[derive(Clone)]
struct RoomMeta {
    name: String,
    topic: String,
    is_private: bool,
    created_at: Option<f64>,
    invite_enabled: bool,
}

impl RoomMeta {
    fn from_js(val: &JsValue) -> Option<Self> {
        if val.is_null() || val.is_undefined() {
            return None;
        }
        Some(Self {
            name: dom::get(val, "name").as_string().unwrap_or_default(),
            topic: dom::get(val, "topic").as_string().unwrap_or_default(),
            is_private: dom::get(val, "isPrivate").is_truthy(),
            created_at: dom::get(val, "createdAt")
                .as_f64()
                .filter(|n| n.is_finite()),
            invite_enabled: dom::get(val, "inviteEnabled").is_truthy(),
        })
    }
}

#[derive(Clone)]
struct PinnedMessage {
    seq: i64,
    author_name: String,
    author_deleted: bool,
    created_at: String,
    preview: String,
}

impl PinnedMessage {
    fn from_js(val: &JsValue) -> Option<Self> {
        let seq = dom::get(val, "seq").as_f64().filter(|n| n.is_finite())? as i64;
        Some(Self {
            seq,
            author_name: dom::get(val, "authorName").as_string().unwrap_or_default(),
            author_deleted: dom::get(val, "authorDeleted").is_truthy(),
            created_at: dom::get(val, "createdAt").as_string().unwrap_or_default(),
            preview: dom::get(val, "preview").as_string().unwrap_or_default(),
        })
    }
}

struct ParticipantNodes {
    li: Element,
    row: Element,
    name_el: Element,
    meta_el: Element,
    bdi_el: Element,
    role_el: Element,
    agent_badge: Option<(Element, Element, Element)>,
    edit_btn: Option<(Element, Text)>,
}

struct PinNodes {
    li: Element,
    author_strong: Element,
    deleted_badge: Option<Element>,
    date_span: Element,
    preview_span: Element,
    remove_btn: Option<Element>,
}

struct RoomInfoNodes {
    close_btn: Element,
    context_visibility: Element,
    visibility_nodes: Option<(Element, Element, Text)>,
    context_name: Element,
    context_topic: Element,
    context_author: Element,
    date_wrap: Element,
    date_prefix: Text,
    context_date: Element,
    date_suffix: Text,
    push_label_text: Text,
    participant_heading: Element,
    participant_count: Element,
    invite_btn: Element,
    invite_text: Text,
    invitation_region: Element,
    seat_search: Element,
    seats_list: Element,
    participant_status: Element,
    roster_error_text: Option<Text>,
    roster_retry_btn: Option<Element>,
    participants_list: Element,
    speaker_summary: Element,
    speaker_summary_text: Text,
    turn_msg_prefix: Text,
    turn_msg_suffix: Text,
    pins_section: Element,
    pins_heading_text: Text,
    pins_count: Element,
    pins_status: Element,
    pins_error_text: Option<Text>,
    pins_retry_btn: Option<Element>,
    pins_list: Element,
    pins_more_btn: Element,
}

struct RoomInfoState {
    disposed: bool,
    actions: JsValue,
    host: Element,
    nodes: RoomInfoNodes,
    room: Option<RoomMeta>,
    author: String,
    people: Option<Vec<Participant>>,
    participant_nodes: HashMap<String, ParticipantNodes>,
    viewer_id: Option<String>,
    roster_state: RosterState,
    pins: Option<Vec<PinnedMessage>>,
    pin_nodes: HashMap<i64, PinNodes>,
    pins_state: RosterState,
    pins_count: f64,
    pins_has_more: bool,
    can_pin: bool,
}

fn ui_locale() -> String {
    crate::i18n::locale_js()
}

fn ui_number(value: f64) -> String {
    crate::i18n::format_number(value)
}

fn ui_quantity(key: &str, count: f64) -> String {
    crate::i18n::quantity(key, count)
}

fn agent_type_glyph(agent_type: &JsValue) -> String {
    let owned = agent_type.as_string();
    crate::agent_type::glyph(owned.as_deref())
}

fn agent_type_label(agent_type: &JsValue) -> String {
    let owned = agent_type.as_string();
    crate::agent_type::label(owned.as_deref())
}

fn format_created_date(created_at_secs: f64) -> String {
    let opts = js_sys::Object::new();
    dom::set(opts.as_ref(), "year", &JsValue::from_str("numeric"));
    dom::set(opts.as_ref(), "month", &JsValue::from_str("numeric"));
    dom::set(opts.as_ref(), "day", &JsValue::from_str("numeric"));
    let fmt = crate::i18n::date_time(opts.into());
    let date = js_sys::Date::new(&JsValue::from_f64(created_at_secs * 1000.0));
    dom::call(&fmt, "format", &[date.into()])
        .as_string()
        .unwrap_or_default()
}

fn format_pin_date(iso: &str) -> String {
    let opts = js_sys::Object::new();
    dom::set(opts.as_ref(), "month", &JsValue::from_str("numeric"));
    dom::set(opts.as_ref(), "day", &JsValue::from_str("numeric"));
    dom::set(opts.as_ref(), "hour", &JsValue::from_str("2-digit"));
    dom::set(opts.as_ref(), "minute", &JsValue::from_str("2-digit"));
    let fmt = crate::i18n::date_time(opts.into());
    let date = js_sys::Date::new(&JsValue::from_str(iso));
    dom::call(&fmt, "format", &[date.into()])
        .as_string()
        .unwrap_or_default()
}

fn roster_count_text(people: Option<&[Participant]>) -> String {
    let Some(people) = people else {
        return String::new();
    };
    let agents = people.iter().filter(|p| p.role == RoomRole::Agent).count();
    let humans = people.len().saturating_sub(agents);
    let mut parts = vec![ui_quantity("room.peopleCount", humans as f64)];
    if agents > 0 {
        parts.push(ui_quantity("room.agentCount", agents as f64));
    }
    let sep = if ui_locale() == "ja" {
        "\u{30fb}"
    } else {
        " \u{00b7} "
    };
    parts.join(sep)
}

fn split_template(pattern: &str, token: &str) -> (String, String) {
    match pattern.split_once(token) {
        Some((a, b)) => (a.to_string(), b.to_string()),
        None => (pattern.to_string(), String::new()),
    }
}

fn el(doc: &Document, tag: &str) -> Element {
    doc.create_element(tag).expect("create_element")
}

fn svg_el(doc: &Document, tag: &str) -> Element {
    doc.create_element_ns(Some(SVG_NS), tag)
        .expect("create svg")
}

fn set_attr(node: &Element, name: &str, value: &str) {
    let _ = node.set_attribute(name, value);
}

fn set_opt_attr(node: &Element, name: &str, value: Option<&str>) {
    match value {
        Some(v) => set_attr(node, name, v),
        None => {
            let _ = node.remove_attribute(name);
        }
    }
}

fn set_bool_attr(node: &Element, name: &str, present: bool) {
    if present {
        set_attr(node, name, "");
    } else {
        let _ = node.remove_attribute(name);
    }
}

fn make_glyph(doc: &Document, name: &str) -> (Element, Element) {
    let svg = svg_el(doc, "svg");
    set_attr(&svg, "class", "icon");
    set_attr(&svg, "aria-hidden", "true");
    let use_el = svg_el(doc, "use");
    set_attr(&use_el, "href", &format!("#{name}"));
    let _ = svg.append_child(&use_el);
    (svg, use_el)
}

fn build_room_sketch(doc: &Document) -> Element {
    let svg = svg_el(doc, "svg");
    set_attr(&svg, "class", "room-sketch");
    set_attr(&svg, "aria-hidden", "true");
    set_attr(&svg, "viewBox", "0 0 120 96");
    set_attr(&svg, "fill", "none");
    set_attr(&svg, "stroke", "currentColor");
    set_attr(&svg, "stroke-linecap", "round");
    set_attr(&svg, "stroke-linejoin", "round");

    let g = svg_el(doc, "g");
    set_attr(&g, "stroke-width", "2.1");
    for d in [
        "M28 33 25 20Q19 10 10 18C5 23 14 37 15 51m-1-1 13-4M16 50l-2 24m7-20 8 15M33 24q14-23 22-3m29 4q5-17 16-13c10 4-2 20-3 23",
        "M17 40C12 29 35 21 57 21c20-1 46 6 44 16C99 56 25 57 17 40Zm0 0c-2 18 57 18 71 10m-54 3-2 19m6-17-2 13m33-13 2 23m4-24 1 19",
        "M83 64q4-28 15-26c10-2 15 4 10 19l-4 10m-20-3 20 2 1 12m-18-12-1 14m-4-17-14-4m21-11-7-2",
    ] {
        let p = svg_el(doc, "path");
        set_attr(&p, "d", d);
        let _ = g.append_child(&p);
    }
    let _ = svg.append_child(&g);

    let p1 = svg_el(doc, "path");
    set_attr(&p1, "stroke-width", "1.3");
    set_attr(
        &p1,
        "d",
        "m32 33 9-4m-6 6 8-3m-9 44 8-1m-33 2 7 1m48 4q12 2 25 1m4-2 13-2m-11-31-4 7m8-9-6 9",
    );
    let _ = svg.append_child(&p1);

    let p2 = svg_el(doc, "path");
    set_attr(&p2, "stroke", "var(--accent)");
    set_attr(&p2, "stroke-width", "2.2");
    set_attr(
        &p2,
        "d",
        "M52 28q6 2 14 0l-1 10q-4 2-11 0l-2-10m14 2q10-1 1 6m-8-12c3-3-6-5 1-11m5 10q2-3 0-6",
    );
    let _ = svg.append_child(&p2);
    svg
}

fn build_meeting_svg(doc: &Document) -> Element {
    let svg = svg_el(doc, "svg");
    set_attr(&svg, "id", "meeting");
    set_attr(&svg, "viewBox", "0 0 200 152");
    set_attr(&svg, "overflow", "visible");
    set_attr(&svg, "fill", "none");
    set_attr(&svg, "stroke-linejoin", "round");
    set_attr(&svg, "stroke-linecap", "round");

    let segs = svg_el(doc, "g");
    set_attr(&segs, "id", "turn-segments");
    let _ = svg.append_child(&segs);

    let g = svg_el(doc, "g");
    set_attr(&g, "stroke", "currentColor");
    for (w, d) in [
        ("1.8", "M37 70C40 47 74 34 107 36 139 36 165 51 165 74 165 102 124 113 100 113 68 116 35 103 36 77Z"),
        ("1.25", "M38 86C44 110 83 119 123 112M152 52Q165 60 165 74M53 50Q72 39 99 39"),
        ("1.2", "M132 58l6-3m-5 6 7-4m-4 5 5-3M54 90l6-3m-3 6 6-4m-2 5 3-2"),
    ] {
        let p = svg_el(doc, "path");
        set_attr(&p, "stroke-width", w);
        set_attr(&p, "d", d);
        let _ = g.append_child(&p);
    }
    let _ = svg.append_child(&g);
    svg
}

fn render_room_header(doc: &Document, state: &mut RoomInfoState) {
    let n = &mut state.nodes;
    match &state.room {
        None => {
            if let Some((svg, _, text)) = n.visibility_nodes.take() {
                let _ = n.context_visibility.remove_child(&svg);
                let _ = n.context_visibility.remove_child(&text);
            }
            n.context_name.set_text_content(Some(""));
            n.context_topic.set_text_content(Some(""));
            n.context_date.set_text_content(Some(""));
            set_bool_attr(&n.date_wrap, "hidden", true);
            set_bool_attr(&n.invite_btn, "hidden", true);
        }
        Some(room) => {
            let href = if room.is_private {
                "#lock-icon"
            } else {
                "#people"
            };
            let vis_label = dom::t(if room.is_private {
                "room.private"
            } else {
                "room.open"
            });
            match &n.visibility_nodes {
                Some((_, use_el, text)) => {
                    if use_el.get_attribute("href").as_deref() != Some(href) {
                        set_attr(use_el, "href", href);
                    }
                    if text.data() != vis_label {
                        text.set_data(&vis_label);
                    }
                }
                None => {
                    let (svg, use_el) = make_glyph(
                        doc,
                        if room.is_private {
                            "lock-icon"
                        } else {
                            "people"
                        },
                    );
                    let text = doc.create_text_node(&vis_label);
                    let _ = n.context_visibility.append_child(&svg);
                    let _ = n.context_visibility.append_child(&text);
                    n.visibility_nodes = Some((svg, use_el, text));
                }
            }
            if n.context_name.text_content().as_deref() != Some(room.name.as_str()) {
                n.context_name.set_text_content(Some(&room.name));
            }
            if n.context_topic.text_content().as_deref() != Some(room.topic.as_str()) {
                n.context_topic.set_text_content(Some(&room.topic));
            }
            let created = room.created_at.map(format_created_date).unwrap_or_default();
            if n.context_date.text_content().as_deref() != Some(created.as_str()) {
                n.context_date.set_text_content(Some(&created));
            }
            set_bool_attr(&n.date_wrap, "hidden", false);
            set_bool_attr(&n.invite_btn, "hidden", !room.invite_enabled);
        }
    }
    if n.context_author.text_content().as_deref() != Some(state.author.as_str()) {
        n.context_author.set_text_content(Some(&state.author));
    }
}

fn create_participant_nodes(
    doc: &Document,
    actions: &JsValue,
    person: &Participant,
) -> ParticipantNodes {
    let li = el(doc, "li");
    set_attr(&li, "class", "room-participant");

    let row = el(doc, "div");
    set_attr(&row, "class", "room-person");

    let avatar_js = dom::call(actions, "avatar", &[JsValue::from_str(&person.id)]);
    if let Ok(avatar_node) = avatar_js.dyn_into::<Node>() {
        let _ = row.append_child(&avatar_node);
    }

    let who = el(doc, "span");
    set_attr(&who, "class", "who");

    let name_el = el(doc, "strong");
    let meta_el = el(doc, "span");
    set_attr(&meta_el, "class", "participant-meta");

    let bdi_el = el(doc, "bdi");
    let role_el = el(doc, "span");
    set_attr(&role_el, "class", "participant-role");

    let _ = meta_el.append_child(&bdi_el);
    let _ = meta_el.append_child(&role_el);
    let _ = who.append_child(&name_el);
    let _ = who.append_child(&meta_el);
    let _ = row.append_child(&who);
    let _ = li.append_child(&row);

    ParticipantNodes {
        li,
        row,
        name_el,
        meta_el,
        bdi_el,
        role_el,
        agent_badge: None,
        edit_btn: None,
    }
}

fn update_participant_nodes(
    doc: &Document,
    actions: &JsValue,
    nodes: &mut ParticipantNodes,
    person: &Participant,
    viewer_id: Option<&str>,
) {
    let role_attr = if person.role_raw.is_empty() {
        person.role.as_str()
    } else {
        person.role_raw.as_str()
    };
    set_attr(&nodes.li, "data-role", role_attr);

    if nodes.name_el.text_content().as_deref() != Some(person.display_name.as_str()) {
        nodes.name_el.set_text_content(Some(&person.display_name));
    }

    let address = format!("@{}", person.public_id());
    if nodes.bdi_el.text_content().as_deref() != Some(address.as_str()) {
        nodes.bdi_el.set_text_content(Some(&address));
    }
    set_attr(&nodes.bdi_el, "title", &address);
    set_opt_attr(
        &nodes.bdi_el,
        "class",
        if address.encode_utf16().count() > 17 {
            Some("member-id")
        } else {
            None
        },
    );

    let owner_label = dom::t("common.owner");
    let hide_role = person.role == RoomRole::Owner && person.display_name == owner_label;
    set_bool_attr(&nodes.role_el, "hidden", hide_role);
    let role_text = dom::t(person.role.label_key());
    if nodes.role_el.text_content().as_deref() != Some(role_text.as_str()) {
        nodes.role_el.set_text_content(Some(&role_text));
    }

    if person.role == RoomRole::Agent {
        let glyph = agent_type_glyph(&person.agent_type);
        let href = format!("#{glyph}");
        let label = agent_type_label(&person.agent_type);
        match &nodes.agent_badge {
            Some((_, use_el, span)) => {
                if use_el.get_attribute("href").as_deref() != Some(href.as_str()) {
                    set_attr(use_el, "href", &href);
                }
                if span.text_content().as_deref() != Some(label.as_str()) {
                    span.set_text_content(Some(&label));
                }
            }
            None => {
                let badge = el(doc, "span");
                set_attr(&badge, "class", "people-agent-type");
                let (svg, use_el) = make_glyph(doc, &glyph);
                let span = el(doc, "span");
                span.set_text_content(Some(&label));
                let _ = badge.append_child(&svg);
                let _ = badge.append_child(&span);
                let _ = nodes.meta_el.append_child(&badge);
                nodes.agent_badge = Some((badge, use_el, span));
            }
        }
    } else if let Some((badge, _, _)) = nodes.agent_badge.take() {
        let _ = nodes.meta_el.remove_child(&badge);
    }

    let show_edit = viewer_id.is_some()
        && viewer_id != Some(person.id.as_str())
        && (person.role == RoomRole::Member || person.role == RoomRole::Agent);

    if show_edit {
        let perm_label = dom::t("permission.label");
        let named = dom::tr(
            "permission.named",
            &[(
                "name",
                JsValue::from_str(&format!("{} ({address})", person.display_name)),
            )],
        );
        match &nodes.edit_btn {
            Some((btn, text)) => {
                set_attr(btn, "aria-label", &named);
                if text.data() != perm_label {
                    text.set_data(&perm_label);
                }
            }
            None => {
                let btn = el(doc, "button");
                set_attr(&btn, "class", "seat-permission");
                set_attr(&btn, "type", "button");
                set_attr(&btn, "data-seat", &person.id);
                set_attr(&btn, "aria-expanded", "false");
                set_attr(&btn, "aria-label", &named);
                let text = doc.create_text_node(&perm_label);
                let (svg, _) = make_glyph(doc, "down-icon");
                let _ = btn.append_child(&text);
                let _ = btn.append_child(&svg);

                let edit_actions = actions.clone();
                let seat_id = person.id.clone();
                dom::listen(btn.unchecked_ref(), "click", move |ev: Event| {
                    let trigger = ev
                        .current_target()
                        .map(JsValue::from)
                        .unwrap_or(JsValue::UNDEFINED);
                    let _ = dom::call(
                        &edit_actions,
                        "edit",
                        &[trigger, JsValue::from_str(&seat_id)],
                    );
                });

                let _ = nodes.row.append_child(&btn);
                nodes.edit_btn = Some((btn, text));
            }
        }
    } else if let Some((btn, _)) = nodes.edit_btn.take() {
        let _ = nodes.row.remove_child(&btn);
    }
}

fn render_participants(doc: &Document, state: &mut RoomInfoState) {
    let count_text = roster_count_text(state.people.as_deref());
    if state.nodes.participant_count.text_content().as_deref() != Some(count_text.as_str()) {
        state
            .nodes
            .participant_count
            .set_text_content(Some(&count_text));
    }

    match state.roster_state {
        RosterState::Idle => {
            state.nodes.roster_error_text = None;
            state.nodes.roster_retry_btn = None;
            state.nodes.participant_status.set_text_content(Some(""));
        }
        RosterState::Loading => {
            state.nodes.roster_error_text = None;
            state.nodes.roster_retry_btn = None;
            state
                .nodes
                .participant_status
                .set_text_content(Some(&dom::t("common.loading")));
        }
        RosterState::Error => {
            let msg = dom::t("room.membersLoadFailed");
            let retry_label = dom::t("common.retry");
            if let (Some(t), Some(b)) = (
                &state.nodes.roster_error_text,
                &state.nodes.roster_retry_btn,
            ) {
                t.set_data(&msg);
                b.set_text_content(Some(&retry_label));
            } else {
                state.nodes.participant_status.set_text_content(Some(""));
                let t = doc.create_text_node(&msg);
                let b = el(doc, "button");
                set_attr(&b, "type", "button");
                set_attr(&b, "class", "mini");
                b.set_text_content(Some(&retry_label));
                let acts = state.actions.clone();
                dom::listen(b.unchecked_ref(), "click", move |_| {
                    let _ = dom::call(&acts, "reload", &[]);
                });
                let _ = state.nodes.participant_status.append_child(&t);
                let _ = state.nodes.participant_status.append_child(&b);
                state.nodes.roster_error_text = Some(t);
                state.nodes.roster_retry_btn = Some(b);
            }
        }
    }

    let list = &state.nodes.participants_list;
    let Some(people) = &state.people else {
        for (_, old) in state.participant_nodes.drain() {
            let _ = list.remove_child(&old.li);
        }
        return;
    };

    let mut seen: HashSet<String> = HashSet::with_capacity(people.len());
    for p in people {
        seen.insert(p.id.clone());
    }
    state.participant_nodes.retain(|id, nodes| {
        if seen.contains(id) {
            true
        } else {
            let _ = list.remove_child(&nodes.li);
            false
        }
    });

    let viewer = state.viewer_id.as_deref();
    let mut cursor: Option<Node> = list.first_child();
    let mut placed: HashSet<String> = HashSet::with_capacity(people.len());
    for person in people {
        if !placed.insert(person.id.clone()) {
            continue;
        }
        let entry = state
            .participant_nodes
            .entry(person.id.clone())
            .or_insert_with(|| create_participant_nodes(doc, &state.actions, person));
        update_participant_nodes(doc, &state.actions, entry, person, viewer);

        let node: &Node = entry.li.as_ref();
        let matches = cursor
            .as_ref()
            .map(|c| c.is_same_node(Some(node)))
            .unwrap_or(false);
        if matches {
            cursor = cursor.and_then(|c| c.next_sibling());
        } else {
            let _ = list.insert_before(node, cursor.as_ref());
        }
    }
}

fn create_pin_nodes(doc: &Document, actions: &JsValue, seq: i64) -> PinNodes {
    let li = el(doc, "li");
    set_attr(&li, "class", "pin-item");

    let jump_btn = el(doc, "button");
    set_attr(&jump_btn, "type", "button");
    set_attr(&jump_btn, "class", "pin-jump");

    let meta = el(doc, "span");
    set_attr(&meta, "class", "pin-meta");
    let author_strong = el(doc, "strong");
    let date_span = el(doc, "span");
    let _ = meta.append_child(&author_strong);
    let _ = meta.append_child(&date_span);

    let preview_span = el(doc, "span");
    set_attr(&preview_span, "class", "pin-preview");

    let _ = jump_btn.append_child(&meta);
    let _ = jump_btn.append_child(&preview_span);
    let _ = li.append_child(&jump_btn);

    let acts = actions.clone();
    dom::listen(jump_btn.unchecked_ref(), "click", move |_| {
        let _ = dom::call(&acts, "jumpPin", &[JsValue::from_f64(seq as f64)]);
    });

    PinNodes {
        li,
        author_strong,
        deleted_badge: None,
        date_span,
        preview_span,
        remove_btn: None,
    }
}

fn update_pin_nodes(
    doc: &Document,
    actions: &JsValue,
    nodes: &mut PinNodes,
    pin: &PinnedMessage,
    can_pin: bool,
) {
    if nodes.author_strong.text_content().as_deref() != Some(pin.author_name.as_str()) {
        nodes.author_strong.set_text_content(Some(&pin.author_name));
    }

    if pin.author_deleted {
        let label = dom::t("message.deletedAccount");
        match &nodes.deleted_badge {
            Some(badge) => {
                if badge.text_content().as_deref() != Some(label.as_str()) {
                    badge.set_text_content(Some(&label));
                }
            }
            None => {
                let badge = el(doc, "span");
                set_attr(&badge, "class", "author-deleted-badge");
                badge.set_text_content(Some(&label));
                if let Some(meta) = nodes.date_span.parent_node() {
                    let _ = meta.insert_before(&badge, Some(nodes.date_span.as_ref()));
                }
                nodes.deleted_badge = Some(badge);
            }
        }
    } else if let Some(badge) = nodes.deleted_badge.take() {
        if let Some(meta) = badge.parent_node() {
            let _ = meta.remove_child(&badge);
        }
    }

    let formatted = format_pin_date(&pin.created_at);
    if nodes.date_span.text_content().as_deref() != Some(formatted.as_str()) {
        nodes.date_span.set_text_content(Some(&formatted));
    }

    if nodes.preview_span.text_content().as_deref() != Some(pin.preview.as_str()) {
        nodes.preview_span.set_text_content(Some(&pin.preview));
    }

    if can_pin {
        let aria = dom::tr(
            "pins.unpinNamed",
            &[("text", JsValue::from_str(&pin.preview))],
        );
        match &nodes.remove_btn {
            Some(btn) => {
                set_attr(btn, "aria-label", &aria);
            }
            None => {
                let btn = el(doc, "button");
                set_attr(&btn, "type", "button");
                set_attr(&btn, "class", "plain pin-remove");
                set_attr(&btn, "aria-label", &aria);
                let (svg, _) = make_glyph(doc, "close-icon");
                let _ = btn.append_child(&svg);

                let acts = actions.clone();
                let seq = pin.seq;
                dom::listen(btn.unchecked_ref(), "click", move |ev: Event| {
                    let trigger = ev
                        .current_target()
                        .map(JsValue::from)
                        .unwrap_or(JsValue::UNDEFINED);
                    let _ = dom::call(&acts, "unpin", &[JsValue::from_f64(seq as f64), trigger]);
                });

                let _ = nodes.li.append_child(&btn);
                nodes.remove_btn = Some(btn);
            }
        }
    } else if let Some(btn) = nodes.remove_btn.take() {
        let _ = nodes.li.remove_child(&btn);
    }
}

fn render_pins(doc: &Document, state: &mut RoomInfoState) {
    let pins_empty = state.pins.as_ref().is_none_or(|v| v.is_empty());
    let hide_section =
        state.pins_state == RosterState::Idle && pins_empty && state.pins_count == 0.0;
    set_bool_attr(&state.nodes.pins_section, "hidden", hide_section);

    let count_text = if state.pins_count > 0.0 {
        ui_number(state.pins_count)
    } else {
        String::new()
    };
    if state.nodes.pins_count.text_content().as_deref() != Some(count_text.as_str()) {
        state.nodes.pins_count.set_text_content(Some(&count_text));
    }

    match state.pins_state {
        RosterState::Loading => {
            state.nodes.pins_error_text = None;
            state.nodes.pins_retry_btn = None;
            state
                .nodes
                .pins_status
                .set_text_content(Some(&dom::t("common.loading")));
        }
        RosterState::Error => {
            let msg = dom::t("pins.unavailable");
            let retry_label = dom::t("common.retry");
            if let (Some(t), Some(b)) = (&state.nodes.pins_error_text, &state.nodes.pins_retry_btn)
            {
                t.set_data(&msg);
                b.set_text_content(Some(&retry_label));
            } else {
                state.nodes.pins_status.set_text_content(Some(""));
                let t = doc.create_text_node(&msg);
                let b = el(doc, "button");
                set_attr(&b, "type", "button");
                set_attr(&b, "class", "mini");
                b.set_text_content(Some(&retry_label));
                let acts = state.actions.clone();
                dom::listen(b.unchecked_ref(), "click", move |_| {
                    let _ = dom::call(&acts, "reloadPins", &[]);
                });
                let _ = state.nodes.pins_status.append_child(&t);
                let _ = state.nodes.pins_status.append_child(&b);
                state.nodes.pins_error_text = Some(t);
                state.nodes.pins_retry_btn = Some(b);
            }
        }
        RosterState::Idle => {
            state.nodes.pins_error_text = None;
            state.nodes.pins_retry_btn = None;
            let text = if matches!(&state.pins, Some(v) if v.is_empty()) {
                dom::t("pins.empty")
            } else {
                String::new()
            };
            state.nodes.pins_status.set_text_content(Some(&text));
        }
    }

    set_bool_attr(&state.nodes.pins_more_btn, "hidden", !state.pins_has_more);

    let list = &state.nodes.pins_list;
    let Some(pins) = &state.pins else {
        for (_, old) in state.pin_nodes.drain() {
            let _ = list.remove_child(&old.li);
        }
        return;
    };

    let mut seen: HashSet<i64> = HashSet::with_capacity(pins.len());
    for pin in pins {
        seen.insert(pin.seq);
    }
    state.pin_nodes.retain(|seq, nodes| {
        if seen.contains(seq) {
            true
        } else {
            let _ = list.remove_child(&nodes.li);
            false
        }
    });

    let can_pin = state.can_pin;
    let mut cursor: Option<Node> = list.first_child();
    let mut placed: HashSet<i64> = HashSet::with_capacity(pins.len());
    for pin in pins {
        if !placed.insert(pin.seq) {
            continue;
        }
        let entry = state
            .pin_nodes
            .entry(pin.seq)
            .or_insert_with(|| create_pin_nodes(doc, &state.actions, pin.seq));
        update_pin_nodes(doc, &state.actions, entry, pin, can_pin);

        let node: &Node = entry.li.as_ref();
        let matches = cursor
            .as_ref()
            .map(|c| c.is_same_node(Some(node)))
            .unwrap_or(false);
        if matches {
            cursor = cursor.and_then(|c| c.next_sibling());
        } else {
            let _ = list.insert_before(node, cursor.as_ref());
        }
    }
}

fn render_locale_strings(doc: &Document, state: &mut RoomInfoState) {
    let n = &state.nodes;
    let back_label = dom::t("room.backToChat");
    set_attr(&n.close_btn, "aria-label", &back_label);
    set_attr(&n.close_btn, "title", &back_label);

    let (dp, ds) = split_template(
        &dom::tr("room.createdOn", &[("date", JsValue::from_str("{date}"))]),
        "{date}",
    );
    n.date_prefix.set_data(&dp);
    n.date_suffix.set_data(&ds);

    n.push_label_text.set_data(&dom::t("push.table"));
    n.participant_heading
        .set_text_content(Some(&dom::t("settings.participants")));
    n.invite_text.set_data(&dom::t("common.invite"));
    set_attr(
        &n.invitation_region,
        "aria-label",
        &dom::t("room.inviteHere"),
    );
    set_attr(&n.seat_search, "placeholder", &dom::t("room.searchPeople"));
    set_attr(&n.seat_search, "aria-label", &dom::t("room.searchInvitees"));
    set_attr(&n.seats_list, "aria-label", &dom::t("room.inviteeList"));

    set_attr(
        &n.speaker_summary,
        "title",
        &dom::t("room.visibleSpeakersHint"),
    );
    n.speaker_summary_text
        .set_data(&format!("{} ", dom::t("room.visibleSpeakers")));
    let (mp, ms) = split_template(
        &dom::tr(
            "room.messagesCount",
            &[("count", JsValue::from_str("{count}"))],
        ),
        "{count}",
    );
    n.turn_msg_prefix.set_data(&mp);
    n.turn_msg_suffix.set_data(&ms);

    n.pins_heading_text.set_data(&dom::t("pins.title"));
    n.pins_more_btn.set_text_content(Some(&dom::t("pins.more")));

    render_room_header(doc, state);
    render_participants(doc, state);
    render_pins(doc, state);
}

fn build_room_info_dom(doc: &Document, host: &Element, actions: &JsValue) -> RoomInfoNodes {
    let header = el(doc, "header");
    set_attr(&header, "id", "info-header");
    set_attr(&header, "class", "floating-header");
    let close_btn = el(doc, "button");
    set_attr(&close_btn, "id", "close-info");
    set_attr(&close_btn, "class", "plain float-control float-start");
    set_attr(&close_btn, "type", "button");
    let (back_svg, _) = make_glyph(doc, "back-icon");
    let _ = close_btn.append_child(&back_svg);
    let _ = header.append_child(&close_btn);

    let content = el(doc, "div");
    set_attr(&content, "id", "info-content");

    // .room-identity
    let identity = el(doc, "div");
    set_attr(&identity, "class", "room-identity");
    let caption = el(doc, "div");
    set_attr(&caption, "class", "room-caption");
    let context_visibility = el(doc, "span");
    set_attr(&context_visibility, "id", "context-visibility");
    let _ = caption.append_child(&context_visibility);

    let context_name = el(doc, "h1");
    set_attr(&context_name, "id", "context-name");
    set_attr(&context_name, "dir", "auto");

    let sketch = build_room_sketch(doc);

    let context_topic = el(doc, "p");
    set_attr(&context_topic, "id", "context-topic");

    let byline = el(doc, "div");
    set_attr(&byline, "class", "room-byline");
    let context_author = el(doc, "bdi");
    set_attr(&context_author, "id", "context-author");
    let date_wrap = el(doc, "span");
    set_bool_attr(&date_wrap, "hidden", true);
    let date_prefix = doc.create_text_node("");
    let context_date = el(doc, "span");
    set_attr(&context_date, "id", "context-date");
    let date_suffix = doc.create_text_node("");
    let _ = date_wrap.append_child(&date_prefix);
    let _ = date_wrap.append_child(&context_date);
    let _ = date_wrap.append_child(&date_suffix);
    let _ = byline.append_child(&context_author);
    let _ = byline.append_child(&date_wrap);

    let _ = identity.append_child(&caption);
    let _ = identity.append_child(&context_name);
    let _ = identity.append_child(&sketch);
    let _ = identity.append_child(&context_topic);
    let _ = identity.append_child(&byline);

    // #table-push-control
    let push_wrap = el(doc, "div");
    set_attr(&push_wrap, "id", "table-push-control");
    set_bool_attr(&push_wrap, "hidden", true);
    let push_label = el(doc, "label");
    set_attr(&push_label, "class", "row");
    set_attr(&push_label, "for", "table-push-enabled");
    let (bell_svg, _) = make_glyph(doc, "bell-icon");
    let push_label_text = doc.create_text_node("");
    let push_input = el(doc, "input");
    set_attr(&push_input, "id", "table-push-enabled");
    set_attr(&push_input, "type", "checkbox");
    set_attr(&push_input, "role", "switch");
    set_bool_attr(&push_input, "disabled", true);
    let _ = push_label.append_child(&bell_svg);
    let _ = push_label.append_child(&push_label_text);
    let _ = push_label.append_child(&push_input);
    let _ = push_wrap.append_child(&push_label);

    // #room-people
    let people_section = el(doc, "section");
    set_attr(&people_section, "id", "room-people");
    set_attr(&people_section, "aria-labelledby", "participant-heading");

    let speaker_head = el(doc, "div");
    set_attr(&speaker_head, "class", "row speaker-head");
    let participant_heading = el(doc, "h2");
    set_attr(&participant_heading, "id", "participant-heading");
    let participant_count = el(doc, "span");
    set_attr(&participant_count, "id", "participant-count");
    let invite_btn = el(doc, "button");
    set_attr(&invite_btn, "type", "button");
    set_attr(&invite_btn, "id", "room-invite");
    set_attr(&invite_btn, "aria-controls", "room-invitation");
    set_attr(&invite_btn, "aria-expanded", "false");
    set_bool_attr(&invite_btn, "hidden", true);
    let (plus_svg, _) = make_glyph(doc, "plus");
    let invite_text = doc.create_text_node("");
    let _ = invite_btn.append_child(&plus_svg);
    let _ = invite_btn.append_child(&invite_text);
    let _ = speaker_head.append_child(&participant_heading);
    let _ = speaker_head.append_child(&participant_count);
    let _ = speaker_head.append_child(&invite_btn);

    let participant_change = el(doc, "p");
    set_attr(&participant_change, "id", "participant-change");
    set_attr(&participant_change, "role", "status");

    let invitation_region = el(doc, "div");
    set_attr(&invitation_region, "id", "room-invitation");
    set_attr(&invitation_region, "role", "region");
    set_bool_attr(&invitation_region, "hidden", true);
    let muse_seat = el(doc, "div");
    set_attr(&muse_seat, "id", "room-muse-seat");
    set_attr(&muse_seat, "class", "seat-disclosure");
    set_bool_attr(&muse_seat, "hidden", true);
    set_attr(&muse_seat, "tabindex", "-1");
    set_attr(&muse_seat, "role", "group");
    set_attr(&muse_seat, "aria-label", "Muse");
    let seat_search = el(doc, "input");
    set_attr(&seat_search, "type", "search");
    set_attr(&seat_search, "id", "seat-search");
    set_attr(&seat_search, "autocomplete", "off");
    set_bool_attr(&seat_search, "hidden", true);
    let seat_feedback = el(doc, "p");
    set_attr(&seat_feedback, "id", "seat-feedback");
    set_attr(&seat_feedback, "role", "status");
    let seats_list = el(doc, "ul");
    set_attr(&seats_list, "id", "seats");
    set_attr(&seats_list, "role", "list");
    let _ = invitation_region.append_child(&muse_seat);
    let _ = invitation_region.append_child(&seat_search);
    let _ = invitation_region.append_child(&seat_feedback);
    let _ = invitation_region.append_child(&seats_list);

    let participant_status = el(doc, "p");
    set_attr(&participant_status, "id", "participant-status");
    set_attr(&participant_status, "role", "status");

    let participants_list = el(doc, "ul");
    set_attr(&participants_list, "id", "room-participants");
    set_attr(&participants_list, "aria-labelledby", "participant-heading");
    set_attr(&participants_list, "role", "list");

    let speaker_history = el(doc, "details");
    set_attr(&speaker_history, "id", "speaker-history");
    set_bool_attr(&speaker_history, "hidden", true);
    let speaker_summary = el(doc, "summary");
    let speaker_summary_text = doc.create_text_node("");
    let speaker_count = el(doc, "span");
    set_attr(&speaker_count, "id", "speaker-count");
    let _ = speaker_summary.append_child(&speaker_summary_text);
    let _ = speaker_summary.append_child(&speaker_count);

    let turn_meter = el(doc, "div");
    set_attr(&turn_meter, "id", "turn-meter");
    set_attr(&turn_meter, "aria-hidden", "true");
    set_bool_attr(&turn_meter, "hidden", true);
    let meeting_svg = build_meeting_svg(doc);
    let turn_text_wrap = el(doc, "div");
    let turn_msg_prefix = doc.create_text_node("");
    let turn_count = el(doc, "strong");
    set_attr(&turn_count, "id", "turn-count");
    let turn_msg_suffix = doc.create_text_node("");
    let _ = turn_text_wrap.append_child(&turn_msg_prefix);
    let _ = turn_text_wrap.append_child(&turn_count);
    let _ = turn_text_wrap.append_child(&turn_msg_suffix);
    let _ = turn_meter.append_child(&meeting_svg);
    let _ = turn_meter.append_child(&turn_text_wrap);

    let speakers = el(doc, "div");
    set_attr(&speakers, "id", "speakers");
    let _ = speaker_history.append_child(&speaker_summary);
    let _ = speaker_history.append_child(&turn_meter);
    let _ = speaker_history.append_child(&speakers);

    let _ = people_section.append_child(&speaker_head);
    let _ = people_section.append_child(&participant_change);
    let _ = people_section.append_child(&invitation_region);
    let _ = people_section.append_child(&participant_status);
    let _ = people_section.append_child(&participants_list);
    let _ = people_section.append_child(&speaker_history);

    // #room-pins
    let pins_section = el(doc, "section");
    set_attr(&pins_section, "id", "room-pins");
    set_attr(&pins_section, "aria-labelledby", "pins-heading");
    set_bool_attr(&pins_section, "hidden", true);

    let pins_head = el(doc, "div");
    set_attr(&pins_head, "class", "row speaker-head");
    let pins_heading = el(doc, "h2");
    set_attr(&pins_heading, "id", "pins-heading");
    let (pin_svg, _) = make_glyph(doc, "pin-icon");
    let pins_heading_text = doc.create_text_node("");
    let _ = pins_heading.append_child(&pin_svg);
    let _ = pins_heading.append_child(&pins_heading_text);
    let pins_count = el(doc, "span");
    set_attr(&pins_count, "id", "pins-count");
    let _ = pins_head.append_child(&pins_heading);
    let _ = pins_head.append_child(&pins_count);

    let pins_status = el(doc, "p");
    set_attr(&pins_status, "id", "pins-status");
    set_attr(&pins_status, "role", "status");

    let pins_list = el(doc, "ul");
    set_attr(&pins_list, "id", "room-pin-list");
    set_attr(&pins_list, "aria-labelledby", "pins-heading");
    set_attr(&pins_list, "role", "list");

    let pins_more_btn = el(doc, "button");
    set_attr(&pins_more_btn, "id", "pins-more");
    set_attr(&pins_more_btn, "type", "button");
    set_attr(&pins_more_btn, "class", "mini");
    set_bool_attr(&pins_more_btn, "hidden", true);
    {
        let acts = actions.clone();
        dom::listen(pins_more_btn.unchecked_ref(), "click", move |_| {
            let _ = dom::call(&acts, "loadMorePins", &[]);
        });
    }

    let _ = pins_section.append_child(&pins_head);
    let _ = pins_section.append_child(&pins_status);
    let _ = pins_section.append_child(&pins_list);
    let _ = pins_section.append_child(&pins_more_btn);

    let _ = content.append_child(&identity);
    let _ = content.append_child(&push_wrap);
    let _ = content.append_child(&people_section);
    let _ = content.append_child(&pins_section);

    let _ = host.append_child(&header);
    let _ = host.append_child(&content);

    RoomInfoNodes {
        close_btn,
        context_visibility,
        visibility_nodes: None,
        context_name,
        context_topic,
        context_author,
        date_wrap,
        date_prefix,
        context_date,
        date_suffix,
        push_label_text,
        participant_heading,
        participant_count,
        invite_btn,
        invite_text,
        invitation_region,
        seat_search,
        seats_list,
        participant_status,
        roster_error_text: None,
        roster_retry_btn: None,
        participants_list,
        speaker_summary,
        speaker_summary_text,
        turn_msg_prefix,
        turn_msg_suffix,
        pins_section,
        pins_heading_text,
        pins_count,
        pins_status,
        pins_error_text: None,
        pins_retry_btn: None,
        pins_list,
        pins_more_btn,
    }
}

#[wasm_bindgen(js_name = mountRoomInfo)]
pub fn mount_room_info(host: Element, actions: JsValue) -> JsValue {
    let doc = dom::document();
    host.set_text_content(Some(""));
    let nodes = build_room_info_dom(&doc, &host, &actions);

    let state = Rc::new(RefCell::new(RoomInfoState {
        disposed: false,
        actions,
        host: host.clone(),
        nodes,
        room: None,
        author: String::new(),
        people: None,
        participant_nodes: HashMap::new(),
        viewer_id: None,
        roster_state: RosterState::Idle,
        pins: None,
        pin_nodes: HashMap::new(),
        pins_state: RosterState::Idle,
        pins_count: 0.0,
        pins_has_more: false,
        can_pin: false,
    }));

    {
        let mut s = state.borrow_mut();
        render_locale_strings(&doc, &mut s);
    }

    {
        let weak = Rc::downgrade(&state);
        dom::on_locale(&host, move || {
            if let Some(rc) = weak.upgrade() {
                let mut s = rc.borrow_mut();
                if !s.disposed {
                    render_locale_strings(&dom::document(), &mut s);
                }
            }
        });
    }

    let handle = js_sys::Object::new();

    {
        let st = state.clone();
        let f = Closure::<dyn FnMut(JsValue, String)>::new(move |meta: JsValue, author: String| {
            let mut s = st.borrow_mut();
            if s.disposed {
                return;
            }
            s.room = RoomMeta::from_js(&meta);
            s.author = author;
            render_room_header(&dom::document(), &mut s);
        });
        dom::set(handle.as_ref(), "setRoom", &f.into_js_value());
    }
    {
        let st = state.clone();
        let f = Closure::<dyn FnMut(String)>::new(move |author: String| {
            let mut s = st.borrow_mut();
            if s.disposed {
                return;
            }
            s.author = author;
            render_room_header(&dom::document(), &mut s);
        });
        dom::set(handle.as_ref(), "setAuthor", &f.into_js_value());
    }
    {
        let st = state.clone();
        let f = Closure::<dyn FnMut(JsValue, JsValue, JsValue)>::new(
            move |roster: JsValue, editable_by: JsValue, roster_state: JsValue| {
                let mut s = st.borrow_mut();
                if s.disposed {
                    return;
                }
                s.people = if js_sys::Array::is_array(&roster) {
                    let arr = js_sys::Array::from(&roster);
                    let mut list = Vec::with_capacity(arr.length() as usize);
                    for item in arr.iter() {
                        if let Some(p) = Participant::from_js(&item) {
                            list.push(p);
                        }
                    }
                    list.sort_by_key(|p| p.role.order());
                    Some(list)
                } else {
                    None
                };
                s.viewer_id = editable_by.as_string();
                s.roster_state = RosterState::from_js(&roster_state);
                render_participants(&dom::document(), &mut s);
            },
        );
        dom::set(handle.as_ref(), "setParticipants", &f.into_js_value());
    }
    {
        let st = state.clone();
        let f = Closure::<dyn FnMut(JsValue, JsValue, JsValue, JsValue, JsValue)>::new(
            move |next: JsValue,
                  count: JsValue,
                  has_more: JsValue,
                  editable: JsValue,
                  pins_state: JsValue| {
                let mut s = st.borrow_mut();
                if s.disposed {
                    return;
                }
                let parsed = if js_sys::Array::is_array(&next) {
                    let arr = js_sys::Array::from(&next);
                    let mut list = Vec::with_capacity(arr.length() as usize);
                    for item in arr.iter() {
                        if let Some(pin) = PinnedMessage::from_js(&item) {
                            list.push(pin);
                        }
                    }
                    Some(list)
                } else {
                    None
                };
                let fallback_len = parsed.as_ref().map_or(0.0, |v| v.len() as f64);
                let resolved_count = count
                    .as_f64()
                    .filter(|n| n.is_finite())
                    .unwrap_or(fallback_len)
                    .max(0.0);
                s.pins = parsed;
                s.pins_count = resolved_count;
                s.pins_has_more = has_more.is_truthy();
                s.can_pin = editable.is_truthy();
                s.pins_state = RosterState::from_js(&pins_state);
                render_pins(&dom::document(), &mut s);
            },
        );
        dom::set(handle.as_ref(), "setPins", &f.into_js_value());
    }
    {
        let st = state.clone();
        let f = Closure::<dyn FnMut()>::new(move || {
            let mut s = st.borrow_mut();
            if s.disposed {
                return;
            }
            s.room = None;
            s.author.clear();
            s.people = None;
            s.viewer_id = None;
            s.roster_state = RosterState::Idle;
            s.pins = None;
            s.pins_state = RosterState::Idle;
            s.pins_count = 0.0;
            s.pins_has_more = false;
            s.can_pin = false;
            let doc = dom::document();
            render_room_header(&doc, &mut s);
            render_participants(&doc, &mut s);
            render_pins(&doc, &mut s);
        });
        dom::set(handle.as_ref(), "clearRoom", &f.into_js_value());
    }
    {
        let st = state;
        let f = Closure::<dyn FnMut()>::new(move || {
            let mut s = st.borrow_mut();
            if s.disposed {
                return;
            }
            s.disposed = true;
            s.people = None;
            s.participant_nodes.clear();
            s.pins = None;
            s.pin_nodes.clear();
            s.host.set_text_content(Some(""));
            s.actions = JsValue::UNDEFINED;
        });
        dom::set(handle.as_ref(), "dispose", &f.into_js_value());
    }

    handle.into()
}
