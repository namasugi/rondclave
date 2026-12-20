use crate::dom::{call, document, get, listen, set, t, tr};
use crate::settings::i18n::svg_icon;
use js_sys::{Array, Object};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{Element, Text};

struct ArchiveRowNodes {
    room_id: String,
    root: Element,
    view_btn: Element,
    name_span: Element,
    open_text: Text,
    ops_div: Element,
    restore_btn: Element,
    restore_text: Text,
    more_btn: Element,
}

impl ArchiveRowNodes {
    fn sync(&self, name: &str, can_manage: bool, unavailable: bool) {
        self.name_span.set_text_content(Some(name));
        self.open_text.set_text_content(Some(&t("archive.open")));
        let name_arg = [("name", JsValue::from_str(name))];
        self.view_btn
            .set_attribute("aria-label", &tr("archive.openNamed", &name_arg))
            .expect("archive view label");
        self.restore_btn
            .set_attribute("aria-label", &tr("archive.restoreNamed", &name_arg))
            .expect("archive restore label");
        self.restore_text.set_text_content(Some(&t("room.restore")));
        self.more_btn
            .set_attribute("aria-label", &tr("room.namedActions", &name_arg))
            .expect("archive more label");
        set_aria_disabled(&self.view_btn, unavailable);
        set_aria_disabled(&self.restore_btn, unavailable);
        set_aria_disabled(&self.more_btn, unavailable);
        let ops_attached = self.ops_div.parent_node().is_some();
        if can_manage && !ops_attached {
            self.root.append_child(&self.ops_div).expect("append ops");
        } else if !can_manage && ops_attached {
            self.ops_div.remove();
        }
    }
}

pub struct ArchiveState {
    rows_js: Array,
    load: String,
    pending: Option<String>,
    feedback: Option<String>,
    status_el: Option<Element>,
    list_el: Option<Element>,
    loading_el: Option<Element>,
    failed_el: Option<Element>,
    failed_text: Option<Element>,
    refresh_btn: Option<Element>,
    empty_el: Option<Element>,
    row_nodes: HashMap<String, ArchiveRowNodes>,
    actions: Option<JsValue>,
    disposed: bool,
}

fn set_aria_disabled(el: &Element, disabled: bool) {
    if disabled {
        el.set_attribute("aria-disabled", "true")
            .expect("set aria-disabled");
    } else {
        el.remove_attribute("aria-disabled")
            .expect("remove aria-disabled");
    }
}

fn optional_non_empty_string(val: &JsValue) -> Option<String> {
    val.as_string().filter(|s| !s.is_empty())
}

fn own_prop(obj: &Object, key: &str) -> Option<JsValue> {
    let key_js = JsValue::from_str(key);
    if Object::has_own(obj, &key_js) {
        Some(get(obj.as_ref(), key))
    } else {
        None
    }
}

pub fn create_archive(
    status_el: Element,
    list_el: Element,
    actions: JsValue,
) -> Rc<RefCell<ArchiveState>> {
    let doc = document();
    let loading_el = doc.create_element("p").expect("loading p");
    loading_el.set_attribute("class", "subtle").expect("class");
    loading_el.set_attribute("role", "status").expect("role");

    let failed_el = doc.create_element("div").expect("failed div");
    failed_el
        .set_attribute("class", "archive-load-error")
        .expect("class");
    let failed_text = doc.create_element("p").expect("failed p");
    failed_text.set_attribute("class", "danger").expect("class");
    failed_text.set_attribute("role", "status").expect("role");
    let refresh_btn = doc.create_element("button").expect("refresh btn");
    refresh_btn.set_attribute("type", "button").expect("type");
    refresh_btn.set_attribute("class", "quiet").expect("class");
    failed_el
        .append_child(&failed_text)
        .expect("append failed text");
    failed_el
        .append_child(&refresh_btn)
        .expect("append refresh btn");

    let empty_el = doc.create_element("p").expect("empty p");
    empty_el.set_attribute("class", "subtle").expect("class");

    let state = Rc::new(RefCell::new(ArchiveState {
        rows_js: Array::new(),
        load: "loading".to_string(),
        pending: None,
        feedback: None,
        status_el: Some(status_el),
        list_el: Some(list_el),
        loading_el: Some(loading_el),
        failed_el: Some(failed_el),
        failed_text: Some(failed_text),
        refresh_btn: Some(refresh_btn.clone()),
        empty_el: Some(empty_el),
        row_nodes: HashMap::new(),
        actions: Some(actions),
        disposed: false,
    }));

    let weak = Rc::downgrade(&state);
    listen(refresh_btn.unchecked_ref(), "click", move |_event| {
        let Some(state) = weak.upgrade() else {
            return;
        };
        let action = {
            let s = state.borrow();
            if s.disposed || s.pending.is_some() {
                return;
            }
            s.actions.clone()
        };
        if let Some(actions) = action {
            call(&actions, "reloadArchive", &[]);
        }
    });

    render(&state);
    state
}

