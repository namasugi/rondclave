mod composer;

use std::future::Future;

use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{future_to_promise, spawn_local};

use crate::dom::{call, document, get, set, t};
use crate::runtime::{find, id, invoke, obj, read, request, try_invoke, write};

/// Open a room view (or historical/archived view) and load its initial page.
#[wasm_bindgen(js_name = "openRoom")]
pub fn open_room(room: JsValue, seq: JsValue, options: JsValue) -> js_sys::Promise {
    let Some(plan) = begin_open_room(room, seq, options) else {
        return js_sys::Promise::resolve(&JsValue::UNDEFINED);
    };
    future_to_promise(async move {
        finish_open_room(plan).await?;
        Ok(JsValue::UNDEFINED)
    })
}

/// Page backward or forward within a loaded room window.
#[wasm_bindgen(js_name = "moveWindow")]
pub fn move_window(view: JsValue, backward: bool, follow: JsValue) -> js_sys::Promise {
    let follow = follow.is_truthy();
    let Some(plan) = begin_move_window(view, backward, follow) else {
        return js_sys::Promise::resolve(&JsValue::UNDEFINED);
    };
    future_to_promise(async move {
        finish_move_window(plan).await?;
        Ok(JsValue::UNDEFINED)
    })
}

/// Refresh composer character count, lock state, reference preview, and layout.
#[wasm_bindgen(js_name = "updateComposer")]
pub fn update_composer() {
    composer::update_composer_impl();
}

/// Update search result count badge and status text.
#[wasm_bindgen(js_name = "searchCount")]
pub fn search_count(count: f64, more: bool) {
    let _ = id("results").toggle_attribute_with_force("data-more", more);
    let text = if count != 0.0 && !count.is_nan() {
        let key = if more {
            "message.recentMatchCount"
        } else {
            "message.matchCount"
        };
        invoke("quantity", &[key.into(), count.into()])
            .as_string()
            .unwrap_or_default()
    } else {
        t("message.noMatches")
    };
    id("search-info").set_text_content(Some(&text));
}

/// Bind room paging, composer, and search event handlers.
#[wasm_bindgen(js_name = "initSend")]
pub fn init_send() {
    wire_nav_buttons();
    composer::wire_composer();
    wire_search();
}

pub(crate) struct OpenRoomPlan {
    room: JsValue,
    room_id: JsValue,
    seq: JsValue,
    archive: JsValue,
    view: JsValue,
}

