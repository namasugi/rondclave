use super::{
    as_safe_int, collection_size, ensure_map_prop, has_own, ignore_result_promise, is_hex64,
    is_plain_object_or_non_null_object, is_safe_integer, iter_values, js_error, js_number,
    json_stringify_opt, map_get, map_set, opt_get, person_id_valid, strict_eq, truthy,
};
use crate::dom::{get, set};
use crate::runtime;
use std::collections::HashSet;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

fn add_seq(seq_val: &JsValue, tracked_set: &mut HashSet<i64>, tracked_order: &mut Vec<i64>) {
    if let Some(seq) = as_safe_int(seq_val) {
        if seq > 0 && tracked_set.insert(seq) {
            tracked_order.push(seq);
        }
    }
}

fn add_person(p: &JsValue, people_set: &mut HashSet<String>, people_order: &mut Vec<String>) {
    let id_val = opt_get(p, "id");
    if let Some(id) = id_val.as_string() {
        if person_id_valid(&id) && people_set.insert(id.clone()) {
            people_order.push(id);
        }
    }
}

fn add_hit_children(
    container_id: &str,
    tracked_set: &mut HashSet<i64>,
    tracked_order: &mut Vec<i64>,
) {
    let Some(container) = runtime::find(container_id) else {
        return;
    };
    let children = container.children();
    let len = children.length();
    for i in 0..len {
        let Some(hit) = children.item(i) else {
            continue;
        };
        let seq_val = match hit.get_attribute("data-seq") {
            Some(s) => js_number(&JsValue::from_str(&s)),
            None => f64::NAN,
        };
        add_seq(&JsValue::from_f64(seq_val), tracked_set, tracked_order);
    }
}