pub fn update(state: &Rc<RefCell<ArchiveState>>, patch: &JsValue) {
    if patch.is_null() || patch.is_undefined() {
        return;
    }
    let Some(obj) = patch.dyn_ref::<Object>() else {
        return;
    };
    {
        let mut s = state.borrow_mut();
        if s.disposed {
            return;
        }
        if let Some(rows_val) = own_prop(obj, "rows") {
            if let Some(arr) = rows_val.dyn_ref::<Array>() {
                // Keep exact row object references so callers using rows.indexOf(room) match.
                s.rows_js = arr.clone();
            }
        }
        if let Some(load_val) = own_prop(obj, "load") {
            if let Some(load) = load_val.as_string() {
                s.load = load;
            }
        }
        if let Some(pending_val) = own_prop(obj, "pending") {
            s.pending = optional_non_empty_string(&pending_val);
        }
        if let Some(feedback_val) = own_prop(obj, "feedback") {
            s.feedback = optional_non_empty_string(&feedback_val);
        }
    }
    render(state);
}

pub fn snapshot(state: &Rc<RefCell<ArchiveState>>) -> JsValue {
    let s = state.borrow();
    let obj = Object::new();
    set(obj.as_ref(), "rows", s.rows_js.as_ref());
    set(obj.as_ref(), "load", &JsValue::from_str(&s.load));
    if let Some(pending) = &s.pending {
        set(obj.as_ref(), "pending", &JsValue::from_str(pending));
    }
    if let Some(feedback) = &s.feedback {
        set(obj.as_ref(), "feedback", &JsValue::from_str(feedback));
    }
    obj.into()
}

