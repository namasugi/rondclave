use std::cell::RefCell;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Element, Event, PointerEvent};

use crate::dom;
use crate::runtime;

use super::delete;
use super::util::{
    closest, computed_style, doc, el_style, element_from_point, element_rect, inner_width,
    listen_opts, map_get, node_contains_el, parse_float_or_nan, parse_seq_from_id,
    selection_is_collapsed, target_element, viewport_scale, window,
};

struct SwipeState {
    row: Element,
    id: i32,
    x: f64,
    y: f64,
    time: f64,
    action: Option<Element>,
    open: bool,
}

thread_local! {
    static SWIPE: RefCell<Option<SwipeState>> = const { RefCell::new(None) };
}

fn sync_swipe_global() {
    let val = SWIPE.with(|cell| {
        let guard = cell.borrow();
        match guard.as_ref() {
            None => JsValue::NULL,
            Some(s) => {
                let action_val = s
                    .action
                    .as_ref()
                    .map(|el| el.clone().into())
                    .unwrap_or(JsValue::UNDEFINED);
                runtime::obj(&[
                    ("row", s.row.clone().into()),
                    ("id", JsValue::from_f64(s.id as f64)),
                    ("x", JsValue::from_f64(s.x)),
                    ("y", JsValue::from_f64(s.y)),
                    ("time", JsValue::from_f64(s.time)),
                    ("action", action_val),
                    ("open", JsValue::from_bool(s.open)),
                ])
            }
        }
    });
    runtime::write("swipe", &val);
}

pub fn is_swipe_open() -> bool {
    SWIPE.with(|c| c.borrow().as_ref().map(|s| s.open).unwrap_or(false))
}

pub fn is_swipe_open_for(action_el: &Element) -> bool {
    SWIPE.with(|c| {
        c.borrow()
            .as_ref()
            .map(|s| s.open && s.action.as_ref() == Some(action_el))
            .unwrap_or(false)
    })
}

pub fn drawer_edge_inset() -> f64 {
    let installed = runtime::read("installed");
    let installed_matches = dom::get(&installed, "matches").is_truthy();
    let standalone = dom::get(window().navigator().as_ref(), "standalone").as_bool() == Some(true);
    if installed_matches || standalone {
        4.0
    } else {
        8.0
    }
}

pub fn in_app_swipe_area(x: f64, inset: f64) -> bool {
    let Some(app) = runtime::find("app") else {
        return false;
    };
    let Some(style) = computed_style(&app) else {
        return false;
    };
    let pad_left = style
        .get_property_value("padding-left")
        .ok()
        .map(|s| parse_float_or_nan(&s))
        .unwrap_or(f64::NAN);
    let pad_right = style
        .get_property_value("padding-right")
        .ok()
        .map(|s| parse_float_or_nan(&s))
        .unwrap_or(f64::NAN);
    // Match JS Math.max(inset, parseFloat(...)) which returns NaN if padding is NaN.
    let left = inset.max(pad_left);
    let right = inset.max(pad_right);
    if pad_left.is_nan() || pad_right.is_nan() {
        return false;
    }
    x >= left && x <= inner_width() - right
}

pub fn delete_swipe_row(point: &Element) -> Option<Element> {
    closest(point, ".bubble").and_then(|bubble| closest(&bubble, "article.deletable"))
}

pub fn dismiss_swipe() {
    let removed = SWIPE.with(|c| c.borrow_mut().take());
    if let Some(s) = removed {
        let _ = s.row.class_list().remove_2("swiping", "swipe-open");
        if let Some(style) = el_style(&s.row) {
            let _ = style.remove_property("--reveal");
        }
        if let Some(action) = s.action {
            action.remove();
        }
        sync_swipe_global();
    }
}

