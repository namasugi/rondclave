use super::{
    append, bool_prop, call_void, clear_children, elem, glyph, num_prop, set_attr, set_bool_attr,
    set_disabled, set_hidden, set_text, str_prop, svg_elem, text_node, tr_from_js,
};
use crate::dom::{call, document, get, listen, set, t, tr, ui};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Element, Event, Node, Text};

struct ReleaseStatusData {
    key: String,
    variables: Option<JsValue>,
}

struct ProviderNodes {
    email: Element,
    verification: Element,
    before: Text,
    name: Element,
    after: Text,
    sep: Text,
    badge: Element,
}

impl ProviderNodes {
    fn create() -> (Element, Self) {
        let wrap = elem("div");
        set_attr(&wrap, "class", "sso-details");

        let email = elem("bdi");
        set_attr(&email, "class", "sso-email");
        set_attr(&email, "dir", "ltr");

        let verification = elem("p");
        set_attr(&verification, "class", "sso-verification");
        let before = text_node("");
        let name = elem("bdi");
        set_attr(&name, "class", "sso-provider-name");
        let after = text_node("");
        let sep = text_node(" · ");
        let badge = elem("span");

        append(&verification, &before);
        append(&verification, &name);
        append(&verification, &after);

        append(&wrap, &email);
        append(&wrap, &verification);

        (
            wrap,
            Self {
                email,
                verification,
                before,
                name,
                after,
                sep,
                badge,
            },
        )
    }

    fn update(&self, identity: &JsValue) {
        let raw_label = get(identity, "provider_label");
        let label = raw_label
            .as_string()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| t("notice.providerUnknown"));

        let email_val = str_prop(identity, "email").filter(|s| !s.is_empty());
        let verified = bool_prop(identity, "email_verified");

        self.email.set_text_content(Some(
            email_val.as_deref().unwrap_or(&t("notice.noEmailShared")),
        ));

        let pattern = t("notice.provider");
        let (part0, part1) = split_once_provider(&pattern);
        set_text(&self.before, part0);
        self.name.set_text_content(Some(&label));
        set_text(&self.after, part1);

        if email_val.is_some() {
            let status_key = match verified {
                Some(true) => "notice.emailVerified",
                Some(false) => "notice.emailUnverified",
                None => "notice.emailVerificationUnknown",
            };
            set_attr(
                &self.badge,
                "class",
                if verified == Some(true) {
                    "confirmed"
                } else {
                    "danger"
                },
            );
            self.badge.set_text_content(Some(&t(status_key)));
            if self.sep.parent_node().is_none() {
                append(&self.verification, &self.sep);
            }
            if self.badge.parent_node().is_none() {
                append(&self.verification, &self.badge);
            }
        } else {
            if let Some(parent) = self.sep.parent_node() {
                let _ = parent.remove_child(&self.sep);
            }
            if let Some(parent) = self.badge.parent_node() {
                let _ = parent.remove_child(&self.badge);
            }
        }
    }
}

fn split_once_provider(pattern: &str) -> (&str, &str) {
    match pattern.split_once("{name}") {
        Some((before, after)) => (before, after),
        None => (pattern, ""),
    }
}

enum MethodNodes {
    Code { label_text: Text, input: Element },
    Sso(ProviderNodes),
}

struct RequestRow {
    invite: Rc<RefCell<JsValue>>,
    is_sso: bool,
    row: Element,
    name_el: Element,
    expiry_el: Element,
    reject_btn: Element,
    approve_btn: Element,
    form: Element,
    method: MethodNodes,
}

