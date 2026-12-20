use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;

use crate::dom::{call, document, get, listen, on_locale, set, t, tr};
use crate::runtime::{self, id, obj};

use super::{
    active_connect_method, call_method_async, clipboard_write_text, focus_no_scroll, is_hidden,
    is_owner, is_truthy, js_error, people_person, people_selected_view, run_task, session_version,
    set_hidden, set_static_ui_label, settings_route,
};

struct RemoteMcpState {
    card: web_sys::Element,
    picker: web_sys::HtmlSelectElement,
    field: web_sys::HtmlTextAreaElement,
    url_field: web_sys::HtmlInputElement,
    issue: web_sys::HtmlButtonElement,
    revoke: web_sys::HtmlButtonElement,
    issued: web_sys::Element,
    details: web_sys::Element,
    legacy_note: web_sys::Element,
    expiry: web_sys::Element,
    status_el: web_sys::Element,
    copy_btn: web_sys::Element,
    date_fmt: JsValue,

    serial: RefCell<u64>,
    state: RefCell<Option<JsValue>>,
    busy: RefCell<bool>,
    signature: RefCell<Option<String>>,
    status_key: RefCell<Option<String>>,
    issue_key: RefCell<Option<&'static str>>,
    expiry_ms: RefCell<Option<f64>>,
}

thread_local! {
    static INSTALLED: RefCell<Option<Rc<RemoteMcpState>>> = const { RefCell::new(None) };
}

