use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{future_to_promise, JsFuture};
use web_sys::{
    Event, EventInit, HtmlDialogElement, RequestCache, RequestCredentials, RequestInit, Response,
    Storage,
};

use crate::dom::{call, get, listen, set, t};
use crate::runtime::{invoke, obj, read, request, try_invoke};

use super::{
    assign_obj, call_method_async, call_method_try, doc, err_status, id_el, is_checked,
    is_disabled, is_nullish, is_owner, is_strict_true, is_truthy, push_sw_url, run_async, same_js,
    same_session, set_checked, set_disabled, set_hidden, set_onclick, set_prop_handler,
    settings_route, window, LabelCb,
};

const STORAGE_KEY: &str = "rclv:web-push-device:v1";
const CATEGORIES: [&str; 4] = ["mentions", "replies", "posts", "approvals"];

#[derive(Clone, Debug, PartialEq, Eq)]
struct Installation {
    account: String,
    device: String,
}

struct Prepared {
    sw: JsValue,
    application_server_key: js_sys::Uint8Array,
}

struct TableState {
    view: JsValue,
    snapshot: JsValue,
    enabled: bool,
}

struct PushState {
    config: Option<JsValue>,
    settings: Option<JsValue>,
    prepared: Option<Prepared>,
    seen: Option<JsValue>,
    request_id: u64,
    table_request: u64,
    busy: bool,
    pending: Option<String>,
    table_state: Option<TableState>,
    repairing: bool,
    observed_permission: Option<String>,
    service_url: String,
    device_state_cb: LabelCb,
    enable_label_cb: LabelCb,
    pref_state_cb: LabelCb,
}

impl PushState {
    fn new() -> Self {
        Self {
            config: None,
            settings: None,
            prepared: None,
            seen: None,
            request_id: 0,
            table_request: 0,
            busy: false,
            pending: None,
            table_state: None,
            repairing: false,
            observed_permission: None,
            service_url: push_sw_url().unwrap_or_else(|_| "/push-sw.js".to_string()),
            device_state_cb: LabelCb::new(),
            enable_label_cb: LabelCb::new(),
            pref_state_cb: LabelCb::new(),
        }
    }

    fn state_label(&self, key: &str) {
        self.device_state_cb
            .set_ui_label(&id_el("push-device-state"), key.to_string());
    }

    fn enable_label(&self, key: &str) {
        self.enable_label_cb
            .set_ui_label(&id_el("push-enable-label"), key.to_string());
    }

    fn pref_label(&self, key: &str) {
        self.pref_state_cb
            .set_ui_label(&id_el("push-preference-state"), key.to_string());
    }
}

fn is_lower_hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn ticket_ok(value: Option<&str>) -> bool {
    value.is_some_and(|s| is_lower_hex(s, 64))
}

fn account_ok(value: Option<&str>) -> bool {
    value.is_some_and(|s| is_lower_hex(s, 64))
}

fn device_ok(value: Option<&str>) -> bool {
    value.is_some_and(|s| is_lower_hex(s, 32))
}

fn local_storage() -> Option<Storage> {
    window().local_storage().ok().flatten()
}

fn installation() -> Option<Installation> {
    let storage = local_storage()?;
    let raw = storage.get_item(STORAGE_KEY).ok().flatten()?;
    let parsed = js_sys::JSON::parse(&raw).ok()?;
    if is_nullish(&parsed) {
        return None;
    }
    let account = get(&parsed, "account").as_string()?;
    let device = get(&parsed, "device").as_string()?;
    if account_ok(Some(&account)) && device_ok(Some(&device)) {
        Some(Installation { account, device })
    } else {
        None
    }
}

fn stored_device() -> Option<String> {
    let prior = installation()?;
    let me_account = get(&read("me"), "push_account").as_string()?;
    if prior.account == me_account {
        Some(prior.device)
    } else {
        None
    }
}

fn ensure_device(account: &str) -> Option<String> {
    if !account_ok(Some(account)) {
        return None;
    }
    if let Some(prior) = installation() {
        return if prior.account == account {
            Some(prior.device)
        } else {
            None
        };
    }
    let crypto = window().crypto().ok()?;
    let mut bytes = [0u8; 16];
    crypto.get_random_values_with_u8_array(&mut bytes).ok()?;
    let mut device = String::with_capacity(32);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut device, "{b:02x}");
    }
    let serialized = serde_json::json!({
        "account": account,
        "device": device,
    })
    .to_string();
    let storage = local_storage()?;
    storage.set_item(STORAGE_KEY, &serialized).ok()?;
    if installation().is_some_and(|saved| saved.device == device) {
        Some(device)
    } else {
        None
    }
}

fn clear_local_device(prior: &Installation) {
    if let Some(saved) = installation() {
        if saved.device == prior.device && saved.account == prior.account {
            if let Some(storage) = local_storage() {
                let _ = storage.remove_item(STORAGE_KEY);
            }
        }
    }
}

fn binding() -> Result<JsValue, JsValue> {
    let me = read("me");
    if is_nullish(&me) {
        return Err(js_sys::TypeError::new(
            "Cannot read properties of null/undefined (reading 'push_session')",
        )
        .into());
    }
    let out = js_sys::Object::new();
    let viewer = try_invoke("viewer", &[])?;
    if !is_nullish(&viewer) {
        assign_obj(&out, &viewer);
    }
    set(out.as_ref(), "push_session", &get(&me, "push_session"));
    Ok(out.into())
}

