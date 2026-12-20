use std::cell::Cell;
use std::rc::Rc;

use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{
    Element, HtmlButtonElement, HtmlElement, HtmlFormElement, HtmlTextAreaElement, KeyboardEvent,
    ScrollIntoViewOptions, ScrollLogicalPosition,
};

use crate::{dom, runtime};

use super::{
    el, focus_prevent_scroll, has_client_rects, is_nullish, map_get, msg_id, nullish_or,
    patch_message_in_place, set_hidden, store_owned, str_prop_eq, strict_eq, toggle_class,
};

fn sync_editor(form: &Element, msg: &JsValue, has_extra: bool, busy: bool) {
    let Some(input) = form
        .query_selector(".edit-input")
        .ok()
        .flatten()
        .and_then(|e| e.dyn_into::<HtmlTextAreaElement>().ok())
    else {
        return;
    };
    let Some(counter) = form.query_selector(".edit-counter").ok().flatten() else {
        return;
    };
    let Some(save_btn) = form
        .query_selector(".edit-save")
        .ok()
        .flatten()
        .and_then(|e| e.dyn_into::<HtmlButtonElement>().ok())
    else {
        return;
    };
    let raw = input.value();
    let len = raw.chars().count();
    let empty = !has_extra && raw.trim().is_empty();
    let too_long = len > 8000;
    if len >= 7000 {
        let count = runtime::invoke("number", &[JsValue::from_f64(len as f64)]);
        let text = dom::tr("message.editCount", &[("count", count)]);
        counter.set_text_content(Some(&text));
    } else {
        counter.set_text_content(Some(""));
    }
    toggle_class(&counter, "danger", too_long);
    let current_body = dom::get(msg, "body").as_string().unwrap_or_default();
    save_btn.set_disabled(busy || raw == current_body || empty || too_long);
}

fn unhide_message_body(row: &Element) {
    if let Ok(nodes) = row.query_selector_all(".bubble > .text, .bubble > .mentions") {
        for i in 0..nodes.length() {
            if let Some(el_node) = nodes.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                set_hidden(&el_node, false);
            }
        }
    }
}

pub(super) fn close_message_editor(restore_focus: JsValue) {
    let view = runtime::read("active");
    if !view.is_truthy() {
        return;
    }
    let seq = dom::get(&view, "editingSeq");
    if !seq.is_truthy() {
        return;
    }
    dom::set(&view, "editingSeq", &JsValue::UNDEFINED);
    let Some(row) = runtime::find(&msg_id(&seq)) else {
        return;
    };
    let _ = row.class_list().remove_1("editing");
    if let Some(editor) = row.query_selector(".message-editor").ok().flatten() {
        editor.remove();
    }
    let entry = map_get(&dom::get(&view, "entries"), &seq);
    if entry.is_truthy() && str_prop_eq(&entry, "kind", "text") {
        patch_message_in_place(view, entry);
    } else {
        unhide_message_body(&row);
    }
    if restore_focus.is_truthy() {
        let more = row.query_selector(".more").ok().flatten();
        if let Some(more_el) = more.filter(has_client_rects) {
            focus_prevent_scroll(&more_el);
        } else {
            focus_prevent_scroll(&runtime::id("feed"));
        }
    }
}

