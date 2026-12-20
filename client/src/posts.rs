mod delete;
mod editor;

use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Element, FocusOptions, HtmlButtonElement, HtmlElement, Node};

use crate::{dom, runtime};

thread_local! {
    static OWNED_SYM: js_sys::Symbol = js_sys::Symbol::for_("rondclave.posts.owned.v1");
}

pub(super) fn store_owned(target: &Node, value: &JsValue) {
    OWNED_SYM.with(|sym| {
        let key: &JsValue = sym.as_ref();
        let arr = match js_sys::Reflect::get(target.as_ref(), key) {
            Ok(val) if js_sys::Array::is_array(&val) => val.unchecked_into::<js_sys::Array>(),
            _ => {
                let fresh = js_sys::Array::new();
                let _ = js_sys::Reflect::set(target.as_ref(), key, fresh.as_ref());
                fresh
            }
        };
        arr.push(value);
    });
}

pub(super) fn strict_eq(a: &JsValue, b: &JsValue) -> bool {
    if let (Some(x), Some(y)) = (a.as_f64(), b.as_f64()) {
        return x == y;
    }
    js_sys::Object::is(a, b)
}

pub(super) fn is_nullish(v: &JsValue) -> bool {
    v.is_null() || v.is_undefined()
}

pub(super) fn nullish_or(a: JsValue, b: JsValue) -> JsValue {
    if is_nullish(&a) {
        b
    } else {
        a
    }
}

pub(super) fn or_else_val(a: JsValue, b: JsValue) -> JsValue {
    if a.is_truthy() {
        a
    } else {
        b
    }
}

pub(super) fn str_prop_eq(obj: &JsValue, key: &str, expected: &str) -> bool {
    dom::get(obj, key).as_string().as_deref() == Some(expected)
}

pub(super) fn js_to_string(val: &JsValue) -> String {
    if let Some(s) = val.as_string() {
        return s;
    }
    if val.is_null() {
        return "null".to_string();
    }
    if val.is_undefined() {
        return "undefined".to_string();
    }
    if let Some(n) = val.as_f64() {
        return js_sys::Number::from(n)
            .to_string_with_radix(10)
            .map(String::from)
            .unwrap_or_default();
    }
    if let Some(b) = val.as_bool() {
        return if b { "true" } else { "false" }.to_string();
    }
    dom::call(val, "toString", &[])
        .as_string()
        .unwrap_or_default()
}

pub(super) fn js_number_from_str(s: &str) -> f64 {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        0.0
    } else {
        trimmed.parse::<f64>().unwrap_or(f64::NAN)
    }
}

pub(super) fn msg_id(seq: &JsValue) -> String {
    format!("msg-{}", js_to_string(seq))
}

pub(super) fn el(tag: &str, cls: &str, text: Option<&str>) -> Element {
    let element = dom::document()
        .create_element(tag)
        .expect("createElement should succeed");
    if !cls.is_empty() {
        element.set_class_name(cls);
    }
    if let Some(t) = text {
        element.set_text_content(Some(t));
    }
    element
}

pub(super) fn focus_prevent_scroll(element: &Element) {
    if let Some(html) = element.dyn_ref::<HtmlElement>() {
        let opts = FocusOptions::new();
        opts.set_prevent_scroll(true);
        let _ = html.focus_with_options(&opts);
    }
}

pub(super) fn append_icon(parent: &Element, id: &str) {
    let node = runtime::invoke("icon", &[JsValue::from_str(id)]);
    if let Ok(n) = node.dyn_into::<Node>() {
        let _ = parent.append_child(&n);
    }
}

pub(super) fn append_js_node(parent: &Element, val: JsValue) {
    if let Ok(n) = val.dyn_into::<Node>() {
        let _ = parent.append_child(&n);
    }
}

pub(super) fn format_clock_and_full(when: &js_sys::Date) -> (String, String) {
    let clock = dom::call(&runtime::read("clock"), "format", &[when.clone().into()])
        .as_string()
        .unwrap_or_default();
    let full = dom::call(&runtime::read("fullDate"), "format", &[when.clone().into()])
        .as_string()
        .unwrap_or_default();
    (clock, full)
}