fn is_valid_remote_mcp_token(token: &str) -> bool {
    let Some(hex) = token.strip_prefix("rm1_") else {
        return false;
    };
    hex.len() == 140
        && hex
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn is_legacy_profile(key: &JsValue) -> bool {
    if !is_truthy(key) {
        return false;
    }
    matches!(
        get(key, "profile").as_string().as_deref(),
        Some("room" | "inbox")
    )
}

fn location_origin() -> String {
    web_sys::window()
        .and_then(|w| w.location().origin().ok())
        .unwrap_or_default()
}

fn document_hidden() -> bool {
    document().hidden()
}

impl RemoteMcpState {
    fn active_page(&self) -> bool {
        is_owner()
            && settings_route().as_deref() == Some("agents")
            && people_selected_view().as_deref() == Some("connect")
            && active_connect_method().as_deref() == Some("remote")
            && !is_hidden(&self.card)
    }

    fn format_expiry(&self, ms: f64) -> String {
        let formatted = call(&self.date_fmt, "format", &[JsValue::from_f64(ms)]);
        tr("remoteMcp.expires", &[("date", formatted)])
    }

    fn set_status(&self, key: Option<&str>) {
        *self.status_key.borrow_mut() = key.map(str::to_string);
        set_static_ui_label(&self.status_el);
        let text = key.map(t).unwrap_or_default();
        self.status_el.set_text_content(Some(&text));
    }

    fn clear(&self) {
        self.field.set_value("");
        set_hidden(&self.issued, true);
    }

    fn controls(&self) {
        let person = people_person();
        let me = runtime::read("me");
        let policy = runtime::invoke("connectionPolicy", &[person, me]);
        let setup = get(&policy, "setup");
        let can_setup = call(&setup, "has", &[JsValue::from_str("remote")])
            .as_bool()
            .unwrap_or(false);
        self.issue.set_hidden(!can_setup);
        let busy = *self.busy.borrow();
        let has_state = self.state.borrow().is_some();
        let issued_hidden = is_hidden(&self.issued);
        self.issue
            .set_disabled(self.issue.hidden() || busy || !has_state || !issued_hidden);
        let has_key = self
            .state
            .borrow()
            .as_ref()
            .map(|s| is_truthy(&get(s, "key")))
            .unwrap_or(false);
        self.revoke.set_hidden(!has_key);
        self.revoke.set_disabled(busy || !issued_hidden);
    }

    fn draw(&self, key: &JsValue) {
        set_hidden(&self.legacy_note, !is_legacy_profile(key));
        let label_key = if is_truthy(key) {
            "roomKey.replace"
        } else {
            "roomKey.issue"
        };
        *self.issue_key.borrow_mut() = Some(label_key);
        set_static_ui_label(self.issue.as_ref());
        self.issue.set_text_content(Some(&t(label_key)));

        let status_key = if is_truthy(key) {
            if is_truthy(&get(key, "active")) {
                "roomKey.active"
            } else {
                "remoteMcp.inactive"
            }
        } else {
            "roomKey.none"
        };
        self.set_status(Some(status_key));

        let expires_at = get(key, "expires_at");
        let has_expiry = js_sys::Number::is_safe_integer(&expires_at);
        set_hidden(&self.expiry, !has_expiry);
        set_static_ui_label(&self.expiry);
        if has_expiry {
            let ms = expires_at.as_f64().unwrap_or(0.0) * 1000.0;
            *self.expiry_ms.borrow_mut() = Some(ms);
            self.expiry.set_text_content(Some(&self.format_expiry(ms)));
        } else {
            *self.expiry_ms.borrow_mut() = None;
            self.expiry.set_text_content(Some(""));
        }

        self.controls();
        set_hidden(&self.details, false);
    }

    fn next_serial(&self) -> u64 {
        let mut s = self.serial.borrow_mut();
        *s += 1;
        *s
    }

    fn reset(&self) {
        self.next_serial();
        self.clear();
        self.picker.set_selected_index(0);
        set_hidden(&self.details, true);
        set_hidden(&self.expiry, true);
        set_hidden(&self.legacy_note, true);
        *self.expiry_ms.borrow_mut() = None;
        *self.state.borrow_mut() = None;
        self.set_status(None);
    }

    fn sync(self: &Rc<Self>, list: &JsValue) {
        let me = runtime::read("me");
        let supported = get(&me, "remote_mcp_supported").as_bool() == Some(true);
        set_hidden(&self.card, !supported);
        if !supported {
            self.reset();
            return;
        }
        self.url_field
            .set_value(&format!("{}/mcp", location_origin()));
        let previous = self.picker.value();
        let arr = list.dyn_ref::<js_sys::Array>();
        let active = js_sys::Array::new();
        let mut active_pairs: Vec<(String, String)> = Vec::new();
        if let Some(arr) = arr {
            for idx in 0..arr.length() {
                let agent = arr.get(idx);
                if !is_truthy(&get(&agent, "disabled")) {
                    let aid = get(&agent, "id").as_string().unwrap_or_default();
                    let name = get(&agent, "display_name").as_string().unwrap_or_default();
                    let pair =
                        js_sys::Array::of2(&JsValue::from_str(&aid), &JsValue::from_str(&name));
                    active.push(&pair);
                    active_pairs.push((aid, name));
                }
            }
        }
        let next = js_sys::JSON::stringify(&active)
            .ok()
            .and_then(|s| s.as_string())
            .unwrap_or_default();
        if self.signature.borrow().as_deref() == Some(next.as_str()) {
            return;
        }
        *self.signature.borrow_mut() = Some(next);

        let doc = document();
        let options = js_sys::Array::new();
        if let Ok(placeholder_el) = doc.create_element("option") {
            if let Ok(opt) = placeholder_el.dyn_into::<web_sys::HtmlOptionElement>() {
                opt.set_value("");
                set_static_ui_label(opt.as_ref());
                opt.set_text(&t("roomKey.chooseAgent"));
                let opt_clone = opt.clone();
                on_locale(opt.as_ref(), move || {
                    opt_clone.set_text(&t("roomKey.chooseAgent"));
                });
                options.push(&opt);
            }
        }
        for (aid, name) in &active_pairs {
            if let Ok(opt) = web_sys::HtmlOptionElement::new_with_text_and_value(
                &format!("{name} (@{aid})"),
                aid,
            ) {
                options.push(&opt);
            }
        }
        if let Some(replace_fn) =
            get(self.picker.as_ref(), "replaceChildren").dyn_ref::<js_sys::Function>()
        {
            let _ = js_sys::Reflect::apply(replace_fn, self.picker.as_ref(), &options);
        }

        if active_pairs.iter().any(|(aid, _)| aid == &previous) {
            self.picker.set_value(&previous);
        } else if !previous.is_empty() {
            let me_rc = self.clone();
            spawn_local(run_task(async move { me_rc.load().await }, None));
        }
    }

    async fn load(&self) -> Result<(), JsValue> {
        let seq = self.next_serial();
        let agent_id = self.picker.value();
        *self.state.borrow_mut() = None;
        set_hidden(&self.details, true);
        set_hidden(&self.expiry, true);
        set_hidden(&self.legacy_note, true);
        *self.expiry_ms.borrow_mut() = None;
        self.clear();
        self.set_status(None);
        if agent_id.is_empty() || !self.active_page() {
            return Ok(());
        }
        let next = runtime::request(
            "api",
            &[
                JsValue::from_str("admin_remote_mcp_key"),
                obj(&[("id", JsValue::from_str(&agent_id))]),
            ],
        )
        .await?;
        if *self.serial.borrow() != seq || !self.active_page() {
            return Ok(());
        }
        if get(&next, "id").as_string().as_deref() != Some(agent_id.as_str()) {
            return Err(js_error("remote MCP"));
        }
        let key = get(&next, "key");
        *self.state.borrow_mut() = Some(next);
        self.draw(&key);
        Ok(())
    }

    async fn change(&self, create: bool) -> Result<(), JsValue> {
        let before = self.state.borrow().clone();
        let Some(before_val) = before else {
            return Ok(());
        };
        if *self.busy.borrow()
            || !self.active_page()
            || !is_hidden(&self.issued)
            || (create && self.issue.disabled())
        {
            return Ok(());
        }

        let before_key = get(&before_val, "key");
        if is_truthy(&before_key) {
            let legacy_key = is_legacy_profile(&before_key);
            let prompt_key = if !create {
                "roomKey.revokePrompt"
            } else if legacy_key {
                "remoteMcp.replaceLegacyPrompt"
            } else {
                "roomKey.replacePrompt"
            };
            let trigger: JsValue = if create {
                self.issue.clone().into()
            } else {
                self.revoke.clone().into()
            };
            let confirm = runtime::read("peopleConfirm");
            let confirmed = call_method_async(
                &confirm,
                "ask",
                &[
                    trigger,
                    JsValue::from_str(&t(if create {
                        "roomKey.replace"
                    } else {
                        "roomKey.revoke"
                    })),
                    JsValue::from_str(&t("remoteMcp.title")),
                    JsValue::from_str(&t(prompt_key)),
                    JsValue::from_bool(!create),
                ],
            )
            .await?
            .is_truthy();
            if !confirmed {
                return Ok(());
            }
        }

        let still_same = self
            .state
            .borrow()
            .as_ref()
            .map(|curr| js_sys::Object::is(curr, &before_val))
            .unwrap_or(false);
        if !still_same
            || !self.active_page()
            || *self.busy.borrow()
            || !is_hidden(&self.issued)
            || (create && self.issue.disabled())
        {
            return Ok(());
        }

        let seq = self.next_serial();
        let session = session_version();
        let state_id = get(&before_val, "id");
        let expected_key_id = if before_key.is_null() || before_key.is_undefined() {
            JsValue::NULL
        } else {
            let kid = get(&before_key, "key_id");
            if kid.is_null() || kid.is_undefined() {
                JsValue::NULL
            } else {
                kid
            }
        };
        let body = obj(&[
            ("id", state_id.clone()),
            ("expected_key_id", expected_key_id),
        ]);
        if create {
            set(&body, "profile", &JsValue::from_str("chat"));
        }

        *self.busy.borrow_mut() = true;
        self.controls();

        let action = if create {
            "admin_issue_remote_mcp_key"
        } else {
            "admin_revoke_remote_mcp_key"
        };
        let api_res = runtime::request("api", &[JsValue::from_str(action), body]).await;

        match api_res {
            Ok(result) => {
                if session_version() == session && is_owner() {
                    if *self.serial.borrow() != seq || !self.active_page() || document_hidden() {
                        if create && is_truthy(&get(&result, "token")) {
                            let _ = runtime::try_invoke(
                                "notice",
                                &[JsValue::from_str(&t("participants.tokenDiscarded"))],
                            );
                        }
                    } else {
                        let id_matches = js_sys::Object::is(&get(&result, "id"), &state_id);
                        let res_key = get(&result, "key");
                        let res_token = get(&result, "token");
                        let invalid = !id_matches
                            || (!create && !res_key.is_null())
                            || (create
                                && (res_token
                                    .as_string()
                                    .map(|tok| !is_valid_remote_mcp_token(&tok))
                                    .unwrap_or(true)
                                    || get(&res_key, "profile").as_string().as_deref()
                                        != Some("chat")));
                        if invalid {
                            if session_version() == session && *self.serial.borrow() == seq {
                                *self.state.borrow_mut() = None;
                                self.controls();
                                self.set_status(Some("roomKey.unconfirmed"));
                            }
                        } else {
                            set(&before_val, "key", &res_key);
                            self.draw(&res_key);
                            if create {
                                let token_str = res_token.as_string().unwrap_or_default();
                                self.field.set_value(&token_str);
                                set_hidden(&self.issued, false);
                                focus_no_scroll(&self.copy_btn);
                            }
                        }
                    }
                }
            }
            Err(error) => {
                if session_version() == session && *self.serial.borrow() == seq {
                    *self.state.borrow_mut() = None;
                    self.controls();
                    let status_key =
                        if get(&error, "code").as_string().as_deref() == Some("CONFLICT") {
                            "roomKey.changed"
                        } else {
                            "roomKey.unconfirmed"
                        };
                    self.set_status(Some(status_key));
                }
            }
        }

        *self.busy.borrow_mut() = false;
        self.controls();
        Ok(())
    }

    fn open_for(self: &Rc<Self>, agent_id: &str) {
        self.picker.set_value(agent_id);
        let me_rc = self.clone();
        spawn_local(run_task(async move { me_rc.load().await }, None));
    }
}

pub(crate) fn reset_installed() {
    let state = INSTALLED.with(|cell| cell.borrow().clone());
    if let Some(s) = state {
        s.reset();
    }
}

pub(crate) fn sync_installed(list: &JsValue) {
    let state = INSTALLED.with(|cell| cell.borrow().clone());
    if let Some(s) = state {
        s.sync(list);
    }
}

pub(crate) fn install() -> JsValue {
    let card = id("remote-mcp-keys");
    let picker = id("remote-mcp-agent")
        .dyn_into::<web_sys::HtmlSelectElement>()
        .expect("remote-mcp-agent should be a select element");
    let field = id("remote-mcp-token")
        .dyn_into::<web_sys::HtmlTextAreaElement>()
        .expect("remote-mcp-token should be a textarea element");
    let url_field = id("remote-mcp-url")
        .dyn_into::<web_sys::HtmlInputElement>()
        .expect("remote-mcp-url should be an input element");
    let issue = id("remote-mcp-issue")
        .dyn_into::<web_sys::HtmlButtonElement>()
        .expect("remote-mcp-issue should be a button element");
    let revoke = id("remote-mcp-revoke")
        .dyn_into::<web_sys::HtmlButtonElement>()
        .expect("remote-mcp-revoke should be a button element");
    let issued = id("remote-mcp-issued");
    let details = id("remote-mcp-details");
    let legacy_note = id("remote-mcp-legacy-note");
    let expiry = id("remote-mcp-expiry");
    let status_el = id("remote-mcp-status");
    let copy_btn = id("remote-mcp-copy");
    let date_fmt = runtime::invoke(
        "localDate",
        &[obj(&[
            ("dateStyle", JsValue::from_str("medium")),
            ("timeStyle", JsValue::from_str("short")),
        ])],
    );

    let state = Rc::new(RemoteMcpState {
        card,
        picker,
        field,
        url_field,
        issue,
        revoke,
        issued,
        details,
        legacy_note,
        expiry,
        status_el,
        copy_btn,
        date_fmt,
        serial: RefCell::new(0),
        state: RefCell::new(None),
        busy: RefCell::new(false),
        signature: RefCell::new(None),
        status_key: RefCell::new(None),
        issue_key: RefCell::new(None),
        expiry_ms: RefCell::new(None),
    });

    // Single locale listener per static element (no repeated closure leaks).
    {
        let s = state.clone();
        let el = state.status_el.clone();
        on_locale(&el, move || {
            let text = s.status_key.borrow().as_deref().map(t).unwrap_or_default();
            s.status_el.set_text_content(Some(&text));
        });
    }
    {
        let s = state.clone();
        let el: web_sys::Element = state.issue.clone().into();
        on_locale(&el, move || {
            if let Some(key) = *s.issue_key.borrow() {
                s.issue.set_text_content(Some(&t(key)));
            }
        });
    }
    {
        let s = state.clone();
        let el = state.expiry.clone();
        on_locale(&el, move || {
            let text = if !is_hidden(&s.expiry) {
                s.expiry_ms
                    .borrow()
                    .map(|ms| s.format_expiry(ms))
                    .unwrap_or_default()
            } else {
                String::new()
            };
            s.expiry.set_text_content(Some(&text));
        });
    }

    // Event wiring
    {
        let s = state.clone();
        listen(state.picker.as_ref(), "change", move |_| {
            let s = s.clone();
            spawn_local(run_task(async move { s.load().await }, None));
        });
    }
    {
        let s = state.clone();
        listen(state.issue.as_ref(), "click", move |_| {
            let s = s.clone();
            spawn_local(run_task(async move { s.change(true).await }, None));
        });
    }
    {
        let s = state.clone();
        listen(state.revoke.as_ref(), "click", move |_| {
            let s = s.clone();
            spawn_local(run_task(async move { s.change(false).await }, None));
        });
    }

    let copy_remote_instr = id("remote-mcp-copy-instructions");
    {
        let trigger = copy_remote_instr.clone();
        listen(copy_remote_instr.as_ref(), "click", move |_| {
            let text = runtime::invoke("remoteMcpInstructions", &[]);
            let _ = runtime::try_invoke("copyAiInstructions", &[text, trigger.clone().into()]);
        });
    }

    let copy_local_instr = id("local-copy-instructions");
    {
        let trigger = copy_local_instr.clone();
        listen(copy_local_instr.as_ref(), "click", move |_| {
            let text = runtime::invoke("localCliInstructions", &[]);
            let _ = runtime::try_invoke("copyAiInstructions", &[text, trigger.clone().into()]);
        });
    }

    let dismiss_btn = id("remote-mcp-dismiss");
    {
        let s = state.clone();
        listen(dismiss_btn.as_ref(), "click", move |_| {
            s.clear();
            s.controls();
            focus_no_scroll(s.issue.as_ref());
        });
    }

    {
        let s = state.clone();
        let copy_el = state.copy_btn.clone();
        listen(state.copy_btn.as_ref(), "click", move |_| {
            let s = s.clone();
            let btn = copy_el.clone();
            spawn_local(run_task(
                async move {
                    let value = s.field.value();
                    if value.is_empty() {
                        return Ok(());
                    }
                    match clipboard_write_text(&value).await {
                        Ok(()) => {
                            let _ = runtime::try_invoke(
                                "notice",
                                &[JsValue::from_str(&t("common.copied"))],
                            );
                        }
                        Err(_) => {
                            let _ = s.field.focus();
                            s.field.select();
                        }
                    }
                    Ok(())
                },
                Some(btn),
            ));
        });
    }

    {
        let s = state.clone();
        let doc = document();
        listen(doc.as_ref(), "visibilitychange", move |_| {
            if document_hidden() {
                s.next_serial();
                s.clear();
                s.controls();
            } else if !s.picker.value().is_empty() && s.active_page() {
                let s = s.clone();
                spawn_local(run_task(async move { s.load().await }, None));
            }
        });
    }

    INSTALLED.with(|cell| {
        *cell.borrow_mut() = Some(state.clone());
    });

    let reset_cb = {
        let s = state.clone();
        Closure::wrap(Box::new(move || s.reset()) as Box<dyn FnMut()>)
    };
    let sync_cb = {
        let s = state.clone();
        Closure::wrap(Box::new(move |list: JsValue| s.sync(&list)) as Box<dyn FnMut(JsValue)>)
    };
    let open_for_cb = {
        let s = state.clone();
        Closure::wrap(Box::new(move |agent_id: JsValue| {
            s.open_for(&agent_id.as_string().unwrap_or_default());
        }) as Box<dyn FnMut(JsValue)>)
    };

    obj(&[
        ("reset", reset_cb.into_js_value()),
        ("sync", sync_cb.into_js_value()),
        ("openFor", open_for_cb.into_js_value()),
    ])
}
