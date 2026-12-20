use std::rc::Rc;

use wasm_bindgen::JsCast;
use wasm_bindgen::JsValue;
use wasm_bindgen_futures::{future_to_promise, spawn_local, JsFuture};
use web_sys::{
    AbortController, Element, HtmlButtonElement, HtmlInputElement, HtmlTextAreaElement, Node,
};

use super::webauthn::{
    call_credentials, can_use_passkeys, credential_json, failure_text, is_digits6, is_hex64,
    is_valid_provider_id, js_error, js_trim, options_from_json, provider_origin,
    user_activation_inactive, validate_setup_display_name,
};
use super::{set_hidden, static_thunk, AccessState, PreparedAddition};
use crate::dom;

struct Provider {
    id: String,
    label: String,
    authorization_origin: String,
}

async fn await_js(val: Result<JsValue, JsValue>) -> Result<JsValue, JsValue> {
    let v = val?;
    if let Some(promise) = v.dyn_ref::<js_sys::Promise>() {
        JsFuture::from(promise.clone()).await
    } else if v.is_object() && dom::get(&v, "then").is_function() {
        JsFuture::from(js_sys::Promise::resolve(&v)).await
    } else {
        Ok(v)
    }
}

fn call_request(
    state: &AccessState,
    op: &str,
    args: &JsValue,
    mode: Option<&str>,
) -> Result<JsValue, JsValue> {
    let op_val = JsValue::from_str(op);
    match mode {
        Some(m) => state
            .request
            .call3(&JsValue::UNDEFINED, &op_val, args, &JsValue::from_str(m)),
        None => state.request.call2(&JsValue::UNDEFINED, &op_val, args),
    }
}

fn make_obj(pairs: &[(&str, JsValue)]) -> JsValue {
    let obj = js_sys::Object::new();
    for (k, v) in pairs {
        dom::set(obj.as_ref(), k, v);
    }
    obj.into()
}

fn input_value(state: &AccessState, id: &str) -> String {
    state
        .el(id)
        .and_then(|el| el.dyn_into::<HtmlInputElement>().ok())
        .map(|i| i.value())
        .unwrap_or_default()
}

fn set_input_value(state: &AccessState, id: &str, value: &str) {
    if let Some(el) = state
        .el(id)
        .and_then(|el| el.dyn_into::<HtmlInputElement>().ok())
    {
        el.set_value(value);
    }
}

fn focus_el(el: &Element) {
    if let Some(html) = el.dyn_ref::<web_sys::HtmlElement>() {
        let _ = html.focus();
    }
}

fn now_ms() -> f64 {
    web_sys::window()
        .and_then(|w| w.performance())
        .map(|p| p.now())
        .unwrap_or(0.0)
}

fn is_active_action(state: &AccessState, action_id: u64) -> bool {
    state
        .data
        .borrow()
        .action
        .as_ref()
        .map(|a| a.id == action_id)
        .unwrap_or(false)
}

fn set_status(state: &AccessState, in_settings: bool, thunk: Option<JsValue>) {
    if in_settings {
        state.label_passkey_status(thunk);
    } else {
        state.label_message(thunk);
    }
}

fn failure_thunk(
    state: &AccessState,
    error: JsValue,
    mode: String,
    finishing: bool,
    linked: bool,
) -> JsValue {
    let explain = state.explain.clone();
    wasm_bindgen::closure::Closure::<dyn FnMut() -> String>::new(move || {
        failure_text(&error, &mode, finishing, linked, &explain)
    })
    .into_js_value()
}

fn rate_or_start_failed_thunk(state: &AccessState, error: JsValue) -> JsValue {
    let explain = state.explain.clone();
    wasm_bindgen::closure::Closure::<dyn FnMut() -> String>::new(move || {
        if dom::get(&error, "code").as_string().as_deref() == Some("RATE_LIMITED") {
            explain
                .call1(&JsValue::UNDEFINED, &error)
                .ok()
                .and_then(|v| v.as_string())
                .unwrap_or_default()
        } else {
            dom::t("auth.providerStartFailed")
        }
    })
    .into_js_value()
}

