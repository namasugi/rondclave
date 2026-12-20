use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::future_to_promise;
use web_sys::VisibilityState;

use crate::reads::{
    at_bottom, clear_timeout, find_room, is_active, is_safe_integer, js_str, map_get, map_has,
    map_set, map_values_array, map_values_vec, me_id, set_hidden, set_timeout, strict_eq,
    to_js_number, window::render_window, HANDLERS,
};
use crate::{dom, runtime};

#[wasm_bindgen(js_name = scheduleReads)]
pub fn schedule_reads() {
    let view = runtime::read("active");
    if !view.is_truthy() || dom::get(&view, "archive").is_truthy() {
        return;
    }
    let prev_timer = dom::get(&view, "readTimer");
    if let Some(id) = prev_timer.as_f64() {
        clear_timeout(id);
    }
    HANDLERS.with(|cell| {
        let mut handlers = cell.borrow_mut();
        if let Some(id) = handlers.read_timer.take() {
            clear_timeout(id);
        }
        let cb = handlers.read_timeout_cb.get_or_insert_with(|| {
            Closure::wrap(Box::new(|| {
                let current = runtime::read("active");
                if current.is_truthy() && !dom::get(&current, "archive").is_truthy() {
                    let _ = sync_reads(current);
                }
            }) as Box<dyn FnMut()>)
        });
        if let Some(id) = set_timeout(cb.as_ref().unchecked_ref(), 250) {
            handlers.read_timer = Some(id);
            dom::set(&view, "readTimer", &JsValue::from_f64(id));
        }
    });
}

#[wasm_bindgen(js_name = exposedPosts)]
pub fn exposed_posts(view: JsValue) -> js_sys::Array {
    let seqs = js_sys::Array::new();
    let doc = dom::document();
    let feed = runtime::id("feed").get_bounding_client_rect();
    let header_bottom = doc
        .query_selector("#room > .pane-header")
        .ok()
        .flatten()
        .map(|el| el.get_bounding_client_rect().bottom())
        .unwrap_or(0.0);
    let top = feed.top().max(header_bottom);
    let inner_height = web_sys::window()
        .and_then(|w| w.inner_height().ok())
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let bottom = feed.bottom().min(inner_height);
    if bottom <= top {
        return seqs;
    }

    let entries = dom::get(&view, "entries");
    let receipts = dom::get(&view, "receipts");
    for msg in map_values_vec(&entries) {
        if dom::get(&msg, "kind").as_string().as_deref() != Some("text") {
            continue;
        }
        let seq = dom::get(&msg, "seq");
        if map_get(&receipts, &seq).is_null() {
            continue;
        }
        let Some(row) = runtime::find(&format!("msg-{}", js_str(&seq))) else {
            continue;
        };
        let Ok(Some(bubble)) = row.query_selector(".bubble") else {
            continue;
        };
        let rect = bubble.get_bounding_client_rect();
        let start = rect.top().max(top);
        let end = rect.bottom().min(bottom);
        // A sliver behind the floating header isn't a view. For a tall post
        // use the available viewport, rather than requiring the entire body.
        if end - start < rect.height().min(bottom - top) / 2.0 {
            continue;
        }
        let x = (rect.left() + rect.width() / 2.0) as f32;
        let y = ((start + end) / 2.0) as f32;
        let hit = doc.element_from_point(x, y);
        if let Some(hit_el) = hit {
            if bubble.contains(Some(&hit_el)) {
                seqs.push(&seq);
            }
        }
    }
    seqs
}

fn any_open_dialog() -> bool {
    dom::document()
        .query_selector("dialog[open]")
        .ok()
        .flatten()
        .is_some()
}

fn is_dialog_open(global_name: &str) -> bool {
    dom::get(&runtime::read(global_name), "open").is_truthy()
}

