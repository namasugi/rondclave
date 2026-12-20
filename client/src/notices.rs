mod inbox;
mod invites;
mod management;
mod updater;

use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{spawn_local, JsFuture};
use web_sys::{
    Element, FocusOptions, HtmlButtonElement, HtmlDialogElement, HtmlElement, HtmlFormElement,
    HtmlInputElement, HtmlSelectElement, HtmlTextAreaElement, ScrollIntoViewOptions,
    ScrollLogicalPosition,
};

use crate::dom::{self, document, get, set, t, tr};
use crate::runtime::{find, id, invoke, read};

thread_local! {
    static UI_LABEL_CB_SYM: js_sys::Symbol = js_sys::Symbol::for_("rondclave.notices.uiLabel.v1");
}

pub(crate) fn is_owner() -> bool {
    invoke("isOwner", &[]).is_truthy()
}

pub(crate) fn is_hex_64(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(crate) fn is_safe_integer(value: &JsValue) -> bool {
    js_sys::Number::is_safe_integer(value)
}

pub(crate) fn is_strict_eq(a: &JsValue, b: &JsValue) -> bool {
    if a.is_undefined() && b.is_undefined() {
        return true;
    }
    if a.is_null() && b.is_null() {
        return true;
    }
    if let (Some(sa), Some(sb)) = (a.as_string(), b.as_string()) {
        return sa == sb;
    }
    if let (Some(na), Some(nb)) = (a.as_f64(), b.as_f64()) {
        return na == nb;
    }
    if let (Some(ba), Some(bb)) = (a.as_bool(), b.as_bool()) {
        return ba == bb;
    }
    js_sys::Object::is(a, b) && !matches!(a.as_f64(), Some(n) if n.is_nan())
}

pub(crate) fn js_string(value: &JsValue) -> String {
    if let Some(s) = value.as_string() {
        return s;
    }
    if value.is_undefined() {
        return "undefined".to_owned();
    }
    if value.is_null() {
        return "null".to_owned();
    }
    if let Some(b) = value.as_bool() {
        return if b { "true" } else { "false" }.to_owned();
    }
    if let Some(n) = value.as_f64() {
        return js_sys::Number::from(n)
            .to_string_with_radix(10)
            .ok()
            .and_then(|s| s.as_string())
            .unwrap_or_default();
    }
    let ctor = get(&js_sys::global(), "String");
    if let Some(func) = ctor.dyn_ref::<js_sys::Function>() {
        if let Ok(res) = func.call1(&JsValue::UNDEFINED, value) {
            if let Some(s) = res.as_string() {
                return s;
            }
        }
    }
    String::new()
}

pub(crate) fn js_slice_prefix(value: &JsValue, end: u32) -> String {
    let s = js_string(value);
    let js_s = js_sys::JsString::from(s.as_str());
    js_s.slice(0, end).into()
}

pub(crate) fn js_error(message: &str) -> JsValue {
    js_sys::Error::new(message).into()
}

pub(crate) fn js_type_error(message: &str) -> JsValue {
    js_sys::TypeError::new(message).into()
}

pub(crate) fn err_code(err: &JsValue) -> Option<String> {
    get(err, "code").as_string()
}

pub(crate) fn err_status_truthy(err: &JsValue) -> bool {
    get(err, "status").is_truthy()
}

pub(crate) fn session_version() -> JsValue {
    read("sessionVersion")
}

pub(crate) fn settings_route() -> Option<String> {
    dom::call(&read("settingsView"), "route", &[]).as_string()
}

pub(crate) fn dialog_open(el: &Element) -> bool {
    el.dyn_ref::<HtmlDialogElement>()
        .map(|d| d.open())
        .unwrap_or_else(|| get(el.as_ref(), "open").is_truthy())
}

pub(crate) fn inbox_open() -> bool {
    dialog_open(read("inbox").unchecked_ref())
}

pub(crate) fn inbox_closing() -> bool {
    get(&read("inboxMotion"), "closing").is_truthy()
}

pub(crate) fn document_hidden() -> bool {
    document().hidden()
}

pub(crate) fn offset_height(el: &Element) -> f64 {
    el.dyn_ref::<HtmlElement>()
        .map(|h| h.offset_height() as f64)
        .unwrap_or_else(|| get(el.as_ref(), "offsetHeight").as_f64().unwrap_or(0.0))
}

pub(crate) fn set_hidden(el: &Element, hidden: bool) {
    if let Some(html) = el.dyn_ref::<HtmlElement>() {
        html.set_hidden(hidden);
    } else {
        set(el.as_ref(), "hidden", &JsValue::from_bool(hidden));
    }
}

pub(crate) fn is_hidden(el: &Element) -> bool {
    el.dyn_ref::<HtmlElement>()
        .map(|h| h.hidden())
        .unwrap_or_else(|| get(el.as_ref(), "hidden").is_truthy())
}

pub(crate) fn set_disabled(el: &Element, disabled: bool) {
    if let Some(btn) = el.dyn_ref::<HtmlButtonElement>() {
        btn.set_disabled(disabled);
    } else if let Some(input) = el.dyn_ref::<HtmlInputElement>() {
        input.set_disabled(disabled);
    } else if let Some(select) = el.dyn_ref::<HtmlSelectElement>() {
        select.set_disabled(disabled);
    } else {
        set(el.as_ref(), "disabled", &JsValue::from_bool(disabled));
    }
}

pub(crate) fn is_disabled(el: &Element) -> bool {
    if let Some(btn) = el.dyn_ref::<HtmlButtonElement>() {
        btn.disabled()
    } else if let Some(input) = el.dyn_ref::<HtmlInputElement>() {
        input.disabled()
    } else {
        get(el.as_ref(), "disabled").is_truthy()
    }
}

pub(crate) fn set_readonly(el: &Element, readonly: bool) {
    if let Some(input) = el.dyn_ref::<HtmlInputElement>() {
        input.set_read_only(readonly);
    } else {
        set(el.as_ref(), "readOnly", &JsValue::from_bool(readonly));
    }
}

pub(crate) fn input_value(el: &Element) -> String {
    if let Some(input) = el.dyn_ref::<HtmlInputElement>() {
        input.value()
    } else if let Some(textarea) = el.dyn_ref::<HtmlTextAreaElement>() {
        textarea.value()
    } else if let Some(select) = el.dyn_ref::<HtmlSelectElement>() {
        select.value()
    } else {
        get(el.as_ref(), "value").as_string().unwrap_or_default()
    }
}

pub(crate) fn set_input_value(el: &Element, value: &str) {
    if let Some(input) = el.dyn_ref::<HtmlInputElement>() {
        input.set_value(value);
    } else if let Some(textarea) = el.dyn_ref::<HtmlTextAreaElement>() {
        textarea.set_value(value);
    } else if let Some(select) = el.dyn_ref::<HtmlSelectElement>() {
        select.set_value(value);
    } else {
        set(el.as_ref(), "value", &JsValue::from_str(value));
    }
}

pub(crate) fn select_input(el: &Element) {
    if let Some(input) = el.dyn_ref::<HtmlInputElement>() {
        input.select();
    } else {
        dom::call(el.as_ref(), "select", &[]);
    }
}

pub(crate) fn reset_form(el: &Element) {
    if let Some(form) = el.dyn_ref::<HtmlFormElement>() {
        form.reset();
    } else {
        dom::call(el.as_ref(), "reset", &[]);
    }
}

pub(crate) fn focus_no_scroll(el: &Element) {
    let opts = FocusOptions::new();
    opts.set_prevent_scroll(true);
    if let Some(html) = el.dyn_ref::<HtmlElement>() {
        let _ = html.focus_with_options(&opts);
    } else {
        dom::call(el.as_ref(), "focus", &[opts.into()]);
    }
}

pub(crate) fn scroll_into_view_nearest(el: &Element) {
    let opts = ScrollIntoViewOptions::new();
    opts.set_block(ScrollLogicalPosition::Nearest);
    el.scroll_into_view_with_scroll_into_view_options(&opts);
}

pub(crate) fn el(tag: &str, cls: &str, text: Option<&str>) -> Element {
    let node = document()
        .create_element(tag)
        .expect("createElement should succeed");
    if !cls.is_empty() {
        node.set_class_name(cls);
    }
    if let Some(s) = text {
        node.set_text_content(Some(s));
    }
    node
}

pub(crate) fn action_button(
    label: &str,
    cls: &str,
    mut handler: impl FnMut(Element) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), JsValue>>>>
        + 'static,
) -> Element {
    let btn = el("button", cls, Some(label));
    if let Some(html_btn) = btn.dyn_ref::<HtmlButtonElement>() {
        html_btn.set_type("button");
    }
    dom::listen(btn.unchecked_ref(), "click", move |event| {
        let Some(target) = event
            .current_target()
            .and_then(|t| t.dyn_into::<Element>().ok())
        else {
            return;
        };
        let fut = handler(target.clone());
        run_future(fut, Some(target));
    });
    btn
}

