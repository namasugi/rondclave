use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;
use web_sys::{Element, Event, HtmlButtonElement, HtmlElement, Touch};

use crate::dom;
use crate::i18n;
use crate::runtime;

use super::swipe;
use super::util::{
    client_rects_len, dialog_is_open, element_rect, focus_no_scroll, has_js_len, js_error, js_len,
    js_strict_eq, listen_opts, make_el, make_icon, map_get, math_hypot, normalize_snippet,
    query_selector, set_add, set_delete, set_has, set_of_one, set_on_prop,
};

#[derive(Clone)]
struct DeleteTarget {
    view: JsValue,
    seq: JsValue,
    session: JsValue,
}

struct PostDeletionState {
    confirm: JsValue,
    dialog: Element,
    panel: Element,
    target: Option<DeleteTarget>,
    dismiss_cb: Option<Closure<dyn FnMut()>>,
    _cancel_cb: Option<Closure<dyn FnMut()>>,
}

thread_local! {
    static POST_DELETION: RefCell<Option<Rc<RefCell<PostDeletionState>>>> = const { RefCell::new(None) };
    static POST_DELETION_HANDLE: RefCell<Option<JsValue>> = const { RefCell::new(None) };
}

pub fn deletable(view: &JsValue, msg: &JsValue) -> bool {
    let room = dom::get(view, "room");
    if !super::util::can_write(&room) {
        return false;
    }
    if dom::get(msg, "kind").as_string().as_deref() != Some("text") {
        return false;
    }
    let author = dom::get(msg, "author");
    let author_id = dom::get(&author, "id");
    let me = runtime::read("me");
    let me_id = dom::get(&me, "id");
    js_strict_eq(&author_id, &me_id)
}

fn allowed(view: &JsValue, seq: &JsValue) -> Option<JsValue> {
    let me = runtime::read("me");
    if !me.is_truthy() {
        return None;
    }
    let active = runtime::read("active");
    if !js_strict_eq(view, &active) {
        return None;
    }
    let entries = dom::get(view, "entries");
    let msg = map_get(&entries, seq);
    if !msg.is_truthy() {
        return None;
    }
    if !deletable(view, &msg) {
        return None;
    }
    let deleting = dom::get(view, "deleting");
    if set_has(&deleting, seq) {
        return None;
    }
    Some(msg)
}

fn seq_to_id(seq: &JsValue) -> String {
    if let Some(n) = seq.as_f64() {
        if n.is_finite() && n.fract() == 0.0 {
            format!("msg-{}", n as i64)
        } else {
            format!("msg-{n}")
        }
    } else if let Some(s) = seq.as_string() {
        format!("msg-{s}")
    } else {
        let s = dom::call(&js_sys::global(), "String", std::slice::from_ref(seq))
            .as_string()
            .unwrap_or_default();
        format!("msg-{s}")
    }
}

fn close_post_deletion(state_rc: &Rc<RefCell<PostDeletionState>>, restore: bool) {
    let (confirm, old) = {
        let mut st = state_rc.borrow_mut();
        let old = st.target.take();
        st.dismiss_cb = None;
        (st.confirm.clone(), old)
    };
    let _ = dom::call(&confirm, "close", &[]);
    if !restore {
        return;
    }
    let Some(old) = old else {
        return;
    };
    let active = runtime::read("active");
    let session = runtime::read("sessionVersion");
    if !js_strict_eq(&old.view, &active) || !js_strict_eq(&old.session, &session) {
        return;
    }
    let msg_id = seq_to_id(&old.seq);
    let more = runtime::find(&msg_id).and_then(|row| query_selector(&row, ".more"));
    let target_el = match more {
        Some(el) if client_rects_len(&el) > 0 => Some(el),
        _ => runtime::find("feed"),
    };
    if let Some(el) = target_el {
        focus_no_scroll(&el);
    }
}

fn cancel_post_deletion(state_rc: &Rc<RefCell<PostDeletionState>>) {
    let state_weak = Rc::downgrade(state_rc);
    let cb = Closure::wrap(Box::new(move || {
        if let Some(rc) = state_weak.upgrade() {
            close_post_deletion(&rc, true);
        }
    }) as Box<dyn FnMut()>);
    let cb_val = cb.as_ref().clone();
    let confirm = {
        let mut st = state_rc.borrow_mut();
        st.dismiss_cb = Some(cb);
        st.confirm.clone()
    };
    let _ = dom::call(&confirm, "dismiss", &[cb_val]);
}

