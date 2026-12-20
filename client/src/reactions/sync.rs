use std::future::Future;
use std::pin::Pin;

use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{future_to_promise, JsFuture};
use web_sys::HtmlDialogElement;

use crate::{dom, runtime};

use super::{
    can_write_room, close_actions, find_reaction, is_active_view, is_mine, me_id, msg_is_deleted,
    press_reaction_start, release_press_state, same_value, seq_to_string, update_reactions,
    view_entry,
};

fn bump_reaction_version(view: &JsValue) -> f64 {
    let next = dom::get(view, "reactionVersion").as_f64().unwrap_or(0.0) + 1.0;
    dom::set(view, "reactionVersion", &JsValue::from_f64(next));
    next
}

fn json_string_key(value: &JsValue) -> Option<String> {
    if value.is_undefined() {
        return None;
    }
    js_sys::JSON::stringify(value)
        .ok()
        .and_then(|s| s.as_string())
}

fn js_number_from_attr(value: Option<String>) -> JsValue {
    let Some(s) = value else {
        return JsValue::from_f64(f64::NAN);
    };
    if let Ok(ctor) = js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str("Number")) {
        if let Some(f) = ctor.dyn_ref::<js_sys::Function>() {
            if let Ok(num) = f.call1(&JsValue::UNDEFINED, &JsValue::from_str(&s)) {
                return num;
            }
        }
    }
    let trimmed = s.trim();
    if trimmed.is_empty() {
        JsValue::from_f64(0.0)
    } else {
        JsValue::from_f64(trimmed.parse::<f64>().unwrap_or(f64::NAN))
    }
}

fn deleted_seq_set(updates: &js_sys::Array) -> js_sys::Set {
    let set = js_sys::Set::new(&JsValue::UNDEFINED);
    for i in 0..updates.length() {
        let item = updates.get(i);
        if dom::get(&item, "deleted").is_truthy() {
            set.add(&dom::get(&item, "seq"));
        }
    }
    set
}

fn read_reactions_boxed(
    seqs: js_sys::Array,
) -> Pin<Box<dyn Future<Output = Result<JsValue, JsValue>>>> {
    Box::pin(async move {
        let payload = runtime::obj(&[("seqs", seqs.clone().into())]);
        let req = runtime::request("api", &[JsValue::from_str("chat_reactions"), payload]).await;
        match req {
            Ok(val) => Ok(val),
            Err(error) => {
                let code = dom::get(&error, "code");
                if code.as_string().as_deref() != Some("TOO_LONG") || seqs.length() < 2 {
                    return Err(error);
                }
                let split = seqs.length() >> 1;
                let left_arr = seqs.slice(0, split);
                let right_arr = seqs.slice(split, seqs.length());
                let left = read_reactions_boxed(left_arr).await?;
                let right = read_reactions_boxed(right_arr).await?;
                let left_js = left
                    .dyn_into::<js_sys::Array>()
                    .unwrap_or_else(|_| js_sys::Array::new());
                let right_js = right
                    .dyn_into::<js_sys::Array>()
                    .unwrap_or_else(|_| js_sys::Array::new());
                Ok(left_js.concat(&right_js).into())
            }
        }
    })
}

fn start_read_reactions(
    seqs: js_sys::Array,
) -> Pin<Box<dyn Future<Output = Result<JsValue, JsValue>>>> {
    let payload = runtime::obj(&[("seqs", seqs.clone().into())]);
    let first = runtime::try_invoke("api", &[JsValue::from_str("chat_reactions"), payload]);
    Box::pin(async move {
        let res = match first {
            Ok(val) => {
                if let Some(promise) = val.dyn_ref::<js_sys::Promise>().cloned() {
                    JsFuture::from(promise).await
                } else {
                    Ok(val)
                }
            }
            Err(err) => Err(err),
        };
        match res {
            Ok(val) => Ok(val),
            Err(error) => {
                let code = dom::get(&error, "code");
                if code.as_string().as_deref() != Some("TOO_LONG") || seqs.length() < 2 {
                    return Err(error);
                }
                let split = seqs.length() >> 1;
                let left_arr = seqs.slice(0, split);
                let right_arr = seqs.slice(split, seqs.length());
                let left = read_reactions_boxed(left_arr).await?;
                let right = read_reactions_boxed(right_arr).await?;
                let left_js = left
                    .dyn_into::<js_sys::Array>()
                    .unwrap_or_else(|_| js_sys::Array::new());
                let right_js = right
                    .dyn_into::<js_sys::Array>()
                    .unwrap_or_else(|_| js_sys::Array::new());
                Ok(left_js.concat(&right_js).into())
            }
        }
    })
}