impl RequestRow {
    fn create(invite_val: JsValue, decide_cb: Option<js_sys::Function>) -> Self {
        let row = elem("article");
        set_attr(&row, "class", "access-block invite-row");

        let top_row = elem("div");
        set_attr(&top_row, "class", "access-row");

        let note = elem("div");
        set_attr(&note, "class", "invite-note");
        let name_el = elem("strong");
        set_attr(&name_el, "dir", "auto");
        let expiry_el = elem("p");
        append(&note, &name_el);
        append(&note, &expiry_el);

        let reject_btn = elem("button");
        set_attr(&reject_btn, "type", "button");
        set_attr(&reject_btn, "class", "mini danger reject-member");

        append(&top_row, &note);
        append(&top_row, &reject_btn);

        let form = elem("form");
        set_attr(&form, "class", "access-row");

        let sso_val = get(&invite_val, "sso");
        let is_sso = is_truthy_obj(&sso_val);

        let (method, number_opt) = if is_sso {
            let (wrap, nodes) = ProviderNodes::create();
            append(&form, &wrap);
            (MethodNodes::Sso(nodes), None)
        } else {
            let label = elem("label");
            let label_text = text_node("");
            let input = elem("input");
            set_attr(&input, "class", "approval-number");
            set_attr(&input, "inputmode", "numeric");
            set_attr(&input, "autocomplete", "off");
            set_attr(&input, "maxlength", "6");
            set_bool_attr(&input, "required", true);
            set_attr(&input, "pattern", "[0-9]{6}");
            append(&label, &label_text);
            append(&label, &input);
            append(&form, &label);
            let input_clone = input.clone();
            (MethodNodes::Code { label_text, input }, Some(input_clone))
        };

        let approve_btn = elem("button");
        set_attr(&approve_btn, "class", "approve-member primary");
        append(&form, &approve_btn);

        append(&row, &top_row);
        append(&row, &form);

        let invite_rc = Rc::new(RefCell::new(invite_val));

        if let Some(decide) = decide_cb {
            let reject_invite = invite_rc.clone();
            let reject_decide = decide.clone();
            let reject_controls =
                make_controls(&row, number_opt.as_ref(), &approve_btn, &reject_btn);
            listen(reject_btn.as_ref(), "click", move |_event: Event| {
                let invite = reject_invite.borrow().clone();
                call_void(
                    Some(&reject_decide),
                    &[invite, JsValue::FALSE, reject_controls.clone()],
                );
            });

            let approve_invite = invite_rc.clone();
            let approve_controls =
                make_controls(&row, number_opt.as_ref(), &approve_btn, &reject_btn);
            listen(form.as_ref(), "submit", move |event: Event| {
                event.prevent_default();
                let invite = approve_invite.borrow().clone();
                call_void(
                    Some(&decide),
                    &[invite, JsValue::TRUE, approve_controls.clone()],
                );
            });
        }

        let row_obj = Self {
            invite: invite_rc,
            is_sso,
            row,
            name_el,
            expiry_el,
            reject_btn,
            approve_btn,
            form,
            method,
        };
        row_obj.update_dom();
        row_obj
    }

    fn set_invite(&self, invite_val: JsValue) {
        *self.invite.borrow_mut() = invite_val;
        self.update_dom();
    }

    fn update_dom(&self) {
        let invite = self.invite.borrow();
        let display_name = str_prop(&invite, "display_name").unwrap_or_default();
        self.name_el.set_text_content(Some(&display_name));

        let perm_str = str_prop(&invite, "permission").unwrap_or_default();
        let permission = t(if perm_str == "read" {
            "permission.read"
        } else {
            "permission.write"
        });
        let expires_num = num_prop(&invite, "expires").unwrap_or(0.0);
        let date_str = format_expiry(expires_num);
        self.expiry_el.set_text_content(Some(&tr(
            "notice.requestExpiry",
            &[
                ("permission", JsValue::from_str(&permission)),
                ("date", JsValue::from_str(&date_str)),
            ],
        )));

        self.reject_btn.set_text_content(Some(&t("notice.reject")));
        self.approve_btn
            .set_text_content(Some(&t("notice.approve")));

        match &self.method {
            MethodNodes::Code { label_text, input } => {
                set_text(label_text, &t("notice.requestCode"));
                set_attr(input, "placeholder", &t("notice.sixDigits"));
            }
            MethodNodes::Sso(nodes) => {
                let identity = get(&invite, "sso");
                nodes.update(&identity);
            }
        }
        let _ = &self.form;
    }

    fn scrub(&self) {
        if let MethodNodes::Code { input, .. } = &self.method {
            set(input.as_ref(), "value", &JsValue::from_str(""));
        }
    }
}

impl Drop for RequestRow {
    fn drop(&mut self) {
        self.scrub();
    }
}

fn is_truthy_obj(val: &JsValue) -> bool {
    !val.is_undefined() && !val.is_null() && val.is_truthy()
}

fn make_controls(
    row: &Element,
    number: Option<&Element>,
    approve: &Element,
    reject: &Element,
) -> JsValue {
    let obj = js_sys::Object::new();
    let _ = js_sys::Reflect::set(&obj, &JsValue::from_str("row"), row.as_ref());
    if let Some(num) = number {
        let _ = js_sys::Reflect::set(&obj, &JsValue::from_str("number"), num.as_ref());
    }
    let _ = js_sys::Reflect::set(&obj, &JsValue::from_str("approve"), approve.as_ref());
    let _ = js_sys::Reflect::set(&obj, &JsValue::from_str("reject"), reject.as_ref());
    obj.into()
}

