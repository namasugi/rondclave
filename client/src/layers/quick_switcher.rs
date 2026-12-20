use super::{
    append, bool_prop, call_void, elem, glyph, num_prop, remove_attr, scroll_into_view_nearest,
    set_attr, set_glyph_href, str_prop, LayersState,
};
use crate::dom::{call, get, listen, set, t, tr};
use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::rc::Weak;
use wasm_bindgen::prelude::*;
use web_sys::{Element, Event, Node};

#[derive(Clone)]
struct QuickRoom {
    id: String,
    name: String,
    is_private: bool,
    pinned: bool,
    unread: f64,
    raw: JsValue,
}

#[derive(Clone)]
enum QuickItemKind {
    Room(QuickRoom),
    Bookmarks,
    Mentions,
    Search(String),
}

#[derive(Clone)]
struct QuickItem {
    id: String,
    kind: QuickItemKind,
}

impl QuickItem {
    fn to_js(&self) -> JsValue {
        let obj = js_sys::Object::new();
        let _ = js_sys::Reflect::set(&obj, &JsValue::from_str("id"), &JsValue::from_str(&self.id));
        match &self.kind {
            QuickItemKind::Room(room) => {
                let _ = js_sys::Reflect::set(
                    &obj,
                    &JsValue::from_str("kind"),
                    &JsValue::from_str("room"),
                );
                let _ = js_sys::Reflect::set(&obj, &JsValue::from_str("room"), &room.raw);
            }
            QuickItemKind::Bookmarks => {
                let _ = js_sys::Reflect::set(
                    &obj,
                    &JsValue::from_str("kind"),
                    &JsValue::from_str("view"),
                );
                let _ = js_sys::Reflect::set(
                    &obj,
                    &JsValue::from_str("view"),
                    &JsValue::from_str("bookmarks"),
                );
            }
            QuickItemKind::Mentions => {
                let _ = js_sys::Reflect::set(
                    &obj,
                    &JsValue::from_str("kind"),
                    &JsValue::from_str("view"),
                );
                let _ = js_sys::Reflect::set(
                    &obj,
                    &JsValue::from_str("view"),
                    &JsValue::from_str("mentions"),
                );
            }
            QuickItemKind::Search(query) => {
                let _ = js_sys::Reflect::set(
                    &obj,
                    &JsValue::from_str("kind"),
                    &JsValue::from_str("search"),
                );
                let _ = js_sys::Reflect::set(
                    &obj,
                    &JsValue::from_str("query"),
                    &JsValue::from_str(query),
                );
            }
        }
        obj.into()
    }
}

struct OptionNodes {
    btn: Element,
    icon: Element,
    name: Element,
    lock: Option<Element>,
    unread: Option<Element>,
}

impl OptionNodes {
    fn create(id: &str, state_weak: Weak<RefCell<LayersState>>) -> Self {
        let btn = elem("button");
        set_attr(&btn, "type", "button");
        set_attr(&btn, "role", "option");
        set_attr(&btn, "id", &format!("qs-opt-{id}"));
        set_attr(&btn, "class", "quick-switcher-option");
        set_attr(&btn, "aria-selected", "false");

        let icon = glyph("number-icon", "icon");
        let name = elem("span");
        set_attr(&name, "class", "quick-switcher-name");
        append(&btn, &icon);
        append(&btn, &name);

        let move_id = id.to_string();
        let move_weak = state_weak.clone();
        listen(btn.as_ref(), "mousemove", move |_event: Event| {
            if let Some(state_rc) = move_weak.upgrade() {
                let mut state = state_rc.borrow_mut();
                if state.disposed {
                    return;
                }
                if let Some(view) = state.quick_switcher.as_mut() {
                    view.hover_id(&move_id);
                }
            }
        });

        let click_id = id.to_string();
        listen(btn.as_ref(), "click", move |_event: Event| {
            let (select_cb, item_js) = {
                let Some(state_rc) = state_weak.upgrade() else {
                    return;
                };
                let state = state_rc.borrow();
                if state.disposed {
                    return;
                }
                let Some(view) = state.quick_switcher.as_ref() else {
                    return;
                };
                let Some(item) = view.all_items.iter().find(|it| it.id == click_id) else {
                    return;
                };
                (view.select_cb.clone(), item.to_js())
            };
            call_void(select_cb.as_ref(), &[item_js]);
        });

        Self {
            btn,
            icon,
            name,
            lock: None,
            unread: None,
        }
    }