pub(super) fn format_full_date(when: &JsValue) -> String {
    dom::call(
        &runtime::read("fullDate"),
        "format",
        std::slice::from_ref(when),
    )
    .as_string()
    .unwrap_or_default()
}

pub(super) fn set_has(set: &JsValue, val: &JsValue) -> bool {
    if is_nullish(set) {
        return false;
    }
    dom::call(set, "has", std::slice::from_ref(val)).is_truthy()
}

pub(super) fn set_delete(set: &JsValue, val: &JsValue) -> bool {
    if is_nullish(set) {
        return false;
    }
    dom::call(set, "delete", std::slice::from_ref(val)).is_truthy()
}

pub(super) fn map_get(map: &JsValue, key: &JsValue) -> JsValue {
    if is_nullish(map) {
        return JsValue::UNDEFINED;
    }
    dom::call(map, "get", std::slice::from_ref(key))
}

pub(super) fn map_delete(map: &JsValue, key: &JsValue) {
    if is_nullish(map) {
        return;
    }
    let _ = dom::call(map, "delete", std::slice::from_ref(key));
}

pub(super) fn map_values(map: &JsValue) -> js_sys::Array {
    if is_nullish(map) {
        return js_sys::Array::new();
    }
    let iter = dom::call(map, "values", &[]);
    if is_nullish(&iter) {
        return js_sys::Array::new();
    }
    js_sys::Array::from(&iter)
}

pub(super) fn set_hidden(el: &Element, hidden: bool) {
    if let Some(html) = el.dyn_ref::<HtmlElement>() {
        html.set_hidden(hidden);
    } else if hidden {
        let _ = el.set_attribute("hidden", "");
    } else {
        let _ = el.remove_attribute("hidden");
    }
}

pub(super) fn toggle_class(el: &Element, cls: &str, force: bool) {
    let _ = el.class_list().toggle_with_force(cls, force);
}

pub(super) fn has_client_rects(el: &Element) -> bool {
    el.get_client_rects().length() > 0
}

pub(super) fn action_button(
    label: &str,
    cls: &str,
    mut on_click: impl FnMut(&Element) -> Result<JsValue, JsValue> + 'static,
) -> HtmlButtonElement {
    let btn: HtmlButtonElement = el("button", cls, Some(label)).unchecked_into();
    btn.set_type("button");
    dom::listen(btn.as_ref(), "click", move |ev| {
        let Some(target) = ev
            .current_target()
            .and_then(|t| t.dyn_into::<Element>().ok())
        else {
            return;
        };
        let result = on_click(&target);
        let runner = Closure::once_into_js(move || match result {
            Ok(val) => val,
            Err(err) => js_sys::Promise::reject(&err).into(),
        });
        let _ = runtime::try_invoke("run", &[runner, target.into()]);
    });
    btn
}

#[wasm_bindgen(js_name = renderDeleted)]
pub fn render_deleted(article: JsValue) {
    delete::render_deleted(article);
}

#[wasm_bindgen(js_name = applyDeletions)]
pub fn apply_deletions(seqs: JsValue) {
    delete::apply_deletions(seqs);
}

#[wasm_bindgen(js_name = referenceLabel)]
pub fn reference_label(view: JsValue, msg: JsValue) -> String {
    let reference = or_else_val(dom::get(&msg, "reply_to"), dom::get(&msg, "quote_of"));
    let entries = dom::get(&view, "entries");
    let ref_entry = map_get(&entries, &reference);
    let ref_val = or_else_val(ref_entry, dom::get(&msg, "reference"));
    let text = if ref_val.is_truthy() {
        preview(ref_val)
    } else {
        format!("#{}", js_to_string(&reference))
    };
    let key = if dom::get(&msg, "quote_of").is_truthy() {
        "message.quotePreview"
    } else {
        "message.replyPreview"
    };
    dom::tr(key, &[("text", JsValue::from_str(&text))])
}

