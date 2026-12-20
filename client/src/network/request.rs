use std::cell::Cell;
use std::rc::Rc;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{future_to_promise, JsFuture};

use super::{
    accept_screen_key_impl, error_message_for_code, error_with_code, is_valid_ttl_token, js_error,
    js_to_string, js_type_error, session_message_callback, try_call_method,
};
use crate::dom;
use crate::runtime;

struct RequestGuard {
    abort: web_sys::AbortController,
    timeout_id: JsValue,
    cancelled: Rc<Cell<bool>>,
    timer_cb: Option<Closure<dyn FnMut()>>,
}

impl Drop for RequestGuard {
    fn drop(&mut self) {
        self.cancelled.set(true);
        js_clear_timeout(&self.timeout_id);
        self.timer_cb.take();
        delete_request(&self.abort);
    }
}

fn js_set_timeout(cb: &js_sys::Function, timeout_ms: &JsValue) -> Result<JsValue, JsValue> {
    let global = js_sys::global();
    let func_val = js_sys::Reflect::get(&global, &JsValue::from_str("setTimeout"))?;
    let func = func_val
        .dyn_ref::<js_sys::Function>()
        .ok_or_else(|| js_type_error("setTimeout is not a function"))?;
    let args = js_sys::Array::of2(cb.as_ref(), timeout_ms);
    js_sys::Reflect::apply(func, &global, &args)
}

fn js_clear_timeout(handle: &JsValue) {
    if handle.is_undefined() || handle.is_null() {
        return;
    }
    let global = js_sys::global();
    if let Ok(func_val) = js_sys::Reflect::get(&global, &JsValue::from_str("clearTimeout")) {
        if let Some(func) = func_val.dyn_ref::<js_sys::Function>() {
            let args = js_sys::Array::of1(handle);
            let _ = js_sys::Reflect::apply(func, &global, &args);
        }
    }
}

fn add_request(abort: &web_sys::AbortController) {
    let reqs = runtime::read("requests");
    if let Some(set) = reqs.dyn_ref::<js_sys::Set>() {
        set.add(abort.as_ref());
    } else {
        dom::call(&reqs, "add", &[abort.clone().into()]);
    }
}

fn delete_request(abort: &web_sys::AbortController) {
    let reqs = runtime::read("requests");
    if let Some(set) = reqs.dyn_ref::<js_sys::Set>() {
        set.delete(abort.as_ref());
    } else {
        dom::call(&reqs, "delete", &[abort.clone().into()]);
    }
}

fn timeout_ms_arg(val: &JsValue) -> JsValue {
    if val.is_undefined() {
        JsValue::from_f64(20_000.0)
    } else {
        val.clone()
    }
}

fn header_get(headers: &web_sys::Headers, name: &str) -> JsValue {
    headers
        .get(name)
        .ok()
        .flatten()
        .map(JsValue::from)
        .unwrap_or(JsValue::NULL)
}

fn handle_access_changed() -> Result<(), JsValue> {
    let next_session = runtime::read("sessionVersion").as_f64().unwrap_or(0.0) + 1.0;
    runtime::write("sessionVersion", &JsValue::from_f64(next_session));
    let next_sync = runtime::read("syncVersion").as_f64().unwrap_or(0.0) + 1.0;
    runtime::write("syncVersion", &JsValue::from_f64(next_sync));

    let reqs = runtime::read("requests");
    let snapshot = js_sys::Array::from(&reqs);
    for i in 0..snapshot.length() {
        let req = snapshot.get(i);
        let _ = try_call_method(&req, "abort", &[]);
    }

    let room_management = runtime::read("roomManagement");
    try_call_method(&room_management, "reset", &[])?;
    let rooms = runtime::read("rooms");
    runtime::try_invoke("discardAccess", &[rooms, JsValue::TRUE])?;
    runtime::write("rooms", &js_sys::Array::new().into());
    runtime::write("roomsRevision", &JsValue::UNDEFINED);
    runtime::write("watchState", &JsValue::UNDEFINED);
    runtime::try_invoke("drawRooms", &[])?;
    if runtime::read("deltaEnabled").is_truthy() {
        runtime::try_invoke("stopDelta", &[])?;
        runtime::try_invoke("retryDelta", &[JsValue::from_f64(0.0)])?;
    }
    Ok(())
}

fn enrich_response(path: &str, res: &web_sys::Response, out: &JsValue) -> Result<(), JsValue> {
    let headers = res.headers();
    if path == "/api/chat_whoami" && !out.is_null() && out.is_object() {
        let rel_hdr = header_get(&headers, "X-Rondclave-Release");
        let web_rel = runtime::try_invoke("releaseFrom", &[rel_hdr])?;
        let proto = runtime::try_invoke("liveProtocol", &[JsValue::from(res)])?;
        let hint = runtime::try_invoke("hintFor", &[proto])?;
        dom::set(out, "web_release", &web_rel);
        dom::set(out, "hint_transport", &hint);
    } else if path == "/api/browser_sync" {
        let person = dom::get(out, "person");
        if person.is_truthy() {
            let rel_hdr = header_get(&headers, "X-Rondclave-Release");
            let web_rel = runtime::try_invoke("releaseFrom", &[rel_hdr])?;
            let proto = runtime::try_invoke("liveProtocol", &[JsValue::from(res)])?;
            dom::set(&person, "web_release", &web_rel);
            dom::set(out, "live_protocol", &proto);
        }
    }
    Ok(())
}