#[wasm_bindgen(js_name = syncWatch)]
pub fn sync_watch(view: JsValue) -> JsValue {
    let mut tracked_set = HashSet::<i64>::new();
    let mut tracked_order = Vec::<i64>::new();
    let mut visible = Vec::<i64>::new();
    let mut receipts = Vec::<i64>::new();
    let mut people_set = HashSet::<String>::new();
    let mut people_order = Vec::<String>::new();

    let drafts = runtime::read("drafts");
    for draft in iter_values(&drafts) {
        let reply = opt_get(&draft, "reply");
        let target = if truthy(&reply) {
            reply
        } else {
            opt_get(&draft, "quote")
        };
        add_seq(
            &opt_get(&target, "seq"),
            &mut tracked_set,
            &mut tracked_order,
        );
    }

    add_hit_children("results", &mut tracked_set, &mut tracked_order);
    add_hit_children("sidebar-results", &mut tracked_set, &mut tracked_order);

    let room_info = runtime::read("roomInfo");
    let me = runtime::read("me");
    let me_id = opt_get(&me, "id");
    let view_is_truthy = truthy(&view);
    let view_archive = opt_get(&view, "archive");
    let full = view_is_truthy && !truthy(&view_archive) && truthy(&opt_get(&room_info, "visible"));

    if truthy(&opt_get(&view, "loaded")) && !truthy(&view_archive) {
        let feed = runtime::id("feed");
        let bounds = feed.get_bounding_client_rect();
        let bounds_top = bounds.top();
        let bounds_bottom = bounds.bottom();

        if let Some(viewer) = runtime::find("media-viewer") {
            if truthy(&get(viewer.as_ref(), "open")) {
                add_seq(
                    &opt_get(&view, "previewSeq"),
                    &mut tracked_set,
                    &mut tracked_order,
                );
            }
        }

        let created_by = opt_get(&opt_get(&view, "room"), "created_by");
        if let Some(id) = created_by.as_string() {
            if person_id_valid(&id) && people_set.insert(id.clone()) {
                people_order.push(id);
            }
        }
        add_person(&me, &mut people_set, &mut people_order);

        let entries = opt_get(&view, "entries");
        for msg in iter_values(&entries) {
            if get(&msg, "kind").as_string().as_deref() == Some("deleted") {
                continue;
            }
            let seq_val = get(&msg, "seq");
            add_seq(&seq_val, &mut tracked_set, &mut tracked_order);

            let reference = get(&msg, "reference");
            let ref_deleted = truthy(&opt_get(&reference, "deleted"));
            if !ref_deleted {
                add_seq(
                    &opt_get(&reference, "seq"),
                    &mut tracked_set,
                    &mut tracked_order,
                );
            }

            let author = get(&msg, "author");
            add_person(&author, &mut people_set, &mut people_order);
            if !ref_deleted {
                add_person(
                    &opt_get(&reference, "author"),
                    &mut people_set,
                    &mut people_order,
                );
            }

            let Some(seq) = as_safe_int(&seq_val) else {
                continue;
            };
            let msg_el_id = format!("msg-{seq}");
            let Some(row) = runtime::find(&msg_el_id) else {
                continue;
            };
            let region = row.get_bounding_client_rect();
            if region.bottom() <= bounds_top || region.top() >= bounds_bottom {
                continue;
            }

            visible.push(seq);
            if strict_eq(&opt_get(&author, "id"), &me_id) {
                receipts.push(seq);
            }

            let reactions = get(&msg, "reactions");
            if js_sys::Array::is_array(&reactions) {
                let arr = reactions.unchecked_into::<js_sys::Array>();
                for i in 0..arr.length() {
                    let reaction = arr.get(i);
                    let users = opt_get(&reaction, "users");
                    if js_sys::Array::is_array(&users) {
                        let uarr = users.unchecked_into::<js_sys::Array>();
                        for j in 0..uarr.length() {
                            add_person(&uarr.get(j), &mut people_set, &mut people_order);
                        }
                    }
                }
            }
        }
    }

    if !view_is_truthy && tracked_order.is_empty() {
        return JsValue::UNDEFINED;
    }

    let in_view: HashSet<i64> = visible.iter().copied().collect();
    let for_hidden: Vec<i64> = tracked_order
        .into_iter()
        .filter(|seq| !in_view.contains(seq))
        .collect();

    let hidden_cap = 512usize.saturating_sub(visible.len());
    let split_at = hidden_cap.min(for_hidden.len());
    let (included, overflow_slice) = for_hidden.split_at(split_at);

    let mut tracked_out = Vec::with_capacity(visible.len() + included.len());
    tracked_out.extend_from_slice(&visible);
    tracked_out.extend_from_slice(included);
    tracked_out.sort_unstable();

    visible.sort_unstable();
    receipts.sort_unstable();

    let tracked_js = js_sys::Array::new_with_length(tracked_out.len() as u32);
    for (i, seq) in tracked_out.iter().enumerate() {
        tracked_js.set(i as u32, JsValue::from_f64(*seq as f64));
    }

    let visible_js = js_sys::Array::new_with_length(visible.len() as u32);
    for (i, seq) in visible.iter().enumerate() {
        visible_js.set(i as u32, JsValue::from_f64(*seq as f64));
    }

    let receipts_js = js_sys::Array::new_with_length(receipts.len() as u32);
    for (i, seq) in receipts.iter().enumerate() {
        receipts_js.set(i as u32, JsValue::from_f64(*seq as f64));
    }

    let profile_overflow = !full && people_order.len() > 300;
    let people_js = js_sys::Array::new();
    if !full {
        let mut head: Vec<String> = people_order.into_iter().take(300).collect();
        head.sort();
        for id in head {
            people_js.push(&JsValue::from_str(&id));
        }
    }

    let overflow_js = js_sys::Array::new_with_length(overflow_slice.len() as u32);
    for (i, seq) in overflow_slice.iter().enumerate() {
        overflow_js.set(i as u32, JsValue::from_f64(*seq as f64));
    }

    let watch = runtime::obj(&[
        ("room_id", opt_get(&view, "id")),
        ("archive_version", opt_get(&view_archive, "version")),
        ("tracked", tracked_js.into()),
        ("visible", visible_js.into()),
        ("receipts", receipts_js.into()),
        ("people", people_js.into()),
        ("roster", JsValue::from_bool(full)),
    ]);

    let watch_state = runtime::read("watchState");
    if truthy(&watch_state) && strict_eq(&get(&watch_state, "view"), &view) {
        set(&watch, "revision", &get(&watch_state, "revision"));
    }

    runtime::obj(&[
        ("watch", watch),
        ("overflow", overflow_js.into()),
        ("profileOverflow", JsValue::from_bool(profile_overflow)),
        ("view", view.clone()),
        ("reactionVersion", opt_get(&view, "reactionVersion")),
        ("rosterGeneration", runtime::read("rosterGeneration")),
        ("pageVersion", runtime::read("pageVersion")),
    ])
}