pub(crate) fn clear_ui_label(node: &Element) {
    UI_LABEL_CB_SYM.with(|sym| {
        let _ = js_sys::Reflect::set(node.as_ref(), sym.as_ref(), &JsValue::UNDEFINED);
    });
    invoke("setUiLabel", &[node.clone().into()]);
}

pub(crate) fn set_ui_label(node: &Element, mut message: impl FnMut() -> String + 'static) {
    let closure = Closure::wrap(
        Box::new(move || JsValue::from_str(&message())) as Box<dyn FnMut() -> JsValue>
    );
    let cb = closure.into_js_value();
    UI_LABEL_CB_SYM.with(|sym| {
        let _ = js_sys::Reflect::set(node.as_ref(), sym.as_ref(), &cb);
    });
    invoke("setUiLabel", &[node.clone().into(), cb]);
}

pub(crate) fn set_form_ink_confirm(node: &Element, key: &'static str) {
    let closure =
        Closure::wrap(Box::new(move || JsValue::from_str(&t(key))) as Box<dyn FnMut() -> JsValue>);
    let cb = closure.into_js_value();
    UI_LABEL_CB_SYM.with(|sym| {
        let _ = js_sys::Reflect::set(node.as_ref(), sym.as_ref(), &cb);
    });
    invoke(
        "setFormInk",
        &[node.clone().into(), cb, JsValue::from_str("confirm")],
    );
}