pub(super) fn open_message_editor(view: JsValue, msg: JsValue) {
    if !strict_eq(&runtime::read("active"), &view)
        || !runtime::invoke("editable", &[view.clone(), msg.clone()]).is_truthy()
    {
        return;
    }
    let _ = runtime::invoke("closeActions", &[]);
    if dom::get(&view, "editingSeq").is_truthy() {
        close_message_editor(JsValue::FALSE);
    }
    let seq = dom::get(&msg, "seq");
    let Some(row) = runtime::find(&msg_id(&seq)) else {
        return;
    };
    let Some(bubble) = row.query_selector(".bubble").ok().flatten() else {
        return;
    };
    let measured_height = bubble
        .query_selector(":scope > .text")
        .ok()
        .flatten()
        .and_then(|e| e.dyn_into::<HtmlElement>().ok())
        .map(|h| h.offset_height())
        .unwrap_or(45);

    dom::set(&view, "editingSeq", &seq);
    let _ = row.class_list().add_1("editing");
    if let Ok(nodes) = row.query_selector_all(".bubble > .text, .bubble > .mentions") {
        for i in 0..nodes.length() {
            if let Some(el_node) = nodes.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                set_hidden(&el_node, true);
            }
        }
    }

    let form_el: HtmlFormElement = el("form", "message-editor", None).unchecked_into();
    let input: HtmlTextAreaElement = el("textarea", "edit-input", None).unchecked_into();
    input.set_rows(2);
    input.set_max_length(8000);
    let initial_body = dom::get(&msg, "body").as_string().unwrap_or_default();
    input.set_value(&initial_body);
    let _ = input
        .style()
        .set_property("min-height", &format!("{}px", measured_height.max(45)));
    let input_label = dom::t("message.editInput");
    let _ = input.set_attribute("aria-label", &input_label);

    let error_el = el("p", "edit-error danger", None);
    let _ = error_el.set_attribute("role", "alert");

    let footer = el("div", "edit-footer row", None);
    let counter = el("span", "edit-counter", None);
    let pair = el("div", "ink-action-pair", None);

    let cancel_btn: HtmlButtonElement =
        el("button", "ink-action edit-cancel", None).unchecked_into();
    cancel_btn.set_type("button");
    let cancel_label_fn = Closure::wrap(
        Box::new(|| JsValue::from_str(&dom::t("common.cancel"))) as Box<dyn FnMut() -> JsValue>
    )
    .into_js_value();
    let _ = runtime::invoke(
        "setFormInk",
        &[
            cancel_btn.clone().into(),
            cancel_label_fn.clone(),
            JsValue::from_str("cancel"),
        ],
    );
    store_owned(cancel_btn.as_ref(), &cancel_label_fn);

    let save_btn: HtmlButtonElement =
        el("button", "ink-action primary edit-save", None).unchecked_into();
    save_btn.set_type("submit");
    let save_label_fn = Closure::wrap(
        Box::new(|| JsValue::from_str(&dom::t("common.save"))) as Box<dyn FnMut() -> JsValue>
    )
    .into_js_value();
    let _ = runtime::invoke(
        "setFormInk",
        &[
            save_btn.clone().into(),
            save_label_fn.clone(),
            JsValue::from_str("confirm"),
        ],
    );
    store_owned(save_btn.as_ref(), &save_label_fn);

    let _ = pair.append_child(&cancel_btn);
    let _ = pair.append_child(&save_btn);
    let _ = footer.append_child(&counter);
    let _ = footer.append_child(&pair);
    let _ = form_el.append_child(&input);
    let _ = form_el.append_child(&error_el);
    let _ = form_el.append_child(&footer);

    let busy = Rc::new(Cell::new(false));
    let atts = dom::get(&msg, "attachments");
    let has_extra = dom::get(&msg, "quote_of").is_truthy()
        || (!is_nullish(&atts) && dom::get(&atts, "length").as_f64().unwrap_or(0.0) > 0.0);

    dom::listen(cancel_btn.as_ref(), "click", |_| {
        close_message_editor(JsValue::TRUE);
    });

    let msg_for_input = msg.clone();
    let busy_for_input = busy.clone();
    dom::listen(input.as_ref(), "input", move |ev| {
        let Some(input_el) = ev
            .current_target()
            .and_then(|t| t.dyn_into::<Element>().ok())
        else {
            return;
        };
        let Some(form) = input_el.closest(".message-editor").ok().flatten() else {
            return;
        };
        if let Some(err) = form.query_selector(".edit-error").ok().flatten() {
            err.set_text_content(Some(""));
        }
        sync_editor(&form, &msg_for_input, has_extra, busy_for_input.get());
    });

    dom::listen(input.as_ref(), "keydown", |ev| {
        let Ok(ke) = ev.dyn_into::<KeyboardEvent>() else {
            return;
        };
        if ke.is_composing() || ke.key_code() == 229 {
            return;
        }
        let key = ke.key();
        if key == "Escape" {
            ke.prevent_default();
            ke.stop_propagation();
            close_message_editor(JsValue::TRUE);
            return;
        }
        let coarse = dom::get(&runtime::read("coarsePointer"), "matches").is_truthy();
        if key == "Enter" && ((!ke.shift_key() && !coarse) || ke.meta_key() || ke.ctrl_key()) {
            ke.prevent_default();
            let Some(form) = ke
                .current_target()
                .and_then(|t| t.dyn_into::<Element>().ok())
                .and_then(|e| e.closest(".message-editor").ok().flatten())
                .and_then(|e| e.dyn_into::<HtmlFormElement>().ok())
            else {
                return;
            };
            let disabled = form
                .query_selector(".edit-save")
                .ok()
                .flatten()
                .and_then(|e| e.dyn_into::<HtmlButtonElement>().ok())
                .map(|b| b.disabled())
                .unwrap_or(true);
            if !disabled {
                let _ = form.request_submit();
            }
        }
    });

    let view_for_submit = view.clone();
    let msg_for_submit = msg.clone();
    let seq_for_submit = seq.clone();
    let busy_for_submit = busy.clone();
    dom::listen(form_el.as_ref(), "submit", move |ev| {
        ev.prevent_default();
        if busy_for_submit.get()
            || !strict_eq(&runtime::read("active"), &view_for_submit)
            || !strict_eq(&dom::get(&view_for_submit, "editingSeq"), &seq_for_submit)
        {
            return;
        }
        let Some(form) = ev
            .current_target()
            .and_then(|t| t.dyn_into::<Element>().ok())
        else {
            return;
        };
        let Some(input_el) = form
            .query_selector(".edit-input")
            .ok()
            .flatten()
            .and_then(|e| e.dyn_into::<HtmlTextAreaElement>().ok())
        else {
            return;
        };
        let Some(error_node) = form.query_selector(".edit-error").ok().flatten() else {
            return;
        };
        let Some(cancel_node) = form
            .query_selector(".edit-cancel")
            .ok()
            .flatten()
            .and_then(|e| e.dyn_into::<HtmlButtonElement>().ok())
        else {
            return;
        };
        let raw = input_el.value();
        let len = raw.chars().count();
        if !has_extra && raw.trim().is_empty() {
            let text = dom::t("message.editEmpty");
            error_node.set_text_content(Some(&text));
            return;
        }
        if len > 8000 {
            let text = dom::t("message.editTooLong");
            error_node.set_text_content(Some(&text));
            return;
        }
        let current_body = dom::get(&msg_for_submit, "body")
            .as_string()
            .unwrap_or_default();
        if raw == current_body {
            close_message_editor(JsValue::TRUE);
            return;
        }

        busy_for_submit.set(true);
        input_el.set_disabled(true);
        cancel_node.set_disabled(true);
        sync_editor(&form, &msg_for_submit, has_extra, true);
        error_node.set_text_content(Some(""));

        let session = runtime::read("sessionVersion");
        let view_async = view_for_submit.clone();
        let msg_async = msg_for_submit.clone();
        let seq_async = seq_for_submit.clone();
        let busy_async = busy_for_submit.clone();
        let row_async = form.closest("article").ok().flatten();
        let form_async = form.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let payload = runtime::obj(&[
                ("seq", seq_async.clone()),
                ("body", JsValue::from_str(&raw)),
                ("viewer", runtime::invoke("viewer", &[])),
            ]);
            let res = runtime::request("api", &[JsValue::from_str("chat_edit"), payload]).await;
            if !strict_eq(&session, &runtime::read("sessionVersion"))
                || !strict_eq(&runtime::read("active"), &view_async)
            {
                return;
            }
            match res {
                Ok(updated) => {
                    let new_body = dom::get(&updated, "body");
                    let new_edited_at = nullish_or(
                        dom::get(&updated, "edited_at"),
                        dom::get(&msg_async, "edited_at"),
                    );
                    let new_mentions = nullish_or(
                        dom::get(&updated, "mentions"),
                        dom::get(&msg_async, "mentions"),
                    );
                    dom::set(&msg_async, "body", &new_body);
                    dom::set(&msg_async, "edited_at", &new_edited_at);
                    dom::set(&msg_async, "mentions", &new_mentions);
                    if new_edited_at.is_truthy() {
                        let mut handled = dom::get(&view_async, "handledEdits");
                        if !handled.is_truthy() {
                            handled = js_sys::Map::new().into();
                            dom::set(&view_async, "handledEdits", &handled);
                        }
                        let _ = dom::call(&handled, "set", &[seq_async, new_edited_at]);
                    }
                    dom::set(&view_async, "editingSeq", &JsValue::UNDEFINED);
                    if let Some(row_el) = row_async.as_ref() {
                        let _ = row_el.class_list().remove_1("editing");
                    }
                    form_async.remove();
                    patch_message_in_place(view_async, msg_async);
                    if let Some(more_el) = row_async
                        .as_ref()
                        .and_then(|r| r.query_selector(".more").ok().flatten())
                        .filter(has_client_rects)
                    {
                        focus_prevent_scroll(&more_el);
                    } else {
                        focus_prevent_scroll(&runtime::id("feed"));
                    }
                }
                Err(err) => {
                    let message = runtime::invoke("explain", &[err])
                        .as_string()
                        .unwrap_or_default();
                    error_node.set_text_content(Some(&message));
                    busy_async.set(false);
                    input_el.set_disabled(false);
                    cancel_node.set_disabled(false);
                    sync_editor(&form_async, &msg_async, has_extra, false);
                    focus_prevent_scroll(input_el.as_ref());
                }
            }
        });
    });

    let anchor = bubble
        .query_selector(":scope > .attachments")
        .ok()
        .flatten()
        .or_else(|| {
            bubble
                .query_selector(":scope > .bubble-footer")
                .ok()
                .flatten()
        });
    let _ = bubble.insert_before(form_el.as_ref(), anchor.as_deref());
    sync_editor(form_el.as_ref(), &msg, has_extra, false);
    focus_prevent_scroll(input.as_ref());
    let utf16_len = input.value().encode_utf16().count() as u32;
    let _ = input.set_selection_range(utf16_len, utf16_len);
    let scroll_opts = ScrollIntoViewOptions::new();
    scroll_opts.set_block(ScrollLogicalPosition::Nearest);
    form_el.scroll_into_view_with_scroll_into_view_options(&scroll_opts);
}
