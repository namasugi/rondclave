use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

use crate::dom;
use crate::runtime;

use super::files::add_files;
use super::mentions::close_mentions;
use super::{
    active_element, can_write_active, focus_no_scroll, hidden_set, is_hidden, window, STATE,
};

fn attachment_menu() -> web_sys::Element {
    runtime::id("attach-menu")
}

fn attachment_trigger() -> web_sys::HtmlButtonElement {
    runtime::id("attach").unchecked_into::<web_sys::HtmlButtonElement>()
}

fn attachment_anchor() -> Option<web_sys::Element> {
    attachment_trigger().parent_element()
}

fn attachment_actions() -> Vec<web_sys::HtmlElement> {
    let menu = attachment_menu();
    let mut out = Vec::new();
    if let Ok(list) = menu.query_selector_all("button") {
        for idx in 0..list.length() {
            if let Some(el) = list
                .item(idx)
                .and_then(|n| n.dyn_into::<web_sys::HtmlElement>().ok())
            {
                out.push(el);
            }
        }
    }
    out
}

pub(crate) fn close_attachment_menu(restore: bool) {
    let menu = attachment_menu();
    if is_hidden(&menu) {
        return;
    }
    let trigger = attachment_trigger();
    let active = active_element();
    let restore_trigger = restore
        && active
            .as_ref()
            .map(|el| menu.contains(Some(el)))
            .unwrap_or(false);
    let entry = STATE.with(|s| s.borrow_mut().attachment_entry.take());
    if let Some(entry) = entry {
        if entry.is_truthy() {
            let _ = dom::call(&entry, "cancel", &[]);
        }
    }
    runtime::write("attachmentEntry", &JsValue::NULL);
    hidden_set(&menu, true);
    let _ = trigger.set_attribute("aria-expanded", "false");
    if restore_trigger && !trigger.disabled() {
        focus_no_scroll(trigger.as_ref());
    }
}

pub(crate) fn place_attachment_menu() {
    let menu = attachment_menu();
    if is_hidden(&menu) {
        return;
    }
    let room = runtime::id("room");
    let drawer_open = runtime::find("room-drawer")
        .map(|el| dom::get(el.as_ref(), "open").is_truthy())
        .unwrap_or(false);
    let room_info_visible = dom::get(&runtime::read("roomInfo"), "visible").is_truthy();
    let room_inert = dom::get(room.as_ref(), "inert").is_truthy();
    if !can_write_active()
        || room.get_client_rects().length() == 0
        || room_inert
        || drawer_open
        || room_info_visible
    {
        close_attachment_menu(false);
        return;
    }
    let surface = dom::get(&js_sys::global(), "RondclaveSurface");
    if !surface.is_truthy() || !dom::get(&surface, "bounds").is_function() {
        return;
    }
    let Some(anchor_el) = attachment_anchor() else {
        return;
    };
    let trigger = attachment_trigger();
    let anchor = anchor_el.get_bounding_client_rect();
    let trigger_rect = trigger.get_bounding_client_rect();
    let areas = dom::call(
        &surface,
        "bounds",
        &[room.get_bounding_client_rect().into()],
    );
    let vert = dom::call(
        &surface,
        "vertical",
        &[
            areas.clone(),
            trigger_rect.clone().into(),
            JsValue::from(menu.scroll_height()),
            JsValue::from_bool(true),
        ],
    );
    let above = dom::get(&vert, "above").is_truthy();
    let edge = dom::get(&vert, "edge").as_f64().unwrap_or(0.0);
    let space = dom::get(&vert, "space").as_f64().unwrap_or(0.0);
    let areas_left = dom::get(&areas, "left").as_f64().unwrap_or(0.0);
    let areas_right = dom::get(&areas, "right").as_f64().unwrap_or(0.0);
    let width = 178.0_f64.min((areas_right - areas_left).max(0.0));
    let x = dom::call(
        &surface,
        "clamp",
        &[
            JsValue::from_f64(trigger_rect.left() - 4.0),
            JsValue::from_f64(areas_left),
            JsValue::from_f64(areas_right - width),
        ],
    )
    .as_f64()
    .unwrap_or(0.0);
    if let Some(html) = menu.dyn_ref::<web_sys::HtmlElement>() {
        let style = html.style();
        let _ = style.set_property("width", &format!("{width}px"));
        let _ = style.set_property("left", &format!("{}px", x - anchor.left()));
        let _ = style.set_property("max-height", &format!("{space}px"));
        if above {
            let _ = style.set_property("top", "auto");
            let _ = style.set_property("bottom", &format!("{}px", anchor.bottom() - edge));
        } else {
            let _ = style.set_property("top", &format!("{}px", edge - anchor.top()));
            let _ = style.set_property("bottom", "auto");
        }
    }
}