pub(crate) fn begin_open_room(
    room: JsValue,
    seq: JsValue,
    options: JsValue,
) -> Option<OpenRoomPlan> {
    let archive = if options.is_null() || options.is_undefined() {
        JsValue::UNDEFINED
    } else {
        get(&options, "archive")
    };
    let room_id = get(&room, "id");
    let has_archive = archive.is_truthy();

    if get(&room, "archived").is_truthy() {
        let archive_ok = has_archive
            && js_strict_eq(&get(&archive, "room"), &room_id)
            && js_strict_eq(&get(&archive, "version"), &get(&room, "room_version"))
            && js_strict_eq(&get(&archive, "session"), &read("sessionVersion"))
            && invoke("isOwner", &[]).is_truthy();
        if !archive_ok {
            return None;
        }
    }

    invoke(
        "navigate",
        &["room".into(), room.clone(), seq.clone(), options],
    );

    let clean_draft = obj(&[("body", "".into()), ("files", js_sys::Array::new().into())]);
    let drafts: js_sys::Map = read("drafts").unchecked_into();
    if !has_archive && !drafts.has(&room_id) {
        drafts.set(&room_id, &clean_draft);
    }

    let unread_hint = if !has_archive && !seq.is_truthy() {
        let unread_val = nullish_default(&get(&room, "unread"), JsValue::from_f64(0.0));
        if unread_val.as_f64().unwrap_or(0.0) > 0.0 {
            let read_seq = get(&room, "read_seq");
            if is_safe_integer(&read_seq) {
                obj(&[("mode", "after_seq".into()), ("seq", read_seq)])
            } else {
                obj(&[("mode", "tail_count".into()), ("count", unread_val)])
            }
        } else {
            JsValue::UNDEFINED
        }
    } else {
        JsValue::UNDEFINED
    };

    let draft = if has_archive {
        clean_draft
    } else {
        drafts.get(&room_id)
    };
    let has_seq = seq.is_truthy();
    let view = obj(&[
        ("room", room.clone()),
        ("id", room_id.clone()),
        ("archive", archive.clone()),
        ("draft", draft.clone()),
        ("entries", js_sys::Map::new().into()),
        ("receipts", js_sys::Map::new().into()),
        ("aiReceipts", js_sys::Map::new().into()),
        ("presence", js_sys::Map::new().into()),
        ("bookmarkSeqs", js_sys::Set::new(&JsValue::UNDEFINED).into()),
        ("pinSeqs", js_sys::Set::new(&JsValue::UNDEFINED).into()),
        ("unreadHint", unread_hint),
        ("thumbnails", js_sys::Map::new().into()),
        ("loadingThumbs", 0.into()),
        ("previewVersion", 0.into()),
        ("reacting", js_sys::Set::new(&JsValue::UNDEFINED).into()),
        ("deleting", js_sys::Set::new(&JsValue::UNDEFINED).into()),
        ("reactionVersion", 0.into()),
        ("historical", has_seq.into()),
        ("following", (!has_seq).into()),
        ("target", seq.clone()),
        ("loading", true.into()),
        ("loaded", false.into()),
        ("last", 0.into()),
        ("marked", 0.into()),
    ]);
    write("active", &view);

    let delta_enabled = read("deltaEnabled").is_truthy();
    if delta_enabled {
        invoke("scheduleDeltaScope", &[]);
    }
    invoke("drawRooms", &[]);
    invoke("updateRoomMeta", std::slice::from_ref(&room));
    invoke("revealRoomTitle", &[]);
    id("room-info").set_scroll_top(0);

    if !has_archive {
        if !delta_enabled {
            invoke("loadRoomParticipants", &[]);
        }
        let _ = invoke("loadRoomBookmarkIds", std::slice::from_ref(&view));
        if get(&room, "pinned_count").as_f64().unwrap_or(0.0) > 0.0 {
            let _ = invoke("loadRoomPinIds", std::slice::from_ref(&view));
        }
    }

    set_hidden(&id("archive-return"), !has_archive);
    set_hidden(&id("open-drawer"), has_archive);
    set_hidden(&id("peek-mobile"), has_archive);
    if has_archive {
        focus_prevent_scroll(&id("archive-return"));
    }

    id("speakers").replace_children_with_node_0();
    set_hidden(&id("turn-meter"), true);
    id("speaker-count").set_text_content(Some(""));
    call(&read("feedView"), "loading", &[]);

    let writable = invoke("canWrite", std::slice::from_ref(&room)).is_truthy();
    set_hidden(&id("composer"), !writable);
    let access = if writable {
        "writer"
    } else if get(&room, "archived").is_truthy() {
        "archive"
    } else {
        "reader"
    };
    call(&read("chatShell"), "setAccess", &[access.into()]);

    set_body_value(&get(&draft, "body"));
    invoke("drawFiles", &[draft]);
    set_hidden(&id("older"), true);
    set_hidden(&id("newer"), true);
    set_hidden(&id("read-all"), true);
    set_hidden(&id("latest"), true);
    composer::update_composer_impl();

    if delta_enabled && !has_seq && !has_archive {
        set(&view, "loading", &false.into());
        invoke("scheduleDeltaScope", &[]);
        return None;
    }

    Some(OpenRoomPlan {
        room,
        room_id,
        seq,
        archive,
        view,
    })
}