    fn update(&mut self, item: &QuickItem, selected: bool) {
        set_attr(
            &self.btn,
            "aria-selected",
            if selected { "true" } else { "false" },
        );
        match &item.kind {
            QuickItemKind::Room(room) => {
                let icon_name = if room.pinned {
                    "pin-icon"
                } else if room.is_private {
                    "lock-icon"
                } else {
                    "number-icon"
                };
                set_glyph_href(&self.icon, icon_name);
                self.name.set_text_content(Some(&room.name));

                let need_lock = room.is_private && room.pinned;
                if need_lock {
                    let lock_el = self
                        .lock
                        .get_or_insert_with(|| glyph("lock-icon", "icon quick-switcher-lock"));
                    if lock_el.parent_node().is_none() {
                        let before = self.unread.as_ref().map(|u| u.as_ref());
                        let _ = self.btn.insert_before(lock_el.as_ref(), before);
                    }
                } else if let Some(lock_el) = self.lock.as_ref() {
                    if let Some(parent) = lock_el.parent_node() {
                        let _ = parent.remove_child(lock_el);
                    }
                }

                let need_unread = room.unread > 0.0;
                if need_unread {
                    let unread_el = self.unread.get_or_insert_with(|| {
                        let span = elem("span");
                        set_attr(&span, "class", "room-unread");
                        set_attr(&span, "aria-hidden", "true");
                        span
                    });
                    if unread_el.parent_node().is_none() {
                        append(&self.btn, unread_el);
                    }
                } else if let Some(unread_el) = self.unread.as_ref() {
                    if let Some(parent) = unread_el.parent_node() {
                        let _ = parent.remove_child(unread_el);
                    }
                }
            }
            QuickItemKind::Bookmarks => {
                set_glyph_href(&self.icon, "bookmark-icon");
                self.name.set_text_content(Some(&t("bookmarks.title")));
                self.remove_room_badges();
            }
            QuickItemKind::Mentions => {
                set_glyph_href(&self.icon, "mention-icon");
                self.name.set_text_content(Some(&t("mentions.title")));
                self.remove_room_badges();
            }
            QuickItemKind::Search(query) => {
                set_glyph_href(&self.icon, "search-icon");
                let text = tr("switcher.searchFor", &[("query", JsValue::from_str(query))]);
                self.name.set_text_content(Some(&text));
                self.remove_room_badges();
            }
        }
    }

    fn remove_room_badges(&self) {
        if let Some(lock_el) = self.lock.as_ref() {
            if let Some(parent) = lock_el.parent_node() {
                let _ = parent.remove_child(lock_el);
            }
        }
        if let Some(unread_el) = self.unread.as_ref() {
            if let Some(parent) = unread_el.parent_node() {
                let _ = parent.remove_child(unread_el);
            }
        }
    }
}

pub(crate) struct QuickSwitcherView {
    state_weak: Weak<RefCell<LayersState>>,
    select_cb: Option<js_sys::Function>,
    close_cb: Option<js_sys::Function>,
    rooms: Vec<QuickRoom>,
    query: String,
    active_index: usize,
    all_items: Vec<QuickItem>,
    last_active_id: Option<String>,
    options: HashMap<String, OptionNodes>,
    title: Element,
    input: Element,
    close_btn: Element,
    list_el: Element,
    empty_el: Element,
    rooms_group: Element,
    rooms_group_label: Element,
    views_group: Element,
    views_group_label: Element,
    foot: Element,
}

