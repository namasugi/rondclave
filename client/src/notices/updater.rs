use std::cell::RefCell;

use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;
use web_sys::Element;

use super::inbox::draw_badge;
use super::{
    api_call, dialog_open, element_by_id, inbox_open, input_value, is_strict_eq, offset_height,
    session_version, set_disabled, set_hidden, t_or_arg,
};
use crate::dom::{self, get, set};
use crate::runtime::{find, invoke, obj, read};

#[derive(Default)]
struct UpdaterState {
    running: Option<JsValue>,
    latest: Option<JsValue>,
    busy: bool,
    card: Option<Element>,
    apply: Option<Element>,
    apply_notice: Option<Element>,
    settings_status: Option<Element>,
}

thread_local! {
    static UPDATER: RefCell<UpdaterState> = RefCell::new(UpdaterState::default());
}

fn release_label(release: &JsValue) -> String {
    let version = get(release, "version").as_string().unwrap_or_default();
    let build = get(release, "build").as_string().unwrap_or_default();
    let short_build: String = build.chars().take(8).collect();
    format!("v{version} · {short_build}")
}

fn build_of(release: Option<&JsValue>) -> Option<String> {
    let rel = release?;
    if rel.is_null() || rel.is_undefined() {
        return None;
    }
    get(rel, "build").as_string()
}

pub(crate) fn available() -> bool {
    let me = read("me");
    if !me.is_truthy() {
        return false;
    }
    UPDATER.with(|cell| {
        let state = cell.borrow();
        let Some(ref running) = state.running else {
            return false;
        };
        let Some(ref latest) = state.latest else {
            return false;
        };
        if latest.is_null() || latest.is_undefined() {
            return false;
        }
        !is_strict_eq(&get(latest, "build"), &get(running, "build"))
    })
}

fn set_status(key: Option<&str>, variables: Option<JsValue>) {
    let message = match key {
        Some(k) => {
            if let Some(ref vars) = variables {
                if vars.is_object() && !vars.is_null() {
                    let version = get(vars, "version");
                    if !version.is_undefined() {
                        t_or_arg(k, &[("version", version)])
                    } else {
                        t_or_arg(k, &[])
                    }
                } else {
                    t_or_arg(k, &[])
                }
            } else {
                t_or_arg(k, &[])
            }
        }
        None => String::new(),
    };
    let settings_status = UPDATER.with(|cell| cell.borrow().settings_status.clone());
    if let Some(el) = settings_status {
        el.set_text_content(Some(&message));
        set_hidden(&el, message.is_empty());
    }
    let arg = match key {
        Some(k) => obj(&[
            ("key", JsValue::from_str(k)),
            ("variables", variables.unwrap_or(JsValue::UNDEFINED)),
        ]),
        None => JsValue::UNDEFINED,
    };
    dom::call(&read("layersView"), "setReleaseStatus", &[arg]);
}

fn render() {
    let (card, running, latest, busy, apply) = UPDATER.with(|cell| {
        let state = cell.borrow();
        (
            state.card.clone(),
            state.running.clone(),
            state.latest.clone(),
            state.busy,
            state.apply.clone(),
        )
    });
    let (Some(card), Some(running)) = (card, running) else {
        return;
    };
    let update = available();
    set_hidden(&card, !read("me").is_truthy());
    if let Some(current) = find("current-release") {
        current.set_text_content(Some(&release_label(&running)));
    }
    let next_label = if update {
        latest.as_ref().map(release_label).unwrap_or_default()
    } else {
        String::new()
    };
    dom::call(
        &read("layersView"),
        "setRelease",
        &[JsValue::from_str(&next_label), JsValue::from_bool(busy)],
    );
    dom::call(
        &read("settingsView"),
        "releaseLabel",
        &[JsValue::from_str(if update {
            "release.apply"
        } else {
            "release.check"
        })],
    );
    if let Some(apply_el) = apply {
        set_disabled(&apply_el, busy);
    }
}

pub(crate) fn observe(release: JsValue) {
    let (changed, height) = UPDATER.with(|cell| {
        let mut state = cell.borrow_mut();
        let prev_build = build_of(state.latest.as_ref());
        let next_build = build_of(Some(&release));
        let changed = prev_build != next_build;
        let height = if inbox_open() && changed {
            offset_height(&element_by_id("inbox-card"))
        } else {
            0.0
        };
        state.latest = if release.is_null() || release.is_undefined() {
            None
        } else {
            Some(release)
        };
        (changed, height)
    });
    if changed {
        if available() {
            let label = UPDATER.with(|cell| {
                cell.borrow()
                    .latest
                    .as_ref()
                    .map(release_label)
                    .unwrap_or_default()
            });
            set_status(
                Some("release.nowServing"),
                Some(obj(&[("version", JsValue::from_str(&label))])),
            );
        } else {
            set_status(None, None);
        }
    }
    render();
    draw_badge();
    if height != 0.0 {
        dom::call(&read("inboxMotion"), "resize", &[JsValue::from_f64(height)]);
    }
}

pub(crate) fn reset() {
    UPDATER.with(|cell| {
        let mut state = cell.borrow_mut();
        state.latest = None;
        state.busy = false;
    });
    set_status(None, None);
    render();
}

