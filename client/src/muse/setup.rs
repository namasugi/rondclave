//! Standalone legacy Muse setup page (`startMuseSetup`).

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use js_sys::{Array, Object, Reflect};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::spawn_local;
use web_sys::{
    Document, Element, HtmlAnchorElement, HtmlButtonElement, HtmlDivElement, HtmlFormElement,
    HtmlInputElement, HtmlLabelElement, HtmlOptionElement, HtmlParagraphElement, HtmlSelectElement,
    Node,
};

use super::copy::{listen_standalone_locale, msg_for, resolve_locale, Locale, SelectTextGuard};
use super::instructions::setup_steps;
use super::shared::{
    build_expiry_options, chat_id, copy_to_clipboard, create_el, document_hidden, format_date,
    is_legacy_key, is_login_error, is_read_error, is_revision, lock_enabled, owner_request,
    passkey, set_attr, update_expiry_options, wait_ms, LifecycleGuard, ListenerGuard,
};

const BASE: &str = "/connectors/muse/v1/owner/";
const RETRY_DELAY_MS: [i32; 3] = [500, 1_100, 2_000];

#[derive(Clone, Debug, PartialEq, Eq)]
struct Scope {
    agent_id: String,
    room_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ScopeRow {
    agent_id: String,
    room_id: String,
    agent_name: String,
    room_name: String,
    permission: String, // "read" | "write"
}

impl ScopeRow {
    fn scope(&self) -> Scope {
        Scope {
            agent_id: self.agent_id.clone(),
            room_id: self.room_id.clone(),
        }
    }
}

#[derive(Clone, Debug)]
struct LinkState {
    version: String,
    expires: Option<f64>,
    active: bool,
    bound: bool,
}

fn readiness_help_key(readiness: &str) -> Option<&'static str> {
    match readiness {
        "agent_unavailable" => Some("legacyAgentMissing"),
        "room_unavailable" => Some("legacyRoomMissing"),
        "grant_missing" => Some("legacyGrantMissing"),
        "poll_missing" => Some("legacyPollMissing"),
        _ => None,
    }
}

struct SetupDom {
    doc: Document,
    h1: Element,
    room_label: HtmlLabelElement,
    room_select: HtmlSelectElement,
    room_options: Vec<HtmlOptionElement>,
    chat_label: HtmlLabelElement,
    chat_input: HtmlInputElement,
    expiry_label: HtmlLabelElement,
    expiry_select: HtmlSelectElement,
    expiry_options: Vec<HtmlOptionElement>,
    reply_input: HtmlInputElement,
    reply_text: web_sys::Text,
    instructions_btn: HtmlButtonElement,
    issue_btn: HtmlButtonElement,
    revoke_btn: HtmlButtonElement,
    reauth_btn: HtmlButtonElement,
    retry_btn: HtmlButtonElement,
    notice_el: HtmlParagraphElement,
    handoff_section: Element,
    handoff_p: HtmlParagraphElement,
    key_btn: HtmlButtonElement,
}

struct SetupInner {
    dom: SetupDom,
    locale: Rc<RefCell<Locale>>,
    rooms: Vec<ScopeRow>,
    selected_idx: Option<usize>,
    link: Option<LinkState>,
    chat: String,
    ttl: String,
    reply: bool,
    busy: bool,
    has_handoff: bool,
    handed_off: bool,
    reauth: bool,
    retry: bool,
    notice: String,
    selection: u64,
    // Kept strictly in Rust memory — never written to DOM or storage.
    key: String,
    screen: String,
    draft: Option<(Scope, String)>,
    rendered_rooms_key: String,
    _listeners: Vec<ListenerGuard>,
}

impl SetupInner {
    fn lang(&self) -> Locale {
        *self.locale.borrow()
    }

    fn msg(&self, key: &str, values: &[(&str, &str)]) -> String {
        msg_for(self.lang(), key, values)
    }

    fn selected(&self) -> Option<&ScopeRow> {
        self.selected_idx.and_then(|i| self.rooms.get(i))
    }

    fn current(&self, run: u64) -> bool {
        self.selection == run && !document_hidden()
    }

    fn clear_key(&mut self) {
        self.key.clear();
        self.has_handoff = false;
        self.handed_off = false;
    }

    fn changed_input(&mut self) {
        if self.key.is_empty() {
            return;
        }
        self.clear_key();
        self.notice = self.msg("draftChanged", &[]);
    }

    fn failure(&mut self, code: &str) {
        let verify = is_login_error(code);
        self.reauth = verify;
        self.retry = !verify;
        self.notice = match code {
            "SCREEN_LOCKED" => self.msg("ownerLocked", &[]),
            "REAUTH_REQUIRED" => self.msg("beforeIssueVerify", &[]),
            "UNAUTHORIZED" => self.msg("ownerUnverified", &[]),
            "FORBIDDEN" => self.msg("checkAgentRoom", &[]),
            "NOT_FOUND" => self.msg("noConnection", &[]),
            "CONFLICT" => self.msg("legacyConflict", &[]),
            "MUSE_ROLLOUT_PENDING" => self.msg("legacyDeployPending", &[]),
            "INVALID_RESPONSE" => self.msg("invalidDeployment", &[]),
            "PAUSED" => self.msg("pausedIssue", &[]),
            _ => self.msg("legacyUnverified", &[]),
        };
    }