fn has_prop(target: &JsValue, key: &str) -> bool {
    if is_nullish(target) {
        return false;
    }
    js_sys::Reflect::has(target, &JsValue::from_str(key)).unwrap_or(false)
}

fn can_run() -> bool {
    let win = window();
    if !win.is_secure_context() {
        return false;
    }
    let global = js_sys::global();
    let nav: JsValue = win.navigator().into();
    has_prop(&global, "Notification")
        && has_prop(&nav, "serviceWorker")
        && has_prop(&global, "PushManager")
}

fn home_required() -> bool {
    let win = window();
    let nav = win.navigator();
    let ua = nav.user_agent().unwrap_or_default();
    let platform = nav.platform().unwrap_or_default();
    let touch_points = nav.max_touch_points();
    let is_ios = ua.contains("iPhone")
        || ua.contains("iPad")
        || ua.contains("iPod")
        || (platform == "MacIntel" && touch_points > 1);
    if !is_ios {
        return false;
    }
    let nav_val: JsValue = nav.into();
    if is_strict_true(&get(&nav_val, "standalone")) {
        return false;
    }
    let standalone_media = win
        .match_media("(display-mode: standalone)")
        .ok()
        .flatten()
        .is_some_and(|m| m.matches());
    !standalone_media
}

fn notification_permission() -> Option<String> {
    let notif = get(&js_sys::global(), "Notification");
    if is_nullish(&notif) {
        return None;
    }
    get(&notif, "permission").as_string()
}

fn encoded_key(s: &str) -> Result<js_sys::Uint8Array, JsValue> {
    let b64 = s.replace('-', "+").replace('_', "/");
    let decoded = window().atob(&b64)?;
    let bytes: Vec<u8> = decoded.encode_utf16().map(|c| c as u8).collect();
    let out = js_sys::Uint8Array::new_with_length(bytes.len() as u32);
    out.copy_from(&bytes);
    Ok(out)
}

fn key_matches(sub: &JsValue, expected: &js_sys::Uint8Array) -> bool {
    let options = get(sub, "options");
    let actual = get(&options, "applicationServerKey");
    let Some(buf) = actual.dyn_ref::<js_sys::ArrayBuffer>() else {
        return false;
    };
    let actual_bytes = js_sys::Uint8Array::new(buf);
    if actual_bytes.length() != expected.length() {
        return false;
    }
    let len = actual_bytes.length();
    let mut a = vec![0u8; len as usize];
    let mut b = vec![0u8; len as usize];
    actual_bytes.copy_to(&mut a);
    expected.copy_to(&mut b);
    a == b
}

async fn own_worker(service_url: &str) -> Result<Option<JsValue>, JsValue> {
    let nav: JsValue = window().navigator().into();
    let sw_container = get(&nav, "serviceWorker");
    let reg =
        call_method_async(&sw_container, "getRegistration", &[JsValue::from_str("/")]).await?;
    if is_nullish(&reg) {
        return Ok(None);
    }
    let mut workers = Vec::new();
    for field in ["active", "waiting", "installing"] {
        let w = get(&reg, field);
        if is_truthy(&w) {
            workers.push(w);
        }
    }
    if workers.is_empty()
        || workers
            .iter()
            .any(|w| get(w, "scriptURL").as_string().as_deref() != Some(service_url))
    {
        return Err(js_sys::Error::new("worker").into());
    }
    Ok(Some(reg))
}

async fn close_local_alerts(sw: Option<&JsValue>) -> Result<(), JsValue> {
    let Some(sw) = sw else {
        return Ok(());
    };
    let items = call_method_async(sw, "getNotifications", &[]).await?;
    let list = js_sys::Array::from(&items);
    for i in 0..list.length() {
        let item = list.get(i);
        if get(&item, "tag")
            .as_string()
            .is_some_and(|tag| tag.starts_with("rclv-notice"))
        {
            let _ = call(&item, "close", &[]);
        }
    }
    Ok(())
}

async fn retire_local(sw: Option<&JsValue>) -> Result<(), JsValue> {
    if let Some(sw) = sw {
        let pm = get(sw, "pushManager");
        let sub = call_method_async(&pm, "getSubscription", &[]).await?;
        if is_truthy(&sub) {
            call_method_async(&sub, "unsubscribe", &[]).await?;
            let after = call_method_async(&pm, "getSubscription", &[]).await?;
            if is_truthy(&after) {
                return Err(js_sys::Error::new("subscription").into());
            }
        }
    }
    let _ = close_local_alerts(sw).await;
    Ok(())
}

