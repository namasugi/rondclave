use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::future_to_promise;

use crate::reads::{
    find_room, is_active, is_safe_integer, map_get, map_values_array, map_values_vec, me_id,
    nullish_num, set_add, set_delete, set_has, strict_eq, to_js_number, window::render_window,
};
use crate::{dom, runtime};

#[wasm_bindgen(js_name = loadRoomBookmarkIds)]
pub fn load_room_bookmark_ids(view: JsValue) -> js_sys::Promise {
    future_to_promise(async move {
        if !view.is_truthy() || dom::get(&view, "archive").is_truthy() || !is_active(&view) {
            return Ok(JsValue::UNDEFINED);
        }
        let payload = runtime::obj(&[
            ("room_id", dom::get(&view, "id")),
            ("ids_only", JsValue::TRUE),
        ]);
        if let Ok(res) =
            runtime::request("api", &[JsValue::from_str("chat_bookmarks"), payload]).await
        {
            let seqs = dom::get(&res, "seqs");
            if is_active(&view) && js_sys::Array::is_array(&seqs) {
                let set = js_sys::Set::new(&seqs);
                dom::set(&view, "bookmarkSeqs", set.as_ref());
                let _ = runtime::invoke("updateAllBubbleFooters", &[view]);
            }
        }
        Ok(JsValue::UNDEFINED)
    })
}

#[wasm_bindgen(js_name = loadRoomPinIds)]
pub fn load_room_pin_ids(view: JsValue) -> js_sys::Promise {
    future_to_promise(async move {
        if !view.is_truthy() || dom::get(&view, "archive").is_truthy() || !is_active(&view) {
            return Ok(JsValue::UNDEFINED);
        }
        let pinned_count = to_js_number(&dom::get(&dom::get(&view, "room"), "pinned_count"));
        if pinned_count.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) {
            let empty = js_sys::Set::new(&JsValue::UNDEFINED);
            dom::set(&view, "pinSeqs", empty.as_ref());
            let _ = runtime::invoke("updateAllBubbleFooters", &[view]);
            return Ok(JsValue::UNDEFINED);
        }
        let payload = runtime::obj(&[
            ("room_id", dom::get(&view, "id")),
            ("limit", JsValue::from_f64(50.0)),
        ]);
        if let Ok(res) =
            runtime::request("api", &[JsValue::from_str("chat_pinned_messages"), payload]).await
        {
            let messages = dom::get(&res, "messages");
            if is_active(&view) {
                if let Some(arr) = messages.dyn_ref::<js_sys::Array>() {
                    let seqs = js_sys::Array::new_with_length(arr.length());
                    for i in 0..arr.length() {
                        seqs.set(i, dom::get(&arr.get(i), "seq"));
                    }
                    let set = js_sys::Set::new(seqs.as_ref());
                    dom::set(&view, "pinSeqs", set.as_ref());
                    let _ = runtime::invoke("updateAllBubbleFooters", &[view]);
                }
            }
        }
        Ok(JsValue::UNDEFINED)
    })
}

#[wasm_bindgen(js_name = toggleBookmark)]
pub fn toggle_bookmark(view: JsValue, msg: JsValue, trigger: JsValue) -> js_sys::Promise {
    future_to_promise(async move {
        if !view.is_truthy()
            || dom::get(&view, "archive").is_truthy()
            || !is_active(&view)
            || dom::get(&msg, "kind").as_string().as_deref() != Some("text")
        {
            return Ok(JsValue::UNDEFINED);
        }
        let seq = dom::get(&msg, "seq");
        let next = !set_has(&dom::get(&view, "bookmarkSeqs"), &seq);
        let payload = runtime::obj(&[
            ("seq", seq.clone()),
            ("bookmarked", JsValue::from_bool(next)),
        ]);
        let res = runtime::request("api", &[JsValue::from_str("chat_bookmark"), payload]).await?;
        if !is_active(&view) {
            return Ok(JsValue::UNDEFINED);
        }
        let bookmarked = dom::get(&res, "bookmarked").is_truthy();
        let bookmark_seqs = dom::get(&view, "bookmarkSeqs");
        if bookmarked {
            set_add(&bookmark_seqs, &seq);
        } else {
            set_delete(&bookmark_seqs, &seq);
        }
        let _ = runtime::invoke("updateBubbleFooter", &[view, msg]);
        if let Some(trigger_el) = trigger.dyn_ref::<web_sys::Element>() {
            if trigger_el.is_connected() {
                let _ = trigger_el
                    .set_attribute("aria-pressed", if bookmarked { "true" } else { "false" });
                let _ = runtime::invoke("closeActions", &[JsValue::TRUE]);
            }
        }
        Ok(JsValue::UNDEFINED)
    })
}

