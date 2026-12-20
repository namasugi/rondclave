use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Document, Element, HtmlTemplateElement, Node, Text};

use crate::dom;

const AUTH_TEMPLATE: &str = include_str!("auth/template.html");

struct StaticText {
    node: Node,
    key: &'static str,
}

struct AuthState {
    root: Element,
    disposed: bool,
    back_key: String,
    copy_key: String,
    message_reader: Option<js_sys::Function>,
    method_status_key: Option<String>,
    join_hint_key: Option<String>,
    pending_hint_key: Option<String>,
    static_texts: Vec<StaticText>,
    verification_number: Element,
    recovery_code: Element,
    back_node: Element,
    copy_node: Element,
    message_node: Element,
    method_status_node: Element,
    join_hint_node: Element,
    pending_hint_node: Element,
}

impl AuthState {
    fn refresh_all_without_message(&self) {
        if self.disposed {
            return;
        }
        for item in &self.static_texts {
            item.node.set_text_content(Some(&dom::t(item.key)));
        }
        let _ = self
            .verification_number
            .set_attribute("aria-label", &dom::t("auth.verificationCode"));
        let _ = self
            .recovery_code
            .set_attribute("aria-label", &dom::t("auth.newRecoveryCode"));
        self.refresh_back();
        self.refresh_copy();
        self.refresh_method_status();
        self.refresh_join_hint();
        self.refresh_pending_hint();
    }

    fn message_target(&self) -> (Element, Option<js_sys::Function>) {
        (self.message_node.clone(), self.message_reader.clone())
    }

    fn refresh_back(&self) {
        self.back_node
            .set_text_content(Some(&dom::t(&self.back_key)));
    }

    fn refresh_copy(&self) {
        self.copy_node
            .set_text_content(Some(&dom::t(&self.copy_key)));
    }

    fn refresh_method_status(&self) {
        let text = self
            .method_status_key
            .as_deref()
            .map(dom::t)
            .unwrap_or_default();
        self.method_status_node.set_text_content(Some(&text));
    }

    fn refresh_join_hint(&self) {
        let text = self
            .join_hint_key
            .as_deref()
            .map(dom::t)
            .unwrap_or_default();
        self.join_hint_node.set_text_content(Some(&text));
    }

    fn refresh_pending_hint(&self) {
        let text = self
            .pending_hint_key
            .as_deref()
            .map(dom::t)
            .unwrap_or_default();
        self.pending_hint_node.set_text_content(Some(&text));
    }
}

fn query(root: &Element, selector: &str) -> Element {
    root.query_selector(selector)
        .ok()
        .flatten()
        .expect("auth template element missing")
}

fn append_text(doc: &Document, parent: &Element, key: &'static str) -> StaticText {
    let text: Text = doc.create_text_node("");
    let node: Node = text.into();
    let _ = parent.append_child(&node);
    StaticText { node, key }
}

fn prepend_text(doc: &Document, parent: &Element, key: &'static str) -> StaticText {
    let text: Text = doc.create_text_node("");
    let node: Node = text.into();
    let first = parent.first_child();
    let _ = parent.insert_before(&node, first.as_ref());
    StaticText { node, key }
}

fn apply_message(node: &Element, reader: Option<js_sys::Function>) {
    let text = match reader {
        Some(f) => f
            .call0(&JsValue::UNDEFINED)
            .ok()
            .and_then(|v| v.as_string())
            .unwrap_or_default(),
        None => String::new(),
    };
    node.set_text_content(Some(&text));
}

fn opt_key(value: JsValue) -> Option<String> {
    if value.is_undefined() || value.is_null() {
        return None;
    }
    value.as_string().filter(|s| !s.is_empty())
}

fn set_method(handle: &js_sys::Object, name: &str, f: JsValue) {
    dom::set(handle.as_ref(), name, &f);
}

