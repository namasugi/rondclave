use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{
    AbortController, BroadcastChannel, Element, HtmlButtonElement, HtmlElement, HtmlInputElement,
    HtmlTextAreaElement,
};

use crate::dom;

mod flows;
mod webauthn;

thread_local! {
    static STATIC_THUNKS: RefCell<HashMap<&'static str, JsValue>> = RefCell::new(HashMap::new());
}

fn static_thunk(key: &'static str) -> JsValue {
    STATIC_THUNKS.with(|cache| {
        let mut map = cache.borrow_mut();
        if let Some(existing) = map.get(key) {
            return existing.clone();
        }
        let val = if key.is_empty() {
            Closure::<dyn FnMut() -> String>::new(String::new).into_js_value()
        } else {
            Closure::<dyn FnMut() -> String>::new(move || dom::t(key)).into_js_value()
        };
        map.insert(key, val.clone());
        val
    })
}

fn set_hidden(el: &Element, hidden: bool) {
    if let Some(html) = el.dyn_ref::<HtmlElement>() {
        html.set_hidden(hidden);
    } else if hidden {
        let _ = el.set_attribute("hidden", "");
    } else {
        let _ = el.remove_attribute("hidden");
    }
}

fn is_hidden(el: &Element) -> bool {
    el.dyn_ref::<HtmlElement>()
        .map(|h| h.hidden())
        .unwrap_or_else(|| el.has_attribute("hidden"))
}

fn set_method(obj: &js_sys::Object, name: &str, value: JsValue) {
    let _ = js_sys::Reflect::set(obj, &JsValue::from_str(name), &value);
}

fn fn_prop(obj: &JsValue, name: &str) -> js_sys::Function {
    let v = dom::get(obj, name);
    v.dyn_into::<js_sys::Function>().unwrap_or_else(|_| {
        Closure::<dyn FnMut()>::new(|| {})
            .into_js_value()
            .unchecked_into()
    })
}

fn opt_fn_prop(obj: &JsValue, name: &str) -> Option<js_sys::Function> {
    dom::get(obj, name).dyn_into::<js_sys::Function>().ok()
}

struct ActiveAction {
    pub(self) id: u64,
    controller: AbortController,
}

#[derive(Clone)]
struct PreparedAddition {
    pub(self) ticket: String,
    pub(self) public_key: JsValue,
    pub(self) until: f64,
    pub(self) verified: bool,
}

struct AccessData {
    pub(self) entry: Option<String>,
    pub(self) token: String,
    pub(self) method: String,
    pub(self) sso_failed: bool,
    pub(self) code_only: bool,
    pub(self) confirm_addition: bool,
    pub(self) add_prepared: Option<PreparedAddition>,
    pub(self) action: Option<ActiveAction>,
    next_action_id: u64,
}

struct AccessState {
    pub(self) data: RefCell<AccessData>,
    get_el: js_sys::Function,
    add_btn: Option<Element>,
    pub(self) request: js_sys::Function,
    pub(self) start: js_sys::Function,
    pub(self) load_keys: js_sys::Function,
    pub(self) icon: js_sys::Function,
    pub(self) explain: js_sys::Function,
    pub(self) locale: js_sys::Function,
    labels: JsValue,
    channel: Option<BroadcastChannel>,
}

impl AccessState {
    pub(self) fn el(&self, id: &str) -> Option<Element> {
        self.get_el
            .call1(&JsValue::UNDEFINED, &JsValue::from_str(id))
            .ok()
            .and_then(|v| v.dyn_into::<Element>().ok())
    }

    fn call_label(&self, name: &str, arg: Option<&JsValue>) {
        let Some(f) = opt_fn_prop(&self.labels, name) else {
            return;
        };
        let _ = match arg {
            Some(v) => f.call1(&self.labels, v),
            None => f.call0(&self.labels),
        };
    }

    pub(self) fn label_back(&self, key: &str) {
        self.call_label("back", Some(&JsValue::from_str(key)));
    }

    pub(self) fn label_copy(&self, key: &str) {
        self.call_label("copy", Some(&JsValue::from_str(key)));
    }

    pub(self) fn label_passkey(&self, key: &str) {
        self.call_label("passkey", Some(&JsValue::from_str(key)));
    }

    pub(self) fn label_passkey_status(&self, thunk: Option<JsValue>) {
        self.call_label("passkeyStatus", thunk.as_ref());
    }

    pub(self) fn label_message(&self, thunk: Option<JsValue>) {
        self.call_label("message", thunk.as_ref());
    }

