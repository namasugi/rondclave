use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlElement};

use crate::{dom, runtime};

use super::{
    el, focus_prevent_scroll, is_nullish, js_number_from_str, map_delete, map_get, map_values,
    msg_id, or_else_val, set_delete, set_has, str_prop_eq, strict_eq,
};

pub(super) fn render_deleted(article: JsValue) {
    let Ok(article_el) = article.dyn_into::<Element>() else {
        return;
    };
    let id = article_el.id();
    let seq_num = id.get(4..).map(js_number_from_str).unwrap_or(f64::NAN);
    let active = runtime::read("active");
    if !is_nullish(&active)
        && strict_eq(
            &dom::get(&active, "editingSeq"),
            &JsValue::from_f64(seq_num),
        )
    {
        dom::set(&active, "editingSeq", &JsValue::UNDEFINED);
    }
    let _ = article_el.class_list().remove_1("editing");
    let Some(meta) = article_el.query_selector(".meta").ok().flatten() else {
        return;
    };
    if let Some(mention) = meta.query_selector(".author-mention").ok().flatten() {
        if let Some(first_child) = mention.first_element_child() {
            let _ = mention.replace_with_with_node_1(&first_child);
        }
    }
    if let Some(date) = article_el.query_selector(".delivery time").ok().flatten() {
        let _ = meta.append_child(&date);
    }
    if let Ok(actions) = article_el.query_selector_all(".post-actions, .action-menu") {
        let mut to_remove = Vec::with_capacity(actions.length() as usize);
        for i in 0..actions.length() {
            if let Some(n) = actions.item(i) {
                to_remove.push(n);
            }
        }
        for n in to_remove {
            if let Ok(elem) = n.dyn_into::<Element>() {
                elem.remove();
            }
        }
    }
    let _ = article_el.remove_attribute("data-group-author");
    let _ = article_el
        .class_list()
        .remove_2("deletable", "deleted-author");
    if let Some(badge) = meta.query_selector(".author-deleted-badge").ok().flatten() {
        badge.remove();
    }
    let _ = article_el.class_list().add_1("deleted");
    if let Some(entry) = article_el.query_selector(".entry").ok().flatten() {
        let label = dom::t("message.deleted");
        let p = el("p", "deleted-label", Some(&label));
        entry.replace_children_with_node_2(&meta, &p);
    }
}

fn remove_matching_hits(container: &Element, seqs: &JsValue) {
    let children = container.children();
    let mut to_remove = Vec::new();
    for i in 0..children.length() {
        if let Some(hit) = children.item(i) {
            let Some(seq_attr) = hit.get_attribute("data-seq") else {
                continue;
            };
            let seq_val = JsValue::from_f64(js_number_from_str(&seq_attr));
            if set_has(seqs, &seq_val) {
                to_remove.push(hit);
            }
        }
    }
    for hit in to_remove {
        hit.remove();
    }
}

