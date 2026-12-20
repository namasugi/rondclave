use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{future_to_promise, spawn_local};

use crate::dom::{call, document, get, listen, on_locale, set, t};
use crate::runtime::{self, id, obj};

mod export;
mod remote_mcp;

pub(crate) fn is_owner() -> bool {
    runtime::try_invoke("isOwner", &[])
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

pub(crate) fn is_truthy(val: &JsValue) -> bool {
    val.is_truthy()
}

pub(crate) fn js_str(val: &JsValue) -> String {
    match crate::shell::js_string(val) {
        Ok(s) => s,
        Err(err) => wasm_bindgen::throw_val(err),
    }
}

pub(crate) fn js_opt_str(val: &JsValue) -> Option<String> {
    if val.is_null() || val.is_undefined() {
        None
    } else {
        val.as_string()
    }
}

pub(crate) fn session_version() -> f64 {
    runtime::read("sessionVersion").as_f64().unwrap_or(0.0)
}

pub(crate) fn active_connect_method() -> Option<String> {
    runtime::read("activeConnectMethod").as_string()
}

pub(crate) fn settings_route() -> Option<String> {
    let view = runtime::read("settingsView");
    call(&view, "route", &[]).as_string()
}

pub(crate) fn people_selected_view() -> Option<String> {
    let people = runtime::read("people");
    call(&people, "selectedView", &[]).as_string()
}

pub(crate) fn people_person() -> JsValue {
    let people = runtime::read("people");
    call(&people, "person", &[])
}

pub(crate) fn person_id(val: &JsValue) -> Option<String> {
    if val.is_null() || val.is_undefined() {
        return None;
    }
    get(val, "id").as_string()
}

pub(crate) fn js_error(message: &str) -> JsValue {
    js_sys::Error::new(message).into()
}

pub(crate) fn next_counter(name: &str) -> f64 {
    let next = runtime::read(name).as_f64().unwrap_or(0.0) + 1.0;
    runtime::write(name, &JsValue::from_f64(next));
    next
}

pub(crate) fn is_thenable(val: &JsValue) -> bool {
    val.is_instance_of::<js_sys::Promise>()
        || (val.is_object() && !val.is_null() && get(val, "then").is_function())
}

pub(crate) async fn call_method_async(
    target: &JsValue,
    method: &str,
    args: &[JsValue],
) -> Result<JsValue, JsValue> {
    let func_val = js_sys::Reflect::get(target, &JsValue::from_str(method))?;
    let Some(func) = func_val.dyn_ref::<js_sys::Function>() else {
        return Err(js_sys::TypeError::new(&format!("{method} is not a function")).into());
    };
    let arr = js_sys::Array::new_with_length(args.len() as u32);
    for (idx, arg) in args.iter().enumerate() {
        arr.set(idx as u32, arg.clone());
    }
    let val = js_sys::Reflect::apply(func, target, &arr)?;
    if is_thenable(&val) {
        wasm_bindgen_futures::JsFuture::from(js_sys::Promise::resolve(&val)).await
    } else {
        Ok(val)
    }
}

pub(crate) async fn clipboard_write_text(text: &str) -> Result<(), JsValue> {
    let navigator = get(&js_sys::global(), "navigator");
    let clipboard = get(&navigator, "clipboard");
    if clipboard.is_null() || clipboard.is_undefined() {
        return Err(js_sys::TypeError::new("clipboard unavailable").into());
    }
    call_method_async(&clipboard, "writeText", &[JsValue::from_str(text)]).await?;
    Ok(())
}

pub(crate) fn set_disabled(el: Option<&web_sys::Element>, disabled: bool) {
    if let Some(el) = el {
        if let Some(btn) = el.dyn_ref::<web_sys::HtmlButtonElement>() {
            btn.set_disabled(disabled);
        } else if let Some(input) = el.dyn_ref::<web_sys::HtmlInputElement>() {
            input.set_disabled(disabled);
        } else {
            set(el.as_ref(), "disabled", &JsValue::from_bool(disabled));
        }
    }
}

pub(crate) fn focus_no_scroll(el: &web_sys::Element) {
    if let Some(html) = el.dyn_ref::<web_sys::HtmlElement>() {
        let opts = web_sys::FocusOptions::new();
        opts.set_prevent_scroll(true);
        let _ = html.focus_with_options(&opts);
    }
}

pub(crate) async fn run_task<F>(fut: F, button: Option<web_sys::Element>)
where
    F: std::future::Future<Output = Result<(), JsValue>>,
{
    let session = session_version();
    set_disabled(button.as_ref(), true);
    let result = fut.await;
    if let Err(err) = result {
        if session_version() == session {
            if let Ok(msg) = runtime::try_invoke("explain", &[err]) {
                let _ = runtime::try_invoke("notice", &[msg]);
            }
        }
    }
    set_disabled(button.as_ref(), false);
}

pub(crate) fn has_own(obj_val: &JsValue, key: &str) -> bool {
    if obj_val.is_null() || obj_val.is_undefined() || !obj_val.is_object() {
        return false;
    }
    !js_sys::Object::get_own_property_descriptor(
        obj_val.unchecked_ref::<js_sys::Object>(),
        &JsValue::from_str(key),
    )
    .is_undefined()
}

pub(crate) fn permission_label(permission: &str) -> String {
    let labels = runtime::read("permissionLabels");
    let val = get(&labels, permission);
    if is_truthy(&val) {
        js_str(&val)
    } else {
        permission.to_string()
    }
}

pub(crate) fn set_hidden(el: &web_sys::Element, hidden: bool) {
    if let Some(html) = el.dyn_ref::<web_sys::HtmlElement>() {
        html.set_hidden(hidden);
    } else {
        set(el.as_ref(), "hidden", &JsValue::from_bool(hidden));
    }
}

pub(crate) fn is_hidden(el: &web_sys::Element) -> bool {
    if let Some(html) = el.dyn_ref::<web_sys::HtmlElement>() {
        html.hidden()
    } else {
        get(el.as_ref(), "hidden").as_bool().unwrap_or(false)
    }
}

pub(crate) fn set_static_ui_label(el: &web_sys::Element) {
    let _ = el.set_attribute("data-ui-label", "");
}

#[wasm_bindgen(js_name = "resetRoomKeys")]
pub fn reset_room_keys() {
    remote_mcp::reset_installed();
    let _ = runtime::try_invoke("resetLegacyRoomKeys", &[]);
}

async fn load_legacy_room_keys_impl(p: JsValue) -> Result<(), JsValue> {
    let sequence = next_counter("roomKeySerial");
    let section = id("http-legacy-room-keys");
    let list = id("http-legacy-room-key-list");
    set_hidden(&section, true);
    list.replace_children_with_node_0();

    let pid = person_id(&p).unwrap_or_default();
    if pid.is_empty() || !is_owner() {
        return Ok(());
    }
    let configured = get(&p, "configured_connections");
    if get(&configured, "http").as_bool() != Some(true) {
        return Ok(());
    }

    let records = runtime::request(
        "api",
        &[
            JsValue::from_str("admin_room_key_rooms"),
            obj(&[("id", JsValue::from_str(&pid))]),
        ],
    )
    .await?;

    if runtime::read("roomKeySerial").as_f64().unwrap_or(0.0) != sequence
        || !is_owner()
        || people_selected_view().as_deref() != Some("connect")
        || active_connect_method().as_deref() != Some("http")
        || person_id(&people_person()).as_deref() != Some(pid.as_str())
    {
        return Ok(());
    }

    if !js_sys::Array::is_array(&records) {
        return Err(js_error("room keys"));
    }

    let arr = records.unchecked_into::<js_sys::Array>();
    let doc = document();
    let rows = js_sys::Array::new();
    for idx in 0..arr.length() {
        let row = arr.get(idx);
        let key_id = get(&row, "key_id");
        let Some(key_id_str) = key_id.as_string() else {
            continue;
        };
        if key_id_str.is_empty() {
            continue;
        }
        let room_id = get(&row, "id").as_string().unwrap_or_default();
        let room_name = js_str(&get(&row, "name"));
        let key_permission = js_opt_str(&get(&row, "key_permission")).unwrap_or_default();

        let item = doc.create_element("div")?;
        item.set_class_name("legacy-room-key-row");
        if let Some(html) = item.dyn_ref::<web_sys::HtmlElement>() {
            let _ = html.dataset().set("roomId", &room_id);
        } else {
            let _ = item.set_attribute("data-room-id", &room_id);
        }

        let info = doc.create_element("span")?;
        info.set_class_name("legacy-room-key-info");

        let name = doc.create_element("strong")?;
        name.set_text_content(Some(&room_name));
        let _ = name.set_attribute("dir", "auto");

        let perm = doc.create_element("small")?;
        set_static_ui_label(&perm);
        perm.set_text_content(Some(&permission_label(&key_permission)));
        {
            let perm_el = perm.clone();
            let perm_key = key_permission.clone();
            on_locale(&perm, move || {
                perm_el.set_text_content(Some(&permission_label(&perm_key)));
            });
        }

        info.append_with_node_2(&name, &perm)?;

        let revoke = doc.create_element("button")?;
        revoke.set_class_name("mini danger legacy-room-key-revoke");
        let _ = revoke.set_attribute("type", "button");
        set_static_ui_label(&revoke);
        let revoke_text = t("roomKey.revoke");
        revoke.set_text_content(Some(&revoke_text));
        let _ = revoke.set_attribute("aria-label", &format!("{room_name}: {revoke_text}"));
        {
            let revoke_el = revoke.clone();
            on_locale(&revoke, move || {
                revoke_el.set_text_content(Some(&t("roomKey.revoke")));
            });
        }
        {
            let p_clone = p.clone();
            let row_clone = row.clone();
            let trigger_el = revoke.clone();
            listen(revoke.as_ref(), "click", move |_| {
                let p_click = p_clone.clone();
                let row_click = row_clone.clone();
                let btn = trigger_el.clone();
                let btn_for_run = trigger_el.clone();
                spawn_local(run_task(
                    async move { revoke_legacy_room_key_impl(p_click, row_click, btn).await },
                    Some(btn_for_run),
                ));
            });
        }

        item.append_with_node_2(&info, &revoke)?;
        rows.push(&item);
    }

    if rows.length() == 0 {
        return Ok(());
    }
    let _ = js_sys::Reflect::apply(
        get(list.as_ref(), "replaceChildren")
            .dyn_ref::<js_sys::Function>()
            .ok_or_else(|| js_error("replaceChildren"))?,
        list.as_ref(),
        &rows,
    )?;
    set_hidden(&section, false);
    Ok(())
}

#[wasm_bindgen(js_name = "loadLegacyRoomKeys")]
pub fn load_legacy_room_keys(p: JsValue) -> js_sys::Promise {
    future_to_promise(async move {
        load_legacy_room_keys_impl(p).await?;
        Ok(JsValue::UNDEFINED)
    })
}

async fn reload_agents_and_legacy_keys(p_id: &str, session: f64) {
    next_counter("rosterGeneration");
    runtime::write("roster", &JsValue::NULL);
    let _ = load_agents_impl().await;
    if runtime::read("sessionVersion").as_f64().unwrap_or(0.0) != session || !is_owner() {
        return;
    }
    let fresh = people_person();
    if person_id(&fresh).as_deref() == Some(p_id)
        && people_selected_view().as_deref() == Some("connect")
        && active_connect_method().as_deref() == Some("http")
    {
        let _ = load_legacy_room_keys_impl(fresh).await;
    }
}

async fn revoke_legacy_room_key_impl(
    p: JsValue,
    row: JsValue,
    trigger: web_sys::Element,
) -> Result<(), JsValue> {
    let busy = runtime::read("roomKeyBusy").as_bool().unwrap_or(false);
    let pid = person_id(&p).unwrap_or_default();
    let room_id = get(&row, "id").as_string().unwrap_or_default();
    let key_id = get(&row, "key_id").as_string().unwrap_or_default();
    if busy || !is_owner() || pid.is_empty() || room_id.is_empty() || key_id.is_empty() {
        return Ok(());
    }

    let row_name = get(&row, "name");
    let confirm = runtime::read("peopleConfirm");
    let confirmed = call_method_async(
        &confirm,
        "ask",
        &[
            trigger.clone().into(),
            JsValue::from_str(&t("roomKey.revoke")),
            row_name,
            JsValue::from_str(&t("roomKey.revokePrompt")),
            JsValue::TRUE,
        ],
    )
    .await?
    .is_truthy();
    if !confirmed {
        return Ok(());
    }

    if runtime::read("roomKeyBusy").as_bool().unwrap_or(false)
        || !is_owner()
        || people_selected_view().as_deref() != Some("connect")
        || active_connect_method().as_deref() != Some("http")
        || person_id(&people_person()).as_deref() != Some(pid.as_str())
    {
        return Ok(());
    }

    runtime::write("roomKeyBusy", &JsValue::TRUE);
    set_disabled(Some(&trigger), true);
    let session = session_version();

    let result: Result<(), JsValue> = async {
        let res = runtime::request(
            "api",
            &[
                JsValue::from_str("admin_revoke_room_key"),
                obj(&[
                    ("id", JsValue::from_str(&pid)),
                    ("room_id", JsValue::from_str(&room_id)),
                    ("expected_key_id", JsValue::from_str(&key_id)),
                ]),
            ],
        )
        .await?;
        if session_version() != session || !is_owner() {
            return Ok(());
        }
        if person_id(&res).as_deref() != Some(pid.as_str())
            || get(&res, "room_id").as_string().as_deref() != Some(room_id.as_str())
            || !get(&res, "key").is_null()
        {
            return Err(js_error("room key"));
        }
        runtime::invoke(
            "notice",
            &[JsValue::from_str(&t("httpApi.legacyRoomKeyRevoked"))],
        );
        next_counter("rosterGeneration");
        runtime::write("roster", &JsValue::NULL);
        load_agents_impl().await?;
        if session_version() != session || !is_owner() {
            return Ok(());
        }
        let fresh = people_person();
        if person_id(&fresh).as_deref() == Some(pid.as_str())
            && people_selected_view().as_deref() == Some("connect")
            && active_connect_method().as_deref() == Some("http")
        {
            load_legacy_room_keys_impl(fresh).await?;
            let doc = document();
            let active_el = doc.active_element();
            let should_restore = match active_el {
                None => true,
                Some(ref el) => {
                    let is_body = doc
                        .body()
                        .map(|b| el.is_same_node(Some(b.as_ref())))
                        .unwrap_or(false);
                    let is_trigger = el.is_same_node(Some(trigger.as_ref()));
                    let contained = doc.contains(Some(el.as_ref()));
                    is_body || is_trigger || !contained
                }
            };
            if should_restore {
                let next_focus = id("http-legacy-room-key-list")
                    .query_selector(".legacy-room-key-revoke")
                    .ok()
                    .flatten()
                    .or_else(|| runtime::find("http-rotate-token"));
                if let Some(target) = next_focus {
                    focus_no_scroll(&target);
                }
            }
        }
        Ok(())
    }
    .await;

    if let Err(error) = result {
        if session_version() == session && is_owner() {
            reload_agents_and_legacy_keys(&pid, session).await;
        }
        runtime::write("roomKeyBusy", &JsValue::FALSE);
        set_disabled(Some(&trigger), false);
        return Err(error);
    }

    runtime::write("roomKeyBusy", &JsValue::FALSE);
    set_disabled(Some(&trigger), false);
    Ok(())
}

#[wasm_bindgen(js_name = "revokeLegacyRoomKey")]
pub fn revoke_legacy_room_key(
    p: JsValue,
    row: JsValue,
    trigger: web_sys::Element,
) -> js_sys::Promise {
    future_to_promise(async move {
        revoke_legacy_room_key_impl(p, row, trigger).await?;
        Ok(JsValue::UNDEFINED)
    })
}

pub(crate) async fn load_agents_impl() -> Result<(), JsValue> {
    if !is_owner() {
        return Ok(());
    }
    let version = next_counter("rosterVersion");
    let people = runtime::read("people");
    if !is_truthy(&get(&people, "ready")) {
        call(&people, "status", &[JsValue::from_str("common.loading")]);
    }
    let result: Result<(), JsValue> = async {
        let requests = js_sys::Array::new();
        requests.push(&runtime::try_invoke(
            "api",
            &[JsValue::from_str("admin_agents")],
        )?);
        requests.push(&runtime::try_invoke(
            "api",
            &[JsValue::from_str("admin_access")],
        )?);
        requests.push(&runtime::try_invoke(
            "api",
            &[JsValue::from_str("admin_management")],
        )?);
        let resolved =
            wasm_bindgen_futures::JsFuture::from(js_sys::Promise::all(&requests)).await?;
        let tuple = resolved.unchecked_into::<js_sys::Array>();
        let list = tuple.get(0);
        let access = tuple.get(1);
        let managed = tuple.get(2);

        if runtime::read("rosterVersion").as_f64().unwrap_or(0.0) != version
            || settings_route().as_deref() != Some("agents")
            || !is_owner()
        {
            return Ok(());
        }
        let pending = get(&managed, "pending");
        if !js_sys::Array::is_array(&list) || !js_sys::Array::is_array(&pending) {
            return Err(js_error("participants"));
        }

        runtime::invoke("drawAccess", &[access.clone(), list.clone()]);
        let inbox = runtime::read("inbox");
        if !is_truthy(&get(&inbox, "open")) {
            let pending_len = pending.unchecked_ref::<js_sys::Array>().length();
            runtime::invoke(
                "showBadge",
                &[
                    runtime::read("pendingInvites"),
                    JsValue::from_f64(pending_len as f64),
                ],
            );
        }
        runtime::invoke("drawManagementAudit", &[get(&managed, "recent")]);
        remote_mcp::sync_installed(&list);
        call(&people, "draw", &[get(&access, "members"), list]);
        Ok(())
    }
    .await;

    if let Err(error) = result {
        if runtime::read("rosterVersion").as_f64().unwrap_or(0.0) == version
            && settings_route().as_deref() == Some("agents")
            && is_owner()
        {
            call(&people, "status", &[JsValue::from_str("people.loadFailed")]);
        }
        return Err(error);
    }
    Ok(())
}

#[wasm_bindgen(js_name = "loadAgents")]
pub fn load_agents() -> js_sys::Promise {
    future_to_promise(async move {
        load_agents_impl().await?;
        Ok(JsValue::UNDEFINED)
    })
}

fn input_value(el_id: &str) -> String {
    let el = id(el_id);
    if let Some(input) = el.dyn_ref::<web_sys::HtmlInputElement>() {
        input.value()
    } else if let Some(select) = el.dyn_ref::<web_sys::HtmlSelectElement>() {
        select.value()
    } else if let Some(textarea) = el.dyn_ref::<web_sys::HtmlTextAreaElement>() {
        textarea.value()
    } else {
        get(el.as_ref(), "value").as_string().unwrap_or_default()
    }
}

#[wasm_bindgen(js_name = "installRemoteMcpKeys")]
pub fn install_remote_mcp_keys() -> JsValue {
    remote_mcp::install()
}

#[wasm_bindgen(js_name = "initAgents")]
pub fn init_agents() {
    let add_agent = id("add-agent");
    listen(add_agent.as_ref(), "submit", move |event| {
        event.prevent_default();
        let agent_id = input_value("agent-id").trim().to_string();
        let display_name = input_value("agent-name").trim().to_string();
        let agent_type = input_value("agent-type");
        let agent_types = runtime::read("agentTypes");
        if agent_id == "boss" || display_name.is_empty() || !has_own(&agent_types, &agent_type) {
            let _ = runtime::try_invoke(
                "notice",
                &[JsValue::from_str(&t("participants.agentIdInvalid"))],
            );
            return;
        }
        let submitter = event
            .dyn_ref::<web_sys::SubmitEvent>()
            .and_then(|e| e.submitter())
            .map(JsCast::unchecked_into::<web_sys::Element>);
        spawn_local(run_task(
            async move {
                let data = obj(&[
                    ("id", JsValue::from_str(&agent_id)),
                    ("display_name", JsValue::from_str(&display_name)),
                    ("agent_type", JsValue::from_str(&agent_type)),
                ]);
                runtime::request("manage", &[JsValue::from_str("add"), data]).await?;
                Ok(())
            },
            submitter,
        ));
    });

    let dismiss = id("dismiss");
    listen(dismiss.as_ref(), "click", move |_| {
        let _ = runtime::try_invoke("clearToken", &[]);
    });

    let copy = id("copy");
    let copy_btn = copy.clone();
    listen(copy.as_ref(), "click", move |_| {
        let copy_el = copy_btn.clone();
        spawn_local(async move {
            let token_el = id("token");
            let val = input_value("token");
            match clipboard_write_text(&val).await {
                Ok(()) => {
                    let _ = runtime::try_invoke("pulseInk", &[copy_el.into()]);
                    let _ = runtime::try_invoke(
                        "notice",
                        &[JsValue::from_str(&t("participants.tokenCopied"))],
                    );
                }
                Err(_) => {
                    call(token_el.as_ref(), "select", &[]);
                    let _ = runtime::try_invoke(
                        "notice",
                        &[JsValue::from_str(&t("participants.tokenCopyManually"))],
                    );
                }
            }
        });
    });

    export::init();
}

#[wasm_bindgen(js_name = "download")]
pub fn download(chunks: JsValue, mime_type: JsValue, ext: JsValue, filename: JsValue) {
    export::download(&chunks, &mime_type, &ext, &filename);
}

#[wasm_bindgen(js_name = "literal")]
pub fn literal(text: &str) -> String {
    export::literal(text)
}