pub fn install_swipe_listeners() {
    let document = doc();
    let win = window();

    listen_opts(
        document.as_ref(),
        "pointerdown",
        false,
        None,
        |ev: Event| {
            let Ok(e) = ev.dyn_into::<PointerEvent>() else {
                return;
            };
            if e.is_primary() {
                let hit_action = SWIPE.with(|c| {
                    c.borrow()
                        .as_ref()
                        .and_then(|s| s.action.as_ref())
                        .and_then(|action| {
                            target_element(e.as_ref()).map(|t| node_contains_el(action, &t))
                        })
                        .unwrap_or(false)
                });
                if hit_action {
                    return;
                }
            }
            dismiss_swipe();

            let active = runtime::read("active");
            if !active.is_truthy()
                || !e.is_primary()
                || e.pointer_type() != "touch"
                || viewport_scale() > 1.0
                || !in_app_swipe_area(e.client_x() as f64, 28.0)
                || !selection_is_collapsed()
            {
                return;
            }
            let Some(point) = element_from_point(e.client_x() as f64, e.client_y() as f64) else {
                return;
            };
            let Some(row) = delete_swipe_row(&point) else {
                return;
            };
            if row.class_list().contains("editing")
                || closest(
                    &point,
                    "button,a,pre,.md-table-wrap,.action-menu,textarea,input",
                )
                .is_some()
            {
                return;
            }

            SWIPE.with(|c| {
                *c.borrow_mut() = Some(SwipeState {
                    row,
                    id: e.pointer_id(),
                    x: e.client_x() as f64,
                    y: e.client_y() as f64,
                    time: e.time_stamp(),
                    action: None,
                    open: false,
                });
            });
            sync_swipe_global();
        },
    );

    listen_opts(
        document.as_ref(),
        "pointermove",
        false,
        None,
        |ev: Event| {
            let Ok(e) = ev.dyn_into::<PointerEvent>() else {
                return;
            };
            let (row, x, y, time, has_action) = {
                let result = SWIPE.with(|c| {
                    let guard = c.borrow();
                    let s = guard.as_ref()?;
                    if s.open || s.id != e.pointer_id() {
                        return None;
                    }
                    Some((s.row.clone(), s.x, s.y, s.time, s.action.is_some()))
                });
                match result {
                    Some(v) => v,
                    None => return,
                }
            };

            let dx = x - e.client_x() as f64;
            let dy = (y - e.client_y() as f64).abs();

            if !has_action {
                if dx.abs().max(dy) < 9.0 {
                    return;
                }
                if dx < 1.8 * dy
                    || dx < 0.0
                    || e.time_stamp() - time > 400.0
                    || !selection_is_collapsed()
                {
                    dismiss_swipe();
                    return;
                }
                let active = runtime::read("active");
                let seq = JsValue::from_f64(parse_seq_from_id(&row.id()));
                let entries = dom::get(&active, "entries");
                let msg = map_get(&entries, &seq);
                if !msg.is_truthy() || !delete::deletable(&active, &msg) {
                    dismiss_swipe();
                    return;
                }
                let action = delete::delete_action(&active, &msg, true);
                if let Some(style) = el_style(&action) {
                    let finger = y - element_rect(&row).top() - 24.0;
                    let _ = style.set_property("--finger", &format!("{finger}px"));
                }
                let _ = row.class_list().add_1("swiping");
                let _ = row.append_child(action.as_ref());
                SWIPE.with(|c| {
                    if let Some(s) = c.borrow_mut().as_mut() {
                        s.action = Some(action);
                    }
                });
                sync_swipe_global();
            }

            if let Some(style) = el_style(&row) {
                let reveal = dx.clamp(0.0, 76.0);
                let _ = style.set_property("--reveal", &format!("{reveal}px"));
            }
        },
    );

    listen_opts(document.as_ref(), "pointerup", false, None, |ev: Event| {
        let Ok(e) = ev.dyn_into::<PointerEvent>() else {
            return;
        };
        let decision = SWIPE.with(|c| {
            let guard = c.borrow();
            let s = guard.as_ref()?;
            if s.open || s.id != e.pointer_id() {
                return None;
            }
            let dx = s.x - e.client_x() as f64;
            let dy = (e.client_y() as f64 - s.y).abs();
            Some(s.action.is_some() && dx >= 48.0 && dx >= 1.5 * dy)
        });
        let Some(should_open) = decision else {
            return;
        };
        if !should_open {
            dismiss_swipe();
            return;
        }
        SWIPE.with(|c| {
            if let Some(s) = c.borrow_mut().as_mut() {
                s.open = true;
                if let Some(style) = el_style(&s.row) {
                    let _ = style.remove_property("--reveal");
                }
                let _ = s.row.class_list().replace("swiping", "swipe-open");
            }
        });
        sync_swipe_global();
    });

    listen_opts(document.as_ref(), "pointercancel", false, None, |_| {
        dismiss_swipe();
    });

    listen_opts(document.as_ref(), "focusin", false, None, |ev: Event| {
        let should_dismiss = SWIPE.with(|c| {
            let guard = c.borrow();
            let Some(s) = guard.as_ref() else {
                return false;
            };
            if !s.open {
                return false;
            }
            let Some(action) = s.action.as_ref() else {
                return true;
            };
            match target_element(&ev) {
                Some(t) => !node_contains_el(action, &t),
                None => true,
            }
        });
        if should_dismiss {
            dismiss_swipe();
        }
    });

    if let Some(feed) = runtime::find("feed") {
        listen_opts(feed.as_ref(), "scroll", false, None, |_| {
            dismiss_swipe();
        });
    }

    listen_opts(win.as_ref(), "blur", false, None, |_| {
        dismiss_swipe();
    });
}