async fn reconcile_inner(state: Rc<RefCell<PushState>>) -> bool {
    let existing = installation();
    let me_account = get(&read("me"), "push_account").as_string();
    if !account_ok(me_account.as_deref()) {
        return true;
    }
    let Some(account) = me_account else {
        return true;
    };
    if existing.as_ref().is_none_or(|e| e.account == account) {
        return true;
    }
    let session = read("sessionVersion");
    let Ok(snapshot) = binding() else {
        return false;
    };
    let service_url = state.borrow().service_url.clone();

    let work = move || {
        let account = account.clone();
        let session = session.clone();
        let snapshot = snapshot.clone();
        let service_url = service_url.clone();
        async move {
            let same = |acc: &str, sess: &JsValue| {
                same_session(sess)
                    && get(&read("me"), "push_account").as_string().as_deref() == Some(acc)
            };
            let prior = installation();
            if !same(&account, &session) {
                return false;
            }
            let Some(prior) = prior else {
                return true;
            };
            if prior.account == account {
                return true;
            }
            let nav: JsValue = window().navigator().into();
            if !has_prop(&nav, "serviceWorker") {
                return false;
            }
            let res: Result<bool, JsValue> = async {
                request(
                    "api",
                    &[
                        JsValue::from_str("push_settings"),
                        obj(&[("viewer", snapshot)]),
                    ],
                )
                .await?;
                if !same(&account, &session)
                    || installation().as_ref().map(|i| i.device.as_str())
                        != Some(prior.device.as_str())
                {
                    return Ok(false);
                }
                let sw = own_worker(&service_url).await?;
                retire_local(sw.as_ref()).await?;
                if !same(&account, &session) {
                    return Ok(false);
                }
                clear_local_device(&prior);
                Ok(true)
            }
            .await;
            res.unwrap_or(false)
        }
    };

    let nav: JsValue = window().navigator().into();
    let locks = get(&nav, "locks");
    if !is_nullish(&locks) && get(&locks, "request").is_function() {
        let work_fut = work();
        let cb = Closure::once(move || {
            future_to_promise(async move { Ok(JsValue::from_bool(work_fut.await)) })
        });
        let promise = call_method_try(
            &locks,
            "request",
            &[JsValue::from_str(STORAGE_KEY), cb.as_ref().clone()],
        );
        let outcome = match promise {
            Ok(p) if super::is_thenable(&p) => JsFuture::from(js_sys::Promise::resolve(&p)).await,
            Ok(v) => Ok(v),
            Err(e) => Err(e),
        };
        drop(cb);
        outcome.map(|v| is_truthy(&v)).unwrap_or(false)
    } else {
        work().await
    }
}

fn controls(state: &mut PushState, error: Option<&str>) {
    let enable = id_el("push-enable");
    let disable = id_el("push-disable");
    set_hidden(&enable, true);
    let device_active = state
        .settings
        .as_ref()
        .is_some_and(|s| is_truthy(&get(s, "device_active")));
    set_hidden(&disable, !device_active);
    state.repairing = false;
    let Some(settings) = state.settings.as_ref() else {
        return;
    };
    let can = can_run();
    let perm = if can { notification_permission() } else { None };
    state.observed_permission = perm.clone();

    let cfg_available = state
        .config
        .as_ref()
        .is_some_and(|c| is_truthy(&get(c, "available")));
    if !is_truthy(&get(settings, "available")) || !cfg_available {
        state.state_label("push.notConfigured");
    } else if home_required() {
        state.state_label("push.installIos");
    } else if !can {
        state.state_label("push.unsupported");
    } else if perm.as_deref() == Some("denied") {
        state.state_label("push.denied");
    } else if state.prepared.is_none() {
        state.state_label(error.unwrap_or("common.loading"));
    } else if let (Some(seen), Some(prepared)) = (state.seen.as_ref(), state.prepared.as_ref()) {
        if !key_matches(seen, &prepared.application_server_key) {
            state.repairing = true;
            set_hidden(&enable, false);
            state.state_label("push.repairHint");
        } else if perm.as_deref() == Some("granted") && device_active {
            state.state_label("push.active");
        } else {
            state.state_label(error.unwrap_or("push.off"));
            set_hidden(&enable, false);
        }
    } else {
        state.state_label(error.unwrap_or("push.off"));
        set_hidden(&enable, false);
    }

    state.enable_label(if state.repairing {
        "push.repair"
    } else {
        "push.enable"
    });
    set_disabled(&enable, state.busy);
    set_disabled(&disable, state.busy);
}

fn form_values() -> JsValue {
    let out = js_sys::Object::new();
    for k in CATEGORIES {
        let checked = is_checked(&id_el(&format!("push-{k}")));
        set(out.as_ref(), k, &JsValue::from_bool(checked));
    }
    out.into()
}

fn update_form(state: &mut PushState, saved: &JsValue, keep_device: bool) {
    let next = js_sys::Object::new();
    assign_obj(&next, saved);
    let device_active = if keep_device {
        state
            .settings
            .as_ref()
            .map(|s| get(s, "device_active"))
            .filter(|v| !is_nullish(v))
            .unwrap_or(JsValue::FALSE)
    } else {
        get(saved, "device_active")
    };
    set(next.as_ref(), "device_active", &device_active);
    state.settings = Some(next.into());

    for k in CATEGORIES {
        set_checked(&id_el(&format!("push-{k}")), is_strict_true(&get(saved, k)));
    }
    let can_approve = is_truthy(&get(saved, "can_approve"));
    set_hidden(&id_el("push-approvals-row"), !can_approve);
    set_disabled(&id_el("push-approvals"), !can_approve);
    set_hidden(&id_el("push-preferences"), false);
    set_disabled(&id_el("push-save"), true);
}

fn update_save_disabled(state: &PushState) {
    let unchanged = match state.settings.as_ref() {
        None => true,
        Some(settings) => CATEGORIES
            .iter()
            .all(|k| get(settings, k).as_bool() == Some(is_checked(&id_el(&format!("push-{k}"))))),
    };
    set_disabled(&id_el("push-save"), unchanged);
}