pub(crate) async fn finish_open_room(plan: OpenRoomPlan) -> Result<(), JsValue> {
    let OpenRoomPlan {
        room,
        room_id,
        seq,
        archive,
        view,
    } = plan;
    let has_seq = seq.is_truthy();
    let before_seq = if has_seq {
        JsValue::from_f64(seq.as_f64().unwrap_or(f64::NAN) + 1.0)
    } else {
        JsValue::UNDEFINED
    };
    let range = obj(&[("before_seq", before_seq.clone())]);

    let page_result = async {
        let res = request("readRoomPage", &[view.clone(), range]).await?;
        if !res.is_truthy() || !js_strict_eq(&read("active"), &view) {
            return Ok(None);
        }
        let max_before = if has_seq {
            before_seq
        } else {
            JsValue::from_f64(f64::INFINITY)
        };
        try_invoke(
            "validatePage",
            &[res.clone(), room_id, 0.into(), max_before],
        )?;
        Ok::<Option<JsValue>, JsValue>(Some(res))
    }
    .await;

    set(&view, "loading", &false.into());

    let res = match page_result {
        Ok(Some(res)) => res,
        Ok(None) => return Ok(()),
        Err(_) => {
            if js_strict_eq(&read("active"), &view) {
                let retry_room = room.clone();
                let retry_seq = seq.clone();
                let retry_archive = archive.clone();
                let retry = Closure::wrap(Box::new(move || -> JsValue {
                    let opts = obj(&[("archive", retry_archive.clone())]);
                    let plan = begin_open_room(retry_room.clone(), retry_seq.clone(), opts);
                    run_promise(None, async move {
                        if let Some(plan) = plan {
                            finish_open_room(plan).await?;
                        }
                        Ok(())
                    })
                }) as Box<dyn FnMut() -> JsValue>);
                call(&read("feedView"), "failed", &[retry.into_js_value()]);
            }
            return Ok(());
        }
    };

    if !js_strict_eq(&read("active"), &view) {
        return Ok(());
    }

    set(&view, "older", &get(&res, "has_more"));
    let head = if archive.is_truthy() {
        get(&view, "archiveHead")
    } else {
        get(&room, "last_seq")
    };
    let newer = has_seq && seq.as_f64().zip(head.as_f64()).is_some_and(|(s, h)| s < h);
    set(&view, "newer", &newer.into());

    invoke("renderWindow", &[view.clone(), get(&res, "messages")]);
    set(&view, "loaded", &true.into());
    set(&view, "box", &invoke("feedBox", &[]));

    if read("deltaEnabled").is_truthy() {
        invoke("scheduleDeltaScope", &[]);
    }
    if has_seq {
        invoke("focusPost", &[seq]);
    } else {
        let feed = id("feed");
        feed.set_scroll_top(feed.scroll_height());
        request("mark", std::slice::from_ref(&view)).await?;
        if js_strict_eq(&read("active"), &view) && !is_hidden(&id("read-all")) {
            let feed = id("feed");
            feed.set_scroll_top(feed.scroll_height());
        }
    }
    invoke("syncLatest", &[view]);
    Ok(())
}

pub(crate) async fn open_room_inner(
    room: JsValue,
    seq: JsValue,
    options: JsValue,
) -> Result<(), JsValue> {
    let Some(plan) = begin_open_room(room, seq, options) else {
        return Ok(());
    };
    finish_open_room(plan).await
}

struct MoveWindowPlan {
    view: JsValue,
    backward: bool,
    follow: bool,
}

fn should_defer_follow(view: &JsValue) -> bool {
    let ra = read("replyAlignment");
    (ra.is_truthy() && js_strict_eq(&get(&ra, "view"), view))
        || !invoke("atBottom", &[]).is_truthy()
}

fn begin_move_window(view: JsValue, backward: bool, follow: bool) -> Option<MoveWindowPlan> {
    if !view.is_truthy()
        || !get(&view, "loaded").is_truthy()
        || get(&view, "pending").is_truthy()
        || (follow && get(&view, "historical").is_truthy())
    {
        return None;
    }
    if !follow {
        invoke("clearReplyAlignment", &[]);
    }
    if follow && should_defer_follow(&view) {
        set_hidden(&id("newer"), false);
        invoke("syncLatest", &[view]);
        return None;
    }
    set(&view, "pending", &true.into());
    Some(MoveWindowPlan {
        view,
        backward,
        follow,
    })
}

