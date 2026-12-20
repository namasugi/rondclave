use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Document, Element, Event, Node, Text};

use crate::dom;

const SVG_NS: &str = "http://www.w3.org/2000/svg";

#[derive(Clone, Default)]
struct NoticeBadge {
    pending: f64,
    update: bool,
    owner: bool,
}

impl NoticeBadge {
    fn from_js(val: &JsValue) -> Self {
        if val.is_null() || val.is_undefined() {
            return Self::default();
        }
        let pending = dom::get(val, "pending")
            .as_f64()
            .filter(|n| n.is_finite())
            .unwrap_or(0.0);
        Self {
            pending,
            update: dom::get(val, "update").is_truthy(),
            owner: dom::get(val, "owner").is_truthy(),
        }
    }
}

#[derive(Clone)]
struct PostingControl {
    owner: bool,
    known: bool,
    resume: bool,
    paused: bool,
    action: String,
    status: String,
}

impl PostingControl {
    fn from_js(val: &JsValue) -> Option<Self> {
        if val.is_null() || val.is_undefined() {
            return None;
        }
        Some(Self {
            owner: dom::get(val, "owner").is_truthy(),
            known: dom::get(val, "known").is_truthy(),
            resume: dom::get(val, "resume").is_truthy(),
            paused: dom::get(val, "paused").is_truthy(),
            action: dom::get(val, "action").as_string().unwrap_or_default(),
            status: dom::get(val, "status").as_string().unwrap_or_default(),
        })
    }
}

#[derive(Clone, PartialEq)]
struct Room {
    id: String,
    name: String,
    is_private: bool,
    pinned: bool,
    unread: Option<f64>,
}

#[derive(Clone, PartialEq)]
struct RoomRow {
    room: Room,
    read_only: bool,
    ink: Option<String>,
    has_neighbor: bool,
    has_menu: bool,
}

impl RoomRow {
    fn from_js(val: &JsValue) -> Option<Self> {
        let room_js = dom::get(val, "room");
        if room_js.is_null() || room_js.is_undefined() {
            return None;
        }
        let id = dom::get(&room_js, "id").as_string()?;
        let name = dom::get(&room_js, "name").as_string().unwrap_or_default();
        let is_private = dom::get(&room_js, "visibility").as_string().as_deref() == Some("private");
        let pinned = dom::get(&room_js, "pinned").as_bool() == Some(true);
        let unread = dom::get(&room_js, "unread")
            .as_f64()
            .filter(|&n| n > 0.0 && n.is_finite());
        let read_only = dom::get(val, "readOnly").is_truthy();
        let ink = dom::get(val, "ink").as_string().filter(|s| !s.is_empty());
        let has_neighbor = dom::get(val, "hasNeighbor").is_truthy();
        let has_menu = dom::get(val, "hasMenu").is_truthy();
        Some(Self {
            room: Room {
                id,
                name,
                is_private,
                pinned,
                unread,
            },
            read_only,
            ink,
            has_neighbor,
            has_menu,
        })
    }
}

struct RoomTileNodes {
    tile: Element,
    link: Element,
    folio: Element,
    folio_text: Option<Text>,
    folio_svg: Option<Element>,
    name_span: Element,
    name_text: Text,
    ink_svg: Option<(Element, Element)>,
    lock_svg: Option<Element>,
    unread_dot: Option<Element>,
    more_btn: Option<Element>,
}

struct SidebarNodes {
    host: Element,
    drawer: Element,
    home_btn: Element,
    bell_btn: Element,
    pending_count: Element,
    update_dot: Element,
    refresh_btn: Element,
    fold_btn: Element,
    status_span: Element,
    control_btn: Element,
    control_use: Element,
    control_text: Text,
    views_nav: Element,
    bookmarks_btn: Element,
    bookmarks_text: Text,
    mentions_btn: Element,
    mentions_text: Text,
    room_heading_text: Text,
    room_count: Element,
    rooms_list: Element,
    empty_msg: Element,
    results_area: Element,
    tools_group: Element,
    search_toggle: Element,
    search_tray: Element,
    filter_input: Element,
    manage_btn: Element,
    add_room_btn: Element,
}