#[wasm_bindgen(js_name = "readReactions")]
pub fn read_reactions(seqs: JsValue) -> js_sys::Promise {
    let arr = seqs
        .dyn_into::<js_sys::Array>()
        .unwrap_or_else(|_| js_sys::Array::new());
    future_to_promise(start_read_reactions(arr))
}

#[wasm_bindgen(js_name = "pollReactions")]
pub fn poll_reactions(view: JsValue) -> js_sys::Promise {
    let reacting = dom::get(&view, "reacting");
    let reacting_size = dom::get(&reacting, "size").as_f64().unwrap_or(0.0);
    if !is_active_view(&view) || dom::get(&view, "archive").is_truthy() || reacting_size != 0.0 {
        return js_sys::Promise::resolve(&JsValue::UNDEFINED);
    }

    let tracked = js_sys::Set::new(&JsValue::UNDEFINED);
    let visible = js_sys::Array::new();

    let drafts = runtime::read("drafts");
    if drafts.is_truthy() {
        let iter = dom::call(&drafts, "values", &[]);
        while let Ok(step) = js_sys::Reflect::get(&iter, &JsValue::from_str("next")) {
            let Some(next_fn) = step.dyn_ref::<js_sys::Function>() else {
                break;
            };
            let Ok(res) = next_fn.call0(&iter) else {
                break;
            };
            if dom::get(&res, "done").is_truthy() {
                break;
            }
            let draft = dom::get(&res, "value");
            let reply = dom::get(&draft, "reply");
            let target = if reply.is_truthy() {
                reply
            } else {
                dom::get(&draft, "quote")
            };
            if target.is_truthy() {
                tracked.add(&dom::get(&target, "seq"));
            }
        }
    }

    let results_el = runtime::id("results");
    let children = results_el.children();
    for i in 0..children.length() {
        if let Some(hit) = children.item(i) {
            tracked.add(&js_number_from_attr(hit.get_attribute("data-seq")));
        }
    }

    if dom::get(&view, "loaded").is_truthy() {
        let bounds = runtime::id("feed").get_bounding_client_rect();
        let viewer = runtime::find("media-viewer");
        let viewer_open = viewer
            .and_then(|v| v.dyn_into::<HtmlDialogElement>().ok())
            .is_some_and(|d| d.open());
        if viewer_open {
            let preview_seq = dom::get(&view, "previewSeq");
            if preview_seq.is_truthy() {
                tracked.add(&preview_seq);
            }
        }
        let entries = dom::get(&view, "entries");
        if entries.is_truthy() {
            let iter = dom::call(&entries, "values", &[]);
            while let Ok(step) = js_sys::Reflect::get(&iter, &JsValue::from_str("next")) {
                let Some(next_fn) = step.dyn_ref::<js_sys::Function>() else {
                    break;
                };
                let Ok(res) = next_fn.call0(&iter) else {
                    break;
                };
                if dom::get(&res, "done").is_truthy() {
                    break;
                }
                let msg = dom::get(&res, "value");
                if msg_is_deleted(&msg) {
                    continue;
                }
                let seq = dom::get(&msg, "seq");
                tracked.add(&seq);
                let reference = dom::get(&msg, "reference");
                if reference.is_truthy() && !dom::get(&reference, "deleted").is_truthy() {
                    tracked.add(&dom::get(&reference, "seq"));
                }
                if let Some(row) = runtime::find(&format!("msg-{}", seq_to_string(&seq))) {
                    let region = row.get_bounding_client_rect();
                    if region.bottom() > bounds.top() && region.top() < bounds.bottom() {
                        visible.push(&seq);
                    }
                }
            }
        }
    }

    let visible_version = if visible.length() > 0 {
        let version = bump_reaction_version(&view);
        Some((version, start_read_reactions(visible)))
    } else {
        None
    };

    future_to_promise(async move {
        if let Some((version, read_fut)) = visible_version {
            let updates_val = read_fut.await?;
            if !is_active_view(&view) {
                return Ok(JsValue::UNDEFINED);
            }
            if let Some(updates) = updates_val.dyn_ref::<js_sys::Array>() {
                let _ = runtime::invoke("applyDeletions", &[deleted_seq_set(updates).into()]);
                for i in 0..updates.length() {
                    let result = updates.get(i);
                    let seq = dom::get(&result, "seq");
                    tracked.delete(&seq);
                    let msg = view_entry(&view, &seq);
                    let cur_version = dom::get(&view, "reactionVersion").as_f64().unwrap_or(0.0);
                    if cur_version != version || !msg.is_truthy() || msg_is_deleted(&msg) {
                        continue;
                    }
                    let next_reactions = dom::get(&result, "reactions");
                    let prev_reactions = dom::get(&msg, "reactions");
                    if json_string_key(&next_reactions) == json_string_key(&prev_reactions) {
                        continue;
                    }
                    dom::set(&msg, "reactions", &next_reactions);
                    update_reactions(view.clone(), msg, JsValue::UNDEFINED, JsValue::UNDEFINED);
                }
            }
        }

        let hidden = js_sys::Array::from(&tracked);
        let len = hidden.length();
        let mut i = 0;
        while i < len {
            let end = (i + 100).min(len);
            let slice = hidden.slice(i, end);
            let payload = runtime::obj(&[
                ("seqs", slice.into()),
                ("deleted_only", JsValue::from_bool(true)),
            ]);
            let updates_val =
                runtime::request("api", &[JsValue::from_str("chat_reactions"), payload]).await?;
            if let Some(updates) = updates_val.dyn_ref::<js_sys::Array>() {
                let _ = runtime::invoke("applyDeletions", &[deleted_seq_set(updates).into()]);
            }
            i += 100;
        }
        Ok(JsValue::UNDEFINED)
    })
}

