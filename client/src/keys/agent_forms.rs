use std::cell::Cell;
use std::rc::Rc;

use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

use crate::{dom, runtime};

use super::helpers::{
    append_node, el, explain, focus_default, focus_prevent_scroll, get_str, increment_global_u32,
    is_conflict_error, is_disabled, is_inert, is_owner, js_error, make_button, notice,
    promise_void, request_animation_frame_once, run_with_button, set_disabled, set_form_ink,
    set_hidden, set_inert, set_ui_label, strict_eq, ui_option,
};

pub fn edit_agent_name(line: web_sys::Element, id: String) {
    if !is_owner() || line.query_selector("form").ok().flatten().is_some() {
        return;
    }
    let Some(strong) = line.query_selector(".agent-summary strong").ok().flatten() else {
        return;
    };
    let expected_display_name = strong.text_content().unwrap_or_default();

    let form = el("form", "agent-name-form", None);
    let _ = form.set_attribute("data-ink-editor", "");

    let field: web_sys::HtmlInputElement = el("input", "", None).unchecked_into();
    field.set_value(&expected_display_name);
    field.set_autocomplete("off");
    let _ = field.set_attribute("autocapitalize", "none");
    field.set_spellcheck(false);
    field.set_required(true);
    let _ = field.set_attribute(
        "aria-label",
        &dom::tr("participants.agentName", &[("id", JsValue::from_str(&id))]),
    );

    let save = el("button", "primary", None);
    set_form_ink(&save, || dom::t("common.save"), Some("confirm"));

    let status = el("p", "danger", None);
    let _ = status.set_attribute("role", "alert");

    let close = {
        let form_c = form.clone();
        let line_c = line.clone();
        Rc::new(move || {
            form_c.remove();
            if let Ok(Some(actions)) = line_c.query_selector(".agent-actions") {
                set_hidden(&actions, false);
            }
            if let Ok(Some(edit_btn)) = line_c.query_selector(".edit-agent-name") {
                focus_prevent_scroll(&edit_btn);
            }
        })
    };

    let close_cancel = close.clone();
    let cancel = make_button("", "", move || {
        close_cancel();
        JsValue::UNDEFINED
    });
    set_form_ink(&cancel, || dom::t("common.cancel"), Some("cancel"));

    let stale = Rc::new(Cell::new(false));
    let validate = {
        let field_v = field.clone();
        let save_v = save.clone();
        let status_v = status.clone();
        let expected_v = expected_display_name.clone();
        let stale_v = stale.clone();
        Rc::new(move || {
            let name = field_v.value().trim().to_string();
            let too_long = name.chars().count() > 80;
            let is_stale = stale_v.get();
            set_disabled(
                &save_v,
                is_stale || name.is_empty() || name == expected_v || too_long,
            );
            if !is_stale {
                let text = if too_long {
                    dom::t("profile.displayNameTooLong")
                } else {
                    String::new()
                };
                status_v.set_text_content(Some(&text));
            }
        })
    };

    let validate_input = validate.clone();
    dom::listen(field.as_ref(), "input", move |_| {
        validate_input();
    });

    let form_kd = form.clone();
    let close_kd = close.clone();
    dom::listen(form.as_ref(), "keydown", move |event| {
        if let Some(e) = event.dyn_ref::<web_sys::KeyboardEvent>() {
            if e.key() == "Escape" && !e.is_composing() && !is_inert(&form_kd) {
                e.prevent_default();
                close_kd();
            }
        }
    });

    let form_sub = form.clone();
    let field_sub = field.clone();
    let save_sub = save.clone();
    let status_sub = status.clone();
    let line_sub = line.clone();
    let close_sub = close.clone();
    let stale_sub = stale.clone();
    let expected_sub = expected_display_name.clone();
    let id_sub = id.clone();
    dom::listen(form.as_ref(), "submit", move |event| {
        event.prevent_default();
        if !is_owner() || is_inert(&form_sub) || is_disabled(&save_sub) {
            return;
        }
        let display_name = field_sub.value().trim().to_string();
        set_inert(&form_sub, true);

        let form_a = form_sub.clone();
        let save_a = save_sub.clone();
        let status_a = status_sub.clone();
        let line_a = line_sub.clone();
        let close_a = close_sub.clone();
        let stale_a = stale_sub.clone();
        let expected_a = expected_sub.clone();
        let id_a = id_sub.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let payload = runtime::obj(&[
                ("id", JsValue::from_str(&id_a)),
                ("display_name", JsValue::from_str(&display_name)),
                ("expected_display_name", JsValue::from_str(&expected_a)),
            ]);
            match runtime::request("api", &[JsValue::from_str("admin_rename"), payload]).await {
                Ok(result) => {
                    let ok = get_str(&result, "id") == id_a
                        && get_str(&result, "display_name") == display_name;
                    if !ok {
                        if !form_a.is_connected() {
                            return;
                        }
                        set_inert(&form_a, false);
                        stale_a.set(false);
                        status_a.set_text_content(Some(&explain(&js_error("rename"))));
                        return;
                    }
                    increment_global_u32("rosterGeneration");
                    runtime::write("roster", &JsValue::NULL);
                    if !form_a.is_connected() {
                        if runtime::read("active").is_truthy() {
                            let _ = runtime::request("participants", &[JsValue::TRUE]).await;
                        }
                        return;
                    }
                    if let Ok(Some(current)) = line_a.query_selector(".agent-summary strong") {
                        if current.text_content().unwrap_or_default() == expected_a {
                            current.set_text_content(Some(&display_name));
                            let _ = current.set_attribute("title", &display_name);
                        }
                    }
                    close_a();
                    notice(&dom::t("participants.agentNameSaved"));
                }
                Err(error) => {
                    if !form_a.is_connected() {
                        return;
                    }
                    set_inert(&form_a, false);
                    let is_stale = is_conflict_error(&error);
                    stale_a.set(is_stale);
                    let text = if is_stale {
                        dom::t("participants.agentNameStale")
                    } else {
                        explain(&error)
                    };
                    status_a.set_text_content(Some(&text));
                    if !is_stale {
                        return;
                    }
                    set_disabled(&save_a, true);
                }
            }
            let load_agents = runtime::read("loadAgents");
            let _ = wasm_bindgen_futures::JsFuture::from(run_with_button(
                move || {
                    if let Some(f) = load_agents.dyn_ref::<js_sys::Function>() {
                        let res = f.call0(&JsValue::UNDEFINED).unwrap_or(JsValue::UNDEFINED);
                        js_sys::Promise::resolve(&res)
                    } else {
                        js_sys::Promise::resolve(&JsValue::UNDEFINED)
                    }
                },
                None,
            ))
            .await;
        });
    });

    validate();
    let buttons = el("div", "ink-action-pair", None);
    append_node(&buttons, cancel.as_ref());
    append_node(&buttons, save.as_ref());
    append_node(&form, field.as_ref());
    append_node(&form, buttons.as_ref());
    append_node(&form, status.as_ref());
    if let Ok(Some(actions)) = line.query_selector(".agent-actions") {
        set_hidden(&actions, true);
    }
    append_node(&line, form.as_ref());
    focus_default(field.as_ref());
    field.select();
}

