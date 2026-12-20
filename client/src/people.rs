mod access;
mod inbox;
mod profile;
mod util;

use std::cell::RefCell;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

use crate::dom::{self, call, get};
use crate::runtime;

use util::*;

struct ConfirmCurrent {
    resolve: js_sys::Function,
    trigger: Option<web_sys::Element>,
    session: JsValue,
    page: JsValue,
}

struct PeopleConfirm {
    box_obj: JsValue,
    current: Option<ConfirmCurrent>,
}

thread_local! {
    static CONFIRM: RefCell<Option<PeopleConfirm>> = const { RefCell::new(None) };
}

fn confirm_same_page(session: &JsValue, page: &JsValue) -> bool {
    is_owner()
        && strict_eq(session, &runtime::read("sessionVersion"))
        && strict_eq(page, &runtime::read("pageVersion"))
}

fn confirm_finish(answer: bool, restore: bool) {
    let old = CONFIRM.with(|cell| {
        let mut guard = cell.borrow_mut();
        let state = guard.as_mut()?;
        let old = state.current.take();
        let box_obj = state.box_obj.clone();
        drop(guard);
        call(&box_obj, "close", &[]);
        old
    });
    let Some(old) = old else {
        return;
    };
    let same = confirm_same_page(&old.session, &old.page);
    let focus = dom::document().active_element();
    let _ = old
        .resolve
        .call1(&JsValue::UNDEFINED, &JsValue::from_bool(answer && same));
    if restore && same {
        let session = old.session;
        let page = old.page;
        let trigger = old.trigger;
        let cb = Closure::once_into_js(move || {
            let still_idle = CONFIRM.with(|cell| {
                cell.borrow()
                    .as_ref()
                    .map(|s| s.current.is_none())
                    .unwrap_or(true)
            });
            if !still_idle || !confirm_same_page(&session, &page) {
                return;
            }
            let now_focus = dom::document().active_element();
            if now_focus != focus {
                return;
            }
            if let Some(el) = trigger.as_ref() {
                let has_rects = el.get_client_rects().length() > 0;
                if has_rects && !get_prop_bool(el, "disabled") {
                    focus_no_scroll(el);
                }
            }
        });
        if let Some(win) = web_sys::window() {
            let _ = win.request_animation_frame(cb.unchecked_ref());
        }
    }
}

fn confirm_cancel() {
    let box_obj = CONFIRM.with(|cell| cell.borrow().as_ref().map(|s| s.box_obj.clone()));
    if let Some(box_obj) = box_obj {
        let done = Closure::once_into_js(|| confirm_finish(false, true));
        call(&box_obj, "dismiss", &[done]);
    }
}

fn confirm_reset() {
    confirm_finish(false, false);
}

fn confirm_ask_promise(
    trigger: JsValue,
    label: String,
    subject: String,
    warning: String,
    danger: bool,
) -> js_sys::Promise {
    let can_open = CONFIRM.with(|cell| {
        let guard = cell.borrow();
        match guard.as_ref() {
            Some(state) => state.current.is_none(),
            None => false,
        }
    });
    if !can_open || !is_owner() || settings_view_route() != "agents" {
        return js_sys::Promise::resolve(&JsValue::FALSE);
    }
    let trigger_el = trigger.dyn_into::<web_sys::Element>().ok();
    js_sys::Promise::new(&mut |resolve, _reject| {
        let box_obj = CONFIRM.with(|cell| {
            let mut guard = cell.borrow_mut();
            let state = guard.as_mut().expect("peopleConfirm initialized");
            state.current = Some(ConfirmCurrent {
                resolve,
                trigger: trigger_el.clone(),
                session: runtime::read("sessionVersion"),
                page: runtime::read("pageVersion"),
            });
            state.box_obj.clone()
        });
        set_text(&runtime::id("people-confirm-title"), &label);
        let dialog: web_sys::Element = get(&box_obj, "dialog").unchecked_into();
        let _ = dialog.class_list().toggle_with_force("people-risk", danger);
        let back = make_button(&dom::t("common.cancel"), "quiet", confirm_cancel);
        let box_commit = box_obj.clone();
        let commit = make_button(
            &label,
            if danger { "delete-commit" } else { "primary" },
            move || {
                if !get_bool(&box_commit, "closing") {
                    confirm_finish(true, true);
                }
            },
        );
        let panel: web_sys::Element = get(&box_obj, "panel").unchecked_into();
        replace_children(&panel, &[back.clone().into(), commit.into()]);
        let origin = trigger_el
            .as_ref()
            .map(|el| call(el.as_ref(), "getBoundingClientRect", &[]))
            .unwrap_or(JsValue::UNDEFINED);
        call(
            &box_obj,
            "show",
            &[
                JsValue::from_str(&subject),
                JsValue::from_str(&warning),
                back.into(),
                origin,
            ],
        );
    })
}