fn maybe_schedule_ttl(path: &str, res: &web_sys::Response) -> Result<(), JsValue> {
    if !runtime::read("me").is_truthy() || !path.starts_with("/api/") {
        return Ok(());
    }
    let Ok(Some(raw)) = res.headers().get("X-Rondclave-Session-TTL") else {
        return Ok(());
    };
    let trimmed = raw.trim();
    if !is_valid_ttl_token(trimmed) {
        return Ok(());
    }
    let Ok(ttl_u64) = trimmed.parse::<u64>() else {
        return Ok(());
    };
    let ttl_val = JsValue::from_f64(ttl_u64 as f64);
    let max_ttl = runtime::read("MAX_SESSION_TTL_S")
        .as_f64()
        .unwrap_or(f64::NAN);
    if js_sys::Number::is_safe_integer(&ttl_val)
        && (ttl_u64 as f64) >= 1.0
        && (ttl_u64 as f64) <= max_ttl
    {
        runtime::try_invoke("scheduleSessionExpiry", &[ttl_val])?;
    }
    Ok(())
}

struct PreparedRequest {
    path: String,
    data: JsValue,
    check_session_on_denied: bool,
    rekey: JsValue,
    session: JsValue,
    proof: JsValue,
    passkey: JsValue,
    session_read: bool,
    fetch_promise: js_sys::Promise,
    guard: RequestGuard,
}

fn prepare_request(
    path: String,
    data: JsValue,
    options: JsValue,
) -> Result<PreparedRequest, JsValue> {
    if options.is_null() {
        return Err(js_type_error("Cannot destructure property of null"));
    }
    let check_session_val = dom::get(&options, "checkSessionOnDenied");
    let check_session_on_denied = if check_session_val.is_undefined() {
        false
    } else {
        check_session_val.is_truthy()
    };
    let rekey = dom::get(&options, "rekey");
    let timeout_ms = timeout_ms_arg(&dom::get(&options, "timeoutMs"));

    // Even requests started during a rotation could carry the *old* cookie.
    // Refuse ordinary actions before fetch; don't queue/replay them later.
    let passkey_rekey = runtime::read("passkeyRekey");
    let rekey_path_allowed = path == "/auth/finish" || path == "/api/chat_whoami";
    if (passkey_rekey.is_truthy() || rekey.is_truthy())
        && (rekey != passkey_rekey || !rekey_path_allowed)
    {
        return Err(error_with_code(
            &dom::t("security.savingPasskey"),
            &JsValue::from_str("PASSKEY_SAVING"),
            None,
        ));
    }

    let session = runtime::read("sessionVersion");
    let proof = runtime::read("screenKey");
    let passkey = runtime::read("passkeyEpoch");
    let session_read = path == "/api/browser_sync" || path == "/api/chat_whoami";

    if runtime::read("changingLock").is_truthy() && path != "/api/session_lock" {
        return Err(js_error("rekey"));
    }

    let headers = web_sys::Headers::new()?;
    headers.set("Content-Type", "application/json")?;
    if proof.is_truthy() && !path.starts_with("/auth/sso/") {
        if let Some(proof_str) = proof.as_string() {
            headers.set("X-Rondclave-Screen", &proof_str)?;
        }
    }

    let payload = if path == "/auth/finish" && runtime::read("lockEnabled").is_truthy() {
        let copy = js_sys::Object::new();
        if data.is_object() && !data.is_null() {
            let _ = js_sys::Object::assign(&copy, data.unchecked_ref::<js_sys::Object>());
        }
        dom::set(copy.as_ref(), "lock_on_return", &JsValue::TRUE);
        copy.into()
    } else {
        data
    };

    let window = web_sys::window().ok_or_else(|| js_error("window unavailable"))?;
    let abort = web_sys::AbortController::new()?;
    add_request(&abort);

    let cancelled = Rc::new(Cell::new(false));
    let cancelled_cb = cancelled.clone();
    let abort_for_timer = abort.clone();
    let timer_cb = Closure::wrap(Box::new(move || {
        if cancelled_cb.get() {
            return;
        }
        cancelled_cb.set(true);
        abort_for_timer.abort();
    }) as Box<dyn FnMut()>);
    let timeout_id = match js_set_timeout(timer_cb.as_ref().unchecked_ref(), &timeout_ms) {
        Ok(id) => id,
        Err(err) => {
            cancelled.set(true);
            drop(timer_cb);
            delete_request(&abort);
            return Err(err);
        }
    };
    let guard = RequestGuard {
        abort: abort.clone(),
        timeout_id,
        cancelled,
        timer_cb: Some(timer_cb),
    };

    let body_val = js_sys::JSON::stringify(&payload)?;
    let init = web_sys::RequestInit::new();
    init.set_method("POST");
    init.set_credentials(web_sys::RequestCredentials::SameOrigin);
    init.set_cache(web_sys::RequestCache::NoStore);
    init.set_redirect(web_sys::RequestRedirect::Error);
    init.set_headers(&headers);
    if !body_val.is_undefined() {
        init.set_body(&body_val);
    }
    init.set_signal(Some(&abort.signal()));

    let fetch_promise = window.fetch_with_str_and_init(&path, &init);

    Ok(PreparedRequest {
        path,
        data: payload,
        check_session_on_denied,
        rekey,
        session,
        proof,
        passkey,
        session_read,
        fetch_promise,
        guard,
    })
}

