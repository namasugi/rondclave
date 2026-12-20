use crate::saved::{
    api_call, append_nodes, array_or_empty, assign_object, button_async, button_sync,
    chat_shell_page, deleted_account_badge, el, find_room, focus_no_scroll, format_stamp, has_me,
    icon, is_nullish, is_truthy, js_string, message_snippet, next_version, public_id, quantity,
    read_num, replace_children, run_with_button, set_data,
};
use crate::{dom, runtime};
use std::cell::RefCell;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{future_to_promise, spawn_local};

thread_local! {
    static LIST_HANDLERS: RefCell<Vec<Closure<dyn FnMut()>>> = const { RefCell::new(Vec::new()) };
}

pub(crate) fn init_list_controls() {
    bind_list_button("bookmarks-refresh", false, true);
    bind_list_button("bookmarks-more", true, true);
    bind_list_button("mentions-refresh", false, false);
    bind_list_button("mentions-more", true, false);
}

fn bind_list_button(element_id: &str, append: bool, is_bookmarks: bool) {
    let btn: web_sys::HtmlButtonElement = runtime::id(element_id).unchecked_into();
    let btn_clone = btn.clone();
    let cb = Closure::wrap(Box::new(move || {
        let b = btn_clone.clone();
        spawn_local(async move {
            run_with_button(Some(b), async move {
                if is_bookmarks {
                    load_bookmarks_impl(append).await;
                } else {
                    load_mentions_impl(append).await;
                }
                Ok(())
            })
            .await;
        });
    }) as Box<dyn FnMut()>);
    btn.set_onclick(Some(cb.as_ref().unchecked_ref()));
    LIST_HANDLERS.with(|handlers| handlers.borrow_mut().push(cb));
}

fn can_pin(room: &JsValue) -> JsValue {
    runtime::invoke("canPin", std::slice::from_ref(room))
}

fn pinned_count_or(room: &JsValue, fallback: f64) -> JsValue {
    let count = if is_nullish(room) {
        JsValue::UNDEFINED
    } else {
        dom::get(room, "pinned_count")
    };
    if is_nullish(&count) {
        JsValue::from_f64(fallback)
    } else {
        count
    }
}

#[wasm_bindgen(js_name = "loadRoomPins")]
pub fn load_room_pins(append: Option<bool>) -> js_sys::Promise {
    let append = append.unwrap_or(false);
    future_to_promise(async move {
        load_room_pins_impl(append).await;
        Ok(JsValue::UNDEFINED)
    })
}