fn unsaved() -> bool {
    let drafts = read("drafts");
    let values = dom::call(&drafts, "values", &[]);
    if let Ok(Some(iter)) = js_sys::try_iter(&values) {
        for next in iter.flatten() {
            let files = get(&next, "files");
            let has_files = get(&files, "length").as_f64().unwrap_or(0.0) > 0.0;
            if get(&next, "body").is_truthy()
                || has_files
                || get(&next, "reply").is_truthy()
                || get(&next, "quote").is_truthy()
                || get(&next, "sending").is_truthy()
                || get(&next, "attempt").is_truthy()
            {
                return true;
            }
        }
    }
    if read("composing").is_truthy()
        || !input_value(&element_by_id("body")).is_empty()
        || read("createAttempt").is_truthy()
        || read("creating").is_truthy()
    {
        return true;
    }
    let create_dialog = read("createDialog");
    if create_dialog.dyn_ref::<Element>().is_some_and(dialog_open)
        && (!input_value(&element_by_id("room-name")).is_empty()
            || !input_value(&element_by_id("topic")).is_empty())
    {
        return true;
    }
    if crate::profile::has_pending_avatar() {
        return true;
    }
    let account_draft = read("accountDraft");
    if account_draft.is_truthy() {
        let name = input_value(&element_by_id("profile-name"));
        let handle = input_value(&element_by_id("profile-handle"));
        let expected_name = get(&account_draft, "expected_display_name");
        let expected_handle = get(&account_draft, "expected_handle");
        if !is_strict_eq(&JsValue::from_str(&name), &expected_name)
            || !is_strict_eq(&JsValue::from_str(&handle), &expected_handle)
        {
            return true;
        }
    }
    if let Some(pending) = find("pending-invites") {
        if let Ok(nodes) = pending.query_selector_all(".approval-number") {
            for i in 0..nodes.length() {
                if let Some(node) = nodes.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                    if !input_value(&node).is_empty() {
                        return true;
                    }
                }
            }
        }
    }
    false
}

fn choose() {
    let can_start = UPDATER.with(|cell| {
        let state = cell.borrow();
        state.running.is_some() && !state.busy && read("me").is_truthy()
    });
    if !can_start {
        return;
    }
    let requested_update = available();
    UPDATER.with(|cell| {
        cell.borrow_mut().busy = true;
    });
    let session = session_version();
    set_status(Some("common.checking"), None);
    render();
    spawn_local(async move {
        let res = api_call("chat_whoami", None).await;
        match res {
            Ok(person) => {
                let me = read("me");
                if !is_strict_eq(&session_version(), &session)
                    || !is_strict_eq(&get(&person, "id"), &get(&me, "id"))
                    || !is_strict_eq(&get(&person, "role"), &get(&me, "role"))
                {
                    if is_strict_eq(&session_version(), &session) {
                        UPDATER.with(|cell| cell.borrow_mut().busy = false);
                        render();
                    }
                    return;
                }
                let web_release = get(&person, "web_release");
                observe(web_release.clone());
                if !web_release.is_truthy() {
                    set_status(Some("release.versionUnavailable"), None);
                } else if !available() {
                    set_status(Some("release.upToDate"), None);
                } else if !requested_update {
                    // Nothing further to do until user explicitly applies.
                } else if unsaved() {
                    set_status(Some("release.unsaved"), None);
                } else if let Some(window) = web_sys::window() {
                    let _ = window.location().reload();
                }
            }
            Err(_) => {
                if is_strict_eq(&session_version(), &session) {
                    set_status(Some("release.checkFailed"), None);
                }
            }
        }
        if is_strict_eq(&session_version(), &session) {
            UPDATER.with(|cell| {
                cell.borrow_mut().busy = false;
            });
            render();
        }
    });
}

pub(crate) fn install_app_updater() -> JsValue {
    let raw_running = read("runningAppRelease");
    let arg = if raw_running.is_undefined() {
        JsValue::NULL
    } else {
        raw_running
    };
    let parsed = invoke("releaseFrom", &[arg]);
    let running = if parsed.is_truthy() {
        Some(parsed)
    } else {
        None
    };
    let card = find("app-release");
    let apply = find("apply-release");
    let apply_notice = find("apply-noticed-release");
    let settings_status = find("release-status");
    if let (Some(ref apply_el), Some(ref apply_notice_el)) = (&apply, &apply_notice) {
        dom::listen(apply_el.as_ref(), "click", |_| choose());
        dom::listen(apply_notice_el.as_ref(), "click", |_| choose());
    }
    UPDATER.with(|cell| {
        let mut state = cell.borrow_mut();
        state.running = running;
        state.latest = None;
        state.busy = false;
        state.card = card;
        state.apply = apply;
        state.apply_notice = apply_notice;
        state.settings_status = settings_status;
    });

    let api = js_sys::Object::new();
    let avail_fn = Closure::wrap(Box::new(available) as Box<dyn FnMut() -> bool>).into_js_value();
    let observe_fn = Closure::wrap(Box::new(observe) as Box<dyn FnMut(JsValue)>).into_js_value();
    let reset_fn = Closure::wrap(Box::new(reset) as Box<dyn FnMut()>).into_js_value();
    set(api.as_ref(), "available", &avail_fn);
    set(api.as_ref(), "observe", &observe_fn);
    set(api.as_ref(), "reset", &reset_fn);
    api.into()
}
