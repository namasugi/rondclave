//! Shared helpers for Muse panel, service, and setup UIs.

use std::cell::RefCell;
use std::rc::Rc;

use js_sys::{Array, Date, Function, Object, Promise, Reflect, Uint8Array, JSON};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    AbortController, AbortSignal, AddEventListenerOptions, Event, EventTarget, Headers,
    HtmlOptionElement, HtmlSelectElement, RequestCache, RequestCredentials, RequestInit,
    RequestRedirect, Response, Url,
};

pub const SCREEN_SETTING: &str = "rondclave.returnLock";

pub fn is_hex_lower(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub fn is_revision(s: &str) -> bool {
    is_hex_lower(s, 64)
}

pub fn is_room_id(s: &str) -> bool {
    is_hex_lower(s, 32)
}

pub fn is_service_key(s: &str) -> bool {
    s.strip_prefix("rms1_")
        .is_some_and(|rest| is_hex_lower(rest, 64))
}

pub fn is_legacy_key(s: &str) -> bool {
    s.strip_prefix("rm1_")
        .is_some_and(|rest| is_hex_lower(rest, 64))
}

pub fn is_uuid(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 36 {
        return false;
    }
    for &idx in &[8, 13, 18, 23] {
        if b[idx] != b'-' {
            return false;
        }
    }
    let hex_ok = |x: u8| x.is_ascii_digit() || (b'a'..=b'f').contains(&x);
    for (i, &ch) in b.iter().enumerate() {
        if matches!(i, 8 | 13 | 18 | 23) {
            continue;
        }
        if !hex_ok(ch) {
            return false;
        }
    }
    (b'1'..=b'8').contains(&b[14]) && matches!(b[19], b'8' | b'9' | b'a' | b'b')
}

pub fn is_read_error(code: &str) -> bool {
    matches!(code, "MUSE_ROLLOUT_PENDING" | "UNAVAILABLE" | "INTERNAL")
}

pub fn is_login_error(code: &str) -> bool {
    matches!(code, "UNAUTHORIZED" | "SCREEN_LOCKED" | "REAUTH_REQUIRED")
}

pub fn lock_enabled() -> bool {
    let Some(win) = web_sys::window() else {
        return true;
    };
    match win.local_storage() {
        Ok(Some(storage)) => matches!(storage.get_item(SCREEN_SETTING), Ok(Some(v)) if v == "on"),
        Ok(None) => false,
        Err(_) => true,
    }
}

pub fn code_of(error: &JsValue) -> String {
    if let Some(s) = error.as_string() {
        return if s.is_empty() {
            "UNAVAILABLE".to_string()
        } else {
            s
        };
    }
    if let Some(err) = error.dyn_ref::<js_sys::Error>() {
        let msg = err.message().as_string().unwrap_or_default();
        return if msg.is_empty() {
            "UNAVAILABLE".to_string()
        } else {
            msg
        };
    }
    if error.is_object() {
        if let Ok(code) = Reflect::get(error, &JsValue::from_str("code")) {
            if let Some(s) = code.as_string() {
                if !s.is_empty() {
                    return s;
                }
            }
        }
        if let Ok(msg) = Reflect::get(error, &JsValue::from_str("message")) {
            if let Some(s) = msg.as_string() {
                if !s.is_empty() {
                    return s;
                }
            }
        }
    }
    "UNAVAILABLE".to_string()
}

pub fn chat_id(input: &str, legacy: bool) -> Option<String> {
    if is_uuid(input) {
        return Some(input.to_string());
    }
    let u = Url::new(input).ok()?;
    let path = u.pathname();
    let id = path.strip_prefix("/thread/")?;
    let matches = if legacy {
        u.origin() == "https://muse.ai"
            && path == format!("/thread/{id}")
            && u.username().is_empty()
            && u.password().is_empty()
            && u.search().is_empty()
            && u.hash().is_empty()
    } else {
        input == format!("https://muse.ai/thread/{id}")
    };
    if matches && is_uuid(id) {
        Some(id.to_string())
    } else {
        None
    }
}

pub fn document_hidden() -> bool {
    web_sys::window()
        .and_then(|w| w.document())
        .map(|d| d.hidden())
        .unwrap_or(false)
}

/// RAII event listener that removes itself from `target` on drop.
pub struct ListenerGuard {
    target: EventTarget,
    event: String,
    closure: Option<Closure<dyn FnMut(Event)>>,
}

impl ListenerGuard {
    pub fn new(target: EventTarget, event: &str, handler: impl FnMut(Event) + 'static) -> Self {
        let closure = Closure::wrap(Box::new(handler) as Box<dyn FnMut(Event)>);
        let _ = target.add_event_listener_with_callback(event, closure.as_ref().unchecked_ref());
        Self {
            target,
            event: event.to_string(),
            closure: Some(closure),
        }
    }
}

impl Drop for ListenerGuard {
    fn drop(&mut self) {
        if let Some(closure) = self.closure.take() {
            let _ = self
                .target
                .remove_event_listener_with_callback(&self.event, closure.as_ref().unchecked_ref());
        }
    }
}

/// RAII lifecycle listener matching `lifecycle(suspend, resume)` in `shared.tsx`.
pub struct LifecycleGuard {
    _guards: Vec<ListenerGuard>,
}

impl LifecycleGuard {
    pub fn new(suspend: impl FnMut() + 'static, resume: impl FnMut() + 'static) -> Self {
        let mut guards = Vec::new();
        let Some(win) = web_sys::window() else {
            return Self { _guards: guards };
        };
        let Some(doc) = win.document() else {
            return Self { _guards: guards };
        };
        let suspend = Rc::new(RefCell::new(suspend));
        let resume = Rc::new(RefCell::new(resume));

        let win_target: EventTarget = win.into();
        let doc_target: EventTarget = doc.clone().into();

        {
            let suspend = suspend.clone();
            guards.push(ListenerGuard::new(
                win_target.clone(),
                "pagehide",
                move |_| {
                    (suspend.borrow_mut())();
                },
            ));
        }
        {
            let resume = resume.clone();
            let doc_ref = doc.clone();
            guards.push(ListenerGuard::new(win_target, "pageshow", move |ev| {
                let persisted = ev
                    .dyn_ref::<web_sys::PageTransitionEvent>()
                    .map(|p| p.persisted())
                    .unwrap_or(false);
                if persisted && !doc_ref.hidden() {
                    (resume.borrow_mut())();
                }
            }));
        }
        {
            let doc_ref = doc;
            guards.push(ListenerGuard::new(
                doc_target,
                "visibilitychange",
                move |_| {
                    if doc_ref.hidden() {
                        (suspend.borrow_mut())();
                    } else {
                        (resume.borrow_mut())();
                    }
                },
            ));
        }

        Self { _guards: guards }
    }
}

/// Finite sleep that drops the timeout Closure right after awaiting — zero leaks.
pub async fn wait_ms(ms: i32) {
    let Some(win) = web_sys::window() else {
        return;
    };
    type TimeoutSlot = Rc<RefCell<Option<Closure<dyn FnMut()>>>>;
    let slot: TimeoutSlot = Rc::new(RefCell::new(None));
    let slot_inner = slot.clone();
    let promise = Promise::new(&mut |resolve, _| {
        let cb = Closure::wrap(Box::new(move || {
            let _ = resolve.call0(&JsValue::UNDEFINED);
        }) as Box<dyn FnMut()>);
        let _ = win
            .set_timeout_with_callback_and_timeout_and_arguments_0(cb.as_ref().unchecked_ref(), ms);
        *slot_inner.borrow_mut() = Some(cb);
    });
    let _ = JsFuture::from(promise).await;
    drop(slot.borrow_mut().take());
}

/// Exact port of `ownerRequest(screen, version)` in `frontend/src/muse/shared.tsx`.
pub async fn owner_request(
    screen_key: &str,
    version: u8,
    path: &str,
    args: &JsValue,
    timeout_ms: i32,
) -> Result<JsValue, String> {
    let win = web_sys::window().ok_or_else(|| "UNAVAILABLE".to_string())?;
    let headers = Headers::new().map_err(|_| "UNAVAILABLE".to_string())?;
    headers
        .set("Accept", "application/json")
        .map_err(|_| "UNAVAILABLE".to_string())?;
    headers
        .set("Content-Type", "application/json")
        .map_err(|_| "UNAVAILABLE".to_string())?;
    if !screen_key.is_empty() {
        headers
            .set("X-Rondclave-Screen", screen_key)
            .map_err(|_| "UNAVAILABLE".to_string())?;
    }

    let body = JSON::stringify(args)
        .ok()
        .and_then(|s| s.as_string())
        .unwrap_or_else(|| "{}".to_string());

    let init = RequestInit::new();
    init.set_method("POST");
    init.set_credentials(RequestCredentials::SameOrigin);
    init.set_cache(RequestCache::NoStore);
    init.set_redirect(RequestRedirect::Error);
    init.set_headers(&headers);
    init.set_body(&JsValue::from_str(&body));

    let controller = if timeout_ms > 0 {
        AbortController::new().ok()
    } else {
        None
    };
    let mut timer_id: Option<f64> = None;
    let mut abort_closure: Option<Closure<dyn FnMut()>> = None;

    if let Some(ctrl) = &controller {
        let signal = ctrl.signal();
        init.set_signal(Some(&signal));
        let ctrl_cb = ctrl.clone();
        let cb = Closure::wrap(Box::new(move || {
            ctrl_cb.abort();
        }) as Box<dyn FnMut()>);
        if let Ok(id) = crate::dom::set_timeout(&win, cb.as_ref().unchecked_ref(), timeout_ms) {
            timer_id = Some(id);
            abort_closure = Some(cb);
        }
    }

    let fetch_result = JsFuture::from(win.fetch_with_str_and_init(path, &init)).await;
    let result = match fetch_result {
        Err(_) => Err("UNAVAILABLE".to_string()),
        Ok(resp_val) => {
            let resp: Response = resp_val.dyn_into().map_err(|_| "UNAVAILABLE".to_string())?;
            let data = match resp.json() {
                Ok(p) => JsFuture::from(p).await.unwrap_or(JsValue::NULL),
                Err(_) => JsValue::NULL,
            };
            if !resp.ok() {
                let err_code = if data.is_object() {
                    Reflect::get(&data, &JsValue::from_str("error"))
                        .ok()
                        .filter(|e| e.is_object())
                        .and_then(|e| Reflect::get(&e, &JsValue::from_str("code")).ok())
                        .and_then(|c| c.as_string())
                        .filter(|s| !s.is_empty())
                } else {
                    None
                };
                if let Some(code) = err_code {
                    Err(code)
                } else {
                    let status = resp.status();
                    let fallback = match status {
                        401 => "UNAUTHORIZED",
                        403 => "FORBIDDEN",
                        404 => "NOT_FOUND",
                        409 if version == 2 => "CONFLICT",
                        s if s >= 500 => "UNAVAILABLE",
                        _ => "INVALID_RESPONSE",
                    };
                    Err(fallback.to_string())
                }
            } else {
                let aborted = controller
                    .as_ref()
                    .map(|c| c.signal().aborted())
                    .unwrap_or(false);
                if data.is_null() || data.is_undefined() || (version == 2 && !data.is_object()) {
                    Err(if aborted {
                        "UNAVAILABLE".to_string()
                    } else {
                        "INVALID_RESPONSE".to_string()
                    })
                } else {
                    Ok(data)
                }
            }
        }
    };

    if let Some(id) = timer_id {
        crate::dom::clear_timeout(&win, id);
    }
    drop(abort_closure);
    result
}

fn is_b64url_str(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 8192
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn b64url_decode(text: &str) -> Result<Uint8Array, String> {
    if !is_b64url_str(text) {
        return Err("INVALID_RESPONSE".to_string());
    }
    let win = web_sys::window().ok_or_else(|| "INVALID_RESPONSE".to_string())?;
    let padded = text.replace('-', "+").replace('_', "/");
    let binary = win
        .atob(&padded)
        .map_err(|_| "INVALID_RESPONSE".to_string())?;
    let bytes: Vec<u8> = binary.chars().map(|c| c as u8).collect();
    let arr = Uint8Array::new_with_length(bytes.len() as u32);
    arr.copy_from(&bytes);
    Ok(arr)
}

fn b64url_encode(buf: &JsValue) -> Result<String, String> {
    let win = web_sys::window().ok_or_else(|| "INVALID_RESPONSE".to_string())?;
    let arr = Uint8Array::new(buf);
    let mut bytes = vec![0u8; arr.length() as usize];
    arr.copy_to(&mut bytes);
    let binary: String = bytes.iter().map(|&b| b as char).collect();
    let b64 = win
        .btoa(&binary)
        .map_err(|_| "INVALID_RESPONSE".to_string())?;
    Ok(b64
        .trim_end_matches('=')
        .replace('+', "-")
        .replace('/', "_"))
}

/// Exact port of `passkey(...)` in `frontend/src/muse/shared.tsx`.
/// Uses `Reflect` for WebAuthn JSON APIs so no extra `web-sys` WebAuthn features are required.
pub async fn passkey(
    screen_getter: impl Fn() -> String,
    version: u8,
    current: impl Fn() -> bool,
    use_lock: impl Fn() -> bool,
    signal: Option<&AbortSignal>,
) -> Result<Option<String>, String> {
    let begin_args = Object::new();
    let _ = Reflect::set(
        &begin_args,
        &JsValue::from_str("mode"),
        &JsValue::from_str("login"),
    );
    let default_timeout = if version == 2 { 12_000 } else { 0 };
    let begin_data = owner_request(
        &screen_getter(),
        version,
        "/auth/begin",
        &begin_args.into(),
        default_timeout,
    )
    .await?;
    if !current() {
        return Ok(None);
    }

    let ticket = Reflect::get(&begin_data, &JsValue::from_str("ticket"))
        .ok()
        .and_then(|v| v.as_string())
        .ok_or_else(|| "INVALID_RESPONSE".to_string())?;
    let options = Reflect::get(&begin_data, &JsValue::from_str("options"))
        .map_err(|_| "INVALID_RESPONSE".to_string())?;
    if !options.is_object() {
        return Err("INVALID_RESPONSE".to_string());
    }

    let global = js_sys::global();
    let pkc = Reflect::get(&global, &JsValue::from_str("PublicKeyCredential")).ok();
    let parse_fn = pkc
        .as_ref()
        .filter(|v| !v.is_undefined() && !v.is_null())
        .and_then(|v| Reflect::get(v, &JsValue::from_str("parseRequestOptionsFromJSON")).ok())
        .filter(|v| v.is_function())
        .map(Function::from);

    let public_key: JsValue = if let Some(parse) = parse_fn {
        parse
            .call1(&pkc.unwrap_or(JsValue::UNDEFINED), &options)
            .map_err(|_| "INVALID_RESPONSE".to_string())?
    } else {
        let cloned = Object::assign(&Object::new(), &Object::from(options.clone()));
        let challenge_str = Reflect::get(&options, &JsValue::from_str("challenge"))
            .ok()
            .and_then(|v| v.as_string())
            .ok_or_else(|| "INVALID_RESPONSE".to_string())?;
        let challenge_bytes = b64url_decode(&challenge_str)?;
        let _ = Reflect::set(
            &cloned,
            &JsValue::from_str("challenge"),
            &challenge_bytes.into(),
        );
        if let Ok(allow) = Reflect::get(&options, &JsValue::from_str("allowCredentials")) {
            if Array::is_array(&allow) {
                let src = Array::from(&allow);
                let out = Array::new();
                for i in 0..src.length() {
                    let item = src.get(i);
                    let id_str = Reflect::get(&item, &JsValue::from_str("id"))
                        .ok()
                        .and_then(|v| v.as_string())
                        .ok_or_else(|| "INVALID_RESPONSE".to_string())?;
                    let id_bytes = b64url_decode(&id_str)?;
                    let c = Object::assign(&Object::new(), &Object::from(item));
                    let _ = Reflect::set(&c, &JsValue::from_str("id"), &id_bytes.into());
                    out.push(&c);
                }
                let _ = Reflect::set(&cloned, &JsValue::from_str("allowCredentials"), &out.into());
            }
        }
        cloned.into()
    };

    let win = web_sys::window().ok_or_else(|| "UNAVAILABLE".to_string())?;
    let nav = win.navigator();
    let creds = Reflect::get(&nav, &JsValue::from_str("credentials"))
        .map_err(|_| "UNAVAILABLE".to_string())?;
    let get_fn = Reflect::get(&creds, &JsValue::from_str("get"))
        .ok()
        .filter(|v| v.is_function())
        .map(Function::from)
        .ok_or_else(|| "UNAVAILABLE".to_string())?;

    let get_opts = Object::new();
    let _ = Reflect::set(&get_opts, &JsValue::from_str("publicKey"), &public_key);
    if let Some(sig) = signal {
        let _ = Reflect::set(&get_opts, &JsValue::from_str("signal"), sig);
    }
    let promise_val = get_fn
        .call1(&creds, &get_opts.into())
        .map_err(|e| code_of(&e))?;
    let promise: Promise = promise_val
        .dyn_into()
        .map_err(|_| "INVALID_RESPONSE".to_string())?;
    let credential = JsFuture::from(promise).await.map_err(|e| code_of(&e))?;

    if !current() {
        return Ok(None);
    }
    if credential.is_null() || credential.is_undefined() || !credential.is_object() {
        return Err("INVALID_RESPONSE".to_string());
    }
    let cred_type = Reflect::get(&credential, &JsValue::from_str("type"))
        .ok()
        .and_then(|v| v.as_string());
    if cred_type.as_deref() != Some("public-key") {
        return Err("INVALID_RESPONSE".to_string());
    }

    let to_json_fn = Reflect::get(&credential, &JsValue::from_str("toJSON"))
        .ok()
        .filter(|v| v.is_function())
        .map(Function::from);
    let response_payload: JsValue = if let Some(to_json) = to_json_fn {
        to_json
            .call0(&credential)
            .map_err(|_| "INVALID_RESPONSE".to_string())?
    } else {
        let r = Reflect::get(&credential, &JsValue::from_str("response"))
            .map_err(|_| "INVALID_RESPONSE".to_string())?;
        let resp_obj = Object::new();
        let _ = Reflect::set(
            &resp_obj,
            &JsValue::from_str("clientDataJSON"),
            &JsValue::from_str(&b64url_encode(
                &Reflect::get(&r, &JsValue::from_str("clientDataJSON"))
                    .map_err(|_| "INVALID_RESPONSE".to_string())?,
            )?),
        );
        let _ = Reflect::set(
            &resp_obj,
            &JsValue::from_str("signature"),
            &JsValue::from_str(&b64url_encode(
                &Reflect::get(&r, &JsValue::from_str("signature"))
                    .map_err(|_| "INVALID_RESPONSE".to_string())?,
            )?),
        );
        let _ = Reflect::set(
            &resp_obj,
            &JsValue::from_str("authenticatorData"),
            &JsValue::from_str(&b64url_encode(
                &Reflect::get(&r, &JsValue::from_str("authenticatorData"))
                    .map_err(|_| "INVALID_RESPONSE".to_string())?,
            )?),
        );
        let user_handle =
            Reflect::get(&r, &JsValue::from_str("userHandle")).unwrap_or(JsValue::NULL);
        let uh_val = if user_handle.is_null() || user_handle.is_undefined() {
            JsValue::NULL
        } else {
            JsValue::from_str(&b64url_encode(&user_handle)?)
        };
        let _ = Reflect::set(&resp_obj, &JsValue::from_str("userHandle"), &uh_val);

        let ext = Reflect::get(&credential, &JsValue::from_str("getClientExtensionResults"))
            .ok()
            .filter(|v| v.is_function())
            .map(Function::from)
            .and_then(|f| f.call0(&credential).ok())
            .unwrap_or_else(|| Object::new().into());

        let out = Object::new();
        let _ = Reflect::set(
            &out,
            &JsValue::from_str("id"),
            &Reflect::get(&credential, &JsValue::from_str("id")).unwrap_or(JsValue::NULL),
        );
        let _ = Reflect::set(
            &out,
            &JsValue::from_str("rawId"),
            &JsValue::from_str(&b64url_encode(
                &Reflect::get(&credential, &JsValue::from_str("rawId"))
                    .map_err(|_| "INVALID_RESPONSE".to_string())?,
            )?),
        );
        let _ = Reflect::set(
            &out,
            &JsValue::from_str("type"),
            &JsValue::from_str("public-key"),
        );
        let _ = Reflect::set(
            &out,
            &JsValue::from_str("authenticatorAttachment"),
            &Reflect::get(&credential, &JsValue::from_str("authenticatorAttachment"))
                .unwrap_or(JsValue::NULL),
        );
        let _ = Reflect::set(&out, &JsValue::from_str("clientExtensionResults"), &ext);
        let _ = Reflect::set(&out, &JsValue::from_str("response"), &resp_obj.into());
        out.into()
    };

    let lock = use_lock();
    let finish_args = Object::new();
    let _ = Reflect::set(
        &finish_args,
        &JsValue::from_str("ticket"),
        &JsValue::from_str(&ticket),
    );
    let _ = Reflect::set(
        &finish_args,
        &JsValue::from_str("response"),
        &response_payload,
    );
    let _ = Reflect::set(
        &finish_args,
        &JsValue::from_str("lock_on_return"),
        &JsValue::from_bool(lock),
    );

    let checked = owner_request(
        &screen_getter(),
        version,
        "/auth/finish",
        &finish_args.into(),
        default_timeout,
    )
    .await?;
    if !current() {
        return Ok(None);
    }
    let status = Reflect::get(&checked, &JsValue::from_str("status"))
        .ok()
        .and_then(|v| v.as_string());
    let sk = Reflect::get(&checked, &JsValue::from_str("screen_key"))
        .ok()
        .and_then(|v| v.as_string())
        .unwrap_or_default();
    if status.as_deref() != Some("signed_in") || (lock && !is_revision(&sk)) {
        return Err("INVALID_RESPONSE".to_string());
    }
    Ok(Some(if lock { sk } else { String::new() }))
}

pub async fn copy_to_clipboard(text: &str) -> Result<(), ()> {
    let win = web_sys::window().ok_or(())?;
    let nav = win.navigator();
    let clipboard = Reflect::get(&nav, &JsValue::from_str("clipboard")).map_err(|_| ())?;
    if clipboard.is_undefined() || clipboard.is_null() {
        return Err(());
    }
    let write_fn = Reflect::get(&clipboard, &JsValue::from_str("writeText"))
        .ok()
        .filter(|v| v.is_function())
        .map(Function::from)
        .ok_or(())?;
    let p_val = write_fn
        .call1(&clipboard, &JsValue::from_str(text))
        .map_err(|_| ())?;
    let p: Promise = p_val.dyn_into().map_err(|_| ())?;
    JsFuture::from(p).await.map(|_| ()).map_err(|_| ())
}

pub fn format_date(lang: &str, epoch_secs: f64, date_style: &str, time_style: &str) -> String {
    let date = Date::new(&JsValue::from_f64(epoch_secs * 1000.0));
    let intl = match Reflect::get(&js_sys::global(), &JsValue::from_str("Intl")) {
        Ok(v) if v.is_object() => v,
        _ => return date.to_iso_string().as_string().unwrap_or_default(),
    };
    let ctor = match Reflect::get(&intl, &JsValue::from_str("DateTimeFormat")) {
        Ok(v) if v.is_function() => Function::from(v),
        _ => return date.to_iso_string().as_string().unwrap_or_default(),
    };
    let opts = Object::new();
    let _ = Reflect::set(
        &opts,
        &JsValue::from_str("dateStyle"),
        &JsValue::from_str(date_style),
    );
    let _ = Reflect::set(
        &opts,
        &JsValue::from_str("timeStyle"),
        &JsValue::from_str(time_style),
    );
    let args = Array::of2(&JsValue::from_str(lang), &opts.into());
    if let Ok(fmt) = Reflect::construct(&ctor, &args) {
        if let Ok(format_fn) = Reflect::get(&fmt, &JsValue::from_str("format")) {
            if format_fn.is_function() {
                if let Ok(res) = Function::from(format_fn).call1(&fmt, date.as_ref()) {
                    if let Some(s) = res.as_string() {
                        return s;
                    }
                }
            }
        }
    }
    date.to_iso_string().as_string().unwrap_or_default()
}

pub fn iso_string(epoch_secs: f64) -> String {
    Date::new(&JsValue::from_f64(epoch_secs * 1000.0))
        .to_iso_string()
        .as_string()
        .unwrap_or_default()
}

pub fn format_number(lang: &str, value: usize) -> String {
    let intl = match Reflect::get(&js_sys::global(), &JsValue::from_str("Intl")) {
        Ok(v) if v.is_object() => v,
        _ => return value.to_string(),
    };
    let ctor = match Reflect::get(&intl, &JsValue::from_str("NumberFormat")) {
        Ok(v) if v.is_function() => Function::from(v),
        _ => return value.to_string(),
    };
    let args = Array::of1(&JsValue::from_str(lang));
    if let Ok(fmt) = Reflect::construct(&ctor, &args) {
        if let Ok(format_fn) = Reflect::get(&fmt, &JsValue::from_str("format")) {
            if format_fn.is_function() {
                if let Ok(res) =
                    Function::from(format_fn).call1(&fmt, &JsValue::from_f64(value as f64))
                {
                    if let Some(s) = res.as_string() {
                        return s;
                    }
                }
            }
        }
    }
    value.to_string()
}

pub const EXPIRY_VALUES: [(&str, &str); 6] = [
    ("3600", "hour"),
    ("86400", "day"),
    ("604800", "week"),
    ("2592000", "month"),
    ("15552000", "halfYear"),
    ("none", "noExpiry"),
];

pub fn build_expiry_options(
    doc: &web_sys::Document,
    select: &HtmlSelectElement,
    selected: &str,
    label_for: impl Fn(&str) -> String,
) -> Vec<HtmlOptionElement> {
    let mut options = Vec::with_capacity(EXPIRY_VALUES.len());
    for &(value, key) in &EXPIRY_VALUES {
        let opt: HtmlOptionElement = doc.create_element("option").unwrap().unchecked_into();
        opt.set_value(value);
        opt.set_text_content(Some(&label_for(key)));
        opt.set_selected(selected == value);
        let _ = select.append_child(&opt);
        options.push(opt);
    }
    options
}

pub fn update_expiry_options(
    options: &[HtmlOptionElement],
    selected: &str,
    label_for: impl Fn(&str) -> String,
) {
    for (opt, &(value, key)) in options.iter().zip(EXPIRY_VALUES.iter()) {
        opt.set_text_content(Some(&label_for(key)));
        opt.set_selected(selected == value);
    }
}

pub fn add_once_listener(
    target: &EventTarget,
    event: &str,
    handler: impl FnOnce(Event) + 'static,
) -> Closure<dyn FnMut(Event)> {
    let opts = AddEventListenerOptions::new();
    opts.set_once(true);
    let handler_slot = Rc::new(RefCell::new(Some(handler)));
    let closure = Closure::wrap(Box::new(move |ev: Event| {
        if let Some(h) = handler_slot.borrow_mut().take() {
            h(ev);
        }
    }) as Box<dyn FnMut(Event)>);
    let _ = target.add_event_listener_with_callback_and_add_event_listener_options(
        event,
        closure.as_ref().unchecked_ref(),
        &opts,
    );
    closure
}

pub fn set_attr(el: &web_sys::Element, name: &str, value: &str) {
    let _ = el.set_attribute(name, value);
}

pub fn create_el<T: JsCast>(doc: &web_sys::Document, tag: &str) -> T {
    doc.create_element(tag).unwrap().unchecked_into()
}