pub fn render(state: &Rc<RefCell<ArchiveState>>) {
    let (load, unavailable, status_text, rows_meta) = {
        let s = state.borrow();
        if s.disposed {
            return;
        }
        let unavailable = s.pending.is_some();
        let status_text = if unavailable {
            t("archive.restoring")
        } else if let Some(feedback) = &s.feedback {
            t(feedback)
        } else {
            String::new()
        };
        let mut meta = Vec::with_capacity(s.rows_js.length() as usize);
        for i in 0..s.rows_js.length() {
            let item = s.rows_js.get(i);
            let id = get(&item, "id").as_string().unwrap_or_default();
            let name = get(&item, "name").as_string().unwrap_or_default();
            let can_manage = get(&item, "can_manage").is_truthy();
            meta.push((id, name, can_manage));
        }
        (s.load.clone(), unavailable, status_text, meta)
    };

    let mut missing_rows: Vec<(String, String, bool)> = Vec::new();
    {
        let s = state.borrow();
        for (id, name, can_manage) in &rows_meta {
            if !s.row_nodes.contains_key(id)
                && !missing_rows.iter().any(|(existing, _, _)| existing == id)
            {
                missing_rows.push((id.clone(), name.clone(), *can_manage));
            }
        }
    }
    let mut created_rows = Vec::with_capacity(missing_rows.len());
    for (id, name, can_manage) in missing_rows {
        let row = build_row(Rc::downgrade(state), id, name, can_manage, unavailable);
        created_rows.push(row);
    }

    let mut s = state.borrow_mut();
    if s.disposed {
        return;
    }
    if let Some(status_el) = &s.status_el {
        status_el.set_text_content(Some(&status_text));
    }
    if let Some(loading_el) = &s.loading_el {
        loading_el.set_text_content(Some(&t("common.loading")));
    }
    if let Some(failed_text) = &s.failed_text {
        failed_text.set_text_content(Some(&t("archive.loadFailed")));
    }
    if let Some(refresh_btn) = &s.refresh_btn {
        refresh_btn.set_text_content(Some(&t("common.refresh")));
        set_aria_disabled(refresh_btn, unavailable);
    }
    if let Some(empty_el) = &s.empty_el {
        empty_el.set_text_content(Some(&t("archive.empty")));
    }

    for row in created_rows {
        s.row_nodes.insert(row.room_id.clone(), row);
    }

    let keep_ids: HashSet<&str> = rows_meta.iter().map(|(id, _, _)| id.as_str()).collect();
    let stale_ids: Vec<String> = s
        .row_nodes
        .keys()
        .filter(|id| !keep_ids.contains(id.as_str()))
        .cloned()
        .collect();
    for id in stale_ids {
        if let Some(row) = s.row_nodes.remove(&id) {
            row.root.remove();
        }
    }

    let Some(list_el) = s.list_el.clone() else {
        return;
    };

    let mut desired: Vec<Element> = Vec::with_capacity(rows_meta.len() + 1);
    if load == "loading" {
        if let Some(el) = &s.loading_el {
            desired.push(el.clone());
        }
    }
    if load == "failed" {
        if let Some(el) = &s.failed_el {
            desired.push(el.clone());
        }
    }
    if load == "loaded" && rows_meta.is_empty() {
        if let Some(el) = &s.empty_el {
            desired.push(el.clone());
        }
    }

    for (id, name, can_manage) in rows_meta {
        if let Some(row) = s.row_nodes.get(&id) {
            row.sync(&name, can_manage, unavailable);
            desired.push(row.root.clone());
        }
    }

    reconcile_children(&list_el, &desired);
}

fn reconcile_children(parent: &Element, desired: &[Element]) {
    // Remove children that are no longer desired (without disturbing surviving nodes).
    let mut current = parent.first_element_child();
    while let Some(el) = current {
        let next = el.next_element_sibling();
        if !desired.iter().any(|d| d == &el) {
            el.remove();
        }
        current = next;
    }

    // Insert or reorder surviving/new elements while leaving already-placed nodes alone
    // so keyboard focus inside unchanged rows is preserved.
    let mut cursor = parent.first_element_child();
    for want in desired {
        if cursor.as_ref() == Some(want) {
            cursor = cursor.and_then(|el| el.next_element_sibling());
        } else {
            let ref_node = cursor.as_ref().map(|el| el.as_ref());
            parent
                .insert_before(want.as_ref(), ref_node)
                .expect("reorder archive child");
        }
    }
}

