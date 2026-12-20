use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Document, Element, HtmlElement, HtmlTemplateElement, Node, Text};

use crate::dom;

const CHAT_TEMPLATE: &str = include_str!("chat/template.html");

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Welcome,
    Room,
    Search,
    Bookmarks,
    Mentions,
}

impl Page {
    fn from_str(value: &str) -> Self {
        match value {
            "room" => Self::Room,
            "search" => Self::Search,
            "bookmarks" => Self::Bookmarks,
            "mentions" => Self::Mentions,
            _ => Self::Welcome,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Welcome => "welcome",
            Self::Room => "room",
            Self::Search => "search",
            Self::Bookmarks => "bookmarks",
            Self::Mentions => "mentions",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Access {
    Writer,
    Reader,
    Archive,
}

impl Access {
    fn from_str(value: &str) -> Self {
        match value {
            "reader" => Self::Reader,
            "archive" => Self::Archive,
            _ => Self::Writer,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct NoticeBadge {
    pending: f64,
    update: bool,
    #[allow(dead_code)]
    owner: bool,
}

impl NoticeBadge {
    fn from_js(value: &JsValue) -> Self {
        let pending = dom::get(value, "pending")
            .as_f64()
            .filter(|n| n.is_finite() && *n > 0.0)
            .unwrap_or(0.0);
        let update = dom::get(value, "update").is_truthy();
        let owner = dom::get(value, "owner").is_truthy();
        Self {
            pending,
            update,
            owner,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReferenceKind {
    Quote,
    Reply,
}

#[derive(Clone)]
struct ComposerReference {
    kind: ReferenceKind,
    preview: String,
}

#[derive(Clone)]
struct ComposerState {
    count: f64,
    locked: bool,
    sending: bool,
    attempt: bool,
    can_send: bool,
    reference: Option<ComposerReference>,
}

impl Default for ComposerState {
    fn default() -> Self {
        Self {
            count: 0.0,
            locked: true,
            sending: false,
            attempt: false,
            can_send: false,
            reference: None,
        }
    }
}

impl ComposerState {
    fn from_js(value: &JsValue) -> Self {
        let count = dom::get(value, "count")
            .as_f64()
            .filter(|n| n.is_finite() && *n >= 0.0)
            .unwrap_or(0.0);
        let locked = dom::get(value, "locked").is_truthy();
        let sending = dom::get(value, "sending").is_truthy();
        let attempt = dom::get(value, "attempt").is_truthy();
        let can_send = dom::get(value, "canSend").is_truthy();
        let ref_val = dom::get(value, "reference");
        let reference = if ref_val.is_undefined() || ref_val.is_null() {
            None
        } else {
            let kind = match dom::get(&ref_val, "kind").as_string().as_deref() {
                Some("quote") => ReferenceKind::Quote,
                _ => ReferenceKind::Reply,
            };
            let preview = dom::get(&ref_val, "preview")
                .as_string()
                .unwrap_or_default();
            Some(ComposerReference { kind, preview })
        };
        Self {
            count,
            locked,
            sending,
            attempt,
            can_send,
            reference,
        }
    }
}

struct StaticText {
    node: Node,
    key: &'static str,
}

struct StaticAttr {
    el: Element,
    attr: &'static str,
    key: &'static str,
}

struct ChatNodes {
    roots: Vec<Element>,
    open_drawer: Element,
    welcome: HtmlElement,
    room: HtmlElement,
    search: HtmlElement,
    bookmarks: HtmlElement,
    mentions: HtmlElement,
    pins_pill: HtmlElement,
    pins_count_span: Element,
    read_only: HtmlElement,
    send_error: HtmlElement,
    replying: HtmlElement,
    reply_label: Element,
    cancel_reply: Element,
    attach: Element,
    pick_camera: Element,
    pick_media: Element,
    pick: Element,
    mention: Element,
    body: Element,
    send: Element,
    send_label: Element,
    note_row: Element,
    counter: Element,
}

struct ChatState {
    disposed: bool,
    page: Page,
    access: Access,
    badge: NoticeBadge,
    pinned_count: f64,
    composer: ComposerState,
    static_texts: Vec<StaticText>,
    static_attrs: Vec<StaticAttr>,
    nodes: ChatNodes,
}

fn active_locale() -> &'static str {
    crate::i18n::active_locale().as_tag()
}

fn format_number(value: f64) -> String {
    crate::i18n::format_number(value)
}

fn format_quantity(key: &str, count: f64) -> String {
    crate::i18n::quantity(key, count)
}

fn notice_summary(key: &str, badge: NoticeBadge) -> String {
    let mut parts = Vec::with_capacity(3);
    let title = dom::t(key);
    if !title.is_empty() {
        parts.push(title);
    }
    if badge.pending != 0.0 {
        let pending = format_quantity("notice.pendingCount", badge.pending);
        if !pending.is_empty() {
            parts.push(pending);
        }
    }
    if badge.update {
        let update = dom::t("release.available");
        if !update.is_empty() {
            parts.push(update);
        }
    }
    let sep = if active_locale() == "ja" {
        "・"
    } else {
        " · "
    };
    parts.join(sep)
}

impl ChatState {
    fn refresh_all(&self) {
        if self.disposed {
            return;
        }
        for item in &self.static_texts {
            item.node.set_text_content(Some(&dom::t(item.key)));
        }
        for item in &self.static_attrs {
            let _ = item.el.set_attribute(item.attr, &dom::t(item.key));
        }
        self.apply_page();
        self.apply_access();
        self.apply_badge();
        self.apply_pinned_count();
        self.apply_composer();
    }

    fn apply_page(&self) {
        self.nodes.welcome.set_hidden(self.page != Page::Welcome);
        self.nodes.room.set_hidden(self.page != Page::Room);
        self.nodes.search.set_hidden(self.page != Page::Search);
        self.nodes
            .bookmarks
            .set_hidden(self.page != Page::Bookmarks);
        self.nodes.mentions.set_hidden(self.page != Page::Mentions);
    }

    fn apply_access(&self) {
        self.nodes
            .read_only
            .set_hidden(self.access == Access::Writer);
        let key = if self.access == Access::Archive {
            "room.isArchived"
        } else {
            "room.readOnly"
        };
        self.nodes.read_only.set_text_content(Some(&dom::t(key)));
    }

    fn apply_badge(&self) {
        let _ = self
            .nodes
            .open_drawer
            .set_attribute("aria-label", &notice_summary("sidebar.open", self.badge));
        if self.badge.pending != 0.0 || self.badge.update {
            let _ = self.nodes.open_drawer.set_attribute("data-pending", "");
        } else {
            let _ = self.nodes.open_drawer.remove_attribute("data-pending");
        }
    }

    fn apply_pinned_count(&self) {
        let count = self.pinned_count;
        let has_pins = count != 0.0;
        self.nodes.pins_pill.set_hidden(!has_pins);
        let formatted = format_number(count);
        let _ = self.nodes.pins_pill.set_attribute(
            "aria-label",
            &dom::tr(
                "pins.openPanel",
                &[("count", JsValue::from_str(&formatted))],
            ),
        );
        let _ = self
            .nodes
            .pins_pill
            .set_attribute("title", &format_quantity("pins.count", count));
        self.nodes
            .pins_count_span
            .set_text_content(Some(if has_pins { &formatted } else { "" }));
    }

    fn apply_composer(&self) {
        let c = &self.composer;
        let retry = c.attempt && !c.sending;
        let near_limit = c.count >= 7000.0;

        self.nodes.send_error.set_hidden(!retry);
        self.nodes.replying.set_hidden(c.reference.is_none());

        let ref_text = match &c.reference {
            Some(r) => {
                let key = match r.kind {
                    ReferenceKind::Quote => "message.quotePreview",
                    ReferenceKind::Reply => "message.replyPreview",
                };
                dom::tr(key, &[("text", JsValue::from_str(&r.preview))])
            }
            None => String::new(),
        };
        self.nodes.reply_label.set_text_content(Some(&ref_text));

        let cancel_key = match c.reference.as_ref().map(|r| r.kind) {
            Some(ReferenceKind::Quote) => "message.cancelQuote",
            _ => "message.cancelReply",
        };
        let _ = self
            .nodes
            .cancel_reply
            .set_attribute("aria-label", &dom::t(cancel_key));

        // Keep #body uncontrolled: only toggle readOnly, never touch .value.
        let locked_js = JsValue::from_bool(c.locked);
        dom::set(self.nodes.cancel_reply.as_ref(), "disabled", &locked_js);
        dom::set(self.nodes.attach.as_ref(), "disabled", &locked_js);
        dom::set(self.nodes.pick_camera.as_ref(), "disabled", &locked_js);
        dom::set(self.nodes.pick_media.as_ref(), "disabled", &locked_js);
        dom::set(self.nodes.pick.as_ref(), "disabled", &locked_js);
        dom::set(self.nodes.mention.as_ref(), "disabled", &locked_js);
        dom::set(self.nodes.body.as_ref(), "readOnly", &locked_js);

        dom::set(
            self.nodes.send.as_ref(),
            "disabled",
            &JsValue::from_bool(!c.can_send),
        );
        let _ = self
            .nodes
            .send
            .class_list()
            .toggle_with_force("retry-send", retry);
        let send_key = if c.sending {
            "message.sending"
        } else if retry {
            "common.retry"
        } else {
            "message.send"
        };
        self.nodes
            .send_label
            .set_text_content(Some(&dom::t(send_key)));

        let _ = self
            .nodes
            .note_row
            .class_list()
            .toggle_with_force("near-limit", near_limit);
        let _ = self
            .nodes
            .counter
            .class_list()
            .toggle_with_force("danger", c.count > 8000.0);
        let counter_text = if near_limit {
            format!("{} / {}", format_number(c.count), format_number(8000.0))
        } else {
            String::new()
        };
        self.nodes.counter.set_text_content(Some(&counter_text));
    }
}

fn find_by_id(roots: &[Element], id: &str) -> Element {
    for root in roots {
        if root.id() == id {
            return root.clone();
        }
        if let Ok(Some(found)) = root.query_selector(&format!("#{id}")) {
            return found;
        }
    }
    panic!("chat template element #{id} missing");
}

fn query_in(root: &Element, selector: &str) -> Element {
    root.query_selector(selector)
        .ok()
        .flatten()
        .expect("chat template selector missing")
}

fn append_text(doc: &Document, parent: &Element, key: &'static str) -> StaticText {
    let text: Text = doc.create_text_node("");
    let node: Node = text.into();
    let _ = parent.append_child(&node);
    StaticText { node, key }
}

fn static_attr(el: Element, attr: &'static str, key: &'static str) -> StaticAttr {
    StaticAttr { el, attr, key }
}

#[wasm_bindgen(js_name = mountChatShell)]
pub fn mount_chat_shell(host: Element) -> JsValue {
    let doc = dom::document();
    let tpl: HtmlTemplateElement = doc
        .create_element("template")
        .expect("create template")
        .unchecked_into();
    tpl.set_inner_html(CHAT_TEMPLATE);
    let fragment = tpl.content();

    let mut roots = Vec::new();
    let children = fragment.children();
    for i in 0..children.length() {
        if let Some(el) = children.item(i) {
            roots.push(el);
        }
    }

    let open_drawer = find_by_id(&roots, "open-drawer");
    let archive_return = find_by_id(&roots, "archive-return");
    let welcome: HtmlElement = find_by_id(&roots, "welcome").unchecked_into();
    let room: HtmlElement = find_by_id(&roots, "room").unchecked_into();
    let search: HtmlElement = find_by_id(&roots, "search").unchecked_into();
    let bookmarks: HtmlElement = find_by_id(&roots, "bookmarks").unchecked_into();
    let mentions: HtmlElement = find_by_id(&roots, "mentions").unchecked_into();
    let pins_pill_el = find_by_id(&roots, "room-pins-pill");
    let pins_count_span = query_in(&pins_pill_el, "span");
    let pins_pill: HtmlElement = pins_pill_el.unchecked_into();
    let peek_mobile = find_by_id(&roots, "peek-mobile");
    let feed = find_by_id(&roots, "feed");
    let older = find_by_id(&roots, "older");
    let newer = find_by_id(&roots, "newer");
    let read_all = find_by_id(&roots, "read-all");
    let latest = find_by_id(&roots, "latest");
    let mention_options = find_by_id(&roots, "mention-options");
    let read_only: HtmlElement = find_by_id(&roots, "read-only").unchecked_into();
    let send_error: HtmlElement = find_by_id(&roots, "send-error").unchecked_into();
    let abandon = find_by_id(&roots, "abandon");
    let replying: HtmlElement = find_by_id(&roots, "replying").unchecked_into();
    let reply_label = find_by_id(&roots, "reply-label");
    let cancel_reply = find_by_id(&roots, "cancel-reply");
    let hide_keys = find_by_id(&roots, "hide-keys");
    let attach = find_by_id(&roots, "attach");
    let attach_menu = find_by_id(&roots, "attach-menu");
    let attach_media = find_by_id(&roots, "attach-media");
    let attach_camera = find_by_id(&roots, "attach-camera");
    let attach_file = find_by_id(&roots, "attach-file");
    let pick_camera = find_by_id(&roots, "pick-camera");
    let pick_media = find_by_id(&roots, "pick-media");
    let pick = find_by_id(&roots, "pick");
    let mention = find_by_id(&roots, "mention");
    let body = find_by_id(&roots, "body");
    let send = find_by_id(&roots, "send");
    let send_label = query_in(&send, "span");
    let draft_files = find_by_id(&roots, "draft-files");
    let note_row = query_in(&room, ".row.note");
    let counter = find_by_id(&roots, "counter");
    let query_input = find_by_id(&roots, "query");
    let search_submit = query_in(&find_by_id(&roots, "find"), "button");
    let bookmarks_refresh = find_by_id(&roots, "bookmarks-refresh");
    let bookmarks_more = find_by_id(&roots, "bookmarks-more");
    let mentions_refresh = find_by_id(&roots, "mentions-refresh");
    let mentions_more = find_by_id(&roots, "mentions-more");

    let static_texts = vec![
        append_text(&doc, &older, "message.older"),
        append_text(&doc, &newer, "message.newer"),
        append_text(&doc, &read_all, "message.markAllRead"),
        append_text(
            &doc,
            &query_in(&send_error, "span"),
            "message.unknownDelivery",
        ),
        append_text(&doc, &abandon, "common.discard"),
        append_text(&doc, &attach_media, "attachment.photosVideos"),
        append_text(&doc, &attach_camera, "common.camera"),
        append_text(&doc, &attach_file, "common.file"),
        append_text(&doc, &query_in(&search, "h1"), "message.search"),
        append_text(&doc, &search_submit, "common.search"),
        append_text(&doc, &query_in(&bookmarks, "h1"), "bookmarks.title"),
        append_text(&doc, &bookmarks_more, "bookmarks.more"),
        append_text(&doc, &query_in(&mentions, "h1"), "mentions.title"),
        append_text(&doc, &mentions_more, "mentions.more"),
    ];

    let static_attrs = vec![
        static_attr(open_drawer.clone(), "title", "sidebar.open"),
        static_attr(archive_return.clone(), "aria-label", "archive.back"),
        static_attr(archive_return, "title", "archive.back"),
        static_attr(peek_mobile.clone(), "aria-label", "room.info"),
        static_attr(peek_mobile, "title", "room.info"),
        static_attr(feed, "aria-label", "message.feed"),
        static_attr(latest, "aria-label", "message.jumpLatest"),
        static_attr(mention_options, "aria-label", "message.mentionOptions"),
        static_attr(draft_files, "aria-label", "attachment.pending"),
        static_attr(hide_keys, "aria-label", "message.closeKeyboard"),
        static_attr(attach.clone(), "aria-label", "attachment.attach"),
        static_attr(attach.clone(), "title", "attachment.attach"),
        static_attr(attach_menu, "aria-label", "attachment.methods"),
        static_attr(mention.clone(), "title", "message.mention"),
        static_attr(mention.clone(), "aria-label", "message.mention"),
        static_attr(body.clone(), "aria-label", "message.input"),
        static_attr(body.clone(), "placeholder", "message.input"),
        static_attr(send.clone(), "title", "message.sendShortcut"),
        static_attr(query_input.clone(), "aria-label", "message.searchTerms"),
        static_attr(query_input, "placeholder", "message.searchAllRooms"),
        static_attr(bookmarks_refresh.clone(), "aria-label", "common.refresh"),
        static_attr(bookmarks_refresh, "title", "common.refresh"),
        static_attr(mentions_refresh.clone(), "aria-label", "common.refresh"),
        static_attr(mentions_refresh, "title", "common.refresh"),
    ];

    let locale_root: Element = room.clone().into();
    let state = Rc::new(RefCell::new(ChatState {
        disposed: false,
        page: Page::Welcome,
        access: Access::Writer,
        badge: NoticeBadge::default(),
        pinned_count: 0.0,
        composer: ComposerState::default(),
        static_texts,
        static_attrs,
        nodes: ChatNodes {
            roots: roots.clone(),
            open_drawer,
            welcome,
            room,
            search,
            bookmarks,
            mentions,
            pins_pill,
            pins_count_span,
            read_only,
            send_error,
            replying,
            reply_label,
            cancel_reply,
            attach,
            pick_camera,
            pick_media,
            pick,
            mention,
            body,
            send,
            send_label,
            note_row,
            counter,
        },
    }));

    state.borrow().refresh_all();
    for root in &roots {
        let _ = host.append_child(root);
    }

    let weak_locale = Rc::downgrade(&state);
    dom::on_locale(&locale_root, move || {
        if let Some(state) = weak_locale.upgrade() {
            state.borrow().refresh_all();
        }
    });

    let handle = js_sys::Object::new();

    {
        let st = Rc::clone(&state);
        let f = Closure::<dyn FnMut() -> JsValue>::new(move || {
            JsValue::from_str(st.borrow().page.as_str())
        });
        dom::set(handle.as_ref(), "page", &f.into_js_value());
    }
    {
        let st = Rc::clone(&state);
        let f = Closure::<dyn FnMut(JsValue)>::new(move |next: JsValue| {
            let mut s = st.borrow_mut();
            if s.disposed {
                return;
            }
            if let Some(page_name) = next.as_string() {
                s.composer = ComposerState::default();
                s.page = Page::from_str(&page_name);
                s.apply_page();
                s.apply_composer();
            }
        });
        dom::set(handle.as_ref(), "show", &f.into_js_value());
    }
    {
        let st = Rc::clone(&state);
        let f = Closure::<dyn FnMut(JsValue)>::new(move |next: JsValue| {
            let mut s = st.borrow_mut();
            if s.disposed {
                return;
            }
            if let Some(access_name) = next.as_string() {
                s.access = Access::from_str(&access_name);
                s.apply_access();
            }
        });
        dom::set(handle.as_ref(), "setAccess", &f.into_js_value());
    }
    {
        let st = Rc::clone(&state);
        let f = Closure::<dyn FnMut(JsValue)>::new(move |next: JsValue| {
            let mut s = st.borrow_mut();
            if s.disposed {
                return;
            }
            s.badge = NoticeBadge::from_js(&next);
            s.apply_badge();
        });
        dom::set(handle.as_ref(), "setBadge", &f.into_js_value());
    }
    {
        let st = Rc::clone(&state);
        let f = Closure::<dyn FnMut(JsValue)>::new(move |next: JsValue| {
            let mut s = st.borrow_mut();
            if s.disposed {
                return;
            }
            let count = next
                .as_f64()
                .filter(|n| n.is_finite() && *n > 0.0)
                .unwrap_or(0.0);
            s.pinned_count = count;
            s.apply_pinned_count();
        });
        dom::set(handle.as_ref(), "setPinnedCount", &f.into_js_value());
    }
    {
        let st = Rc::clone(&state);
        let f = Closure::<dyn FnMut(JsValue)>::new(move |next: JsValue| {
            let mut s = st.borrow_mut();
            if s.disposed {
                return;
            }
            s.composer = ComposerState::from_js(&next);
            s.apply_composer();
        });
        dom::set(handle.as_ref(), "showComposer", &f.into_js_value());
    }
    {
        let st = Rc::clone(&state);
        let f = Closure::<dyn FnMut()>::new(move || {
            let mut s = st.borrow_mut();
            if s.disposed {
                return;
            }
            s.disposed = true;
            for root in &s.nodes.roots {
                root.remove();
            }
        });
        dom::set(handle.as_ref(), "dispose", &f.into_js_value());
    }

    handle.into()
}