fn set_button_disabled(btn: &Element, disabled: bool) {
    if let Some(b) = btn.dyn_ref::<HtmlButtonElement>() {
        b.set_disabled(disabled);
    }
}

fn make_delete_dialog_button(
    label: &str,
    cls: &str,
    mut on_click: impl FnMut(Element) + 'static,
) -> Element {
    let b = make_el("button", cls, Some(label));
    let _ = b.set_attribute("type", "button");
    let b_clone = b.clone();
    set_on_prop(b.as_ref(), "onclick", move |_| {
        on_click(b_clone.clone());
    });
    b
}

fn remove_post_deletion(state_rc: &Rc<RefCell<PostDeletionState>>, commit_btn: Option<Element>) {
    let (target, confirm) = {
        let st = state_rc.borrow();
        let closing = dom::get(&st.confirm, "closing").is_truthy();
        if st.target.is_none() || closing || !dialog_is_open(&st.dialog) {
            return;
        }
        (st.target.clone().unwrap(), st.confirm.clone())
    };
    let _ = confirm;

    let session_at_run = runtime::read("sessionVersion");
    if let Some(ref b) = commit_btn {
        set_button_disabled(b, true);
    }

    let current_session = runtime::read("sessionVersion");
    if !js_strict_eq(&target.session, &current_session)
        || allowed(&target.view, &target.seq).is_none()
    {
        close_post_deletion(state_rc, true);
        if let Some(ref b) = commit_btn {
            set_button_disabled(b, false);
        }
        return;
    }

    // Synchronous close, optimistic deleting mark, and aria-busy before first await.
    close_post_deletion(state_rc, true);
    let deleting = dom::get(&target.view, "deleting");
    set_add(&deleting, &target.seq);
    let row = runtime::find(&seq_to_id(&target.seq));
    if let Some(ref r) = row {
        let _ = r.set_attribute("aria-busy", "true");
    }

    let view = target.view;
    let seq = target.seq;
    let session = target.session;
    spawn_local(async move {
        let res = perform_delete_request(&seq, &session).await;
        if let Err(err) = res {
            let now_session = runtime::read("sessionVersion");
            if js_strict_eq(&session_at_run, &now_session) {
                let msg = runtime::try_invoke("explain", &[err]).unwrap_or(JsValue::UNDEFINED);
                let _ = runtime::try_invoke("notice", &[msg]);
            }
        }
        let deleting = dom::get(&view, "deleting");
        set_delete(&deleting, &seq);
        if let Some(ref r) = row {
            let _ = r.remove_attribute("aria-busy");
        }
        if let Some(ref b) = commit_btn {
            set_button_disabled(b, false);
        }
    });
}

async fn perform_delete_request(seq: &JsValue, session: &JsValue) -> Result<(), JsValue> {
    let payload = runtime::obj(&[("seq", seq.clone())]);
    let first = runtime::request("api", &[JsValue::from_str("chat_delete"), payload]).await;
    let confirmed = match first {
        Ok(result) => {
            if is_confirmed_deletion(&result, seq) {
                Ok(())
            } else {
                Err(js_error("unconfirmed"))
            }
        }
        Err(err) => Err(err),
    };

    if let Err(err) = confirmed {
        let current_session = runtime::read("sessionVersion");
        let is_rejected = runtime::try_invoke("rejected", std::slice::from_ref(&err))
            .map(|v| v.is_truthy())
            .unwrap_or(false);
        if !js_strict_eq(session, &current_session) || is_rejected {
            return Err(err);
        }
        // The server may have committed before the acknowledgement was lost.
        let arr = js_sys::Array::of1(seq);
        let reactions = runtime::request("readReactions", &[arr.into()]).await?;
        let first_item = if js_sys::Array::is_array(&reactions) {
            reactions.unchecked_ref::<js_sys::Array>().get(0)
        } else {
            JsValue::UNDEFINED
        };
        if !is_confirmed_deletion(&first_item, seq) {
            return Err(err);
        }
    }

    let current_session = runtime::read("sessionVersion");
    if js_strict_eq(session, &current_session) {
        let seqs = set_of_one(seq);
        let _ = runtime::try_invoke("applyDeletions", &[seqs]);
    }
    Ok(())
}