#[wasm_bindgen(js_name = preview)]
pub fn preview(msg: JsValue) -> String {
    if str_prop_eq(&msg, "kind", "deleted") || dom::get(&msg, "deleted").is_truthy() {
        return dom::t("message.deleted");
    }
    let author = runtime::invoke("authorDisplay", &[dom::get(&msg, "author")])
        .as_string()
        .unwrap_or_default();
    let body_val = dom::get(&msg, "body");
    let collapsed = if body_val.is_string() {
        let js_body: js_sys::JsString = body_val.unchecked_into();
        let re = js_sys::RegExp::new(r"\s+", "g");
        let replaced = js_body.replace_by_pattern(&re, " ");
        String::from(replaced.slice(0, 90))
    } else {
        String::new()
    };
    let snippet = if !collapsed.is_empty() {
        collapsed
    } else {
        let atts = dom::get(&msg, "attachments");
        let first_name = if !is_nullish(&atts) {
            let first = dom::get(&atts, "0");
            if !is_nullish(&first) {
                dom::get(&first, "name").as_string().unwrap_or_default()
            } else {
                String::new()
            }
        } else {
            String::new()
        };
        if !first_name.is_empty() {
            first_name
        } else {
            dom::tr("message.numbered", &[("number", dom::get(&msg, "seq"))])
        }
    };
    format!("{author}：{snippet}")
}

#[wasm_bindgen(js_name = receiptLabel)]
pub fn receipt_label(count: JsValue) -> String {
    if js_sys::Number::is_safe_integer(&count) && count.as_f64().unwrap_or(0.0) > 0.0 {
        let formatted = runtime::invoke("number", &[count]);
        dom::tr("message.readCount", &[("count", formatted)])
    } else {
        String::new()
    }
}

#[wasm_bindgen(js_name = applyAiReadMark)]
pub fn apply_ai_read_mark(node: JsValue, total: JsValue, ai_count: JsValue) {
    let Ok(element) = node.dyn_into::<Element>() else {
        return;
    };
    let ai_ok =
        js_sys::Number::is_safe_integer(&ai_count) && ai_count.as_f64().unwrap_or(0.0) > 0.0;
    let total_ok = js_sys::Number::is_safe_integer(&total) && total.as_f64().unwrap_or(0.0) > 0.0;
    let show = ai_ok && total_ok;
    set_hidden(&element, !show);
    if show {
        let label = if ai_count.as_f64().unwrap_or(0.0) > 1.0 {
            runtime::invoke(
                "quantity",
                &[JsValue::from_str("message.aiReadCount"), ai_count],
            )
            .as_string()
            .unwrap_or_default()
        } else {
            dom::t("message.aiRead")
        };
        let _ = element.set_attribute("aria-label", &label);
        let _ = element.set_attribute("title", &label);
    } else {
        let _ = element.remove_attribute("aria-label");
        let _ = element.remove_attribute("title");
    }
}