    fn render(&mut self) {
        let lang = self.lang();
        let title = msg_for(lang, "setupTitle", &[]);
        if let Some(root) = self.dom.doc.document_element() {
            set_attr(&root, "lang", lang.as_str());
        }
        self.dom.doc.set_title(&format!("{title} · Rondclave"));
        self.dom.h1.set_text_content(Some(&title));

        self.dom
            .room_label
            .set_text_content(Some(&msg_for(lang, "agentAndRoom", &[])));
        self.dom
            .room_select
            .set_disabled(self.rooms.is_empty() || self.busy);

        let rooms_key = {
            let mut k = String::new();
            for r in &self.rooms {
                k.push_str(&r.agent_id);
                k.push('\0');
                k.push_str(&r.room_id);
                k.push('\0');
                k.push_str(&r.agent_name);
                k.push('\0');
                k.push_str(&r.room_name);
                k.push('\n');
            }
            k
        };
        if self.rendered_rooms_key != rooms_key {
            self.rendered_rooms_key = rooms_key;
            for opt in self.dom.room_options.drain(..) {
                opt.remove();
            }
            for (i, row) in self.rooms.iter().enumerate() {
                let opt: HtmlOptionElement = create_el(&self.dom.doc, "option");
                opt.set_value(&i.to_string());
                let tail = if row.room_id.len() >= 6 {
                    &row.room_id[row.room_id.len() - 6..]
                } else {
                    row.room_id.as_str()
                };
                opt.set_text_content(Some(&format!(
                    "{} (@{}) / {} · {}",
                    row.agent_name, row.agent_id, row.room_name, tail
                )));
                let _ = self.dom.room_select.append_child(&opt);
                self.dom.room_options.push(opt);
            }
        }
        for (i, opt) in self.dom.room_options.iter().enumerate() {
            opt.set_selected(self.selected_idx == Some(i));
        }

        let has_selected = self.selected().is_some();
        let can_write = self.selected().is_some_and(|r| r.permission == "write");
        let link_active = self.link.as_ref().is_some_and(|l| l.active);

        self.dom
            .chat_label
            .set_text_content(Some(&msg_for(lang, "chatUrl", &[])));
        self.dom.chat_input.set_disabled(self.busy || !has_selected);
        if self.dom.chat_input.value() != self.chat {
            self.dom.chat_input.set_value(&self.chat);
        }

        self.dom
            .expiry_label
            .set_text_content(Some(&msg_for(lang, "keyValidity", &[])));
        self.dom
            .expiry_select
            .set_disabled(self.busy || !has_selected);
        update_expiry_options(&self.dom.expiry_options, &self.ttl, |k| {
            msg_for(lang, k, &[])
        });
        if self.dom.expiry_select.value() != self.ttl {
            self.dom.expiry_select.set_value(&self.ttl);
        }

        self.dom.reply_input.set_disabled(self.busy || !can_write);
        self.dom.reply_input.set_checked(self.reply);
        self.dom
            .reply_text
            .set_data(&msg_for(lang, "allowReplies", &[]));

        self.dom
            .instructions_btn
            .set_disabled(self.busy || self.link.is_none());
        self.dom.instructions_btn.set_text_content(Some(&msg_for(
            lang,
            "legacyCopyInstructions",
            &[],
        )));

        self.dom
            .issue_btn
            .set_disabled(self.busy || !has_selected || self.link.is_none());
        self.dom.issue_btn.set_text_content(Some(&msg_for(
            lang,
            if link_active {
                "legacyReplaceKey"
            } else {
                "issueKey"
            },
            &[],
        )));

        self.dom.revoke_btn.set_hidden(!link_active);
        self.dom.revoke_btn.set_disabled(self.busy);
        self.dom
            .revoke_btn
            .set_text_content(Some(&msg_for(lang, "revokeKey", &[])));

        self.dom.reauth_btn.set_hidden(!self.reauth);
        self.dom.reauth_btn.set_disabled(self.busy);
        self.dom
            .reauth_btn
            .set_text_content(Some(&msg_for(lang, "verify", &[])));

        self.dom.retry_btn.set_hidden(!self.retry);
        self.dom.retry_btn.set_disabled(self.busy);
        self.dom
            .retry_btn
            .set_text_content(Some(&msg_for(lang, "reload", &[])));

        self.dom.notice_el.set_text_content(Some(&self.notice));

        self.dom
            .handoff_section
            .set_attribute("aria-label", &msg_for(lang, "copyToMuse", &[]))
            .ok();
        if let Some(html_el) = self.dom.handoff_section.dyn_ref::<web_sys::HtmlElement>() {
            html_el.set_hidden(!self.has_handoff);
        }
        self.dom
            .handoff_p
            .set_text_content(Some(&msg_for(lang, "legacyProtectedForm", &[])));
        self.dom.key_btn.set_disabled(self.handed_off);
        self.dom
            .key_btn
            .set_text_content(Some(&msg_for(lang, "copyKey", &[])));
    }
}