fn format_expiry(expires_seconds: f64) -> String {
    let opts = js_sys::Object::new();
    let _ = js_sys::Reflect::set(
        &opts,
        &JsValue::from_str("month"),
        &JsValue::from_str("numeric"),
    );
    let _ = js_sys::Reflect::set(
        &opts,
        &JsValue::from_str("day"),
        &JsValue::from_str("numeric"),
    );
    let _ = js_sys::Reflect::set(
        &opts,
        &JsValue::from_str("hour"),
        &JsValue::from_str("2-digit"),
    );
    let _ = js_sys::Reflect::set(
        &opts,
        &JsValue::from_str("minute"),
        &JsValue::from_str("2-digit"),
    );

    let date = js_sys::Date::new(&JsValue::from_f64(expires_seconds * 1000.0));
    let ui_obj = ui();
    let fmt_val = if get(&ui_obj, "dateTime").is_function() {
        call(&ui_obj, "dateTime", &[opts.into()])
    } else {
        let global = js_sys::global();
        let intl = get(&global, "Intl");
        let ctor = get(&intl, "DateTimeFormat");
        if let Ok(ctor_fn) = ctor.dyn_into::<js_sys::Function>() {
            let lang = document()
                .document_element()
                .and_then(|el| el.get_attribute("lang"))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "en".to_string());
            let args = js_sys::Array::of2(&JsValue::from_str(&lang), &opts.into());
            js_sys::Reflect::construct(&ctor_fn, &args).unwrap_or(JsValue::UNDEFINED)
        } else {
            JsValue::UNDEFINED
        }
    };
    if get(&fmt_val, "format").is_function() {
        call(&fmt_val, "format", &[date.into()])
            .as_string()
            .unwrap_or_default()
    } else {
        String::from(date.to_locale_string("en", &JsValue::UNDEFINED))
    }
}

pub(crate) struct NoticesView {
    decide_cb: Option<js_sys::Function>,
    status_key: String,
    release_version: String,
    release_busy: bool,
    release_status: Option<ReleaseStatusData>,
    rows: HashMap<String, RequestRow>,
    order: Vec<String>,
    title_label: Element,
    refresh_btn: Element,
    close_btn: Element,
    release_section: Element,
    release_title: Element,
    release_value: Element,
    release_apply_btn: Element,
    release_apply_label: Text,
    release_status_el: Element,
    mgmt_title: Element,
    mgmt_token_heading: Element,
    mgmt_token_hint: Element,
    mgmt_token: Element,
    mgmt_copy_btn: Element,
    mgmt_dismiss_btn: Element,
    invite_title: Element,
    inbox_clear_svg: Element,
    inbox_status_el: Element,
    pending_container: Element,
}

