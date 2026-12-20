use std::f64::consts::PI;

use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::future_to_promise;

use crate::reads::{
    copy_own_props, el, find_room, is_active, is_safe_integer, is_undefined_or_null, js_str,
    map_delete, map_entries_vec, map_get, map_keys_vec, map_set, map_values_vec, me_id,
    nullish_num, receipts::schedule_reads, set_add, set_hidden, strict_eq, svg_el, to_js_number,
};
use crate::{dom, i18n, runtime};

fn throw_error(msg: &str) -> JsValue {
    js_sys::Error::new(msg).into()
}

pub(crate) fn validate_page_impl(
    res: &JsValue,
    id: &JsValue,
    after: &JsValue,
    before: &JsValue,
) -> Result<(), JsValue> {
    let messages = dom::get(res, "messages");
    let has_more = dom::get(res, "has_more");
    let Some(arr) = messages.dyn_ref::<js_sys::Array>() else {
        return Err(throw_error("page"));
    };
    let Some(has_more_bool) = has_more.as_bool() else {
        return Err(throw_error("page"));
    };
    if has_more_bool && arr.length() == 0 {
        return Err(throw_error("page"));
    }
    let mut after_num = if after.is_undefined() {
        0.0
    } else {
        to_js_number(after)
    };
    let before_num = if before.is_undefined() {
        f64::INFINITY
    } else {
        to_js_number(before)
    };
    for i in 0..arr.length() {
        let msg = arr.get(i);
        let seq_val = dom::get(&msg, "seq");
        if !strict_eq(&dom::get(&msg, "room_id"), id) || !is_safe_integer(&seq_val) {
            return Err(throw_error("cursor"));
        }
        let seq = seq_val.as_f64().unwrap_or(f64::NAN);
        if seq <= after_num || seq >= before_num {
            return Err(throw_error("cursor"));
        }
        after_num = seq;
    }
    Ok(())
}

#[wasm_bindgen(js_name = validatePage)]
pub fn validate_page(res: JsValue, id: JsValue, after: JsValue, before: JsValue) {
    if let Err(err) = validate_page_impl(&res, &id, &after, &before) {
        wasm_bindgen::throw_val(err);
    }
}