async fn await_after_picker(after_picker: &JsValue) {
    if after_picker.is_truthy() {
        let _ = JsFuture::from(js_sys::Promise::resolve(after_picker)).await;
    }
}

#[wasm_bindgen(js_name = "react")]
pub fn react(
    view: JsValue,
    msg: JsValue,
    emoji: JsValue,
    after_picker: JsValue,
    source: JsValue,
) -> js_sys::Promise {
    if !msg.is_truthy() || msg_is_deleted(&msg) {
        return js_sys::Promise::resolve(&JsValue::UNDEFINED);
    }
    let seq = dom::get(&msg, "seq");
    let reacting = dom::get(&view, "reacting");
    let already_reacting =
        reacting.is_truthy() && dom::call(&reacting, "has", std::slice::from_ref(&seq)).is_truthy();
    if !is_active_view(&view) || already_reacting || !can_write_room(&dom::get(&view, "room")) {
        return js_sys::Promise::resolve(&JsValue::UNDEFINED);
    }

    let emoji_str = emoji.as_string().unwrap_or_default();
    let existing = dom::get(&msg, "reactions")
        .dyn_into::<js_sys::Array>()
        .ok()
        .and_then(|arr| find_reaction(&arr, &emoji_str))
        .unwrap_or(JsValue::UNDEFINED);
    let target = !is_mine(&existing);

    let finish_pick = if target {
        let emoji_mod = dom::get(&js_sys::global(), "RondclaveEmoji");
        if emoji_mod.is_truthy() {
            let tracked = dom::call(&emoji_mod, "track", &[me_id(), emoji.clone()]);
            tracked.dyn_into::<js_sys::Function>().ok()
        } else {
            None
        }
    } else {
        None
    };

    let _ = dom::call(&reacting, "add", std::slice::from_ref(&seq));
    bump_reaction_version(&view);
    let press_guard = press_reaction_start(&source);

    let payload = runtime::obj(&[
        ("seq", seq.clone()),
        ("emoji", emoji.clone()),
        ("active", JsValue::from_bool(target)),
    ]);
    let initial_call = runtime::try_invoke("api", &[JsValue::from_str("chat_react"), payload]);

    future_to_promise(async move {
        let mut confirmed = false;
        let outcome: Result<JsValue, JsValue> = async {
            let api_res = match initial_call {
                Ok(val) => {
                    if let Some(promise) = val.dyn_ref::<js_sys::Promise>().cloned() {
                        JsFuture::from(promise).await
                    } else {
                        Ok(val)
                    }
                }
                Err(err) => Err(err),
            };
            let result = match api_res {
                Ok(val) => val,
                Err(error) => {
                    let is_rejected =
                        runtime::invoke("rejected", std::slice::from_ref(&error)).is_truthy();
                    if !is_active_view(&view) || is_rejected {
                        await_after_picker(&after_picker).await;
                        return Err(error);
                    }
                    let seq_arr = js_sys::Array::of1(&seq);
                    let fallback = match read_reactions_boxed(seq_arr).await {
                        Ok(val) => val,
                        Err(e) => {
                            await_after_picker(&after_picker).await;
                            return Err(e);
                        }
                    };
                    fallback
                        .dyn_ref::<js_sys::Array>()
                        .map(|arr| arr.get(0))
                        .unwrap_or(JsValue::UNDEFINED)
                }
            };

            await_after_picker(&after_picker).await;
            let current = view_entry(&view, &seq);
            if !is_active_view(&view) || !current.is_truthy() || msg_is_deleted(&current) {
                return Ok(JsValue::UNDEFINED);
            }
            let reactions_val = dom::get(&result, "reactions");
            if !same_value(&dom::get(&result, "seq"), &seq)
                || !js_sys::Array::is_array(&reactions_val)
            {
                return Err(js_sys::Error::new("reaction").into());
            }
            if dom::get(&result, "deleted").is_truthy() {
                let set = js_sys::Set::new(&JsValue::UNDEFINED);
                set.add(&seq);
                return runtime::try_invoke("applyDeletions", &[set.into()]);
            }
            dom::set(&current, "reactions", &reactions_val);
            let reactions_arr: js_sys::Array = reactions_val.unchecked_into();
            let found = find_reaction(&reactions_arr, &emoji_str).unwrap_or(JsValue::UNDEFINED);
            confirmed = is_mine(&found) == target;
            let article = runtime::find(&format!("msg-{}", seq_to_string(&seq)));
            if let Some(ref art) = article {
                if art.query_selector(".action-menu").ok().flatten().is_some() {
                    close_actions(JsValue::from_bool(true));
                }
            }
            let root_arg = article.map(JsValue::from).unwrap_or(JsValue::NULL);
            let changed_arg = if confirmed {
                emoji.clone()
            } else {
                JsValue::UNDEFINED
            };
            update_reactions(view.clone(), current, root_arg, changed_arg);
            if !confirmed {
                let _ = runtime::invoke(
                    "notice",
                    &[JsValue::from_str(&dom::t("message.reactionUnconfirmed"))],
                );
            }
            Ok(JsValue::UNDEFINED)
        }
        .await;

        let _ = dom::call(&reacting, "delete", &[seq]);
        if let Some((el, contact)) = press_guard {
            release_press_state(&el, &contact);
        }
        if let Some(finish) = finish_pick {
            let _ = finish.call1(&JsValue::UNDEFINED, &JsValue::from_bool(confirmed));
        }
        outcome
    })
}