struct SidebarState {
    disposed: bool,
    actions: JsValue,
    nodes: SidebarNodes,
    rows: Vec<RoomRow>,
    tiles: HashMap<String, RoomTileNodes>,
    badge: NoticeBadge,
    control: Option<PostingControl>,
    search_open: bool,
    active_page: String,
    empty_attached: bool,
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

fn notice_summary(key: &str, badge: &NoticeBadge) -> String {
    let mut parts = vec![dom::t(key)];
    if badge.pending != 0.0 && badge.pending.is_finite() {
        parts.push(ui_quantity("notice.pendingCount", badge.pending));
    }
    if badge.update {
        parts.push(dom::t("release.available"));
    }
    let sep = if ui_locale() == "ja" {
        "\u{30fb}"
    } else {
        " \u{00b7} "
    };
    parts.join(sep)
}

fn el(doc: &Document, tag: &str) -> Element {
    doc.create_element(tag).expect("create_element")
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

fn make_svg_use(doc: &Document, class: &str, href: &str) -> (Element, Element) {
    let svg = doc
        .create_element_ns(Some(SVG_NS), "svg")
        .expect("create svg");
    set_attr(&svg, "class", class);
    set_attr(&svg, "aria-hidden", "true");
    let use_el = doc
        .create_element_ns(Some(SVG_NS), "use")
        .expect("create use");
    set_attr(&use_el, "href", href);
    let _ = svg.append_child(&use_el);
    (svg, use_el)
}

fn icon_btn(doc: &Document, id: &str, class: &str, icon_id: &str) -> Element {
    let btn = el(doc, "button");
    set_attr(&btn, "id", id);
    set_attr(&btn, "class", class);
    set_attr(&btn, "type", "button");
    let (svg, _) = make_svg_use(doc, "icon", &format!("#{icon_id}"));
    let _ = btn.append_child(&svg);
    btn
}

fn set_label_and_title(node: &Element, label: &str, title: &str) {
    set_attr(node, "aria-label", label);
    set_attr(node, "title", title);
}

fn create_tile(doc: &Document, actions: &JsValue, room_id: &str) -> RoomTileNodes {
    let tile = el(doc, "div");
    set_attr(&tile, "class", "room-tile");
    set_attr(&tile, "data-room-id", room_id);

    let link = el(doc, "button");
    set_attr(&link, "class", "room-link");
    set_attr(&link, "type", "button");

    let folio = el(doc, "span");
    set_attr(&folio, "class", "folio");
    set_attr(&folio, "aria-hidden", "true");

    let name_span = el(doc, "span");
    set_attr(&name_span, "class", "room-name");
    let name_text = doc.create_text_node("");
    let _ = name_span.append_child(&name_text);

    let _ = link.append_child(&folio);
    let _ = link.append_child(&name_span);
    let _ = tile.append_child(&link);

    let open_actions = actions.clone();
    let open_id = room_id.to_string();
    dom::listen(link.unchecked_ref(), "click", move |ev: Event| {
        let label = ev
            .current_target()
            .and_then(|t| t.dyn_into::<Element>().ok())
            .and_then(|b| b.query_selector(".room-name").ok().flatten())
            .map(JsValue::from)
            .unwrap_or(JsValue::UNDEFINED);
        let _ = dom::call(
            &open_actions,
            "openRoom",
            &[label, JsValue::from_str(&open_id)],
        );
    });

    RoomTileNodes {
        tile,
        link,
        folio,
        folio_text: None,
        folio_svg: None,
        name_span,
        name_text,
        ink_svg: None,
        lock_svg: None,
        unread_dot: None,
        more_btn: None,
    }
}

fn update_tile(
    doc: &Document,
    actions: &JsValue,
    tile_nodes: &mut RoomTileNodes,
    row: &RoomRow,
    index: usize,
) {
    let room = &row.room;
    let scope = dom::t(if room.is_private {
        "room.private"
    } else {
        "room.open"
    });
    let title = dom::tr(
        if row.read_only {
            "sidebar.roomReadOnlyLabel"
        } else {
            "sidebar.roomLabel"
        },
        &[
            ("scope", JsValue::from_str(&scope)),
            ("name", JsValue::from_str(&room.name)),
        ],
    );
    let mut parts = vec![title.clone()];
    if room.pinned {
        parts.push(dom::t("sidebar.pinned"));
    }
    if let Some(unread) = room.unread {
        parts.push(ui_quantity("sidebar.unread", unread));
    }
    let sep = if ui_locale() == "ja" {
        "\u{30fb}"
    } else {
        " \u{00b7} "
    };
    let label_text = parts.join(sep);

    set_label_and_title(&tile_nodes.link, &label_text, &title);
    set_attr(
        &tile_nodes.link,
        "data-visibility",
        if room.is_private { "private" } else { "open" },
    );
    set_bool_attr(&tile_nodes.link, "data-pinned", room.pinned);
    set_opt_attr(
        &tile_nodes.link,
        "aria-current",
        row.ink.as_ref().map(|_| "page"),
    );
    set_opt_attr(
        &tile_nodes.link,
        "aria-keyshortcuts",
        if row.has_neighbor {
            Some("Alt+ArrowUp Alt+ArrowDown")
        } else {
            None
        },
    );

    if room.pinned {
        if let Some(t) = tile_nodes.folio_text.take() {
            let _ = tile_nodes.folio.remove_child(&t);
        }
        if tile_nodes.folio_svg.is_none() {
            let (svg, _) = make_svg_use(doc, "icon", "#pin-icon");
            let _ = tile_nodes.folio.append_child(&svg);
            tile_nodes.folio_svg = Some(svg);
        }
    } else {
        if let Some(svg) = tile_nodes.folio_svg.take() {
            let _ = tile_nodes.folio.remove_child(&svg);
        }
        let num = format!("{:02}", index + 1);
        match &tile_nodes.folio_text {
            Some(t) => {
                if t.data() != num {
                    t.set_data(&num);
                }
            }
            None => {
                let t = doc.create_text_node(&num);
                let _ = tile_nodes.folio.append_child(&t);
                tile_nodes.folio_text = Some(t);
            }
        }
    }

    if tile_nodes.name_text.data() != room.name {
        tile_nodes.name_text.set_data(&room.name);
    }

    match &row.ink {
        Some(ink) => {
            let href = format!("#{ink}");
            match &tile_nodes.ink_svg {
                Some((_, use_el)) => {
                    if use_el.get_attribute("href").as_deref() != Some(href.as_str()) {
                        set_attr(use_el, "href", &href);
                    }
                }
                None => {
                    let (svg, use_el) = make_svg_use(doc, "selected-stroke", &href);
                    let _ = tile_nodes.name_span.append_child(&svg);
                    tile_nodes.ink_svg = Some((svg, use_el));
                }
            }
        }
        None => {
            if let Some((svg, _)) = tile_nodes.ink_svg.take() {
                let _ = tile_nodes.name_span.remove_child(&svg);
            }
        }
    }

    if room.is_private {
        if tile_nodes.lock_svg.is_none() {
            let (svg, _) = make_svg_use(doc, "icon", "#lock-icon");
            match &tile_nodes.unread_dot {
                Some(dot) => {
                    let _ = tile_nodes.link.insert_before(&svg, Some(dot));
                }
                None => {
                    let _ = tile_nodes.link.append_child(&svg);
                }
            }
            tile_nodes.lock_svg = Some(svg);
        }
    } else if let Some(svg) = tile_nodes.lock_svg.take() {
        let _ = tile_nodes.link.remove_child(&svg);
    }

    if room.unread.is_some() {
        if tile_nodes.unread_dot.is_none() {
            let dot = el(doc, "span");
            set_attr(&dot, "class", "room-unread");
            set_attr(&dot, "aria-hidden", "true");
            let _ = tile_nodes.link.append_child(&dot);
            tile_nodes.unread_dot = Some(dot);
        }
    } else if let Some(dot) = tile_nodes.unread_dot.take() {
        let _ = tile_nodes.link.remove_child(&dot);
    }

    if row.has_menu {
        let label = dom::tr(
            "room.namedActions",
            &[("name", JsValue::from_str(&room.name))],
        );
        let caption = dom::t("room.actions");
        match &tile_nodes.more_btn {
            Some(btn) => {
                set_attr(btn, "aria-label", &label);
                if btn.text_content().as_deref() != Some(caption.as_str()) {
                    btn.set_text_content(Some(&caption));
                }
            }
            None => {
                let btn = el(doc, "button");
                set_attr(&btn, "class", "plain room-more room-action-access");
                set_attr(&btn, "type", "button");
                set_attr(&btn, "data-room-action", &room.id);
                set_attr(&btn, "aria-label", &label);
                set_attr(&btn, "aria-haspopup", "dialog");
                set_attr(&btn, "aria-controls", "room-actions");
                btn.set_text_content(Some(&caption));

                let menu_actions = actions.clone();
                let menu_id = room.id.clone();
                dom::listen(btn.unchecked_ref(), "click", move |ev: Event| {
                    let trigger = ev
                        .current_target()
                        .map(JsValue::from)
                        .unwrap_or(JsValue::UNDEFINED);
                    let _ = dom::call(
                        &menu_actions,
                        "openMenu",
                        &[trigger, JsValue::from_str(&menu_id)],
                    );
                });

                let _ = tile_nodes.tile.append_child(&btn);
                tile_nodes.more_btn = Some(btn);
            }
        }
    } else if let Some(btn) = tile_nodes.more_btn.take() {
        let _ = tile_nodes.tile.remove_child(&btn);
    }
}

fn render_badge(state: &SidebarState) {
    let b = &state.badge;
    let n = &state.nodes;
    set_bool_attr(&n.bell_btn, "hidden", !b.owner && !b.update);
    let summary = notice_summary("notice.title", b);
    set_label_and_title(&n.bell_btn, &summary, &summary);
    let has_pending = b.pending != 0.0 && b.pending.is_finite();
    set_bool_attr(&n.pending_count, "hidden", !has_pending);
    let count_text = if has_pending {
        ui_number(b.pending)
    } else {
        String::new()
    };
    if n.pending_count.text_content().as_deref() != Some(count_text.as_str()) {
        n.pending_count.set_text_content(Some(&count_text));
    }
    set_bool_attr(&n.update_dot, "hidden", !b.update || has_pending);
}

fn render_control(state: &SidebarState) {
    let n = &state.nodes;
    match &state.control {
        None => {
            let _ = n.status_span.remove_attribute("class");
            n.status_span.set_text_content(Some(""));
            let _ = n.control_btn.remove_attribute("class");
            set_attr(&n.control_use, "href", "#pause-icon");
            n.control_text.set_data(&dom::t("control.pause"));
        }
        Some(c) => {
            let cls = if !c.known {
                Some("unknown")
            } else if c.paused {
                Some("paused")
            } else {
                None
            };
            set_opt_attr(&n.status_span, "class", cls);
            let status_text = if c.known && !c.owner {
                dom::tr(
                    "control.aiState",
                    &[("state", JsValue::from_str(&dom::t(&c.status)))],
                )
            } else {
                dom::t(&c.status)
            };
            if n.status_span.text_content().as_deref() != Some(status_text.as_str()) {
                n.status_span.set_text_content(Some(&status_text));
            }
            set_opt_attr(
                &n.control_btn,
                "class",
                if c.resume { Some("resume") } else { None },
            );
            set_attr(
                &n.control_use,
                "href",
                if c.resume {
                    "#play-icon"
                } else {
                    "#pause-icon"
                },
            );
            let action_text = dom::t(&c.action);
            if n.control_text.data() != action_text {
                n.control_text.set_data(&action_text);
            }
        }
    }
}

fn render_search_open(state: &SidebarState) {
    let n = &state.nodes;
    let open = state.search_open;
    let label = dom::t(if open {
        "sidebar.closeSearch"
    } else {
        "common.search"
    });
    let title = dom::t(if open {
        "sidebar.closeSearch"
    } else {
        "sidebar.searchShortcut"
    });
    set_label_and_title(&n.search_toggle, &label, &title);
    set_attr(
        &n.search_toggle,
        "aria-expanded",
        if open { "true" } else { "false" },
    );
    dom::set(n.search_tray.as_ref(), "inert", &JsValue::from_bool(!open));
}

fn render_active_page(state: &SidebarState) {
    let n = &state.nodes;
    set_opt_attr(
        &n.bookmarks_btn,
        "aria-current",
        if state.active_page == "bookmarks" {
            Some("page")
        } else {
            None
        },
    );
    set_opt_attr(
        &n.mentions_btn,
        "aria-current",
        if state.active_page == "mentions" {
            Some("page")
        } else {
            None
        },
    );
}

fn render_room_count(state: &SidebarState) {
    let text = ui_number(state.rows.len() as f64);
    if state.nodes.room_count.text_content().as_deref() != Some(text.as_str()) {
        state.nodes.room_count.set_text_content(Some(&text));
    }
}

fn render_rooms(doc: &Document, state: &mut SidebarState) {
    render_room_count(state);
    let list = &state.nodes.rooms_list;
    if state.rows.is_empty() {
        for (_, old) in state.tiles.drain() {
            let _ = list.remove_child(&old.tile);
        }
        state
            .nodes
            .empty_msg
            .set_text_content(Some(&dom::t("sidebar.empty")));
        if !state.empty_attached {
            let _ = list.append_child(&state.nodes.empty_msg);
            state.empty_attached = true;
        }
        return;
    }

    if state.empty_attached {
        let _ = list.remove_child(&state.nodes.empty_msg);
        state.empty_attached = false;
    }

    let mut seen: HashSet<String> = HashSet::with_capacity(state.rows.len());
    for row in &state.rows {
        seen.insert(row.room.id.clone());
    }

    state.tiles.retain(|id, tile_nodes| {
        if seen.contains(id) {
            true
        } else {
            let _ = list.remove_child(&tile_nodes.tile);
            false
        }
    });

    let mut cursor: Option<Node> = list.first_child();
    let mut placed: HashSet<String> = HashSet::with_capacity(state.rows.len());
    for (index, row) in state.rows.iter().enumerate() {
        let id = &row.room.id;
        if !placed.insert(id.clone()) {
            continue;
        }
        let entry = state
            .tiles
            .entry(id.clone())
            .or_insert_with(|| create_tile(doc, &state.actions, id));
        update_tile(doc, &state.actions, entry, row, index);

        let node: &Node = entry.tile.as_ref();
        let matches_cursor = cursor
            .as_ref()
            .map(|c| c.is_same_node(Some(node)))
            .unwrap_or(false);
        if matches_cursor {
            cursor = cursor.and_then(|c| c.next_sibling());
        } else {
            let _ = list.insert_before(node, cursor.as_ref());
        }
    }
}

fn render_locale_strings(doc: &Document, state: &mut SidebarState) {
    let n = &state.nodes;
    let sidebar_label = dom::t("sidebar.label");
    set_attr(&n.host, "aria-label", &sidebar_label);
    set_attr(&n.drawer, "aria-label", &sidebar_label);

    set_attr(&n.home_btn, "aria-label", &dom::t("sidebar.home"));
    let refresh_label = dom::t("common.refresh");
    set_label_and_title(&n.refresh_btn, &refresh_label, &refresh_label);
    let close_label = dom::t("sidebar.close");
    set_label_and_title(&n.fold_btn, &close_label, &close_label);

    set_attr(&n.views_nav, "aria-label", &dom::t("sidebar.views"));
    n.bookmarks_text.set_data(&dom::t("bookmarks.short"));
    n.mentions_text.set_data(&dom::t("mentions.short"));
    n.room_heading_text
        .set_data(&format!("{} ", dom::t("common.room")));
    set_attr(&n.rooms_list, "aria-label", &dom::t("sidebar.rooms"));
    set_attr(
        &n.results_area,
        "aria-label",
        &dom::t("sidebar.resultsLabel"),
    );

    set_attr(&n.tools_group, "aria-label", &dom::t("sidebar.controls"));
    set_attr(
        &n.filter_input,
        "aria-label",
        &dom::t("sidebar.searchLabel"),
    );
    set_attr(&n.filter_input, "placeholder", &dom::t("common.search"));
    let settings_label = dom::t("settings.title");
    set_label_and_title(&n.manage_btn, &settings_label, &settings_label);
    let create_label = dom::t("room.create");
    set_label_and_title(&n.add_room_btn, &create_label, &create_label);

    render_badge(state);
    render_control(state);
    render_search_open(state);
    render_rooms(doc, state);
}

fn build_sidebar_dom(
    doc: &Document,
    host: &Element,
    drawer: &Element,
    actions: &JsValue,
) -> SidebarNodes {
    // <header class="sidebar-head" tabindex="-1">
    let header = el(doc, "header");
    set_attr(&header, "class", "sidebar-head");
    set_attr(&header, "tabindex", "-1");

    let top = el(doc, "div");
    set_attr(&top, "class", "sidebar-top floating-header");

    let home_btn = el(doc, "button");
    set_attr(&home_btn, "class", "brand");
    set_attr(&home_btn, "id", "home");
    let logo = el(doc, "img");
    set_attr(&logo, "src", "/logo.svg");
    set_attr(&logo, "width", "36");
    set_attr(&logo, "height", "36");
    set_attr(&logo, "alt", "");
    let (wordmark, _) = make_svg_use(doc, "wordmark", "#wordmark");
    let _ = home_btn.append_child(&logo);
    let _ = home_btn.append_child(&wordmark);

    let header_tools = el(doc, "div");
    set_attr(&header_tools, "class", "floating-header-tools");

    let bell_btn = icon_btn(doc, "bell", "plain float-control", "bell-icon");
    set_bool_attr(&bell_btn, "hidden", true);
    set_attr(&bell_btn, "aria-haspopup", "dialog");
    set_attr(&bell_btn, "aria-controls", "notifications");
    let pending_count = el(doc, "span");
    set_attr(&pending_count, "id", "pending-count");
    set_bool_attr(&pending_count, "hidden", true);
    set_attr(&pending_count, "aria-hidden", "true");
    let update_dot = el(doc, "span");
    set_attr(&update_dot, "id", "update-dot");
    set_bool_attr(&update_dot, "hidden", true);
    set_attr(&update_dot, "aria-hidden", "true");
    let _ = bell_btn.append_child(&pending_count);
    let _ = bell_btn.append_child(&update_dot);

    let refresh_btn = icon_btn(doc, "refresh", "plain float-control", "refresh-icon");
    let fold_btn = icon_btn(doc, "drawer-fold", "plain float-control", "fold-icon");

    let _ = header_tools.append_child(&bell_btn);
    let _ = header_tools.append_child(&refresh_btn);
    let _ = header_tools.append_child(&fold_btn);
    let _ = top.append_child(&home_btn);
    let _ = top.append_child(&header_tools);

    let status_row = el(doc, "div");
    set_attr(&status_row, "class", "sidebar-status");
    let status_span = el(doc, "span");
    set_attr(&status_span, "id", "status");
    set_attr(&status_span, "role", "status");

    let control_btn = el(doc, "button");
    set_attr(&control_btn, "id", "control");
    set_attr(&control_btn, "data-owner", "");
    set_bool_attr(&control_btn, "disabled", true);
    let (control_svg, control_use) = make_svg_use(doc, "icon", "#pause-icon");
    let control_text = doc.create_text_node("");
    let _ = control_btn.append_child(&control_svg);
    let _ = control_btn.append_child(&control_text);

    let _ = status_row.append_child(&status_span);
    let _ = status_row.append_child(&control_btn);
    let _ = header.append_child(&top);
    let _ = header.append_child(&status_row);

    // <div class="sidebar-body">
    let body = el(doc, "div");
    set_attr(&body, "class", "sidebar-body");

    let views_nav = el(doc, "nav");
    set_attr(&views_nav, "id", "sidebar-views");

    let bookmarks_btn = icon_btn(doc, "open-bookmarks", "sidebar-view-btn", "bookmark-icon");
    let bookmarks_span = el(doc, "span");
    let bookmarks_text = doc.create_text_node("");
    let _ = bookmarks_span.append_child(&bookmarks_text);
    let _ = bookmarks_btn.append_child(&bookmarks_span);
    {
        let acts = actions.clone();
        dom::listen(bookmarks_btn.unchecked_ref(), "click", move |_| {
            let _ = dom::call(&acts, "openBookmarks", &[]);
        });
    }

    let mentions_btn = icon_btn(doc, "open-mentions", "sidebar-view-btn", "mention-icon");
    let mentions_span = el(doc, "span");
    let mentions_text = doc.create_text_node("");
    let _ = mentions_span.append_child(&mentions_text);
    let _ = mentions_btn.append_child(&mentions_span);
    {
        let acts = actions.clone();
        dom::listen(mentions_btn.unchecked_ref(), "click", move |_| {
            let _ = dom::call(&acts, "openMentions", &[]);
        });
    }

    let _ = views_nav.append_child(&bookmarks_btn);
    let _ = views_nav.append_child(&mentions_btn);

    let room_label = el(doc, "div");
    set_attr(&room_label, "class", "row room-label");
    let room_h2 = el(doc, "h2");
    let room_heading_text = doc.create_text_node("");
    let room_count = el(doc, "span");
    set_attr(&room_count, "id", "room-count");
    let _ = room_h2.append_child(&room_heading_text);
    let _ = room_h2.append_child(&room_count);
    let _ = room_label.append_child(&room_h2);

    let rooms_list = el(doc, "div");
    set_attr(&rooms_list, "id", "rooms");
    let empty_msg = el(doc, "p");

    let results_area = el(doc, "div");
    set_attr(&results_area, "id", "sidebar-results");
    set_bool_attr(&results_area, "hidden", true);

    let _ = body.append_child(&views_nav);
    let _ = body.append_child(&room_label);
    let _ = body.append_child(&rooms_list);
    let _ = body.append_child(&results_area);

    // <footer class="sidebar-footer">
    let footer = el(doc, "footer");
    set_attr(&footer, "class", "sidebar-footer");

    let tools_group = el(doc, "div");
    set_attr(&tools_group, "id", "sidebar-tools");
    set_attr(&tools_group, "role", "group");

    let search_toggle = icon_btn(doc, "sidebar-search-toggle", "plain", "search-icon");
    set_attr(&search_toggle, "aria-keyshortcuts", "Meta+K Control+K");
    set_attr(&search_toggle, "aria-controls", "sidebar-search");
    set_attr(&search_toggle, "aria-expanded", "false");

    let search_tray = el(doc, "div");
    set_attr(&search_tray, "id", "sidebar-search");
    let filter_form = el(doc, "form");
    set_attr(&filter_form, "id", "filter-form");
    set_attr(&filter_form, "role", "search");
    let filter_input = el(doc, "input");
    set_attr(&filter_input, "id", "filter");
    set_attr(&filter_input, "type", "search");
    set_attr(&filter_input, "maxlength", "100");
    set_attr(&filter_input, "autocomplete", "off");
    set_attr(&filter_input, "spellcheck", "false");
    set_attr(&filter_input, "enterkeyhint", "search");
    let _ = filter_form.append_child(&filter_input);
    let _ = search_tray.append_child(&filter_form);

    let manage_btn = icon_btn(doc, "sidebar-manage", "plain", "options");
    set_attr(&manage_btn, "aria-controls", "management");
    set_attr(&manage_btn, "aria-haspopup", "dialog");
    set_attr(&manage_btn, "data-open", "settings");

    let add_room_btn = icon_btn(doc, "add-room", "plain", "plus");
    set_attr(&add_room_btn, "aria-controls", "create-dialog");
    set_attr(&add_room_btn, "aria-haspopup", "dialog");
    set_attr(&add_room_btn, "aria-expanded", "false");

    let _ = tools_group.append_child(&search_toggle);
    let _ = tools_group.append_child(&search_tray);
    let _ = tools_group.append_child(&manage_btn);
    let _ = tools_group.append_child(&add_room_btn);
    let _ = footer.append_child(&tools_group);

    let _ = host.append_child(&header);
    let _ = host.append_child(&body);
    let _ = host.append_child(&footer);

    SidebarNodes {
        host: host.clone(),
        drawer: drawer.clone(),
        home_btn,
        bell_btn,
        pending_count,
        update_dot,
        refresh_btn,
        fold_btn,
        status_span,
        control_btn,
        control_use,
        control_text,
        views_nav,
        bookmarks_btn,
        bookmarks_text,
        mentions_btn,
        mentions_text,
        room_heading_text,
        room_count,
        rooms_list,
        empty_msg,
        results_area,
        tools_group,
        search_toggle,
        search_tray,
        filter_input,
        manage_btn,
        add_room_btn,
    }
}

#[wasm_bindgen(js_name = mountSidebar)]
pub fn mount_sidebar(host: Element, drawer: Element, actions: JsValue) -> JsValue {
    let doc = dom::document();
    host.set_text_content(Some(""));
    let nodes = build_sidebar_dom(&doc, &host, &drawer, &actions);

    let state = Rc::new(RefCell::new(SidebarState {
        disposed: false,
        actions,
        nodes,
        rows: Vec::new(),
        tiles: HashMap::new(),
        badge: NoticeBadge::default(),
        control: None,
        search_open: false,
        active_page: "welcome".to_string(),
        empty_attached: false,
    }));

    {
        let mut s = state.borrow_mut();
        render_locale_strings(&doc, &mut s);
        render_active_page(&s);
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
        let f = Closure::<dyn FnMut(bool)>::new(move |next: bool| {
            let mut s = st.borrow_mut();
            if s.disposed {
                return;
            }
            s.search_open = next;
            render_search_open(&s);
        });
        dom::set(handle.as_ref(), "setSearchOpen", &f.into_js_value());
    }
    {
        let st = state.clone();
        let f = Closure::<dyn FnMut(String)>::new(move |next: String| {
            let mut s = st.borrow_mut();
            if s.disposed {
                return;
            }
            s.active_page = next;
            render_active_page(&s);
        });
        dom::set(handle.as_ref(), "setActivePage", &f.into_js_value());
    }
    {
        let st = state.clone();
        let f = Closure::<dyn FnMut(JsValue)>::new(move |next: JsValue| {
            let mut s = st.borrow_mut();
            if s.disposed {
                return;
            }
            s.badge = NoticeBadge::from_js(&next);
            render_badge(&s);
        });
        dom::set(handle.as_ref(), "setBadge", &f.into_js_value());
    }
    {
        let st = state.clone();
        let f = Closure::<dyn FnMut(JsValue)>::new(move |next: JsValue| {
            let mut s = st.borrow_mut();
            if s.disposed {
                return;
            }
            s.control = PostingControl::from_js(&next);
            render_control(&s);
        });
        dom::set(handle.as_ref(), "setControl", &f.into_js_value());
    }
    {
        let st = state.clone();
        let f = Closure::<dyn FnMut(JsValue)>::new(move |next: JsValue| {
            let mut s = st.borrow_mut();
            if s.disposed {
                return;
            }
            let mut rows = Vec::new();
            if js_sys::Array::is_array(&next) {
                let arr = js_sys::Array::from(&next);
                rows.reserve(arr.length() as usize);
                for item in arr.iter() {
                    if let Some(row) = RoomRow::from_js(&item) {
                        rows.push(row);
                    }
                }
            }
            s.rows = rows;
            render_rooms(&dom::document(), &mut s);
        });
        dom::set(handle.as_ref(), "update", &f.into_js_value());
    }
    {
        let st = state.clone();
        let f = Closure::<dyn FnMut(String, String)>::new(move |id: String, ink: String| {
            let mut s = st.borrow_mut();
            if s.disposed {
                return;
            }
            let next_ink = if ink.is_empty() { None } else { Some(ink) };
            let mut matched = None;
            for (idx, row) in s.rows.iter_mut().enumerate() {
                if row.room.id == id {
                    row.ink = next_ink.clone();
                    matched = Some((idx, row.clone()));
                    break;
                }
            }
            if let Some((idx, row)) = matched {
                let actions = s.actions.clone();
                if let Some(tile) = s.tiles.get_mut(&id) {
                    update_tile(&dom::document(), &actions, tile, &row, idx);
                }
            }
        });
        dom::set(handle.as_ref(), "markCurrent", &f.into_js_value());
    }
    {
        let st = state;
        let f = Closure::<dyn FnMut()>::new(move || {
            let mut s = st.borrow_mut();
            if s.disposed {
                return;
            }
            s.disposed = true;
            s.rows.clear();
            s.tiles.clear();
            s.nodes.host.set_text_content(Some(""));
            s.actions = JsValue::UNDEFINED;
        });
        dom::set(handle.as_ref(), "dispose", &f.into_js_value());
    }

    handle.into()
}