pub(crate) fn fit_attachment_menu() {
    let menu = attachment_menu();
    if is_hidden(&menu) {
        return;
    }
    let already_scheduled = STATE.with(|s| s.borrow().attachment_layout.is_some());
    if already_scheduled {
        return;
    }
    let cb = Closure::wrap(Box::new(|| {
        STATE.with(|s| s.borrow_mut().attachment_layout = None);
        runtime::write("attachmentLayout", &JsValue::UNDEFINED);
        place_attachment_menu();
    }) as Box<dyn FnMut()>);
    let handle = window()
        .request_animation_frame(cb.as_ref().unchecked_ref())
        .ok();
    STATE.with(|s| {
        let mut st = s.borrow_mut();
        st.attachment_layout = handle;
        st.attachment_raf_cb = Some(cb);
    });
    if let Some(id) = handle {
        runtime::write("attachmentLayout", &JsValue::from(id));
    }
}

pub(crate) fn open_attachment_menu(focus: &JsValue) {
    let trigger = attachment_trigger();
    if !can_write_active() || trigger.disabled() {
        return;
    }
    let source = trigger.get_bounding_client_rect();
    close_mentions();
    let _ = runtime::try_invoke("closeActions", &[]);
    let menu = attachment_menu();
    hidden_set(&menu, false);
    let _ = trigger.set_attribute("aria-expanded", "true");
    place_attachment_menu();
    if is_hidden(&menu) {
        return;
    }
    if let Some(focus_el) = focus.dyn_ref::<web_sys::HtmlElement>() {
        focus_no_scroll(focus_el);
    }
    let surface = dom::get(&js_sys::global(), "RondclaveSurface");
    let entry = if surface.is_truthy() {
        dom::call(&surface, "open", &[menu.into(), source.into()])
    } else {
        JsValue::UNDEFINED
    };
    STATE.with(|s| {
        s.borrow_mut().attachment_entry = if entry.is_undefined() {
            None
        } else {
            Some(entry.clone())
        };
    });
    runtime::write("attachmentEntry", &entry);
}

pub(crate) fn preserve_attachment_focus(e: &web_sys::Event) {
    let button = e
        .dyn_ref::<web_sys::MouseEvent>()
        .map(|m| m.button())
        .or_else(|| dom::get(e.as_ref(), "button").as_f64().map(|v| v as i16));
    if button == Some(0) {
        let body = runtime::find("body");
        let active = active_element();
        if body.is_some() && active.as_ref() == body.as_ref() {
            e.prevent_default();
        }
    }
}