pub(super) fn methods(state: Rc<AccessState>) -> js_sys::Promise {
    state.show("method", None);
    if let Some(retry) = state.el("retry-methods") {
        set_hidden(&retry, true);
    }
    state.label_method_status(Some("auth.loadingMethods"));
    let token = state.data.borrow().token.clone();
    let req = call_request(
        &state,
        "sso/providers",
        &make_obj(&[("token", JsValue::from_str(&token))]),
        None,
    );

    future_to_promise(async move {
        let outcome = async {
            let resp = await_js(req).await?;
            let (entry, cur_token) = {
                let d = state.data.borrow();
                (d.entry.clone(), d.token.clone())
            };
            if entry.as_deref() != Some("invite") || cur_token.is_empty() {
                return Ok::<bool, JsValue>(false);
            }
            let providers_val = dom::get(&resp, "providers");
            if !js_sys::Array::is_array(&providers_val) {
                return Err(js_error("providers"));
            }
            let arr = providers_val.unchecked_into::<js_sys::Array>();
            if arr.length() > 8 {
                return Err(js_error("providers"));
            }
            let mut providers = Vec::with_capacity(arr.length() as usize);
            for i in 0..arr.length() {
                let item = arr.get(i);
                let Some(id) = dom::get(&item, "id").as_string() else {
                    return Err(js_error("provider"));
                };
                let Some(label_raw) = dom::get(&item, "label").as_string() else {
                    return Err(js_error("provider"));
                };
                let Some(origin) = dom::get(&item, "authorization_origin").as_string() else {
                    return Err(js_error("provider"));
                };
                let label = js_trim(&label_raw).to_string();
                if !is_valid_provider_id(&id) || label.is_empty() || !provider_origin(&origin) {
                    return Err(js_error("provider"));
                }
                providers.push(Provider {
                    id,
                    label,
                    authorization_origin: origin,
                });
            }

            let doc = dom::document();
            let mut buttons: Vec<Node> = Vec::with_capacity(providers.len());
            for (idx, provider) in providers.iter().enumerate() {
                let duplicate = providers
                    .iter()
                    .enumerate()
                    .any(|(j, p)| j != idx && p.label == provider.label);
                let btn = doc
                    .create_element("button")?
                    .dyn_into::<HtmlButtonElement>()?;
                btn.set_type("button");
                btn.set_class_name("sso-provider");
                let _ = btn.set_attribute("data-provider", &provider.id);
                let _ = btn.set_attribute("aria-describedby", "sso-hint");
                let text = if duplicate {
                    format!("{} ({})", provider.label, provider.id)
                } else {
                    provider.label.clone()
                };
                let _ = btn.append_child(&doc.create_text_node(&text));
                if let Ok(icon_val) = state
                    .icon
                    .call1(&JsValue::UNDEFINED, &JsValue::from_str("visit-icon"))
                {
                    if let Some(icon_node) = icon_val.dyn_ref::<Node>() {
                        let _ = btn.append_child(icon_node);
                    }
                }
                let weak = Rc::downgrade(&state);
                let pid = provider.id.clone();
                let porigin = provider.authorization_origin.clone();
                dom::listen(btn.as_ref(), "click", move |_| {
                    if let Some(st) = weak.upgrade() {
                        begin_sso(st, &pid, &porigin);
                    }
                });
                buttons.push(btn.into());
            }

            state.label_method_status(None);
            if let Some(container) = state.el("sso-providers") {
                container.replace_children_with_node_0();
                for node in buttons {
                    let _ = container.append_child(&node);
                }
            }
            let code_only = providers.is_empty();
            state.data.borrow_mut().code_only = code_only;
            if let Some(choice) = state.el("sso-choice") {
                set_hidden(&choice, code_only);
            }
            let method_empty = state.data.borrow().method.is_empty();
            if code_only && method_empty {
                state.join("code");
            }
            Ok(true)
        }
        .await;

        let should_update_back = match outcome {
            Ok(v) => v,
            Err(error) => {
                let (entry, cur_token) = {
                    let d = state.data.borrow();
                    (d.entry.clone(), d.token.clone())
                };
                if entry.as_deref() != Some("invite") || cur_token.is_empty() {
                    return Ok(JsValue::UNDEFINED);
                }
                let status = dom::get(&error, "status").as_f64();
                if status == Some(401.0) {
                    state.clear(Some(static_thunk("auth.inviteUnavailable")));
                    return Ok(JsValue::UNDEFINED);
                }
                if status == Some(403.0) {
                    state.clear(Some(static_thunk("auth.joinForbidden")));
                    return Ok(JsValue::UNDEFINED);
                }
                state.label_method_status(Some("auth.providerLoadFailed"));
                if let Some(retry) = state.el("retry-methods") {
                    set_hidden(&retry, false);
                }
                true
            }
        };

        if should_update_back {
            let method_is_code = state.data.borrow().method == "code";
            if method_is_code && !state.can_reselect() {
                state.label_back("auth.backToSignIn");
            }
        }
        Ok(JsValue::UNDEFINED)
    })
}