#[wasm_bindgen(js_name = mountAuth)]
pub fn mount_auth(host: Element) -> JsValue {
    let doc = dom::document();
    let tpl: HtmlTemplateElement = doc
        .create_element("template")
        .expect("create template")
        .unchecked_into();
    tpl.set_inner_html(AUTH_TEMPLATE);
    let fragment = tpl.content();
    let root: Element = fragment.first_element_child().expect("auth root element");

    let static_texts = vec![
        append_text(&doc, &query(&root, "#entry-login > h1"), "auth.signIn"),
        append_text(
            &doc,
            &query(&root, "#passkey-login"),
            "auth.signInWithPasskey",
        ),
        append_text(&doc, &query(&root, "#use-recovery"), "auth.useRecovery"),
        append_text(&doc, &query(&root, "#entry-setup > h1"), "auth.ownerSetup"),
        append_text(&doc, &query(&root, "#entry-setup > p"), "auth.setupHint"),
        prepend_text(
            &doc,
            &query(&root, "#entry-setup > label"),
            "common.displayName",
        ),
        append_text(&doc, &query(&root, "#passkey-setup"), "auth.createPasskey"),
        append_text(
            &doc,
            &query(&root, "#entry-method > h1"),
            "auth.verificationMethod",
        ),
        append_text(&doc, &query(&root, "#choose-code"), "auth.useCode"),
        append_text(&doc, &query(&root, "#code-hint"), "auth.codeHint"),
        append_text(
            &doc,
            &query(&root, "#choose-connected"),
            "auth.useConnectedAccount",
        ),
        append_text(&doc, &query(&root, "#connected-hint"), "auth.connectedHint"),
        append_text(&doc, &query(&root, "#retry-methods"), "auth.reloadMethods"),
        append_text(
            &doc,
            &query(&root, "#entry-providers > h1"),
            "auth.chooseProvider",
        ),
        append_text(&doc, &query(&root, "#sso-hint"), "auth.providerPrivacy"),
        append_text(
            &doc,
            &query(&root, "#entry-invite > h1"),
            "auth.acceptInvite",
        ),
        prepend_text(
            &doc,
            &query(&root, "#entry-invite > label"),
            "common.displayName",
        ),
        append_text(&doc, &query(&root, "#passkey-join"), "auth.join"),
        append_text(
            &doc,
            &query(&root, "#entry-pending > h1"),
            "auth.awaitingApproval",
        ),
        append_text(
            &doc,
            &query(&root, "#pending-login"),
            "auth.signInAfterApproval",
        ),
        append_text(
            &doc,
            &query(&root, "#entry-recover > h1"),
            "auth.recoverOwner",
        ),
        prepend_text(
            &doc,
            &query(&root, "#entry-recover > label"),
            "auth.recoveryCode",
        ),
        append_text(
            &doc,
            &query(&root, "#entry-recover > p"),
            "auth.recoveryInvalidation",
        ),
        append_text(
            &doc,
            &query(&root, "#passkey-recover"),
            "auth.recoverWithNewPasskey",
        ),
        append_text(
            &doc,
            &query(&root, "#entry-saved > h1"),
            "auth.saveRecoveryCode",
        ),
        append_text(&doc, &query(&root, "#entry-saved > p"), "auth.recoveryHint"),
        append_text(&doc, &query(&root, "#recovery-saved"), "auth.recoverySaved"),
    ];

    let state = Rc::new(RefCell::new(AuthState {
        verification_number: query(&root, "#verification-number"),
        recovery_code: query(&root, "#recovery-code"),
        back_node: query(&root, "#back-login"),
        copy_node: query(&root, "#copy-recovery"),
        message_node: query(&root, "#login-message"),
        method_status_node: query(&root, "#method-status"),
        join_hint_node: query(&root, "#join-hint"),
        pending_hint_node: query(&root, "#pending-hint"),
        root: root.clone(),
        disposed: false,
        back_key: "auth.backToSignIn".to_string(),
        copy_key: "auth.copyRecoveryCode".to_string(),
        message_reader: None,
        method_status_key: None,
        join_hint_key: None,
        pending_hint_key: None,
        static_texts,
    }));

    {
        let s = state.borrow();
        s.refresh_all_without_message();
        let (node, reader) = s.message_target();
        drop(s);
        apply_message(&node, reader);
    }
    let _ = host.append_child(&root);

    let weak_locale = Rc::downgrade(&state);
    dom::on_locale(&root, move || {
        if let Some(state) = weak_locale.upgrade() {
            let msg = {
                let s = state.borrow();
                if s.disposed {
                    return;
                }
                s.refresh_all_without_message();
                s.message_target()
            };
            apply_message(&msg.0, msg.1);
        }
    });

    // Plain JS object with own enumerable methods so object spread `{ ...authView }` preserves them.
    let handle = js_sys::Object::new();

    {
        let st = Rc::clone(&state);
        let f = Closure::<dyn FnMut(JsValue)>::new(move |key: JsValue| {
            let mut s = st.borrow_mut();
            if s.disposed {
                return;
            }
            if let Some(k) = key.as_string() {
                s.back_key = k;
                s.refresh_back();
            }
        });
        set_method(&handle, "back", f.into_js_value());
    }
    {
        let st = Rc::clone(&state);
        let f = Closure::<dyn FnMut(JsValue)>::new(move |key: JsValue| {
            let mut s = st.borrow_mut();
            if s.disposed {
                return;
            }
            if let Some(k) = key.as_string() {
                s.copy_key = k;
                s.refresh_copy();
            }
        });
        set_method(&handle, "copy", f.into_js_value());
    }
    {
        let st = Rc::clone(&state);
        let f = Closure::<dyn FnMut(JsValue)>::new(move |read: JsValue| {
            let (node, reader) = {
                let mut s = st.borrow_mut();
                if s.disposed {
                    return;
                }
                s.message_reader = if read.is_function() {
                    Some(read.unchecked_into())
                } else {
                    None
                };
                s.message_target()
            };
            apply_message(&node, reader);
        });
        set_method(&handle, "message", f.into_js_value());
    }
    {
        let st = Rc::clone(&state);
        let f = Closure::<dyn FnMut(JsValue)>::new(move |key: JsValue| {
            let mut s = st.borrow_mut();
            if s.disposed {
                return;
            }
            s.method_status_key = opt_key(key);
            s.refresh_method_status();
        });
        set_method(&handle, "methodStatus", f.into_js_value());
    }
    {
        let st = Rc::clone(&state);
        let f = Closure::<dyn FnMut(JsValue)>::new(move |key: JsValue| {
            let mut s = st.borrow_mut();
            if s.disposed {
                return;
            }
            s.join_hint_key = opt_key(key);
            s.refresh_join_hint();
        });
        set_method(&handle, "joinHint", f.into_js_value());
    }
    {
        let st = Rc::clone(&state);
        let f = Closure::<dyn FnMut(JsValue)>::new(move |key: JsValue| {
            let mut s = st.borrow_mut();
            if s.disposed {
                return;
            }
            s.pending_hint_key = opt_key(key);
            s.refresh_pending_hint();
        });
        set_method(&handle, "pendingHint", f.into_js_value());
    }
    {
        let st = Rc::clone(&state);
        let f = Closure::<dyn FnMut()>::new(move || {
            let mut s = st.borrow_mut();
            if s.disposed {
                return;
            }
            s.disposed = true;
            s.message_reader = None;
            s.root.remove();
        });
        set_method(&handle, "dispose", f.into_js_value());
    }

    handle.into()
}