fn scope_to_obj(scope: &Scope) -> Object {
    let obj = Object::new();
    let _ = Reflect::set(
        &obj,
        &JsValue::from_str("agent_id"),
        &JsValue::from_str(&scope.agent_id),
    );
    let _ = Reflect::set(
        &obj,
        &JsValue::from_str("room_id"),
        &JsValue::from_str(&scope.room_id),
    );
    obj
}

async fn read_owner(
    weak: &Weak<RefCell<SetupInner>>,
    op: &str,
    args: &JsValue,
    run: u64,
) -> Result<Option<JsValue>, String> {
    let path = format!("{BASE}{op}");
    let mut i = 0;
    loop {
        let (screen, current) = {
            let Some(rc) = weak.upgrade() else {
                return Ok(None);
            };
            let inner = rc.borrow();
            (inner.screen.clone(), inner.current(run))
        };
        if !current {
            return Ok(None);
        }
        match owner_request(&screen, 1, &path, args, 2_000).await {
            Ok(data) => return Ok(Some(data)),
            Err(code) => {
                if let Some(rc) = weak.upgrade() {
                    let mut inner = rc.borrow_mut();
                    if !inner.current(run) {
                        return Ok(None);
                    }
                    if !is_read_error(&code) || i == RETRY_DELAY_MS.len() {
                        return Err(code);
                    }
                    inner.notice = if code == "MUSE_ROLLOUT_PENDING" {
                        inner.msg("checkingDeployment", &[])
                    } else {
                        inner.msg("rechecking", &[])
                    };
                    inner.render();
                } else {
                    return Ok(None);
                }
                wait_ms(RETRY_DELAY_MS[i]).await;
                i += 1;
            }
        }
    }
}

fn parse_link(val: &JsValue) -> Result<LinkState, String> {
    if !val.is_object() {
        return Err("INVALID_RESPONSE".to_string());
    }
    let get = |k: &str| Reflect::get(val, &JsValue::from_str(k)).unwrap_or(JsValue::UNDEFINED);
    let version = get("version")
        .as_string()
        .filter(|s| is_revision(s))
        .ok_or_else(|| "INVALID_RESPONSE".to_string())?;
    let active = get("active").as_bool().unwrap_or(false);
    let bound = get("bound").as_bool().unwrap_or(false);
    let exp_v = get("expires");
    let expires = if exp_v.is_null() || exp_v.is_undefined() {
        None
    } else {
        exp_v.as_f64()
    };
    Ok(LinkState {
        version,
        expires,
        active,
        bound,
    })
}

fn parse_rows(val: &JsValue) -> Result<(Vec<ScopeRow>, String), String> {
    if !val.is_object() {
        return Err("INVALID_RESPONSE".to_string());
    }
    let rows_val = Reflect::get(val, &JsValue::from_str("rows"))
        .map_err(|_| "INVALID_RESPONSE".to_string())?;
    if !Array::is_array(&rows_val) {
        return Err("INVALID_RESPONSE".to_string());
    }
    let readiness = Reflect::get(val, &JsValue::from_str("readiness"))
        .ok()
        .and_then(|v| v.as_string())
        .unwrap_or_default();
    let arr = Array::from(&rows_val);
    let mut rows = Vec::with_capacity(arr.length() as usize);
    for i in 0..arr.length() {
        let item = arr.get(i);
        let gi = |k: &str| Reflect::get(&item, &JsValue::from_str(k)).unwrap_or(JsValue::UNDEFINED);
        let agent_id = gi("agent_id").as_string().unwrap_or_default();
        let room_id = gi("room_id").as_string().unwrap_or_default();
        let agent_name = gi("agent_name").as_string().unwrap_or_default();
        let room_name = gi("room_name").as_string().unwrap_or_default();
        let permission = gi("permission").as_string().unwrap_or_default();
        rows.push(ScopeRow {
            agent_id,
            room_id,
            agent_name,
            room_name,
            permission,
        });
    }
    Ok((rows, readiness))
}