impl NoticesView {
    pub(crate) fn mount(host: &Element, decide_cb: Option<js_sys::Function>) -> Self {
        let shade = elem("div");
        set_attr(&shade, "id", "inbox-shade");
        set_attr(&shade, "aria-hidden", "true");

        let card = elem("div");
        set_attr(&card, "id", "inbox-card");

        let grip = elem("div");
        set_attr(&grip, "id", "inbox-grip");
        set_attr(&grip, "class", "grip");

        let title = elem("h2");
        set_attr(&title, "id", "inbox-title");
        let bell = glyph("bell-icon", "icon");
        let title_label = elem("span");
        set_attr(&title_label, "id", "inbox-title-label");
        title_label.set_text_content(Some(&t("notice.title")));
        append(&title, &bell);
        append(&title, &title_label);

        let refresh_btn = elem("button");
        set_attr(&refresh_btn, "id", "refresh-inbox");
        set_attr(&refresh_btn, "class", "plain");
        set_attr(&refresh_btn, "aria-label", &t("notice.refresh"));
        append(&refresh_btn, &glyph("refresh-icon", "icon"));

        let close_btn = elem("button");
        set_attr(&close_btn, "id", "close-inbox");
        set_attr(&close_btn, "class", "plain");
        set_attr(&close_btn, "aria-label", &t("common.close"));
        set_bool_attr(&close_btn, "autofocus", true);
        append(&close_btn, &glyph("close-icon", "icon"));

        append(&grip, &title);
        append(&grip, &refresh_btn);
        append(&grip, &close_btn);

        let scroll = elem("div");
        set_attr(&scroll, "id", "inbox-scroll");

        // Release notice section
        let release_section = elem("section");
        set_attr(&release_section, "id", "release-notice");
        set_attr(&release_section, "class", "release-row");
        set_attr(&release_section, "aria-labelledby", "release-notice-title");
        set_hidden(&release_section, true);

        let release_head = elem("div");
        let release_title = elem("strong");
        set_attr(&release_title, "id", "release-notice-title");
        set_attr(&release_title, "role", "heading");
        set_attr(&release_title, "aria-level", "3");
        release_title.set_text_content(Some(&t("release.title")));
        let release_value = elem("bdi");
        set_attr(&release_value, "id", "noticed-release");
        set_attr(&release_value, "dir", "ltr");
        append(&release_head, &release_title);
        append(&release_head, &release_value);

        let release_apply_btn = elem("button");
        set_attr(&release_apply_btn, "id", "apply-noticed-release");
        set_attr(&release_apply_btn, "type", "button");
        let release_apply_icon = glyph("refresh-icon", "icon");
        let release_apply_label = text_node(&t("release.apply"));
        append(&release_apply_btn, &release_apply_icon);
        append(&release_apply_btn, &release_apply_label);

        let release_status_el = elem("p");
        set_attr(&release_status_el, "id", "noticed-release-status");
        set_attr(&release_status_el, "role", "status");
        set_hidden(&release_status_el, true);

        append(&release_section, &release_head);
        append(&release_section, &release_apply_btn);
        append(&release_section, &release_status_el);

        // Management notices section
        let mgmt_section = elem("section");
        set_attr(&mgmt_section, "id", "management-notices");
        set_attr(&mgmt_section, "class", "access-block");
        set_attr(&mgmt_section, "aria-labelledby", "management-notice-title");
        set_hidden(&mgmt_section, true);

        let mgmt_title = elem("h3");
        set_attr(&mgmt_title, "id", "management-notice-title");
        mgmt_title.set_text_content(Some(&t("aiManagement.requests")));

        let mgmt_status = elem("p");
        set_attr(&mgmt_status, "id", "management-notice-status");
        set_attr(&mgmt_status, "role", "status");
        set_hidden(&mgmt_status, true);

        let mgmt_list = elem("div");
        set_attr(&mgmt_list, "id", "management-request-list");

        let mgmt_issued = elem("div");
        set_attr(&mgmt_issued, "id", "management-issued");
        set_attr(&mgmt_issued, "class", "card");
        set_hidden(&mgmt_issued, true);

        let mgmt_token_heading = elem("h4");
        set_attr(&mgmt_token_heading, "id", "management-token-heading");
        mgmt_token_heading.set_text_content(Some(&t("participants.issuedToken")));

        let mgmt_token_hint = elem("p");
        mgmt_token_hint.set_text_content(Some(&t("participants.tokenHint")));

        let mgmt_token = elem("textarea");
        set_attr(&mgmt_token, "id", "management-token");
        set_attr(&mgmt_token, "aria-label", &t("participants.issuedToken"));
        set_bool_attr(&mgmt_token, "readonly", true);
        set_attr(&mgmt_token, "rows", "3");
        set_attr(&mgmt_token, "spellcheck", "false");
        set_attr(&mgmt_token, "autocomplete", "off");

        let mgmt_row = elem("div");
        set_attr(&mgmt_row, "class", "row");
        let mgmt_copy_btn = elem("button");
        set_attr(&mgmt_copy_btn, "id", "management-copy");
        set_attr(&mgmt_copy_btn, "type", "button");
        mgmt_copy_btn.set_text_content(Some(&t("common.copy")));
        let mgmt_dismiss_btn = elem("button");
        set_attr(&mgmt_dismiss_btn, "id", "management-dismiss");
        set_attr(&mgmt_dismiss_btn, "type", "button");
        mgmt_dismiss_btn.set_text_content(Some(&t("common.close")));
        append(&mgmt_row, &mgmt_copy_btn);
        append(&mgmt_row, &mgmt_dismiss_btn);

        append(&mgmt_issued, &mgmt_token_heading);
        append(&mgmt_issued, &mgmt_token_hint);
        append(&mgmt_issued, &mgmt_token);
        append(&mgmt_issued, &mgmt_row);

        append(&mgmt_section, &mgmt_title);
        append(&mgmt_section, &mgmt_status);
        append(&mgmt_section, &mgmt_list);
        append(&mgmt_section, &mgmt_issued);

        // Join requests
        let invite_title = elem("h3");
        set_attr(&invite_title, "id", "invite-inbox-title");
        set_bool_attr(&invite_title, "data-owner", true);
        invite_title.set_text_content(Some(&t("notice.joinRequests")));

        let inbox_clear_svg = svg_elem("svg");
        set_attr(&inbox_clear_svg, "id", "inbox-clear");
        set_attr(&inbox_clear_svg, "aria-hidden", "true");
        set_attr(&inbox_clear_svg, "viewBox", "0 0 60 40");
        set_attr(&inbox_clear_svg, "fill", "none");
        set_attr(&inbox_clear_svg, "stroke", "currentColor");
        set_attr(&inbox_clear_svg, "stroke-width", "2.2");
        set_attr(&inbox_clear_svg, "stroke-linecap", "round");
        set_attr(&inbox_clear_svg, "stroke-linejoin", "round");
        set_hidden(&inbox_clear_svg, true);
        let path1 = svg_elem("path");
        set_attr(
            &path1,
            "d",
            "M5 24 13 9 20 8M40 8l7 1 7 14M5 24l15-1c2 8 16 8 19 0h15l-1 11-46 1Z",
        );
        let path2 = svg_elem("path");
        set_attr(&path2, "stroke", "var(--accent)");
        set_attr(&path2, "d", "m23 11 5 5L37 4");
        append(&inbox_clear_svg, &path1);
        append(&inbox_clear_svg, &path2);

        let inbox_status_el = elem("p");
        set_attr(&inbox_status_el, "id", "inbox-status");
        set_attr(&inbox_status_el, "role", "status");

        let pending_container = elem("div");
        set_attr(&pending_container, "id", "pending-invites");

        append(&scroll, &release_section);
        append(&scroll, &mgmt_section);
        append(&scroll, &invite_title);
        append(&scroll, &inbox_clear_svg);
        append(&scroll, &inbox_status_el);
        append(&scroll, &pending_container);

        append(&card, &grip);
        append(&card, &scroll);

        append(host, &shade);
        append(host, &card);

        Self {
            decide_cb,
            status_key: String::new(),
            release_version: String::new(),
            release_busy: false,
            release_status: None,
            rows: HashMap::new(),
            order: Vec::new(),
            title_label,
            refresh_btn,
            close_btn,
            release_section,
            release_title,
            release_value,
            release_apply_btn,
            release_apply_label,
            release_status_el,
            mgmt_title,
            mgmt_token_heading,
            mgmt_token_hint,
            mgmt_token,
            mgmt_copy_btn,
            mgmt_dismiss_btn,
            invite_title,
            inbox_clear_svg,
            inbox_status_el,
            pending_container,
        }
    }