pub(crate) fn wire_attachment_menu() -> JsValue {
    let trigger = attachment_trigger();
    let menu = attachment_menu();
    let Some(anchor) = attachment_anchor() else {
        return JsValue::UNDEFINED;
    };

    dom::listen(trigger.as_ref(), "click", |ev| {
        let menu = attachment_menu();
        if !is_hidden(&menu) {
            close_attachment_menu(false);
            return;
        }
        let trigger = attachment_trigger();
        let detail = ev
            .dyn_ref::<web_sys::UiEvent>()
            .map(|u| u.detail())
            .unwrap_or(1);
        let focus = if detail == 0 && active_element().as_deref() == Some(trigger.as_ref()) {
            attachment_actions()
                .into_iter()
                .next()
                .map(Into::into)
                .unwrap_or(JsValue::NULL)
        } else {
            JsValue::NULL
        };
        open_attachment_menu(&focus);
    });

    dom::listen(trigger.as_ref(), "keydown", |ev| {
        let Some(key_ev) = ev.dyn_ref::<web_sys::KeyboardEvent>() else {
            return;
        };
        let key = key_ev.key();
        if key != "ArrowDown" && key != "ArrowUp" {
            return;
        }
        ev.prevent_default();
        let actions = attachment_actions();
        let target = if key == "ArrowDown" {
            actions.first()
        } else {
            actions.last()
        };
        let focus = target
            .cloned()
            .map(Into::into)
            .unwrap_or(JsValue::UNDEFINED);
        open_attachment_menu(&focus);
    });

    dom::listen(menu.as_ref(), "keydown", |ev| {
        let Some(key_ev) = ev.dyn_ref::<web_sys::KeyboardEvent>() else {
            return;
        };
        let key = key_ev.key();
        if key == "Tab" {
            close_attachment_menu(true);
            return;
        }
        let actions = attachment_actions();
        let n = actions.len() as i32;
        if n == 0 {
            return;
        }
        let active = active_element();
        let i = actions
            .iter()
            .position(|el| Some(el.as_ref() as &web_sys::Element) == active.as_ref())
            .map(|idx| idx as i32)
            .unwrap_or(-1);
        let next = match key.as_str() {
            "ArrowDown" => Some((i + 1) % n),
            "ArrowUp" => Some((i + n - 1) % n),
            "Home" => Some(0),
            "End" => Some(n - 1),
            _ => None,
        };
        if let Some(next_idx) = next {
            ev.prevent_default();
            if let Some(el) = actions.get(next_idx as usize) {
                let _ = el.focus();
            }
        }
    });

    for event in ["pointerdown", "mousedown"] {
        dom::listen(anchor.as_ref(), event, |ev| preserve_attachment_focus(&ev));
    }

    let doc = dom::document();
    dom::listen(doc.as_ref(), "pointerdown", |ev| {
        let Some(anchor) = attachment_anchor() else {
            return;
        };
        let target_node = ev.target().and_then(|t| t.dyn_into::<web_sys::Node>().ok());
        if !anchor.contains(target_node.as_ref()) {
            close_attachment_menu(false);
        }
    });

    dom::listen(doc.as_ref(), "focusin", |ev| {
        let target_node = ev.target().and_then(|t| t.dyn_into::<web_sys::Node>().ok());
        let body = runtime::find("body");
        let is_body = match (target_node.as_ref(), body.as_ref()) {
            (Some(t), Some(b)) => super::same_js(t.as_ref(), b.as_ref()),
            _ => false,
        };
        let in_anchor = attachment_anchor()
            .map(|a| a.contains(target_node.as_ref()))
            .unwrap_or(false);
        if !is_body && !in_anchor {
            close_attachment_menu(false);
        }
    });

    dom::listen(doc.as_ref(), "visibilitychange", |_ev| {
        if dom::document().hidden() {
            close_attachment_menu(false);
        }
    });

    let resize_cb = Closure::wrap(Box::new(fit_attachment_menu) as Box<dyn FnMut()>);
    let resize_observer = web_sys::ResizeObserver::new(resize_cb.as_ref().unchecked_ref()).ok();
    let resize_js: JsValue = if let Some(ref observer) = resize_observer {
        observer.observe(&runtime::id("room"));
        observer.observe(&anchor);
        observer.clone().into()
    } else {
        JsValue::UNDEFINED
    };

    let fit_cb = Closure::wrap(Box::new(fit_attachment_menu) as Box<dyn FnMut()>);
    let fit_fn: &js_sys::Function = fit_cb.as_ref().unchecked_ref();
    if let Some(vv) = window().visual_viewport() {
        let _ = vv.add_event_listener_with_callback("resize", fit_fn);
        let _ = vv.add_event_listener_with_callback("scroll", fit_fn);
    }
    let _ = window().add_event_listener_with_callback("resize", fit_fn);

    STATE.with(|s| {
        let mut st = s.borrow_mut();
        st.attachment_resize = resize_observer;
        st.attachment_resize_cb = Some(resize_cb);
        st.fit_menu_cb = Some(fit_cb);
    });

    for (button_id, picker_id) in [
        ("attach-media", "pick-media"),
        ("attach-camera", "pick-camera"),
        ("attach-file", "pick"),
    ] {
        let picker = runtime::id(picker_id).unchecked_into::<web_sys::HtmlInputElement>();
        let btn = runtime::id(button_id);
        let origin_draft: Rc<RefCell<Option<JsValue>>> = Rc::new(RefCell::new(None));

        let origin_click = origin_draft.clone();
        let picker_click = picker.clone();
        dom::listen(btn.as_ref(), "click", move |_ev| {
            if !can_write_active()
                || attachment_trigger().disabled()
                || is_hidden(&attachment_menu())
            {
                return;
            }
            let active = runtime::read("active");
            *origin_click.borrow_mut() = Some(dom::get(&active, "draft"));
            close_attachment_menu(true);
            // Keep this in the original click's activation for the platform picker.
            picker_click.click();
        });

        let origin_change = origin_draft.clone();
        let picker_change = picker.clone();
        dom::listen(picker.as_ref(), "change", move |_ev| {
            let active = runtime::read("active");
            let active_draft = if active.is_truthy() {
                dom::get(&active, "draft")
            } else {
                JsValue::UNDEFINED
            };
            let matches_origin = match origin_change.borrow().as_ref() {
                None => true,
                Some(origin) => super::same_js(origin, &active_draft),
            };
            if matches_origin {
                if let Some(file_list) = picker_change.files() {
                    let arr = js_sys::Array::from(file_list.as_ref());
                    add_files(arr.as_ref());
                }
            }
            *origin_change.borrow_mut() = None;
            picker_change.set_value("");
        });

        let origin_cancel = origin_draft;
        dom::listen(picker.as_ref(), "cancel", move |_ev| {
            *origin_cancel.borrow_mut() = None;
        });
    }

    let body = runtime::id("body");
    dom::listen(body.as_ref(), "paste", |ev| {
        let Some(clip_ev) = ev.dyn_ref::<web_sys::ClipboardEvent>() else {
            return;
        };
        let Some(data) = clip_ev.clipboard_data() else {
            return;
        };
        let body_el = runtime::id("body").unchecked_into::<web_sys::HtmlTextAreaElement>();
        if body_el.read_only() {
            return;
        }
        let files = js_sys::Array::new();
        if let Some(file_list) = data.files() {
            for idx in 0..file_list.length() {
                if let Some(file) = file_list.item(idx) {
                    files.push(&file);
                }
            }
        }
        if files.length() == 0 {
            let items = data.items();
            for idx in 0..items.length() {
                if let Some(item) = items.get(idx) {
                    if item.kind() == "file" {
                        if let Ok(Some(f)) = item.get_as_file() {
                            files.push(&f);
                        }
                    }
                }
            }
        }
        if files.length() == 0 {
            return;
        }
        ev.prevent_default();
        close_mentions();
        add_files(files.as_ref());
    });

    resize_js
}