fn is_confirmed_deletion(result: &JsValue, seq: &JsValue) -> bool {
    if !result.is_truthy() {
        return false;
    }
    let res_seq = dom::get(result, "seq");
    let deleted = dom::get(result, "deleted");
    js_strict_eq(&res_seq, seq) && deleted.as_bool() == Some(true)
}

pub fn show_post_deletion(view: &JsValue, seq: &JsValue, trigger: &Element) {
    let Some(state_rc) = POST_DELETION.with(|c| c.borrow().clone()) else {
        return;
    };
    let Some(msg) = allowed(view, seq) else {
        return;
    };
    {
        let st = state_rc.borrow();
        if st.target.is_some() || dialog_is_open(&st.dialog) {
            return;
        }
    }

    let source = element_rect(trigger);
    let session = runtime::read("sessionVersion");
    let (confirm, panel) = {
        let mut st = state_rc.borrow_mut();
        st.target = Some(DeleteTarget {
            view: view.clone(),
            seq: seq.clone(),
            session,
        });
        (st.confirm.clone(), st.panel.clone())
    };

    swipe::dismiss_swipe();
    let _ = runtime::try_invoke("closeActions", &[]);

    let cancel_rc = state_rc.clone();
    let back = make_delete_dialog_button(&dom::t("common.cancel"), "quiet", move |btn| {
        let _ = btn;
        cancel_post_deletion(&cancel_rc);
    });

    let remove_rc = state_rc.clone();
    let commit = make_delete_dialog_button(&dom::t("common.delete"), "delete-commit", move |btn| {
        remove_post_deletion(&remove_rc, Some(btn));
    });

    panel.replace_children_with_node_2(back.as_ref(), commit.as_ref());

    let body = dom::get(&msg, "body").as_string().unwrap_or_default();
    let attachments = dom::get(&msg, "attachments");
    let has_attachments = has_js_len(&attachments);
    let attach_count = js_len(&attachments);
    let normalized = normalize_snippet(&body);
    let snippet = if !normalized.is_empty() {
        normalized
    } else if has_attachments {
        i18n::quantity("attachment.count", attach_count)
    } else {
        dom::t("message.quotedPost")
    };
    let caution = if has_attachments {
        dom::t("message.deleteWithFiles")
    } else {
        dom::t("message.deleteIrreversible")
    };

    let _ = dom::call(
        &confirm,
        "show",
        &[
            JsValue::from_str(&snippet),
            JsValue::from_str(&caution),
            back.into(),
            source.into(),
        ],
    );
}

pub fn reset_post_deletion() {
    let Some(state_rc) = POST_DELETION.with(|c| c.borrow().clone()) else {
        return;
    };
    let has_target = state_rc.borrow().target.is_some();
    if has_target {
        close_post_deletion(&state_rc, false);
    }
}

pub fn reconcile_post_deletion(removed: &JsValue) {
    let Some(state_rc) = POST_DELETION.with(|c| c.borrow().clone()) else {
        return;
    };
    let target = state_rc.borrow().target.clone();
    let Some(target) = target else {
        return;
    };
    let removed_has =
        !removed.is_null() && !removed.is_undefined() && set_has(removed, &target.seq);
    if removed_has || allowed(&target.view, &target.seq).is_none() {
        close_post_deletion(&state_rc, true);
    }
}

