mod archive;
mod create;
mod helpers;
mod menu;
mod search;
mod state;

use std::rc::Rc;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::future_to_promise;

use crate::rooms::state::{RoomsState, SharedState};
use crate::runtime;

#[wasm_bindgen(js_name = installRoomManagement)]
pub fn install_room_management() -> JsValue {
    let state: SharedState = Rc::new(std::cell::RefCell::new(RoomsState::new()));
    menu::bind_global_listeners(&state);
    search::wire_search_inputs(&state);

    let obj = js_sys::Object::new();

    {
        let st = state.clone();
        let f = Closure::wrap(Box::new(move |restore: JsValue, force: JsValue| {
            let restore = if restore.is_undefined() {
                true
            } else {
                restore.is_truthy()
            };
            let force = if force.is_undefined() {
                false
            } else {
                force.is_truthy()
            };
            menu::close(&st, restore, force);
        }) as Box<dyn FnMut(JsValue, JsValue)>);
        let _ = js_sys::Reflect::set(&obj, &JsValue::from_str("close"), &f.into_js_value());
    }

    {
        let st = state.clone();
        let f = Closure::wrap(Box::new(
            move |id: JsValue, origin: JsValue, from_archive: JsValue, x: JsValue| {
                let Some(id_str) = id.as_string() else {
                    return;
                };
                let Ok(origin_el) = origin.dyn_into::<web_sys::Element>() else {
                    return;
                };
                let from_arch = if from_archive.is_undefined() {
                    false
                } else {
                    from_archive.is_truthy()
                };
                let x_opt = x.as_f64();
                menu::open(&st, &id_str, &origin_el, from_arch, x_opt);
            },
        )
            as Box<dyn FnMut(JsValue, JsValue, JsValue, JsValue)>);
        let _ = js_sys::Reflect::set(&obj, &JsValue::from_str("open"), &f.into_js_value());
    }

    {
        let f = Closure::wrap(
            Box::new(move |room: JsValue| -> bool { menu::available(&room) })
                as Box<dyn FnMut(JsValue) -> bool>,
        );
        let _ = js_sys::Reflect::set(&obj, &JsValue::from_str("available"), &f.into_js_value());
    }

    {
        let st = state.clone();
        let f = Closure::wrap(Box::new(move |id: JsValue| {
            let Some(id_str) = id.as_string() else {
                return;
            };
            archive::open_archive(&st, &id_str);
        }) as Box<dyn FnMut(JsValue)>);
        let _ = js_sys::Reflect::set(&obj, &JsValue::from_str("openArchive"), &f.into_js_value());
    }

    {
        let st = state.clone();
        let f = Closure::wrap(
            Box::new(move |id: JsValue, trigger: JsValue| -> js_sys::Promise {
                let st_inner = st.clone();
                future_to_promise(async move {
                    let (Some(id_str), Ok(trigger_el)) =
                        (id.as_string(), trigger.dyn_into::<web_sys::Element>())
                    else {
                        return Ok(JsValue::UNDEFINED);
                    };
                    archive::restore_archive(&st_inner, &id_str, &trigger_el).await;
                    Ok(JsValue::UNDEFINED)
                })
            }) as Box<dyn FnMut(JsValue, JsValue) -> js_sys::Promise>,
        );
        let _ = js_sys::Reflect::set(
            &obj,
            &JsValue::from_str("restoreArchive"),
            &f.into_js_value(),
        );
    }

    {
        let st = state.clone();
        let f = Closure::wrap(Box::new(move || -> js_sys::Promise {
            let st_inner = st.clone();
            future_to_promise(async move {
                archive::load_archived(&st_inner).await;
                Ok(JsValue::UNDEFINED)
            })
        }) as Box<dyn FnMut() -> js_sys::Promise>);
        let _ = js_sys::Reflect::set(&obj, &JsValue::from_str("loadArchived"), &f.into_js_value());
    }

    {
        let st = state.clone();
        let f = Closure::wrap(Box::new(move || {
            archive::leave_archive(&st);
        }) as Box<dyn FnMut()>);
        let _ = js_sys::Reflect::set(&obj, &JsValue::from_str("leaveArchive"), &f.into_js_value());
    }

    {
        let st = state.clone();
        let f = Closure::wrap(Box::new(move |target: JsValue| {
            archive::focus_archive_on_return(&st, target);
        }) as Box<dyn FnMut(JsValue)>);
        let _ = js_sys::Reflect::set(
            &obj,
            &JsValue::from_str("focusArchiveOnReturn"),
            &f.into_js_value(),
        );
    }

    {
        let st = state.clone();
        let f = Closure::wrap(Box::new(move |id: JsValue| -> bool {
            let id_str = id.as_string();
            let (clear_press, close_menu) = {
                let s = st.borrow();
                let cp = s
                    .press
                    .as_ref()
                    .map(|p| Some(&p.id) == id_str.as_ref())
                    .unwrap_or(false);
                let cm = helpers::dialog_open(&s.actions.dialog)
                    && s.actions.dialog.has_attribute("data-menu")
                    && s.context
                        .as_ref()
                        .map(|c| Some(&c.id) == id_str.as_ref())
                        .unwrap_or(false)
                    && !s.busy;
                (cp, cm)
            };
            if clear_press {
                st.borrow_mut().clear_press();
            }
            if close_menu {
                menu::close(&st, false, false);
            }
            !helpers::open_dialog_exists("dialog[open]:not(#room-drawer)")
        }) as Box<dyn FnMut(JsValue) -> bool>);
        let _ = js_sys::Reflect::set(
            &obj,
            &JsValue::from_str("takePressForReorder"),
            &f.into_js_value(),
        );
    }

    {
        let st = state.clone();
        let f = Closure::wrap(Box::new(move || {
            menu::place_menu(&st, false);
            search::reconcile_search(&st);
        }) as Box<dyn FnMut()>);
        let _ = js_sys::Reflect::set(&obj, &JsValue::from_str("reconcile"), &f.into_js_value());
    }

    {
        let st = state.clone();
        let f = Closure::wrap(Box::new(move || {
            if !st.borrow().search_key.is_empty() {
                search::search(&st, false, true);
            }
        }) as Box<dyn FnMut()>);
        let _ = js_sys::Reflect::set(
            &obj,
            &JsValue::from_str("refreshSearch"),
            &f.into_js_value(),
        );
    }

    {
        let st = state.clone();
        let f = Closure::wrap(Box::new(move || {
            menu::close(&st, false, true);
            {
                let mut s = st.borrow_mut();
                s.busy = false;
                s.restoring = None;
            }
            helpers::update_archive(runtime::obj(&[("pending", JsValue::UNDEFINED)]));
            archive::leave_archive(&st);
            search::reset_search(&st);
        }) as Box<dyn FnMut()>);
        let _ = js_sys::Reflect::set(&obj, &JsValue::from_str("reset"), &f.into_js_value());
    }

    obj.into()
}

#[wasm_bindgen(js_name = roomHint)]
pub fn room_hint() {
    create::room_hint();
}

#[wasm_bindgen(js_name = editRoom)]
pub fn edit_room(open: JsValue, toolbar_source: JsValue) {
    create::edit_room(open.is_truthy(), toolbar_source);
}

#[wasm_bindgen(js_name = dismissCreate)]
pub fn dismiss_create() {
    create::dismiss_create();
}

#[wasm_bindgen(js_name = rejected)]
pub fn rejected(e: JsValue) -> bool {
    create::rejected(&e)
}

#[wasm_bindgen(js_name = updateCreate)]
pub fn update_create() {
    create::update_create();
}

#[wasm_bindgen(js_name = installCreateRoom)]
pub fn install_create_room() {
    create::install_create_room();
}
