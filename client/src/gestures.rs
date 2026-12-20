mod delete;
mod drawer;
mod reply_author;
mod swipe;
mod util;

use wasm_bindgen::prelude::*;
use web_sys::{Element, Event, Node};

use crate::dom;

use util::{
    closest, doc, html_el_has_attr, inner_width, listen_opts, phone_matches, root_has_attr,
    selection_is_collapsed, target_element, window,
};

#[wasm_bindgen(js_name = deletable)]
pub fn deletable(view: JsValue, msg: JsValue) -> bool {
    delete::deletable(&view, &msg)
}

#[wasm_bindgen(js_name = installPostDeletion)]
pub fn install_post_deletion() -> JsValue {
    delete::install_post_deletion()
}

#[wasm_bindgen(js_name = deleteAction)]
pub fn delete_action(view: JsValue, msg: JsValue, slide: JsValue) -> Element {
    delete::delete_action(&view, &msg, slide.is_truthy())
}

#[wasm_bindgen(js_name = drawerEdgeInset)]
pub fn drawer_edge_inset() -> f64 {
    swipe::drawer_edge_inset()
}

#[wasm_bindgen(js_name = inAppSwipeArea)]
pub fn in_app_swipe_area(x: f64, inset: JsValue) -> bool {
    let inset_val = if inset.is_undefined() {
        28.0
    } else {
        inset.as_f64().unwrap_or(f64::NAN)
    };
    swipe::in_app_swipe_area(x, inset_val)
}

#[wasm_bindgen(js_name = dismissSwipe)]
pub fn dismiss_swipe() {
    swipe::dismiss_swipe();
}

#[wasm_bindgen(js_name = stopReplyGesture)]
pub fn stop_reply_gesture(animate: JsValue) {
    reply_author::stop_reply_gesture(animate.is_truthy());
}

#[wasm_bindgen(js_name = authorMentionButton)]
pub fn author_mention_button(view: JsValue, msg: JsValue, label: Node) -> Element {
    reply_author::author_mention_button(&view, &msg, &label)
}

#[wasm_bindgen(js_name = installRoomDrawer)]
pub fn install_room_drawer() -> JsValue {
    drawer::install_room_drawer()
}

#[wasm_bindgen(js_name = installGestureListeners)]
pub fn install_gesture_listeners() {
    swipe::install_swipe_listeners();
    reply_author::install_reply_and_author_listeners();
}

#[wasm_bindgen(js_name = installGestureGuards)]
pub fn install_gesture_guards() {
    let document = doc();
    let win = window();

    // On browsers that expose a cancellable start, reserve the outer edge
    // before history navigation begins. OS-owned gestures may never reach us.
    // Keep native controls, selection, media zoom and horizontal scrollers usable.
    listen_opts(
        document.as_ref(),
        "touchstart",
        true,
        Some(false),
        |e: Event| {
            let touches = dom::get(e.as_ref(), "touches");
            if dom::get(&touches, "length").as_f64() != Some(1.0)
                || !e.cancelable()
                || e.default_prevented()
                || root_has_attr("data-zoomed")
                || !selection_is_collapsed()
            {
                return;
            }
            let touch = dom::get(&touches, "0");
            let Some(x) = dom::get(&touch, "clientX").as_f64() else {
                return;
            };
            let Some(target) = target_element(&e) else {
                return;
            };
            let edge = if phone_matches()
                && closest(
                    &target,
                    "#welcome,#feed,#room > .pane-header,#room-drawer,#room-info,#bookmarks,#mentions",
                )
                .is_some()
            {
                swipe::drawer_edge_inset()
            } else {
                18.0
            };
            if x >= edge && x <= inner_width() - edge {
                return;
            }
            if closest(
                &target,
                "button,input,textarea,label,select,a,summary,[contenteditable],#media-stage,pre,.md-table-wrap",
            )
            .is_some()
            {
                return;
            }
            e.prevent_default();
        },
    );

    // Limit WebKit's page pinch on app surfaces at normal scale. The media viewer
    // owns its own pinch, and the browser's zoom controls are untouched.
    let has_gesture_event =
        js_sys::Reflect::has(win.as_ref(), &JsValue::from_str("GestureEvent")).unwrap_or(false);
    let max_touch_points = win.navigator().max_touch_points();
    if has_gesture_event && max_touch_points > 0 {
        listen_opts(
            document.as_ref(),
            "gesturestart",
            false,
            Some(false),
            |ev: Event| {
                if !ev.cancelable() {
                    return;
                }
                let Some(target) = target_element(&ev) else {
                    return;
                };
                if closest(&target, "#app, #gate, dialog").is_some()
                    && closest(&target, "#media-stage").is_none()
                    && !html_el_has_attr("data-zoomed")
                {
                    ev.prevent_default();
                }
            },
        );
    }
}
