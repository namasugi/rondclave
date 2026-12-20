use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Element, Node};

use crate::dom;

enum FeedMode {
    Cleared,
    Loading,
    Failed,
    Empty,
    Window,
}

enum RowKind {
    Date { date: js_sys::Date },
    Unread { span: Element },
    Message { post: JsValue, view: JsValue },
}

struct RowEntry {
    raw: JsValue,
    el: Element,
    kind: RowKind,
}

struct FeedState {
    host: Element,
    disposed: bool,
    mode: FeedMode,
    populate: Option<js_sys::Function>,
    relabel: Option<js_sys::Function>,
    retry: Option<js_sys::Function>,
    loading_el: Element,
    empty_el: Element,
    failed_p: Element,
    failed_btn: Element,
    entries: HashMap<String, RowEntry>,
    order: Vec<String>,
}

fn date_label(date: &js_sys::Date) -> String {
    let opts = js_sys::Object::new();
    dom::set(opts.as_ref(), "month", &JsValue::from_str("long"));
    dom::set(opts.as_ref(), "day", &JsValue::from_str("numeric"));
    dom::set(opts.as_ref(), "weekday", &JsValue::from_str("short"));
    let now = js_sys::Date::new_0();
    if date.get_full_year() != now.get_full_year() {
        dom::set(opts.as_ref(), "year", &JsValue::from_str("numeric"));
    }
    let fmt = crate::i18n::date_time(opts.into());
    dom::call(&fmt, "format", &[date.clone().into()])
        .as_string()
        .unwrap_or_default()
}

fn to_js_date(value: &JsValue) -> js_sys::Date {
    if value.is_instance_of::<js_sys::Date>() {
        value.clone().unchecked_into()
    } else {
        js_sys::Date::new(value)
    }
}

fn seq_string(value: &JsValue) -> String {
    if let Some(n) = value.as_f64() {
        js_sys::Number::from(n)
            .to_string_with_radix(10)
            .ok()
            .and_then(|s| s.as_string())
            .unwrap_or_else(|| n.to_string())
    } else {
        value.as_string().unwrap_or_default()
    }
}

fn apply_message_attrs(article: &Element, row: &JsValue) {
    let seq = seq_string(&dom::get(row, "seq"));
    let _ = article.set_attribute("id", &format!("msg-{seq}"));
    let visible_author = dom::get(row, "visibleAuthor").is_truthy();
    if visible_author {
        let author_id = dom::get(row, "authorId").as_string().unwrap_or_default();
        let _ = article.set_attribute("data-group-author", &author_id);
    } else {
        let _ = article.remove_attribute("data-group-author");
    }
    let own = dom::get(row, "own").is_truthy();
    let _ = article.class_list().toggle_with_force("mine", own);
}

fn call_row_action(
    func: &Option<js_sys::Function>,
    article: &Element,
    post: &JsValue,
    view: &JsValue,
) {
    if let Some(f) = func {
        let _ = f.call3(&JsValue::UNDEFINED, article.as_ref(), post, view);
    }
}

type RowActionBatch = (Option<js_sys::Function>, Vec<(Element, JsValue, JsValue)>);

impl FeedState {
    fn clear_status_nodes(&self) {
        self.loading_el.remove();
        self.empty_el.remove();
        self.failed_p.remove();
        self.failed_btn.remove();
    }

    fn clear_row_nodes(&mut self) {
        for key in self.order.drain(..) {
            if let Some(entry) = self.entries.remove(&key) {
                entry.el.remove();
            }
        }
        self.entries.clear();
    }

    fn clear_all(&mut self) {
        self.clear_status_nodes();
        self.clear_row_nodes();
        self.retry = None;
        self.mode = FeedMode::Cleared;
    }

    fn show_loading(&mut self) {
        if matches!(self.mode, FeedMode::Loading) {
            self.loading_el
                .set_text_content(Some(&dom::t("common.loading")));
            return;
        }
        self.clear_status_nodes();
        self.clear_row_nodes();
        self.retry = None;
        self.loading_el
            .set_text_content(Some(&dom::t("common.loading")));
        let _ = self.host.append_child(&self.loading_el);
        self.mode = FeedMode::Loading;
    }

