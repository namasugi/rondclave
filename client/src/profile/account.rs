use crate::profile::{
    bump_global_counter, focus_no_scroll, focus_plain, is_inert, is_strict_eq, set_disabled,
    set_hidden, set_inert, set_ui_label, set_ui_label_clear,
};
use crate::{dom, runtime};
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

fn profile_form() -> web_sys::HtmlFormElement {
    runtime::id("profile-editor")
        .dyn_into::<web_sys::HtmlFormElement>()
        .expect("profile-editor should be form")
}

fn name_field() -> web_sys::HtmlInputElement {
    runtime::id("profile-name")
        .dyn_into::<web_sys::HtmlInputElement>()
        .expect("profile-name should be input")
}

fn handle_field() -> web_sys::HtmlInputElement {
    runtime::id("profile-handle")
        .dyn_into::<web_sys::HtmlInputElement>()
        .expect("profile-handle should be input")
}

fn is_valid_handle(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    if bytes.is_empty() || bytes.len() > 48 {
        return false;
    }
    if !bytes[0].is_ascii_alphanumeric() {
        return false;
    }
    bytes[1..]
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
}

fn is_reserved_handle(handle: &str) -> bool {
    let bytes = handle.as_bytes();
    bytes.len() == 26
        && bytes[0] == b'm'
        && bytes[1] == b'_'
        && bytes[2..]
            .iter()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
}

#[wasm_bindgen(js_name = displayAccount)]
pub fn display_account(person: JsValue) {
    let me = runtime::read("me");
    let display_name = dom::get(&person, "display_name");
    let public_id = runtime::invoke("publicID", &[person]);
    dom::set(&me, "display_name", &display_name);
    dom::set(&me, "handle", &public_id);

    let role = if runtime::invoke("isOwner", &[]).is_truthy() {
        dom::t("common.owner")
    } else {
        dom::t("common.member")
    };
    let role_el = runtime::id("identity-role");
    role_el.set_text_content(Some(&role));
    let name_str = display_name.as_string().unwrap_or_default();
    set_hidden(&role_el, name_str == role);
    runtime::id("identity-name").set_text_content(Some(&name_str));
    let handle_str = public_id.as_string().unwrap_or_default();
    runtime::id("identity-id").set_text_content(Some(&format!("@{handle_str}")));
}

#[wasm_bindgen(js_name = closeProfileEditor)]
pub fn close_profile_editor() {
    runtime::write("accountDraft", &JsValue::UNDEFINED);
    let form = profile_form();
    set_hidden(&form, true);
    set_inert(&form, false);
    form.reset();
    set_ui_label_clear(&runtime::id("profile-error"));
    let edit_btn = runtime::id("edit-profile");
    let _ = edit_btn.set_attribute("aria-expanded", "false");
    set_disabled(&edit_btn, false);
}

#[wasm_bindgen(js_name = validateProfile)]
pub fn validate_profile() -> JsValue {
    let draft = runtime::read("accountDraft");
    if !draft.is_truthy() || dom::get(&draft, "stale").is_truthy() {
        return JsValue::UNDEFINED;
    }
    let display_name = name_field().value().trim().to_string();
    let raw = handle_field().value().trim().to_string();
    let mut error: Option<&'static str> = None;
    if display_name.chars().count() > 80 {
        error = Some("profile.displayNameTooLong");
    } else if !raw.is_empty() && !is_valid_handle(&raw) {
        error = Some("profile.handleInvalid");
    }
    let handle = raw.to_lowercase();
    let me_id = dom::get(&runtime::read("me"), "id").as_string();
    if is_reserved_handle(&handle) && me_id.as_deref() != Some(handle.as_str()) {
        error = Some("profile.handleReserved");
    }

    let err_el = runtime::id("profile-error");
    match error {
        Some(key) => set_ui_label(&err_el, move || dom::t(key)),
        None => set_ui_label_clear(&err_el),
    }

    let expected_name = dom::get(&draft, "expected_display_name")
        .as_string()
        .unwrap_or_default();
    let expected_handle = dom::get(&draft, "expected_handle")
        .as_string()
        .unwrap_or_default();
    let disabled = error.is_some()
        || display_name.is_empty()
        || handle.is_empty()
        || (display_name == expected_name && handle == expected_handle);
    let save_btn = runtime::id("profile-save");
    set_disabled(&save_btn, disabled);
    if disabled {
        JsValue::UNDEFINED
    } else {
        runtime::obj(&[
            ("display_name", JsValue::from_str(&display_name)),
            ("handle", JsValue::from_str(&handle)),
        ])
    }
}