#[wasm_bindgen(js_name = showSpeakers)]
pub fn show_speakers(speakers: JsValue, total: JsValue) {
    let has_total = total.is_truthy();
    let total_num = to_js_number(&total);
    let speaker_size = to_js_number(&dom::get(&speakers, "size"));
    set_hidden(&runtime::id("speaker-history"), !has_total);
    runtime::id("speaker-count")
        .set_text_content(Some(&i18n::quantity("room.peopleCount", speaker_size)));
    let hide_meter = !has_total || speaker_size > 10.0;
    let turn_meter = runtime::id("turn-meter");
    set_hidden(&turn_meter, hide_meter);
    runtime::id("turn-count").set_text_content(Some(&i18n::format_number(total_num)));

    let doc = dom::document();
    let seats = doc.create_document_fragment();
    let list = doc.create_document_fragment();
    let my_id = me_id();
    let is_ja = i18n::locale_js() == "ja";
    let mut seat: usize = 0;

    for entry in map_values_vec(&speakers) {
        let person = dom::get(&entry, "person");
        let count = to_js_number(&dom::get(&entry, "count"));
        let item = el("div", "member", None);
        let deleted = dom::get(&person, "deleted").is_truthy();
        let who = runtime::invoke("displayName", std::slice::from_ref(&person));
        if deleted {
            if let Some(who_el) = who.dyn_ref::<web_sys::Element>() {
                if let Ok(Some(strong)) = who_el.query_selector("strong") {
                    let badge = runtime::invoke("deletedAccountBadge", &[]);
                    if let Some(badge_node) = badge.dyn_ref::<web_sys::Node>() {
                        let _ = strong.after_with_node_1(badge_node);
                    }
                }
            }
        }
        let person_id = dom::get(&person, "id");
        let portrait = runtime::invoke(
            "portrait",
            &[
                person_id.clone(),
                JsValue::from_bool(deleted),
                JsValue::from_bool(deleted),
            ],
        );
        let count_text = if is_ja {
            format!("{}件", i18n::format_number(count))
        } else {
            i18n::quantity("room.messagesCount", count)
        };
        let count_el = el("span", "speaker-total", Some(&count_text));
        if let Some(node) = portrait.dyn_ref::<web_sys::Node>() {
            let _ = item.append_child(node);
        }
        if let Some(node) = who.dyn_ref::<web_sys::Node>() {
            let _ = item.append_child(node);
        }
        let _ = item.append_child(&count_el);
        let _ = list.append_child(&item);

        if hide_meter {
            continue;
        }
        let index = seat;
        seat += 1;
        let jitter = [3.0_f64, -5.0, 1.0, -2.0][index % 4];
        let degrees = 135.0 + (index as f64 / speaker_size) * 360.0 + jitter;
        let angle = degrees * PI / 180.0;
        let pulled = strict_eq(&person_id, &my_id);
        let x = 100.0 + angle.sin() * if pulled { 88.0 } else { 82.0 };
        let y = 75.0 - angle.cos() * if pulled { 61.0 } else { 54.0 };
        let chair = svg_el("path");
        let tone = runtime::invoke("tone", &[person_id]);
        let _ = chair.set_attribute("class", &js_str(&tone));
        let _ = chair.set_attribute(
            "d",
            "M-10 7L-11-6Q-4-9 10-7L11 7 3 8-10 7ZM-13-5L-14-11Q-4-14 12-11L13-7M-6 4L1 1M-3 5L5 1M1 5L7 2",
        );
        let _ = chair.set_attribute("stroke", "currentColor");
        let _ = chair.set_attribute("stroke-width", if pulled { "2.25" } else { "1.65" });
        let rotate = degrees + if pulled { -10.0 } else { 0.0 };
        let _ = chair.set_attribute("transform", &format!("translate({x} {y}) rotate({rotate})"));
        let _ = seats.append_child(&chair);
    }

    runtime::id("turn-segments").replace_children_with_node_1(&seats);
    runtime::id("speakers").replace_children_with_node_1(&list);
}