#[wasm_bindgen(js_name = updateBubbleFooter)]
pub fn update_bubble_footer(view: JsValue, msg: JsValue, root: JsValue) {
    let root_el: Option<Element> = if root.is_undefined() {
        runtime::find(&msg_id(&dom::get(&msg, "seq")))
    } else {
        root.dyn_into::<Element>().ok()
    };
    let Some(root_el) = root_el else {
        return;
    };
    if str_prop_eq(&msg, "kind", "deleted") {
        return;
    }
    let Some(bubble) = root_el.query_selector(".bubble").ok().flatten() else {
        return;
    };
    let footer = match bubble.query_selector(".bubble-footer").ok().flatten() {
        Some(existing) => existing,
        None => {
            let created = el("div", "bubble-footer", None);
            let _ = bubble.append_child(&created);
            created
        }
    };
    footer.replace_children_with_node_0();

    let seq = dom::get(&msg, "seq");
    let archive = dom::get(&view, "archive").is_truthy();
    let pinned = !archive && set_has(&dom::get(&view, "pinSeqs"), &seq);
    let bookmarked = !archive && set_has(&dom::get(&view, "bookmarkSeqs"), &seq);
    if pinned || bookmarked {
        let badges = el("span", "post-badges", None);
        if pinned {
            let badge = el("span", "post-badge", None);
            let _ = badge.set_attribute("data-badge", "pin");
            let title = dom::t("message.pinnedBadge");
            let _ = badge.set_attribute("title", &title);
            let _ = badge.set_attribute("aria-label", &title);
            append_icon(&badge, "pin-icon");
            let _ = badges.append_child(&badge);
        }
        if bookmarked {
            let badge = el("span", "post-badge", None);
            let _ = badge.set_attribute("data-badge", "bookmark");
            let title = dom::t("message.bookmarkedBadge");
            let _ = badge.set_attribute("title", &title);
            let _ = badge.set_attribute("aria-label", &title);
            append_icon(&badge, "bookmark-icon");
            let _ = badges.append_child(&badge);
        }
        let _ = footer.append_child(&badges);
    }

    let edited_date = runtime::invoke("parseTimestamp", &[dom::get(&msg, "edited_at")]);
    if edited_date.is_truthy() {
        let edited_label = dom::t("message.edited");
        let mark_el = el("span", "edited-mark", Some(&edited_label));
        let formatted = format_full_date(&edited_date);
        let title = dom::tr(
            "message.editedAt",
            &[("date", JsValue::from_str(&formatted))],
        );
        let _ = mark_el.set_attribute("title", &title);
        let _ = footer.append_child(&mark_el);
    }
}

#[wasm_bindgen(js_name = updateAllBubbleFooters)]
pub fn update_all_bubble_footers(view: JsValue) {
    if !strict_eq(&runtime::read("active"), &view) || !dom::get(&view, "loaded").is_truthy() {
        return;
    }
    let values = map_values(&dom::get(&view, "entries"));
    for msg in values.iter() {
        update_bubble_footer(view.clone(), msg, JsValue::UNDEFINED);
    }
}

#[wasm_bindgen(js_name = patchMessageInPlace)]
pub fn patch_message_in_place(view: JsValue, msg: JsValue) {
    if !strict_eq(&runtime::read("active"), &view) || str_prop_eq(&msg, "kind", "deleted") {
        return;
    }
    let seq = dom::get(&msg, "seq");
    let Some(row) = runtime::find(&msg_id(&seq)) else {
        return;
    };
    let Some(bubble) = row.query_selector(".bubble").ok().flatten() else {
        return;
    };
    if strict_eq(&dom::get(&view, "editingSeq"), &seq) {
        return;
    }
    if let Ok(nodes) = bubble.query_selector_all(":scope > .mentions, :scope > .text") {
        let mut to_remove = Vec::with_capacity(nodes.length() as usize);
        for i in 0..nodes.length() {
            if let Some(n) = nodes.item(i) {
                to_remove.push(n);
            }
        }
        for n in to_remove {
            if let Ok(elem) = n.dyn_into::<Element>() {
                elem.remove();
            }
        }
    }
    let frag_val = runtime::invoke("textWithMentions", std::slice::from_ref(&msg));
    if let Ok(frag) = frag_val.dyn_into::<Node>() {
        let quote = bubble.query_selector(":scope > .quote").ok().flatten();
        let attachments_el = bubble
            .query_selector(":scope > .attachments")
            .ok()
            .flatten();
        let footer = bubble
            .query_selector(":scope > .bubble-footer")
            .ok()
            .flatten();
        let anchor = attachments_el.or(footer);
        if let (Some(quote_el), None) = (quote, anchor.as_ref()) {
            let _ = quote_el.after_with_node_1(&frag);
        } else {
            let _ = bubble.insert_before(&frag, anchor.as_deref());
        }
    }
    update_bubble_footer(view.clone(), msg.clone(), row.into());
    let body = dom::get(&msg, "body");
    let entries = map_values(&dom::get(&view, "entries"));
    for other in entries.iter() {
        let other_ref = dom::get(&other, "reference");
        if !is_nullish(&other_ref) && strict_eq(&dom::get(&other_ref, "seq"), &seq) {
            dom::set(&other_ref, "body", &body);
            if let Some(other_row) = runtime::find(&msg_id(&dom::get(&other, "seq"))) {
                if let Some(q) = other_row.query_selector(".quote").ok().flatten() {
                    let label = reference_label(view.clone(), other);
                    q.set_text_content(Some(&label));
                }
            }
        }
    }
}