    pub(self) fn label_method_status(&self, key: Option<&str>) {
        let val = key.map(JsValue::from_str);
        self.call_label("methodStatus", val.as_ref());
    }

    pub(self) fn label_join_hint(&self, key: Option<&str>) {
        let val = key.map(JsValue::from_str);
        self.call_label("joinHint", val.as_ref());
    }

    pub(self) fn label_pending_hint(&self, key: Option<&str>) {
        let val = key.map(JsValue::from_str);
        self.call_label("pendingHint", val.as_ref());
    }

    pub(self) fn start_action(&self, controller: AbortController) -> u64 {
        let mut d = self.data.borrow_mut();
        d.next_action_id = d.next_action_id.wrapping_add(1);
        let id = d.next_action_id;
        d.action = Some(ActiveAction { id, controller });
        id
    }

    pub(self) fn reset_addition(&self) {
        {
            let mut d = self.data.borrow_mut();
            d.add_prepared = None;
            d.confirm_addition = false;
        }
        self.label_passkey("security.addPasskey");
    }

    pub(self) fn request_confirmation(&self) {
        {
            let mut d = self.data.borrow_mut();
            d.add_prepared = None;
            d.confirm_addition = true;
        }
        self.label_passkey("security.confirmIdentity");
        self.label_passkey_status(Some(static_thunk("security.confirmBeforeAdd")));
    }

    pub(self) fn prepare_addition(&self, result: &JsValue, verified: bool) -> Result<(), JsValue> {
        let options = dom::get(result, "options");
        let ticket = dom::get(result, "ticket").as_string().unwrap_or_default();
        if !options.is_truthy() || ticket.is_empty() {
            return Err(webauthn::js_error("begin"));
        }
        let public_key = webauthn::options_from_json(&options, false)?;
        let until = web_sys::window()
            .and_then(|w| w.performance())
            .map(|p| p.now())
            .unwrap_or(0.0)
            + 120_000.0;
        self.data.borrow_mut().add_prepared = Some(PreparedAddition {
            ticket,
            public_key,
            until,
            verified,
        });
        self.label_passkey("security.continueEnrollment");
        self.label_passkey_status(Some(static_thunk(if verified {
            "security.readyVerified"
        } else {
            "security.ready"
        })));
        Ok(())
    }

    pub(self) fn changed(&self) {
        if let Some(ref ch) = self.channel {
            let _ = ch.post_message(&JsValue::from_str("changed"));
        }
    }

    pub(self) fn can_reselect(&self) -> bool {
        let d = self.data.borrow();
        d.method == "code" && !d.code_only
    }

