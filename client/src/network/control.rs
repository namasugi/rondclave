use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{future_to_promise, JsFuture};

use super::request::api_start;
use super::{
    format_js_locale, format_number_locale, js_error, js_to_string, session_message_callback,
    try_call_method,
};
use crate::dom;
use crate::runtime;

const UNITS: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
const KIB: f64 = 1024.0;
const MIB: f64 = 1024.0 * 1024.0;
const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

fn control_note_str(text: &str, hidden: bool) {
    let note = runtime::id("control-note");
    note.set_text_content(Some(text));
    if let Ok(html) = note.dyn_into::<web_sys::HtmlElement>() {
        html.set_hidden(hidden);
    }
}

fn storage_size_f64(bytes: f64) -> String {
    if bytes < KIB {
        return format!("{} B", js_to_string(&JsValue::from_f64(bytes)));
    }
    let unit = if bytes < MIB {
        1
    } else if bytes < GIB {
        2
    } else {
        3
    };
    let scaled = bytes / KIB.powi(unit as i32);
    format!("{} {}", format_number_locale(scaled, Some(1)), UNITS[unit])
}

fn unknown_control_impl() {
    if !runtime::read("me").is_truthy() {
        return;
    }
    runtime::write("controlKnown", &JsValue::FALSE);
    runtime::invoke("clearNotice", &[]);
    let owner = runtime::invoke("isOwner", &[]).is_truthy();
    let status = if owner {
        "common.unknown"
    } else {
        "control.aiUnknown"
    };
    let payload = runtime::obj(&[
        ("owner", owner.into()),
        ("known", false.into()),
        ("resume", false.into()),
        ("paused", false.into()),
        ("action", "control.pause".into()),
        ("status", status.into()),
    ]);
    let sidebar = runtime::read("sidebarView");
    dom::call(&sidebar, "setControl", &[payload]);
    let unknown = dom::t("control.unknown");
    runtime::id("pause-info").set_text_content(Some(&unknown));
    runtime::id("hint").set_text_content(Some(&unknown));
    let check_note = dom::t("control.checkUnknown");
    control_note_str(&check_note, check_note.is_empty());
}