async fn load_room_pins_impl(append: bool) {
    let view = runtime::read("active");
    if !is_truthy(&view) || is_truthy(&dom::get(&view, "archive")) || !has_me() {
        return;
    }
    let version = next_version("pinsVersion");
    let room = dom::get(&view, "room");
    let room_info_view = runtime::read("roomInfoView");
    if !append {
        runtime::write("pinsCursor", &JsValue::UNDEFINED);
        let pinned_count = if is_nullish(&room) {
            JsValue::UNDEFINED
        } else {
            dom::get(&room, "pinned_count")
        };
        let pin_seqs = dom::get(&view, "pinSeqs");
        let pin_seqs_size = if is_nullish(&pin_seqs) {
            JsValue::UNDEFINED
        } else {
            dom::get(&pin_seqs, "size")
        };
        if pinned_count.as_f64() == Some(0.0) && !is_truthy(&pin_seqs_size) {
            let empty = js_sys::Array::new();
            dom::set(&view, "pinnedItems", empty.as_ref());
            dom::call(
                &room_info_view,
                "setPins",
                &[
                    empty.into(),
                    JsValue::from_f64(0.0),
                    JsValue::FALSE,
                    can_pin(&room),
                    JsValue::from_str("idle"),
                ],
            );
            return;
        }
        dom::call(
            &room_info_view,
            "setPins",
            &[
                JsValue::UNDEFINED,
                pinned_count_or(&room, 0.0),
                JsValue::FALSE,
                can_pin(&room),
                JsValue::from_str("loading"),
            ],
        );
    }

    let args = runtime::obj(&[
        ("room_id", dom::get(&view, "id")),
        ("limit", JsValue::from_f64(50.0)),
    ]);
    if append {
        let cursor = runtime::read("pinsCursor");
        if is_truthy(&cursor) {
            assign_object(&args, &cursor);
        }
    }

    match api_call("chat_pinned_messages", Some(args)).await {
        Ok(res) => {
            if read_num("pinsVersion") != version
                || !js_sys::Object::is(&runtime::read("active"), &view)
            {
                return;
            }
            let msgs = if is_nullish(&res) {
                js_sys::Array::new()
            } else {
                array_or_empty(&dom::get(&res, "messages"))
            };
            let names = dom::get(&view, "names");
            let mapped = js_sys::Array::new();
            for m in msgs.iter() {
                let author = dom::get(&m, "author");
                let author_id = dom::get(&author, "id");
                let mapped_name = if is_nullish(&names) {
                    JsValue::UNDEFINED
                } else {
                    dom::call(&names, "get", std::slice::from_ref(&author_id))
                };
                let author_name = if is_truthy(&mapped_name) {
                    mapped_name
                } else {
                    dom::get(&author, "display_name")
                };
                let author_deleted =
                    !is_nullish(&author) && is_truthy(&dom::get(&author, "deleted"));
                let preview = message_snippet(&m, true);
                let item = runtime::obj(&[
                    ("seq", dom::get(&m, "seq")),
                    ("authorId", author_id),
                    ("authorName", author_name),
                    ("authorDeleted", JsValue::from_bool(author_deleted)),
                    ("createdAt", dom::get(&m, "created_at")),
                    ("preview", JsValue::from_str(&preview)),
                ]);
                mapped.push(&item);
            }
            let combined = if append {
                let prev = array_or_empty(&dom::get(&view, "pinnedItems"));
                prev.concat(&mapped)
            } else {
                mapped
            };
            dom::set(&view, "pinnedItems", combined.as_ref());
            let pin_seqs = js_sys::Set::new(&JsValue::UNDEFINED);
            for p in combined.iter() {
                pin_seqs.add(&dom::get(&p, "seq"));
            }
            dom::set(&view, "pinSeqs", pin_seqs.as_ref());
            runtime::invoke("updateAllBubbleFooters", std::slice::from_ref(&view));

            let has_more = !is_nullish(&res) && is_truthy(&dom::get(&res, "has_more"));
            let next_at = if is_nullish(&res) {
                JsValue::UNDEFINED
            } else {
                dom::get(&res, "next_before_pinned_at")
            };
            let next_seq = if is_nullish(&res) {
                JsValue::UNDEFINED
            } else {
                dom::get(&res, "next_before_seq")
            };
            let cursor = if has_more && !is_nullish(&next_at) && !is_nullish(&next_seq) {
                runtime::obj(&[("before_pinned_at", next_at), ("before_seq", next_seq)])
            } else {
                JsValue::UNDEFINED
            };
            runtime::write("pinsCursor", &cursor);

            let count = pinned_count_or(&dom::get(&view, "room"), combined.length() as f64);
            dom::call(
                &room_info_view,
                "setPins",
                &[
                    combined.into(),
                    count,
                    JsValue::from_bool(has_more),
                    can_pin(&dom::get(&view, "room")),
                    JsValue::from_str("idle"),
                ],
            );
        }
        Err(_) => {
            if read_num("pinsVersion") == version
                && js_sys::Object::is(&runtime::read("active"), &view)
            {
                let room_now = dom::get(&view, "room");
                dom::call(
                    &room_info_view,
                    "setPins",
                    &[
                        JsValue::UNDEFINED,
                        pinned_count_or(&room_now, 0.0),
                        JsValue::FALSE,
                        can_pin(&room_now),
                        JsValue::from_str("error"),
                    ],
                );
            }
        }
    }
}

#[wasm_bindgen(js_name = "jumpToPinnedMessage")]
pub fn jump_to_pinned_message(seq: JsValue) {
    let view = runtime::read("active");
    if !is_truthy(&view) || is_truthy(&dom::get(&view, "archive")) {
        return;
    }
    dom::call(&runtime::read("roomInfo"), "settle", &[JsValue::FALSE]);
    let msg_id = format!("msg-{}", js_string(&seq));
    if runtime::find(&msg_id).is_some() {
        runtime::invoke("focusPost", &[seq]);
    } else {
        let _ = runtime::try_invoke("openRoom", &[dom::get(&view, "room"), seq]);
    }
}

