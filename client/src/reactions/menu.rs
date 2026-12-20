use std::collections::HashSet;

use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlElement, KeyboardEvent, ScrollIntoViewOptions, ScrollLogicalPosition};

use crate::{dom, runtime};

use super::{
    can_pin, can_write_room, close_actions, editable, el, focus_no_scroll, icon, is_active_view,
    js_string, make_button, me_id, msg_is_deleted, my_emoji_set, run_action, same_value,
    seq_to_string, start_reference, update_reactions, view_entry,
};

const DEFAULT_SHORTCUTS: &[&str] = &["👍", "❤️", "😂", "🎉", "👀", "🙏", "🔥"];

fn set_picker_tab(picker: &Element, target: &Element) {
    let children = picker.children();
    for i in 0..children.length() {
        if let Some(item) = children.item(i) {
            if let Some(html) = item.dyn_ref::<HtmlElement>() {
                let is_target = js_sys::Object::is(item.as_ref(), target.as_ref());
                html.set_tab_index(if is_target { 0 } else { -1 });
            }
        }
    }
}

#[wasm_bindgen(js_name = "actionMenu")]
pub fn action_menu(view: JsValue, msg: JsValue, trigger: JsValue) {
    let Some(trigger_el) = trigger.dyn_ref::<Element>() else {
        return;
    };
    let was_open = trigger_el.get_attribute("aria-expanded").as_deref() == Some("true");
    close_actions(JsValue::from_bool(false));
    if was_open || !is_active_view(&view) || msg_is_deleted(&msg) {
        return;
    }
    let source = trigger_el.get_bounding_client_rect();
    let _ = trigger_el.set_attribute("aria-expanded", "true");
    dom::set(&view, "following", &JsValue::from_bool(false));

    let msg_seq = dom::get(&msg, "seq");
    let menu = el("div", "action-menu", None);
    menu.set_id(&format!("actions-{}", seq_to_string(&msg_seq)));
    let list = el("div", "action-menu-list", None);

    let room = dom::get(&view, "room");
    let can_write = can_write_room(&room);
    if can_write {
        let picker = el("div", "emoji-picker", None);
        let _ = picker.set_attribute("role", "toolbar");

        let global = js_sys::global();
        let emoji_mod = dom::get(&global, "RondclaveEmoji");
        let mut seen = HashSet::new();
        let mut shortcuts = Vec::with_capacity(7);
        if emoji_mod.is_truthy() {
            let recent_val = dom::call(&emoji_mod, "recent", &[me_id()]);
            if let Some(recent) = recent_val.dyn_ref::<js_sys::Array>() {
                for i in 0..recent.length() {
                    if shortcuts.len() >= 7 {
                        break;
                    }
                    let glyph = js_string(&recent.get(i));
                    if seen.insert(glyph.clone()) {
                        shortcuts.push(glyph);
                    }
                }
            }
        }
        for &glyph in DEFAULT_SHORTCUTS {
            if shortcuts.len() >= 7 {
                break;
            }
            if seen.insert(glyph.to_string()) {
                shortcuts.push(glyph.to_string());
            }
        }

        for (idx, emoji) in shortcuts.iter().enumerate() {
            let view_cb = view.clone();
            let msg_cb = msg.clone();
            let emoji_cb = emoji.clone();
            let choice = make_button(emoji, "plain emoji", move |ev: web_sys::Event| {
                let source = ev
                    .current_target()
                    .map(JsValue::from)
                    .unwrap_or(JsValue::UNDEFINED);
                Ok(super::react(
                    view_cb.clone(),
                    msg_cb.clone(),
                    JsValue::from_str(&emoji_cb),
                    JsValue::UNDEFINED,
                    source,
                )
                .into())
            });
            let _ = choice.set_attribute("data-emoji", emoji);
            choice.set_tab_index(if idx == 0 { 0 } else { -1 });
            let label = dom::tr("message.reactWith", &[("emoji", JsValue::from_str(emoji))]);
            let _ = choice.set_attribute("aria-label", &label);
            let _ = picker.append_child(&choice);
        }

        let view_more = view.clone();
        let msg_more = msg.clone();
        let more = make_button("", "plain emoji-more", move |ev: web_sys::Event| {
            let emoji_mod = dom::get(&js_sys::global(), "RondclaveEmoji");
            if !emoji_mod.is_truthy() {
                let _ =
                    runtime::invoke("notice", &[JsValue::from_str(&dom::t("emoji.reloadHint"))]);
                return Ok(JsValue::UNDEFINED);
            }
            let seq = dom::get(&msg_more, "seq");
            let reacting = dom::get(&view_more, "reacting");
            let is_reacting = reacting.is_truthy()
                && dom::call(&reacting, "has", std::slice::from_ref(&seq)).is_truthy();
            if !is_active_view(&view_more)
                || dom::get(&view_more, "emojiDialog").is_truthy()
                || is_reacting
            {
                return Ok(JsValue::UNDEFINED);
            }
            let more_target = ev
                .current_target()
                .map(JsValue::from)
                .unwrap_or(JsValue::UNDEFINED);
            let view_choose = view_more.clone();
            let seq_choose = seq.clone();
            let choose_cb = Closure::<dyn FnMut(JsValue, JsValue, JsValue) -> JsValue>::new(
                move |glyph: JsValue, closing: JsValue, source: JsValue| {
                    let current = view_entry(&view_choose, &seq_choose);
                    super::react(view_choose.clone(), current, glyph, closing, source).into()
                },
            );
            let view_dismiss = view_more.clone();
            let dismiss_cb = Closure::<dyn FnMut()>::new(move || {
                dom::set(&view_dismiss, "emojiDialog", &JsValue::NULL);
            });
            let opts = runtime::obj(&[
                ("trigger", more_target),
                ("pressed", my_emoji_set(&msg_more).into()),
                ("sheetMotion", runtime::read("sheetMotion")),
                ("choose", choose_cb.into_js_value()),
                ("dismiss", dismiss_cb.into_js_value()),
            ]);
            let dialog = dom::call(&emoji_mod, "open", &[opts]);
            let stored = js_sys::Object::new();
            dom::set(stored.as_ref(), "seq", &seq);
            if let Some(dialog_obj) = dialog.dyn_ref::<js_sys::Object>() {
                let _ = js_sys::Object::assign(&stored, dialog_obj);
            }
            dom::set(&view_more, "emojiDialog", stored.as_ref());
            Ok(JsValue::UNDEFINED)
        });
        more.replace_children_with_node_1(&icon("more-icon"));
        more.set_tab_index(-1);
        let _ = more.set_attribute("aria-label", &dom::t("message.moreEmoji"));
        let _ = more.set_attribute("aria-haspopup", "dialog");
        let _ = picker.append_child(&more);

        dom::listen(picker.as_ref(), "focusin", move |ev: web_sys::Event| {
            let Some(picker_el) = ev
                .current_target()
                .and_then(|t| t.dyn_into::<Element>().ok())
            else {
                return;
            };
            let Some(item) = ev
                .target()
                .and_then(|t| t.dyn_into::<Element>().ok())
                .and_then(|el| el.closest("button").ok().flatten())
            else {
                return;
            };
            if let Some(parent) = item.parent_element() {
                if js_sys::Object::is(parent.as_ref(), picker_el.as_ref()) {
                    set_picker_tab(&picker_el, &item);
                }
            }
        });

        dom::listen(picker.as_ref(), "keydown", move |ev: web_sys::Event| {
            let Ok(kev) = ev.dyn_into::<KeyboardEvent>() else {
                return;
            };
            let Some(picker_el) = kev
                .current_target()
                .and_then(|t| t.dyn_into::<Element>().ok())
            else {
                return;
            };
            let children = picker_el.children();
            let len = children.length() as i32;
            if len == 0 {
                return;
            }
            let Some(active_el) = dom::document().active_element() else {
                return;
            };
            let mut at = -1;
            for i in 0..len {
                if let Some(item) = children.item(i as u32) {
                    if js_sys::Object::is(item.as_ref(), active_el.as_ref()) {
                        at = i;
                        break;
                    }
                }
            }
            if at < 0 {
                return;
            }
            let rtl = web_sys::window()
                .and_then(|w| w.get_computed_style(&picker_el).ok().flatten())
                .and_then(|s| s.get_property_value("direction").ok())
                .is_some_and(|d| d == "rtl");
            let next = match kev.key().as_str() {
                "ArrowRight" => (at + if rtl { -1 } else { 1 } + len) % len,
                "ArrowLeft" => (at + if rtl { 1 } else { -1 } + len) % len,
                "Home" => 0,
                "End" => len - 1,
                _ => return,
            };
            let Some(target) = children.item(next as u32) else {
                return;
            };
            kev.prevent_default();
            set_picker_tab(&picker_el, &target);
            if let Some(html) = target.dyn_ref::<HtmlElement>() {
                focus_no_scroll(html);
            }
        });

        let _ = menu.append_child(&picker);

        let view_reply = view.clone();
        let msg_reply = msg.clone();
        let reply = make_button(&dom::t("message.reply"), "mini reply-action", move |_| {
            start_reference(
                view_reply.clone(),
                msg_reply.clone(),
                JsValue::from_bool(false),
            );
            Ok(JsValue::UNDEFINED)
        });
        let _ = reply.prepend_with_node_1(&icon("reply-icon"));

        let view_quote = view.clone();
        let msg_quote = msg.clone();
        let quote = make_button(&dom::t("message.quote"), "mini quote-action", move |_| {
            start_reference(
                view_quote.clone(),
                msg_quote.clone(),
                JsValue::from_bool(true),
            );
            Ok(JsValue::UNDEFINED)
        });
        let _ = quote.prepend_with_node_1(&icon("cite-icon"));
        let _ = list.append_child(&reply);
        let _ = list.append_child(&quote);
    }

    if editable(view.clone(), msg.clone()) && !same_value(&dom::get(&view, "editingSeq"), &msg_seq)
    {
        let view_edit = view.clone();
        let msg_edit = msg.clone();
        let edit = make_button(&dom::t("message.edit"), "mini edit-action", move |_| {
            runtime::try_invoke("openMessageEditor", &[view_edit.clone(), msg_edit.clone()])
        });
        let _ = edit.prepend_with_node_1(&icon("rename-icon"));
        let _ = list.append_child(&edit);
    }

    let is_archive = dom::get(&view, "archive").is_truthy();
    let is_text = dom::get(&msg, "kind").as_string().as_deref() == Some("text");
    if !is_archive && is_text {
        let bm_seqs = dom::get(&view, "bookmarkSeqs");
        let saved = bm_seqs.is_truthy()
            && dom::call(&bm_seqs, "has", std::slice::from_ref(&msg_seq)).is_truthy();
        let key = if saved {
            "message.unbookmark"
        } else {
            "message.bookmark"
        };
        let view_bm = view.clone();
        let msg_bm = msg.clone();
        let bm = make_button(&dom::t(key), "mini bookmark-action", move |ev| {
            let target = ev
                .current_target()
                .map(JsValue::from)
                .unwrap_or(JsValue::UNDEFINED);
            run_action(None, || {
                runtime::try_invoke("toggleBookmark", &[view_bm.clone(), msg_bm.clone(), target])
            });
            Ok(JsValue::UNDEFINED)
        });
        let _ = bm.set_attribute("aria-pressed", if saved { "true" } else { "false" });
        let _ = bm.prepend_with_node_1(&icon("bookmark-icon"));
        let _ = list.append_child(&bm);
    }

    if can_pin(room.clone()) && is_text {
        let pin_seqs = dom::get(&view, "pinSeqs");
        let pinned = pin_seqs.is_truthy()
            && dom::call(&pin_seqs, "has", std::slice::from_ref(&msg_seq)).is_truthy();
        let key = if pinned {
            "message.unpin"
        } else {
            "message.pin"
        };
        let view_pin = view.clone();
        let msg_pin = msg.clone();
        let pin = make_button(&dom::t(key), "mini pin-action", move |ev| {
            let target = ev
                .current_target()
                .map(JsValue::from)
                .unwrap_or(JsValue::UNDEFINED);
            run_action(None, || {
                runtime::try_invoke(
                    "togglePin",
                    &[
                        view_pin.clone(),
                        msg_pin.clone(),
                        JsValue::from_bool(!pinned),
                        target,
                    ],
                )
            });
            Ok(JsValue::UNDEFINED)
        });
        let _ = pin.set_attribute("aria-pressed", if pinned { "true" } else { "false" });
        let _ = pin.prepend_with_node_1(&icon("pin-icon"));
        let _ = list.append_child(&pin);
    }

    if !is_archive && !msg_is_deleted(&msg) {
        let view_unread = view.clone();
        let msg_unread = msg.clone();
        let unread = make_button(
            &dom::t("message.markUnreadHere"),
            "mini unread-action",
            move |ev| {
                let target = ev
                    .current_target()
                    .map(JsValue::from)
                    .unwrap_or(JsValue::UNDEFINED);
                run_action(None, || {
                    runtime::try_invoke(
                        "markUnreadFromHere",
                        &[view_unread.clone(), msg_unread.clone(), target],
                    )
                });
                Ok(JsValue::UNDEFINED)
            },
        );
        let _ = unread.prepend_with_node_1(&icon("unread-icon"));
        let _ = list.append_child(&unread);
    }

    if runtime::invoke("deletable", &[view.clone(), msg.clone()]).is_truthy() {
        let delete_btn = runtime::invoke("deleteAction", &[view.clone(), msg.clone()]);
        if let Some(node) = delete_btn.dyn_ref::<web_sys::Node>() {
            let _ = list.append_child(node);
        }
    }

    let _ = menu.append_child(&list);
    if can_write {
        let _ = menu.append_child(&el("div", "react-who", None));
    }
    if let Some(article) = trigger_el.closest("article").ok().flatten() {
        let _ = article.append_child(&menu);
    }
    if can_write {
        update_reactions(view, msg, JsValue::UNDEFINED, JsValue::UNDEFINED);
    }
    let scroll_opts = ScrollIntoViewOptions::new();
    scroll_opts.set_block(ScrollLogicalPosition::Nearest);
    menu.scroll_into_view_with_scroll_into_view_options(&scroll_opts);

    let surface = dom::get(&js_sys::global(), "RondclaveSurface");
    if surface.is_truthy() {
        let _ = dom::call(
            &surface,
            "open",
            &[menu.into(), source.into(), JsValue::from_f64(185.0)],
        );
    }
}