fn begin_sso(state: Rc<AccessState>, provider_id: &str, authorization_origin: &str) {
    let providers_hidden = state
        .el("entry-providers")
        .map(|el| {
            el.dyn_ref::<web_sys::HtmlElement>()
                .map(|h| h.hidden())
                .unwrap_or_else(|| el.has_attribute("hidden"))
        })
        .unwrap_or(true);
    let token = {
        let d = state.data.borrow();
        if d.action.is_some()
            || d.entry.as_deref() != Some("invite")
            || !d.method.is_empty()
            || d.token.is_empty()
            || providers_hidden
        {
            return;
        }
        d.token.clone()
    };

    let Ok(controller) = AbortController::new() else {
        return;
    };
    let signal = controller.signal();
    let action_id = state.start_action(controller);
    state.busy(true);
    state.label_message(None);

    let req = call_request(
        &state,
        "sso/start",
        &make_obj(&[
            ("token", JsValue::from_str(&token)),
            ("provider", JsValue::from_str(provider_id)),
        ]),
        None,
    );
    let expected_origin = authorization_origin.to_string();

    spawn_local(async move {
        let outcome = async {
            let result = await_js(req).await?;
            if signal.aborted() {
                return Ok::<(), JsValue>(());
            }
            let Some(url_str) = dom::get(&result, "url").as_string() else {
                return Err(js_error("redirect"));
            };
            let url = web_sys::Url::new(&url_str).map_err(|_| js_error("redirect"))?;
            let proto = url.protocol();
            if url.origin() != expected_origin
                || (proto != "https:" && proto != "http:")
                || !url.username().is_empty()
                || !url.password().is_empty()
                || !url.hash().is_empty()
            {
                return Err(js_error("redirect"));
            }
            if let Some(win) = web_sys::window() {
                let _ = win.location().replace(&url.href());
            }
            Ok(())
        }
        .await;

        if let Err(error) = outcome {
            if !is_active_action(&state, action_id) {
                return;
            }
            state.data.borrow_mut().action = None;
            state.busy(false);
            state.label_message(Some(rate_or_start_failed_thunk(&state, error)));
        }
    });
}