impl QuickSwitcherView {
    pub(crate) fn mount(
        host: &Element,
        select_cb: Option<js_sys::Function>,
        close_cb: Option<js_sys::Function>,
        state_weak: Weak<RefCell<LayersState>>,
    ) -> Self {
        let shade = elem("div");
        set_attr(&shade, "class", "layer-shade");
        set_attr(&shade, "aria-hidden", "true");
        if let Some(close) = close_cb.clone() {
            listen(shade.as_ref(), "click", move |_event: Event| {
                call_void(Some(&close), &[]);
            });
        }

        let card = elem("div");
        set_attr(&card, "id", "quick-switcher-card");
        set_attr(&card, "class", "layer-card");

        let head = elem("div");
        set_attr(&head, "class", "quick-switcher-head");

        let title = elem("h2");
        set_attr(&title, "id", "quick-switcher-title");
        set_attr(&title, "class", "sr-only");
        title.set_text_content(Some(&t("switcher.title")));

        let search_icon = glyph("search-icon", "icon");

        let input = elem("input");
        set_attr(&input, "id", "quick-switcher-input");
        set_attr(&input, "type", "search");
        set_attr(&input, "role", "combobox");
        set_attr(&input, "aria-autocomplete", "list");
        set_attr(&input, "aria-expanded", "true");
        set_attr(&input, "aria-controls", "quick-switcher-list");
        set_attr(&input, "placeholder", &t("switcher.placeholder"));
        set_attr(&input, "autocomplete", "off");
        set_attr(&input, "spellcheck", "false");

        let input_weak = state_weak.clone();
        listen(input.as_ref(), "input", move |event: Event| {
            let value = event
                .current_target()
                .and_then(|target| get(target.as_ref(), "value").as_string())
                .unwrap_or_default();
            if let Some(state_rc) = input_weak.upgrade() {
                let mut state = state_rc.borrow_mut();
                if state.disposed {
                    return;
                }
                if let Some(view) = state.quick_switcher.as_mut() {
                    view.query = value;
                    view.active_index = 0;
                    view.render_list();
                }
            }
        });

        let key_weak = state_weak.clone();
        listen(input.as_ref(), "keydown", move |event: Event| {
            let ev = event.as_ref();
            if bool_prop(ev, "isComposing") == Some(true) || num_prop(ev, "keyCode") == Some(229.0)
            {
                return;
            }
            let Some(key) = str_prop(ev, "key") else {
                return;
            };
            let action: Option<(Option<js_sys::Function>, Option<JsValue>)> = {
                let Some(state_rc) = key_weak.upgrade() else {
                    return;
                };
                let mut state = state_rc.borrow_mut();
                if state.disposed {
                    return;
                }
                let Some(view) = state.quick_switcher.as_mut() else {
                    return;
                };
                let len = view.all_items.len();
                match key.as_str() {
                    "ArrowDown" => {
                        if len == 0 {
                            return;
                        }
                        event.prevent_default();
                        let cur = view.clamped_index().unwrap_or(0);
                        view.set_active_index((cur + 1) % len);
                        None
                    }
                    "ArrowUp" => {
                        if len == 0 {
                            return;
                        }
                        event.prevent_default();
                        let cur = view.clamped_index().unwrap_or(0);
                        view.set_active_index((cur + len - 1) % len);
                        None
                    }
                    "Enter" => view.active_item().map(|item| {
                        event.prevent_default();
                        (view.select_cb.clone(), Some(item.to_js()))
                    }),
                    "Escape" => {
                        event.prevent_default();
                        Some((view.close_cb.clone(), None))
                    }
                    _ => None,
                }
            };
            if let Some((cb, arg)) = action {
                match arg {
                    Some(item) => call_void(cb.as_ref(), &[item]),
                    None => call_void(cb.as_ref(), &[]),
                }
            }
        });

        let close_btn = elem("button");
        set_attr(&close_btn, "id", "quick-switcher-close");
        set_attr(&close_btn, "class", "plain");
        set_attr(&close_btn, "type", "button");
        set_attr(&close_btn, "aria-label", &t("common.close"));
        append(&close_btn, &glyph("close-icon", "icon"));
        if let Some(close) = close_cb.clone() {
            listen(close_btn.as_ref(), "click", move |_event: Event| {
                call_void(Some(&close), &[]);
            });
        }

        append(&head, &title);
        append(&head, &search_icon);
        append(&head, &input);
        append(&head, &close_btn);

        let list_el = elem("div");
        set_attr(&list_el, "id", "quick-switcher-list");
        set_attr(&list_el, "role", "listbox");
        set_attr(&list_el, "aria-label", &t("switcher.results"));

        let empty_el = elem("p");
        set_attr(&empty_el, "class", "quick-switcher-empty");
        empty_el.set_text_content(Some(&t("switcher.empty")));

        let rooms_group = elem("div");
        set_attr(&rooms_group, "class", "quick-switcher-group");
        set_attr(&rooms_group, "role", "group");
        set_attr(&rooms_group, "aria-label", &t("switcher.roomsGroup"));
        let rooms_group_label = elem("div");
        set_attr(&rooms_group_label, "class", "quick-switcher-group-label");
        set_attr(&rooms_group_label, "role", "presentation");
        rooms_group_label.set_text_content(Some(&t("switcher.roomsGroup")));
        append(&rooms_group, &rooms_group_label);

        let views_group = elem("div");
        set_attr(&views_group, "class", "quick-switcher-group");
        set_attr(&views_group, "role", "group");
        set_attr(&views_group, "aria-label", &t("switcher.viewsGroup"));
        let views_group_label = elem("div");
        set_attr(&views_group_label, "class", "quick-switcher-group-label");
        set_attr(&views_group_label, "role", "presentation");
        views_group_label.set_text_content(Some(&t("switcher.viewsGroup")));
        append(&views_group, &views_group_label);

        let foot = elem("div");
        set_attr(&foot, "class", "quick-switcher-foot");
        set_attr(&foot, "aria-hidden", "true");
        foot.set_text_content(Some(&t("switcher.hint")));

        append(&card, &head);
        append(&card, &list_el);
        append(&card, &foot);

        append(host, &shade);
        append(host, &card);

        let mut view = Self {
            state_weak,
            select_cb,
            close_cb,
            rooms: Vec::new(),
            query: String::new(),
            active_index: 0,
            all_items: Vec::new(),
            last_active_id: None,
            options: HashMap::new(),
            title,
            input,
            close_btn,
            list_el,
            empty_el,
            rooms_group,
            rooms_group_label,
            views_group,
            views_group_label,
            foot,
        };
        view.render_list();
        view
    }