    pub(self) fn show(&self, screen: &str, message: Option<JsValue>) {
        let active_id = format!("entry-{screen}");
        if let Some(login) = self.el("login") {
            if let Ok(panes) = login.query_selector_all("[id^=\"entry-\"]") {
                for i in 0..panes.length() {
                    if let Some(pane) = panes.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                        set_hidden(&pane, pane.id() != active_id);
                    }
                }
            }
        }
        if let Some(back) = self.el("back-login") {
            set_hidden(&back, screen == "login" || screen == "saved");
        }
        let back_key = if screen == "providers" {
            "auth.backToMethod"
        } else if screen == "invite" && self.can_reselect() {
            "auth.chooseMethodAgain"
        } else {
            "auth.backToSignIn"
        };
        self.label_back(back_key);
        self.label_message(message);
        if let Some(gate) = self.el("gate") {
            gate.set_scroll_top(0);
        }
    }

    pub(self) fn busy(&self, state: bool) {
        let busy_str = if state { "true" } else { "false" };
        if let Some(login) = self.el("login") {
            if let Ok(controls) = login.query_selector_all("button, input") {
                for i in 0..controls.length() {
                    if let Some(el) = controls.item(i) {
                        if let Some(btn) = el.dyn_ref::<HtmlButtonElement>() {
                            btn.set_disabled(state);
                        } else if let Some(input) = el.dyn_ref::<HtmlInputElement>() {
                            input.set_disabled(state);
                        }
                    }
                }
            }
            let _ = login.set_attribute("aria-busy", busy_str);
        }
        if let Some(ref add) = self.add_btn {
            if let Some(btn) = add.dyn_ref::<HtmlButtonElement>() {
                btn.set_disabled(state);
            } else {
                dom::set(add.as_ref(), "disabled", &JsValue::from_bool(state));
            }
            let _ = add.set_attribute("aria-busy", busy_str);
        }
    }

    pub(self) fn clear(&self, message: Option<JsValue>) {
        let prev_action = self.data.borrow_mut().action.take();
        if let Some(active) = prev_action {
            active.controller.abort();
        }
        self.reset_addition();
        {
            let mut d = self.data.borrow_mut();
            d.entry = None;
            d.method.clear();
            d.token.clear();
            d.sso_failed = false;
        }
        if let Some(providers) = self.el("sso-providers") {
            providers.replace_children_with_node_0();
        }
        if let Some(choice) = self.el("sso-choice") {
            set_hidden(&choice, true);
        }
        if let Some(retry) = self.el("retry-methods") {
            set_hidden(&retry, true);
        }
        self.label_method_status(None);
        self.label_join_hint(None);
        self.label_pending_hint(None);
        if let Some(ver) = self.el("verification-number") {
            ver.set_text_content(Some(""));
        }
        self.label_passkey_status(None);
        if let Some(ta) = self
            .el("recovery-code")
            .and_then(|el| el.dyn_into::<HtmlTextAreaElement>().ok())
        {
            ta.set_value("");
        }
        for id in ["recovery-input", "join-name", "setup-name"] {
            if let Some(input) = self
                .el(id)
                .and_then(|el| el.dyn_into::<HtmlInputElement>().ok())
            {
                input.set_value("");
            }
        }
        self.label_copy("auth.copyRecoveryCode");
        if let Some(keys) = self.el("key-list") {
            keys.replace_children_with_node_0();
        }
        self.busy(false);
        self.show("login", message);
    }

    pub(self) fn join(&self, selected: &str) {
        self.data.borrow_mut().method = selected.to_string();
        self.label_join_hint(Some(if selected == "sso" {
            "auth.joinPasskeyHint"
        } else {
            "auth.joinCodeHint"
        }));
        self.show("invite", None);
    }

    fn init(self: &Rc<Self>) -> JsValue {
        let (entry, token, method, sso_failed) = {
            let d = self.data.borrow();
            (
                d.entry.clone(),
                d.token.clone(),
                d.method.clone(),
                d.sso_failed,
            )
        };
        let Some(entry) = entry else {
            return self
                .start
                .call0(&JsValue::UNDEFINED)
                .unwrap_or(JsValue::UNDEFINED);
        };
        if sso_failed {
            self.clear(Some(static_thunk("auth.verificationIncomplete")));
            return JsValue::UNDEFINED;
        }
        if token.is_empty() {
            self.clear(Some(static_thunk("auth.incompleteLink")));
            return JsValue::UNDEFINED;
        }
        if entry == "invite" {
            if method == "sso" {
                self.join(&method);
                return JsValue::UNDEFINED;
            }
            return flows::methods(Rc::clone(self)).into();
        }
        self.show(&entry, None);
        JsValue::UNDEFINED
    }
}

fn focus_by_id(state: &AccessState, id: &str) {
    if let Some(html) = state
        .el(id)
        .and_then(|el| el.dyn_into::<HtmlElement>().ok())
    {
        let _ = html.focus();
    }
}

fn bind_click(
    state: &Rc<AccessState>,
    el: Option<Element>,
    mut handler: impl FnMut(Rc<AccessState>) + 'static,
) {
    let Some(el) = el else {
        return;
    };
    let weak = Rc::downgrade(state);
    dom::listen(el.as_ref(), "click", move |_| {
        if let Some(st) = weak.upgrade() {
            handler(st);
        }
    });
}

fn bind_submit(state: &Rc<AccessState>, id: &str, mode: &'static str) {
    let Some(el) = state.el(id) else {
        return;
    };
    let weak = Rc::downgrade(state);
    dom::listen(el.as_ref(), "submit", move |event| {
        event.prevent_default();
        if let Some(st) = weak.upgrade() {
            flows::authenticate(st, mode);
        }
    });
}

fn create_channel(invalidate: js_sys::Function) -> Option<BroadcastChannel> {
    if !dom::get(&js_sys::global(), "BroadcastChannel").is_function() {
        return None;
    }
    let channel = BroadcastChannel::new("rondclave-session").ok()?;
    dom::listen(channel.as_ref(), "message", move |event| {
        let _ = invalidate.call1(&JsValue::UNDEFINED, event.as_ref());
    });
    Some(channel)
}