    fn show_failed(&mut self, retry: Option<js_sys::Function>) {
        self.retry = retry;
        self.failed_p
            .set_text_content(Some(&dom::t("message.loadFailed")));
        self.failed_btn
            .set_text_content(Some(&dom::t("common.reload")));
        if matches!(self.mode, FeedMode::Failed) {
            return;
        }
        self.clear_status_nodes();
        self.clear_row_nodes();
        let _ = self.host.append_child(&self.failed_p);
        let _ = self.host.append_child(&self.failed_btn);
        self.mode = FeedMode::Failed;
    }

    fn show_empty(&mut self) {
        self.empty_el
            .set_text_content(Some(&dom::t("message.empty")));
        if matches!(self.mode, FeedMode::Empty) {
            return;
        }
        self.clear_status_nodes();
        self.clear_row_nodes();
        self.retry = None;
        let _ = self.host.append_child(&self.empty_el);
        self.mode = FeedMode::Empty;
    }

    fn show_rows(&mut self, rows_val: JsValue) -> RowActionBatch {
        let rows: js_sys::Array = if js_sys::Array::is_array(&rows_val) {
            rows_val.unchecked_into()
        } else {
            js_sys::Array::new()
        };
        let len = rows.length();
        if len == 0 {
            self.show_empty();
            return (None, Vec::new());
        }

        if !matches!(self.mode, FeedMode::Window) {
            self.clear_status_nodes();
        }
        self.retry = None;
        self.mode = FeedMode::Window;

        let doc = dom::document();
        let mut new_order: Vec<String> = Vec::with_capacity(len as usize);
        let mut seen: HashSet<String> = HashSet::with_capacity(len as usize);
        let mut next_entries: HashMap<String, RowEntry> = HashMap::with_capacity(len as usize);

        // Build or reuse entries in order, deferring DOM insertion until stale rows are removed.
        let mut to_populate: Vec<(Element, JsValue, JsValue)> = Vec::new();
        let mut to_replace: Vec<(Element, Element)> = Vec::new();

        for i in 0..len {
            let row = rows.get(i);
            let Some(key) = dom::get(&row, "key").as_string() else {
                continue;
            };
            if !seen.insert(key.clone()) {
                continue;
            }
            let kind_str = dom::get(&row, "kind").as_string().unwrap_or_default();

            if let Some(mut existing) = self.entries.remove(&key) {
                let same_kind = matches!(
                    (&existing.kind, kind_str.as_str()),
                    (RowKind::Date { .. }, "date")
                        | (RowKind::Unread { .. }, "unread")
                        | (RowKind::Message { .. }, "message")
                );
                if same_kind {
                    if !js_sys::Object::is(&existing.raw, &row) {
                        existing.raw = row.clone();
                        match &mut existing.kind {
                            RowKind::Date { date } => {
                                *date = to_js_date(&dom::get(&row, "date"));
                                existing.el.set_text_content(Some(&date_label(date)));
                            }
                            RowKind::Unread { span } => {
                                let label = dom::t("message.unreadDivider");
                                let _ = existing.el.set_attribute("aria-label", &label);
                                span.set_text_content(Some(&label));
                            }
                            RowKind::Message { post, view } => {
                                let next_post = dom::get(&row, "post");
                                let next_view = dom::get(&row, "view");
                                apply_message_attrs(&existing.el, &row);
                                *post = next_post.clone();
                                *view = next_view.clone();
                                to_populate.push((existing.el.clone(), next_post, next_view));
                            }
                        }
                    }
                    new_order.push(key.clone());
                    next_entries.insert(key, existing);
                    continue;
                }
                let created = create_row(&doc, &row, &kind_str, &mut to_populate);
                to_replace.push((existing.el, created.el.clone()));
                new_order.push(key.clone());
                next_entries.insert(key, created);
            } else {
                let created = create_row(&doc, &row, &kind_str, &mut to_populate);
                new_order.push(key.clone());
                next_entries.insert(key, created);
            }
        }

        // Remove stale nodes that are no longer in the window.
        for (_, stale) in self.entries.drain() {
            stale.el.remove();
        }
        // Replace any node whose kind changed under the same key.
        for (old_el, new_el) in to_replace {
            if let Some(parent) = old_el.parent_node() {
                let _ = parent.replace_child(&new_el, &old_el);
            } else {
                old_el.remove();
            }
        }

        // Reconcile sibling order while avoiding insert_before on already-positioned nodes (preserves focus).
        let mut cursor: Option<Node> = self.host.first_child();
        for key in &new_order {
            let entry = next_entries.get(key).expect("entry inserted");
            let target: &Node = entry.el.as_ref();
            if cursor.as_ref() == Some(target) {
                cursor = target.next_sibling();
            } else {
                let _ = self.host.insert_before(target, cursor.as_ref());
            }
        }

        self.entries = next_entries;
        self.order = new_order;
        (self.populate.clone(), to_populate)
    }

