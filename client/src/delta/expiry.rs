use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::{future_to_promise, spawn_local};

use super::timers::{clear_named_timeout, set_named_timeout, TimerSlot};
use super::{
    dom, end_session, is_safe_integer, is_visible, js_eq, js_now, runtime, MAX_SESSION_TTL_S,
    MAX_TIMEOUT_MS,
};

pub(crate) fn clear_session_expiry() {
    clear_named_timeout(TimerSlot::Expiry, "deltaExpiry");
    runtime::write("deltaExpiryDeadline", &JsValue::from_f64(0.0));
}

fn session_matches(session: &JsValue) -> bool {
    runtime::read("me").is_truthy() && js_eq(&runtime::read("sessionVersion"), session)
}

async fn verify_session_expired_impl(session: &JsValue) {
    if !session_matches(session) {
        return;
    }
    let result: Result<(), JsValue> = async {
        let who = runtime::request("api", &[JsValue::from_str("chat_whoami")]).await?;
        let me = runtime::read("me");
        if !me.is_truthy()
            || !js_eq(&runtime::read("sessionVersion"), session)
            || !js_eq(&dom::get(&who, "id"), &dom::get(&me, "id"))
        {
            return Ok(());
        }
        if !runtime::read("deltaExpiryDeadline").is_truthy() {
            let scope = runtime::invoke("viewer", &[]);
            let body = runtime::obj(&[("scope", scope)]);
            let sync = runtime::request("api", &[JsValue::from_str("browser_sync"), body]).await?;
            if session_matches(session) {
                store_delta_expiry(&sync);
            }
        }
        Ok(())
    }
    .await;

    if let Err(err) = result {
        if !session_matches(session) {
            return;
        }
        if js_eq(&dom::get(&err, "status"), &JsValue::from_f64(401.0)) {
            let _ = end_session(true);
            return;
        }
    }
    if session_matches(session) && !runtime::read("deltaExpiryDeadline").is_truthy() {
        runtime::write(
            "deltaExpiryDeadline",
            &JsValue::from_f64(js_now() + 60_000.0),
        );
        arm_session_expiry(session);
    }
}

pub(crate) fn arm_session_expiry(session: &JsValue) {
    clear_named_timeout(TimerSlot::Expiry, "deltaExpiry");
    if !runtime::read("me").is_truthy()
        || !runtime::read("deltaExpiryDeadline").is_truthy()
        || !js_eq(&runtime::read("sessionVersion"), session)
    {
        return;
    }
    let deadline = runtime::read("deltaExpiryDeadline").as_f64().unwrap_or(0.0);
    let remaining = deadline - js_now();
    if remaining <= 0.0 {
        runtime::write("deltaExpiryDeadline", &JsValue::from_f64(0.0));
        let owned = session.clone();
        spawn_local(async move {
            verify_session_expired_impl(&owned).await;
        });
        return;
    }
    let delay = remaining.min(MAX_TIMEOUT_MS);
    let owned = session.clone();
    set_named_timeout(TimerSlot::Expiry, "deltaExpiry", delay, move || {
        arm_session_expiry(&owned);
    });
}

pub(crate) fn schedule_session_expiry(ttl_seconds: &JsValue) {
    if !is_safe_integer(ttl_seconds) {
        return;
    }
    let ttl = ttl_seconds.as_f64().unwrap_or(0.0);
    if !(1.0..=MAX_SESSION_TTL_S).contains(&ttl) {
        return;
    }
    runtime::write(
        "deltaExpiryDeadline",
        &JsValue::from_f64(js_now() + ttl * 1000.0),
    );
    let session = runtime::read("sessionVersion");
    arm_session_expiry(&session);
}

pub(crate) fn store_delta_expiry(first: &JsValue) {
    let ttl = dom::get(first, "session_ttl_s");
    schedule_session_expiry(&ttl);
}

pub(crate) fn schedule_quota_witness(person: &JsValue) {
    clear_named_timeout(TimerSlot::Quota, "deltaQuotaTimer");
    if !js_eq(&dom::get(person, "quota"), &JsValue::TRUE) {
        runtime::write("scopeClockRefresh", &JsValue::FALSE);
        return;
    }
    let ttl_val = dom::get(person, "quota_ttl_s");
    if !is_safe_integer(&ttl_val) {
        return;
    }
    let ttl = ttl_val.as_f64().unwrap_or(0.0);
    if !(1.0..=86_400.0).contains(&ttl) {
        return;
    }
    set_named_timeout(
        TimerSlot::Quota,
        "deltaQuotaTimer",
        ttl * 1000.0 + 300.0,
        || {
            if !runtime::read("deltaEnabled").is_truthy() || !runtime::read("me").is_truthy() {
                return;
            }
            runtime::write("scopeClockRefresh", &JsValue::TRUE);
            if is_visible() {
                super::transport::schedule_delta_scope();
            }
        },
    );
}

#[wasm_bindgen(js_name = "clearSessionExpiry")]
pub fn clear_session_expiry_export() {
    clear_session_expiry();
}

#[wasm_bindgen(js_name = "verifySessionExpired")]
pub fn verify_session_expired_export(session: JsValue) -> js_sys::Promise {
    future_to_promise(async move {
        verify_session_expired_impl(&session).await;
        Ok(JsValue::UNDEFINED)
    })
}

#[wasm_bindgen(js_name = "armSessionExpiry")]
pub fn arm_session_expiry_export(session: JsValue) {
    arm_session_expiry(&session);
}

#[wasm_bindgen(js_name = "scheduleSessionExpiry")]
pub fn schedule_session_expiry_export(ttl_seconds: JsValue) {
    schedule_session_expiry(&ttl_seconds);
}

#[wasm_bindgen(js_name = "storeDeltaExpiry")]
pub fn store_delta_expiry_export(first: JsValue) {
    store_delta_expiry(&first);
}

#[wasm_bindgen(js_name = "scheduleQuotaWitness")]
pub fn schedule_quota_witness_export(person: JsValue) {
    schedule_quota_witness(&person);
}