#[wasm_bindgen(js_name = renderWindow)]
pub fn render_window(view: JsValue, items: JsValue) {
    let _ = runtime::invoke("dismissSwipe", &[]);
    let _ = runtime::invoke("stopReplyGesture", &[]);
    let arr = items
        .dyn_ref::<js_sys::Array>()
        .cloned()
        .unwrap_or_else(js_sys::Array::new);
    let len = arr.length();

    let live = js_sys::Set::new(&JsValue::UNDEFINED);
    for i in 0..len {
        let msg = arr.get(i);
        let attachments = dom::get(&msg, "attachments");
        if let Some(files) = attachments.dyn_ref::<js_sys::Array>() {
            for j in 0..files.length() {
                let file = files.get(j);
                live.add(&dom::get(&file, "id"));
            }
        }
    }

    let thumbnails = dom::get(&view, "thumbnails");
    let visible_thumbnails = runtime::read("visibleThumbnails");
    let mut to_remove = Vec::new();
    for (id, record) in map_entries_vec(&thumbnails) {
        if live.has(&id) {
            continue;
        }
        let button = dom::get(&record, "button");
        if button.is_truthy() {
            dom::call(&visible_thumbnails, "unobserve", &[button]);
        }
        let _ = runtime::invoke("release", &[dom::get(&record, "url")]);
        to_remove.push(id);
    }
    for id in to_remove {
        map_delete(&thumbnails, &id);
    }

    let entries = js_sys::Map::new();
    for i in 0..len {
        let msg = arr.get(i);
        entries.set(&dom::get(&msg, "seq"), &msg);
    }
    let entries_js: JsValue = entries.clone().into();
    dom::set(&view, "entries", &entries_js);

    let receipts = dom::get(&view, "receipts");
    for seq in map_keys_vec(&receipts) {
        if dom::get(&entries.get(&seq), "kind").as_string().as_deref() != Some("text") {
            map_delete(&receipts, &seq);
        }
    }
    let ai_receipts = dom::get(&view, "aiReceipts");
    if ai_receipts.is_truthy() {
        for seq in map_keys_vec(&ai_receipts) {
            if dom::get(&entries.get(&seq), "kind").as_string().as_deref() != Some("text") {
                map_delete(&ai_receipts, &seq);
            }
        }
    }

    schedule_reads();

    let emoji_dialog = dom::get(&view, "emojiDialog");
    let chosen = if emoji_dialog.is_truthy() {
        entries.get(&dom::get(&emoji_dialog, "seq"))
    } else {
        JsValue::UNDEFINED
    };
    if !chosen.is_truthy() || dom::get(&chosen, "kind").as_string().as_deref() == Some("deleted") {
        let _ = runtime::invoke("closeEmojiDialog", std::slice::from_ref(&view));
    }

    let first = if len > 0 {
        dom::get(&arr.get(0), "seq")
    } else {
        JsValue::UNDEFINED
    };
    let last = if len > 0 {
        let s = dom::get(&arr.get(len - 1), "seq");
        if s.is_truthy() {
            s
        } else {
            JsValue::from_f64(0.0)
        }
    } else {
        JsValue::from_f64(0.0)
    };
    dom::set(&view, "first", &first);
    dom::set(&view, "last", &last);

    let prev_rows_val = dom::get(&view, "rowCache");
    let prev_rows: JsValue = if prev_rows_val.is_truthy() {
        prev_rows_val
    } else {
        js_sys::Map::new().into()
    };
    let next_rows: JsValue = js_sys::Map::new().into();
    let prev_dates_val = dom::get(&view, "dateCache");
    let prev_dates: JsValue = if prev_dates_val.is_truthy() {
        prev_dates_val
    } else {
        js_sys::Map::new().into()
    };
    let next_dates: JsValue = js_sys::Map::new().into();

    let writable = runtime::invoke("canWrite", &[dom::get(&view, "room")]).is_truthy();
    let visible = js_sys::Array::new();
    let speakers: JsValue = js_sys::Map::new().into();
    let deleted = js_sys::Set::new(&JsValue::UNDEFINED);
    let is_archive = dom::get(&view, "archive").is_truthy();
    let my_id = me_id();

    if !is_archive && len > 0 {
        let hint = dom::get(&view, "unreadHint");
        if hint.is_truthy() {
            dom::set(&view, "unreadHint", &JsValue::UNDEFINED);
            let mode = dom::get(&hint, "mode").as_string();
            if mode.as_deref() == Some("after_seq") {
                let hint_seq = to_js_number(&dom::get(&hint, "seq"));
                for i in 0..len {
                    let m = arr.get(i);
                    let author_id = dom::get(&dom::get(&m, "author"), "id");
                    if to_js_number(&dom::get(&m, "seq")) > hint_seq
                        && !strict_eq(&author_id, &my_id)
                        && dom::get(&m, "kind").as_string().as_deref() != Some("deleted")
                    {
                        dom::set(&view, "unreadFirstSeq", &dom::get(&m, "seq"));
                        break;
                    }
                }
            } else if mode.as_deref() == Some("tail_count") {
                let count = to_js_number(&dom::get(&hint, "count"));
                if count > 0.0 {
                    let mut seen = 0.0;
                    let mut first_unread = JsValue::UNDEFINED;
                    let mut i = len;
                    while i > 0 && seen < count {
                        i -= 1;
                        let m = arr.get(i);
                        let author_id = dom::get(&dom::get(&m, "author"), "id");
                        if !strict_eq(&author_id, &my_id)
                            && dom::get(&m, "kind").as_string().as_deref() != Some("deleted")
                        {
                            first_unread = dom::get(&m, "seq");
                            seen += 1.0;
                        }
                    }
                    if first_unread.is_truthy() {
                        dom::set(&view, "unreadFirstSeq", &first_unread);
                    }
                }
            }
        }
    }

    let unread_first_seq = dom::get(&view, "unreadFirstSeq");
    let mut day: Option<String> = None;

    for i in 0..len {
        let msg = arr.get(i);
        let seq = dom::get(&msg, "seq");
        let kind = dom::get(&msg, "kind").as_string();
        if kind.as_deref() == Some("deleted") {
            set_add(deleted.as_ref(), &seq);
        }
        let reference = dom::get(&msg, "reference");
        if dom::get(&reference, "deleted").is_truthy() {
            set_add(deleted.as_ref(), &dom::get(&reference, "seq"));
        }

        let date = js_sys::Date::new(&dom::get(&msg, "created_at"));
        let day_key = String::from(date.to_date_string());
        if day.as_deref() != Some(day_key.as_str()) {
            day = Some(day_key.clone());
            let day_key_js = JsValue::from_str(&day_key);
            let existing = map_get(&prev_dates, &day_key_js);
            let date_row = if existing.is_truthy() {
                existing
            } else {
                runtime::obj(&[
                    ("key", JsValue::from_str(&format!("date-{day_key}"))),
                    ("kind", JsValue::from_str("date")),
                    ("date", date.into()),
                ])
            };
            map_set(&next_dates, &day_key_js, &date_row);
            visible.push(&date_row);
        }

        if !is_archive && strict_eq(&unread_first_seq, &seq) {
            let divider = runtime::obj(&[
                ("key", JsValue::from_str("unread-divider")),
                ("kind", JsValue::from_str("unread")),
            ]);
            visible.push(&divider);
        }

        let author = dom::get(&msg, "author");
        let author_id = dom::get(&author, "id");
        let own = strict_eq(&author_id, &my_id);
        let visible_author = kind.as_deref() == Some("text");
        let prev = map_get(&prev_rows, &seq);
        let reuse = prev.is_truthy()
            && js_sys::Object::is(&dom::get(&prev, "post"), &msg)
            && js_sys::Object::is(&dom::get(&prev, "view"), &view)
            && dom::get(&prev, "own").as_bool() == Some(own)
            && dom::get(&prev, "visibleAuthor").as_bool() == Some(visible_author)
            && dom::get(&prev, "writable").as_bool() == Some(writable);
        let row = if reuse {
            prev
        } else {
            runtime::obj(&[
                (
                    "key",
                    JsValue::from_str(&format!("message-{}", js_str(&seq))),
                ),
                ("kind", JsValue::from_str("message")),
                ("seq", seq.clone()),
                ("authorId", author_id.clone()),
                ("own", JsValue::from_bool(own)),
                ("visibleAuthor", JsValue::from_bool(visible_author)),
                ("writable", JsValue::from_bool(writable)),
                ("post", msg),
                ("view", view.clone()),
            ])
        };
        map_set(&next_rows, &seq, &row);
        visible.push(&row);

        let existing_speaker = map_get(&speakers, &author_id);
        let speaker = if existing_speaker.is_truthy() {
            existing_speaker
        } else {
            runtime::obj(&[("person", author), ("count", JsValue::from_f64(0.0))])
        };
        let next_count = to_js_number(&dom::get(&speaker, "count")) + 1.0;
        dom::set(&speaker, "count", &JsValue::from_f64(next_count));
        map_set(&speakers, &author_id, &speaker);
    }

    dom::set(&view, "rowCache", &next_rows);
    dom::set(&view, "dateCache", &next_dates);
    dom::call(&runtime::read("feedView"), "show", &[visible.into()]);

    if !is_archive {
        let deleted_js: JsValue = deleted.into();
        dom::call(
            &runtime::read("postDeletion"),
            "reconcile",
            std::slice::from_ref(&deleted_js),
        );
        let _ = runtime::invoke("applyDeletions", &[deleted_js]);
        show_speakers(speakers, JsValue::from_f64(len as f64));
    }
    let _ = runtime::invoke("updatePostGroups", &[]);
    set_hidden(&runtime::id("older"), !dom::get(&view, "older").is_truthy());
    set_hidden(&runtime::id("newer"), !dom::get(&view, "newer").is_truthy());
    set_hidden(&runtime::id("read-all"), true);
}