#[wasm_bindgen(js_name = closeMessageEditor)]
pub fn close_message_editor(restore_focus: JsValue) {
    editor::close_message_editor(restore_focus);
}

#[wasm_bindgen(js_name = openMessageEditor)]
pub fn open_message_editor(view: JsValue, msg: JsValue) {
    editor::open_message_editor(view, msg);
}

#[wasm_bindgen(js_name = localizePost)]
pub fn localize_post(article: JsValue, msg: JsValue, view: JsValue) {
    let Ok(article_el) = article.dyn_into::<Element>() else {
        return;
    };
    let seq = dom::get(&msg, "seq");
    let seq_str = js_to_string(&seq);
    if let Some(date) = article_el.query_selector("time[datetime]").ok().flatten() {
        let when = js_sys::Date::new(&dom::get(&msg, "created_at"));
        let (clock, full) = format_clock_and_full(&when);
        date.set_text_content(Some(&clock));
        let _ = date.set_attribute("title", &format!("{full} · #{seq_str}"));
    }
    if let Some(deleted) = article_el.query_selector(".deleted-label").ok().flatten() {
        let label = dom::t("message.deleted");
        deleted.set_text_content(Some(&label));
        return;
    }
    if let Some(author) = article_el.query_selector(".author-mention").ok().flatten() {
        let name = author.text_content().unwrap_or_default();
        let label = dom::tr(
            "message.mentionAuthor",
            &[("name", JsValue::from_str(&name))],
        );
        let _ = author.set_attribute("aria-label", &label);
    }
    if let Some(deleted_badge) = article_el
        .query_selector(".author-deleted-badge")
        .ok()
        .flatten()
    {
        let label = dom::t("message.deletedAccount");
        deleted_badge.set_text_content(Some(&label));
    }
    if let Some(menu) = article_el.query_selector(".more").ok().flatten() {
        let key = if runtime::invoke("deletable", &[view.clone(), msg.clone()]).is_truthy() {
            "message.actionsWithDeleteLabel"
        } else {
            "message.actionsLabel"
        };
        let title = dom::tr(key, &[("number", seq.clone())]);
        let _ = menu.set_attribute("title", &title);
        let _ = menu.set_attribute("aria-label", &title);
    }
    if let Some(quote) = article_el.query_selector(".quote").ok().flatten() {
        let label = reference_label(view.clone(), msg.clone());
        quote.set_text_content(Some(&label));
    }
    let receipts = dom::get(&view, "receipts");
    let receipt_val = map_get(&receipts, &seq);
    if let Some(receipt) = article_el.query_selector(".read-count").ok().flatten() {
        let label = receipt_label(receipt_val.clone());
        receipt.set_text_content(Some(&label));
    }
    let total = or_else_val(receipt_val, JsValue::from_f64(0.0));
    let ai_total = or_else_val(
        map_get(&dom::get(&view, "aiReceipts"), &seq),
        JsValue::from_f64(0.0),
    );
    let ai_mark: JsValue = article_el
        .query_selector(".ai-read-mark")
        .ok()
        .flatten()
        .map(Into::into)
        .unwrap_or(JsValue::NULL);
    apply_ai_read_mark(ai_mark, total, ai_total);
    update_bubble_footer(view, msg, article_el.into());
}