async fn fetch_push_config() -> Result<JsValue, JsValue> {
    let init = RequestInit::new();
    init.set_cache(RequestCache::NoStore);
    init.set_credentials(RequestCredentials::Omit);
    let resp_val = JsFuture::from(window().fetch_with_str_and_init("/push/config", &init)).await?;
    let resp: Response = resp_val.dyn_into()?;
    if resp.ok() {
        JsFuture::from(resp.json()?).await
    } else {
        Ok(obj(&[("available", JsValue::FALSE)]))
    }
}

async fn load_inner(state: Rc<RefCell<PushState>>) {
    let (turn, profile, session, service_url) = {
        let mut st = state.borrow_mut();
        st.request_id += 1;
        let turn = st.request_id;
        st.prepared = None;
        st.seen = None;
        st.settings = None;
        st.config = None;
        st.busy = false;
        set_hidden(&id_el("push-preferences"), true);
        set_hidden(&id_el("push-enable"), true);
        set_hidden(&id_el("push-disable"), true);
        st.state_label("common.loading");
        (
            turn,
            read("me"),
            read("sessionVersion"),
            st.service_url.clone(),
        )
    };

    let current = |st: &PushState| {
        if st.request_id != turn || !same_session(&session) {
            return false;
        }
        let p_sess = if is_nullish(&profile) {
            JsValue::UNDEFINED
        } else {
            get(&profile, "push_session")
        };
        let me_val = read("me");
        let m_sess = if is_nullish(&me_val) {
            JsValue::UNDEFINED
        } else {
            get(&me_val, "push_session")
        };
        same_js(&p_sess, &m_sess) && settings_route().as_deref() == Some("settings-notifications")
    };

    if is_nullish(&profile) || !is_strict_true(&get(&profile, "push_supported")) {
        state.borrow().state_label("push.notConfigured");
        return;
    }

    let Ok(snapshot) = binding() else {
        if current(&state.borrow()) {
            state.borrow().state_label("push.failed");
        }
        return;
    };

    let res: Result<(), JsValue> = async {
        if !reconcile_inner(state.clone()).await {
            if current(&state.borrow()) {
                state.borrow().state_label("push.failed");
            }
            return Ok(());
        }
        if !current(&state.borrow()) {
            return Ok(());
        }
        let persisted = stored_device();
        let settings_args = js_sys::Object::new();
        set(settings_args.as_ref(), "viewer", &snapshot);
        if let Some(ref dev) = persisted {
            set(settings_args.as_ref(), "device", &JsValue::from_str(dev));
        }

        let settings_promise = future_to_promise(async move {
            request(
                "api",
                &[JsValue::from_str("push_settings"), settings_args.into()],
            )
            .await
        });
        let config_promise = future_to_promise(fetch_push_config());
        let both = js_sys::Array::of2(&settings_promise, &config_promise);
        let settled = JsFuture::from(js_sys::Promise::all(&both)).await?;
        let pair = js_sys::Array::from(&settled);
        let saved = pair.get(0);
        let setup = pair.get(1);

        if !current(&state.borrow()) {
            return Ok(());
        }
        state.borrow_mut().config = Some(setup.clone());

        if is_truthy(&get(&saved, "device_active"))
            && persisted.is_some()
            && can_run()
            && notification_permission().as_deref() == Some("denied")
        {
            if let Some(ref dev) = persisted {
                request(
                    "api",
                    &[
                        JsValue::from_str("push_disconnect"),
                        obj(&[
                            ("viewer", snapshot.clone()),
                            ("device", JsValue::from_str(dev)),
                        ]),
                    ],
                )
                .await?;
            }
            if !current(&state.borrow()) {
                return Ok(());
            }
            set(&saved, "device_active", &JsValue::FALSE);
        }

        {
            let mut st = state.borrow_mut();
            update_form(&mut st, &saved, false);
            controls(&mut st, None);
        }

        if !is_truthy(&get(&saved, "available"))
            || !is_truthy(&get(&setup, "available"))
            || home_required()
            || !can_run()
            || notification_permission().as_deref() == Some("denied")
            || !get(&setup, "public_key").is_string()
        {
            return Ok(());
        }

        own_worker(&service_url).await?;
        if !current(&state.borrow()) {
            return Ok(());
        }
        let nav: JsValue = window().navigator().into();
        let sw_container = get(&nav, "serviceWorker");
        let _ = call_method_async(
            &sw_container,
            "register",
            &[JsValue::from_str("/push-sw.js")],
        )
        .await?;
        let ready_val = get(&sw_container, "ready");
        let sw = if super::is_thenable(&ready_val) {
            JsFuture::from(js_sys::Promise::resolve(&ready_val)).await?
        } else {
            ready_val
        };
        let active_sw = get(&sw, "active");
        if get(&active_sw, "scriptURL").as_string().as_deref() != Some(service_url.as_str()) {
            return Err(js_sys::Error::new("worker").into());
        }
        let pm = get(&sw, "pushManager");
        let subscription = call_method_async(&pm, "getSubscription", &[]).await?;
        if !current(&state.borrow()) {
            return Ok(());
        }
        let pub_key = get(&setup, "public_key").as_string().unwrap_or_default();
        let key = encoded_key(&pub_key)?;
        if key.length() != 65 || key.get_index(0) != 4 {
            return Err(js_sys::Error::new("key").into());
        }

        let mut st = state.borrow_mut();
        st.prepared = Some(Prepared {
            sw,
            application_server_key: key,
        });
        st.seen = if is_nullish(&subscription) {
            None
        } else {
            Some(subscription)
        };
        controls(&mut st, None);
        Ok(())
    }
    .await;

    if res.is_err() && current(&state.borrow()) {
        state.borrow().state_label("push.failed");
    }
}