#[wasm_bindgen(js_name = syncReads)]
pub fn sync_reads(view: JsValue) -> js_sys::Promise {
    future_to_promise(async move {
        if !is_active(&view)
            || dom::get(&view, "archive").is_truthy()
            || !dom::get(&view, "loaded").is_truthy()
            || !runtime::invoke("visible", &[]).is_truthy()
            || dom::document().visibility_state() != VisibilityState::Visible
            || dom::call(&runtime::read("chatShell"), "page", &[])
                .as_string()
                .as_deref()
                != Some("room")
            || dom::get(&runtime::read("roomInfo"), "visible").is_truthy()
            || any_open_dialog()
        {
            return Ok(JsValue::UNDEFINED);
        }
        if dom::get(&view, "reading").is_truthy() {
            dom::set(&view, "checkAgain", &JsValue::TRUE);
            return Ok(JsValue::UNDEFINED);
        }

        let receipts = dom::get(&view, "receipts");
        let exposed = exposed_posts(view.clone());
        let seqs = js_sys::Array::new();
        for i in 0..exposed.length() {
            let seq = exposed.get(i);
            if !map_has(&receipts, &seq) {
                seqs.push(&seq);
            }
        }
        if seqs.length() == 0 {
            return Ok(JsValue::UNDEFINED);
        }

        dom::set(&view, "reading", &JsValue::TRUE);
        let result = sync_reads_inner(&view, &seqs).await;
        let _ = result; // Supplemental: retry only on next visibility, layout, or live check.

        dom::set(&view, "reading", &JsValue::FALSE);
        if is_active(&view) && dom::get(&view, "checkAgain").is_truthy() {
            dom::set(&view, "checkAgain", &JsValue::FALSE);
            schedule_reads();
        }
        Ok(JsValue::UNDEFINED)
    })
}

async fn sync_reads_inner(view: &JsValue, seqs: &js_sys::Array) -> Result<(), JsValue> {
    let room_id = dom::get(view, "id");
    let use_ai = runtime::read("aiSeenSupported").is_truthy();
    let viewer = runtime::invoke("viewer", &[]);
    let first_payload = if use_ai {
        runtime::obj(&[
            ("room_id", room_id.clone()),
            ("cache", viewer),
            ("seqs", seqs.clone().into()),
            ("include_ai", JsValue::TRUE),
        ])
    } else {
        runtime::obj(&[
            ("room_id", room_id.clone()),
            ("cache", viewer),
            ("seqs", seqs.clone().into()),
        ])
    };
    let res = match runtime::request("api", &[JsValue::from_str("chat_seen"), first_payload]).await
    {
        Ok(res) => res,
        Err(err) => {
            if !use_ai || dom::get(&err, "code").as_string().as_deref() != Some("INVALID_INPUT") {
                return Err(err);
            }
            runtime::write("aiSeenSupported", &JsValue::FALSE);
            let retry_payload = runtime::obj(&[
                ("room_id", room_id),
                ("cache", runtime::invoke("viewer", &[])),
                ("seqs", seqs.clone().into()),
            ]);
            runtime::request("api", &[JsValue::from_str("chat_seen"), retry_payload]).await?
        }
    };

    if !is_active(view) {
        return Ok(());
    }

    let counts = dom::get(&res, "counts");
    let ai_counts = dom::get(&res, "ai_counts");
    let entries = dom::get(view, "entries");
    let receipts = dom::get(view, "receipts");
    let ai_receipts = dom::get(view, "aiReceipts");
    let my_id = me_id();

    for i in 0..seqs.length() {
        let seq = seqs.get(i);
        let msg = map_get(&entries, &seq);
        if dom::get(&msg, "kind").as_string().as_deref() != Some("text") {
            continue;
        }
        let author_id = dom::get(&dom::get(&msg, "author"), "id");
        if !strict_eq(&author_id, &my_id) {
            map_set(&receipts, &seq, &JsValue::NULL);
            continue;
        }
        let seq_str = js_str(&seq);
        let row = runtime::find(&format!("msg-{seq_str}"));
        let label = row
            .as_ref()
            .and_then(|r| r.query_selector(".read-count").ok().flatten());
        let n = dom::get(&counts, &seq_str);
        let ai_n = dom::get(&ai_counts, &seq_str);
        let total = if is_safe_integer(&n) {
            let v = n.as_f64().unwrap_or(0.0);
            if v > 0.0 {
                v
            } else {
                0.0
            }
        } else {
            0.0
        };
        let ai_total = if is_safe_integer(&ai_n) {
            let v = ai_n.as_f64().unwrap_or(0.0);
            if v > 0.0 {
                v
            } else {
                0.0
            }
        } else {
            0.0
        };
        let text = runtime::invoke("receiptLabel", &[JsValue::from_f64(total)]);
        map_set(&receipts, &seq, &JsValue::from_f64(total));
        if ai_receipts.is_truthy() {
            map_set(&ai_receipts, &seq, &JsValue::from_f64(ai_total));
        }
        if let Some(label_el) = label {
            let text_str = js_str(&text);
            if label_el.text_content().as_deref() != Some(text_str.as_str()) {
                label_el.set_text_content(Some(&text_str));
            }
        }
        let ai_mark = row
            .as_ref()
            .and_then(|r| r.query_selector(".ai-read-mark").ok().flatten())
            .map(JsValue::from)
            .unwrap_or(JsValue::UNDEFINED);
        let _ = runtime::invoke(
            "applyAiReadMark",
            &[
                ai_mark,
                JsValue::from_f64(total),
                JsValue::from_f64(ai_total),
            ],
        );
    }
    Ok(())
}