#[wasm_bindgen(js_name = "openBookmarks")]
pub fn open_bookmarks() -> JsValue {
    if !has_me() {
        return JsValue::UNDEFINED;
    }
    runtime::invoke("navigate", &[JsValue::from_str("bookmarks")]);
    load_bookmarks(Some(false)).into()
}

#[wasm_bindgen(js_name = "loadBookmarks")]
pub fn load_bookmarks(append: Option<bool>) -> js_sys::Promise {
    let append = append.unwrap_or(false);
    future_to_promise(async move {
        load_bookmarks_impl(append).await;
        Ok(JsValue::UNDEFINED)
    })
}

async fn load_bookmarks_impl(append: bool) {
    if !has_me() || chat_shell_page() != "bookmarks" {
        return;
    }
    let version = next_version("bookmarksVersion");
    let list_el = runtime::id("bookmarks-list");
    let status_el = runtime::id("bookmarks-status");
    let more_btn: web_sys::HtmlButtonElement = runtime::id("bookmarks-more").unchecked_into();
    if !append {
        runtime::write("bookmarksCursor", &JsValue::UNDEFINED);
        status_el.set_text_content(Some(&dom::t("common.loading")));
        list_el.replace_children_with_node_0();
        more_btn.set_hidden(true);
    }

    let args = runtime::obj(&[("limit", JsValue::from_f64(50.0))]);
    if append {
        let cursor = runtime::read("bookmarksCursor");
        if is_truthy(&cursor) {
            assign_object(&args, &cursor);
        }
    }

    match api_call("chat_bookmarks", Some(args)).await {
        Ok(res) => {
            if read_num("bookmarksVersion") != version || chat_shell_page() != "bookmarks" {
                return;
            }
            let msgs = if is_nullish(&res) {
                js_sys::Array::new()
            } else {
                array_or_empty(&dom::get(&res, "messages"))
            };
            let mut rows: Vec<web_sys::Node> = Vec::with_capacity(msgs.length() as usize);
            for m in msgs.iter() {
                let seq = dom::get(&m, "seq");
                let seq_str = js_string(&seq);
                let room_id = dom::get(&m, "room_id");
                let room = find_room(&room_id);
                let room_name = dom::get(&m, "room_name");
                let room_label = if is_truthy(&room_name) {
                    js_string(&room_name)
                } else if let Some(ref r) = room {
                    let rn = dom::get(r, "name");
                    if is_truthy(&rn) {
                        js_string(&rn)
                    } else {
                        js_string(&room_id)
                    }
                } else {
                    js_string(&room_id)
                };
                let snippet = message_snippet(&m, false);
                let author = dom::get(&m, "author");

                let row = el("div", "saved-row", None);
                set_data(&row, "seq", &seq_str);

                let hit_room_id = room_id.clone();
                let hit_seq = seq.clone();
                let hit = button_sync("", "saved-hit", move |_| {
                    if let Some(target_room) = find_room(&hit_room_id) {
                        let _ = runtime::try_invoke("openRoom", &[target_room, hit_seq.clone()]);
                    } else {
                        runtime::invoke(
                            "notice",
                            &[JsValue::from_str(&dom::t("room.refreshToLoad"))],
                        );
                    }
                });
                let hit_el: &web_sys::Element = hit.as_ref();
                set_data(hit_el, "seq", &seq_str);

                let head = el("div", "hit-head", None);
                let room_span = el("span", "hit-room", Some(&room_label));
                let handle_span = el("span", "", Some(&format!("@{}", public_id(&author))));
                append_nodes(&head, &[room_span.as_ref(), handle_span.as_ref()]);
                if !is_nullish(&author) && is_truthy(&dom::get(&author, "deleted")) {
                    let badge = deleted_account_badge();
                    append_nodes(&head, &[badge.as_ref()]);
                }
                let time_el = el("time", "", Some(&format_stamp(&dom::get(&m, "created_at"))));
                append_nodes(&head, &[time_el.as_ref()]);

                let body_el = el("div", "hit-body", Some(&snippet));
                append_nodes(hit_el, &[head.as_ref(), body_el.as_ref()]);

                let rm_seq = seq.clone();
                let rm_row = row.clone();
                let rm_list = list_el.clone();
                let rm_status = status_el.clone();
                let remove_btn = button_async("", "plain saved-remove", move |_| {
                    let rm_seq = rm_seq.clone();
                    let rm_row = rm_row.clone();
                    let rm_list = rm_list.clone();
                    let rm_status = rm_status.clone();
                    async move {
                        let payload =
                            runtime::obj(&[("seq", rm_seq), ("bookmarked", JsValue::FALSE)]);
                        api_call("chat_bookmark", Some(payload)).await?;
                        if chat_shell_page() != "bookmarks" {
                            return Ok(());
                        }
                        let next_row = rm_row
                            .next_element_sibling()
                            .or_else(|| rm_row.previous_element_sibling());
                        rm_row.remove();
                        let remaining = rm_list.child_element_count();
                        if remaining == 0 {
                            rm_status.set_text_content(Some(&dom::t("bookmarks.empty")));
                            if let Ok(Some(h1)) = runtime::id("bookmarks").query_selector("h1") {
                                focus_no_scroll(&h1);
                            }
                        } else {
                            rm_status
                                .set_text_content(Some(&quantity("bookmarks.count", remaining)));
                            if let Some(nr) = next_row {
                                let target =
                                    nr.query_selector(".saved-hit").ok().flatten().or_else(|| {
                                        nr.query_selector(".saved-remove").ok().flatten()
                                    });
                                if let Some(t_el) = target {
                                    focus_no_scroll(&t_el);
                                }
                            }
                        }
                        Ok(())
                    }
                });
                let remove_el: &web_sys::Element = remove_btn.as_ref();
                let _ = remove_el.set_attribute(
                    "aria-label",
                    &dom::tr(
                        "bookmarks.removeNamed",
                        &[("text", JsValue::from_str(&snippet))],
                    ),
                );
                let close_icon = icon("close-icon");
                append_nodes(remove_el, &[close_icon.as_ref()]);
                append_nodes(&row, &[hit.as_ref(), remove_btn.as_ref()]);
                rows.push(row.into());
            }

            if append {
                let refs: Vec<&web_sys::Node> = rows.iter().collect();
                append_nodes(&list_el, &refs);
            } else {
                replace_children(&list_el, &rows);
            }

            let has_more = !is_nullish(&res) && is_truthy(&dom::get(&res, "has_more"));
            let next_at = if is_nullish(&res) {
                JsValue::UNDEFINED
            } else {
                dom::get(&res, "next_before_created_at")
            };
            let next_seq = if is_nullish(&res) {
                JsValue::UNDEFINED
            } else {
                dom::get(&res, "next_before_seq")
            };
            let cursor = if has_more && !is_nullish(&next_at) && !is_nullish(&next_seq) {
                runtime::obj(&[("before_created_at", next_at), ("before_seq", next_seq)])
            } else {
                JsValue::UNDEFINED
            };
            let has_cursor = is_truthy(&cursor);
            runtime::write("bookmarksCursor", &cursor);
            more_btn.set_hidden(!has_cursor);

            let count = list_el.child_element_count();
            let status_text = if count > 0 {
                quantity("bookmarks.count", count)
            } else {
                dom::t("bookmarks.empty")
            };
            status_el.set_text_content(Some(&status_text));
        }
        Err(_) => {
            if read_num("bookmarksVersion") == version && chat_shell_page() == "bookmarks" {
                status_el.set_text_content(Some(&dom::t("bookmarks.unavailable")));
            }
        }
    }
}