async fn local_off_inner(service_url: String) {
    if !can_run() {
        return;
    }
    if let Ok(sw) = own_worker(&service_url).await {
        let _ = close_local_alerts(sw.as_ref()).await;
    }
}

fn clear_table_inner(state: &mut PushState) {
    state.table_request += 1;
    state.table_state = None;
    set_disabled(&id_el("table-push-enabled"), true);
    set_hidden(&id_el("table-push-control"), true);
}

async fn load_table_inner(state: Rc<RefCell<PushState>>) {
    let (view, turn, session) = {
        let mut st = state.borrow_mut();
        clear_table_inner(&mut st);
        let me = read("me");
        let active = read("active");
        if !is_strict_true(&get(&me, "push_supported"))
            || !is_truthy(&active)
            || is_truthy(&get(&active, "archive"))
        {
            return;
        }
        (active, st.table_request, read("sessionVersion"))
    };
    let Ok(snapshot) = binding() else {
        return;
    };
    let room_id = get(&view, "id");
    let Ok(r) = request(
        "api",
        &[
            JsValue::from_str("push_table"),
            obj(&[("viewer", snapshot.clone()), ("room_id", room_id)]),
        ],
    )
    .await
    else {
        return;
    };
    let Some(enabled) = get(&r, "enabled").as_bool() else {
        return;
    };
    let mut st = state.borrow_mut();
    if st.table_request != turn || !same_session(&session) || !same_js(&view, &read("active")) {
        return;
    }
    st.table_state = Some(TableState {
        view,
        snapshot,
        enabled,
    });
    let toggle = id_el("table-push-enabled");
    set_checked(&toggle, enabled);
    set_disabled(&toggle, false);
    set_hidden(&id_el("table-push-control"), false);
}

async fn resolve_inner(state: Rc<RefCell<PushState>>) {
    let ticket = {
        let mut st = state.borrow_mut();
        if !is_truthy(&read("me")) || !ticket_ok(st.pending.as_deref()) {
            return;
        }
        st.pending.take()
    };
    let Some(ticket) = ticket else {
        return;
    };
    let session = read("sessionVersion");
    let outcome: Result<(), JsValue> = async {
        let snapshot = binding()?;
        let r = request(
            "api",
            &[
                JsValue::from_str("push_open"),
                obj(&[("viewer", snapshot), ("ticket", JsValue::from_str(&ticket))]),
            ],
        )
        .await?;
        if !same_session(&session) || !is_truthy(&read("me")) {
            return Ok(());
        }
        match get(&r, "page").as_string().as_deref() {
            Some("table") => {
                let target_id = get(&r, "room_id");
                let rooms_val = read("rooms");
                let rooms_arr = js_sys::Array::from(&rooms_val);
                let mut found: Option<JsValue> = None;
                for i in 0..rooms_arr.length() {
                    let rm = rooms_arr.get(i);
                    if same_js(&get(&rm, "id"), &target_id) {
                        found = Some(rm);
                        break;
                    }
                }
                let seq = get(&r, "seq");
                let Some(room) = found else {
                    return Ok(());
                };
                if !js_sys::Number::is_safe_integer(&seq) {
                    return Ok(());
                }
                if is_truthy(&get(&read("management"), "open")) {
                    let _ = try_invoke("clearManagement", &[]);
                }
                let drawer = id_el("room-drawer");
                let drawer_open = drawer
                    .dyn_ref::<HtmlDialogElement>()
                    .map(|d| d.open())
                    .unwrap_or_else(|| is_truthy(&get(drawer.as_ref(), "open")));
                if drawer_open {
                    let init = EventInit::new();
                    init.set_cancelable(true);
                    if let Ok(ev) = Event::new_with_event_init_dict("cancel", &init) {
                        let _ = drawer.dispatch_event(&ev);
                    }
                }
                request("openRoom", &[room, seq]).await?;
            }
            Some("notices") if is_owner() => {
                let _ = try_invoke(
                    "openInbox",
                    &[obj(&[("currentTarget", id_el("bell").into())])],
                );
            }
            _ => {}
        }
        Ok(())
    }
    .await;

    if let Err(err) = outcome {
        if err_status(&err) == Some(401.0) {
            state.borrow_mut().pending = Some(ticket);
        } else if same_session(&session) && is_truthy(&read("me")) {
            let _ = try_invoke("notice", &[JsValue::from_str(&t("push.linkExpired"))]);
        }
    }
}

fn read_launch(state: &Rc<RefCell<PushState>>) {
    let loc = window().location();
    let hash = loc.hash().unwrap_or_default();
    let Some(ticket) = hash.strip_prefix("#push=").filter(|s| is_lower_hex(s, 64)) else {
        return;
    };
    state.borrow_mut().pending = Some(ticket.to_string());
    if let Ok(history) = window().history() {
        let pathname = loc.pathname().unwrap_or_default();
        let search = loc.search().unwrap_or_default();
        let cur_state = history.state().unwrap_or(JsValue::NULL);
        let _ =
            history.replace_state_with_url(&cur_state, "", Some(&format!("{pathname}{search}")));
    }
    let st = state.clone();
    wasm_bindgen_futures::spawn_local(resolve_inner(st));
}