pub async fn confirm_ask(
    trigger: Option<&JsValue>,
    label: &str,
    subject: &str,
    warning: &str,
    danger: bool,
) -> bool {
    let trig = trigger.cloned().unwrap_or(JsValue::UNDEFINED);
    let promise = confirm_ask_promise(
        trig,
        label.to_string(),
        subject.to_string(),
        warning.to_string(),
        danger,
    );
    wasm_bindgen_futures::JsFuture::from(promise)
        .await
        .ok()
        .map(|v| is_truthy(&v))
        .unwrap_or(false)
}

#[wasm_bindgen(js_name = initPeople)]
pub fn init_people() -> JsValue {
    let box_obj = runtime::invoke(
        "deletionConfirmation",
        &[JsValue::from_str("people-confirm"), JsValue::from_str("")],
    );
    let dialog: web_sys::Element = get(&box_obj, "dialog").unchecked_into();
    let _ = dialog.class_list().add_1("people-confirm");
    if let Some(header) = runtime::id("people-confirm-title").parent_element() {
        if let Ok(Some(svg)) = header.query_selector("svg") {
            let lock_icon = runtime::invoke("icon", &[JsValue::from_str("lock-icon")]);
            call(svg.as_ref(), "replaceWith", &[lock_icon]);
        }
    }
    CONFIRM.with(|cell| {
        *cell.borrow_mut() = Some(PeopleConfirm {
            box_obj: box_obj.clone(),
            current: None,
        });
    });
    let cancel_cb = Closure::wrap(Box::new(confirm_cancel) as Box<dyn FnMut()>).into_js_value();
    runtime::invoke("bindLayer", &[dialog.into(), cancel_cb]);

    dom::listen(dom::document().as_ref(), "visibilitychange", |_| {
        if is_document_hidden() {
            confirm_reset();
        }
    });

    inbox::bind_webhook_controls();
    inbox::bind_inbox_controls();
    access::bind_grant_controls();

    let reset_fn = Closure::wrap(Box::new(confirm_reset) as Box<dyn FnMut()>).into_js_value();
    let ask_fn = Closure::wrap(Box::new(
        |trigger: JsValue, label: JsValue, subject: JsValue, warning: JsValue, danger: JsValue| {
            confirm_ask_promise(
                trigger,
                as_js_string(&label),
                as_js_string(&subject),
                as_js_string(&warning),
                is_truthy(&danger),
            )
        },
    )
        as Box<dyn FnMut(JsValue, JsValue, JsValue, JsValue, JsValue) -> js_sys::Promise>)
    .into_js_value();

    runtime::obj(&[("reset", reset_fn), ("ask", ask_fn)])
}

#[wasm_bindgen(js_name = participantName)]
pub fn participant_name_js(p: JsValue) -> String {
    profile::participant_name(&p)
}

#[wasm_bindgen(js_name = paintPeopleProfile)]
pub fn paint_people_profile_js(p: JsValue, compact: JsValue) -> JsValue {
    profile::paint_people_profile(&p, is_truthy(&compact))
}

#[wasm_bindgen(js_name = detail)]
pub fn detail_js(p: JsValue) {
    profile::detail(&p);
}

#[wasm_bindgen(js_name = hasActiveHostBinding)]
pub fn has_active_host_binding_js(p: JsValue) -> bool {
    profile::has_active_host_binding(&p)
}

#[wasm_bindgen(js_name = applyDeletedAgent)]
pub fn apply_deleted_agent_js(agent_id: JsValue) {
    profile::apply_deleted_agent(&agent_id);
}

#[wasm_bindgen(js_name = deleteAgent)]
pub fn delete_agent_js(p: JsValue, trigger: JsValue) -> js_sys::Promise {
    let trig = trigger.dyn_into::<web_sys::Element>().ok();
    wasm_bindgen_futures::future_to_promise(async move {
        profile::delete_agent_inner(p, trig).await?;
        Ok(JsValue::UNDEFINED)
    })
}