    pub(crate) fn set_rooms(&mut self, rooms: &JsValue) {
        self.rooms = parse_rooms(rooms);
        self.render_list();
    }

    pub(crate) fn reset(&mut self, rooms: &JsValue) {
        self.rooms = parse_rooms(rooms);
        self.query.clear();
        self.active_index = 0;
        set(self.input.as_ref(), "value", &JsValue::from_str(""));
        self.render_list();
    }

    pub(crate) fn apply_locale(&mut self) {
        self.title.set_text_content(Some(&t("switcher.title")));
        set_attr(&self.input, "placeholder", &t("switcher.placeholder"));
        set_attr(&self.close_btn, "aria-label", &t("common.close"));
        set_attr(&self.list_el, "aria-label", &t("switcher.results"));
        self.empty_el.set_text_content(Some(&t("switcher.empty")));
        let rooms_label = t("switcher.roomsGroup");
        set_attr(&self.rooms_group, "aria-label", &rooms_label);
        self.rooms_group_label.set_text_content(Some(&rooms_label));
        let views_label = t("switcher.viewsGroup");
        set_attr(&self.views_group, "aria-label", &views_label);
        self.views_group_label.set_text_content(Some(&views_label));
        self.foot.set_text_content(Some(&t("switcher.hint")));
        self.render_list();
    }

    fn clamped_index(&self) -> Option<usize> {
        let len = self.all_items.len();
        if len == 0 {
            None
        } else {
            Some(self.active_index.min(len - 1))
        }
    }

    fn active_item(&self) -> Option<&QuickItem> {
        let idx = self.clamped_index()?;
        self.all_items.get(idx)
    }

    fn hover_id(&mut self, id: &str) {
        if let Some(idx) = self.all_items.iter().position(|it| it.id == id) {
            if self.clamped_index() != Some(idx) {
                self.set_active_index(idx);
            }
        }
    }

    fn set_active_index(&mut self, idx: usize) {
        let prev_id = self.active_item().map(|it| it.id.clone());
        self.active_index = idx;
        let next_id = self.active_item().map(|it| it.id.clone());
        if let Some(prev) = prev_id.as_deref() {
            if let Some(nodes) = self.options.get(prev) {
                set_attr(&nodes.btn, "aria-selected", "false");
            }
        }
        if let Some(next) = next_id.as_deref() {
            if let Some(nodes) = self.options.get(next) {
                set_attr(&nodes.btn, "aria-selected", "true");
            }
        }
        self.sync_active_descendant(next_id.as_deref());
    }

