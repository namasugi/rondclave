use crate::saved::lists::{open_bookmarks, open_mentions};
use crate::saved::{find_room, focus_js_no_scroll, focus_no_scroll, has_me, is_truthy, js_string};
use crate::{dom, runtime};
use std::cell::RefCell;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

thread_local! {
    static SWITCHER_DISMISS: RefCell<Option<Closure<dyn FnMut()>>> = const { RefCell::new(None) };
}

pub(crate) fn init_switcher_controls() {
    let dialog = runtime::read("quickSwitcherDialog");
    let cb = Closure::wrap(Box::new(|| {
        close_quick_switcher(Some(true));
    }) as Box<dyn FnMut()>);
    runtime::invoke("bindLayer", &[dialog, cb.as_ref().clone()]);
    SWITCHER_DISMISS.with(|slot| *slot.borrow_mut() = Some(cb));
}

#[wasm_bindgen(js_name = "openQuickSwitcher")]
pub fn open_quick_switcher() {
    if !has_me() {
        return;
    }
    let doc = dom::document();
    if let Ok(Some(_)) = doc.query_selector("dialog[open]:not(#room-drawer)") {
        return;
    }
    let drawer: web_sys::HtmlDialogElement = runtime::id("room-drawer").unchecked_into();
    let from_drawer = drawer.open();
    let prev_focus: JsValue = if from_drawer {
        runtime::id("open-drawer").into()
    } else {
        doc.active_element()
            .map(Into::into)
            .unwrap_or(JsValue::NULL)
    };
    runtime::write("qsPreviousFocus", &prev_focus);
    if from_drawer {
        dom::call(&runtime::read("roomDrawer"), "close", &[]);
    }
    let ordered = dom::call(
        &runtime::read("roomOrder"),
        "display",
        &[runtime::read("rooms")],
    );
    dom::call(
        &runtime::read("layersView"),
        "resetQuickSwitcher",
        &[ordered],
    );
    let qs_dialog: web_sys::HtmlDialogElement =
        runtime::read("quickSwitcherDialog").unchecked_into();
    let _ = qs_dialog.show_modal();
    if let Some(input) = runtime::find("quick-switcher-input") {
        focus_no_scroll(&input);
    }
}

#[wasm_bindgen(js_name = "closeQuickSwitcher")]
pub fn close_quick_switcher(restore_focus: Option<bool>) {
    let restore_focus = restore_focus.unwrap_or(true);
    let qs_dialog: web_sys::HtmlDialogElement =
        runtime::read("quickSwitcherDialog").unchecked_into();
    if qs_dialog.open() {
        qs_dialog.close();
    }
    if restore_focus {
        let prev = runtime::read("qsPreviousFocus");
        let prev_is_visible = is_truthy(&prev)
            && is_truthy(&dom::get(&prev, "isConnected"))
            && prev
                .dyn_ref::<web_sys::Element>()
                .map(|el| el.get_client_rects().length() > 0)
                .unwrap_or(false);
        if prev_is_visible {
            focus_js_no_scroll(&prev);
        } else if is_truthy(&dom::get(&runtime::read("phone"), "matches")) {
            if let Some(btn) = runtime::find("open-drawer") {
                focus_no_scroll(&btn);
            }
        }
    }
    runtime::write("qsPreviousFocus", &JsValue::UNDEFINED);
}

#[wasm_bindgen(js_name = "selectQuickSwitcherItem")]
pub fn select_quick_switcher_item(item: JsValue) {
    close_quick_switcher(Some(false));
    let kind = js_string(&dom::get(&item, "kind"));
    match kind.as_str() {
        "room" => {
            let item_room = dom::get(&item, "room");
            let room_id = dom::get(&item_room, "id");
            if let Some(room) = find_room(&room_id) {
                let _ = runtime::try_invoke("openRoom", &[room]);
            }
        }
        "view" => {
            if js_string(&dom::get(&item, "view")) == "bookmarks" {
                let _ = open_bookmarks();
            } else {
                let _ = open_mentions();
            }
        }
        "search" => {
            runtime::invoke("navigate", &[JsValue::from_str("search")]);
            let query_val = js_string(&dom::get(&item, "query"));
            let query_el = runtime::id("query");
            dom::set(&query_el, "value", &JsValue::from_str(&query_val));
            if let Some(form) = runtime::id("find").dyn_ref::<web_sys::HtmlFormElement>() {
                let _ = form.request_submit();
            }
        }
        _ => {}
    }
}