pub(crate) fn permission_label(permission: &JsValue) -> JsValue {
    let Some(key) = permission.as_string() else {
        return JsValue::UNDEFINED;
    };
    get(&read("permissionLabels"), &key)
}

pub(crate) fn time_label(seconds: &JsValue) -> JsValue {
    invoke("timeLabel", std::slice::from_ref(seconds))
}

pub(crate) fn stamp_format(seconds: &JsValue) -> JsValue {
    let ms = seconds.as_f64().unwrap_or(f64::NAN) * 1000.0;
    let date = js_sys::Date::new(&JsValue::from_f64(ms));
    dom::call(&read("stamp"), "format", &[date.into()])
}

pub(crate) fn css_escape(value: &str) -> String {
    let css = get(&js_sys::global(), "CSS");
    dom::call(&css, "escape", &[JsValue::from_str(value)])
        .as_string()
        .unwrap_or_else(|| value.to_owned())
}

pub(crate) fn start_clipboard_write(text: &str) -> Option<js_sys::Promise> {
    let window = web_sys::window()?;
    let navigator: JsValue = window.navigator().into();
    let clipboard = get(&navigator, "clipboard");
    if !clipboard.is_truthy() {
        return None;
    }
    promise_call_method(&clipboard, "writeText", &[JsValue::from_str(text)]).ok()
}

pub(crate) async fn clipboard_write_text(text: &str) -> Result<(), JsValue> {
    let promise = start_clipboard_write(text).ok_or_else(|| js_error("clipboard"))?;
    JsFuture::from(promise).await.map(|_| ())
}

pub(crate) fn run_future(
    fut: impl std::future::Future<Output = Result<(), JsValue>> + 'static,
    button: Option<Element>,
) {
    let session = session_version();
    if let Some(ref b) = button {
        set_disabled(b, true);
    }
    spawn_local(async move {
        if let Err(err) = fut.await {
            if is_strict_eq(&session_version(), &session) {
                let msg = invoke("explain", &[err]);
                invoke("notice", &[msg]);
            }
        }
        if let Some(ref b) = button {
            set_disabled(b, false);
        }
    });
}

pub(crate) fn promise_call_method(
    obj: &JsValue,
    name: &str,
    args: &[JsValue],
) -> Result<js_sys::Promise, JsValue> {
    let func_val = js_sys::Reflect::get(obj, &JsValue::from_str(name))?;
    let Some(func) = func_val.dyn_ref::<js_sys::Function>() else {
        return Err(js_type_error(&format!("{name} is not a function")));
    };
    let arr = js_sys::Array::new_with_length(args.len() as u32);
    for (idx, arg) in args.iter().enumerate() {
        arr.set(idx as u32, arg.clone());
    }
    let val = js_sys::Reflect::apply(func, obj, &arr)?;
    Ok(js_sys::Promise::resolve(&val))
}