fn show_control_impl(state: &JsValue) -> Result<(), JsValue> {
    let epoch_val = dom::get(state, "epoch");
    if !js_sys::Number::is_safe_integer(&epoch_val) {
        return Err(js_error("control"));
    }
    let epoch = epoch_val.as_f64().unwrap_or(-1.0);
    if epoch < 0.0 {
        return Err(js_error("control"));
    }
    let manual_val = dom::get(state, "manual");
    let quota_val = dom::get(state, "quota");
    let paused_val = dom::get(state, "paused");
    let Some(manual) = manual_val.as_bool() else {
        return Err(js_error("control"));
    };
    let Some(quota) = quota_val.as_bool() else {
        return Err(js_error("control"));
    };
    let storage_full = dom::get(state, "storage_full").is_truthy();
    let prev = runtime::read("control");
    if prev.is_truthy() {
        let prev_epoch = dom::get(&prev, "epoch");
        let prev_manual = dom::get(&prev, "manual");
        if prev_epoch == epoch_val && prev_manual != manual_val {
            return Err(js_error("control"));
        }
        if let Some(pe) = prev_epoch.as_f64() {
            if epoch < pe {
                return Err(js_error("control"));
            }
        }
    }
    let paused = manual || quota || storage_full;
    if paused_val.as_bool() != Some(paused) {
        return Err(js_error("control"));
    }

    runtime::write("control", state);
    runtime::write("controlKnown", &JsValue::TRUE);
    let restricted = quota || storage_full;
    let owner = runtime::try_invoke("isOwner", &[])?.is_truthy();
    let action = if restricted {
        if manual {
            "control.clearManualPause"
        } else {
            "control.setManualPause"
        }
    } else if manual {
        "control.resume"
    } else {
        "control.pause"
    };
    let status = if storage_full {
        "control.storageFull"
    } else if quota {
        "control.quotaGuard"
    } else if manual {
        "control.paused"
    } else {
        "control.postingAllowed"
    };
    let sidebar = runtime::read("sidebarView");
    let control_payload = runtime::obj(&[
        ("owner", owner.into()),
        ("known", true.into()),
        ("resume", manual.into()),
        ("paused", paused.into()),
        ("action", action.into()),
        ("status", status.into()),
    ]);
    try_call_method(&sidebar, "setControl", &[control_payload])?;

    let loc = runtime::try_invoke("locale", &[])?;
    let reset_time = if loc.as_string().as_deref() == Some("ja") {
        "日本時間9時"
    } else {
        "00:00 UTC"
    };
    let mut pause_info = if manual {
        dom::t("control.manualPaused")
    } else if paused {
        dom::t("control.autoPaused")
    } else {
        dom::t("control.postingAllowed")
    };
    if quota {
        pause_info.push(' ');
        pause_info.push_str(&dom::tr(
            "control.quotaReset",
            &[("time", reset_time.into())],
        ));
    }
    if storage_full {
        pause_info.push(' ');
        pause_info.push_str(&dom::t("control.storageRemains"));
    } else if paused {
        pause_info.push(' ');
        pause_info.push_str(&dom::t("control.ownerCanPost"));
    }
    runtime::id("pause-info").set_text_content(Some(&pause_info));

    let guard = dom::get(state, "guard");
    let usage_text = if guard.is_truthy() {
        let est = dom::get(state, "estimated_writes");
        let count = runtime::try_invoke("number", &[est])?;
        let limit = runtime::try_invoke("number", &[guard])?;
        dom::tr(
            "control.writes",
            &[
                ("count", count),
                ("limit", limit),
                ("time", reset_time.into()),
            ],
        )
    } else {
        dom::t("control.quotaGuardOff")
    };
    let usage_el = runtime::id("usage");
    usage_el.set_text_content(Some(&usage_text));

    let storage_bytes_val = dom::get(state, "storage_bytes");
    let storage_limit_val = dom::get(state, "storage_limit");
    if js_sys::Number::is_finite(&storage_bytes_val) && storage_limit_val.is_truthy() {
        let used = storage_size_val(&storage_bytes_val);
        let limit = storage_size_val(&storage_limit_val);
        let label = dom::tr(
            "control.storage",
            &[("used", used.into()), ("limit", limit.into())],
        );
        let span = dom::document().create_element("span")?;
        span.set_class_name("storage");
        span.set_text_content(Some(&label));
        let title = format!(
            "{} / {} B",
            format_js_locale(&storage_bytes_val, None),
            format_js_locale(&storage_limit_val, None)
        );
        if let Ok(html) = span.clone().dyn_into::<web_sys::HtmlElement>() {
            html.set_title(&title);
        }
        let _ = usage_el.append_child(&span);
    }

    let hint_text = if storage_full {
        dom::t("control.postBlocked")
    } else if paused {
        dom::t("control.aiPaused")
    } else {
        String::new()
    };
    runtime::id("hint").set_text_content(Some(&hint_text));

    let mut alerts: Vec<String> = Vec::new();
    let requested = runtime::read("requestedPause");
    if !requested.is_undefined() {
        if requested != manual_val {
            alerts.push(dom::t(if requested.is_truthy() {
                "control.pauseUnconfirmed"
            } else {
                "control.resumeUnconfirmed"
            }));
        } else {
            runtime::write("requestedPause", &JsValue::UNDEFINED);
            let msg = dom::t(if manual {
                "control.pauseConfirmed"
            } else if restricted {
                "control.resumeGuarded"
            } else {
                "control.resumeConfirmed"
            });
            runtime::try_invoke("notice", &[msg.into()])?;
        }
    }
    if storage_full {
        let mut msg = dom::t("control.storagePauseAll");
        if owner {
            msg.push(' ');
            msg.push_str(&dom::t("control.exportToFree"));
        }
        alerts.push(msg);
    }
    let alert_text = alerts.join(" ");
    control_note_str(&alert_text, alert_text.is_empty());

    if runtime::read("active").is_truthy() {
        runtime::try_invoke("updateComposer", &[])?;
    }
    runtime::try_invoke("updateCreate", &[])?;
    Ok(())
}