    pub(crate) fn set_release(&mut self, version: String, busy: bool) {
        self.release_version = version;
        self.release_busy = busy;
        set_hidden(&self.release_section, self.release_version.is_empty());
        self.release_value
            .set_text_content(Some(&self.release_version));
        set_disabled(&self.release_apply_btn, self.release_busy);
    }

    pub(crate) fn set_release_status(&mut self, next: &JsValue) {
        if next.is_undefined() || next.is_null() || !next.is_object() {
            self.release_status = None;
        } else if let Some(key) = str_prop(next, "key") {
            let vars = get(next, "variables");
            let variables = if vars.is_object() && !vars.is_null() {
                Some(vars)
            } else {
                None
            };
            self.release_status = Some(ReleaseStatusData { key, variables });
        } else {
            self.release_status = None;
        }
        self.render_release_status();
    }

    fn render_release_status(&self) {
        match &self.release_status {
            Some(status) => {
                let msg = tr_from_js(&status.key, status.variables.as_ref());
                self.release_status_el.set_text_content(Some(&msg));
                set_hidden(&self.release_status_el, false);
            }
            None => {
                self.release_status_el.set_text_content(Some(""));
                set_hidden(&self.release_status_el, true);
            }
        }
    }

    pub(crate) fn set_inbox_status(&mut self, next: &str) {
        self.status_key = next.to_string();
        self.render_inbox_status();
    }

    fn render_inbox_status(&self) {
        let msg = if self.status_key.is_empty() {
            String::new()
        } else {
            t(&self.status_key)
        };
        self.inbox_status_el.set_text_content(Some(&msg));
        set_hidden(
            &self.inbox_clear_svg,
            self.status_key != "notice.noRequests",
        );
    }