#[wasm_bindgen(js_name = syncReceiptCounts)]
pub fn sync_receipt_counts(view: JsValue, counts: JsValue, ai_counts: JsValue) {
    let mut seq_set = HashSet::<String>::new();
    let mut seq_order = Vec::<String>::new();
    for source in [&counts, &ai_counts] {
        if !source.is_null() && !source.is_undefined() && source.is_object() {
            let keys = js_sys::Object::keys(source.unchecked_ref::<js_sys::Object>());
            for i in 0..keys.length() {
                if let Some(k) = keys.get(i).as_string() {
                    if seq_set.insert(k.clone()) {
                        seq_order.push(k);
                    }
                }
            }
        }
    }

    let me_id = opt_get(&runtime::read("me"), "id");
    let entries = opt_get(&view, "entries");
    let receipts = opt_get(&view, "receipts");
    let ai_receipts = opt_get(&view, "aiReceipts");

    for seq_str in seq_order {
        let seq = js_number(&JsValue::from_str(&seq_str));
        let seq_key = JsValue::from_f64(seq);
        let msg = map_get(&entries, &seq_key);
        if !strict_eq(&opt_get(&opt_get(&msg, "author"), "id"), &me_id)
            || get(&msg, "kind").as_string().as_deref() != Some("text")
        {
            continue;
        }

        let row = runtime::find(&format!(
            "msg-{}",
            js_sys::Number::from(seq)
                .to_string_with_radix(10)
                .ok()
                .and_then(|s| s.as_string())
                .unwrap_or_else(|| seq_str.clone())
        ));
        if has_own(&counts, &seq_str) {
            let n = get(&counts, &seq_str);
            if let Some(num) = as_safe_int(&n) {
                if num >= 0 {
                    map_set(&receipts, &seq_key, &n);
                    if let Some(label) = row
                        .as_ref()
                        .and_then(|r| r.query_selector(".read-count").ok().flatten())
                    {
                        let text = runtime::invoke("receiptLabel", &[n]);
                        let text_str = text.as_string().unwrap_or_default();
                        if label.text_content().as_deref() != Some(text_str.as_str()) {
                            label.set_text_content(Some(&text_str));
                        }
                    }
                }
            }
        }
        if has_own(&ai_counts, &seq_str) {
            let ai_n = get(&ai_counts, &seq_str);
            if let Some(num) = as_safe_int(&ai_n) {
                if num >= 0 {
                    map_set(&ai_receipts, &seq_key, &ai_n);
                }
            }
        }

        let mark_node: JsValue = row
            .as_ref()
            .and_then(|r| r.query_selector(".ai-read-mark").ok().flatten())
            .map(JsValue::from)
            .unwrap_or(JsValue::UNDEFINED);
        let total = map_get(&receipts, &seq_key);
        let total_arg = if truthy(&total) {
            total
        } else {
            JsValue::from_f64(0.0)
        };
        let ai_total = map_get(&ai_receipts, &seq_key);
        let ai_arg = if truthy(&ai_total) {
            ai_total
        } else {
            JsValue::from_f64(0.0)
        };
        runtime::invoke("applyAiReadMark", &[mark_node, total_arg, ai_arg]);
    }
}

#[wasm_bindgen(js_name = applySyncWatch)]
pub fn apply_sync_watch(data: JsValue, snapshot: JsValue) -> js_sys::Promise {
    wasm_bindgen_futures::future_to_promise(
        async move { apply_sync_watch_inner(data, snapshot).await },
    )
}