async fn finish_move_window(plan: MoveWindowPlan) -> Result<(), JsValue> {
    let MoveWindowPlan {
        view,
        backward,
        follow,
    } = plan;
    let outcome = async {
        let range = if backward {
            obj(&[("before_seq", get(&view, "first"))])
        } else {
            obj(&[("after_seq", get(&view, "last"))])
        };
        let res = request("readRoomPage", &[view.clone(), range.clone()]).await?;
        if !res.is_truthy() || !js_strict_eq(&read("active"), &view) {
            return Ok(());
        }
        try_invoke(
            "validatePage",
            &[
                res.clone(),
                get(&view, "id"),
                get(&range, "after_seq"),
                get(&range, "before_seq"),
            ],
        )?;
        if follow && should_defer_follow(&view) {
            set_hidden(&id("newer"), false);
            invoke("syncLatest", std::slice::from_ref(&view));
            return Ok(());
        }
        let anchor_seq = if backward {
            get(&view, "first")
        } else {
            get(&view, "last")
        };
        let anchor = format!("msg-{}", js_to_string(&anchor_seq));
        let y_before = find(&anchor).map(|el| el.get_bounding_client_rect().top());

        let entries: js_sys::Map = get(&view, "entries").unchecked_into();
        let loaded = js_sys::Array::from(&entries.values());
        let messages: js_sys::Array = get(&res, "messages").unchecked_into();
        let joined = if backward {
            messages.concat(&loaded)
        } else {
            loaded.concat(&messages)
        };
        let window_size = read("WINDOW_SIZE").as_f64().unwrap_or(150.0) as u32;
        let len = joined.length();
        let trimmed = len > window_size;
        let has_more = get(&res, "has_more").is_truthy();
        let prev_older = get(&view, "older").is_truthy();
        let prev_newer = get(&view, "newer").is_truthy();
        let prev_hist = get(&view, "historical").is_truthy();

        let new_older = if backward {
            has_more
        } else {
            prev_older || trimmed
        };
        let new_newer = if backward {
            prev_newer || trimmed
        } else {
            has_more
        };
        let new_hist = new_newer || (backward && prev_hist);

        set(&view, "older", &new_older.into());
        set(&view, "newer", &new_newer.into());
        set(&view, "historical", &new_hist.into());

        let sliced = if backward {
            joined.slice(0, window_size)
        } else {
            joined.slice(len.saturating_sub(window_size), len)
        };
        invoke("renderWindow", &[view.clone(), sliced.into()]);

        let feed = id("feed");
        if follow && !new_newer {
            feed.set_scroll_top(feed.scroll_height());
        } else if let (Some(y), Some(anchor_el)) = (y_before, find(&anchor)) {
            let delta = anchor_el.get_bounding_client_rect().top() - y;
            let current = get(feed.as_ref(), "scrollTop").as_f64().unwrap_or(0.0);
            set(
                feed.as_ref(),
                "scrollTop",
                &JsValue::from_f64(current + delta),
            );
        }

        let following = invoke("atBottom", &[]).is_truthy() && !new_hist;
        set(&view, "following", &following.into());
        set(&view, "box", &invoke("feedBox", &[]));
        invoke("syncLatest", std::slice::from_ref(&view));
        if !follow {
            request("mark", std::slice::from_ref(&view)).await?;
        }
        Ok::<(), JsValue>(())
    }
    .await;

    set(&view, "pending", &false.into());
    outcome
}