fn bind_push_enable(state: &Rc<RefCell<PushState>>) {
    let btn = id_el("push-enable");
    let st_ref = state.clone();
    set_onclick(&btn, move |event| {
        if !event.is_trusted() {
            return;
        }
        let nav: JsValue = window().navigator().into();
        let ua = get(&nav, "userActivation");
        if is_truthy(&ua) && !is_truthy(&get(&ua, "isActive")) {
            return;
        }

        let (session, snapshot, turn, prior, account, sw, revision, repairing, app_key, vapid_key) = {
            let st = st_ref.borrow();
            let settings_ok = st
                .settings
                .as_ref()
                .is_some_and(|s| is_truthy(&get(s, "available")));
            if st.busy
                || st.prepared.is_none()
                || !settings_ok
                || !is_truthy(&read("me"))
                || settings_route().as_deref() != Some("settings-notifications")
            {
                return;
            }
            let Ok(snapshot) = binding() else {
                return;
            };
            let prepared = st.prepared.as_ref().unwrap();
            let settings = st.settings.as_ref().unwrap();
            let account = get(&read("me"), "push_account")
                .as_string()
                .unwrap_or_default();
            let vapid = st
                .config
                .as_ref()
                .map(|c| get(c, "public_key"))
                .unwrap_or(JsValue::UNDEFINED);
            (
                read("sessionVersion"),
                snapshot,
                st.request_id,
                st.seen.clone(),
                account,
                prepared.sw.clone(),
                get(settings, "device_revision"),
                st.repairing,
                prepared.application_server_key.clone(),
                vapid,
            )
        };

        if repairing {
            {
                let mut st = st_ref.borrow_mut();
                st.busy = true;
                controls(&mut st, None);
            }
            let st_async = st_ref.clone();
            wasm_bindgen_futures::spawn_local(async move {
                let res: Result<(), JsValue> = async {
                    if let Some(device) = stored_device() {
                        request(
                            "api",
                            &[
                                JsValue::from_str("push_disconnect"),
                                obj(&[
                                    ("viewer", snapshot.clone()),
                                    ("device", JsValue::from_str(&device)),
                                ]),
                            ],
                        )
                        .await?;
                    }
                    let same_ps = same_js(
                        &get(&snapshot, "push_session"),
                        &get(&read("me"), "push_session"),
                    );
                    if !same_session(&session) || !same_ps {
                        return Ok(());
                    }
                    retire_local(Some(&sw)).await?;
                    if same_session(&session) && st_async.borrow().request_id == turn {
                        load_inner(st_async.clone()).await;
                    }
                    Ok(())
                }
                .await;
                if res.is_err() && same_session(&session) && st_async.borrow().request_id == turn {
                    let mut st = st_async.borrow_mut();
                    st.busy = false;
                    controls(&mut st, None);
                    st.state_label("push.failed");
                }
            });
            return;
        }

        let Some(device) = ensure_device(&account) else {
            st_ref.borrow().state_label("push.failed");
            return;
        };

        // Call pushManager.subscribe synchronously inside the click handler to keep transient user activation.
        let requested_promise = if let Some(prior_sub) = prior {
            Ok(js_sys::Promise::resolve(&prior_sub))
        } else {
            let pm = get(&sw, "pushManager");
            let opts = obj(&[
                ("userVisibleOnly", JsValue::TRUE),
                ("applicationServerKey", app_key.clone().into()),
            ]);
            call_method_try(&pm, "subscribe", &[opts]).map(|p| js_sys::Promise::resolve(&p))
        };

        let Ok(requested) = requested_promise else {
            st_ref.borrow().state_label("push.failed");
            return;
        };

        {
            let mut st = st_ref.borrow_mut();
            st.busy = true;
            controls(&mut st, None);
        }

        let st_async = st_ref.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let outcome: Result<(), JsValue> = async {
                let sub = JsFuture::from(requested).await?;
                let same_ps = same_js(
                    &get(&snapshot, "push_session"),
                    &get(&read("me"), "push_session"),
                );
                if !same_session(&session)
                    || st_async.borrow().request_id != turn
                    || !same_ps
                    || stored_device().as_deref() != Some(device.as_str())
                {
                    if same_session(&session) && st_async.borrow().request_id == turn {
                        st_async.borrow_mut().busy = false;
                        load_inner(st_async.clone()).await;
                    }
                    return Ok(());
                }
                if notification_permission().as_deref() != Some("granted")
                    || !key_matches(&sub, &app_key)
                {
                    st_async.borrow_mut().seen = Some(sub);
                    return Err(
                        js_sys::Error::new("Browser did not confirm the subscription key").into(),
                    );
                }
                let raw = call(&sub, "toJSON", &[]);
                let keys = get(&raw, "keys");
                let expires = {
                    let e = get(&sub, "expirationTime");
                    if is_nullish(&e) {
                        JsValue::NULL
                    } else {
                        e
                    }
                };
                let sub_payload = obj(&[
                    ("endpoint", get(&sub, "endpoint")),
                    ("p256dh", get(&keys, "p256dh")),
                    ("auth", get(&keys, "auth")),
                    ("expires", expires),
                ]);
                let r = request(
                    "api",
                    &[
                        JsValue::from_str("push_subscribe"),
                        obj(&[
                            ("viewer", snapshot),
                            ("device", JsValue::from_str(&device)),
                            ("device_revision", revision),
                            ("vapid_key", vapid_key),
                            ("subscription", sub_payload),
                        ]),
                    ],
                )
                .await?;
                if !is_strict_true(&get(&r, "ok")) {
                    return Err(js_sys::Error::new("subscribe").into());
                }
                let mut st = st_async.borrow_mut();
                if same_session(&session) && st.request_id == turn {
                    st.seen = Some(sub);
                    let next_settings = js_sys::Object::new();
                    if let Some(prev) = st.settings.as_ref() {
                        assign_obj(&next_settings, prev);
                    }
                    set(next_settings.as_ref(), "device_active", &JsValue::TRUE);
                    st.settings = Some(next_settings.into());
                }
                Ok(())
            }
            .await;

            let mut st = st_async.borrow_mut();
            if same_session(&session) && st.request_id == turn {
                st.busy = false;
                if outcome.is_err() {
                    controls(&mut st, Some("push.failed"));
                } else {
                    controls(&mut st, None);
                }
            }
        });
    });
}