    fn sync_active_descendant(&mut self, active_item_id: Option<&str>) {
        let next_dom_id = active_item_id.map(|id| format!("qs-opt-{id}"));
        if let Some(ref dom_id) = next_dom_id {
            set_attr(&self.input, "aria-activedescendant", dom_id);
        } else {
            remove_attr(&self.input, "aria-activedescendant");
        }
        if next_dom_id != self.last_active_id {
            self.last_active_id = next_dom_id;
            if let Some(id) = active_item_id {
                if let Some(nodes) = self.options.get(id) {
                    scroll_into_view_nearest(&nodes.btn);
                }
            }
        }
    }

    fn render_list(&mut self) {
        let q = self.query.trim();

        let mut ranked: Vec<(&QuickRoom, f64)> = self
            .rooms
            .iter()
            .filter_map(|room| {
                let base = fuzzy_score(&room.name, q);
                if base == 0.0 {
                    return None;
                }
                let boost = (if room.pinned { 20.0 } else { 0.0 })
                    + (if room.unread > 0.0 { 10.0 } else { 0.0 });
                Some((room, base + boost))
            })
            .collect();

        if !q.is_empty() {
            ranked.sort_by(|a, b| match b.1.partial_cmp(&a.1) {
                Some(Ordering::Equal) | None => locale_compare(&a.0.name, &b.0.name),
                Some(ord) => ord,
            });
        }

        let room_items: Vec<QuickItem> = ranked
            .into_iter()
            .take(40)
            .map(|(room, _)| QuickItem {
                id: format!("room-{}", room.id),
                kind: QuickItemKind::Room(room.clone()),
            })
            .collect();

        let mut view_items: Vec<QuickItem> = Vec::new();
        if q.is_empty()
            || fuzzy_score(&t("bookmarks.title"), q) != 0.0
            || fuzzy_score("saved bookmarks", q) != 0.0
        {
            view_items.push(QuickItem {
                id: "view-bookmarks".to_string(),
                kind: QuickItemKind::Bookmarks,
            });
        }
        if q.is_empty()
            || fuzzy_score(&t("mentions.title"), q) != 0.0
            || fuzzy_score("mentions", q) != 0.0
        {
            view_items.push(QuickItem {
                id: "view-mentions".to_string(),
                kind: QuickItemKind::Mentions,
            });
        }
        if !q.is_empty() {
            view_items.push(QuickItem {
                id: "search-all".to_string(),
                kind: QuickItemKind::Search(q.to_string()),
            });
        }

        let has_rooms = !room_items.is_empty();
        let has_views = !view_items.is_empty();

        let mut all_items = Vec::with_capacity(room_items.len() + view_items.len());
        all_items.extend(room_items.iter().cloned());
        all_items.extend(view_items.iter().cloned());

        let active_item_id = if all_items.is_empty() {
            None
        } else {
            let idx = self.active_index.min(all_items.len() - 1);
            Some(all_items[idx].id.clone())
        };

        let mut keep_ids: HashSet<String> = HashSet::with_capacity(all_items.len());
        for item in &all_items {
            keep_ids.insert(item.id.clone());
        }

        // Remove stale option nodes.
        let removed: Vec<String> = self
            .options
            .keys()
            .filter(|id| !keep_ids.contains(*id))
            .cloned()
            .collect();
        for id in removed {
            if let Some(nodes) = self.options.remove(&id) {
                if let Some(parent) = nodes.btn.parent_node() {
                    let _ = parent.remove_child(&nodes.btn);
                }
            }
        }

        // Reconcile rooms group children (keeping label first).
        reconcile_group(
            &self.rooms_group,
            &self.rooms_group_label,
            &room_items,
            active_item_id.as_deref(),
            &mut self.options,
            &self.state_weak,
        );

        // Reconcile views group children (keeping label first).
        reconcile_group(
            &self.views_group,
            &self.views_group_label,
            &view_items,
            active_item_id.as_deref(),
            &mut self.options,
            &self.state_weak,
        );

        // Toggle top-level sections inside #quick-switcher-list in exact order.
        let mut cursor: Option<Node> = self.list_el.first_child();
        let sections: [(&Element, bool); 3] = [
            (&self.empty_el, !has_rooms && !has_views),
            (&self.rooms_group, has_rooms),
            (&self.views_group, has_views),
        ];
        for (el, visible) in sections {
            if visible {
                let node: Node = el.clone().into();
                if cursor.as_ref().is_some_and(|c| c.is_same_node(Some(&node))) {
                    cursor = node.next_sibling();
                } else {
                    let _ = self.list_el.insert_before(&node, cursor.as_ref());
                }
            } else if el.parent_node().is_some() {
                if cursor
                    .as_ref()
                    .is_some_and(|c| c.is_same_node(Some(el.as_ref())))
                {
                    cursor = el.next_sibling();
                }
                let _ = self.list_el.remove_child(el);
            }
        }

        self.all_items = all_items;
        self.sync_active_descendant(active_item_id.as_deref());
    }
}