#[wasm_bindgen(js_name = mark)]
pub fn mark(view: JsValue, explicit: JsValue) -> js_sys::Promise {
    let explicit = !explicit.is_undefined() && explicit.is_truthy();
    future_to_promise(async move {
        let drawer_open = runtime::find("room-drawer")
            .map(|el| dom::get(el.as_ref(), "open").is_truthy())
            .unwrap_or(false);
        let marked = to_js_number(&dom::get(&view, "marked"));
        let last = dom::get(&view, "last");
        let last_num = to_js_number(&last);
        if !view.is_truthy()
            || dom::get(&view, "archive").is_truthy()
            || !is_active(&view)
            || dom::document().hidden()
            || dom::get(&runtime::read("roomInfo"), "visible").is_truthy()
            || is_dialog_open("inbox")
            || is_dialog_open("management")
            || is_dialog_open("createDialog")
            || drawer_open
            || !dom::get(&view, "loaded").is_truthy()
            || !last.is_truthy()
            || dom::get(&view, "historical").is_truthy()
            || dom::get(&view, "marking").is_truthy()
            || (!explicit && dom::get(&view, "manualUnread").is_truthy())
            || marked >= last_num
        {
            return Ok(JsValue::UNDEFINED);
        }

        let room_id = dom::get(&view, "id");
        let read_all = runtime::id("read-all");
        let Some(room) = find_room(&room_id) else {
            set_hidden(&read_all, true);
            return Ok(JsValue::UNDEFINED);
        };
        if !strict_eq(&dom::get(&room, "last_seq"), &last) {
            set_hidden(&read_all, true);
            return Ok(JsValue::UNDEFINED);
        }

        let unread = dom::get(&room, "unread");
        let unread_num = to_js_number(&unread);
        let my_id = me_id();
        let mut available: f64 = 0.0;
        for m in map_values_vec(&dom::get(&view, "entries")) {
            let author_id = dom::get(&dom::get(&m, "author"), "id");
            if !strict_eq(&author_id, &my_id)
                && dom::get(&m, "kind").as_string().as_deref() != Some("deleted")
            {
                available += 1.0;
            }
        }
        let hide_read_all = unread_num <= available;
        set_hidden(&read_all, hide_read_all);
        if !unread.is_truthy() || (!explicit && (!at_bottom() || !hide_read_all)) {
            return Ok(JsValue::UNDEFINED);
        }

        dom::set(&view, "marking", &JsValue::TRUE);
        let payload = runtime::obj(&[("room_id", room_id.clone()), ("up_to_seq", last.clone())]);
        let api_res = runtime::request("api", &[JsValue::from_str("owner_mark"), payload]).await;
        let outcome = match api_res {
            Ok(_) => {
                dom::set(&view, "marked", &last);
                if explicit {
                    dom::set(&view, "manualUnread", &JsValue::FALSE);
                    if dom::get(&view, "unreadFirstSeq").is_truthy() {
                        dom::set(&view, "unreadFirstSeq", &JsValue::UNDEFINED);
                        if is_active(&view) {
                            let items = map_values_array(&dom::get(&view, "entries"));
                            render_window(view.clone(), items);
                        }
                    }
                }
                if let Some(current) = find_room(&room_id) {
                    if to_js_number(&dom::get(&current, "last_seq")) <= last_num {
                        dom::set(&current, "unread", &JsValue::from_f64(0.0));
                        let prev_read = dom::get(&current, "read_seq");
                        let prev_read_num = if prev_read.is_null() || prev_read.is_undefined() {
                            0.0
                        } else {
                            to_js_number(&prev_read)
                        };
                        dom::set(
                            &current,
                            "read_seq",
                            &JsValue::from_f64(prev_read_num.max(last_num)),
                        );
                        let _ = runtime::invoke("drawRooms", &[]);
                    }
                }
                if is_active(&view) {
                    set_hidden(&runtime::id("read-all"), true);
                }
                Ok(JsValue::UNDEFINED)
            }
            Err(err) => Err(err),
        };
        dom::set(&view, "marking", &JsValue::FALSE);
        outcome
    })
}