#[wasm_bindgen(js_name = rotateAgentButton)]
pub fn rotate_agent_button_js(p: JsValue) -> JsValue {
    profile::rotate_agent_button(&p).into()
}

#[wasm_bindgen(js_name = localTokenAction)]
pub fn local_token_action_js(p: JsValue) {
    profile::local_token_action(&p);
}

#[wasm_bindgen(js_name = changeAgent)]
pub fn change_agent_js(p: JsValue, op: JsValue, trigger: JsValue) -> js_sys::Promise {
    let trig = trigger.dyn_into::<web_sys::Element>().ok();
    let op_str = as_js_string(&op);
    wasm_bindgen_futures::future_to_promise(async move {
        profile::change_agent_inner(p, op_str, trig).await?;
        Ok(JsValue::UNDEFINED)
    })
}

#[wasm_bindgen(js_name = changeMember)]
pub fn change_member_js(p: JsValue, permission: JsValue, trigger: JsValue) -> js_sys::Promise {
    let trig = trigger.dyn_into::<web_sys::Element>().ok();
    let perm_str = as_js_string(&permission);
    wasm_bindgen_futures::future_to_promise(async move {
        profile::change_member_inner(p, perm_str, trig).await?;
        Ok(JsValue::UNDEFINED)
    })
}

#[wasm_bindgen(js_name = delegatedPermission)]
pub fn delegated_permission_js(p: JsValue) {
    profile::delegated_permission(&p);
}

#[wasm_bindgen(js_name = defaultPermission)]
pub fn default_permission_js(p: JsValue) {
    profile::default_permission(&p);
}

#[wasm_bindgen(js_name = drawAccess)]
pub fn draw_access_js(access: JsValue, agents: JsValue) -> Result<(), JsValue> {
    access::draw_access(&access, &agents)
}

#[wasm_bindgen(js_name = clearWebhookSecret)]
pub fn clear_webhook_secret_js() {
    inbox::clear_webhook_secret();
}

#[wasm_bindgen(js_name = clearWebhookEditor)]
pub fn clear_webhook_editor_js() {
    inbox::clear_webhook_editor();
}

#[wasm_bindgen(js_name = webhookStatus)]
pub fn webhook_status_js(key: JsValue, vars: JsValue) {
    inbox::webhook_status(as_js_string(&key), vars);
}

#[wasm_bindgen(js_name = paintWebhook)]
pub fn paint_webhook_js(value: JsValue) {
    inbox::paint_webhook(&value);
}

#[wasm_bindgen(js_name = updateWebhook)]
pub fn update_webhook_js(action: JsValue) -> js_sys::Promise {
    let act = as_js_string(&action);
    wasm_bindgen_futures::future_to_promise(async move {
        inbox::update_webhook_inner(act).await?;
        Ok(JsValue::UNDEFINED)
    })
}

#[wasm_bindgen(js_name = clearAgentInbox)]
pub fn clear_agent_inbox_js() {
    inbox::clear_agent_inbox();
}

#[wasm_bindgen(js_name = drawInboxAgents)]
pub fn draw_inbox_agents_js(roster: JsValue) {
    inbox::draw_inbox_agents(&roster);
}

#[wasm_bindgen(js_name = showAgentInbox)]
pub fn show_agent_inbox_js(data: JsValue) -> Result<(), JsValue> {
    inbox::show_agent_inbox(&data)
}

#[wasm_bindgen(js_name = requestAgentInbox)]
pub fn request_agent_inbox_js(changes: JsValue, refresh: JsValue) -> js_sys::Promise {
    let do_refresh = is_truthy(&refresh);
    wasm_bindgen_futures::future_to_promise(async move {
        inbox::request_agent_inbox_inner(changes, do_refresh).await?;
        Ok(JsValue::UNDEFINED)
    })
}

#[wasm_bindgen(js_name = sameSubscription)]
pub fn same_subscription_js(a: JsValue, b: JsValue) -> bool {
    inbox::same_subscription(&a, &b)
}

#[wasm_bindgen(js_name = editAgentInbox)]
pub fn edit_agent_inbox_js() -> JsValue {
    inbox::edit_agent_inbox()
}

#[wasm_bindgen(js_name = updateGrant)]
pub fn update_grant_js(event: JsValue) -> JsValue {
    access::update_grant(&event)
}