fn reconcile_group(
    group: &Element,
    label: &Element,
    items: &[QuickItem],
    active_id: Option<&str>,
    options: &mut HashMap<String, OptionNodes>,
    state_weak: &Weak<RefCell<LayersState>>,
) {
    let mut cursor = label.next_sibling();
    for item in items {
        let selected = active_id == Some(item.id.as_str());
        let nodes = options
            .entry(item.id.clone())
            .or_insert_with(|| OptionNodes::create(&item.id, state_weak.clone()));
        nodes.update(item, selected);
        let node: Node = nodes.btn.clone().into();
        if cursor.as_ref().is_some_and(|c| c.is_same_node(Some(&node))) {
            cursor = node.next_sibling();
        } else {
            let _ = group.insert_before(&node, cursor.as_ref());
        }
    }
}

fn parse_rooms(rooms: &JsValue) -> Vec<QuickRoom> {
    if rooms.is_undefined() || rooms.is_null() {
        return Vec::new();
    }
    let arr = js_sys::Array::from(rooms);
    let len = arr.length();
    let mut out = Vec::with_capacity(len as usize);
    for i in 0..len {
        let raw = arr.get(i);
        let Some(id) = str_prop(&raw, "id") else {
            continue;
        };
        let name = str_prop(&raw, "name").unwrap_or_default();
        let is_private = str_prop(&raw, "visibility").as_deref() == Some("private");
        let pinned = bool_prop(&raw, "pinned").unwrap_or(false);
        let unread = num_prop(&raw, "unread").unwrap_or(0.0);
        out.push(QuickRoom {
            id,
            name,
            is_private,
            pinned,
            unread,
            raw,
        });
    }
    out
}

fn fuzzy_score(name: &str, query: &str) -> f64 {
    if query.is_empty() {
        return 1.0;
    }
    let hay = name.to_lowercase();
    let needle = query.to_lowercase();
    let hay_len = hay.chars().count() as f64;
    if let Some(byte_idx) = hay.find(&needle) {
        let char_idx = hay[..byte_idx].chars().count();
        return if char_idx == 0 {
            1000.0 - hay_len
        } else {
            500.0 - (char_idx as f64) * 4.0 - hay_len
        };
    }
    let needle_chars: Vec<char> = needle.chars().collect();
    let mut qi = 0usize;
    let mut score = 0.0_f64;
    let mut prev: isize = -2;
    for (i, ch) in hay.chars().enumerate() {
        if qi >= needle_chars.len() {
            break;
        }
        if ch == needle_chars[qi] {
            let idx = i as isize;
            score += (if idx == prev + 1 { 15.0 } else { 5.0 }) - (i as f64) * 0.1;
            prev = idx;
            qi += 1;
        }
    }
    if qi == needle_chars.len() {
        score.max(1.0)
    } else {
        0.0
    }
}

fn locale_compare(a: &str, b: &str) -> Ordering {
    let cmp = call(
        &JsValue::from_str(a),
        "localeCompare",
        &[JsValue::from_str(b)],
    )
    .as_f64();
    match cmp {
        Some(n) if n < 0.0 => Ordering::Less,
        Some(n) if n > 0.0 => Ordering::Greater,
        _ => a.cmp(b),
    }
}
