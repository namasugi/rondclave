mod anchor;
mod helpers;
mod motion;

use crate::dom::call;
use helpers::{client_xy, closest_el, listen_opts, opt_fn, toolbar_frame_inner};
use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlElement, MediaQueryList, PointerEvent};

#[wasm_bindgen(js_name = "anchorSheet")]
pub fn anchor_sheet(panel: JsValue, frame: JsValue, origin: JsValue) -> JsValue {
    let panel = panel
        .dyn_into::<HtmlElement>()
        .expect("anchorSheet panel must be HTMLElement");
    let frame = frame
        .dyn_into::<Element>()
        .expect("anchorSheet frame must be Element");
    anchor::create_anchor(panel, frame, opt_fn(origin)).into_js()
}

#[wasm_bindgen(js_name = "toolbarFrame")]
pub fn toolbar_frame(rect: JsValue, source: JsValue, x: JsValue, y: JsValue) -> JsValue {
    toolbar_frame_inner(&rect, &source, &x, &y)
}

#[wasm_bindgen(js_name = "sheetMotion")]
pub fn sheet_motion(panel: JsValue, grip: JsValue, dismiss: JsValue, options: JsValue) -> JsValue {
    motion::create_sheet_motion(panel, grip, dismiss, options)
}

struct HeaderStart {
    pointer_id: i32,
    client_x: f64,
    client_y: f64,
}

#[wasm_bindgen(js_name = "initSheet")]
pub fn init_sheet() -> JsValue {
    let room = crate::runtime::id("room");
    let room_header = room
        .query_selector(".pane-header")
        .ok()
        .flatten()
        .expect("room .pane-header should exist");

    let header_start: Rc<RefCell<Option<HeaderStart>>> = Rc::new(RefCell::new(None));

    {
        let start = header_start.clone();
        let header_ref = room_header.clone();
        listen_opts(
            room_header.as_ref(),
            "pointerdown",
            false,
            None,
            move |ev| {
                let Some(pe) = ev.dyn_ref::<PointerEvent>() else {
                    return;
                };
                let phone_matches = crate::runtime::read("phone")
                    .dyn_into::<MediaQueryList>()
                    .is_ok_and(|m| m.matches());
                let target = ev.target().and_then(|t| t.dyn_into::<Element>().ok());
                let not_other_button = target
                    .as_ref()
                    .is_some_and(|t| closest_el(t, "button:not(#open-drawer)").is_none());
                let captured = if phone_matches
                    && pe.is_primary()
                    && pe.pointer_type() == "touch"
                    && not_other_button
                {
                    let (cx, cy) = client_xy(ev.as_ref());
                    Some(HeaderStart {
                        pointer_id: pe.pointer_id(),
                        client_x: cx,
                        client_y: cy,
                    })
                } else {
                    None
                };
                let is_active = captured.is_some();
                *start.borrow_mut() = captured;
                if is_active
                    && ev.is_trusted()
                    && target
                        .as_ref()
                        .is_some_and(|t| closest_el(t, "#open-drawer").is_none())
                {
                    let _ = header_ref.set_pointer_capture(pe.pointer_id());
                }
            },
        );
    }
    {
        let start = header_start.clone();
        listen_opts(
            room_header.as_ref(),
            "pointercancel",
            false,
            None,
            move |_| {
                *start.borrow_mut() = None;
            },
        );
    }
    {
        let start = header_start;
        listen_opts(room_header.as_ref(), "pointerup", false, None, move |ev| {
            let Some(pe) = ev.dyn_ref::<PointerEvent>() else {
                return;
            };
            let prev = {
                let mut guard = start.borrow_mut();
                match guard.as_ref() {
                    Some(s) if s.pointer_id == pe.pointer_id() => guard.take(),
                    _ => return,
                }
            };
            if let Some(s) = prev {
                let (cx, cy) = client_xy(ev.as_ref());
                let dy = cy - s.client_y;
                let dx = (cx - s.client_x).abs();
                if dy > 54.0 && dy > 2.0 * dx {
                    if let Some(body) = crate::runtime::find("body")
                        .and_then(|el| el.dyn_into::<HtmlElement>().ok())
                    {
                        let _ = body.blur();
                    }
                }
            }
        });
    }

    let auth = crate::runtime::read("auth");
    let _ = call(&auth, "init", &[]);
    if let Some(fallback) = crate::runtime::find("boot-fallback") {
        fallback.remove();
    }

    room_header.into()
}