fn wire_nav_buttons() {
    let older = id("older");
    let older_btn: JsValue = older.clone().into();
    let on_older = Closure::wrap(Box::new(move || -> JsValue {
        let view = read("active");
        let plan = begin_move_window(view, true, false);
        run_promise(Some(older_btn.clone()), async move {
            if let Some(plan) = plan {
                finish_move_window(plan).await?;
            }
            Ok(())
        })
    }) as Box<dyn FnMut() -> JsValue>);
    set(older.as_ref(), "onclick", &on_older.into_js_value());

    let newer = id("newer");
    let newer_btn: JsValue = newer.clone().into();
    let on_newer = Closure::wrap(Box::new(move || -> JsValue {
        let view = read("active");
        let plan = begin_move_window(view, false, false);
        run_promise(Some(newer_btn.clone()), async move {
            if let Some(plan) = plan {
                finish_move_window(plan).await?;
            }
            Ok(())
        })
    }) as Box<dyn FnMut() -> JsValue>);
    set(newer.as_ref(), "onclick", &on_newer.into_js_value());

    let latest = id("latest");
    let latest_el = latest.clone();
    let on_latest = Closure::wrap(Box::new(move || -> JsValue {
        let view = read("active");
        let feed = id("feed");
        if !view.is_truthy()
            || !get(&view, "loaded").is_truthy()
            || get(&view, "pending").is_truthy()
        {
            return JsValue::UNDEFINED;
        }
        invoke("clearReplyAlignment", &[]);
        if document().active_element().as_ref() == Some(&latest_el) {
            focus_prevent_scroll(&feed);
        }
        let btn_val: JsValue = latest_el.clone().into();
        let needs_fetch = invoke("hasNewerPosts", std::slice::from_ref(&view)).is_truthy();
        if needs_fetch {
            set(&view, "pending", &true.into());
        }
        run_promise(Some(btn_val), async move {
            if needs_fetch {
                let page_res = async {
                    let res = request("readRoomPage", std::slice::from_ref(&view)).await?;
                    if !res.is_truthy() || !js_strict_eq(&read("active"), &view) {
                        return Ok(false);
                    }
                    try_invoke("validatePage", &[res.clone(), get(&view, "id")])?;
                    set(&view, "older", &get(&res, "has_more"));
                    set(&view, "newer", &false.into());
                    invoke("renderWindow", &[view.clone(), get(&res, "messages")]);
                    Ok::<bool, JsValue>(true)
                }
                .await;
                set(&view, "pending", &false.into());
                if !page_res? {
                    return Ok(());
                }
            }
            set(&view, "target", &JsValue::UNDEFINED);
            set(&view, "historical", &false.into());
            set(&view, "following", &true.into());
            feed.set_scroll_top(feed.scroll_height());
            set(&view, "box", &invoke("feedBox", &[]));
            invoke("syncLatest", std::slice::from_ref(&view));
            request("mark", &[view]).await?;
            Ok(())
        })
    }) as Box<dyn FnMut() -> JsValue>);
    set(latest.as_ref(), "onclick", &on_latest.into_js_value());
}

fn wire_search() {
    let find_form = id("find");
    let on_submit = Closure::wrap(Box::new(move |event: web_sys::Event| {
        event.prevent_default();
        let query = js_trim(&get_input_value(&id("query"))).to_owned();
        if query.is_empty() {
            return;
        }
        let version = read("pageVersion");
        let snapshot = read("syncVersion");
        let submitter = event
            .dyn_ref::<web_sys::SubmitEvent>()
            .and_then(|se| se.submitter())
            .map(JsValue::from);

        run_spawn(submitter, async move {
            let op = if invoke("isOwner", &[]).is_truthy() {
                "admin_search"
            } else {
                "chat_search"
            };
            let res = request("api", &[op.into(), obj(&[("query", query.clone().into())])]).await?;
            let current_query = js_trim(&get_input_value(&id("query"))).to_owned();
            let current_page = call(&read("chatShell"), "page", &[]);
            if !js_strict_eq(&read("pageVersion"), &version)
                || current_query != query
                || current_page.as_string().as_deref() != Some("search")
            {
                return Ok(());
            }

            let rooms: js_sys::Array = read("rooms").unchecked_into();
            let messages: js_sys::Array = get(&res, "messages").unchecked_into();
            let hits = render_search_hits(&rooms, &messages);
            let hit_count = hits.len() as f64;
            let results = id("results");
            call(results.as_ref(), "replaceChildren", &hits);
            search_count(hit_count, get(&res, "has_more").is_truthy());

            if !js_strict_eq(&read("syncVersion"), &snapshot) {
                invoke("invalidate", &[0.into()]);
            }
            Ok(())
        });
    }) as Box<dyn FnMut(web_sys::Event)>);
    set(find_form.as_ref(), "onsubmit", &on_submit.into_js_value());
}