    fn refresh_locale(&self) -> RowActionBatch {
        if self.disposed {
            return (None, Vec::new());
        }
        match self.mode {
            FeedMode::Cleared => (None, Vec::new()),
            FeedMode::Loading => {
                self.loading_el
                    .set_text_content(Some(&dom::t("common.loading")));
                (None, Vec::new())
            }
            FeedMode::Failed => {
                self.failed_p
                    .set_text_content(Some(&dom::t("message.loadFailed")));
                self.failed_btn
                    .set_text_content(Some(&dom::t("common.reload")));
                (None, Vec::new())
            }
            FeedMode::Empty => {
                self.empty_el
                    .set_text_content(Some(&dom::t("message.empty")));
                (None, Vec::new())
            }
            FeedMode::Window => {
                let mut to_relabel = Vec::new();
                for key in &self.order {
                    let Some(entry) = self.entries.get(key) else {
                        continue;
                    };
                    match &entry.kind {
                        RowKind::Date { date } => {
                            entry.el.set_text_content(Some(&date_label(date)));
                        }
                        RowKind::Unread { span } => {
                            let label = dom::t("message.unreadDivider");
                            let _ = entry.el.set_attribute("aria-label", &label);
                            span.set_text_content(Some(&label));
                        }
                        RowKind::Message { post, view } => {
                            to_relabel.push((entry.el.clone(), post.clone(), view.clone()));
                        }
                    }
                }
                (self.relabel.clone(), to_relabel)
            }
        }
    }
}

fn create_row(
    doc: &web_sys::Document,
    row: &JsValue,
    kind_str: &str,
    to_populate: &mut Vec<(Element, JsValue, JsValue)>,
) -> RowEntry {
    match kind_str {
        "date" => {
            let el = doc.create_element("div").expect("create date divider");
            el.set_class_name("divider");
            let date = to_js_date(&dom::get(row, "date"));
            el.set_text_content(Some(&date_label(&date)));
            RowEntry {
                raw: row.clone(),
                el,
                kind: RowKind::Date { date },
            }
        }
        "unread" => {
            let el = doc.create_element("div").expect("create unread divider");
            el.set_id("unread-divider");
            el.set_class_name("unread-divider");
            let _ = el.set_attribute("role", "separator");
            let label = dom::t("message.unreadDivider");
            let _ = el.set_attribute("aria-label", &label);
            let span = doc.create_element("span").expect("create unread span");
            span.set_text_content(Some(&label));
            let _ = el.append_child(&span);
            RowEntry {
                raw: row.clone(),
                el,
                kind: RowKind::Unread { span },
            }
        }
        _ => {
            let article = doc
                .create_element("article")
                .expect("create message article");
            article.set_class_name("message");
            apply_message_attrs(&article, row);
            let post = dom::get(row, "post");
            let view = dom::get(row, "view");
            to_populate.push((article.clone(), post.clone(), view.clone()));
            RowEntry {
                raw: row.clone(),
                el: article,
                kind: RowKind::Message { post, view },
            }
        }
    }
}