pub(crate) fn request_start(path: String, data: JsValue, options: JsValue) -> js_sys::Promise {
    let prepared = match prepare_request(path, data, options) {
        Ok(p) => p,
        Err(err) => return js_sys::Promise::reject(&err),
    };
    future_to_promise(async move {
        let PreparedRequest {
            path,
            data,
            check_session_on_denied,
            rekey,
            session,
            proof,
            passkey,
            session_read,
            fetch_promise,
            guard,
        } = prepared;
        let _guard = guard;

        let stale = || {
            runtime::read("sessionVersion") != session
                || runtime::read("screenKey") != proof
                || (session_read && runtime::read("passkeyEpoch") != passkey)
        };

        let res: web_sys::Response = JsFuture::from(fetch_promise).await?.dyn_into()?;
        // The result of a request sent with the pre-enrollment credential
        // cannot settle the replacement session. Ordinary requests still get
        // a rejection; only a current-credential 401 can sign this tab out.
        if stale() || (res.status() == 401 && runtime::read("passkeyEpoch") != passkey) {
            return Err(js_error("expired"));
        }
        if res.status() == 401 && runtime::read("me").is_truthy() {
            // A failed assertion/attestation can be refused independently of the
            // signed-in session. Probe the session before closing Settings/drafts.
            if check_session_on_denied {
                let probe_opts = runtime::obj(&[("rekey", rekey.clone())]);
                let probe_promise = request_start(
                    "/api/chat_whoami".to_string(),
                    js_sys::Object::new().into(),
                    probe_opts,
                );
                JsFuture::from(probe_promise).await?;
                if stale() || runtime::read("passkeyEpoch") != passkey {
                    return Err(js_error("expired"));
                }
            } else {
                let _ = runtime::try_invoke("endSession", &[session_message_callback(true)]);
                return Err(js_error("expired"));
            }
        }

        let json_promise = res.json()?;
        let out = JsFuture::from(json_promise).await?;
        if stale() {
            return Err(js_error("expired"));
        }
        let out_error = dom::get(&out, "error");
        if !res.ok() || out_error.is_truthy() {
            let code = dom::get(&out_error, "code");
            let code_str = code.as_string();
            let has_cache_or_viewer =
                dom::get(&data, "cache").is_truthy() || dom::get(&data, "viewer").is_truthy();
            let status = res.status();
            let is_access_changed = code_str.as_deref() == Some("ACCESS_CHANGED");
            if has_cache_or_viewer && (status == 403 || status == 404 || is_access_changed) {
                // Don't wait for a second, possibly offline, refresh to hide a
                // revoked grant. The generation changes even on a rapid re-invite.
                if is_access_changed {
                    handle_access_changed()?;
                } else {
                    runtime::try_invoke("dropCache", &[])?;
                }
                runtime::try_invoke("invalidate", &[JsValue::from_f64(0.0)])?;
            }
            return Err(error_with_code(
                &error_message_for_code(&code),
                &code,
                Some(status),
            ));
        }

        if path == "/auth/finish"
            && dom::get(&out, "status").as_string().as_deref() == Some("signed_in")
        {
            accept_screen_key_impl(&out, runtime::read("lockEnabled").is_truthy())?;
            runtime::try_invoke("dropCache", &[])?;
        }
        enrich_response(&path, &res, &out)?;
        maybe_schedule_ttl(&path, &res)?;
        Ok(out)
    })
}

pub(crate) fn api_start(op: JsValue, data: JsValue) -> js_sys::Promise {
    let payload = if data.is_undefined() {
        js_sys::Object::new().into()
    } else {
        data
    };
    let path = format!("/api/{}", js_to_string(&op));
    request_start(path, payload, JsValue::UNDEFINED)
}

#[wasm_bindgen(js_name = "api")]
pub fn api(op: JsValue, data: JsValue) -> js_sys::Promise {
    api_start(op, data)
}

#[wasm_bindgen(js_name = "request")]
pub fn request(path: JsValue, data: JsValue, options: JsValue) -> js_sys::Promise {
    request_start(js_to_string(&path), data, options)
}