pub(super) fn authenticate(state: Rc<AccessState>, mode: &'static str) {
    if state.data.borrow().action.is_some() {
        return;
    }
    let in_settings = mode == "add" || mode == "confirm_add";
    if !can_use_passkeys() {
        set_status(
            &state,
            in_settings,
            Some(static_thunk("auth.passkeyRequirements")),
        );
        return;
    }

    let args = js_sys::Object::new();
    dom::set(args.as_ref(), "mode", &JsValue::from_str(mode));

    if mode == "invite" || mode == "setup" {
        let token = state.data.borrow().token.clone();
        dom::set(args.as_ref(), "token", &JsValue::from_str(&token));
    }

    if mode == "setup" {
        {
            let d = state.data.borrow();
            if d.entry.as_deref() != Some("setup") || d.token.is_empty() {
                return;
            }
        }
        let field = state.el("setup-name");
        let raw = field
            .as_ref()
            .and_then(|el| el.dyn_ref::<HtmlInputElement>())
            .map(|i| i.value())
            .unwrap_or_default();
        let name = js_trim(&raw);
        if let Some(err_key) = validate_setup_display_name(&raw, name) {
            set_status(&state, in_settings, Some(static_thunk(err_key)));
            if let Some(el) = field {
                focus_el(&el);
            }
            return;
        }
        dom::set(args.as_ref(), "display_name", &JsValue::from_str(name));
        let loc = state
            .locale
            .call0(&JsValue::UNDEFINED)
            .unwrap_or(JsValue::UNDEFINED);
        dom::set(args.as_ref(), "locale", &loc);
    }

    if mode == "invite" {
        let method = {
            let d = state.data.borrow();
            if d.entry.as_deref() != Some("invite") || d.token.is_empty() || d.method.is_empty() {
                return;
            }
            d.method.clone()
        };
        dom::set(args.as_ref(), "method", &JsValue::from_str(&method));
        let join_raw = input_value(&state, "join-name");
        let join_name = js_trim(&join_raw);
        if join_name.is_empty() {
            set_status(
                &state,
                in_settings,
                Some(static_thunk("auth.displayNameRequired")),
            );
            return;
        }
        dom::set(args.as_ref(), "display_name", &JsValue::from_str(join_name));
    }

    if mode == "recover" {
        let recovery_raw = input_value(&state, "recovery-input");
        let recovery_trimmed = js_trim(&recovery_raw);
        dom::set(args.as_ref(), "token", &JsValue::from_str(recovery_trimmed));
    }

    let login = mode == "login" || mode == "confirm_add";
    let prepared: Option<PreparedAddition> = if mode == "add" {
        state.data.borrow().add_prepared.clone()
    } else {
        None
    };

    if let Some(ref p) = prepared {
        if p.until <= now_ms() {
            if p.verified {
                state.request_confirmation();
            } else {
                state.reset_addition();
                set_status(
                    &state,
                    in_settings,
                    Some(static_thunk("security.enrollmentExpired")),
                );
            }
            return;
        }
    }

    let Ok(controller) = AbortController::new() else {
        return;
    };
    let signal = controller.signal();
    let action_id = state.start_action(controller);
    state.busy(true);
    set_status(
        &state,
        in_settings,
        Some(static_thunk(if in_settings {
            "security.preparing"
        } else {
            ""
        })),
    );

    // Execute synchronously up to the first await so a prepared passkey creation
    // calls navigator.credentials.create inside the trusted click gesture.
    let prepared_verified = prepared.as_ref().map(|p| p.verified).unwrap_or(false);
    let initial_cred = if let Some(ref p) = prepared {
        if in_settings {
            set_status(
                &state,
                true,
                Some(static_thunk(if mode == "confirm_add" {
                    "security.continueVerification"
                } else {
                    "security.continuePasskeySetup"
                })),
            );
        }
        Some((
            p.ticket.clone(),
            call_credentials(login, &p.public_key, &signal),
        ))
    } else {
        None
    };

    let begin_req = if initial_cred.is_none() {
        Some(call_request(&state, "begin", args.as_ref(), Some(mode)))
    } else {
        None
    };

    spawn_local(async move {
        let mut finishing = false;
        let outcome: Result<(), JsValue> = async {
            let (ticket, key) = if let Some((ticket, cred_res)) = initial_cred {
                let key = await_js(cred_res).await?;
                if signal.aborted() {
                    return Ok(());
                }
                (ticket, key)
            } else {
                let begin = await_js(begin_req.unwrap()).await?;
                if signal.aborted() {
                    return Ok(());
                }
                let begin_options = dom::get(&begin, "options");
                let begin_ticket = dom::get(&begin, "ticket").as_string().unwrap_or_default();
                if !begin_options.is_truthy() || begin_ticket.is_empty() {
                    return Err(js_error("begin"));
                }
                if mode == "add" && user_activation_inactive() {
                    state.prepare_addition(&begin, false)?;
                    return Ok(());
                }
                let public_key = options_from_json(&begin_options, login)?;
                if in_settings {
                    set_status(
                        &state,
                        true,
                        Some(static_thunk(if mode == "confirm_add" {
                            "security.continueVerification"
                        } else {
                            "security.continuePasskeySetup"
                        })),
                    );
                }
                let key = await_js(call_credentials(login, &public_key, &signal)).await?;
                if signal.aborted() {
                    return Ok(());
                }
                (begin_ticket, key)
            };

            if !key.is_truthy()
                || dom::get(&key, "type").as_string().as_deref() != Some("public-key")
            {
                return Err(js_error("credential"));
            }
            let response = credential_json(&key, login)?;
            finishing = true;
            if mode == "add" {
                state.reset_addition();
            }
            if in_settings {
                set_status(
                    &state,
                    true,
                    Some(static_thunk(if mode == "confirm_add" {
                        "security.verifying"
                    } else {
                        "security.savingPasskey"
                    })),
                );
            }
            let finish_args = make_obj(&[
                ("ticket", JsValue::from_str(&ticket)),
                ("response", response),
            ]);
            let result = await_js(call_request(&state, "finish", &finish_args, Some(mode))).await?;
            if signal.aborted() {
                return Ok(());
            }

            if mode == "confirm_add" {
                if dom::get(&result, "status").as_string().as_deref() != Some("add_ready") {
                    return Err(js_error("unconfirmed"));
                }
                state.prepare_addition(&result, true)?;
                return Ok(());
            }

            if mode == "invite" {
                let current_method = state.data.borrow().method.clone();
                let is_code = current_method == "code";
                let confirmation = dom::get(&result, "confirmation").as_string();
                let bad_confirmation =
                    is_code && !confirmation.as_deref().map(is_digits6).unwrap_or(false);
                if dom::get(&result, "status").as_string().as_deref() != Some("pending")
                    || dom::get(&result, "method").as_string().as_deref()
                        != Some(current_method.as_str())
                    || bad_confirmation
                {
                    return Err(js_error("pending"));
                }
                {
                    let mut d = state.data.borrow_mut();
                    d.token.clear();
                    d.method.clear();
                }
                set_input_value(&state, "join-name", "");
                state.label_pending_hint(Some(if is_code {
                    "auth.shareCodeOnly"
                } else {
                    "auth.requestSent"
                }));
                if let Some(el) = state.el("verification-number") {
                    el.set_text_content(Some(if is_code {
                        confirmation.as_deref().unwrap_or("")
                    } else {
                        ""
                    }));
                    set_hidden(&el, !is_code);
                }
                state.show("pending", None);
                return Ok(());
            }

            if dom::get(&result, "status").as_string().as_deref() != Some("signed_in") {
                return Err(js_error("unconfirmed"));
            }

            if mode == "add" {
                set_status(&state, true, Some(static_thunk("security.passkeyAdded")));
                let _ = await_js(state.load_keys.call0(&JsValue::UNDEFINED)).await?;
                return Ok(());
            }

            state.changed();

            if mode == "setup" || mode == "recover" {
                state.data.borrow_mut().token.clear();
                set_input_value(&state, "recovery-input", "");
                let code = dom::get(&result, "recovery_code").as_string();
                let Some(code) = code.filter(|c| is_hex64(c)) else {
                    return Err(js_error("missing recovery"));
                };
                if let Some(ta) = state
                    .el("recovery-code")
                    .and_then(|el| el.dyn_into::<HtmlTextAreaElement>().ok())
                {
                    ta.set_value(&code);
                }
                state.show("saved", None);
                return Ok(());
            }

            state.clear(None);
            let _ = await_js(state.start.call0(&JsValue::UNDEFINED)).await?;
            Ok(())
        }
        .await;

        if let Err(error) = outcome {
            if !signal.aborted() {
                let code = dom::get(&error, "code").as_string();
                let status = dom::get(&error, "status").as_f64();
                if mode == "add"
                    && (code.as_deref() == Some("REAUTH_REQUIRED")
                        || (prepared_verified && finishing && status == Some(401.0)))
                {
                    state.request_confirmation();
                } else {
                    let linked = state.data.borrow().method == "sso";
                    set_status(
                        &state,
                        in_settings,
                        Some(failure_thunk(
                            &state,
                            error,
                            mode.to_string(),
                            finishing,
                            linked,
                        )),
                    );
                }
            }
        }

        if is_active_action(&state, action_id) {
            state.data.borrow_mut().action = None;
            state.busy(false);
        }
    });
}