fn bind_push_disable(state: &Rc<RefCell<PushState>>) {
    let btn = id_el("push-disable");
    let st_ref = state.clone();
    set_onclick(&btn, move |_| {
        let st_async = st_ref.clone();
        let _ = run_async(None, async move {
            let (session, turn, device, snapshot, service_url) = {
                let mut st = st_async.borrow_mut();
                if st.busy || !is_truthy(&read("me")) {
                    return Ok(());
                }
                let Ok(snapshot) = binding() else {
                    return Ok(());
                };
                st.busy = true;
                controls(&mut st, None);
                (
                    read("sessionVersion"),
                    st.request_id,
                    stored_device(),
                    snapshot,
                    st.service_url.clone(),
                )
            };
            let res: Result<(), JsValue> = async {
                if let Some(dev) = device {
                    request(
                        "api",
                        &[
                            JsValue::from_str("push_disconnect"),
                            obj(&[
                                ("viewer", snapshot.clone()),
                                ("device", JsValue::from_str(&dev)),
                            ]),
                        ],
                    )
                    .await?;
                }
                let same_ps = same_js(
                    &get(&snapshot, "push_session"),
                    &get(&read("me"), "push_session"),
                );
                if same_session(&session) && same_ps {
                    local_off_inner(service_url).await;
                }
                Ok(())
            }
            .await;
            if same_session(&session) && st_async.borrow().request_id == turn {
                load_inner(st_async.clone()).await;
            }
            res
        });
    });
}

fn bind_push_preferences(state: &Rc<RefCell<PushState>>) {
    let form = id_el("push-preferences");
    {
        let st_ref = state.clone();
        set_prop_handler(&form, "oninput", move |_| {
            update_save_disabled(&st_ref.borrow());
        });
    }
    let st_ref = state.clone();
    set_prop_handler(&form, "onsubmit", move |event| {
        event.prevent_default();
        let (turn, session, args) = {
            let st = st_ref.borrow();
            let Some(settings) = st.settings.as_ref() else {
                return;
            };
            if is_disabled(&id_el("push-save")) || !is_truthy(&read("me")) {
                return;
            }
            let Ok(snapshot) = binding() else {
                return;
            };
            let args = js_sys::Object::new();
            set(args.as_ref(), "viewer", &snapshot);
            set(args.as_ref(), "revision", &get(settings, "revision"));
            assign_obj(&args, &form_values());
            (st.request_id, read("sessionVersion"), args.into())
        };
        set_disabled(&id_el("push-save"), true);
        let st_async = st_ref.clone();
        let _ = run_async(None, async move {
            let res = request("api", &[JsValue::from_str("push_preferences"), args]).await;
            if let Ok(ref next) = res {
                let mut st = st_async.borrow_mut();
                if st.request_id == turn && same_session(&session) {
                    update_form(&mut st, next, true);
                    st.pref_label("push.saved");
                }
            }
            let st = st_async.borrow();
            if st.request_id == turn && same_session(&session) {
                update_save_disabled(&st);
            }
            res.map(|_| ())
        });
    });
}

fn bind_table_toggle(state: &Rc<RefCell<PushState>>) {
    let toggle = id_el("table-push-enabled");
    let st_ref = state.clone();
    set_prop_handler(&toggle, "onchange", move |_| {
        let (turn, view, snapshot, prev_enabled, enabled) = {
            let st = st_ref.borrow();
            let Some(ts) = st.table_state.as_ref() else {
                return;
            };
            if !same_js(&ts.view, &read("active")) {
                return;
            }
            let next_enabled = is_checked(&id_el("table-push-enabled"));
            (
                st.table_request,
                ts.view.clone(),
                ts.snapshot.clone(),
                ts.enabled,
                next_enabled,
            )
        };
        set_disabled(&id_el("table-push-enabled"), true);
        let st_async = st_ref.clone();
        let _ = run_async(None, async move {
            let res = request(
                "api",
                &[
                    JsValue::from_str("push_table"),
                    obj(&[
                        ("viewer", snapshot.clone()),
                        ("room_id", get(&view, "id")),
                        ("enabled", JsValue::from_bool(enabled)),
                        ("expected_enabled", JsValue::from_bool(prev_enabled)),
                    ]),
                ],
            )
            .await;
            if let Ok(ref saved) = res {
                let mut st = st_async.borrow_mut();
                if st.table_request == turn && get(saved, "enabled").as_bool() == Some(enabled) {
                    st.table_state = Some(TableState {
                        view,
                        snapshot,
                        enabled,
                    });
                }
            }
            let st = st_async.borrow();
            if st.table_request == turn {
                let tgl = id_el("table-push-enabled");
                set_disabled(&tgl, false);
                set_checked(&tgl, st.table_state.as_ref().is_some_and(|ts| ts.enabled));
            }
            res.map(|_| ())
        });
    });
}