fn storage_size_val(bytes: &JsValue) -> String {
    if let Some(n) = bytes.as_f64() {
        return storage_size_f64(n);
    }
    let n = super::js_to_number(bytes);
    if n < KIB {
        return format!("{} B", js_to_string(bytes));
    }
    storage_size_f64(n)
}

#[wasm_bindgen(js_name = "controlNote")]
pub fn control_note(text: JsValue) {
    let s = if text.is_null() || text.is_undefined() {
        String::new()
    } else {
        js_to_string(&text)
    };
    control_note_str(&s, !text.is_truthy());
}

#[wasm_bindgen(js_name = "unknownControl")]
pub fn unknown_control() {
    unknown_control_impl();
}

#[wasm_bindgen(js_name = "storageSize")]
pub fn storage_size(bytes: JsValue) -> String {
    storage_size_val(&bytes)
}

#[wasm_bindgen(js_name = "showControl")]
pub fn show_control(state: JsValue) -> Result<(), JsValue> {
    show_control_impl(&state)
}

#[wasm_bindgen(js_name = "checkControl")]
pub fn check_control() -> js_sys::Promise {
    if !runtime::read("me").is_truthy() || runtime::read("controlBusy").is_truthy() {
        return js_sys::Promise::resolve(&JsValue::UNDEFINED);
    }
    let version = runtime::read("controlVersion").as_f64().unwrap_or(0.0) + 1.0;
    runtime::write("controlVersion", &JsValue::from_f64(version));
    let badge_version = runtime::read("inboxVersion");
    let profile_read = runtime::read("accountVersion");
    let req_promise = api_start(
        JsValue::from_str("chat_whoami"),
        js_sys::Object::new().into(),
    );

    future_to_promise(async move {
        let result: Result<JsValue, JsValue> = async {
            let state = JsFuture::from(req_promise).await?;
            if runtime::read("controlVersion").as_f64() != Some(version) {
                return Ok(JsValue::UNDEFINED);
            }
            let me = runtime::read("me");
            if dom::get(&state, "id") != dom::get(&me, "id")
                || dom::get(&state, "role") != dom::get(&me, "role")
            {
                return runtime::try_invoke("endSession", &[session_message_callback(false)]);
            }
            if profile_read == runtime::read("accountVersion") {
                runtime::try_invoke("displayAccount", std::slice::from_ref(&state))?;
            }
            let app_update = runtime::read("appUpdate");
            try_call_method(&app_update, "observe", &[dom::get(&state, "web_release")])?;
            show_control_impl(&state)?;
            let owner = runtime::try_invoke("isOwner", &[])?.is_truthy();
            let inbox = runtime::read("inbox");
            let inbox_open = dom::get(&inbox, "open").is_truthy();
            let settings_view = runtime::read("settingsView");
            let route = try_call_method(&settings_view, "route", &[])?;
            if owner
                && badge_version == runtime::read("inboxVersion")
                && !inbox_open
                && route.as_string().as_deref() != Some("agents")
            {
                let pending = dom::get(&state, "pending_count");
                let mgmt = dom::get(&state, "management_pending_count");
                let mgmt_arg = if mgmt.is_null() || mgmt.is_undefined() {
                    JsValue::from_f64(0.0)
                } else {
                    mgmt
                };
                runtime::try_invoke("showBadge", &[pending, mgmt_arg])?;
            }
            Ok(state)
        }
        .await;

        match result {
            Ok(val) => Ok(val),
            Err(_) => {
                if runtime::read("controlVersion").as_f64() == Some(version) {
                    unknown_control_impl();
                }
                Ok(JsValue::UNDEFINED)
            }
        }
    })
}