pub fn install_post_deletion() -> JsValue {
    if let Some(existing) = POST_DELETION_HANDLE.with(|c| c.borrow().clone()) {
        return existing;
    }

    let confirm = runtime::invoke(
        "deletionConfirmation",
        &[
            JsValue::from_str("post-confirm"),
            JsValue::from_str(&dom::t("message.delete")),
        ],
    );
    let dialog = dom::get(&confirm, "dialog")
        .dyn_into::<Element>()
        .expect("deletionConfirmation.dialog should be an Element");
    let panel = dom::get(&confirm, "panel")
        .dyn_into::<Element>()
        .expect("deletionConfirmation.panel should be an Element");

    let state_rc = Rc::new(RefCell::new(PostDeletionState {
        confirm,
        dialog: dialog.clone(),
        panel,
        target: None,
        dismiss_cb: None,
        _cancel_cb: None,
    }));

    let cancel_rc = state_rc.clone();
    let cancel_cb = Closure::wrap(Box::new(move || {
        cancel_post_deletion(&cancel_rc);
    }) as Box<dyn FnMut()>);
    let cancel_js = cancel_cb.as_ref().clone();
    state_rc.borrow_mut()._cancel_cb = Some(cancel_cb);
    let _ = runtime::try_invoke("bindLayer", &[dialog.into(), cancel_js]);

    POST_DELETION.with(|c| {
        *c.borrow_mut() = Some(state_rc);
    });

    let show_fn = Closure::wrap(Box::new(|view: JsValue, seq: JsValue, trigger: JsValue| {
        if let Some(el) = trigger.dyn_ref::<Element>() {
            show_post_deletion(&view, &seq, el);
        }
    }) as Box<dyn FnMut(JsValue, JsValue, JsValue)>);
    let reset_fn = Closure::wrap(Box::new(|| {
        reset_post_deletion();
    }) as Box<dyn FnMut()>);
    let reconcile_fn = Closure::wrap(Box::new(|removed: JsValue| {
        reconcile_post_deletion(&removed);
    }) as Box<dyn FnMut(JsValue)>);

    let handle = runtime::obj(&[
        ("show", show_fn.into_js_value()),
        ("reset", reset_fn.into_js_value()),
        ("reconcile", reconcile_fn.into_js_value()),
    ]);

    POST_DELETION_HANDLE.with(|c| {
        *c.borrow_mut() = Some(handle.clone());
    });
    handle
}

pub fn delete_action(view: &JsValue, msg: &JsValue, slide: bool) -> Element {
    let cls = if slide {
        "swipe-delete"
    } else {
        "mini danger delete-action"
    };
    let view_clone = view.clone();
    let seq = dom::get(msg, "seq");
    let seq_clone = seq.clone();
    let b = make_delete_dialog_button(&dom::t("common.delete"), cls, move |btn| {
        show_post_deletion(&view_clone, &seq_clone, &btn);
    });
    let ic = make_icon("delete-icon");
    let _ = b.prepend_with_node_1(ic.as_ref());
    let aria_label = dom::tr("message.deleteNumbered", &[("number", seq)]);
    let _ = b.set_attribute("aria-label", &aria_label);
    let _ = b.set_attribute("aria-haspopup", "dialog");
    let _ = b.set_attribute("aria-controls", "post-confirm");

    if slide {
        let start: Rc<RefCell<Option<(i32, f64, f64)>>> = Rc::new(RefCell::new(None));
        let start_ts = start.clone();
        listen_opts(
            b.as_ref(),
            "touchstart",
            false,
            Some(true),
            move |ev: Event| {
                let Ok(te) = ev.dyn_into::<web_sys::TouchEvent>() else {
                    return;
                };
                let touches = te.touches();
                if touches.length() == 1 {
                    if let Some(t) = touches.item(0) {
                        *start_ts.borrow_mut() =
                            Some((t.identifier(), t.client_x() as f64, t.client_y() as f64));
                        return;
                    }
                }
                *start_ts.borrow_mut() = None;
            },
        );

        let b_te = b.clone();
        listen_opts(
            b.as_ref(),
            "touchend",
            false,
            Some(false),
            move |ev: Event| {
                let Ok(te) = ev.dyn_into::<web_sys::TouchEvent>() else {
                    return;
                };
                let Some(end): Option<Touch> = te.changed_touches().item(0) else {
                    return;
                };
                let Some((start_id, sx, sy)) = *start.borrow() else {
                    return;
                };
                if !te.cancelable() || te.touches().length() > 0 {
                    return;
                }
                if !swipe::is_swipe_open_for(&b_te) {
                    return;
                }
                if start_id != end.identifier() {
                    return;
                }
                let dist = math_hypot(end.client_x() as f64 - sx, end.client_y() as f64 - sy);
                if dist > 10.0 {
                    return;
                }
                te.prevent_default();
                if let Some(html) = b_te.dyn_ref::<HtmlElement>() {
                    html.click();
                }
            },
        );
    }

    b
}