fn render_search_hits(rooms: &js_sys::Array, messages: &js_sys::Array) -> Vec<JsValue> {
    let stamp = read("stamp");
    let doc = document();
    let mut hits = Vec::new();
    for i in 0..messages.length() {
        let msg = messages.get(i);
        let msg_room_id = get(&msg, "room_id");
        let Some(room) = find_room_by_id(rooms, &msg_room_id) else {
            continue;
        };
        let Ok(el) = doc.create_element("button") else {
            continue;
        };
        let btn: web_sys::HtmlButtonElement = el.unchecked_into();
        btn.set_class_name("hit");
        btn.set_type("button");

        let btn_val: JsValue = btn.clone().into();
        let hit_room = room.clone();
        let hit_seq = get(&msg, "seq");
        let on_click = Closure::wrap(Box::new(move || -> JsValue {
            let plan = if hit_room.is_truthy() {
                begin_open_room(hit_room.clone(), hit_seq.clone(), JsValue::UNDEFINED)
            } else {
                None
            };
            let should_notice = !hit_room.is_truthy();
            run_promise(Some(btn_val.clone()), async move {
                if let Some(plan) = plan {
                    finish_open_room(plan).await?;
                } else if should_notice {
                    invoke("notice", &[t("room.refreshToLoad").into()]);
                }
                Ok(())
            })
        }) as Box<dyn FnMut() -> JsValue>);
        set(btn.as_ref(), "onclick", &on_click.into_js_value());

        let _ = btn.set_attribute("data-seq", &js_to_string(&get(&msg, "seq")));

        let Ok(meta) = doc.create_element("span") else {
            continue;
        };
        meta.set_class_name("meta");
        let room_name = get(&room, "name");
        let room_label = if room_name.is_truthy() {
            js_to_string(&room_name)
        } else {
            js_to_string(&msg_room_id)
        };
        let author = get(&msg, "author");
        let handle = js_to_string(&invoke("publicID", std::slice::from_ref(&author)));
        let _ = meta.append_with_str_1(&format!("# {} · @{}", room_label, handle));
        if get(&author, "deleted").is_truthy() {
            let badge: web_sys::Node = invoke("deletedAccountBadge", &[]).unchecked_into();
            let _ = meta.append_with_str_1(" ");
            let _ = meta.append_with_node_1(&badge);
        }
        let created = js_sys::Date::new(&get(&msg, "created_at"));
        let formatted = js_to_string(&call(&stamp, "format", &[created.into()]));
        let _ = meta.append_with_str_1(&format!(" · {}", formatted));

        let Ok(text_el) = doc.create_element("span") else {
            continue;
        };
        text_el.set_class_name("text");
        let body = get(&msg, "body");
        if !body.is_null() && !body.is_undefined() {
            text_el.set_text_content(Some(&js_to_string(&body)));
        }

        let _ = btn.append_with_node_2(&meta, &text_el);
        hits.push(btn.into());
    }
    hits
}

fn find_room_by_id(rooms: &js_sys::Array, room_id: &JsValue) -> Option<JsValue> {
    for i in 0..rooms.length() {
        let room = rooms.get(i);
        if js_strict_eq(&get(&room, "id"), room_id) {
            return Some(room);
        }
    }
    None
}