fn export_method(target: &js_sys::Object, name: &str, handler: impl FnMut() -> JsValue + 'static) {
    let closure = Closure::wrap(Box::new(handler) as Box<dyn FnMut() -> JsValue>);
    let js_fn = closure.into_js_value();
    set(target.as_ref(), name, &js_fn);
}

pub(crate) fn mount_web_push() -> JsValue {
    let state = Rc::new(RefCell::new(PushState::new()));

    bind_push_enable(&state);
    bind_push_disable(&state);
    bind_push_preferences(&state);
    bind_table_toggle(&state);

    let take_fn = read("takePushLaunch");
    if take_fn.is_function() {
        let initial = invoke("takePushLaunch", &[]);
        state.borrow_mut().pending = initial.as_string();
    }
    read_launch(&state);

    let win = window();
    let win_target: &web_sys::EventTarget = win.as_ref();
    {
        let st = state.clone();
        listen(win_target, "hashchange", move |_| {
            read_launch(&st);
        });
    }

    let nav: JsValue = win.navigator().into();
    let sw_container = get(&nav, "serviceWorker");
    if !is_nullish(&sw_container) {
        if let Some(sw_target) = sw_container.dyn_ref::<web_sys::EventTarget>() {
            let st = state.clone();
            let service_url = st.borrow().service_url.clone();
            listen(sw_target, "message", move |ev| {
                let source = get(ev.as_ref(), "source");
                let data = get(ev.as_ref(), "data");
                let ticket = get(&data, "ticket").as_string();
                if get(&source, "scriptURL").as_string().as_deref() != Some(service_url.as_str())
                    || get(&data, "type").as_string().as_deref() != Some("rclv.push.open")
                    || !ticket_ok(ticket.as_deref())
                {
                    return;
                }
                st.borrow_mut().pending = ticket;
                let st_async = st.clone();
                wasm_bindgen_futures::spawn_local(resolve_inner(st_async));
            });
        }
    }

    let check_permission = {
        let st = state.clone();
        Rc::new(move || {
            let should_reload = {
                let guard = st.borrow();
                !doc().hidden()
                    && !guard.busy
                    && settings_route().as_deref() == Some("settings-notifications")
                    && can_run()
                    && guard.observed_permission != notification_permission()
            };
            if should_reload {
                wasm_bindgen_futures::spawn_local(load_inner(st.clone()));
            }
        })
    };
    let document = doc();
    let doc_target: &web_sys::EventTarget = document.as_ref();
    {
        let cb = check_permission.clone();
        listen(doc_target, "visibilitychange", move |_| cb());
    }
    {
        let cb = check_permission;
        listen(win_target, "focus", move |_| cb());
    }

    let api = js_sys::Object::new();
    {
        let st = state.clone();
        export_method(&api, "load", move || {
            let st = st.clone();
            future_to_promise(async move {
                load_inner(st).await;
                Ok(JsValue::UNDEFINED)
            })
            .into()
        });
    }
    {
        let st = state.clone();
        export_method(&api, "leave", move || {
            let mut guard = st.borrow_mut();
            guard.request_id += 1;
            guard.prepared = None;
            guard.seen = None;
            guard.settings = None;
            guard.config = None;
            JsValue::UNDEFINED
        });
    }
    {
        let st = state.clone();
        export_method(&api, "loadTable", move || {
            let st = st.clone();
            future_to_promise(async move {
                load_table_inner(st).await;
                Ok(JsValue::UNDEFINED)
            })
            .into()
        });
    }
    {
        let st = state.clone();
        export_method(&api, "clearTable", move || {
            clear_table_inner(&mut st.borrow_mut());
            JsValue::UNDEFINED
        });
    }
    {
        let st = state.clone();
        export_method(&api, "resolve", move || {
            let st = st.clone();
            future_to_promise(async move {
                resolve_inner(st).await;
                Ok(JsValue::UNDEFINED)
            })
            .into()
        });
    }
    {
        let st = state.clone();
        export_method(&api, "reconcile", move || {
            let st = st.clone();
            future_to_promise(async move { Ok(JsValue::from_bool(reconcile_inner(st).await)) })
                .into()
        });
    }
    {
        let service_url = state.borrow().service_url.clone();
        export_method(&api, "localOff", move || {
            let service_url = service_url.clone();
            future_to_promise(async move {
                local_off_inner(service_url).await;
                Ok(JsValue::UNDEFINED)
            })
            .into()
        });
    }
    export_method(&api, "device", move || match stored_device() {
        Some(dev) => JsValue::from_str(&dev),
        None => JsValue::UNDEFINED,
    });
    export_method(&api, "binding", move || match binding() {
        Ok(val) => val,
        Err(err) => wasm_bindgen::throw_val(err),
    });

    api.into()
}