#[wasm_bindgen(js_name = "bindPasskeyUi")]
pub fn bind_passkey_ui(
    options: JsValue,
    entry: JsValue,
    token: JsValue,
    method: JsValue,
    sso_failed: JsValue,
) -> JsValue {
    let entry = entry.as_string().filter(|s| s == "setup" || s == "invite");
    let token = token.as_string().unwrap_or_default();
    let method = method.as_string().unwrap_or_default();
    let sso_failed = sso_failed.is_truthy();

    let get_el = fn_prop(&options, "$");
    let add_btn = get_el
        .call1(&JsValue::UNDEFINED, &JsValue::from_str("passkey-add"))
        .ok()
        .and_then(|v| v.dyn_into::<Element>().ok());
    let invalidate = fn_prop(&options, "invalidate");
    let channel = create_channel(invalidate);

    let state = Rc::new(AccessState {
        data: RefCell::new(AccessData {
            entry,
            token,
            method,
            sso_failed,
            code_only: false,
            confirm_addition: false,
            add_prepared: None,
            action: None,
            next_action_id: 0,
        }),
        get_el,
        add_btn: add_btn.clone(),
        request: fn_prop(&options, "request"),
        start: fn_prop(&options, "start"),
        load_keys: fn_prop(&options, "loadKeys"),
        icon: fn_prop(&options, "icon"),
        explain: fn_prop(&options, "explain"),
        locale: fn_prop(&options, "locale"),
        labels: dom::get(&options, "labels"),
        channel,
    });

    bind_click(&state, state.el("passkey-login"), |st| {
        flows::authenticate(st, "login");
    });
    bind_click(&state, state.el("pending-login"), |st| {
        flows::authenticate(st, "login");
    });
    bind_click(&state, add_btn, |st| {
        let mode = {
            let d = st.data.borrow();
            if d.add_prepared.is_some() || !d.confirm_addition {
                "add"
            } else {
                "confirm_add"
            }
        };
        flows::authenticate(st, mode);
    });

    bind_submit(&state, "entry-setup", "setup");
    bind_submit(&state, "entry-invite", "invite");
    bind_submit(&state, "entry-recover", "recover");

    bind_click(&state, state.el("use-recovery"), |st| {
        st.show("recover", None);
        focus_by_id(&st, "recovery-input");
    });
    bind_click(&state, state.el("choose-code"), |st| {
        st.join("code");
        focus_by_id(&st, "join-name");
    });
    bind_click(&state, state.el("choose-connected"), |st| {
        st.show("providers", None);
        if let Some(h1) = st
            .el("entry-providers")
            .and_then(|el| el.query_selector("h1").ok().flatten())
            .and_then(|el| el.dyn_into::<HtmlElement>().ok())
        {
            let _ = h1.focus();
        }
    });
    bind_click(&state, state.el("retry-methods"), |st| {
        let _ = flows::methods(st);
    });
    bind_click(&state, state.el("back-login"), |st| {
        let providers_visible = st
            .el("entry-providers")
            .map(|el| !is_hidden(&el))
            .unwrap_or(false);
        if providers_visible {
            st.show("method", None);
            focus_by_id(&st, "choose-connected");
            return;
        }
        let invite_visible = st
            .el("entry-invite")
            .map(|el| !is_hidden(&el))
            .unwrap_or(false);
        if invite_visible && st.can_reselect() {
            st.data.borrow_mut().method.clear();
            if let Some(input) = st
                .el("join-name")
                .and_then(|el| el.dyn_into::<HtmlInputElement>().ok())
            {
                input.set_value("");
            }
            st.show("method", None);
            focus_by_id(&st, "choose-code");
            return;
        }
        st.clear(None);
        focus_by_id(&st, "passkey-login");
    });
    bind_click(&state, state.el("copy-recovery"), |st| {
        flows::copy_recovery(st);
    });
    bind_click(&state, state.el("recovery-saved"), |st| {
        st.clear(None);
        let _ = st.start.call0(&JsValue::UNDEFINED);
    });

    let handle = js_sys::Object::new();
    {
        let st = Rc::clone(&state);
        let f = Closure::<dyn FnMut() -> JsValue>::new(move || st.init());
        set_method(&handle, "init", f.into_js_value());
    }
    {
        let st = Rc::clone(&state);
        let f = Closure::<dyn FnMut(JsValue)>::new(move |message: JsValue| {
            let msg = if message.is_undefined() {
                None
            } else {
                Some(message)
            };
            st.clear(msg);
        });
        set_method(&handle, "clear", f.into_js_value());
    }
    {
        let st = Rc::clone(&state);
        let f = Closure::<dyn FnMut()>::new(move || st.changed());
        set_method(&handle, "changed", f.into_js_value());
    }

    handle.into()
}
