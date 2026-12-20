use std::cell::RefCell;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;

use crate::dom;
use crate::rooms::helpers;
use crate::runtime;

thread_local! {
    static CREATE_HANDLERS: RefCell<Option<CreateHandlers>> = const { RefCell::new(None) };
}

struct CreateHandlers {
    _closures: Vec<JsValue>,
}

pub fn room_hint() {
    let visibility = runtime::id("room-visibility")
        .dyn_ref::<web_sys::HtmlSelectElement>()
        .map(|s| s.value())
        .unwrap_or_default();
    let layers_view = runtime::read("layersView");
    dom::call(
        &layers_view,
        "setCreateHint",
        &[JsValue::from_str(&visibility)],
    );
}

pub fn edit_room(open: bool, toolbar_source: JsValue) {
    if open && !helpers::me().is_truthy() {
        return;
    }
    let create_motion = runtime::read("createMotion");
    dom::call(&create_motion, "reset", &[]);
    let create = runtime::id("create");
    helpers::set_hidden(&create, !open);
    let add_room = runtime::id("add-room");
    let _ = add_room.set_attribute("aria-expanded", if open { "true" } else { "false" });
    let create_dialog = runtime::read("createDialog");

    if open {
        helpers::clear_notice();
        dom::call(&create_dialog, "showModal", &[]);
        helpers::place_alert();
        create.set_scroll_top(0);
        helpers::focus_no_scroll(&runtime::id("create-title"));
        let box_v = dom::get(&toolbar_source, "box");
        let ink_v = dom::get(&toolbar_source, "ink");
        let keyboard_v = dom::get(&toolbar_source, "keyboard");
        let lift_v = dom::get(&toolbar_source, "lift");
        dom::call(&create_motion, "open", &[box_v, ink_v, keyboard_v, lift_v]);
    } else if dom::get(&create_dialog, "open").is_truthy() {
        dom::call(&create_dialog, "close", &[]);
        helpers::clear_notice();
        helpers::place_alert();
    }
}

pub fn dismiss_create() {
    if runtime::read("creating").is_truthy() {
        return;
    }
    let create_motion = runtime::read("createMotion");
    let cb = Closure::once_into_js(|| {
        edit_room(false, JsValue::UNDEFINED);
        helpers::focus_no_scroll(&runtime::id("add-room"));
    });
    dom::call(&create_motion, "close", &[cb]);
}

pub fn rejected(e: &JsValue) -> bool {
    let status = helpers::api_err_status_raw(e).unwrap_or(f64::NAN);
    let code = helpers::str_prop(e, "code");
    (400.0..500.0).contains(&status) || code.as_deref() == Some("STORAGE_FULL")
}

pub fn update_create() {
    let create_attempt = runtime::read("createAttempt");
    let locked = create_attempt.is_truthy();
    let creating = runtime::read("creating").is_truthy();

    if let Some(name) = runtime::id("room-name").dyn_ref::<web_sys::HtmlTextAreaElement>() {
        name.set_read_only(locked);
    }
    if let Some(topic) = runtime::id("topic").dyn_ref::<web_sys::HtmlTextAreaElement>() {
        topic.set_read_only(locked);
    }
    if let Some(vis) = runtime::id("room-visibility").dyn_ref::<web_sys::HtmlSelectElement>() {
        vis.set_disabled(locked);
    }
    room_hint();

    if let Some(cancel) = runtime::id("cancel-room").dyn_ref::<web_sys::HtmlButtonElement>() {
        cancel.set_disabled(creating);
    }
    let control = runtime::read("control");
    let storage_full = dom::get(&control, "storage_full").is_truthy();
    if let Some(submit) = runtime::id("submit-room").dyn_ref::<web_sys::HtmlButtonElement>() {
        submit.set_disabled(creating || (!locked && storage_full));
    }

    let state = if creating {
        "creating"
    } else if locked {
        "retry"
    } else {
        "idle"
    };
    let layers_view = runtime::read("layersView");
    dom::call(&layers_view, "setCreateSubmit", &[JsValue::from_str(state)]);
    helpers::set_hidden(&runtime::id("create-error"), !locked || creating);
}

fn random_uuid() -> String {
    let crypto = dom::get(&js_sys::global(), "crypto");
    dom::call(&crypto, "randomUUID", &[])
        .as_string()
        .unwrap_or_default()
}