#[wasm_bindgen(js_name = populatePost)]
pub fn populate_post(article: JsValue, msg: JsValue, view: JsValue) {
    let Ok(article_el) = article.dyn_into::<Element>() else {
        return;
    };
    let author = dom::get(&msg, "author");
    let author_id = dom::get(&author, "id");
    let me = runtime::read("me");
    let own = strict_eq(&author_id, &dom::get(&me, "id"));
    let author_deleted = dom::get(&author, "deleted").is_truthy();
    let is_deleted = str_prop_eq(&msg, "kind", "deleted");
    let is_text = str_prop_eq(&msg, "kind", "text");
    let archive = dom::get(&view, "archive").is_truthy();
    let seq = dom::get(&msg, "seq");
    let seq_str = js_to_string(&seq);

    toggle_class(&article_el, "deleted-author", author_deleted && !is_deleted);
    article_el.replace_children_with_node_0();

    let line = el("div", "message-line", None);
    let avatar = runtime::invoke(
        "portrait",
        &[
            author_id,
            JsValue::from_bool(archive || author_deleted),
            JsValue::from_bool(author_deleted),
        ],
    );
    let entry = el("div", "entry", None);
    let meta = el("div", "meta", None);
    let created_at = dom::get(&msg, "created_at");
    let when = js_sys::Date::new(&created_at);
    let (clock, full) = format_clock_and_full(&when);
    let date_el = el("time", "", Some(&clock));
    if let Some(time_el) = date_el.dyn_ref::<web_sys::HtmlTimeElement>() {
        time_el.set_date_time(&js_to_string(&created_at));
    }
    let _ = date_el.set_attribute("title", &format!("{full} · #{seq_str}"));
    let id_node = runtime::invoke("handle", std::slice::from_ref(&author));
    let room = dom::get(&view, "room");
    let mentionable = !own
        && !author_deleted
        && is_text
        && runtime::invoke("canWrite", std::slice::from_ref(&room)).is_truthy();
    append_js_node(
        &meta,
        runtime::invoke("nameLabel", std::slice::from_ref(&author)),
    );
    if author_deleted && !is_deleted {
        append_js_node(&meta, runtime::invoke("deletedAccountBadge", &[]));
    }
    if mentionable {
        append_js_node(
            &meta,
            runtime::invoke("authorMentionButton", &[view.clone(), msg.clone(), id_node]),
        );
    } else {
        append_js_node(&meta, id_node);
    }
    let _ = meta.append_child(&date_el);
    let _ = entry.append_child(&meta);
    append_js_node(&line, avatar);
    let _ = line.append_child(&entry);
    let _ = article_el.append_child(&line);

    if is_deleted {
        render_deleted(article_el.into());
        return;
    }

    let removable = runtime::invoke("deletable", &[view.clone(), msg.clone()]).is_truthy();
    toggle_class(&article_el, "deletable", removable);

    // The action hitbox belongs to the bubble, not to the (often wider)
    // author or reaction row. Keep its distance identical in a visual run.
    let contents = el("div", "bubble-line", None);
    if !archive {
        let view_for_menu = view.clone();
        let msg_for_menu = msg.clone();
        let more = action_button("", "more", move |btn| {
            runtime::try_invoke(
                "actionMenu",
                &[
                    view_for_menu.clone(),
                    msg_for_menu.clone(),
                    btn.clone().into(),
                ],
            )
        });
        let key = if removable {
            "message.actionsWithDeleteLabel"
        } else {
            "message.actionsLabel"
        };
        let actions_label = dom::tr(key, &[("number", seq.clone())]);
        let _ = more.set_attribute("aria-label", &actions_label);
        let _ = more.set_attribute("aria-expanded", "false");
        let _ = more.set_attribute("aria-controls", &format!("actions-{seq_str}"));
        more.set_title(&actions_label);
        append_icon(more.as_ref(), "more-icon");
        let actions = el("div", "post-actions", None);
        let _ = actions.append_child(&more);
        let _ = contents.append_child(&actions);
    }

    if own && is_text {
        let stamp = el("div", "delivery", None);
        if !archive {
            let read_line = el("span", "read-line", None);
            let ai_mark = el("span", "ai-read-mark", None);
            let _ = ai_mark.set_attribute("role", "img");
            append_icon(&ai_mark, "ai-read-icon");
            let total = or_else_val(
                map_get(&dom::get(&view, "receipts"), &seq),
                JsValue::from_f64(0.0),
            );
            let ai_total = or_else_val(
                map_get(&dom::get(&view, "aiReceipts"), &seq),
                JsValue::from_f64(0.0),
            );
            apply_ai_read_mark(ai_mark.clone().into(), total.clone(), ai_total);
            let read_count = el("span", "read-count", Some(&receipt_label(total)));
            let _ = read_line.append_child(&ai_mark);
            let _ = read_line.append_child(&read_count);
            let _ = stamp.append_child(&read_line);
        }
        let _ = stamp.append_child(&date_el);
        let _ = contents.append_child(&stamp);
    }

    let bubble = el("div", "bubble", None);
    let reference = or_else_val(dom::get(&msg, "reply_to"), dom::get(&msg, "quote_of"));
    if reference.is_truthy() {
        let quote_cls = if dom::get(&msg, "quote_of").is_truthy() {
            "quote explicit"
        } else {
            "quote"
        };
        let label = reference_label(view.clone(), msg.clone());
        let ref_for_click = reference.clone();
        let room_for_click = room.clone();
        let archive_val = dom::get(&view, "archive");
        let quote = action_button(&label, quote_cls, move |_| {
            if runtime::find(&msg_id(&ref_for_click)).is_none() {
                let opts = runtime::obj(&[("archive", archive_val.clone())]);
                runtime::try_invoke(
                    "openRoom",
                    &[room_for_click.clone(), ref_for_click.clone(), opts],
                )
            } else {
                runtime::try_invoke("focusPost", std::slice::from_ref(&ref_for_click))
            }
        });
        let _ = bubble.append_child(&quote);
    }
    append_js_node(
        &bubble,
        runtime::invoke("textWithMentions", std::slice::from_ref(&msg)),
    );
    let atts = dom::get(&msg, "attachments");
    if !is_nullish(&atts) && dom::get(&atts, "length").as_f64().unwrap_or(0.0) > 0.0 {
        append_js_node(
            &bubble,
            runtime::invoke("attachments", &[view.clone(), atts, seq]),
        );
    }
    let _ = bubble.append_child(&el("div", "bubble-footer", None));
    let _ = contents.prepend_with_node_1(&bubble);
    let _ = entry.append_child(&contents);
    update_bubble_footer(view.clone(), msg.clone(), article_el.clone().into());
    if !archive {
        let _ = entry.append_child(&el("div", "reactions", None));
        let _ = runtime::invoke("updateReactions", &[view, msg, article_el.into()]);
    }
}