pub(super) fn copy_recovery(state: Rc<AccessState>) {
    let value = state
        .el("recovery-code")
        .and_then(|el| el.dyn_into::<HtmlTextAreaElement>().ok())
        .map(|ta| ta.value())
        .unwrap_or_default();

    let write_result = web_sys::window().and_then(|w| {
        let nav: JsValue = w.navigator().into();
        let clipboard = dom::get(&nav, "clipboard");
        if clipboard.is_null() || clipboard.is_undefined() {
            return None;
        }
        let write_fn = dom::get(&clipboard, "writeText");
        let func = write_fn.dyn_ref::<js_sys::Function>()?;
        Some(func.call1(&clipboard, &JsValue::from_str(&value)))
    });

    let Some(res) = write_result else {
        fallback_select_copy(&state);
        return;
    };

    spawn_local(async move {
        match await_js(res).await {
            Ok(_) => state.label_copy("common.copied"),
            Err(_) => fallback_select_copy(&state),
        }
    });
}

fn fallback_select_copy(state: &AccessState) {
    if let Some(ta) = state
        .el("recovery-code")
        .and_then(|el| el.dyn_into::<HtmlTextAreaElement>().ok())
    {
        ta.select();
    }
    state.label_message(Some(static_thunk("auth.manualCopy")));
}