pub fn edit_agent_type(line: web_sys::Element, id: String) {
    let people = runtime::read("people");
    let chosen = dom::call(&people, "person", &[]);
    if !is_owner()
        || get_str(&chosen, "id") != id
        || line.query_selector("form").ok().flatten().is_some()
    {
        return;
    }
    let expected_agent_type = get_str(&chosen, "agent_type");
    let form = el("form", "agent-name-form agent-type-form", None);
    let _ = form.set_attribute("data-ink-editor", "");
    let select: web_sys::HtmlSelectElement = el("select", "", None).unchecked_into();
    let label = el("label", "", None);
    set_ui_label(&label, || dom::t("agentType.label"));
    select.set_required(true);

    let choose_opt = ui_option(|| dom::t("common.choose"), "");
    if let Ok(node) = choose_opt.dyn_into::<web_sys::Node>() {
        append_node(select.as_ref(), &node);
    }
    let agent_types = runtime::read("agentTypes");
    if agent_types.is_object() && !agent_types.is_null() {
        let keys = js_sys::Object::keys(agent_types.unchecked_ref::<js_sys::Object>());
        for i in 0..keys.length() {
            if let Some(kind) = keys.get(i).as_string() {
                let kind_label = kind.clone();
                let opt = ui_option(
                    move || {
                        runtime::invoke("agentTypeLabel", &[JsValue::from_str(&kind_label)])
                            .as_string()
                            .unwrap_or_default()
                    },
                    &kind,
                );
                if let Ok(node) = opt.dyn_into::<web_sys::Node>() {
                    append_node(select.as_ref(), &node);
                }
            }
        }
    }
    append_node(&label, select.as_ref());

    let save = el("button", "primary", None);
    set_form_ink(&save, || dom::t("common.save"), Some("confirm"));
    let hint = el("p", "muted", None);
    let feedback = el("p", "danger", None);
    let _ = feedback.set_attribute("role", "alert");
    set_ui_label(&hint, || dom::t("agentType.keepConnections"));

    let actions = match line.query_selector(".agent-actions").ok().flatten() {
        Some(a) => a,
        None => return,
    };

    let close = {
        let form_c = form.clone();
        let actions_c = actions.clone();
        Rc::new(move || {
            form_c.remove();
            set_hidden(&actions_c, false);
            if let Ok(Some(btn)) = actions_c.query_selector(".edit-agent-type") {
                focus_prevent_scroll(&btn);
            }
        })
    };

    let close_cancel = close.clone();
    let cancel = make_button("", "", move || {
        close_cancel();
        JsValue::UNDEFINED
    });
    set_form_ink(&cancel, || dom::t("common.cancel"), Some("cancel"));

    let validate = {
        let select_v = select.clone();
        let save_v = save.clone();
        let expected_v = expected_agent_type.clone();
        Rc::new(move || {
            let val = select_v.value();
            set_disabled(&save_v, val.is_empty() || val == expected_v);
        })
    };

    let validate_change = validate.clone();
    dom::listen(select.as_ref(), "change", move |_| {
        validate_change();
    });

    let form_kd = form.clone();
    let close_kd = close.clone();
    dom::listen(form.as_ref(), "keydown", move |event| {
        if let Some(e) = event.dyn_ref::<web_sys::KeyboardEvent>() {
            if e.key() == "Escape"
                && !e.default_prevented()
                && !e.is_composing()
                && !is_inert(&form_kd)
            {
                e.prevent_default();
                close_kd();
            }
        }
    });

    let form_sub = form.clone();
    let select_sub = select.clone();
    let save_sub = save.clone();
    let feedback_sub = feedback.clone();
    let close_sub = close.clone();
    let id_sub = id.clone();
    let expected_sub = expected_agent_type.clone();
    dom::listen(form.as_ref(), "submit", move |event| {
        event.prevent_default();
        if !is_owner() || is_inert(&form_sub) || is_disabled(&save_sub) {
            return;
        }
        let agent_type = select_sub.value();
        let session = runtime::read("sessionVersion");
        set_inert(&form_sub, true);

        let form_a = form_sub.clone();
        let select_a = select_sub.clone();
        let save_a = save_sub.clone();
        let feedback_a = feedback_sub.clone();
        let close_a = close_sub.clone();
        let id_a = id_sub.clone();
        let expected_a = expected_sub.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let payload = runtime::obj(&[
                ("id", JsValue::from_str(&id_a)),
                ("agent_type", JsValue::from_str(&agent_type)),
                ("expected_agent_type", JsValue::from_str(&expected_a)),
            ]);
            let outcome = match runtime::request(
                "api",
                &[JsValue::from_str("admin_set_agent_type"), payload],
            )
            .await
            {
                Ok(result) => {
                    if get_str(&result, "id") == id_a
                        && get_str(&result, "agent_type") == agent_type
                    {
                        Ok(())
                    } else {
                        Err(js_error("agent type"))
                    }
                }
                Err(err) => Err(err),
            };
            match outcome {
                Ok(()) => {
                    let same_session = strict_eq(&session, &runtime::read("sessionVersion"));
                    let route = dom::call(&runtime::read("settingsView"), "route", &[]);
                    if !same_session || route.as_string().as_deref() != Some("agents") {
                        return;
                    }
                    if form_a.is_connected() {
                        close_a();
                    }
                    let _ = runtime::request("loadAgents", &[]).await;
                    notice(&dom::t("agentType.saved"));
                }
                Err(error) => {
                    if !form_a.is_connected()
                        || !strict_eq(&session, &runtime::read("sessionVersion"))
                    {
                        return;
                    }
                    set_inert(&form_a, false);
                    let stale = is_conflict_error(&error);
                    set_ui_label(&feedback_a, move || {
                        if stale {
                            dom::t("agentType.stale")
                        } else {
                            explain(&error)
                        }
                    });
                    if stale {
                        select_a.set_disabled(true);
                        set_disabled(&save_a, true);
                        let _ = promise_void(async move {
                            let load_agents = runtime::read("loadAgents");
                            let _ = wasm_bindgen_futures::JsFuture::from(run_with_button(
                                move || {
                                    if let Some(f) = load_agents.dyn_ref::<js_sys::Function>() {
                                        let res = f
                                            .call0(&JsValue::UNDEFINED)
                                            .unwrap_or(JsValue::UNDEFINED);
                                        js_sys::Promise::resolve(&res)
                                    } else {
                                        js_sys::Promise::resolve(&JsValue::UNDEFINED)
                                    }
                                },
                                None,
                            ))
                            .await;
                        });
                    }
                }
            }
        });
    });

    let buttons = el("div", "ink-action-pair", None);
    append_node(&buttons, cancel.as_ref());
    append_node(&buttons, save.as_ref());
    append_node(&form, label.as_ref());
    append_node(&form, buttons.as_ref());
    append_node(&form, hint.as_ref());
    append_node(&form, feedback.as_ref());
    set_hidden(&actions, true);
    append_node(&line, form.as_ref());
    // Assign the actual current type on the attached native control before
    // the custom dropdown enhances it at the next mutation checkpoint.
    select.set_value(&expected_agent_type);
    validate();
    // The common renderer enhances newly mounted selects in a microtask.
    let form_raf = form.clone();
    let select_raf: web_sys::Element = select.unchecked_into();
    request_animation_frame_once(move || {
        if form_raf.is_connected() {
            let target = form_raf
                .query_selector(".rclv-select-trigger")
                .ok()
                .flatten()
                .unwrap_or(select_raf);
            focus_prevent_scroll(&target);
        }
    });
}