    pub(crate) fn set_pending(&mut self, requests: &JsValue) {
        let arr = js_sys::Array::from(requests);
        let len = arr.length();
        let mut keep_ids = HashSet::with_capacity(len as usize);
        let mut new_order = Vec::with_capacity(len as usize);
        let mut items = Vec::with_capacity(len as usize);

        for i in 0..len {
            let item = arr.get(i);
            let Some(id) = str_prop(&item, "id") else {
                continue;
            };
            if keep_ids.insert(id.clone()) {
                new_order.push(id.clone());
                items.push((id, item));
            }
        }

        // Remove and scrub rows that are no longer present.
        let removed_ids: Vec<String> = self
            .rows
            .keys()
            .filter(|id| !keep_ids.contains(*id))
            .cloned()
            .collect();
        for id in removed_ids {
            if let Some(row) = self.rows.remove(&id) {
                row.scrub();
                if let Some(parent) = row.row.parent_node() {
                    let _ = parent.remove_child(&row.row);
                }
            }
        }

        // Update existing keyed rows or create new ones, preserving DOM identity
        // and focus for unchanged entries.
        let mut cursor: Option<Node> = self.pending_container.first_child();
        for (id, item) in items {
            let sso_now = is_truthy_obj(&get(&item, "sso"));
            let needs_replace = self
                .rows
                .get(&id)
                .is_some_and(|existing| existing.is_sso != sso_now);
            if needs_replace {
                if let Some(old) = self.rows.remove(&id) {
                    old.scrub();
                    if cursor
                        .as_ref()
                        .is_some_and(|c| c.is_same_node(Some(&old.row)))
                    {
                        cursor = old.row.next_sibling();
                    }
                    if let Some(parent) = old.row.parent_node() {
                        let _ = parent.remove_child(&old.row);
                    }
                }
            }

            let row_node: Node = if let Some(existing) = self.rows.get(&id) {
                existing.set_invite(item);
                existing.row.clone().into()
            } else {
                let row = RequestRow::create(item, self.decide_cb.clone());
                let node: Node = row.row.clone().into();
                self.rows.insert(id, row);
                node
            };

            let already_here = cursor
                .as_ref()
                .is_some_and(|c| c.is_same_node(Some(&row_node)));
            if already_here {
                cursor = row_node.next_sibling();
            } else {
                let _ = self
                    .pending_container
                    .insert_before(&row_node, cursor.as_ref());
            }
        }

        self.order = new_order;
        self.status_key = if self.order.is_empty() {
            "notice.noRequests".to_string()
        } else {
            String::new()
        };
        self.render_inbox_status();
    }

    pub(crate) fn clear_inbox(&mut self) {
        for (_, row) in self.rows.drain() {
            row.scrub();
        }
        self.order.clear();
        clear_children(&self.pending_container);
        self.status_key.clear();
        self.render_inbox_status();
    }

    pub(crate) fn apply_locale(&self) {
        self.title_label.set_text_content(Some(&t("notice.title")));
        set_attr(&self.refresh_btn, "aria-label", &t("notice.refresh"));
        set_attr(&self.close_btn, "aria-label", &t("common.close"));

        self.release_title
            .set_text_content(Some(&t("release.title")));
        set_text(&self.release_apply_label, &t("release.apply"));
        self.render_release_status();

        self.mgmt_title
            .set_text_content(Some(&t("aiManagement.requests")));
        if !self.mgmt_token_heading.has_attribute("data-ui-label") {
            self.mgmt_token_heading
                .set_text_content(Some(&t("participants.issuedToken")));
        }
        self.mgmt_token_hint
            .set_text_content(Some(&t("participants.tokenHint")));
        set_attr(
            &self.mgmt_token,
            "aria-label",
            &t("participants.issuedToken"),
        );
        self.mgmt_copy_btn.set_text_content(Some(&t("common.copy")));
        self.mgmt_dismiss_btn
            .set_text_content(Some(&t("common.close")));

        self.invite_title
            .set_text_content(Some(&t("notice.joinRequests")));
        self.render_inbox_status();

        for id in &self.order {
            if let Some(row) = self.rows.get(id) {
                row.update_dom();
            }
        }
    }

    pub(crate) fn dispose(&mut self) {
        self.clear_inbox();
        self.decide_cb = None;
        self.release_status = None;
    }
}