#[wasm_bindgen(js_name = updateRoomMeta)]
pub fn update_room_meta(room: JsValue) {
    let title = runtime::id("title");
    let name = dom::get(&room, "name");
    let name_str = js_str(&name);
    if title.text_content().as_deref() != Some(name_str.as_str())
        || title.first_element_child().is_none()
    {
        let label = el("span", "room-title-label", Some(&name_str));
        title.replace_children_with_node_1(&label);
    }
    let topic = dom::get(&room, "topic");
    let desc = runtime::id("description");
    dom::set(desc.as_ref(), "textContent", &topic);

    let archived = dom::get(&room, "archived").is_truthy();
    let pinned_count = if archived {
        JsValue::from_f64(0.0)
    } else {
        let pc = dom::get(&room, "pinned_count");
        if is_undefined_or_null(&pc) {
            JsValue::from_f64(0.0)
        } else {
            pc
        }
    };
    dom::call(
        &runtime::read("chatShell"),
        "setPinnedCount",
        &[pinned_count],
    );

    let created_by = dom::get(&room, "created_by");
    let active = runtime::read("active");
    let handles = dom::get(&active, "handles");
    let handle = if handles.is_truthy() {
        let h = map_get(&handles, &created_by);
        if h.is_truthy() {
            h
        } else {
            created_by
        }
    } else {
        created_by
    };
    let is_owner = runtime::invoke("isOwner", &[]).is_truthy();
    let info = runtime::obj(&[
        ("name", name),
        ("topic", topic),
        (
            "isPrivate",
            JsValue::from_bool(
                dom::get(&room, "visibility").as_string().as_deref() == Some("private"),
            ),
        ),
        ("createdAt", dom::get(&room, "created_at")),
        ("inviteEnabled", JsValue::from_bool(is_owner && !archived)),
    ]);
    dom::call(
        &runtime::read("roomInfoView"),
        "setRoom",
        &[info, JsValue::from_str(&format!("@{}", js_str(&handle)))],
    );
}