pub(crate) async fn apply_sync_watch_inner(
    data: JsValue,
    snapshot: JsValue,
) -> Result<JsValue, JsValue> {
    if !truthy(&data) || !truthy(&snapshot) {
        return Ok(JsValue::UNDEFINED);
    }
    let view = get(&snapshot, "view");
    let page_version = get(&snapshot, "pageVersion");
    let revision = get(&data, "revision");
    let pane = get(&data, "data");
    let watch = get(&snapshot, "watch");

    if !strict_eq(&runtime::read("active"), &view)
        || !strict_eq(&runtime::read("pageVersion"), &page_version)
        || !is_hex64(&revision)
        || (pane.is_null() && !strict_eq(&revision, &opt_get(&watch, "revision")))
    {
        return Ok(JsValue::UNDEFINED);
    }

    let mut apply_revision = true;
    if truthy(&pane) {
        let unavailable = get(&pane, "unavailable");
        if !js_sys::Array::is_array(&unavailable) {
            return Err(js_error("watch"));
        }
        let unavailable_arr = unavailable.unchecked_into::<js_sys::Array>();
        let unavailable_set = js_sys::Set::new(&unavailable_arr);
        runtime::invoke("applyDeletions", &[unavailable_set.clone().into()]);

        if truthy(&view) && !truthy(&opt_get(&view, "archive")) {
            let snap_reaction_ver = get(&snapshot, "reactionVersion");
            let reacting = get(&view, "reacting");
            if strict_eq(&get(&view, "reactionVersion"), &snap_reaction_ver)
                && collection_size(&reacting) == 0
            {
                let updates = if truthy(&get(&pane, "reactions_overflow"))
                    && !truthy(&runtime::read("deltaEnabled"))
                {
                    let visible_val = opt_get(&watch, "visible");
                    let filtered = js_sys::Array::new();
                    if js_sys::Array::is_array(&visible_val) {
                        let varr = visible_val.unchecked_into::<js_sys::Array>();
                        for i in 0..varr.length() {
                            let seq = varr.get(i);
                            if !unavailable_set.has(&seq) {
                                filtered.push(&seq);
                            }
                        }
                    }
                    runtime::request("readReactions", &[filtered.into()]).await?
                } else {
                    let r = get(&pane, "reactions");
                    if truthy(&r) {
                        r
                    } else {
                        js_sys::Array::new().into()
                    }
                };

                if strict_eq(&runtime::read("active"), &view)
                    && strict_eq(&get(&view, "reactionVersion"), &snap_reaction_ver)
                    && js_sys::Array::is_array(&updates)
                {
                    let uarr = updates.unchecked_into::<js_sys::Array>();
                    let entries = get(&view, "entries");
                    for i in 0..uarr.length() {
                        let item = uarr.get(i);
                        let msg = map_get(&entries, &opt_get(&item, "seq"));
                        if !truthy(&msg)
                            || get(&msg, "kind").as_string().as_deref() == Some("deleted")
                        {
                            continue;
                        }
                        let new_reactions = get(&item, "reactions");
                        let old_reactions = get(&msg, "reactions");
                        if json_stringify_opt(&new_reactions) == json_stringify_opt(&old_reactions)
                        {
                            continue;
                        }
                        set(&msg, "reactions", &new_reactions);
                        runtime::invoke("updateReactions", &[view.clone(), msg]);
                    }
                }
            } else {
                apply_revision = false;
            }

            if !strict_eq(&runtime::read("active"), &view) {
                return Ok(JsValue::UNDEFINED);
            }

            sync_receipt_counts(
                view.clone(),
                get(&pane, "receipts"),
                get(&pane, "ai_receipts"),
            );

            let deleted_agents = get(&pane, "deleted_agents");
            if js_sys::Array::is_array(&deleted_agents) {
                let arr = deleted_agents.unchecked_into::<js_sys::Array>();
                for i in 0..arr.length() {
                    runtime::invoke("applyDeletedAgent", &[arr.get(i)]);
                }
            }

            let edits = get(&pane, "edits");
            if is_plain_object_or_non_null_object(&edits) {
                let handled = ensure_map_prop(&view, "handledEdits");
                let entries = get(&view, "entries");
                let edit_entries = js_sys::Object::entries(edits.unchecked_ref());
                for i in 0..edit_entries.length() {
                    let pair = js_sys::Array::from(&edit_entries.get(i));
                    let seq_str = pair.get(0);
                    let edited_at = pair.get(1);
                    let seq = js_number(&seq_str);
                    let seq_js = JsValue::from_f64(seq);
                    if !is_safe_integer(&seq_js) || seq < 1.0 || !edited_at.is_string() {
                        continue;
                    }
                    if strict_eq(&map_get(&handled, &seq_js), &edited_at) {
                        continue;
                    }
                    let entry = map_get(&entries, &seq_js);
                    let matches_loaded = truthy(&entry)
                        && get(&entry, "kind").as_string().as_deref() == Some("text")
                        && !strict_eq(&get(&entry, "edited_at"), &edited_at);
                    let matches_quote = !truthy(&entry)
                        && iter_values(&entries).into_iter().any(|m| {
                            let reference = get(&m, "reference");
                            truthy(&reference)
                                && !truthy(&get(&reference, "deleted"))
                                && strict_eq(&get(&reference, "seq"), &seq_js)
                        });
                    if matches_loaded || matches_quote {
                        let pending = ensure_map_prop(&view, "pendingEdits");
                        map_set(&pending, &seq_js, &edited_at);
                    }
                }
            }

            if !strict_eq(
                &runtime::read("rosterGeneration"),
                &get(&snapshot, "rosterGeneration"),
            ) {
                apply_revision = false;
            } else if truthy(&get(&pane, "roster_overflow"))
                || truthy(&get(&snapshot, "profileOverflow"))
            {
                if !truthy(&runtime::read("deltaEnabled")) {
                    ignore_result_promise(runtime::try_invoke(
                        "participants",
                        &[JsValue::from_bool(true), get(&view, "id")],
                    ));
                }
            } else {
                let people = get(&pane, "people");
                if js_sys::Array::is_array(&people) {
                    let is_roster = truthy(&opt_get(&watch, "roster"));
                    let room_info = runtime::read("roomInfo");
                    if is_roster && truthy(&opt_get(&room_info, "visible")) {
                        runtime::invoke("acceptParticipants", &[people, get(&view, "id")]);
                    } else if !is_roster {
                        let people_arr = people.clone().unchecked_into::<js_sys::Array>();
                        let present = js_sys::Set::default();
                        for i in 0..people_arr.length() {
                            present.add(&opt_get(&people_arr.get(i), "id"));
                        }
                        let watched_people = opt_get(&watch, "people");
                        if js_sys::Array::is_array(&watched_people) {
                            let warr = watched_people.clone().unchecked_into::<js_sys::Array>();
                            for i in 0..warr.length() {
                                let id = warr.get(i);
                                if !present.has(&id) {
                                    runtime::invoke("invalidateProfile", &[id]);
                                }
                            }
                        }
                        for i in 0..people_arr.length() {
                            let p = people_arr.get(i);
                            let av = get(&p, "avatar_version");
                            let av_arg = if av.is_null() || av.is_undefined() {
                                JsValue::NULL
                            } else {
                                av
                            };
                            runtime::invoke("setProfile", &[get(&p, "id"), av_arg]);
                        }
                        runtime::invoke(
                            "syncDisplayNames",
                            &[view.clone(), people, watched_people],
                        );
                    }
                }
            }
        }
    }

    if strict_eq(&runtime::read("active"), &view)
        && strict_eq(&runtime::read("pageVersion"), &page_version)
    {
        let next_state = if apply_revision {
            runtime::obj(&[("view", view.clone()), ("revision", revision)])
        } else {
            JsValue::UNDEFINED
        };
        runtime::write("watchState", &next_state);
    }

    let overflow = get(&snapshot, "overflow");
    if js_sys::Array::is_array(&overflow) {
        let arr = overflow.unchecked_into::<js_sys::Array>();
        let mut i = 0u32;
        while !truthy(&runtime::read("deltaEnabled")) && i < arr.length() {
            if !strict_eq(&runtime::read("active"), &view)
                || !strict_eq(&runtime::read("pageVersion"), &page_version)
            {
                break;
            }
            let end = (i + 100).min(arr.length());
            let slice = arr.slice(i, end);
            let res = runtime::request(
                "api",
                &[
                    JsValue::from_str("chat_reactions"),
                    runtime::obj(&[
                        ("seqs", slice.into()),
                        ("deleted_only", JsValue::from_bool(true)),
                    ]),
                ],
            )
            .await?;
            if strict_eq(&runtime::read("active"), &view)
                && strict_eq(&runtime::read("pageVersion"), &page_version)
            {
                let deleted_set = js_sys::Set::default();
                if js_sys::Array::is_array(&res) {
                    let rarr = res.unchecked_into::<js_sys::Array>();
                    for j in 0..rarr.length() {
                        let r = rarr.get(j);
                        if truthy(&get(&r, "deleted")) {
                            deleted_set.add(&get(&r, "seq"));
                        }
                    }
                }
                runtime::invoke("applyDeletions", &[deleted_set.into()]);
            }
            i += 100;
        }
    }

    Ok(JsValue::UNDEFINED)
}