async fn refresh_status_async(
    weak: Weak<RefCell<SetupInner>>,
    active: Option<ScopeRow>,
    quiet: bool,
) {
    let (run, prior_notice) = {
        let Some(rc) = weak.upgrade() else {
            return;
        };
        let mut inner = rc.borrow_mut();
        inner.selection += 1;
        let run = inner.selection;
        inner.link = None;
        let prior = inner.notice.clone();
        inner.render();
        (run, prior)
    };
    let Some(active) = active else {
        return;
    };
    let args: JsValue = scope_to_obj(&active.scope()).into();
    match read_owner(&weak, "status", &args, run).await {
        Ok(Some(val)) => {
            if let Some(rc) = weak.upgrade() {
                let mut inner = rc.borrow_mut();
                if !inner.current(run) {
                    return;
                }
                match parse_link(&val) {
                    Ok(next) => {
                        if quiet {
                            inner.notice = prior_notice;
                        } else if !next.active && next.bound {
                            inner.notice = inner.msg("legacyInactive", &[]);
                        } else if next.active && next.expires.is_none() {
                            let expires_lbl = inner.msg("expires", &[]);
                            let no_exp = inner.msg("noExpiryValue", &[]);
                            inner.notice = format!("{expires_lbl}: {no_exp}");
                        } else if next.active {
                            let until = format_date(
                                inner.lang().as_str(),
                                next.expires.unwrap_or(0.0),
                                "short",
                                "short",
                            );
                            inner.notice = inner.msg("expiresAt", &[("date", &until)]);
                        } else {
                            inner.notice = inner.msg("verified", &[]);
                        }
                        inner.link = Some(next);
                    }
                    Err(code) => {
                        inner.clear_key();
                        inner.failure(&code);
                    }
                }
                inner.render();
            }
        }
        Ok(None) => {}
        Err(code) => {
            if let Some(rc) = weak.upgrade() {
                let mut inner = rc.borrow_mut();
                if inner.current(run) {
                    inner.clear_key();
                    inner.failure(&code);
                    inner.render();
                }
            }
        }
    }
}

async fn start_async(weak: Weak<RefCell<SetupInner>>) {
    let (run, prior) = {
        let Some(rc) = weak.upgrade() else {
            return;
        };
        let mut inner = rc.borrow_mut();
        inner.selection += 1;
        let run = inner.selection;
        let prior = inner
            .draft
            .clone()
            .or_else(|| inner.selected().map(|r| (r.scope(), inner.chat.clone())));
        inner.rooms.clear();
        inner.selected_idx = None;
        inner.link = None;
        inner.chat.clear();
        inner.retry = false;
        inner.reauth = false;
        inner.notice = inner.msg("checkingConnection", &[]);
        inner.render();
        (run, prior)
    };

    let empty_args: JsValue = Object::new().into();
    let res = read_owner(&weak, "list", &empty_args, run).await;
    let next_to_refresh = {
        let Some(rc) = weak.upgrade() else {
            return;
        };
        let mut inner = rc.borrow_mut();
        if !inner.current(run) {
            return;
        }
        match res {
            Ok(None) => return,
            Err(code) => {
                inner.rooms.clear();
                inner.selected_idx = None;
                inner.link = None;
                inner.draft = None;
                inner.reply = false;
                inner.clear_key();
                inner.failure(&code);
                inner.render();
                return;
            }
            Ok(Some(val)) => match parse_rows(&val) {
                Err(code) => {
                    inner.rooms.clear();
                    inner.selected_idx = None;
                    inner.link = None;
                    inner.draft = None;
                    inner.reply = false;
                    inner.clear_key();
                    inner.failure(&code);
                    inner.render();
                    return;
                }
                Ok((rows, readiness)) => {
                    if rows.is_empty() {
                        if readiness == "ready" {
                            inner.failure("INVALID_RESPONSE");
                        } else if let Some(help_key) = readiness_help_key(&readiness) {
                            inner.draft = None;
                            inner.clear_key();
                            inner.reply = false;
                            inner.notice = inner.msg(help_key, &[]);
                            inner.retry = true;
                        } else {
                            inner.failure("INVALID_RESPONSE");
                        }
                        inner.render();
                        return;
                    }
                    if readiness != "ready" {
                        inner.failure("INVALID_RESPONSE");
                        inner.render();
                        return;
                    }
                    let retain_idx = prior.as_ref().and_then(|(s, _)| {
                        rows.iter()
                            .position(|r| r.agent_id == s.agent_id && r.room_id == s.room_id)
                    });
                    let had_draft = inner.draft.is_some();
                    let next_idx = retain_idx.unwrap_or(0);
                    let next = rows[next_idx].clone();
                    if retain_idx.is_none() || had_draft || next.permission != "write" {
                        inner.clear_key();
                        inner.reply = false;
                    }
                    inner.chat = if let (Some(_), Some((_, c))) = (retain_idx, prior) {
                        c
                    } else {
                        String::new()
                    };
                    inner.rooms = rows;
                    inner.selected_idx = Some(next_idx);
                    inner.draft = None;
                    inner.render();
                    next
                }
            },
        }
    };
    refresh_status_async(weak, Some(next_to_refresh), false).await;
}