#[wasm_bindgen(js_name = mountFeed)]
pub fn mount_feed(host: Element, actions: JsValue) -> JsValue {
    let doc = dom::document();
    let loading_el = doc.create_element("p").expect("create loading p");
    let empty_el = doc.create_element("p").expect("create empty p");
    let failed_p = doc.create_element("p").expect("create failed p");
    failed_p.set_class_name("danger");
    let failed_btn = doc.create_element("button").expect("create retry button");
    failed_btn.set_class_name("mini retry");
    let _ = failed_btn.set_attribute("type", "button");

    let populate_val = dom::get(&actions, "populate");
    let populate = if populate_val.is_function() {
        Some(populate_val.unchecked_into())
    } else {
        None
    };
    let relabel_val = dom::get(&actions, "relabel");
    let relabel = if relabel_val.is_function() {
        Some(relabel_val.unchecked_into())
    } else {
        None
    };

    let locale_host = host.clone();
    let btn_target: web_sys::EventTarget = failed_btn.clone().into();
    let state = Rc::new(RefCell::new(FeedState {
        host,
        disposed: false,
        mode: FeedMode::Cleared,
        populate,
        relabel,
        retry: None,
        loading_el,
        empty_el,
        failed_p,
        failed_btn,
        entries: HashMap::new(),
        order: Vec::new(),
    }));

    // Single reused click listener owned by failed_btn; no per-retry closure leak.
    let weak_retry = Rc::downgrade(&state);
    dom::listen(&btn_target, "click", move |_event| {
        let cb = weak_retry.upgrade().and_then(|st| {
            let s = st.borrow();
            if s.disposed || !matches!(s.mode, FeedMode::Failed) {
                None
            } else {
                s.retry.clone()
            }
        });
        if let Some(f) = cb {
            let _ = f.call0(&JsValue::UNDEFINED);
        }
    });

    let weak_locale = Rc::downgrade(&state);
    dom::on_locale(&locale_host, move || {
        if let Some(st) = weak_locale.upgrade() {
            let (relabel, batch) = st.borrow().refresh_locale();
            for (article, post, view) in batch {
                call_row_action(&relabel, &article, &post, &view);
            }
        }
    });

    let handle = js_sys::Object::new();

    {
        let st = Rc::clone(&state);
        let f = Closure::<dyn FnMut()>::new(move || {
            let mut s = st.borrow_mut();
            if !s.disposed {
                s.clear_all();
            }
        });
        dom::set(handle.as_ref(), "clear", &f.into_js_value());
    }
    {
        let st = Rc::clone(&state);
        let f = Closure::<dyn FnMut()>::new(move || {
            let mut s = st.borrow_mut();
            if !s.disposed {
                s.show_loading();
            }
        });
        dom::set(handle.as_ref(), "loading", &f.into_js_value());
    }
    {
        let st = Rc::clone(&state);
        let f = Closure::<dyn FnMut(JsValue)>::new(move |retry: JsValue| {
            let mut s = st.borrow_mut();
            if s.disposed {
                return;
            }
            let cb = if retry.is_function() {
                Some(retry.unchecked_into())
            } else {
                None
            };
            s.show_failed(cb);
        });
        dom::set(handle.as_ref(), "failed", &f.into_js_value());
    }
    {
        let st = Rc::clone(&state);
        let f = Closure::<dyn FnMut(JsValue)>::new(move |rows: JsValue| {
            let (populate, batch) = {
                let mut s = st.borrow_mut();
                if s.disposed {
                    return;
                }
                s.show_rows(rows)
            };
            for (article, post, view) in batch {
                call_row_action(&populate, &article, &post, &view);
            }
        });
        dom::set(handle.as_ref(), "show", &f.into_js_value());
    }
    {
        let st = Rc::clone(&state);
        let f = Closure::<dyn FnMut()>::new(move || {
            let mut s = st.borrow_mut();
            if s.disposed {
                return;
            }
            s.disposed = true;
            s.clear_all();
            s.populate = None;
            s.relabel = None;
        });
        dom::set(handle.as_ref(), "dispose", &f.into_js_value());
    }

    handle.into()
}
