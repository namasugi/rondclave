//! Rust/Wasm port of `frontend/src/muse/service-panel.tsx`.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};

use js_sys::{Array, Function, Object, Promise, Reflect};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::{spawn_local, JsFuture};
use web_sys::{
    Document, Element, HtmlAnchorElement, HtmlButtonElement, HtmlDialogElement, HtmlDivElement,
    HtmlFormElement, HtmlInputElement, HtmlLabelElement, HtmlOptionElement, HtmlParagraphElement,
    HtmlSelectElement, HtmlSpanElement, HtmlTimeElement, HtmlUListElement, SubmitEvent,
};

use super::copy::{msg_for, Locale};
use super::instructions::{connection_steps, room_steps, RoomHandoff};
use super::shared::{
    add_once_listener, build_expiry_options, chat_id, code_of, copy_to_clipboard, create_el,
    document_hidden, format_date, format_number, is_login_error, is_read_error, is_revision,
    is_room_id, is_service_key, iso_string, set_attr, update_expiry_options, wait_ms,
    ListenerGuard,
};

const RETRY_DELAY_MS: [i32; 3] = [450, 900, 1_600];
const MAX_EXPIRES: f64 = 8e12;
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelMode {
    Standalone,
    Embedded,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MuseRoom {
    pub room_id: String,
    pub room_name: String,
    pub permission: String, // "read" | "write"
    pub subscribed: bool,
    pub bound: bool,
    pub allow_reply: bool,
    pub allow_actions: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Readiness {
    Ready,
    GrantMissing,
    AgentUnavailable,
    NotifyMode,
    LegacyActive,
    ScopeChanged,
}

impl Readiness {
    fn from_str(s: &str) -> Option<Self> {
        match s {
            "ready" => Some(Self::Ready),
            "grant_missing" => Some(Self::GrantMissing),
            "agent_unavailable" => Some(Self::AgentUnavailable),
            "notify_mode" => Some(Self::NotifyMode),
            "legacy_active" => Some(Self::LegacyActive),
            "scope_changed" => Some(Self::ScopeChanged),
            _ => None,
        }
    }

    fn message_key(self) -> &'static str {
        match self {
            Self::Ready => "",
            Self::GrantMissing => "grantInSettings",
            Self::AgentUnavailable => "agentMissing",
            Self::NotifyMode => "pollMode",
            Self::LegacyActive => "legacyActive",
            Self::ScopeChanged => "scopeChanged",
        }
    }

    fn issue_allowed(self) -> bool {
        matches!(self, Self::Ready | Self::GrantMissing)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MuseState {
    pub readiness: Readiness,
    pub active: bool,
    pub version: String,
    pub registered: bool,
    pub expires: Option<f64>,
    pub has_more: bool,
    pub rows: Vec<MuseRoom>,
    pub agent_name: Option<String>,
}

#[derive(Clone, Debug, Default)]
struct Feedback {
    message: String,
    error: bool,
}

#[derive(Clone, Debug)]
struct Draft {
    id: String,
    chat: String,
}

#[derive(Clone, Copy)]
enum FeedbackTarget {
    Notice,
    Key,
    Room,
}

pub enum RequestFn {
    Js(Function),
    Rust(Rc<dyn Fn(String, JsValue, i32) -> Promise>),
}

pub enum ReauthFn {
    Js(Function),
    Rust(Rc<dyn Fn() -> Promise>),
}

pub type FaultHandler = Rc<dyn Fn(&str)>;

pub struct PanelConfig {
    pub mode: PanelMode,
    pub id_prefix: String,
    pub base: String,
    pub regular: bool,
    pub wake_mode: Option<String>,
    pub auto_refresh: bool,
    pub request: RequestFn,
    pub on_reauth: ReauthFn,
    pub confirm: Option<Function>,
    pub is_hidden: Option<Function>,
    pub on_fault: Option<FaultHandler>,
    pub on_key_discarded: Option<Function>,
    pub locale_fn: Rc<dyn Fn() -> Locale>,
}

fn issue_allowed(state: Option<&MuseState>) -> bool {
    state.is_some_and(|s| s.readiness.issue_allowed())
}

fn is_safe_positive_int(v: &JsValue) -> Option<f64> {
    let n = v.as_f64()?;
    if n.is_finite() && n.fract() == 0.0 && n > 0.0 && n <= MAX_SAFE_INTEGER && n <= MAX_EXPIRES {
        Some(n)
    } else {
        None
    }
}

fn validate(data: &JsValue) -> Result<MuseState, String> {
    if !data.is_object() {
        return Err("INVALID_RESPONSE".to_string());
    }
    let get = |k: &str| Reflect::get(data, &JsValue::from_str(k)).unwrap_or(JsValue::UNDEFINED);

    let readiness = get("readiness")
        .as_string()
        .and_then(|s| Readiness::from_str(&s))
        .ok_or_else(|| "INVALID_RESPONSE".to_string())?;
    let version = get("version")
        .as_string()
        .filter(|s| is_revision(s))
        .ok_or_else(|| "INVALID_RESPONSE".to_string())?;
    let active = get("active")
        .as_bool()
        .ok_or_else(|| "INVALID_RESPONSE".to_string())?;
    let registered = get("registered")
        .as_bool()
        .ok_or_else(|| "INVALID_RESPONSE".to_string())?;
    let has_more = get("has_more")
        .as_bool()
        .ok_or_else(|| "INVALID_RESPONSE".to_string())?;
    if active && !registered {
        return Err("INVALID_RESPONSE".to_string());
    }

    let expires_val = get("expires");
    let expires = if expires_val.is_null() {
        None
    } else {
        Some(is_safe_positive_int(&expires_val).ok_or_else(|| "INVALID_RESPONSE".to_string())?)
    };

    let rows_val = get("rows");
    if !Array::is_array(&rows_val) {
        return Err("INVALID_RESPONSE".to_string());
    }
    let arr = Array::from(&rows_val);
    if arr.length() > 128 {
        return Err("INVALID_RESPONSE".to_string());
    }

    let mut rows = Vec::with_capacity(arr.length() as usize);
    let mut seen = HashSet::with_capacity(arr.length() as usize);
    for i in 0..arr.length() {
        let item = arr.get(i);
        if !item.is_object() {
            return Err("INVALID_RESPONSE".to_string());
        }
        let gi = |k: &str| Reflect::get(&item, &JsValue::from_str(k)).unwrap_or(JsValue::UNDEFINED);
        let room_id = gi("room_id")
            .as_string()
            .filter(|s| is_room_id(s))
            .ok_or_else(|| "INVALID_RESPONSE".to_string())?;
        if !seen.insert(room_id.clone()) {
            return Err("INVALID_RESPONSE".to_string());
        }
        let room_name = gi("room_name")
            .as_string()
            .ok_or_else(|| "INVALID_RESPONSE".to_string())?;
        let permission = gi("permission")
            .as_string()
            .filter(|s| s == "read" || s == "write")
            .ok_or_else(|| "INVALID_RESPONSE".to_string())?;
        let subscribed = gi("subscribed")
            .as_bool()
            .ok_or_else(|| "INVALID_RESPONSE".to_string())?;
        let bound = gi("bound")
            .as_bool()
            .ok_or_else(|| "INVALID_RESPONSE".to_string())?;
        let allow_reply = gi("allow_reply")
            .as_bool()
            .ok_or_else(|| "INVALID_RESPONSE".to_string())?;
        let allow_actions = gi("allow_actions")
            .as_bool()
            .ok_or_else(|| "INVALID_RESPONSE".to_string())?;
        if allow_actions && !allow_reply {
            return Err("INVALID_RESPONSE".to_string());
        }
        rows.push(MuseRoom {
            room_id,
            room_name,
            permission,
            subscribed,
            bound,
            allow_reply,
            allow_actions,
        });
    }

    let agent_name = get("agent_name").as_string();
    Ok(MuseState {
        readiness,
        active,
        version,
        registered,
        expires,
        has_more,
        rows,
        agent_name,
    })
}

fn has_own(obj: &JsValue, key: &str) -> bool {
    if !obj.is_object() {
        return false;
    }
    let global = js_sys::global();
    if let Ok(obj_ctor) = Reflect::get(&global, &JsValue::from_str("Object")) {
        if let Ok(has_own_fn) = Reflect::get(&obj_ctor, &JsValue::from_str("hasOwn")) {
            if has_own_fn.is_function() {
                if let Ok(res) =
                    Function::from(has_own_fn).call2(&obj_ctor, obj, &JsValue::from_str(key))
                {
                    return res.as_bool().unwrap_or(false);
                }
            }
        }
    }
    Object::has_own(&Object::from(obj.clone()), &JsValue::from_str(key))
}

fn compute_labeled_rows(state: Option<&MuseState>) -> Vec<(MuseRoom, String)> {
    let Some(state) = state else {
        return Vec::new();
    };
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for item in &state.rows {
        *counts.entry(item.room_name.as_str()).or_insert(0) += 1;
    }
    state
        .rows
        .iter()
        .map(|item| {
            let label = if counts.get(item.room_name.as_str()).copied().unwrap_or(0) > 1 {
                let tail = if item.room_id.len() >= 8 {
                    &item.room_id[item.room_id.len() - 8..]
                } else {
                    item.room_id.as_str()
                };
                format!("{} · {}", item.room_name, tail)
            } else {
                item.room_name.clone()
            };
            (item.clone(), label)
        })
        .collect()
}

struct PanelDom {
    doc: Document,
    root: HtmlDivElement,
    reauth_btn: HtmlButtonElement,
    retry_btn: HtmlButtonElement,
    notice_el: HtmlParagraphElement,
    settings_div: HtmlDivElement,
    connection_title: Element,
    key_state_chip: HtmlSpanElement,
    agent_name_el: HtmlParagraphElement,
    connector_hint_el: HtmlParagraphElement,
    legacy_setup_link: HtmlAnchorElement,
    wake_settings_link: Option<HtmlAnchorElement>,
    key_expiry_el: HtmlParagraphElement,
    expiry_label_span: HtmlSpanElement,
    no_expiry_span: HtmlSpanElement,
    expiry_time_el: HtmlTimeElement,
    setup_steps_btn: HtmlButtonElement,
    setup_hint_el: HtmlParagraphElement,
    key_ttl_label: HtmlLabelElement,
    key_ttl_select: HtmlSelectElement,
    expiry_options: Vec<HtmlOptionElement>,
    issue_key_btn: HtmlButtonElement,
    rotate_key_btn: Option<HtmlButtonElement>,
    revoke_key_btn: HtmlButtonElement,
    handoff_div: HtmlDivElement,
    copy_key_btn: HtmlButtonElement,
    protected_form_p: HtmlParagraphElement,
    key_feedback_el: HtmlParagraphElement,
    rooms_title: Element,
    room_count_chip: HtmlSpanElement,
    room_empty_el: HtmlParagraphElement,
    room_links_ul: HtmlUListElement,
    room_help_el: HtmlParagraphElement,
    refresh_rooms_btn: HtmlButtonElement,
    room_limit_el: HtmlParagraphElement,
    room_form: HtmlFormElement,
    room_label: HtmlLabelElement,
    room_select: HtmlSelectElement,
    room_placeholder_opt: HtmlOptionElement,
    room_options: Vec<(String, HtmlOptionElement)>,
    chat_label: HtmlLabelElement,
    chat_input: HtmlInputElement,
    binding_hint_el: HtmlParagraphElement,
    allow_reply_input: HtmlInputElement,
    allow_reply_span: HtmlSpanElement,
    allow_actions_input: HtmlInputElement,
    allow_actions_span: HtmlSpanElement,
    bind_room_btn: HtmlButtonElement,
    room_handoff_div: HtmlDivElement,
    room_steps_btn: HtmlButtonElement,
    paste_linked_chat_p: HtmlParagraphElement,
    room_feedback_el: HtmlParagraphElement,
    dialog: Option<HtmlDialogElement>,
    dialog_title: Option<Element>,
    dialog_message: Option<HtmlParagraphElement>,
    dialog_cancel_btn: Option<HtmlButtonElement>,
    dialog_confirm_btn: Option<HtmlButtonElement>,
}

struct PanelInner {
    cfg: PanelConfig,
    auto_wake: bool,
    dom: PanelDom,
    view: Option<Rc<MuseState>>,
    pending: bool,
    copying: bool,
    fault: String,
    notice: Feedback,
    key_feedback: Feedback,
    room_feedback: Feedback,
    show_key: bool,
    room_id: String,
    chat: String,
    ttl: String,
    reply: bool,
    actions: bool,
    can_copy_room: bool,
    generation: u64,
    refresh_when_idle: bool,
    // Kept strictly in Rust memory — never written to DOM or storage.
    fresh_key: String,
    room_handoff: Option<RoomHandoff>,
    // Track rendered list keys to keep DOM nodes and listeners stable.
    rendered_links_key: String,
    rendered_select_key: String,
    link_listeners: Vec<ListenerGuard>,
    static_listeners: Vec<ListenerGuard>,
    dialog_close_guard: Option<wasm_bindgen::closure::Closure<dyn FnMut(web_sys::Event)>>,
}

impl PanelInner {
    fn p(&self, id: &str) -> String {
        format!("{}{}", self.cfg.id_prefix, id)
    }

    fn lang(&self) -> Locale {
        (self.cfg.locale_fn)()
    }

    fn msg(&self, key: &str, values: &[(&str, &str)]) -> String {
        msg_for(self.lang(), key, values)
    }

    fn hidden(&self) -> bool {
        if document_hidden() {
            return true;
        }
        if let Some(f) = &self.cfg.is_hidden {
            return f
                .call0(&JsValue::UNDEFINED)
                .ok()
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
        }
        false
    }

    fn current(&self, stamp: u64) -> bool {
        stamp == self.generation && !self.hidden()
    }

    fn locked(&self) -> bool {
        self.pending || self.copying
    }

    fn selected_room(&self) -> Option<&MuseRoom> {
        let state = self.view.as_deref()?;
        state.rows.iter().find(|r| r.room_id == self.room_id)
    }

    fn offer(&mut self, target: FeedbackTarget, message: String, error: bool) {
        let fb = Feedback { message, error };
        match target {
            FeedbackTarget::Notice => self.notice = fb,
            FeedbackTarget::Key => self.key_feedback = fb,
            FeedbackTarget::Room => self.room_feedback = fb,
        }
    }

    fn clear_room_handoff(&mut self) {
        self.room_handoff = None;
        self.can_copy_room = false;
    }

    fn forget(&mut self) {
        self.fresh_key.clear();
        self.show_key = false;
        self.clear_room_handoff();
        self.offer(FeedbackTarget::Key, String::new(), false);
        self.offer(FeedbackTarget::Room, String::new(), false);
    }

    fn show_state(&mut self, next: Option<MuseState>, draft: Option<&Draft>) {
        let next_rc = next.map(Rc::new);
        let retain = draft.and_then(|d| {
            next_rc
                .as_deref()?
                .rows
                .iter()
                .find(|item| item.room_id == d.id)
        });
        if let (Some(r), Some(d)) = (retain, draft) {
            self.room_id = r.room_id.clone();
            self.chat = d.chat.clone();
            self.reply = r.permission == "write" && r.allow_reply;
            self.actions = r.permission == "write" && r.allow_reply && r.allow_actions;
        } else {
            self.room_id.clear();
            self.chat.clear();
            self.reply = false;
            self.actions = false;
        }
        self.view = next_rc;
        self.clear_room_handoff();
    }

    fn select_room(&mut self, id: String) {
        let chosen = self
            .view
            .as_deref()
            .and_then(|s| s.rows.iter().find(|r| r.room_id == id))
            .cloned();
        self.room_id = id;
        self.chat.clear();
        if let Some(c) = chosen {
            self.reply = c.permission == "write" && c.bound && c.allow_reply;
            self.actions = c.permission == "write" && c.bound && c.allow_reply && c.allow_actions;
        } else {
            self.reply = false;
            self.actions = false;
        }
        self.clear_room_handoff();
        self.offer(FeedbackTarget::Room, String::new(), false);
    }

    fn fail(&mut self, code: &str, mutation: bool) {
        self.fault = code.to_string();
        if let Some(cb) = &self.cfg.on_fault {
            cb(code);
        }
        if is_login_error(code) || code == "CONFLICT" || mutation {
            self.forget();
            self.show_state(None, None);
        }
        let message = match code {
            "SCREEN_LOCKED" => self.msg("ownerLocked", &[]),
            "REAUTH_REQUIRED" => self.msg("beforeIssueVerify", &[]),
            "UNAUTHORIZED" => self.msg("ownerVerify", &[]),
            "FORBIDDEN" => self.msg("checkOwnerRoom", &[]),
            "NOT_FOUND" => self.msg("connectionUnverified", &[]),
            "CONFLICT" => self.msg("conflict", &[]),
            "MUSE_ROLLOUT_PENDING" => self.msg("deploymentPending", &[]),
            "PAUSED" => self.msg("paused", &[]),
            "INVALID_INPUT" => self.msg("verifyInput", &[]),
            _ if mutation => self.msg("unverifiedMutation", &[]),
            _ => self.msg("loadFailed", &[]),
        };
        self.offer(FeedbackTarget::Notice, message, true);
    }

    fn close_dialog_if_open(&self) {
        if let Some(dialog) = &self.dom.dialog {
            if dialog.open() {
                dialog.close_with_return_value("cancel");
            }
        }
    }

    fn render(&mut self, weak: &Weak<RefCell<PanelInner>>) {
        let lang = self.lang();
        let lang_str = lang.as_str();
        let locked = self.locked();
        let login_err = is_login_error(&self.fault);
        let state = self.view.clone();
        let state_ref = state.as_deref();
        let allowed = issue_allowed(state_ref);
        let active = state_ref.is_some_and(|s| s.active);
        let registered = state_ref.is_some_and(|s| s.registered);
        let has_more = state_ref.is_some_and(|s| s.has_more);

        // Top problem buttons
        self.dom.reauth_btn.set_hidden(!login_err);
        self.dom.reauth_btn.set_disabled(locked);
        self.dom
            .reauth_btn
            .set_text_content(Some(&msg_for(lang, "verify", &[])));

        self.dom
            .retry_btn
            .set_hidden(self.fault.is_empty() || login_err);
        self.dom.retry_btn.set_disabled(locked);
        self.dom
            .retry_btn
            .set_text_content(Some(&msg_for(lang, "reload", &[])));

        // Status lines
        set_status(&self.dom.notice_el, &self.notice);
        set_status(&self.dom.key_feedback_el, &self.key_feedback);
        set_status(&self.dom.room_feedback_el, &self.room_feedback);

        // Settings container visibility
        self.dom.settings_div.set_hidden(state_ref.is_none());

        // Connection section
        self.dom
            .connection_title
            .set_text_content(Some(&msg_for(lang, "connector", &[])));

        let key_state_text = if active {
            msg_for(lang, "keyActive", &[])
        } else if !registered {
            msg_for(lang, "noKey", &[])
        } else if allowed && state_ref.and_then(|s| s.expires).is_some() {
            msg_for(lang, "expired", &[])
        } else {
            msg_for(lang, "inactive", &[])
        };
        self.dom
            .key_state_chip
            .set_text_content(Some(&key_state_text));
        set_attr(
            &self.dom.key_state_chip,
            "data-active",
            if active { "true" } else { "false" },
        );

        let agent_name_text = state_ref
            .and_then(|s| s.agent_name.as_deref())
            .unwrap_or("");
        self.dom
            .agent_name_el
            .set_text_content(Some(agent_name_text));

        let hint_key = if self.auto_wake {
            "museRegistrationHint"
        } else {
            "sharedKey"
        };
        self.dom
            .connector_hint_el
            .set_text_content(Some(&msg_for(lang, hint_key, &[])));

        self.dom
            .legacy_setup_link
            .set_hidden(state_ref.is_none_or(|s| s.readiness != Readiness::LegacyActive));
        self.dom
            .legacy_setup_link
            .set_text_content(Some(&msg_for(lang, "openLegacy", &[])));

        if let Some(wake_link) = &self.dom.wake_settings_link {
            wake_link.set_text_content(Some(&msg_for(lang, "autoWakeSettings", &[])));
        }

        // Expiry
        let expires = state_ref.and_then(|s| s.expires);
        let no_expiry_active = active && expires.is_none();
        self.dom
            .key_expiry_el
            .set_hidden(expires.is_none() && !no_expiry_active);
        self.dom
            .expiry_label_span
            .set_text_content(Some(&msg_for(lang, "expires", &[])));
        if no_expiry_active {
            self.dom.no_expiry_span.set_hidden(false);
            self.dom
                .no_expiry_span
                .set_text_content(Some(&msg_for(lang, "noExpiryValue", &[])));
            self.dom.expiry_time_el.set_hidden(true);
            let _ = self.dom.expiry_time_el.remove_attribute("datetime");
            self.dom.expiry_time_el.set_text_content(Some(""));
        } else if let Some(exp) = expires {
            self.dom.no_expiry_span.set_hidden(true);
            self.dom.expiry_time_el.set_hidden(false);
            set_attr(&self.dom.expiry_time_el, "datetime", &iso_string(exp));
            self.dom
                .expiry_time_el
                .set_text_content(Some(&format_date(lang_str, exp, "medium", "short")));
        } else {
            self.dom.no_expiry_span.set_hidden(true);
            self.dom.expiry_time_el.set_hidden(true);
            let _ = self.dom.expiry_time_el.remove_attribute("datetime");
            self.dom.expiry_time_el.set_text_content(Some(""));
        }

        // Setup steps
        self.dom.setup_steps_btn.set_disabled(!allowed || locked);
        self.dom
            .setup_steps_btn
            .set_text_content(Some(&msg_for(lang, "setupInstructions", &[])));
        self.dom
            .setup_hint_el
            .set_text_content(Some(&msg_for(lang, "instructionsNoKey", &[])));

        // Key form
        self.dom
            .key_ttl_label
            .set_text_content(Some(&msg_for(lang, "validity", &[])));
        self.dom.key_ttl_select.set_disabled(!allowed || locked);
        update_expiry_options(&self.dom.expiry_options, &self.ttl, |k| {
            msg_for(lang, k, &[])
        });
        if self.dom.key_ttl_select.value() != self.ttl {
            self.dom.key_ttl_select.set_value(&self.ttl);
        }

        let issue_label = if self.auto_wake {
            if active {
                msg_for(lang, "registerMuse", &[])
            } else if registered {
                msg_for(lang, "renewMuse", &[])
            } else {
                msg_for(lang, "registerMuse", &[])
            }
        } else if registered {
            msg_for(lang, "replaceKey", &[])
        } else {
            msg_for(lang, "issueKey", &[])
        };
        self.dom.issue_key_btn.set_disabled(!allowed || locked);
        self.dom.issue_key_btn.set_text_content(Some(&issue_label));

        if let Some(rotate_btn) = &self.dom.rotate_key_btn {
            rotate_btn.set_hidden(!active || !allowed);
            rotate_btn.set_disabled(!active || !allowed || locked);
            rotate_btn.set_text_content(Some(&msg_for(lang, "replaceKey", &[])));
        }

        self.dom.revoke_key_btn.set_hidden(!registered);
        self.dom.revoke_key_btn.set_disabled(!registered || locked);
        self.dom
            .revoke_key_btn
            .set_text_content(Some(&msg_for(lang, "revokeKey", &[])));

        // Key handoff
        self.dom.handoff_div.set_hidden(!self.show_key);
        self.dom.copy_key_btn.set_disabled(locked || !self.show_key);
        self.dom
            .copy_key_btn
            .set_text_content(Some(&msg_for(lang, "copyKey", &[])));
        self.dom
            .protected_form_p
            .set_text_content(Some(&msg_for(lang, "protectedFormOnly", &[])));

        // Rooms section
        let labeled_rows = compute_labeled_rows(state_ref);
        let links: Vec<(MuseRoom, String)> = labeled_rows
            .iter()
            .filter(|(item, _)| item.bound)
            .cloned()
            .collect();

        let linked_rooms_label = msg_for(lang, "linkedRooms", &[]);
        self.dom
            .rooms_title
            .set_text_content(Some(&linked_rooms_label));
        set_attr(&self.dom.room_links_ul, "aria-label", &linked_rooms_label);

        let count_str = format_number(lang_str, links.len());
        let count_label = if has_more {
            msg_for(lang, "countShown", &[("count", &count_str)])
        } else if links.len() == 1 {
            msg_for(lang, "oneRoom", &[("count", &count_str)])
        } else {
            msg_for(lang, "manyRooms", &[("count", &count_str)])
        };
        self.dom
            .room_count_chip
            .set_text_content(Some(&count_label));

        self.dom.room_empty_el.set_hidden(!links.is_empty());
        self.dom
            .room_empty_el
            .set_text_content(Some(&msg_for(lang, "noLinkedRooms", &[])));
        self.dom.room_links_ul.set_hidden(links.is_empty());

        // Rebuild linked room rows only when structure/labels/permissions/locale/state-flags change.
        let readiness_code = state_ref.map(|s| s.readiness.message_key()).unwrap_or("");
        let hide_unlink = state_ref.is_some_and(|s| s.readiness == Readiness::ScopeChanged);
        let show_review = active && allowed;
        let links_key = {
            let mut k = format!(
                "{}\0{}\0{}\0{}\0",
                lang_str, hide_unlink, show_review, locked
            );
            for (item, label) in &links {
                k.push_str(&item.room_id);
                k.push('\0');
                k.push_str(label);
                k.push('\0');
                k.push(if item.allow_actions {
                    'a'
                } else if item.allow_reply {
                    'r'
                } else {
                    'v'
                });
                k.push('\n');
            }
            k
        };
        if self.rendered_links_key != links_key {
            self.rendered_links_key = links_key;
            self.link_listeners.clear();
            self.dom.room_links_ul.replace_children_with_node_0();
            let review_text = msg_for(lang, "review", &[]);
            let unlink_text = msg_for(lang, "unlink", &[]);
            for (item, label) in &links {
                let li: Element = self.dom.doc.create_element("li").unwrap();
                let bdi: Element = self.dom.doc.create_element("bdi").unwrap();
                bdi.set_class_name("room-title");
                bdi.set_text_content(Some(label));

                let perm_span: HtmlSpanElement = create_el(&self.dom.doc, "span");
                perm_span.set_class_name("room-permission");
                let perm_key = if item.allow_actions {
                    "readWrite"
                } else if item.allow_reply {
                    "readReply"
                } else {
                    "readOnly"
                };
                perm_span.set_text_content(Some(&msg_for(lang, perm_key, &[])));

                let actions_div: HtmlDivElement = create_el(&self.dom.doc, "div");
                actions_div.set_class_name("actions");

                let review_btn: HtmlButtonElement = create_el(&self.dom.doc, "button");
                review_btn.set_type("button");
                review_btn.set_class_name("text-button");
                set_attr(
                    &review_btn,
                    "aria-label",
                    &msg_for(lang, "reviewRoom", &[("room", label)]),
                );
                review_btn.set_hidden(!show_review);
                review_btn.set_disabled(locked);
                review_btn.set_text_content(Some(&review_text));
                {
                    let weak = weak.clone();
                    let rid = item.room_id.clone();
                    self.link_listeners.push(ListenerGuard::new(
                        review_btn.clone().into(),
                        "click",
                        move |_| {
                            if let Some(rc) = weak.upgrade() {
                                let focus_el = {
                                    let mut inner = rc.borrow_mut();
                                    inner.select_room(rid.clone());
                                    inner.render(&weak);
                                    inner.dom.chat_input.clone()
                                };
                                let _ = focus_el.focus();
                            }
                        },
                    ));
                }

                let unlink_btn: HtmlButtonElement = create_el(&self.dom.doc, "button");
                unlink_btn.set_type("button");
                unlink_btn.set_class_name("text-button danger");
                set_attr(
                    &unlink_btn,
                    "aria-label",
                    &msg_for(lang, "unlinkRoom", &[("room", label)]),
                );
                unlink_btn.set_hidden(hide_unlink);
                unlink_btn.set_disabled(locked);
                unlink_btn.set_text_content(Some(&unlink_text));
                {
                    let weak = weak.clone();
                    let item_c = item.clone();
                    let label_c = label.clone();
                    self.link_listeners.push(ListenerGuard::new(
                        unlink_btn.clone().into(),
                        "click",
                        move |_| {
                            let weak = weak.clone();
                            let item_c = item_c.clone();
                            let label_c = label_c.clone();
                            spawn_local(async move {
                                remove_room_async(weak, item_c, label_c).await;
                            });
                        },
                    ));
                }

                let _ = actions_div.append_child(&review_btn);
                let _ = actions_div.append_child(&unlink_btn);
                let _ = li.append_child(&bdi);
                let _ = li.append_child(&perm_span);
                let _ = li.append_child(&actions_div);
                let _ = self.dom.room_links_ul.append_child(&li);
            }
        }

        // Room help / refresh / limit
        let room_help = match state_ref {
            None => String::new(),
            Some(s) => {
                if !readiness_code.is_empty() {
                    msg_for(lang, readiness_code, &[])
                } else if !s.active {
                    msg_for(lang, "keyRequired", &[])
                } else if s.rows.is_empty() {
                    msg_for(lang, "roomsAccessible", &[])
                } else {
                    String::new()
                }
            }
        };
        self.dom.room_help_el.set_text_content(Some(&room_help));

        self.dom
            .refresh_rooms_btn
            .set_hidden(state_ref.is_none_or(|s| s.readiness != Readiness::GrantMissing));
        self.dom
            .refresh_rooms_btn
            .set_disabled(locked || self.show_key);
        self.dom
            .refresh_rooms_btn
            .set_text_content(Some(&msg_for(lang, "reloadPermissions", &[])));

        self.dom.room_limit_el.set_hidden(!has_more);
        self.dom
            .room_limit_el
            .set_text_content(Some(&msg_for(lang, "roomLimit", &[])));

        // Room bind form
        self.dom
            .room_form
            .set_hidden(!active || !allowed || labeled_rows.is_empty());
        self.dom
            .room_label
            .set_text_content(Some(&msg_for(lang, "room", &[])));
        self.dom.room_select.set_disabled(locked);
        self.dom
            .room_placeholder_opt
            .set_text_content(Some(&msg_for(lang, "chooseRoom", &[])));

        let select_key = {
            let mut k = String::new();
            for (item, label) in &labeled_rows {
                k.push_str(&item.room_id);
                k.push('\0');
                k.push_str(label);
                k.push('\n');
            }
            k
        };
        if self.rendered_select_key != select_key {
            self.rendered_select_key = select_key;
            for (_, opt) in self.dom.room_options.drain(..) {
                opt.remove();
            }
            for (item, label) in &labeled_rows {
                let opt: HtmlOptionElement = create_el(&self.dom.doc, "option");
                opt.set_value(&item.room_id);
                opt.set_text_content(Some(label));
                let _ = self.dom.room_select.append_child(&opt);
                self.dom.room_options.push((item.room_id.clone(), opt));
            }
        }
        self.dom
            .room_placeholder_opt
            .set_selected(self.room_id.is_empty());
        for (rid, opt) in &self.dom.room_options {
            opt.set_selected(*rid == self.room_id);
        }
        if self.dom.room_select.value() != self.room_id {
            self.dom.room_select.set_value(&self.room_id);
        }

        let chosen = self.selected_room().cloned();
        self.dom
            .chat_label
            .set_text_content(Some(&msg_for(lang, "chatUrl", &[])));
        self.dom.chat_input.set_disabled(locked || chosen.is_none());
        if self.dom.chat_input.value() != self.chat {
            self.dom.chat_input.set_value(&self.chat);
        }

        self.dom.binding_hint_el.set_hidden(chosen.is_none());
        let binding_hint = match &chosen {
            Some(c) if c.bound => msg_for(lang, "useLinkedChat", &[]),
            Some(_) => msg_for(lang, "afterBinding", &[]),
            None => String::new(),
        };
        self.dom
            .binding_hint_el
            .set_text_content(Some(&binding_hint));

        let can_write = chosen.as_ref().is_some_and(|c| c.permission == "write");
        self.dom
            .allow_reply_input
            .set_disabled(locked || !can_write);
        self.dom.allow_reply_input.set_checked(self.reply);
        self.dom
            .allow_reply_span
            .set_text_content(Some(&msg_for(lang, "allowReplies", &[])));

        self.dom
            .allow_actions_input
            .set_disabled(locked || !self.reply);
        self.dom.allow_actions_input.set_checked(self.actions);
        self.dom
            .allow_actions_span
            .set_text_content(Some(&msg_for(lang, "allowActions", &[])));

        let bind_label = if chosen.as_ref().is_some_and(|c| c.bound) {
            msg_for(lang, "save", &[])
        } else if self.actions {
            msg_for(lang, "linkWrite", &[])
        } else if self.reply {
            msg_for(lang, "linkReply", &[])
        } else {
            msg_for(lang, "linkRead", &[])
        };
        self.dom.bind_room_btn.set_disabled(
            locked || !active || !allowed || chosen.is_none() || self.chat.trim().is_empty(),
        );
        self.dom.bind_room_btn.set_text_content(Some(&bind_label));

        // Room handoff
        self.dom.room_handoff_div.set_hidden(!self.can_copy_room);
        self.dom
            .room_steps_btn
            .set_disabled(locked || !self.can_copy_room);
        self.dom
            .room_steps_btn
            .set_text_content(Some(&msg_for(lang, "copyRoomInstructions", &[])));
        self.dom
            .paste_linked_chat_p
            .set_text_content(Some(&msg_for(lang, "pasteLinkedChat", &[])));

        // Standalone confirm dialog cancel button label
        if let Some(cancel_btn) = &self.dom.dialog_cancel_btn {
            cancel_btn.set_text_content(Some(&msg_for(lang, "cancel", &[])));
        }
    }
}

fn set_status(el: &HtmlParagraphElement, value: &Feedback) {
    set_attr(el, "data-error", if value.error { "true" } else { "false" });
    el.set_text_content(Some(&value.message));
}

async fn load_status(
    weak: &Weak<RefCell<PanelInner>>,
    stamp: u64,
) -> Result<Option<MuseState>, String> {
    let mut i = 0;
    loop {
        let (path, is_current) = {
            let Some(rc) = weak.upgrade() else {
                return Ok(None);
            };
            let inner = rc.borrow();
            (format!("{}status", inner.cfg.base), inner.current(stamp))
        };
        if !is_current {
            return Ok(None);
        }
        let args = Object::new().into();
        let res = {
            let Some(rc) = weak.upgrade() else {
                return Ok(None);
            };
            let req = match &rc.borrow().cfg.request {
                RequestFn::Js(f) => f
                    .call3(
                        &JsValue::UNDEFINED,
                        &JsValue::from_str(&path),
                        &args,
                        &JsValue::from_f64(2_000.0),
                    )
                    .map_err(|e| code_of(&e)),
                RequestFn::Rust(f) => Ok(f(path, args, 2_000).into()),
            };
            match req {
                Ok(p) => {
                    if let Ok(pr) = p.clone().dyn_into::<Promise>() {
                        JsFuture::from(pr).await.map_err(|e| code_of(&e))
                    } else {
                        Ok(p)
                    }
                }
                Err(e) => Err(e),
            }
        };
        match res {
            Ok(data) => return validate(&data).map(Some),
            Err(code) => {
                let still_current = weak.upgrade().is_some_and(|rc| rc.borrow().current(stamp));
                if !still_current {
                    return Ok(None);
                }
                if !is_read_error(&code) || i == RETRY_DELAY_MS.len() {
                    return Err(code);
                }
                wait_ms(RETRY_DELAY_MS[i]).await;
                i += 1;
            }
        }
    }
}

fn settle_panel(weak: &Weak<RefCell<PanelInner>>) {
    let should_refresh = if let Some(rc) = weak.upgrade() {
        let mut inner = rc.borrow_mut();
        inner.pending = false;
        inner.render(weak);
        if inner.refresh_when_idle
            && !inner.copying
            && !inner.hidden()
            && inner.fresh_key.is_empty()
        {
            inner.refresh_when_idle = false;
            !is_login_error(&inner.fault)
        } else {
            false
        }
    } else {
        false
    };
    if should_refresh {
        let weak_c = weak.clone();
        spawn_local(async move {
            refresh_async(weak_c).await;
        });
    }
}

async fn refresh_async(weak: Weak<RefCell<PanelInner>>) {
    let stamp = {
        let Some(rc) = weak.upgrade() else {
            return;
        };
        let mut inner = rc.borrow_mut();
        if inner.hidden() {
            return;
        }
        if inner.locked() {
            inner.refresh_when_idle = true;
            let msg = inner.msg("checkingSettings", &[]);
            inner.offer(FeedbackTarget::Notice, msg, false);
            inner.render(&weak);
            return;
        }
        inner.generation += 1;
        let stamp = inner.generation;
        inner.pending = true;
        inner.fault.clear();
        inner.forget();
        inner.show_state(None, None);
        let msg = inner.msg("checkingSettings", &[]);
        inner.offer(FeedbackTarget::Notice, msg, false);
        inner.render(&weak);
        stamp
    };

    let result = load_status(&weak, stamp).await;
    if let Some(rc) = weak.upgrade() {
        let mut inner = rc.borrow_mut();
        if inner.current(stamp) {
            match result {
                Ok(Some(next)) => {
                    inner.show_state(Some(next), None);
                    inner.offer(FeedbackTarget::Notice, String::new(), false);
                }
                Ok(None) => {}
                Err(code) => inner.fail(&code, false),
            }
        }
    }
    settle_panel(&weak);
}

async fn confirm_change(
    weak: &Weak<RefCell<PanelInner>>,
    title: &str,
    message: &str,
    label: &str,
) -> bool {
    let (custom_confirm, dialog_opt) = {
        let Some(rc) = weak.upgrade() else {
            return false;
        };
        let inner = rc.borrow();
        (inner.cfg.confirm.clone(), inner.dom.dialog.clone())
    };
    if let Some(f) = custom_confirm {
        let res = f.call3(
            &JsValue::UNDEFINED,
            &JsValue::from_str(title),
            &JsValue::from_str(message),
            &JsValue::from_str(label),
        );
        let Ok(val) = res else {
            return false;
        };
        if let Ok(p) = val.clone().dyn_into::<Promise>() {
            return JsFuture::from(p)
                .await
                .ok()
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
        }
        return val.as_bool().unwrap_or(false);
    }
    let Some(dialog) = dialog_opt else {
        return web_sys::window()
            .and_then(|w| w.confirm_with_message(&format!("{title}\n{message}")).ok())
            .unwrap_or(false);
    };
    // Fallback to window.confirm if showModal is unavailable.
    let has_show_modal = Reflect::get(&dialog, &JsValue::from_str("showModal"))
        .map(|v| v.is_function())
        .unwrap_or(false);
    if !has_show_modal {
        return web_sys::window()
            .and_then(|w| w.confirm_with_message(&format!("{title}\n{message}")).ok())
            .unwrap_or(false);
    }
    if dialog.open() {
        return false;
    }
    dialog.set_return_value("cancel");
    if let Some(rc) = weak.upgrade() {
        let inner = rc.borrow();
        if let Some(el) = &inner.dom.dialog_title {
            el.set_text_content(Some(title));
        }
        if let Some(el) = &inner.dom.dialog_message {
            el.set_text_content(Some(message));
        }
        if let Some(el) = &inner.dom.dialog_confirm_btn {
            el.set_text_content(Some(label));
        }
    }

    let dialog_for_res = dialog.clone();
    let weak_slot = weak.clone();
    let promise = Promise::new(&mut |resolve, _| {
        let dialog_r = dialog_for_res.clone();
        let guard = add_once_listener(&dialog_for_res.clone().into(), "close", move |_| {
            let ok = dialog_r.return_value() == "confirm";
            let _ = resolve.call1(&JsValue::UNDEFINED, &JsValue::from_bool(ok));
        });
        if let Some(rc) = weak_slot.upgrade() {
            rc.borrow_mut().dialog_close_guard = Some(guard);
        }
    });
    if dialog.show_modal().is_err() {
        if let Some(rc) = weak.upgrade() {
            rc.borrow_mut().dialog_close_guard = None;
        }
        return false;
    }
    let result = JsFuture::from(promise)
        .await
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if let Some(rc) = weak.upgrade() {
        rc.borrow_mut().dialog_close_guard = None;
    }
    result
}

async fn mutate_async<F>(
    weak: &Weak<RefCell<PanelInner>>,
    op: &str,
    args: Object,
    draft: Option<Draft>,
    then: F,
) where
    F: FnOnce(&mut PanelInner, &JsValue, &MuseState) -> Result<(), String>,
{
    let (stamp, path, payload, on_key_discarded) = {
        let Some(rc) = weak.upgrade() else {
            return;
        };
        let mut inner = rc.borrow_mut();
        let Some(existing) = inner.view.clone() else {
            return;
        };
        if inner.locked() || inner.hidden() {
            return;
        }
        let stamp = inner.generation;
        inner.pending = true;
        inner.fault.clear();
        inner.forget();
        inner.render(weak);
        let _ = Reflect::set(
            &args,
            &JsValue::from_str("expected_version"),
            &JsValue::from_str(&existing.version),
        );
        (
            stamp,
            format!("{}{}", inner.cfg.base, op),
            args.into(),
            inner.cfg.on_key_discarded.clone(),
        )
    };

    let call_res = {
        let Some(rc) = weak.upgrade() else {
            return;
        };
        let req_val = match &rc.borrow().cfg.request {
            RequestFn::Js(f) => f
                .call3(
                    &JsValue::UNDEFINED,
                    &JsValue::from_str(&path),
                    &payload,
                    &JsValue::from_f64(12_000.0),
                )
                .map_err(|e| code_of(&e)),
            RequestFn::Rust(f) => Ok(f(path, payload, 12_000).into()),
        };
        match req_val {
            Ok(p) => {
                if let Ok(pr) = p.clone().dyn_into::<Promise>() {
                    JsFuture::from(pr).await.map_err(|e| code_of(&e))
                } else {
                    Ok(p)
                }
            }
            Err(e) => Err(e),
        }
    };

    let discard_if_key = |val: &JsValue| {
        if val.is_object() {
            if let Ok(k) = Reflect::get(val, &JsValue::from_str("key")) {
                if let Some(s) = k.as_string() {
                    if is_service_key(&s) {
                        if let Some(cb) = &on_key_discarded {
                            let _ = cb.call0(&JsValue::UNDEFINED);
                        }
                    }
                }
            }
        }
    };

    match call_res {
        Err(code) => {
            if let Some(rc) = weak.upgrade() {
                let mut inner = rc.borrow_mut();
                if inner.current(stamp) {
                    inner.fail(&code, true);
                }
            }
        }
        Ok(result) => {
            let still_current = weak.upgrade().is_some_and(|rc| rc.borrow().current(stamp));
            if !still_current {
                discard_if_key(&result);
                settle_panel(weak);
                return;
            }
            match load_status(weak, stamp).await {
                Ok(Some(next)) => {
                    if let Some(rc) = weak.upgrade() {
                        let mut inner = rc.borrow_mut();
                        if !inner.current(stamp) {
                            discard_if_key(&result);
                        } else {
                            inner.show_state(Some(next.clone()), draft.as_ref());
                            match then(&mut inner, &result, &next) {
                                Ok(()) => {
                                    inner.offer(FeedbackTarget::Notice, String::new(), false);
                                }
                                Err(code) => inner.fail(&code, true),
                            }
                        }
                    }
                }
                Ok(None) => {
                    discard_if_key(&result);
                }
                Err(code) => {
                    if let Some(rc) = weak.upgrade() {
                        let mut inner = rc.borrow_mut();
                        if inner.current(stamp) {
                            inner.fail(&code, true);
                        }
                    }
                }
            }
        }
    }
    settle_panel(weak);
}

async fn issue_async(weak: Weak<RefCell<PanelInner>>, combined: bool) {
    let (existing, ttl_s, needs_confirm, titles) = {
        let Some(rc) = weak.upgrade() else {
            return;
        };
        let inner = rc.borrow();
        let Some(existing) = inner.view.clone() else {
            return;
        };
        if inner.locked() || !issue_allowed(Some(&existing)) {
            return;
        }
        let ttl_s: JsValue = if inner.ttl == "none" {
            JsValue::NULL
        } else {
            match inner.ttl.parse::<f64>() {
                Ok(n) if n.is_finite() => JsValue::from_f64(n),
                _ => JsValue::NULL,
            }
        };
        let needs_confirm = !combined && existing.registered;
        let titles = (
            inner.msg("replaceConfirm", &[]),
            inner.msg("replaceImpact", &[]),
            inner.msg("replace", &[]),
        );
        (existing, ttl_s, needs_confirm, titles)
    };

    if needs_confirm && !confirm_change(&weak, &titles.0, &titles.1, &titles.2).await {
        return;
    }

    let same_view = weak.upgrade().is_some_and(|rc| {
        rc.borrow()
            .view
            .as_ref()
            .is_some_and(|v| Rc::ptr_eq(v, &existing))
    });
    if !same_view {
        return;
    }

    let args = Object::new();
    let _ = Reflect::set(&args, &JsValue::from_str("ttl_s"), &ttl_s);
    let op = if combined {
        "register-connection"
    } else {
        "issue"
    };
    mutate_async(&weak, op, args, None, move |inner, result, next| {
        if !next.active {
            return Err("INVALID_RESPONSE".to_string());
        }
        let res_expires = Reflect::get(result, &JsValue::from_str("expires"))
            .ok()
            .and_then(|v| if v.is_null() { None } else { v.as_f64() });
        let res_exp_valid = if res_expires.is_none() {
            Reflect::get(result, &JsValue::from_str("expires"))
                .ok()
                .is_some_and(|v| v.is_null())
        } else {
            true
        };
        if !res_exp_valid || res_expires != next.expires {
            return Err("INVALID_RESPONSE".to_string());
        }
        if combined {
            let wake_reg = Reflect::get(result, &JsValue::from_str("wake_registered"))
                .ok()
                .and_then(|v| v.as_bool());
            let reused = Reflect::get(result, &JsValue::from_str("reused"))
                .ok()
                .and_then(|v| v.as_bool());
            if wake_reg != Some(true) || reused.is_none() {
                return Err("INVALID_RESPONSE".to_string());
            }
            if reused == Some(true) {
                if has_own(result, "key") || has_own(result, "version") {
                    return Err("INVALID_RESPONSE".to_string());
                }
                let msg = inner.msg("museRegisteredReused", &[]);
                inner.offer(FeedbackTarget::Key, msg, false);
                return Ok(());
            }
        }
        let key = Reflect::get(result, &JsValue::from_str("key"))
            .ok()
            .and_then(|v| v.as_string())
            .ok_or_else(|| "INVALID_RESPONSE".to_string())?;
        let ver = Reflect::get(result, &JsValue::from_str("version"))
            .ok()
            .and_then(|v| v.as_string())
            .ok_or_else(|| "INVALID_RESPONSE".to_string())?;
        if !is_service_key(&key) || ver != next.version {
            return Err("INVALID_RESPONSE".to_string());
        }
        inner.fresh_key = key;
        inner.show_key = true;
        let msg = inner.msg("keyIssued", &[]);
        inner.offer(FeedbackTarget::Key, msg, false);
        Ok(())
    })
    .await;
}

async fn revoke_async(weak: Weak<RefCell<PanelInner>>) {
    let (existing, titles) = {
        let Some(rc) = weak.upgrade() else {
            return;
        };
        let inner = rc.borrow();
        let Some(existing) = inner.view.clone() else {
            return;
        };
        if inner.locked() || !existing.registered {
            return;
        }
        let titles = (
            inner.msg("revokeConfirm", &[]),
            inner.msg("revokeImpact", &[]),
            inner.msg("revoke", &[]),
        );
        (existing, titles)
    };
    if !confirm_change(&weak, &titles.0, &titles.1, &titles.2).await {
        return;
    }
    let same_view = weak.upgrade().is_some_and(|rc| {
        rc.borrow()
            .view
            .as_ref()
            .is_some_and(|v| Rc::ptr_eq(v, &existing))
    });
    if !same_view {
        return;
    }
    mutate_async(
        &weak,
        "revoke",
        Object::new(),
        None,
        |inner, result, next| {
            let active = Reflect::get(result, &JsValue::from_str("active"))
                .ok()
                .and_then(|v| v.as_bool());
            if active != Some(false) || next.active || next.rows.iter().any(|r| r.bound) {
                return Err("INVALID_RESPONSE".to_string());
            }
            let msg = inner.msg("revoked", &[]);
            inner.offer(FeedbackTarget::Key, msg, false);
            Ok(())
        },
    )
    .await;
}

async fn remove_room_async(weak: Weak<RefCell<PanelInner>>, item: MuseRoom, label: String) {
    let (existing, titles) = {
        let Some(rc) = weak.upgrade() else {
            return;
        };
        let inner = rc.borrow();
        let Some(existing) = inner.view.clone() else {
            return;
        };
        if inner.locked() || !existing.rows.iter().any(|r| r == &item) {
            return;
        }
        let titles = (
            inner.msg("unlinkConfirm", &[]),
            inner.msg("unlinkImpact", &[("room", &label)]),
            inner.msg("unlink", &[]),
        );
        (existing, titles)
    };
    if !confirm_change(&weak, &titles.0, &titles.1, &titles.2).await {
        return;
    }
    let same_view = weak.upgrade().is_some_and(|rc| {
        rc.borrow()
            .view
            .as_ref()
            .is_some_and(|v| Rc::ptr_eq(v, &existing))
    });
    if !same_view {
        return;
    }
    let args = Object::new();
    let _ = Reflect::set(
        &args,
        &JsValue::from_str("room_id"),
        &JsValue::from_str(&item.room_id),
    );
    let room_id = item.room_id;
    mutate_async(&weak, "unbind", args, None, move |inner, result, next| {
        let bound = Reflect::get(result, &JsValue::from_str("bound"))
            .ok()
            .and_then(|v| v.as_bool());
        if bound != Some(false) || next.rows.iter().any(|r| r.room_id == room_id && r.bound) {
            return Err("INVALID_RESPONSE".to_string());
        }
        let msg = inner.msg("unlinked", &[]);
        inner.offer(FeedbackTarget::Room, msg, false);
        Ok(())
    })
    .await;
}

async fn bind_async(weak: Weak<RefCell<PanelInner>>) {
    let (args, draft, room_id, allow_reply, allow_actions, was_bound) = {
        let Some(rc) = weak.upgrade() else {
            return;
        };
        let mut inner = rc.borrow_mut();
        let Some(existing) = inner.view.clone() else {
            return;
        };
        let Some(chosen) = inner.selected_room().cloned() else {
            return;
        };
        if inner.locked() || !existing.active || !issue_allowed(Some(&existing)) {
            return;
        }
        let input = inner.chat.trim().to_string();
        let Some(cid) = chat_id(&input, false) else {
            let msg = inner.msg("copyChatUrl", &[]);
            inner.offer(FeedbackTarget::Room, msg, true);
            inner.render(&weak);
            let _ = inner.dom.chat_input.focus();
            return;
        };
        let allow_reply = chosen.permission == "write" && inner.reply;
        let allow_actions = allow_reply && inner.actions;
        let args = Object::new();
        let _ = Reflect::set(
            &args,
            &JsValue::from_str("room_id"),
            &JsValue::from_str(&chosen.room_id),
        );
        let _ = Reflect::set(
            &args,
            &JsValue::from_str("chat_id"),
            &JsValue::from_str(&cid),
        );
        let _ = Reflect::set(
            &args,
            &JsValue::from_str("allow_reply"),
            &JsValue::from_bool(allow_reply),
        );
        let _ = Reflect::set(
            &args,
            &JsValue::from_str("allow_actions"),
            &JsValue::from_bool(allow_actions),
        );
        let _ = Reflect::set(
            &args,
            &JsValue::from_str("subscribe"),
            &JsValue::from_bool(true),
        );
        (
            args,
            Draft {
                id: chosen.room_id.clone(),
                chat: input,
            },
            cid,
            allow_reply,
            allow_actions,
            chosen.bound,
        )
    };
    let target_room_id = draft.id.clone();
    mutate_async(
        &weak,
        "bind",
        args,
        Some(draft),
        move |inner, result, next| {
            let bound = Reflect::get(result, &JsValue::from_str("bound"))
                .ok()
                .and_then(|v| v.as_bool());
            if bound != Some(true)
                || !next.rows.iter().any(|r| {
                    r.room_id == target_room_id
                        && r.bound
                        && r.allow_reply == allow_reply
                        && r.allow_actions == allow_actions
                })
            {
                return Err("INVALID_RESPONSE".to_string());
            }
            inner.room_handoff = Some(RoomHandoff {
                chat_id: room_id,
                allow_reply,
                allow_actions,
            });
            inner.can_copy_room = true;
            let msg = if was_bound {
                inner.msg("saved", &[])
            } else {
                inner.msg("linked", &[])
            };
            inner.offer(FeedbackTarget::Room, msg, false);
            Ok(())
        },
    )
    .await;
}

async fn copy_async(
    weak: Weak<RefCell<PanelInner>>,
    text: String,
    target: FeedbackTarget,
    success_key: &'static str,
    consume: bool,
) {
    let stamp = {
        let Some(rc) = weak.upgrade() else {
            return;
        };
        let mut inner = rc.borrow_mut();
        if text.is_empty() || inner.locked() || inner.hidden() {
            return;
        }
        let stamp = inner.generation;
        inner.copying = true;
        let msg = inner.msg("copying", &[]);
        inner.offer(target, msg, false);
        inner.render(&weak);
        stamp
    };

    let res = copy_to_clipboard(&text).await;
    if let Some(rc) = weak.upgrade() {
        let mut inner = rc.borrow_mut();
        if inner.current(stamp) {
            match res {
                Ok(()) => {
                    if consume {
                        inner.fresh_key.clear();
                        inner.show_key = false;
                    }
                    let msg = inner.msg(success_key, &[]);
                    inner.offer(target, msg, false);
                }
                Err(()) => {
                    let msg = inner.msg("copyFailed", &[]);
                    inner.offer(target, msg, true);
                }
            }
        }
        inner.copying = false;
    }
    settle_panel(&weak);
}

async fn verify_async(weak: Weak<RefCell<PanelInner>>) {
    let stamp = {
        let Some(rc) = weak.upgrade() else {
            return;
        };
        let mut inner = rc.borrow_mut();
        if inner.locked() || inner.hidden() {
            return;
        }
        let stamp = inner.generation;
        inner.pending = true;
        let msg = inner.msg("verifying", &[]);
        inner.offer(FeedbackTarget::Notice, msg, false);
        inner.render(&weak);
        stamp
    };

    let reauth_res = {
        let Some(rc) = weak.upgrade() else {
            return;
        };
        let call = match &rc.borrow().cfg.on_reauth {
            ReauthFn::Js(f) => f.call0(&JsValue::UNDEFINED).map_err(|e| code_of(&e)),
            ReauthFn::Rust(f) => Ok(f().into()),
        };
        match call {
            Ok(val) => {
                if let Ok(p) = val.clone().dyn_into::<Promise>() {
                    JsFuture::from(p)
                        .await
                        .map(|v| v.as_bool().unwrap_or(false))
                        .map_err(|e| code_of(&e))
                } else {
                    Ok(val.as_bool().unwrap_or(false))
                }
            }
            Err(e) => Err(e),
        }
    };

    match reauth_res {
        Ok(ok) => {
            let still_current = weak.upgrade().is_some_and(|rc| rc.borrow().current(stamp));
            if !still_current {
                settle_panel(&weak);
                return;
            }
            if !ok {
                if let Some(rc) = weak.upgrade() {
                    let mut inner = rc.borrow_mut();
                    let msg = inner.msg("passkeyFailed", &[]);
                    inner.offer(FeedbackTarget::Notice, msg, true);
                }
                settle_panel(&weak);
                return;
            }
            if let Some(rc) = weak.upgrade() {
                rc.borrow_mut().fault.clear();
            }
            match load_status(&weak, stamp).await {
                Ok(Some(next)) => {
                    if let Some(rc) = weak.upgrade() {
                        let mut inner = rc.borrow_mut();
                        if inner.current(stamp) {
                            inner.show_state(Some(next), None);
                            inner.offer(FeedbackTarget::Notice, String::new(), false);
                        }
                    }
                }
                Ok(None) => {}
                Err(code) => {
                    if let Some(rc) = weak.upgrade() {
                        let mut inner = rc.borrow_mut();
                        if inner.current(stamp) {
                            if inner.fault.is_empty() || is_login_error(&code) {
                                inner.fail(&code, false);
                            } else {
                                let msg = inner.msg("passkeyFailed", &[]);
                                inner.offer(FeedbackTarget::Notice, msg, true);
                            }
                        }
                    }
                }
            }
        }
        Err(code) => {
            if let Some(rc) = weak.upgrade() {
                let mut inner = rc.borrow_mut();
                if inner.current(stamp) {
                    if inner.fault.is_empty() || is_login_error(&code) {
                        inner.fail(&code, false);
                    } else {
                        let msg = inner.msg("passkeyFailed", &[]);
                        inner.offer(FeedbackTarget::Notice, msg, true);
                    }
                }
            }
        }
    }
    settle_panel(&weak);
}

#[derive(Clone)]
pub struct PanelHandle {
    inner: Weak<RefCell<PanelInner>>,
}

impl PanelHandle {
    pub fn refresh(&self) {
        if self.inner.upgrade().is_some() {
            let weak = self.inner.clone();
            spawn_local(async move {
                refresh_async(weak).await;
            });
        }
    }

    pub fn clear(&self) {
        if let Some(rc) = self.inner.upgrade() {
            let mut inner = rc.borrow_mut();
            inner.generation += 1;
            inner.refresh_when_idle = false;
            inner.forget();
            inner.show_state(None, None);
            inner.close_dialog_if_open();
            inner.fault.clear();
            inner.offer(FeedbackTarget::Notice, String::new(), false);
            inner.render(&self.inner);
        }
    }

    pub fn lock_notice(&self, message_key: Option<&str>) {
        if let Some(rc) = self.inner.upgrade() {
            let mut inner = rc.borrow_mut();
            inner.generation += 1;
            inner.refresh_when_idle = false;
            inner.forget();
            inner.show_state(None, None);
            inner.close_dialog_if_open();
            if let Some(key) = message_key {
                inner.fault = "SCREEN_LOCKED".to_string();
                let msg = inner.msg(key, &[]);
                inner.offer(FeedbackTarget::Notice, msg, false);
            } else {
                inner.fault.clear();
                inner.offer(FeedbackTarget::Notice, String::new(), false);
            }
            inner.render(&self.inner);
        }
    }

    pub fn sync_locale(&self) {
        if let Some(rc) = self.inner.upgrade() {
            rc.borrow_mut().render(&self.inner);
        }
    }
}

pub struct MountedPanel {
    inner: Rc<RefCell<PanelInner>>,
    pub root: HtmlDivElement,
}

impl MountedPanel {
    pub fn handle(&self) -> PanelHandle {
        PanelHandle {
            inner: Rc::downgrade(&self.inner),
        }
    }

    pub fn dispose(self) {
        // Drop triggers cleanup.
    }
}

impl Drop for MountedPanel {
    fn drop(&mut self) {
        let mut inner = self.inner.borrow_mut();
        inner.generation += 1;
        inner.fresh_key.clear();
        inner.room_handoff = None;
        inner.close_dialog_if_open();
        inner.link_listeners.clear();
        inner.static_listeners.clear();
        inner.dialog_close_guard = None;
        inner.dom.root.remove();
    }
}

pub fn mount_panel(doc: &Document, host: &Element, cfg: PanelConfig) -> MountedPanel {
    let p = |id: &str| format!("{}{}", cfg.id_prefix, id);
    let auto_wake = cfg.regular && matches!(cfg.wake_mode.as_deref(), Some("normal" | "lazy"));
    let lang = (cfg.locale_fn)();

    let root: HtmlDivElement = create_el(doc, "div");
    if cfg.mode == PanelMode::Embedded {
        root.set_class_name("muse-embedded");
    }

    // Problem buttons
    let problems: HtmlDivElement = create_el(doc, "div");
    problems.set_class_name("actions problems");
    let reauth_btn: HtmlButtonElement = create_el(doc, "button");
    reauth_btn.set_type("button");
    reauth_btn.set_id(&p("reauth"));
    reauth_btn.set_class_name("primary");
    let retry_btn: HtmlButtonElement = create_el(doc, "button");
    retry_btn.set_type("button");
    retry_btn.set_id(&p("retry"));
    let _ = problems.append_child(&reauth_btn);
    let _ = problems.append_child(&retry_btn);
    let _ = root.append_child(&problems);

    // Main notice
    let notice_el: HtmlParagraphElement = create_el(doc, "p");
    notice_el.set_id(&p("notice"));
    notice_el.set_class_name("notice");
    set_attr(&notice_el, "role", "status");
    set_attr(&notice_el, "aria-atomic", "true");
    set_attr(&notice_el, "data-error", "false");
    let _ = root.append_child(&notice_el);

    // Settings wrapper
    let settings_div: HtmlDivElement = create_el(doc, "div");
    settings_div.set_id(&p("settings"));
    settings_div.set_hidden(true);

    // Section 1: Connector
    let conn_section: Element = doc.create_element("section").unwrap();
    set_attr(&conn_section, "aria-labelledby", &p("connection-title"));
    let conn_heading: HtmlDivElement = create_el(doc, "div");
    conn_heading.set_class_name("heading");
    let connection_title: Element = doc.create_element("h2").unwrap();
    connection_title.set_id(&p("connection-title"));
    let key_state_chip: HtmlSpanElement = create_el(doc, "span");
    key_state_chip.set_id(&p("key-state"));
    key_state_chip.set_class_name("chip");
    set_attr(&key_state_chip, "data-active", "false");
    let _ = conn_heading.append_child(&connection_title);
    let _ = conn_heading.append_child(&key_state_chip);

    let agent_name_el: HtmlParagraphElement = create_el(doc, "p");
    agent_name_el.set_id(&p("agent-name"));
    agent_name_el.set_class_name("hint");

    let connector_hint_el: HtmlParagraphElement = create_el(doc, "p");
    connector_hint_el.set_class_name("hint");

    let legacy_setup_link: HtmlAnchorElement = create_el(doc, "a");
    legacy_setup_link.set_id(&p("legacy-setup"));
    legacy_setup_link.set_href("/connectors/muse/setup");
    legacy_setup_link.set_class_name("text-link");
    legacy_setup_link.set_hidden(true);

    let wake_settings_link = if cfg.mode == PanelMode::Embedded && auto_wake {
        let a: HtmlAnchorElement = create_el(doc, "a");
        a.set_id(&p("wake-settings"));
        a.set_href("/connectors/muse/wake/v2/settings");
        a.set_class_name("text-link");
        Some(a)
    } else {
        None
    };

    let key_expiry_el: HtmlParagraphElement = create_el(doc, "p");
    key_expiry_el.set_id(&p("key-expiry"));
    key_expiry_el.set_class_name("expiry");
    key_expiry_el.set_hidden(true);
    let expiry_label_span: HtmlSpanElement = create_el(doc, "span");
    let no_expiry_span: HtmlSpanElement = create_el(doc, "span");
    let expiry_time_el: HtmlTimeElement = create_el(doc, "time");
    let _ = key_expiry_el.append_child(&expiry_label_span);
    let _ = key_expiry_el.append_child(&doc.create_text_node(" "));
    let _ = key_expiry_el.append_child(&no_expiry_span);
    let _ = key_expiry_el.append_child(&expiry_time_el);

    let setup_actions: HtmlDivElement = create_el(doc, "div");
    setup_actions.set_class_name("actions");
    let setup_steps_btn: HtmlButtonElement = create_el(doc, "button");
    setup_steps_btn.set_type("button");
    setup_steps_btn.set_id(&p("setup-steps"));
    setup_steps_btn.set_class_name("text-button");
    set_attr(&setup_steps_btn, "aria-describedby", &p("setup-hint"));
    let _ = setup_actions.append_child(&setup_steps_btn);

    let setup_hint_el: HtmlParagraphElement = create_el(doc, "p");
    setup_hint_el.set_id(&p("setup-hint"));
    setup_hint_el.set_class_name("sr-only");

    let key_form: HtmlFormElement = create_el(doc, "form");
    key_form.set_id(&p("key-form"));
    set_attr(&key_form, "autocomplete", "off");
    let key_ttl_label: HtmlLabelElement = create_el(doc, "label");
    set_attr(&key_ttl_label, "for", &p("key-ttl"));
    let key_form_actions: HtmlDivElement = create_el(doc, "div");
    key_form_actions.set_class_name("actions");
    let key_ttl_select: HtmlSelectElement = create_el(doc, "select");
    key_ttl_select.set_id(&p("key-ttl"));
    let expiry_options =
        build_expiry_options(doc, &key_ttl_select, "none", |k| msg_for(lang, k, &[]));
    let issue_key_btn: HtmlButtonElement = create_el(doc, "button");
    issue_key_btn.set_id(&p("issue-key"));
    issue_key_btn.set_class_name("primary");
    let rotate_key_btn = if auto_wake {
        let b: HtmlButtonElement = create_el(doc, "button");
        b.set_id(&p("rotate-key"));
        b.set_class_name("text-button");
        b.set_hidden(true);
        Some(b)
    } else {
        None
    };
    let revoke_key_btn: HtmlButtonElement = create_el(doc, "button");
    revoke_key_btn.set_type("button");
    revoke_key_btn.set_id(&p("revoke-key"));
    revoke_key_btn.set_class_name("danger text-button");
    revoke_key_btn.set_hidden(true);
    let _ = key_form_actions.append_child(&key_ttl_select);
    let _ = key_form_actions.append_child(&issue_key_btn);
    if let Some(rb) = &rotate_key_btn {
        let _ = key_form_actions.append_child(rb);
    }
    let _ = key_form_actions.append_child(&revoke_key_btn);
    let _ = key_form.append_child(&key_ttl_label);
    let _ = key_form.append_child(&key_form_actions);

    let handoff_div: HtmlDivElement = create_el(doc, "div");
    handoff_div.set_id(&p("handoff"));
    handoff_div.set_class_name("callout");
    handoff_div.set_hidden(true);
    let copy_key_btn: HtmlButtonElement = create_el(doc, "button");
    copy_key_btn.set_type("button");
    copy_key_btn.set_id(&p("copy-key"));
    copy_key_btn.set_class_name("primary");
    let protected_form_p: HtmlParagraphElement = create_el(doc, "p");
    let _ = handoff_div.append_child(&copy_key_btn);
    let _ = handoff_div.append_child(&protected_form_p);

    let key_feedback_el: HtmlParagraphElement = create_el(doc, "p");
    key_feedback_el.set_id(&p("key-feedback"));
    key_feedback_el.set_class_name("feedback");
    set_attr(&key_feedback_el, "role", "status");
    set_attr(&key_feedback_el, "aria-atomic", "true");
    set_attr(&key_feedback_el, "data-error", "false");

    let _ = conn_section.append_child(&conn_heading);
    let _ = conn_section.append_child(&agent_name_el);
    let _ = conn_section.append_child(&connector_hint_el);
    let _ = conn_section.append_child(&legacy_setup_link);
    if let Some(wl) = &wake_settings_link {
        let _ = conn_section.append_child(wl);
    }
    let _ = conn_section.append_child(&key_expiry_el);
    let _ = conn_section.append_child(&setup_actions);
    let _ = conn_section.append_child(&setup_hint_el);
    let _ = conn_section.append_child(&key_form);
    let _ = conn_section.append_child(&handoff_div);
    let _ = conn_section.append_child(&key_feedback_el);

    // Section 2: Linked rooms
    let rooms_section: Element = doc.create_element("section").unwrap();
    set_attr(&rooms_section, "aria-labelledby", &p("rooms-title"));
    let rooms_heading: HtmlDivElement = create_el(doc, "div");
    rooms_heading.set_class_name("heading");
    let rooms_title: Element = doc.create_element("h2").unwrap();
    rooms_title.set_id(&p("rooms-title"));
    let room_count_chip: HtmlSpanElement = create_el(doc, "span");
    room_count_chip.set_id(&p("room-count"));
    room_count_chip.set_class_name("chip");
    let _ = rooms_heading.append_child(&rooms_title);
    let _ = rooms_heading.append_child(&room_count_chip);

    let room_empty_el: HtmlParagraphElement = create_el(doc, "p");
    room_empty_el.set_id(&p("room-empty"));
    room_empty_el.set_class_name("hint");

    let room_links_ul: HtmlUListElement = create_el(doc, "ul");
    room_links_ul.set_id(&p("room-links"));
    room_links_ul.set_class_name("rooms");
    room_links_ul.set_hidden(true);

    let room_help_el: HtmlParagraphElement = create_el(doc, "p");
    room_help_el.set_id(&p("room-help"));
    room_help_el.set_class_name("hint");

    let refresh_rooms_btn: HtmlButtonElement = create_el(doc, "button");
    refresh_rooms_btn.set_type("button");
    refresh_rooms_btn.set_id(&p("refresh-rooms"));
    refresh_rooms_btn.set_class_name("text-button");
    refresh_rooms_btn.set_hidden(true);

    let room_limit_el: HtmlParagraphElement = create_el(doc, "p");
    room_limit_el.set_id(&p("room-limit"));
    room_limit_el.set_class_name("hint");
    room_limit_el.set_hidden(true);

    let room_form: HtmlFormElement = create_el(doc, "form");
    room_form.set_id(&p("room-form"));
    set_attr(&room_form, "autocomplete", "off");
    room_form.set_hidden(true);

    let room_label: HtmlLabelElement = create_el(doc, "label");
    set_attr(&room_label, "for", &p("room"));
    let room_select: HtmlSelectElement = create_el(doc, "select");
    room_select.set_id(&p("room"));
    room_select.set_required(true);
    let room_placeholder_opt: HtmlOptionElement = create_el(doc, "option");
    room_placeholder_opt.set_value("");
    room_placeholder_opt.set_selected(true);
    let _ = room_select.append_child(&room_placeholder_opt);

    let chat_label: HtmlLabelElement = create_el(doc, "label");
    set_attr(&chat_label, "for", &p("chat"));
    let chat_input: HtmlInputElement = create_el(doc, "input");
    chat_input.set_id(&p("chat"));
    chat_input.set_type("text");
    set_attr(&chat_input, "inputmode", "url");
    set_attr(&chat_input, "dir", "ltr");
    set_attr(&chat_input, "spellcheck", "false");
    set_attr(&chat_input, "autocapitalize", "off");
    set_attr(&chat_input, "autocorrect", "off");
    set_attr(&chat_input, "autocomplete", "off");
    chat_input.set_max_length(160);
    chat_input.set_required(true);
    chat_input.set_placeholder("https://muse.ai/thread/…");
    set_attr(&chat_input, "aria-describedby", &p("binding-hint"));

    let binding_hint_el: HtmlParagraphElement = create_el(doc, "p");
    binding_hint_el.set_id(&p("binding-hint"));
    binding_hint_el.set_class_name("hint");
    binding_hint_el.set_hidden(true);

    let allow_reply_label: HtmlLabelElement = create_el(doc, "label");
    set_attr(&allow_reply_label, "for", &p("allow-reply"));
    allow_reply_label.set_class_name("choice");
    let allow_reply_input: HtmlInputElement = create_el(doc, "input");
    allow_reply_input.set_id(&p("allow-reply"));
    allow_reply_input.set_type("checkbox");
    let allow_reply_span: HtmlSpanElement = create_el(doc, "span");
    let _ = allow_reply_label.append_child(&allow_reply_input);
    let _ = allow_reply_label.append_child(&allow_reply_span);

    let allow_actions_label: HtmlLabelElement = create_el(doc, "label");
    set_attr(&allow_actions_label, "for", &p("allow-actions"));
    allow_actions_label.set_class_name("choice");
    let allow_actions_input: HtmlInputElement = create_el(doc, "input");
    allow_actions_input.set_id(&p("allow-actions"));
    allow_actions_input.set_type("checkbox");
    let allow_actions_span: HtmlSpanElement = create_el(doc, "span");
    let _ = allow_actions_label.append_child(&allow_actions_input);
    let _ = allow_actions_label.append_child(&allow_actions_span);

    let bind_actions: HtmlDivElement = create_el(doc, "div");
    bind_actions.set_class_name("actions");
    let bind_room_btn: HtmlButtonElement = create_el(doc, "button");
    bind_room_btn.set_id(&p("bind-room"));
    bind_room_btn.set_class_name("primary");
    let _ = bind_actions.append_child(&bind_room_btn);

    let _ = room_form.append_child(&room_label);
    let _ = room_form.append_child(&room_select);
    let _ = room_form.append_child(&chat_label);
    let _ = room_form.append_child(&chat_input);
    let _ = room_form.append_child(&binding_hint_el);
    let _ = room_form.append_child(&allow_reply_label);
    let _ = room_form.append_child(&allow_actions_label);
    let _ = room_form.append_child(&bind_actions);

    let room_handoff_div: HtmlDivElement = create_el(doc, "div");
    room_handoff_div.set_id(&p("room-handoff"));
    room_handoff_div.set_class_name("callout");
    room_handoff_div.set_hidden(true);
    let room_steps_btn: HtmlButtonElement = create_el(doc, "button");
    room_steps_btn.set_type("button");
    room_steps_btn.set_id(&p("room-steps"));
    room_steps_btn.set_class_name("text-button");
    let paste_linked_chat_p: HtmlParagraphElement = create_el(doc, "p");
    let _ = room_handoff_div.append_child(&room_steps_btn);
    let _ = room_handoff_div.append_child(&paste_linked_chat_p);

    let room_feedback_el: HtmlParagraphElement = create_el(doc, "p");
    room_feedback_el.set_id(&p("room-feedback"));
    room_feedback_el.set_class_name("feedback");
    set_attr(&room_feedback_el, "role", "status");
    set_attr(&room_feedback_el, "aria-atomic", "true");
    set_attr(&room_feedback_el, "data-error", "false");

    let _ = rooms_section.append_child(&rooms_heading);
    let _ = rooms_section.append_child(&room_empty_el);
    let _ = rooms_section.append_child(&room_links_ul);
    let _ = rooms_section.append_child(&room_help_el);
    let _ = rooms_section.append_child(&refresh_rooms_btn);
    let _ = rooms_section.append_child(&room_limit_el);
    let _ = rooms_section.append_child(&room_form);
    let _ = rooms_section.append_child(&room_handoff_div);
    let _ = rooms_section.append_child(&room_feedback_el);

    let _ = settings_div.append_child(&conn_section);
    let _ = settings_div.append_child(&rooms_section);
    let _ = root.append_child(&settings_div);

    // Optional standalone confirmation dialog
    let (dialog, dialog_title, dialog_message, dialog_cancel_btn, dialog_confirm_btn) =
        if cfg.mode == PanelMode::Standalone {
            let dlg: HtmlDialogElement = create_el(doc, "dialog");
            dlg.set_id("confirm");
            set_attr(&dlg, "aria-labelledby", "confirm-title");
            set_attr(&dlg, "aria-describedby", "confirm-message");
            let title_el: Element = doc.create_element("h2").unwrap();
            title_el.set_id("confirm-title");
            let msg_el: HtmlParagraphElement = create_el(doc, "p");
            msg_el.set_id("confirm-message");
            let dlg_form: HtmlFormElement = create_el(doc, "form");
            set_attr(&dlg_form, "method", "dialog");
            dlg_form.set_class_name("actions");
            let cancel_btn: HtmlButtonElement = create_el(doc, "button");
            cancel_btn.set_value("cancel");
            let _ = web_sys::HtmlElement::set_autofocus(&cancel_btn, true);
            let confirm_btn: HtmlButtonElement = create_el(doc, "button");
            confirm_btn.set_id("confirm-action");
            confirm_btn.set_value("confirm");
            confirm_btn.set_class_name("danger");
            let _ = dlg_form.append_child(&cancel_btn);
            let _ = dlg_form.append_child(&confirm_btn);
            let _ = dlg.append_child(&title_el);
            let _ = dlg.append_child(&msg_el);
            let _ = dlg.append_child(&dlg_form);
            let _ = root.append_child(&dlg);
            (
                Some(dlg),
                Some(title_el),
                Some(msg_el),
                Some(cancel_btn),
                Some(confirm_btn),
            )
        } else {
            (None, None, None, None, None)
        };

    let auto_refresh = cfg.auto_refresh;
    let dom = PanelDom {
        doc: doc.clone(),
        root: root.clone(),
        reauth_btn: reauth_btn.clone(),
        retry_btn: retry_btn.clone(),
        notice_el,
        settings_div,
        connection_title,
        key_state_chip,
        agent_name_el,
        connector_hint_el,
        legacy_setup_link,
        wake_settings_link,
        key_expiry_el,
        expiry_label_span,
        no_expiry_span,
        expiry_time_el,
        setup_steps_btn: setup_steps_btn.clone(),
        setup_hint_el,
        key_ttl_label,
        key_ttl_select: key_ttl_select.clone(),
        expiry_options,
        issue_key_btn,
        rotate_key_btn,
        revoke_key_btn: revoke_key_btn.clone(),
        handoff_div,
        copy_key_btn: copy_key_btn.clone(),
        protected_form_p,
        key_feedback_el,
        rooms_title,
        room_count_chip,
        room_empty_el,
        room_links_ul,
        room_help_el,
        refresh_rooms_btn: refresh_rooms_btn.clone(),
        room_limit_el,
        room_form: room_form.clone(),
        room_label,
        room_select: room_select.clone(),
        room_placeholder_opt,
        room_options: Vec::new(),
        chat_label,
        chat_input: chat_input.clone(),
        binding_hint_el,
        allow_reply_input: allow_reply_input.clone(),
        allow_reply_span,
        allow_actions_input: allow_actions_input.clone(),
        allow_actions_span,
        bind_room_btn,
        room_handoff_div,
        room_steps_btn: room_steps_btn.clone(),
        paste_linked_chat_p,
        room_feedback_el,
        dialog,
        dialog_title,
        dialog_message,
        dialog_cancel_btn,
        dialog_confirm_btn,
    };

    let inner = Rc::new(RefCell::new(PanelInner {
        cfg,
        auto_wake,
        dom,
        view: None,
        pending: false,
        copying: false,
        fault: String::new(),
        notice: Feedback::default(),
        key_feedback: Feedback::default(),
        room_feedback: Feedback::default(),
        show_key: false,
        room_id: String::new(),
        chat: String::new(),
        ttl: "none".to_string(),
        reply: false,
        actions: false,
        can_copy_room: false,
        generation: 0,
        refresh_when_idle: false,
        fresh_key: String::new(),
        room_handoff: None,
        rendered_links_key: String::new(),
        rendered_select_key: String::new(),
        link_listeners: Vec::new(),
        static_listeners: Vec::new(),
        dialog_close_guard: None,
    }));

    let weak = Rc::downgrade(&inner);
    let mut guards = Vec::new();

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
            let w = w.clone();
            spawn_local(async move { refresh_async(w).await });
        }));
    }
    {
        let w = weak.clone();
        guards.push(ListenerGuard::new(
            setup_steps_btn.into(),
            "click",
            move |_| {
                let Some(rc) = w.upgrade() else {
                    return;
                };
                let (allowed, text) = {
                    let inner = rc.borrow();
                    (
                        issue_allowed(inner.view.as_deref()),
                        connection_steps(inner.cfg.wake_mode.as_deref(), inner.cfg.regular),
                    )
                };
                if allowed {
                    let w = w.clone();
                    spawn_local(async move {
                        copy_async(
                            w,
                            text,
                            FeedbackTarget::Key,
                            "setupInstructionsCopied",
                            false,
                        )
                        .await;
                    });
                }
            },
        ));
    }
    {
        let w = weak.clone();
        guards.push(ListenerGuard::new(key_form.into(), "submit", move |ev| {
            ev.prevent_default();
            let Some(rc) = w.upgrade() else {
                return;
            };
            let submitter_id = ev
                .dyn_ref::<SubmitEvent>()
                .and_then(|se| se.submitter())
                .map(|el| el.id())
                .unwrap_or_default();
            let combined = {
                let inner = rc.borrow();
                inner.auto_wake && submitter_id != inner.p("rotate-key")
            };
            let w = w.clone();
            spawn_local(async move { issue_async(w, combined).await });
        }));
    }
    {
        let w = weak.clone();
        let sel = key_ttl_select;
        guards.push(ListenerGuard::new(
            sel.clone().into(),
            "change",
            move |_| {
                if let Some(rc) = w.upgrade() {
                    let mut inner = rc.borrow_mut();
                    inner.ttl = sel.value();
                    inner.render(&w);
                }
            },
        ));
    }
    {
        let w = weak.clone();
        guards.push(ListenerGuard::new(
            revoke_key_btn.into(),
            "click",
            move |_| {
                let w = w.clone();
                spawn_local(async move { revoke_async(w).await });
            },
        ));
    }
    {
        let w = weak.clone();
        guards.push(ListenerGuard::new(
            copy_key_btn.into(),
            "click",
            move |_| {
                let Some(rc) = w.upgrade() else {
                    return;
                };
                let text = rc.borrow().fresh_key.clone();
                let w = w.clone();
                spawn_local(async move {
                    copy_async(w, text, FeedbackTarget::Key, "serviceKeyCopied", true).await;
                });
            },
        ));
    }
    {
        let w = weak.clone();
        guards.push(ListenerGuard::new(
            refresh_rooms_btn.into(),
            "click",
            move |_| {
                let Some(rc) = w.upgrade() else {
                    return;
                };
                if rc.borrow().fresh_key.is_empty() {
                    let w = w.clone();
                    spawn_local(async move { refresh_async(w).await });
                }
            },
        ));
    }
    {
        let w = weak.clone();
        guards.push(ListenerGuard::new(room_form.into(), "submit", move |ev| {
            ev.prevent_default();
            let w = w.clone();
            spawn_local(async move { bind_async(w).await });
        }));
    }
    {
        let w = weak.clone();
        let sel = room_select;
        guards.push(ListenerGuard::new(
            sel.clone().into(),
            "change",
            move |_| {
                if let Some(rc) = w.upgrade() {
                    let mut inner = rc.borrow_mut();
                    inner.select_room(sel.value());
                    inner.render(&w);
                }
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
                inner.clear_room_handoff();
                inner.offer(FeedbackTarget::Room, String::new(), false);
                inner.render(&w);
            }
        }));
    }
    {
        let w = weak.clone();
        let inp = allow_reply_input;
        guards.push(ListenerGuard::new(inp.clone().into(), "input", move |_| {
            if let Some(rc) = w.upgrade() {
                let mut inner = rc.borrow_mut();
                let next = inp.checked();
                inner.reply = next;
                if !next {
                    inner.actions = false;
                }
                inner.clear_room_handoff();
                inner.offer(FeedbackTarget::Room, String::new(), false);
                inner.render(&w);
            }
        }));
    }
    {
        let w = weak.clone();
        let inp = allow_actions_input;
        guards.push(ListenerGuard::new(inp.clone().into(), "input", move |_| {
            if let Some(rc) = w.upgrade() {
                let mut inner = rc.borrow_mut();
                inner.actions = inp.checked();
                inner.clear_room_handoff();
                inner.offer(FeedbackTarget::Room, String::new(), false);
                inner.render(&w);
            }
        }));
    }
    {
        let w = weak.clone();
        guards.push(ListenerGuard::new(
            room_steps_btn.into(),
            "click",
            move |_| {
                let Some(rc) = w.upgrade() else {
                    return;
                };
                let text = {
                    let inner = rc.borrow();
                    inner
                        .room_handoff
                        .as_ref()
                        .map(|h| room_steps(h, inner.cfg.regular))
                };
                if let Some(text) = text {
                    let w = w.clone();
                    spawn_local(async move {
                        copy_async(
                            w,
                            text,
                            FeedbackTarget::Room,
                            "roomInstructionsCopied",
                            false,
                        )
                        .await;
                    });
                }
            },
        ));
    }

    {
        let mut inner_mut = inner.borrow_mut();
        inner_mut.static_listeners = guards;
        inner_mut.render(&weak);
    }

    let _ = host.append_child(&root);

    if auto_refresh {
        let w = weak;
        spawn_local(async move { refresh_async(w).await });
    }

    MountedPanel { inner, root }
}