#[wasm_bindgen(js_name = "openMentions")]
pub fn open_mentions() -> JsValue {
    if !has_me() {
        return JsValue::UNDEFINED;
    }
    runtime::invoke("navigate", &[JsValue::from_str("mentions")]);
    load_mentions(Some(false)).into()
}

#[wasm_bindgen(js_name = "loadMentions")]
pub fn load_mentions(append: Option<bool>) -> js_sys::Promise {
    let append = append.unwrap_or(false);
    future_to_promise(async move {
        load_mentions_impl(append).await;
        Ok(JsValue::UNDEFINED)
    })
}

async fn load_mentions_impl(append: bool) {
    if !has_me() || chat_shell_page() != "mentions" {
        return;
    }
    let version = next_version("mentionsVersion");
    let list_el = runtime::id("mentions-list");
    let status_el = runtime::id("mentions-status");
    let more_btn: web_sys::HtmlButtonElement = runtime::id("mentions-more").unchecked_into();
    if !append {
        runtime::write("mentionsCursor", &JsValue::UNDEFINED);
        status_el.set_text_content(Some(&dom::t("common.loading")));
        list_el.replace_children_with_node_0();
        more_btn.set_hidden(true);
    }

    let args = runtime::obj(&[("limit", JsValue::from_f64(50.0))]);
    if append {
        let cursor = runtime::read("mentionsCursor");
        if is_truthy(&cursor) {
            assign_object(&args, &cursor);
        }
    }

    match api_call("chat_mentions", Some(args)).await {
        Ok(res) => {
            if read_num("mentionsVersion") != version || chat_shell_page() != "mentions" {
                return;
            }
            let msgs = if is_nullish(&res) {
                js_sys::Array::new()
            } else {
                array_or_empty(&dom::get(&res, "messages"))
            };
            let mut rows: Vec<web_sys::Node> = Vec::with_capacity(msgs.length() as usize);
            for m in msgs.iter() {
                let seq = dom::get(&m, "seq");
                let seq_str = js_string(&seq);
                let room_id = dom::get(&m, "room_id");
                let room = find_room(&room_id);
                let room_name = dom::get(&m, "room_name");
                let room_label = if is_truthy(&room_name) {
                    js_string(&room_name)
                } else if let Some(ref r) = room {
                    let rn = dom::get(r, "name");
                    if is_truthy(&rn) {
                        js_string(&rn)
                    } else {
                        js_string(&room_id)
                    }
                } else {
                    js_string(&room_id)
                };
                let snippet = message_snippet(&m, false);
                let author = dom::get(&m, "author");

                let hit_room_id = room_id.clone();
                let hit_seq = seq.clone();
                let hit = button_sync("", "mention-hit", move |_| {
                    if let Some(target_room) = find_room(&hit_room_id) {
                        let _ = runtime::try_invoke("openRoom", &[target_room, hit_seq.clone()]);
                    } else {
                        runtime::invoke(
                            "notice",
                            &[JsValue::from_str(&dom::t("room.refreshToLoad"))],
                        );
                    }
                });
                let hit_el: &web_sys::Element = hit.as_ref();
                set_data(hit_el, "seq", &seq_str);

                let head = el("div", "hit-head", None);
                let room_span = el("span", "hit-room", Some(&room_label));
                let author_label = format!(
                    "{} (@{})",
                    js_string(&dom::get(&author, "display_name")),
                    public_id(&author)
                );
                let author_span = el("span", "", Some(&author_label));
                append_nodes(&head, &[room_span.as_ref(), author_span.as_ref()]);
                if !is_nullish(&author) && is_truthy(&dom::get(&author, "deleted")) {
                    let badge = deleted_account_badge();
                    append_nodes(&head, &[badge.as_ref()]);
                }
                let time_el = el("time", "", Some(&format_stamp(&dom::get(&m, "created_at"))));
                append_nodes(&head, &[time_el.as_ref()]);

                let body_el = el("div", "hit-body", Some(&snippet));
                append_nodes(hit_el, &[head.as_ref(), body_el.as_ref()]);
                rows.push(hit.into());
            }

            if append {
                let refs: Vec<&web_sys::Node> = rows.iter().collect();
                append_nodes(&list_el, &refs);
            } else {
                replace_children(&list_el, &rows);
            }

            let has_more = !is_nullish(&res) && is_truthy(&dom::get(&res, "has_more"));
            let next_seq = if is_nullish(&res) {
                JsValue::UNDEFINED
            } else {
                dom::get(&res, "next_before_seq")
            };
            let cursor = if has_more && !is_nullish(&next_seq) {
                runtime::obj(&[("before_seq", next_seq)])
            } else {
                JsValue::UNDEFINED
            };
            let has_cursor = is_truthy(&cursor);
            runtime::write("mentionsCursor", &cursor);
            more_btn.set_hidden(!has_cursor);

            let count = list_el.child_element_count();
            let status_text = if count > 0 {
                quantity("mentions.count", count)
            } else {
                dom::t("mentions.empty")
            };
            status_el.set_text_content(Some(&status_text));
        }
        Err(_) => {
            if read_num("mentionsVersion") == version && chat_shell_page() == "mentions" {
                status_el.set_text_content(Some(&dom::t("mentions.unavailable")));
            }
        }
    }
}