async fn issue_async(weak: Weak<RefCell<SetupInner>>) {
    let (active, existing, same, screen, args, confirm_msg) = {
        let Some(rc) = weak.upgrade() else {
            return;
        };
        let mut inner = rc.borrow_mut();
        if inner.busy {
            return;
        }
        let (Some(active), Some(existing)) = (inner.selected().cloned(), inner.link.clone()) else {
            return;
        };
        let Some(id) = chat_id(inner.chat.trim(), true) else {
            inner.notice = inner.msg("legacyCopyUrl", &[]);
            inner.render();
            let _ = inner.dom.chat_input.focus();
            return;
        };
        let ttl_s: JsValue = if inner.ttl == "none" {
            JsValue::NULL
        } else {
            match inner.ttl.parse::<f64>() {
                Ok(n) if n.is_finite() => JsValue::from_f64(n),
                _ => JsValue::NULL,
            }
        };
        let args = scope_to_obj(&active.scope());
        let _ = Reflect::set(
            &args,
            &JsValue::from_str("chat_id"),
            &JsValue::from_str(&id),
        );
        let _ = Reflect::set(&args, &JsValue::from_str("ttl_s"), &ttl_s);
        let _ = Reflect::set(
            &args,
            &JsValue::from_str("expected_version"),
            &JsValue::from_str(&existing.version),
        );
        let _ = Reflect::set(
            &args,
            &JsValue::from_str("allow_reply"),
            &JsValue::from_bool(active.permission == "write" && inner.reply),
        );
        let confirm_msg = if existing.active {
            Some(inner.msg("legacyReplaceConfirm", &[]))
        } else {
            None
        };
        (
            active,
            existing,
            inner.selection,
            inner.screen.clone(),
            args,
            confirm_msg,
        )
    };

    if let Some(msg) = confirm_msg {
        let ok = web_sys::window()
            .and_then(|w| w.confirm_with_message(&msg).ok())
            .unwrap_or(false);
        if !ok {
            return;
        }
    }
    let _ = (active, existing);

    if let Some(rc) = weak.upgrade() {
        let mut inner = rc.borrow_mut();
        inner.clear_key();
        inner.busy = true;
        inner.render();
    } else {
        return;
    }

    let path = format!("{BASE}issue");
    let res = owner_request(&screen, 1, &path, &args.into(), 0).await;

    let refresh_target = {
        let Some(rc) = weak.upgrade() else {
            return;
        };
        let mut inner = rc.borrow_mut();
        if inner.current(same) {
            match res {
                Ok(val) => {
                    let key = Reflect::get(&val, &JsValue::from_str("key"))
                        .ok()
                        .and_then(|v| v.as_string())
                        .unwrap_or_default();
                    if is_legacy_key(&key) {
                        inner.key = key;
                        inner.has_handoff = true;
                        inner.reauth = false;
                        inner.notice = inner.msg("legacyIssued", &[]);
                    } else {
                        inner.failure("UNAVAILABLE");
                    }
                }
                Err(code) => inner.failure(&code),
            }
        }
        inner.busy = false;
        inner.render();
        if !document_hidden() {
            inner.selected().cloned()
        } else {
            None
        }
    };

    if let Some(target) = refresh_target {
        refresh_status_async(weak, Some(target), true).await;
    }
}

async fn revoke_async(weak: Weak<RefCell<SetupInner>>) {
    let (active, existing, stamp, screen, confirm_msg) = {
        let Some(rc) = weak.upgrade() else {
            return;
        };
        let inner = rc.borrow();
        if inner.busy {
            return;
        }
        let (Some(active), Some(existing)) = (inner.selected().cloned(), inner.link.clone()) else {
            return;
        };
        if !existing.active {
            return;
        }
        (
            active,
            existing,
            inner.selection,
            inner.screen.clone(),
            inner.msg("legacyRevokeConfirm", &[]),
        )
    };
    let ok = web_sys::window()
        .and_then(|w| w.confirm_with_message(&confirm_msg).ok())
        .unwrap_or(false);
    if !ok {
        return;
    }

    if let Some(rc) = weak.upgrade() {
        let mut inner = rc.borrow_mut();
        inner.clear_key();
        inner.busy = true;
        inner.render();
    } else {
        return;
    }

    let args = scope_to_obj(&active.scope());
    let _ = Reflect::set(
        &args,
        &JsValue::from_str("expected_version"),
        &JsValue::from_str(&existing.version),
    );
    let path = format!("{BASE}revoke");
    let res = owner_request(&screen, 1, &path, &args.into(), 0).await;

    let refresh_target = {
        let Some(rc) = weak.upgrade() else {
            return;
        };
        let mut inner = rc.borrow_mut();
        if inner.current(stamp) {
            match res {
                Ok(_) => inner.notice = inner.msg("revoked", &[]),
                Err(code) => inner.failure(&code),
            }
        }
        inner.busy = false;
        inner.render();
        if !document_hidden() {
            inner.selected().cloned()
        } else {
            None
        }
    };

    if let Some(target) = refresh_target {
        refresh_status_async(weak, Some(target), true).await;
    }
}

async fn copy_instructions_async(weak: Weak<RefCell<SetupInner>>) {
    let (id, stamp) = {
        let Some(rc) = weak.upgrade() else {
            return;
        };
        let mut inner = rc.borrow_mut();
        let Some(id) = chat_id(inner.chat.trim(), true) else {
            inner.notice = inner.msg("needChatUrl", &[]);
            inner.render();
            let _ = inner.dom.chat_input.focus();
            return;
        };
        (id, inner.selection)
    };
    let res = copy_to_clipboard(&setup_steps(&id)).await;
    if let Some(rc) = weak.upgrade() {
        let mut inner = rc.borrow_mut();
        if inner.current(stamp) {
            inner.notice = match res {
                Ok(()) => inner.msg("legacyInstructionsCopied", &[]),
                Err(()) => inner.msg("copyNotAllowed", &[]),
            };
            inner.render();
        }
    }
}