fn build_row(
    weak: Weak<RefCell<ArchiveState>>,
    room_id: String,
    name: String,
    can_manage: bool,
    unavailable: bool,
) -> ArchiveRowNodes {
    let doc = document();
    let root = doc.create_element("div").expect("row div");
    root.set_attribute("class", "room-tile archived-room")
        .expect("row class");
    root.set_attribute("data-archived", "1")
        .expect("data-archived");
    root.set_attribute("data-room-id", &room_id)
        .expect("data-room-id");

    let view_btn = doc.create_element("button").expect("view btn");
    view_btn
        .set_attribute("class", "archive-view")
        .expect("class");
    view_btn.set_attribute("type", "button").expect("type");
    view_btn
        .set_attribute("aria-controls", "room")
        .expect("aria-controls");
    let name_span = doc.create_element("span").expect("name span");
    name_span
        .set_attribute("class", "archived-room-name")
        .expect("class");
    let open_span = doc.create_element("span").expect("open span");
    let open_text = doc.create_text_node("");
    open_span.append_child(&open_text).expect("open text");
    view_btn.append_child(&name_span).expect("append name span");
    view_btn.append_child(&open_span).expect("append open span");
    root.append_child(&view_btn).expect("append view btn");

    let ops_div = doc.create_element("div").expect("ops div");
    ops_div
        .set_attribute("class", "archive-ops")
        .expect("class");

    let restore_btn = doc.create_element("button").expect("restore btn");
    restore_btn
        .set_attribute("class", "plain archive-restore")
        .expect("class");
    restore_btn.set_attribute("type", "button").expect("type");
    restore_btn
        .append_child(&svg_icon("#restore-icon", "icon", true))
        .expect("restore icon");
    let restore_text = doc.create_text_node("");
    restore_btn
        .append_child(&restore_text)
        .expect("restore text");

    let more_btn = doc.create_element("button").expect("more btn");
    more_btn
        .set_attribute("class", "plain room-more")
        .expect("class");
    more_btn.set_attribute("type", "button").expect("type");
    more_btn
        .set_attribute("data-room-action", &room_id)
        .expect("data-room-action");
    more_btn
        .set_attribute("aria-haspopup", "dialog")
        .expect("aria-haspopup");
    more_btn
        .set_attribute("aria-controls", "room-actions")
        .expect("aria-controls");
    more_btn
        .append_child(&svg_icon("#more-icon", "icon", true))
        .expect("more icon");

    ops_div
        .append_child(&restore_btn)
        .expect("append restore btn");
    ops_div.append_child(&more_btn).expect("append more btn");

    bind_row_click(
        &view_btn,
        weak.clone(),
        room_id.clone(),
        "openArchive",
        false,
    );
    bind_row_click(
        &restore_btn,
        weak.clone(),
        room_id.clone(),
        "restoreArchive",
        true,
    );
    bind_row_click(&more_btn, weak, room_id.clone(), "archiveMenu", true);

    let nodes = ArchiveRowNodes {
        room_id,
        root,
        view_btn,
        name_span,
        open_text,
        ops_div,
        restore_btn,
        restore_text,
        more_btn,
    };
    nodes.sync(&name, can_manage, unavailable);
    nodes
}

fn bind_row_click(
    button: &Element,
    weak: Weak<RefCell<ArchiveState>>,
    room_id: String,
    method: &'static str,
    pass_button: bool,
) {
    let button_ref = button.clone();
    listen(button.unchecked_ref(), "click", move |_event| {
        let Some(state) = weak.upgrade() else {
            return;
        };
        let actions = {
            let s = state.borrow();
            if s.disposed || s.pending.is_some() {
                return;
            }
            s.actions.clone()
        };
        let Some(actions) = actions else {
            return;
        };
        let id = JsValue::from_str(&room_id);
        if pass_button {
            call(&actions, method, &[id, button_ref.clone().into()]);
        } else {
            call(&actions, method, &[id]);
        }
    });
}

pub fn dispose(state: &Rc<RefCell<ArchiveState>>) {
    let mut s = state.borrow_mut();
    s.disposed = true;
    for (_, row) in s.row_nodes.drain() {
        row.root.remove();
    }
    if let Some(el) = s.loading_el.take() {
        el.remove();
    }
    if let Some(el) = s.failed_el.take() {
        el.remove();
    }
    if let Some(el) = s.empty_el.take() {
        el.remove();
    }
    s.rows_js = Array::new();
    s.status_el = None;
    s.list_el = None;
    s.failed_text = None;
    s.refresh_btn = None;
    s.actions = None;
}
