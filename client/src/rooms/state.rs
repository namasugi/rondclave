use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

use crate::dom;
use crate::rooms::helpers::{self, TimeoutHandle};
use crate::runtime;

pub const HOLD_TIME_MS: i32 = 1050;
pub const HOLD_TIME_F64: f64 = 1050.0;

#[derive(Clone)]
pub struct Surface {
    pub dialog: web_sys::Element,
    pub title: web_sys::Element,
    pub panel: web_sys::Element,
    pub status: web_sys::Element,
}

impl Surface {
    pub fn create(id: &str) -> Self {
        let dialog = helpers::el("dialog", "room-modal", None);
        dialog.set_id(id);
        let card = helpers::el("div", "room-modal-card", None);
        let title = helpers::el("h2", "", None);
        let title_id = format!("{id}-title");
        title.set_id(&title_id);
        let _ = title.set_attribute("tabindex", "-1");
        let panel = helpers::el("div", "room-modal-body", None);
        let status = helpers::el("p", "danger room-error", None);
        let _ = status.set_attribute("role", "status");
        helpers::set_hidden(&status, true);
        helpers::append_nodes(
            &card,
            &[
                title.clone().into(),
                panel.clone().into(),
                status.clone().into(),
            ],
        );
        let _ = dialog.set_attribute("aria-labelledby", &title_id);
        let _ = dialog.append_child(&card);
        let app = runtime::id("app");
        let _ = app.append_child(&dialog);
        Self {
            dialog,
            title,
            panel,
            status,
        }
    }
}

#[derive(Clone)]
pub struct ConfirmSurface {
    pub js: JsValue,
    pub dialog: web_sys::Element,
    pub panel: web_sys::Element,
    pub status: web_sys::Element,
}

impl ConfirmSurface {
    pub fn from_js(js: JsValue) -> Self {
        let dialog = dom::get(&js, "dialog").unchecked_into::<web_sys::Element>();
        let panel = dom::get(&js, "panel").unchecked_into::<web_sys::Element>();
        let status = dom::get(&js, "status").unchecked_into::<web_sys::Element>();
        Self {
            js,
            dialog,
            panel,
            status,
        }
    }

    pub fn closing(&self) -> bool {
        dom::get(&self.js, "closing").is_truthy()
    }

    pub fn show(&self, target: &str, caution: &str, cancel: &web_sys::Element, from: &JsValue) {
        dom::call(
            &self.js,
            "show",
            &[
                JsValue::from_str(target),
                JsValue::from_str(caution),
                cancel.clone().into(),
                from.clone(),
            ],
        );
    }

    pub fn dismiss(&self, done: JsValue) {
        dom::call(&self.js, "dismiss", &[done]);
    }

    pub fn close(&self) {
        dom::call(&self.js, "close", &[]);
    }
}

#[derive(Clone)]
pub struct MenuContext {
    pub token: u64,
    pub room: JsValue,
    pub id: String,
    pub origin: web_sys::Element,
    pub row: Option<web_sys::Element>,
    pub x: Option<f64>,
    pub motion: Option<JsValue>,
}

pub struct HoldState {
    pub token: u64,
    pub button: web_sys::Element,
    pub feedback: web_sys::Element,
    pub pointer: bool,
    pub pointer_id: i32,
    pub key: String,
    pub x: f64,
    pub y: f64,
    pub at: f64,
    pub ready: bool,
    pub timer: Option<TimeoutHandle>,
}

pub struct PressState {
    pub token: u64,
    pub tile: web_sys::Element,
    pub id: String,
    pub pointer: i32,
    pub x: f64,
    pub y: f64,
    pub timer: Option<TimeoutHandle>,
}

pub struct PressTarget {
    pub opener: web_sys::Element,
    pub tile: web_sys::Element,
    pub id: String,
    pub archived: bool,
}

#[derive(Clone)]
pub struct ArchiveFocus {
    pub room: String,
    pub scroll: f64,
}

#[derive(Clone, Copy, PartialEq)]
pub struct RestoreAttempt {
    pub token: u64,
    pub session: f64,
    pub page: f64,
}

pub struct RoomsState {
    pub actions: Surface,
    pub confirm: ConfirmSurface,
    pub archive_title: web_sys::Element,
    pub archive_list: web_sys::Element,

    pub next_token: u64,
    pub context: Option<MenuContext>,
    pub busy: bool,
    pub hold: Option<HoldState>,
    pub press: Option<PressState>,
    pub ignore_click: Option<String>,

    pub archive_version: u64,
    pub archive_focus: Option<ArchiveFocus>,
    pub restoring: Option<RestoreAttempt>,

    pub search_timer: Option<TimeoutHandle>,
    pub search_version: u64,
    pub search_key: String,
    pub results: Vec<JsValue>,
}

pub type SharedState = Rc<RefCell<RoomsState>>;

impl RoomsState {
    pub fn new() -> Self {
        let actions = Surface::create("room-actions");
        let confirm_js = runtime::invoke(
            "deletionConfirmation",
            &[
                JsValue::from_str("room-confirm"),
                JsValue::from_str(&dom::t("room.delete")),
            ],
        );
        let confirm = ConfirmSurface::from_js(confirm_js);
        let archive_title = runtime::id("settings-title");
        let archived_rooms = runtime::id("archived-rooms");
        let archive_list = archived_rooms
            .query_selector(".archive-list")
            .ok()
            .flatten()
            .expect("missing .archive-list in #archived-rooms");

        Self {
            actions,
            confirm,
            archive_title,
            archive_list,
            next_token: 1,
            context: None,
            busy: false,
            hold: None,
            press: None,
            ignore_click: None,
            archive_version: 0,
            archive_focus: None,
            restoring: None,
            search_timer: None,
            search_version: 0,
            search_key: String::new(),
            results: Vec::new(),
        }
    }

    pub fn alloc_token(&mut self) -> u64 {
        let id = self.next_token;
        self.next_token += 1;
        id
    }

    pub fn clear_press(&mut self) {
        if let Some(mut press) = self.press.take() {
            if let Some(timer) = press.timer.take() {
                timer.cancel();
            }
        }
    }

    pub fn clear_hold(&mut self) {
        if let Some(mut hold) = self.hold.take() {
            if let Some(timer) = hold.timer.take() {
                timer.cancel();
            }
            let _ = hold.button.remove_attribute("data-holding");
            let _ = hold.button.remove_attribute("data-held");
            hold.feedback.set_text_content(Some(""));
        }
    }
}