async fn copy_key_async(weak: Weak<RefCell<SetupInner>>) {
    let (stamp, copying) = {
        let Some(rc) = weak.upgrade() else {
            return;
        };
        let inner = rc.borrow();
        if inner.key.is_empty() {
            return;
        }
        (inner.selection, inner.key.clone())
    };
    let res = copy_to_clipboard(&copying).await;
    if let Some(rc) = weak.upgrade() {
        let mut inner = rc.borrow_mut();
        if inner.current(stamp) {
            match res {
                Ok(()) => {
                    if inner.key == copying {
                        inner.key.clear();
                        inner.handed_off = true;
                        inner.notice = inner.msg("legacyKeyCopied", &[]);
                        inner.render();
                    }
                }
                Err(()) => {
                    inner.notice = inner.msg("copyNotAllowed", &[]);
                    inner.render();
                }
            }
        }
    }
}

async fn verify_async(weak: Weak<RefCell<SetupInner>>) {
    let (stamp, screen) = {
        let Some(rc) = weak.upgrade() else {
            return;
        };
        let mut inner = rc.borrow_mut();
        if inner.busy {
            return;
        }
        inner.busy = true;
        inner.render();
        (inner.selection, inner.screen.clone())
    };

    let weak_c = weak.clone();
    let res = passkey(
        move || screen.clone(),
        1,
        move || {
            weak_c
                .upgrade()
                .is_some_and(|rc| rc.borrow().current(stamp))
        },
        lock_enabled,
        None,
    )
    .await;

    let should_start = {
        let Some(rc) = weak.upgrade() else {
            return;
        };
        let mut inner = rc.borrow_mut();
        let next = match res {
            Ok(Some(checked)) => {
                inner.screen = checked;
                inner.reauth = false;
                true
            }
            Ok(None) => false,
            Err(_) => {
                if inner.current(stamp) {
                    inner.notice = inner.msg("passkeyFailed", &[]);
                }
                false
            }
        };
        inner.busy = false;
        inner.render();
        next
    };

    if should_start {
        start_async(weak).await;
    }
}

struct SetupApp {
    _inner: Rc<RefCell<SetupInner>>,
    _lifecycle: LifecycleGuard,
    _locale_guards: Vec<ListenerGuard>,
    _select_text: SelectTextGuard,
}

thread_local! {
    static SETUP_APP: RefCell<Option<SetupApp>> = const { RefCell::new(None) };
}