pub fn install_create_room() {
    let mut closures: Vec<JsValue> = Vec::with_capacity(4);

    let visibility = runtime::id("room-visibility");
    let on_change = Closure::wrap(Box::new(move |_e: web_sys::Event| {
        room_hint();
    }) as Box<dyn FnMut(web_sys::Event)>);
    let on_change_js = on_change.into_js_value();
    dom::set(visibility.as_ref(), "onchange", &on_change_js);
    closures.push(on_change_js);

    let add_room = runtime::id("add-room");
    let on_add = Closure::wrap(Box::new(move |_e: web_sys::Event| {
        let create = runtime::id("create");
        if !helpers::is_hidden(&create) {
            dismiss_create();
            return;
        }
        let source = runtime::try_invoke("toolbarPress", &[runtime::id("add-room").into()])
            .unwrap_or(JsValue::UNDEFINED);
        edit_room(true, source);
    }) as Box<dyn FnMut(web_sys::Event)>);
    let on_add_js = on_add.into_js_value();
    dom::set(add_room.as_ref(), "onclick", &on_add_js);
    closures.push(on_add_js);

    let cancel_room = runtime::id("cancel-room");
    let on_cancel = Closure::wrap(Box::new(move |_e: web_sys::Event| {
        let creating = runtime::read("creating").is_truthy();
        let has_attempt = runtime::read("createAttempt").is_truthy();
        if creating {
            return;
        }
        if has_attempt {
            let confirmed = helpers::window()
                .confirm_with_message(&dom::t("room.discardCreate"))
                .unwrap_or(false);
            if !confirmed {
                return;
            }
        }
        runtime::write("createAttempt", &JsValue::NULL);
        if let Some(form) = runtime::id("create").dyn_ref::<web_sys::HtmlFormElement>() {
            form.reset();
        }
        update_create();
        dismiss_create();
    }) as Box<dyn FnMut(web_sys::Event)>);
    let on_cancel_js = on_cancel.into_js_value();
    dom::set(cancel_room.as_ref(), "onclick", &on_cancel_js);
    closures.push(on_cancel_js);

    let title = runtime::id("room-name");
    dom::listen(&title, "keydown", |event| {
        let Some(key) = event.dyn_ref::<web_sys::KeyboardEvent>() else {
            return;
        };
        if key.key() == "Enter" && !key.is_composing() && key.key_code() != 229 {
            event.prevent_default();
            if let Some(form) = runtime::id("create").dyn_ref::<web_sys::HtmlFormElement>() {
                let _ = form.request_submit();
            }
        }
    });
    dom::listen(&title, "input", |_| {
        let field = runtime::id("room-name").unchecked_into::<web_sys::HtmlTextAreaElement>();
        let value = field.value();
        if value.contains('\n') {
            let caret = field.selection_start().ok().flatten();
            field.set_value(&value.replace('\n', " "));
            if let Some(pos) = caret {
                let _ = field.set_selection_range(pos, pos);
            }
        }
    });

    let create_form = runtime::id("create");
    let on_submit = Closure::wrap(Box::new(move |e: web_sys::Event| {
        e.prevent_default();
        let create_motion = runtime::read("createMotion");
        let submit_disabled = runtime::id("submit-room")
            .dyn_ref::<web_sys::HtmlButtonElement>()
            .map(|b| b.disabled())
            .unwrap_or(false);
        let me = helpers::me();
        if !me.is_truthy() || dom::get(&create_motion, "closing").is_truthy() || submit_disabled {
            return;
        }
        let name = runtime::id("room-name")
            .dyn_ref::<web_sys::HtmlTextAreaElement>()
            .map(|i| i.value().trim().to_string())
            .unwrap_or_default();
        let topic = runtime::id("topic")
            .dyn_ref::<web_sys::HtmlTextAreaElement>()
            .map(|t| t.value().trim().to_string())
            .unwrap_or_default();
        if name.is_empty() {
            helpers::notice(&dom::t("room.nameRequired"));
            return;
        }
        helpers::clear_notice();
        let existing_attempt = runtime::read("createAttempt");
        let retrying = existing_attempt.is_truthy();
        let visibility = runtime::id("room-visibility")
            .dyn_ref::<web_sys::HtmlSelectElement>()
            .map(|s| s.value())
            .unwrap_or_default();
        let attempt = if retrying {
            existing_attempt
        } else {
            let fresh = runtime::obj(&[
                ("name", JsValue::from_str(&name)),
                ("topic", JsValue::from_str(&topic)),
                ("visibility", JsValue::from_str(&visibility)),
                ("client_room_id", JsValue::from_str(&random_uuid())),
            ]);
            runtime::write("createAttempt", &fresh);
            fresh
        };
        let origin = helpers::page_version();
        let session = helpers::session_version();
        runtime::write("creating", &JsValue::from_bool(true));
        update_create();

        let me_id = helpers::str_prop(&me, "id");
        spawn_local(async move {
            let api_res =
                runtime::request("api", &[JsValue::from_str("chat_create_room"), attempt]).await;
            let room = match api_res {
                Ok(room) => {
                    let valid = helpers::str_prop(&room, "id")
                        .map(|s| !s.is_empty())
                        .unwrap_or(false)
                        && helpers::str_prop(&room, "name").as_deref() == Some(&name)
                        && helpers::str_prop(&room, "topic").as_deref() == Some(&topic)
                        && helpers::str_prop(&room, "created_by") == me_id
                        && helpers::str_prop(&room, "visibility").as_deref() == Some(&visibility)
                        && helpers::bool_prop(&room, "can_write").is_some();
                    if !valid {
                        let err = helpers::make_error("unconfirmed");
                        let should_clear = !retrying && rejected(&err);
                        if should_clear {
                            runtime::write("createAttempt", &JsValue::NULL);
                        }
                        runtime::write("creating", &JsValue::from_bool(false));
                        update_create();
                        if rejected(&err) && session == helpers::session_version() {
                            helpers::notice(&helpers::explain(&err));
                        }
                        return;
                    }
                    runtime::write("createAttempt", &JsValue::NULL);
                    if let Some(form) = runtime::id("create").dyn_ref::<web_sys::HtmlFormElement>()
                    {
                        form.reset();
                    }
                    edit_room(false, JsValue::UNDEFINED);
                    room
                }
                Err(e) => {
                    let is_rejected = rejected(&e);
                    if is_rejected && !retrying {
                        runtime::write("createAttempt", &JsValue::NULL);
                    }
                    runtime::write("creating", &JsValue::from_bool(false));
                    update_create();
                    if is_rejected && session == helpers::session_version() {
                        helpers::notice(&helpers::explain(&e));
                    }
                    return;
                }
            };

            runtime::write("creating", &JsValue::from_bool(false));
            update_create();

            let sync_version = runtime::read("syncVersion").as_f64().unwrap_or(0.0);
            runtime::write("syncVersion", &JsValue::from_f64(sync_version + 1.0));

            let rooms = helpers::js_rooms_array();
            let room_id = helpers::str_prop(&room, "id").unwrap_or_default();
            if helpers::object_find_by_id(&rooms, &room_id).is_none() {
                rooms.unshift(&room);
            }
            let _ = runtime::try_invoke("drawRooms", &[]);

            if helpers::page_version() == origin {
                let drawer = runtime::read("roomDrawer");
                let promise = dom::call(&drawer, "select", &[room]);
                if promise.is_instance_of::<js_sys::Promise>() {
                    if let Err(e) =
                        wasm_bindgen_futures::JsFuture::from(js_sys::Promise::resolve(&promise))
                            .await
                    {
                        if session == helpers::session_version() {
                            helpers::notice(&helpers::explain(&e));
                        }
                        return;
                    }
                }
            } else {
                helpers::notice(&dom::t("room.created"));
            }

            if !runtime::read("deltaEnabled").is_truthy() {
                if let Err(e) = runtime::request("refresh", &[]).await {
                    if session == helpers::session_version() {
                        helpers::notice(&helpers::explain(&e));
                    }
                }
            }
        });
    }) as Box<dyn FnMut(web_sys::Event)>);
    let on_submit_js = on_submit.into_js_value();
    dom::set(create_form.as_ref(), "onsubmit", &on_submit_js);
    closures.push(on_submit_js);

    CREATE_HANDLERS.with(|cell| {
        *cell.borrow_mut() = Some(CreateHandlers {
            _closures: closures,
        });
    });
}