pub(super) fn apply_deletions(seqs: JsValue) {
    let size = dom::get(&seqs, "size").as_f64().unwrap_or(0.0);
    if size == 0.0 {
        return;
    }
    let _ = dom::call(
        &runtime::read("postDeletion"),
        "reconcile",
        std::slice::from_ref(&seqs),
    );

    let seq_arr = js_sys::Array::from(&seqs);
    let active = runtime::read("active");
    let active_entries = dom::get(&active, "entries");
    let mut should_drop = seq_arr.iter().any(|seq| {
        let entry = map_get(&active_entries, &seq);
        !is_nullish(&entry) && str_prop_eq(&entry, "kind", "text")
    });
    if !should_drop {
        should_drop = map_values(&runtime::read("pageCache")).iter().any(|page| {
            let page_seqs = dom::get(&page, "seqs");
            if is_nullish(&page_seqs) {
                return false;
            }
            js_sys::Array::from(&page_seqs)
                .iter()
                .any(|seq| set_has(&seqs, &seq))
        });
    }
    if !should_drop {
        should_drop = map_values(&runtime::read("thumbCache"))
            .iter()
            .any(|file| set_has(&seqs, &dom::get(&file, "seq")));
    }
    if !should_drop {
        should_drop = map_values(&runtime::read("fullFileCache"))
            .iter()
            .any(|file| set_has(&seqs, &dom::get(&file, "seq")));
    }
    if should_drop {
        let _ = runtime::invoke("dropCache", &[]);
    }

    let view = active;
    if view.is_truthy() {
        let mut pin_changed = false;
        let bookmark_seqs = dom::get(&view, "bookmarkSeqs");
        let pin_seqs = dom::get(&view, "pinSeqs");
        for seq in seq_arr.iter() {
            let _ = set_delete(&bookmark_seqs, &seq);
            if set_delete(&pin_seqs, &seq) {
                pin_changed = true;
            }
        }
        if pin_changed && dom::get(&runtime::read("roomInfo"), "visible").is_truthy() {
            let _ = runtime::try_invoke("loadRoomPins", &[]);
        }
    }

    let results = runtime::id("results");
    let previous = results.child_element_count();
    remove_matching_hits(&results, &seqs);
    let current = results.child_element_count();
    if previous != current {
        let _ = runtime::invoke(
            "searchCount",
            &[
                JsValue::from_f64(current as f64),
                JsValue::from_bool(results.has_attribute("data-more")),
            ],
        );
    }
    remove_matching_hits(&runtime::id("bookmarks-list"), &seqs);
    remove_matching_hits(&runtime::id("mentions-list"), &seqs);

    let view_draft = dom::get(&view, "draft");
    for draft in map_values(&runtime::read("drafts")).iter() {
        let ref_obj = or_else_val(dom::get(&draft, "reply"), dom::get(&draft, "quote"));
        let ref_seq = if is_nullish(&ref_obj) {
            JsValue::UNDEFINED
        } else {
            dom::get(&ref_obj, "seq")
        };
        if !set_has(&seqs, &ref_seq) {
            continue;
        }
        dom::set(&draft, "reply", &JsValue::NULL);
        dom::set(&draft, "quote", &JsValue::NULL);
        if view.is_truthy() && strict_eq(&view_draft, &draft) {
            let _ = runtime::invoke("updateComposer", &[]);
            let _ = runtime::invoke(
                "notice",
                &[JsValue::from_str(&dom::t("message.referenceDeleted"))],
            );
        }
    }

    if !view.is_truthy() || !dom::get(&view, "loaded").is_truthy() {
        return;
    }

    let entries = dom::get(&view, "entries");
    let preview_seq = dom::get(&view, "previewSeq");
    let mut needs_dom_update = set_has(&seqs, &preview_seq);
    if !needs_dom_update {
        for seq in seq_arr.iter() {
            let msg = map_get(&entries, &seq);
            if msg.is_truthy() && !str_prop_eq(&msg, "kind", "deleted") {
                needs_dom_update = true;
                break;
            }
        }
    }
    if !needs_dom_update {
        for msg in map_values(&entries).iter() {
            let r = dom::get(&msg, "reference");
            if r.is_truthy()
                && !dom::get(&r, "deleted").is_truthy()
                && set_has(&seqs, &dom::get(&r, "seq"))
            {
                needs_dom_update = true;
                break;
            }
        }
    }
    if !needs_dom_update {
        return;
    }

    let feed = runtime::id("feed");
    let top = feed.get_bounding_client_rect().top();
    let mut anchor: Option<Element> = None;
    let mut anchor_y: f64 = 0.0;
    if let Ok(articles) = dom::document().query_selector_all("#messages article") {
        for i in 0..articles.length() {
            if let Some(node) = articles.item(i) {
                if let Ok(row) = node.dyn_into::<Element>() {
                    let rect = row.get_bounding_client_rect();
                    if rect.bottom() > top {
                        anchor_y = rect.top();
                        anchor = Some(row);
                        break;
                    }
                }
            }
        }
    }

    if set_has(&seqs, &preview_seq) {
        let media = dom::get(&js_sys::global(), "RondclaveMedia");
        if !is_nullish(&media) {
            let _ = dom::call(&media, "close", &[]);
        }
    }

    let doc = dom::document();
    let thumbnails = dom::get(&view, "thumbnails");
    let visible_thumbnails = runtime::read("visibleThumbnails");
    let receipts = dom::get(&view, "receipts");
    let ai_receipts = dom::get(&view, "aiReceipts");

    let mut changed = false;
    for seq in seq_arr.iter() {
        let msg = map_get(&entries, &seq);
        if !msg.is_truthy() || str_prop_eq(&msg, "kind", "deleted") {
            continue;
        }
        let Some(row) = runtime::find(&msg_id(&seq)) else {
            continue;
        };
        let swipe = runtime::read("swipe");
        if !is_nullish(&swipe) && strict_eq(&dom::get(&swipe, "row"), &row) {
            let _ = runtime::invoke("dismissSwipe", &[]);
        }
        let _ = runtime::invoke("closeEmojiDialog", &[view.clone(), seq.clone()]);
        let focused = doc
            .active_element()
            .map(|ae| row.contains(Some(&ae)))
            .unwrap_or(false);

        let atts = dom::get(&msg, "attachments");
        if !is_nullish(&atts) {
            for file in js_sys::Array::from(&atts).iter() {
                let file_id = dom::get(&file, "id");
                let record = map_get(&thumbnails, &file_id);
                if !record.is_truthy() {
                    continue;
                }
                let _ = dom::call(
                    &visible_thumbnails,
                    "unobserve",
                    &[dom::get(&record, "button")],
                );
                let _ = runtime::invoke("release", &[dom::get(&record, "url")]);
                map_delete(&thumbnails, &file_id);
            }
        }

        let patch = runtime::obj(&[
            ("kind", JsValue::from_str("deleted")),
            ("body", JsValue::from_str("")),
            ("edited_at", JsValue::NULL),
            ("reply_to", JsValue::NULL),
            ("quote_of", JsValue::NULL),
            ("reference", JsValue::NULL),
            ("mentions", js_sys::Array::new().into()),
            ("reactions", js_sys::Array::new().into()),
            ("attachments", js_sys::Array::new().into()),
        ]);
        let _ = js_sys::Object::assign(
            &msg.unchecked_into::<js_sys::Object>(),
            &patch.unchecked_into::<js_sys::Object>(),
        );
        map_delete(&receipts, &seq);
        map_delete(&ai_receipts, &seq);
        render_deleted(row.clone().into());
        changed = true;
        if focused {
            if let Some(html) = row.dyn_ref::<HtmlElement>() {
                html.set_tab_index(-1);
            }
            focus_prevent_scroll(&row);
        }
    }

    let ref_patch = runtime::obj(&[
        ("deleted", JsValue::TRUE),
        ("body", JsValue::from_str("")),
        ("truncated", JsValue::FALSE),
    ]);
    for msg in map_values(&entries).iter() {
        let r = dom::get(&msg, "reference");
        let ref_seq = if is_nullish(&r) {
            JsValue::UNDEFINED
        } else {
            dom::get(&r, "seq")
        };
        if !set_has(&seqs, &ref_seq) {
            continue;
        }
        let _ = js_sys::Object::assign(
            &r.unchecked_into::<js_sys::Object>(),
            &ref_patch.clone().unchecked_into::<js_sys::Object>(),
        );
        if let Some(row) = runtime::find(&msg_id(&dom::get(&msg, "seq"))) {
            if let Some(q) = row.query_selector(".quote").ok().flatten() {
                let label = super::reference_label(view.clone(), msg);
                q.set_text_content(Some(&label));
            }
        }
    }

    if changed {
        super::update_post_groups();
    }
    if let Some(anchor_el) = anchor {
        if !dom::get(&view, "following").is_truthy() {
            let delta = anchor_el.get_bounding_client_rect().top() - anchor_y;
            let feed_js: &JsValue = feed.as_ref();
            let current = dom::get(feed_js, "scrollTop").as_f64().unwrap_or(0.0);
            dom::set(feed_js, "scrollTop", &JsValue::from_f64(current + delta));
        }
    }
}