pub fn start_setup() -> Result<(), JsValue> {
    let win = web_sys::window().ok_or_else(|| JsValue::from_str("NO_WINDOW"))?;
    let doc = win
        .document()
        .ok_or_else(|| JsValue::from_str("NO_DOCUMENT"))?;
    let host: Element = doc
        .query_selector("main")?
        .ok_or_else(|| JsValue::from_str("NO_MAIN"))?;

    let mut fallback_nodes: Vec<Node> = Vec::new();
    let children = host.child_nodes();
    for i in 0..children.length() {
        if let Some(n) = children.item(i) {
            fallback_nodes.push(n);
        }
    }
    host.replace_children_with_node_0();

    let result = (|| -> Result<SetupApp, JsValue> {
        let locale_state = Rc::new(RefCell::new(resolve_locale()));
        let select_text = SelectTextGuard::install(locale_state.clone());
        let lang = *locale_state.borrow();

        let header: Element = doc.create_element("header")?;
        let back: HtmlAnchorElement = create_el(&doc, "a");
        back.set_class_name("back");
        back.set_href("/");
        back.set_text_content(Some("Rondclave"));
        let h1: Element = doc.create_element("h1")?;
        let _ = header.append_child(&back);
        let _ = header.append_child(&h1);

        let form: HtmlFormElement = create_el(&doc, "form");
        form.set_id("bind");
        set_attr(&form, "autocomplete", "off");

        let room_label: HtmlLabelElement = create_el(&doc, "label");
        set_attr(&room_label, "for", "room");
        let room_select: HtmlSelectElement = create_el(&doc, "select");
        room_select.set_id("room");
        room_select.set_required(true);

        let chat_label: HtmlLabelElement = create_el(&doc, "label");
        set_attr(&chat_label, "for", "chat");
        let chat_input: HtmlInputElement = create_el(&doc, "input");
        chat_input.set_id("chat");
        chat_input.set_type("text");
        chat_input.set_required(true);
        set_attr(&chat_input, "spellcheck", "false");
        set_attr(&chat_input, "autocapitalize", "none");
        chat_input.set_max_length(160);
        chat_input.set_placeholder("https://muse.ai/thread/…");

        let expiry_label: HtmlLabelElement = create_el(&doc, "label");
        set_attr(&expiry_label, "for", "expiry");
        let expiry_select: HtmlSelectElement = create_el(&doc, "select");
        expiry_select.set_id("expiry");
        let expiry_options =
            build_expiry_options(&doc, &expiry_select, "86400", |k| msg_for(lang, k, &[]));

        let reply_label: HtmlLabelElement = create_el(&doc, "label");
        reply_label.set_class_name("check");
        let reply_input: HtmlInputElement = create_el(&doc, "input");
        reply_input.set_id("reply");
        reply_input.set_type("checkbox");
        let reply_text = doc.create_text_node("");
        let _ = reply_label.append_child(&reply_input);
        let _ = reply_label.append_child(&reply_text);

        let buttons: HtmlDivElement = create_el(&doc, "div");
        buttons.set_class_name("buttons");
        let instructions_btn: HtmlButtonElement = create_el(&doc, "button");
        instructions_btn.set_type("button");
        instructions_btn.set_id("instructions");
        let issue_btn: HtmlButtonElement = create_el(&doc, "button");
        issue_btn.set_id("issue");
        let revoke_btn: HtmlButtonElement = create_el(&doc, "button");
        revoke_btn.set_type("button");
        revoke_btn.set_id("revoke");
        revoke_btn.set_hidden(true);
        let reauth_btn: HtmlButtonElement = create_el(&doc, "button");
        reauth_btn.set_type("button");
        reauth_btn.set_id("reauth");
        reauth_btn.set_hidden(true);
        let retry_btn: HtmlButtonElement = create_el(&doc, "button");
        retry_btn.set_type("button");
        retry_btn.set_id("retry");
        retry_btn.set_hidden(true);

        let _ = buttons.append_child(&instructions_btn);
        let _ = buttons.append_child(&issue_btn);
        let _ = buttons.append_child(&revoke_btn);
        let _ = buttons.append_child(&reauth_btn);
        let _ = buttons.append_child(&retry_btn);

        let _ = form.append_child(&room_label);
        let _ = form.append_child(&room_select);
        let _ = form.append_child(&chat_label);
        let _ = form.append_child(&chat_input);
        let _ = form.append_child(&expiry_label);
        let _ = form.append_child(&expiry_select);
        let _ = form.append_child(&reply_label);
        let _ = form.append_child(&buttons);

        let notice_el: HtmlParagraphElement = create_el(&doc, "p");
        notice_el.set_id("notice");
        set_attr(&notice_el, "role", "status");
        set_attr(&notice_el, "aria-live", "polite");

        let handoff_section: Element = doc.create_element("section")?;
        handoff_section.set_id("handoff");
        if let Some(el) = handoff_section.dyn_ref::<web_sys::HtmlElement>() {
            el.set_hidden(true);
        }
        let handoff_p: HtmlParagraphElement = create_el(&doc, "p");
        let handoff_buttons: HtmlDivElement = create_el(&doc, "div");
        handoff_buttons.set_class_name("buttons");
        let key_btn: HtmlButtonElement = create_el(&doc, "button");
        key_btn.set_type("button");
        key_btn.set_id("key");
        let _ = handoff_buttons.append_child(&key_btn);
        let _ = handoff_section.append_child(&handoff_p);
        let _ = handoff_section.append_child(&handoff_buttons);

        let _ = host.append_child(&header);
        let _ = host.append_child(&form);
        let _ = host.append_child(&notice_el);
        let _ = host.append_child(&handoff_section);

        let dom = SetupDom {
            doc,
            h1,
            room_label,
            room_select: room_select.clone(),
            room_options: Vec::new(),
            chat_label,
            chat_input: chat_input.clone(),
            expiry_label,
            expiry_select: expiry_select.clone(),
            expiry_options,
            reply_input: reply_input.clone(),
            reply_text,
            instructions_btn: instructions_btn.clone(),
            issue_btn,
            revoke_btn: revoke_btn.clone(),
            reauth_btn: reauth_btn.clone(),
            retry_btn: retry_btn.clone(),
            notice_el,
            handoff_section,
            handoff_p,
            key_btn: key_btn.clone(),
        };

        let inner = Rc::new(RefCell::new(SetupInner {
            dom,
            locale: locale_state.clone(),
            rooms: Vec::new(),
            selected_idx: None,
            link: None,
            chat: String::new(),
            ttl: "86400".to_string(),
            reply: false,
            busy: false,
            has_handoff: false,
            handed_off: false,
            reauth: false,
            retry: false,
            notice: String::new(),
            selection: 0,
            key: String::new(),
            screen: String::new(),
            draft: None,
            rendered_rooms_key: String::new(),
            _listeners: Vec::new(),
        }));

        let weak = Rc::downgrade(&inner);
        let mut guards = Vec::new();

        {
            let w = weak.clone();
            guards.push(ListenerGuard::new(form.into(), "submit", move |ev| {
                ev.prevent_default();
                let w = w.clone();
                spawn_local(async move { issue_async(w).await });
            }));
        }
        {
            let w = weak.clone();
            let sel = room_select;
            guards.push(ListenerGuard::new(
                sel.clone().into(),
                "change",
                move |_| {
                    let target = {
                        let Some(rc) = w.upgrade() else {
                            return;
                        };
                        let mut inner = rc.borrow_mut();
                        let idx = sel.value().parse::<usize>().ok();
                        let active = idx.and_then(|i| inner.rooms.get(i).cloned());
                        inner.selected_idx = if active.is_some() { idx } else { None };
                        inner.link = None;
                        inner.clear_key();
                        inner.chat.clear();
                        inner.reply = false;
                        inner.retry = false;
                        inner.reauth = false;
                        inner.notice = inner.msg("checkingConnection", &[]);
                        inner.render();
                        active
                    };
                    let w = w.clone();
                    spawn_local(async move {
                        refresh_status_async(w, target, false).await;
                    });
                },
            ));
        }
        {
            let w = weak.clone();
            let inp = chat_input;
            guards.push(ListenerGuard::new(inp.clone().into(), "input", move |_| {
                if let Some(rc) = w.upgrade() {
                    let mut inner = rc.borrow_mut();
                    inner.chat = inp.value();
                    inner.changed_input();
                    inner.render();
                }
            }));
        }
        {
            let w = weak.clone();
            let sel = expiry_select;
            guards.push(ListenerGuard::new(sel.clone().into(), "input", move |_| {
                if let Some(rc) = w.upgrade() {
                    let mut inner = rc.borrow_mut();
                    inner.ttl = sel.value();
                    inner.changed_input();
                    inner.render();
                }
            }));
        }
        {
            let w = weak.clone();
            let inp = reply_input;
            guards.push(ListenerGuard::new(inp.clone().into(), "input", move |_| {
                if let Some(rc) = w.upgrade() {
                    let mut inner = rc.borrow_mut();
                    inner.reply = inp.checked();
                    inner.changed_input();
                    inner.render();
                }
            }));
        }
        {
            let w = weak.clone();
            guards.push(ListenerGuard::new(
                instructions_btn.into(),
                "click",
                move |_| {
                    let w = w.clone();
                    spawn_local(async move { copy_instructions_async(w).await });
                },
            ));
        }
        {
            let w = weak.clone();
            guards.push(ListenerGuard::new(revoke_btn.into(), "click", move |_| {
                let w = w.clone();
                spawn_local(async move { revoke_async(w).await });
            }));
        }
        {
            let w = weak.clone();
            guards.push(ListenerGuard::new(reauth_btn.into(), "click", move |_| {
                let w = w.clone();
                spawn_local(async move { verify_async(w).await });
            }));
        }
        {
            let w = weak.clone();
            guards.push(ListenerGuard::new(retry_btn.into(), "click", move |_| {
                let busy = w.upgrade().is_some_and(|rc| rc.borrow().busy);
                if !busy {
                    let w = w.clone();
                    spawn_local(async move { start_async(w).await });
                }
            }));
        }
        {
            let w = weak.clone();
            guards.push(ListenerGuard::new(key_btn.into(), "click", move |_| {
                let w = w.clone();
                spawn_local(async move { copy_key_async(w).await });
            }));
        }

        {
            let mut inner_mut = inner.borrow_mut();
            inner_mut._listeners = guards;
            inner_mut.render();
        }

        let lifecycle = {
            let w_suspend = weak.clone();
            let w_resume = weak.clone();
            LifecycleGuard::new(
                move || {
                    if let Some(rc) = w_suspend.upgrade() {
                        let mut inner = rc.borrow_mut();
                        inner.selection += 1;
                        inner.screen.clear();
                        inner.clear_key();
                        if lock_enabled() {
                            if let Some(active) = inner.selected().cloned() {
                                inner.draft = Some((active.scope(), inner.chat.clone()));
                            }
                            inner.rooms.clear();
                            inner.selected_idx = None;
                            inner.link = None;
                            inner.chat.clear();
                            inner.reply = false;
                            inner.reauth = true;
                            inner.retry = false;
                            inner.notice = inner.msg("screenLocked", &[]);
                        }
                        inner.render();
                    }
                },
                move || {
                    let busy = w_resume.upgrade().is_some_and(|rc| rc.borrow().busy);
                    if !busy {
                        let w = w_resume.clone();
                        spawn_local(async move { start_async(w).await });
                    }
                },
            )
        };

        let locale_guards = {
            let w = weak.clone();
            listen_standalone_locale(move || {
                let next = resolve_locale();
                *locale_state.borrow_mut() = next;
                if let Some(rc) = w.upgrade() {
                    rc.borrow_mut().render();
                }
            })
        };

        spawn_local(async move { start_async(weak).await });

        Ok(SetupApp {
            _inner: inner,
            _lifecycle: lifecycle,
            _locale_guards: locale_guards,
            _select_text: select_text,
        })
    })();

    match result {
        Ok(app) => {
            SETUP_APP.with(|slot| {
                *slot.borrow_mut() = Some(app);
            });
            Ok(())
        }
        Err(err) => {
            host.replace_children_with_node_0();
            for node in fallback_nodes {
                let _ = host.append_child(&node);
            }
            Err(err)
        }
    }
}