#[wasm_bindgen(js_name = togglePin)]
pub fn toggle_pin(view: JsValue, msg: JsValue, next: JsValue, trigger: JsValue) -> js_sys::Promise {
    future_to_promise(async move {
        let room = dom::get(&view, "room");
        if !view.is_truthy()
            || dom::get(&view, "archive").is_truthy()
            || !is_active(&view)
            || !runtime::invoke("canPin", std::slice::from_ref(&room)).is_truthy()
        {
            return Ok(JsValue::UNDEFINED);
        }
        let seq = dom::get(&msg, "seq");
        let pin_seqs = dom::get(&view, "pinSeqs");
        let was_pinned = set_has(&pin_seqs, &seq);
        let start_count = dom::get(&room, "pinned_count");
        let room_id = dom::get(&view, "id");
        let payload = runtime::obj(&[
            ("room_id", room_id.clone()),
            ("seq", seq.clone()),
            ("pinned", next),
        ]);
        let res =
            runtime::request("api", &[JsValue::from_str("chat_pin_message"), payload]).await?;
        if !is_active(&view) {
            return Ok(JsValue::UNDEFINED);
        }
        let pinned = dom::get(&res, "pinned").is_truthy();
        let pin_seqs = dom::get(&view, "pinSeqs");
        if pinned {
            set_add(&pin_seqs, &seq);
        } else {
            set_delete(&pin_seqs, &seq);
        }
        let found = map_get(&dom::get(&view, "entries"), &seq);
        let entry = if found.is_truthy() { found } else { msg };
        let _ = runtime::invoke("updateBubbleFooter", &[view, entry]);

        let res_count = dom::get(&res, "pinned_count");
        let next_count = if is_safe_integer(&res_count) {
            res_count
        } else if strict_eq(&dom::get(&room, "pinned_count"), &start_count) {
            let base = nullish_num(&start_count, 0.0);
            let delta = if pinned == was_pinned {
                0.0
            } else if pinned {
                1.0
            } else {
                -1.0
            };
            JsValue::from_f64((base + delta).max(0.0))
        } else {
            dom::get(&room, "pinned_count")
        };
        dom::set(&room, "pinned_count", &next_count);
        if let Some(listed) = find_room(&room_id) {
            dom::set(&listed, "pinned_count", &next_count);
        }
        dom::call(&runtime::read("chatShell"), "setPinnedCount", &[next_count]);
        if dom::get(&runtime::read("roomInfo"), "visible").is_truthy() {
            runtime::request("loadRoomPins", &[JsValue::FALSE]).await?;
        }
        if let Some(trigger_el) = trigger.dyn_ref::<web_sys::Element>() {
            if trigger_el.closest(".action-menu").ok().flatten().is_some() {
                let _ = runtime::invoke("closeActions", &[JsValue::TRUE]);
            }
        }
        Ok(JsValue::UNDEFINED)
    })
}

#[wasm_bindgen(js_name = markUnreadFromHere)]
pub fn mark_unread_from_here(view: JsValue, msg: JsValue, trigger: JsValue) -> js_sys::Promise {
    future_to_promise(async move {
        if !view.is_truthy()
            || dom::get(&view, "archive").is_truthy()
            || !is_active(&view)
            || dom::get(&msg, "kind").as_string().as_deref() == Some("deleted")
        {
            return Ok(JsValue::UNDEFINED);
        }
        let feed = runtime::id("feed");
        let top = feed.get_bounding_client_rect().top();
        let mut anchor_id: Option<String> = None;
        let mut anchor_top: Option<f64> = None;
        if let Ok(articles) = dom::document().query_selector_all("#messages article") {
            for i in 0..articles.length() {
                if let Some(node) = articles.get(i) {
                    if let Some(el) = node.dyn_ref::<web_sys::Element>() {
                        let rect = el.get_bounding_client_rect();
                        if rect.bottom() > top {
                            anchor_id = Some(el.id());
                            anchor_top = Some(rect.top());
                            break;
                        }
                    }
                }
            }
        }

        let room_id = dom::get(&view, "id");
        let seq = dom::get(&msg, "seq");
        let payload = runtime::obj(&[
            ("room_id", room_id.clone()),
            ("unread_from_seq", seq.clone()),
        ]);
        runtime::request("api", &[JsValue::from_str("owner_mark"), payload]).await?;
        if !is_active(&view) {
            return Ok(JsValue::UNDEFINED);
        }

        let seq_num = to_js_number(&seq);
        dom::set(&view, "manualUnread", &JsValue::TRUE);
        dom::set(&view, "unreadFirstSeq", &seq);
        let prev_marked = to_js_number(&dom::get(&view, "marked"));
        dom::set(
            &view,
            "marked",
            &JsValue::from_f64(prev_marked.min(seq_num - 1.0)),
        );

        if let Some(room) = find_room(&room_id) {
            dom::set(&room, "read_seq", &JsValue::from_f64(seq_num - 1.0));
            let my_id = me_id();
            let mut count: f64 = 0.0;
            for m in map_values_vec(&dom::get(&view, "entries")) {
                let author_id = dom::get(&dom::get(&m, "author"), "id");
                if to_js_number(&dom::get(&m, "seq")) >= seq_num
                    && !strict_eq(&author_id, &my_id)
                    && dom::get(&m, "kind").as_string().as_deref() != Some("deleted")
                {
                    count += 1.0;
                }
            }
            if count > 0.0 || dom::get(&room, "unread").as_f64() == Some(0.0) {
                dom::set(&room, "unread", &JsValue::from_f64(count));
            }
            let _ = runtime::invoke("drawRooms", &[]);
        }

        if dom::get(&view, "loaded").is_truthy() {
            let items = map_values_array(&dom::get(&view, "entries"));
            render_window(view, items);
            if let (Some(id), Some(prev_top)) = (anchor_id, anchor_top) {
                if let Some(next_anchor) = runtime::find(&id) {
                    let delta = next_anchor.get_bounding_client_rect().top() - prev_top;
                    let scroll_top = to_js_number(&dom::get(feed.as_ref(), "scrollTop"));
                    dom::set(
                        feed.as_ref(),
                        "scrollTop",
                        &JsValue::from_f64(scroll_top + delta),
                    );
                }
            }
        }

        if let Some(trigger_el) = trigger.dyn_ref::<web_sys::Element>() {
            if trigger_el.is_connected() {
                let _ = runtime::invoke("closeActions", &[JsValue::TRUE]);
            }
        }
        let _ = runtime::invoke(
            "notice",
            &[JsValue::from_str(&dom::t("message.markedUnread"))],
        );
        Ok(JsValue::UNDEFINED)
    })
}