pub(crate) async fn api_call(method: &str, payload: Option<JsValue>) -> Result<JsValue, JsValue> {
    match payload {
        Some(body) => crate::runtime::request("api", &[JsValue::from_str(method), body]).await,
        None => crate::runtime::request("api", &[JsValue::from_str(method)]).await,
    }
}

pub(crate) fn confirm_dialog(message: &str) -> bool {
    let func_val = read("confirm");
    if let Some(func) = func_val.dyn_ref::<js_sys::Function>() {
        return func
            .call1(&JsValue::UNDEFINED, &JsValue::from_str(message))
            .map(|v| v.is_truthy())
            .unwrap_or(false);
    }
    web_sys::window()
        .and_then(|w| w.confirm_with_message(message).ok())
        .unwrap_or(false)
}

pub(crate) fn notice_text(text: &str) {
    invoke("notice", &[JsValue::from_str(text)]);
}

pub(crate) fn t_or_arg(key: &str, args: &[(&str, JsValue)]) -> String {
    if args.is_empty() {
        t(key)
    } else {
        tr(key, args)
    }
}

#[wasm_bindgen(js_name = "initNotices")]
pub fn init_notices() {
    invites::wire_invite_controls();
    inbox::wire_inbox_controls();
    management::wire_management_controls();
}

#[wasm_bindgen(js_name = "clearInvite")]
pub fn clear_invite() {
    invites::clear_invite();
}

#[wasm_bindgen(js_name = "clearAccess")]
pub fn clear_access() {
    invites::clear_access();
}

#[wasm_bindgen(js_name = "inviteInfo")]
pub fn invite_info(invite: JsValue, title: JsValue) -> Element {
    invites::invite_info(&invite, &title)
}

#[wasm_bindgen(js_name = "issuedLink")]
pub fn issued_link(invite: JsValue) -> Element {
    invites::issued_link(invite)
}

#[wasm_bindgen(js_name = "openInbox")]
pub fn open_inbox(event: JsValue) {
    inbox::open_inbox(&event);
}

#[wasm_bindgen(js_name = "closeInbox")]
pub fn close_inbox() {
    inbox::close_inbox();
}

#[wasm_bindgen(js_name = "showBadge")]
pub fn show_badge(count: JsValue, management: JsValue) {
    inbox::show_badge(&count, &management);
}

#[wasm_bindgen(js_name = "drawBadge")]
pub fn draw_badge() {
    inbox::draw_badge();
}

#[wasm_bindgen(js_name = "installAppUpdater")]
pub fn install_app_updater() -> JsValue {
    updater::install_app_updater()
}

#[wasm_bindgen(js_name = "clearInbox")]
pub fn clear_inbox() {
    inbox::clear_inbox();
}

#[wasm_bindgen(js_name = "updateInbox")]
pub fn update_inbox() {
    inbox::update_inbox();
}

#[wasm_bindgen(js_name = "managementStatus")]
pub fn management_status(key: JsValue) {
    management::management_status(key);
}

#[wasm_bindgen(js_name = "clearManagementToken")]
pub fn clear_management_token() {
    management::clear_management_token();
}

#[wasm_bindgen(js_name = "drawManagementRequests")]
pub fn draw_management_requests() {
    management::draw_management_requests();
}

#[wasm_bindgen(js_name = "decideManagementRequest")]
pub fn decide_management_request(request: JsValue, approve: bool) -> js_sys::Promise {
    management::decide_management_request(request, approve)
}

#[wasm_bindgen(js_name = "managementToggle")]
pub fn management_toggle(id: JsValue, enabled: bool) -> Element {
    management::management_toggle(id, enabled)
}

#[wasm_bindgen(js_name = "drawManagementAudit")]
pub fn draw_management_audit(recent: JsValue) {
    management::draw_management_audit(&recent);
}

#[wasm_bindgen(js_name = "knownMethod")]
pub fn known_method(invite: JsValue) -> bool {
    inbox::known_method(&invite)
}

#[wasm_bindgen(js_name = "loadInbox")]
pub fn load_inbox() -> js_sys::Promise {
    inbox::load_inbox()
}

#[wasm_bindgen(js_name = "decideRequest")]
pub fn decide_request(invite: JsValue, accept: bool, controls: JsValue) -> js_sys::Promise {
    inbox::decide_request(invite, accept, &controls)
}

pub(crate) fn app_update_available() -> bool {
    updater::available()
}

pub(crate) fn replace_children_empty(el_id: &str) {
    if let Some(node) = find(el_id) {
        node.set_text_content(None);
    }
}

pub(crate) fn element_by_id(el_id: &str) -> Element {
    id(el_id)
}