pub(crate) fn init_account() {
    let edit_btn = runtime::id("edit-profile");
    dom::listen(edit_btn.as_ref(), "click", |_| {
        let me = runtime::read("me");
        let form = profile_form();
        if !me.is_truthy() || is_inert(&form) {
            return;
        }
        if runtime::read("accountDraft").is_truthy() {
            close_profile_editor();
            return;
        }
        let expected_display_name = dom::get(&me, "display_name");
        let expected_handle = dom::get(&me, "handle");
        let draft = runtime::obj(&[
            ("viewer", runtime::invoke("viewer", &[])),
            ("expected_display_name", expected_display_name.clone()),
            ("expected_handle", expected_handle.clone()),
        ]);
        runtime::write("accountDraft", &draft);
        name_field().set_value(&expected_display_name.as_string().unwrap_or_default());
        handle_field().set_value(&expected_handle.as_string().unwrap_or_default());
        set_hidden(&form, false);
        let _ = runtime::id("edit-profile").set_attribute("aria-expanded", "true");
        let _ = validate_profile();
        focus_plain(&name_field());
    });

    let cancel_btn = runtime::id("profile-cancel");
    dom::listen(cancel_btn.as_ref(), "click", |_| {
        close_profile_editor();
        focus_no_scroll(&runtime::id("edit-profile"));
    });

    let form = profile_form();
    dom::listen(form.as_ref(), "keydown", |event| {
        let Ok(ke) = event.dyn_into::<web_sys::KeyboardEvent>() else {
            return;
        };
        if ke.key() == "Escape" && !ke.is_composing() && !is_inert(&profile_form()) {
            ke.prevent_default();
            if let Ok(cancel) = runtime::id("profile-cancel").dyn_into::<web_sys::HtmlElement>() {
                cancel.click();
            }
        }
    });

    let handle_el = handle_field();
    dom::listen(handle_el.as_ref(), "input", |event| {
        let composing = dom::get(event.as_ref(), "isComposing").is_truthy();
        let field = handle_field();
        let val = field.value();
        if !composing && val.starts_with('@') {
            field.set_value(&val[1..]);
        }
    });

    let form = profile_form();
    dom::listen(form.as_ref(), "input", |_| {
        let _ = validate_profile();
    });

    let form = profile_form();
    dom::listen(form.as_ref(), "submit", |event| {
        event.prevent_default();
        let me = runtime::read("me");
        let form = profile_form();
        if !me.is_truthy() || is_inert(&form) {
            return;
        }
        let update = validate_profile();
        if !update.is_truthy() {
            return;
        }
        let edit = runtime::read("accountDraft");
        let session = runtime::read("sessionVersion");
        set_inert(&form, true);
        set_disabled(&runtime::id("edit-profile"), true);

        wasm_bindgen_futures::spawn_local(async move {
            submit_profile(me, edit, update, session).await;
        });
    });
}

async fn submit_profile(me: JsValue, edit: JsValue, update: JsValue, session: JsValue) {
    let payload = js_sys::Object::new();
    let _ = js_sys::Object::assign(&payload, &edit.clone().unchecked_into());
    let _ = js_sys::Object::assign(&payload, &update.clone().unchecked_into());

    let res = runtime::request("api", &[JsValue::from_str("my_profile"), payload.into()]).await;

    match res.and_then(|saved| {
        let me_id = dom::get(&me, "id");
        let valid = is_strict_eq(&dom::get(&saved, "id"), &me_id)
            && is_strict_eq(
                &dom::get(&saved, "display_name"),
                &dom::get(&update, "display_name"),
            )
            && is_strict_eq(&dom::get(&saved, "handle"), &dom::get(&update, "handle"));
        if valid {
            Ok(saved)
        } else {
            Err(js_sys::Error::new("profile").into())
        }
    }) {
        Ok(saved) => {
            if !is_strict_eq(&session, &runtime::read("sessionVersion")) {
                return;
            }
            bump_global_counter("accountVersion");
            display_account(saved);
            bump_global_counter("rosterGeneration");
            runtime::write("roster", &JsValue::NULL);
            if is_strict_eq(&runtime::read("accountDraft"), &edit) {
                close_profile_editor();
                focus_no_scroll(&runtime::id("edit-profile"));
                runtime::invoke("notice", &[JsValue::from_str(&dom::t("profile.saved"))]);
            }
            runtime::invoke("invalidate", &[JsValue::from_f64(0.0)]);
        }
        Err(error) => {
            if !is_strict_eq(&session, &runtime::read("sessionVersion"))
                || !is_strict_eq(&runtime::read("accountDraft"), &edit)
            {
                return;
            }
            let form = profile_form();
            set_inert(&form, false);
            set_disabled(&runtime::id("edit-profile"), false);
            let code = dom::get(&error, "code").as_string().unwrap_or_default();
            let err_el = runtime::id("profile-error");
            if code == "HANDLE_TAKEN" {
                set_ui_label(&err_el, || dom::t("profile.handleUnavailable"));
                focus_plain(&handle_field());
            } else if code == "CONFLICT" || code == "ACCESS_CHANGED" {
                dom::set(&edit, "stale", &JsValue::TRUE);
                set_disabled(&runtime::id("profile-save"), true);
                set_ui_label(&err_el, || dom::t("profile.concurrentUpdate"));
                runtime::invoke("invalidate", &[JsValue::from_f64(0.0)]);
            } else {
                set_ui_label(&err_el, move || {
                    if code == "INVALID_INPUT" {
                        dom::t("profile.invalid")
                    } else {
                        runtime::invoke("explain", std::slice::from_ref(&error))
                            .as_string()
                            .unwrap_or_default()
                    }
                });
                runtime::invoke("invalidate", &[JsValue::from_f64(0.0)]);
            }
        }
    }
}