pub(crate) fn run_promise<F>(button: Option<JsValue>, fut: F) -> JsValue
where
    F: Future<Output = Result<(), JsValue>> + 'static,
{
    let session = read("sessionVersion");
    if let Some(ref btn) = button {
        set(btn, "disabled", &true.into());
    }
    future_to_promise(async move {
        if let Err(err) = fut.await {
            if js_strict_eq(&session, &read("sessionVersion")) {
                let explained = invoke("explain", &[err]);
                invoke("notice", &[explained]);
            }
        }
        if let Some(ref btn) = button {
            set(btn, "disabled", &false.into());
        }
        Ok(JsValue::UNDEFINED)
    })
    .into()
}

pub(crate) fn run_spawn<F>(button: Option<JsValue>, fut: F)
where
    F: Future<Output = Result<(), JsValue>> + 'static,
{
    let session = read("sessionVersion");
    if let Some(ref btn) = button {
        set(btn, "disabled", &true.into());
    }
    spawn_local(async move {
        if let Err(err) = fut.await {
            if js_strict_eq(&session, &read("sessionVersion")) {
                let explained = invoke("explain", &[err]);
                invoke("notice", &[explained]);
            }
        }
        if let Some(ref btn) = button {
            set(btn, "disabled", &false.into());
        }
    });
}

pub(crate) fn js_strict_eq(a: &JsValue, b: &JsValue) -> bool {
    if let (Some(na), Some(nb)) = (a.as_f64(), b.as_f64()) {
        return na == nb;
    }
    js_sys::Object::is(a, b)
}

pub(crate) fn is_safe_integer(val: &JsValue) -> bool {
    val.as_f64()
        .is_some_and(|n| n.is_finite() && n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_991.0)
}

pub(crate) fn nullish_default(val: &JsValue, fallback: JsValue) -> JsValue {
    if val.is_null() || val.is_undefined() {
        fallback
    } else {
        val.clone()
    }
}

pub(crate) fn js_trim(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || c == '\u{FEFF}')
}

pub(crate) fn js_to_string(val: &JsValue) -> String {
    if let Some(s) = val.as_string() {
        return s;
    }
    if val.is_undefined() {
        return "undefined".to_owned();
    }
    if val.is_null() {
        return "null".to_owned();
    }
    if let Some(b) = val.as_bool() {
        return if b { "true" } else { "false" }.to_owned();
    }
    if let Some(n) = val.as_f64() {
        return js_sys::Number::from(n)
            .to_string_with_radix(10)
            .map(String::from)
            .unwrap_or_default();
    }
    call(val, "toString", &[]).as_string().unwrap_or_default()
}

pub(crate) fn json_stringify(val: &JsValue) -> Option<String> {
    if val.is_undefined() {
        return None;
    }
    js_sys::JSON::stringify(val)
        .ok()
        .and_then(|s| s.as_string())
}

pub(crate) fn is_hidden(el: &web_sys::Element) -> bool {
    el.has_attribute("hidden")
}

pub(crate) fn set_hidden(el: &web_sys::Element, hidden: bool) {
    set(el.as_ref(), "hidden", &JsValue::from_bool(hidden));
}

pub(crate) fn is_disabled(el: &web_sys::Element) -> bool {
    get(el.as_ref(), "disabled").is_truthy()
}

pub(crate) fn focus_prevent_scroll(el: &web_sys::Element) {
    if let Some(html) = el.dyn_ref::<web_sys::HtmlElement>() {
        let options = web_sys::FocusOptions::new();
        options.set_prevent_scroll(true);
        let _ = html.focus_with_options(&options);
    }
}

pub(crate) fn get_input_value(el: &web_sys::Element) -> String {
    get(el.as_ref(), "value").as_string().unwrap_or_default()
}

pub(crate) fn get_body_value() -> String {
    get_input_value(&id("body"))
}

pub(crate) fn set_body_value(val: &JsValue) {
    set(id("body").as_ref(), "value", val);
}