#[wasm_bindgen(js_name = backToArchive)]
pub fn back_to_archive(view: JsValue, message: JsValue) {
    let archive = dom::get(&view, "archive");
    if !archive.is_truthy()
        || !is_active(&view)
        || !strict_eq(
            &dom::get(&archive, "session"),
            &runtime::read("sessionVersion"),
        )
        || !runtime::invoke("isOwner", &[]).is_truthy()
    {
        return;
    }
    if let Some(live) = find_room(&dom::get(&archive, "returnRoom")) {
        let _ = runtime::try_invoke("openRoom", &[live, dom::get(&archive, "returnSeq")]);
    } else {
        let _ = runtime::invoke("navigate", &[JsValue::from_str("welcome")]);
    }
    dom::call(
        &runtime::read("roomManagement"),
        "focusArchiveOnReturn",
        &[archive],
    );
    let _ = runtime::invoke("showManagement", &[JsValue::from_str("settings-archive")]);
    if message.is_truthy() {
        let _ = runtime::invoke("notice", &[message]);
    }
}

#[wasm_bindgen(js_name = readRoomPage)]
pub fn read_room_page(view: JsValue, range: JsValue, limit: JsValue) -> js_sys::Promise {
    let range = if range.is_undefined() {
        runtime::obj(&[])
    } else {
        range
    };
    let limit = if limit.is_undefined() {
        JsValue::from_f64(50.0)
    } else {
        limit
    };
    future_to_promise(async move {
        let room_id = dom::get(&view, "id");
        let archive = dom::get(&view, "archive");
        if !archive.is_truthy() {
            let args = runtime::obj(&[("room_id", room_id)]);
            copy_own_props(&args, &range);
            return runtime::request("readPage", &[args]).await;
        }
        if !is_active(&view)
            || !strict_eq(
                &dom::get(&archive, "session"),
                &runtime::read("sessionVersion"),
            )
            || !runtime::invoke("isOwner", &[]).is_truthy()
        {
            return Ok(JsValue::NULL);
        }

        let payload = runtime::obj(&[
            ("room_id", room_id.clone()),
            ("expected_version", dom::get(&archive, "version")),
        ]);
        copy_own_props(&payload, &range);
        dom::set(&payload, "limit", &limit);

        let res = match runtime::request(
            "api",
            &[JsValue::from_str("admin_read_archived_room"), payload],
        )
        .await
        {
            Ok(res) => res,
            Err(error) => {
                if !is_active(&view) {
                    return Ok(JsValue::NULL);
                }
                let code = dom::get(&error, "code").as_string();
                if matches!(
                    code.as_deref(),
                    Some("CONFLICT" | "NOT_FOUND" | "FORBIDDEN")
                ) {
                    back_to_archive(view, JsValue::from_str(&dom::t("room.archiveClosed")));
                    return Ok(JsValue::NULL);
                }
                return Err(error);
            }
        };

        if !is_active(&view) {
            return Ok(JsValue::NULL);
        }

        let after_raw = dom::get(&range, "after_seq");
        let before_raw = dom::get(&range, "before_seq");
        let after = JsValue::from_f64(nullish_num(&after_raw, 0.0));
        let before = JsValue::from_f64(nullish_num(&before_raw, f64::INFINITY));
        let check = (|| -> Result<(), JsValue> {
            validate_page_impl(&res, &room_id, &after, &before)?;
            let head = dom::get(&res, "last_seq");
            let messages = dom::get(&res, "messages");
            let arr = messages
                .dyn_ref::<js_sys::Array>()
                .ok_or_else(|| throw_error("archive page"))?;
            let len = arr.length();
            let last_seq_val = if len > 0 {
                dom::get(&arr.get(len - 1), "seq")
            } else {
                JsValue::UNDEFINED
            };
            let first_seq_val = if len > 0 {
                dom::get(&arr.get(0), "seq")
            } else {
                JsValue::UNDEFINED
            };
            let last_seq_num = if last_seq_val.is_truthy() {
                to_js_number(&last_seq_val)
            } else {
                0.0
            };
            let cursor_ok = if dom::get(&res, "has_more").is_truthy() {
                if !is_undefined_or_null(&after_raw) {
                    strict_eq(&dom::get(&res, "next_after_seq"), &last_seq_val)
                } else {
                    strict_eq(&dom::get(&res, "next_before_seq"), &first_seq_val)
                }
            } else {
                true
            };
            if !is_safe_integer(&head) || head.as_f64().unwrap_or(-1.0) < last_seq_num || !cursor_ok
            {
                return Err(throw_error("archive page"));
            }
            dom::set(&view, "archiveHead", &head);
            Ok(())
        })();

        match check {
            Ok(()) => Ok(res),
            Err(error) => {
                if !is_active(&view) {
                    return Ok(JsValue::NULL);
                }
                let code = dom::get(&error, "code").as_string();
                if matches!(
                    code.as_deref(),
                    Some("CONFLICT" | "NOT_FOUND" | "FORBIDDEN")
                ) {
                    back_to_archive(view, JsValue::from_str(&dom::t("room.archiveClosed")));
                    return Ok(JsValue::NULL);
                }
                Err(error)
            }
        }
    })
}