#[wasm_bindgen(js_name = updatePostGroups)]
pub fn update_post_groups() {
    // Keep each sequence as a separate message and interaction target.
    // A date divider, deletion or non-text entry breaks a visual run.
    let messages = runtime::id("messages");
    let children = messages.children();
    let mut previous: Option<Element> = None;
    for i in 0..children.length() {
        let Some(row) = children.item(i) else {
            continue;
        };
        let author = row
            .get_attribute("data-group-author")
            .filter(|s| !s.is_empty());
        let prev_author = previous
            .as_ref()
            .and_then(|p| p.get_attribute("data-group-author"));
        let joins = author.is_some() && author == prev_author;
        if row.matches("article").unwrap_or(false) {
            toggle_class(&row, "continued", joins);
            if let Some(mention) = row.query_selector(".author-mention").ok().flatten() {
                if let Some(html) = mention.dyn_ref::<HtmlElement>() {
                    html.set_tab_index(if joins { -1 } else { 0 });
                }
            }
        }
        if let Some(prev) = previous.as_ref() {
            if prev.matches("article").unwrap_or(false) {
                toggle_class(prev, "continues", joins);
            }
        }
        previous = Some(row);
    }
    if let Some(prev) = previous {
        let _ = prev.class_list().remove_1("continues");
    }
}
