//! Muse integration UI exports for the Rust/Wasm browser client:
//! - `mountMusePanel(host, props)` — embedded panel inside Settings → Participants
//! - `startMuseSetup()` — standalone legacy Muse setup page bootstrap
//! - `startMuseService()` — standalone Muse service integration page bootstrap

use std::cell::RefCell;
use std::rc::Rc;

use js_sys::Function;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::HtmlElement;

mod copy;
mod instructions;
mod messages;
mod service;
mod service_panel;
mod setup;
mod shared;

use service_panel::{mount_panel, MountedPanel, PanelConfig, PanelMode, ReauthFn, RequestFn};

#[wasm_bindgen]
pub struct MusePanelMount {
    panel: RefCell<Option<MountedPanel>>,
}

#[wasm_bindgen]
impl MusePanelMount {
    pub fn refresh(&self) {
        if let Some(panel) = self.panel.borrow().as_ref() {
            panel.handle().refresh();
        }
    }

    pub fn clear(&self) {
        if let Some(panel) = self.panel.borrow().as_ref() {
            panel.handle().clear();
        }
    }

    pub fn unmount(&self) {
        if let Some(panel) = self.panel.borrow_mut().take() {
            panel.handle().clear();
            panel.dispose();
        }
    }
}

fn opt_string(props: &JsValue, key: &str) -> Option<String> {
    let val = crate::dom::get(props, key);
    val.as_string()
}

fn opt_fn(props: &JsValue, key: &str) -> Option<Function> {
    let val = crate::dom::get(props, key);
    val.dyn_into::<Function>().ok()
}

#[wasm_bindgen(js_name = mountMusePanel)]
pub fn mount_muse_panel(host: HtmlElement, props: JsValue) -> Result<MusePanelMount, JsValue> {
    let doc = crate::dom::document();
    let base = opt_string(&props, "base").ok_or_else(|| JsValue::from_str("INVALID_INPUT"))?;
    let regular = crate::dom::get(&props, "regular")
        .as_bool()
        .unwrap_or(false);
    let wake_mode = opt_string(&props, "wakeMode");
    let id_prefix = opt_string(&props, "idPrefix").unwrap_or_else(|| "muse-".to_string());

    let request = opt_fn(&props, "request").ok_or_else(|| JsValue::from_str("INVALID_INPUT"))?;
    let on_reauth = opt_fn(&props, "onReauth").ok_or_else(|| JsValue::from_str("INVALID_INPUT"))?;
    let confirm = opt_fn(&props, "confirm");
    let is_hidden = opt_fn(&props, "isHidden");
    let on_key_discarded = opt_fn(&props, "onKeyDiscarded");
    let on_fault = opt_fn(&props, "onFault").map(|f| -> Rc<dyn Fn(&str)> {
        Rc::new(move |code: &str| {
            let _ = f.call1(&JsValue::UNDEFINED, &JsValue::from_str(code));
        })
    });

    let locale_fn: Rc<dyn Fn() -> copy::Locale> = Rc::new(copy::embedded_locale);

    let panel = mount_panel(
        &doc,
        &host,
        PanelConfig {
            mode: PanelMode::Embedded,
            id_prefix,
            base,
            regular,
            wake_mode,
            auto_refresh: false,
            request: RequestFn::Js(request),
            on_reauth: ReauthFn::Js(on_reauth),
            confirm,
            is_hidden,
            on_fault,
            on_key_discarded,
            locale_fn,
        },
    );

    let handle = panel.handle();
    let root_el: web_sys::Element = panel.root.clone().into();
    crate::dom::on_locale(&root_el, move || {
        handle.sync_locale();
    });

    Ok(MusePanelMount {
        panel: RefCell::new(Some(panel)),
    })
}

#[wasm_bindgen(js_name = startMuseSetup)]
pub fn start_muse_setup() -> Result<(), JsValue> {
    setup::start_setup()
}

#[wasm_bindgen(js_name = startMuseService)]
pub fn start_muse_service() -> Result<(), JsValue> {
    service::start_service()
}
