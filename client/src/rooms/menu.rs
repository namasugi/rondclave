use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;

use crate::dom;
use crate::rooms::archive::archive_page;
use crate::rooms::helpers;
use crate::rooms::state::{
    HoldState, MenuContext, PressState, PressTarget, SharedState, Surface, HOLD_TIME_F64,
    HOLD_TIME_MS,
};
use crate::runtime;

pub fn available(room: &JsValue) -> bool {
    if !room.is_truthy() {
        return false;
    }
    let can_manage = helpers::bool_prop(room, "can_manage") == Some(true);
    let can_pin = helpers::bool_prop(room, "can_pin") == Some(true);
    (can_manage && helpers::is_owner()) || can_pin
}

pub fn find(id: &str, archived_only: bool) -> Option<JsValue> {
    let arr = if archived_only {
        let rows = dom::get(&helpers::archive_state(), "rows");
        if js_sys::Array::is_array(&rows) {
            rows.unchecked_into::<js_sys::Array>()
        } else {
            return None;
        }
    } else {
        helpers::js_rooms_array()
    };
    helpers::object_find_by_id(&arr, id)
}

pub fn reset_menu(state: &SharedState) {
    let (row, motion, dialog) = {
        let mut s = state.borrow_mut();
        let (row, motion) = match s.context.as_mut() {
            Some(ctx) => (ctx.row.clone(), ctx.motion.take()),
            None => (None, None),
        };
        (row, motion, s.actions.dialog.clone())
    };
    if let Some(r) = row {
        let _ = r.remove_attribute("data-context");
    }
    if let Some(m) = motion {
        let _ = dom::call(&m, "cancel", &[]);
    }
    let _ = dialog.remove_attribute("data-menu");
    if let Some(html) = dialog.dyn_ref::<web_sys::HtmlElement>() {
        let style = html.style();
        for prop in ["left", "top", "max-height", "transform-origin"] {
            let _ = style.remove_property(prop);
        }
    }
}

pub fn restore_focus(state: &SharedState, target: Option<&MenuContext>) {
    let Some(target) = target else {
        return;
    };
    let archive_title = state.borrow().archive_title.clone();
    let tile = helpers::all_selector(".room-tile")
        .into_iter()
        .find(|row| helpers::get_dataset(row, "roomId").as_deref() == Some(&target.id));
    let preferred = if target.origin.is_connected() {
        Some(target.origin.clone())
    } else if helpers::matches_selector(&target.origin, ".room-link") {
        tile.as_ref()
            .and_then(|t| t.query_selector(".room-link").ok().flatten())
    } else {
        helpers::all_selector(".room-tile [data-room-action]")
            .into_iter()
            .find(|b| helpers::get_dataset(b, "roomAction").as_deref() == Some(&target.id))
    };

    let focus_target = if let Some(p) = preferred.filter(helpers::has_client_rects) {
        Some(p)
    } else if helpers::is_truthy(&dom::get(&target.room, "archived")) {
        Some(archive_title)
    } else if helpers::dialog_open(&runtime::id("room-drawer")) {
        runtime::find("drawer-fold").or_else(|| {
            runtime::find("sidebar")
                .and_then(|sb| sb.query_selector(".sidebar-head").ok().flatten())
        })
    } else if let Some(manage) = runtime::find("sidebar-manage").filter(helpers::has_client_rects) {
        Some(manage)
    } else {
        runtime::find("open-drawer")
    };

    if let Some(el) = focus_target {
        helpers::focus_no_scroll(&el);
    }
}

pub fn close(state: &SharedState, restore: bool, force: bool) {
    let should_abort = {
        let s = state.borrow();
        s.busy && !force
    };
    if should_abort {
        return;
    }
    {
        let mut s = state.borrow_mut();
        s.clear_hold();
        s.clear_press();
    }
    reset_menu(state);
    let (target, confirm, actions) = {
        let mut s = state.borrow_mut();
        (s.context.take(), s.confirm.clone(), s.actions.clone())
    };
    confirm.close();
    helpers::dialog_close(&actions.dialog);
    helpers::replace_children_empty(&actions.panel);
    actions.title.set_text_content(Some(""));
    actions.status.set_text_content(Some(""));
    helpers::set_hidden(&actions.status, true);
    let _ = actions.dialog.remove_attribute("aria-busy");
    if restore {
        restore_focus(state, target.as_ref());
    }
}

pub fn cancel_button(on_click: impl FnMut() + 'static) -> web_sys::HtmlButtonElement {
    helpers::button(&dom::t("common.cancel"), "quiet room-cancel", on_click)
}

pub fn show(state: &SharedState, surface: &Surface, label: &str, focus: &web_sys::Element) {
    state.borrow_mut().clear_hold();
    surface.title.set_text_content(Some(label));
    helpers::set_hidden(&surface.status, true);
    surface.status.set_text_content(Some(""));
    helpers::dialog_show_modal(&surface.dialog);
    helpers::focus_no_scroll(focus);
}

fn action(
    state: &SharedState,
    label: &str,
    kind: &str,
    mut on_click: impl FnMut(web_sys::HtmlButtonElement) + 'static,
    mark: &str,
) -> web_sys::HtmlButtonElement {
    let holder: std::rc::Rc<std::cell::RefCell<Option<web_sys::HtmlButtonElement>>> =
        std::rc::Rc::new(std::cell::RefCell::new(None));
    let holder_cb = holder.clone();
    let b = helpers::button(label, "room-op", move || {
        if let Some(btn) = holder_cb.borrow().clone() {
            on_click(btn);
        }
    });
    *holder.borrow_mut() = Some(b.clone());
    let ic = helpers::icon(mark);
    let _ = b.prepend_with_node_1(&ic);
    helpers::set_dataset(b.as_ref(), "roomOp", kind);
    if kind == "delete" {
        let _ = b.class_list().add_1("danger");
        let _ = b.set_attribute("aria-haspopup", "dialog");
        let confirm_id = state.borrow().confirm.dialog.id();
        let _ = b.set_attribute("aria-controls", &confirm_id);
    }
    b
}

pub fn place_menu(state: &SharedState, animate: bool) {
    let (d, ctx_id, ctx_row, ctx_x) = {
        let s = state.borrow();
        let Some(ctx) = s.context.as_ref() else {
            return;
        };
        if !helpers::dialog_open(&s.actions.dialog) || !s.actions.dialog.has_attribute("data-menu")
        {
            return;
        }
        (
            s.actions.dialog.clone(),
            ctx.id.clone(),
            ctx.row.clone(),
            ctx.x,
        )
    };

    let row = match ctx_row.filter(|r| r.is_connected()) {
        Some(r) => Some(r),
        None => helpers::all_selector(".room-tile").into_iter().find(|r| {
            r.query_selector("[data-room-action]")
                .ok()
                .flatten()
                .and_then(|el| helpers::get_dataset(&el, "roomAction"))
                .as_deref()
                == Some(&ctx_id)
        }),
    };

    let Some(row) = row else {
        close(state, false, false);
        return;
    };

    if let Some(ctx) = state.borrow_mut().context.as_mut() {
        ctx.row = Some(row.clone());
    }
    let _ = row.set_attribute("data-context", "");

    let win = helpers::window();
    let r = row.get_bounding_client_rect();
    let app = runtime::id("app");
    let box_style = win.get_computed_style(&app).ok().flatten();
    let (safe_top, safe_bottom, pad_left, pad_right) = match box_style {
        Some(st) => {
            let st_top = st.get_property_value("--safe-top").unwrap_or_default();
            let st_bot = st.get_property_value("--bottom").unwrap_or_default();
            let st_pl = st.get_property_value("padding-left").unwrap_or_default();
            let st_pr = st.get_property_value("padding-right").unwrap_or_default();
            (
                f64::max(10.0, helpers::parse_float_or(&st_top, 0.0)),
                f64::max(10.0, helpers::parse_float_or(&st_bot, 0.0)),
                f64::max(10.0, helpers::parse_float_or(&st_pl, 0.0)),
                f64::max(10.0, helpers::parse_float_or(&st_pr, 0.0)),
            )
        }
        None => (10.0, 10.0, 10.0, 10.0),
    };

    let inner_w = win
        .inner_width()
        .ok()
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let inner_h = win
        .inner_height()
        .ok()
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let vv = win.visual_viewport();
    let y = vv
        .as_ref()
        .map(|v| {
            let t = v.offset_top();
            if t.is_nan() {
                0.0
            } else {
                t
            }
        })
        .unwrap_or(0.0);
    let vv_h = vv
        .as_ref()
        .map(|v| {
            let h = v.height();
            if h == 0.0 || h.is_nan() {
                inner_h
            } else {
                h
            }
        })
        .unwrap_or(inner_h);

    let top = y + safe_top;
    let bottom = y + vv_h - safe_bottom;
    let left = pad_left;
    let right = inner_w - pad_right;
    let x = f64::max(left, f64::min(right, ctx_x.unwrap_or(r.right() - 18.0)));

    let Some(d_html) = d.dyn_ref::<web_sys::HtmlElement>() else {
        return;
    };
    let d_style = d_html.style();
    let _ = d_style.set_property("max-height", &format!("{}px", f64::max(0.0, bottom - top)));
    let w = d_html.offset_width() as f64;
    let h = d_html.offset_height() as f64;
    let below = bottom - r.bottom();
    let above = r.top() - top;
    let up = below < h + 4.0 && above > below;
    let edge = if up { r.top() - 4.0 } else { r.bottom() + 4.0 };
    let dy = helpers::clamp(if up { edge - h } else { edge }, top, bottom - h);
    let dx = helpers::clamp(
        x - if ctx_x.is_none() { w - 24.0 } else { w * 0.48 },
        left,
        right - w,
    );
    let _ = d_style.set_property("left", &format!("{dx}px"));
    let _ = d_style.set_property("top", &format!("{dy}px"));
    let origin_x = helpers::clamp(x - dx, 12.0, w - 12.0);
    let origin_y = if up { "100%" } else { "0%" };
    let _ = d_style.set_property("transform-origin", &format!("{origin_x}px {origin_y}"));

    if !animate || helpers::prefers_reduced_motion() {
        return;
    }
    if !dom::get(d.as_ref(), "animate").is_function() {
        return;
    }
    let offset = (r.top() + r.bottom()) / 2.0 - dy - if up { h } else { 0.0 };
    let frames = js_sys::Array::new();
    frames.push(&runtime::obj(&[
        ("opacity", JsValue::from_f64(0.0)),
        ("translate", JsValue::from_str(&format!("0 {offset}px"))),
        ("scale", JsValue::from_str(".7 .22")),
        ("easing", JsValue::from_str("cubic-bezier(.2,.75,.22,1)")),
    ]));
    frames.push(&runtime::obj(&[
        ("opacity", JsValue::from_f64(1.0)),
        ("translate", JsValue::from_str("0 0")),
        ("scale", JsValue::from_str("1 1.018")),
        ("offset", JsValue::from_f64(0.78)),
        ("easing", JsValue::from_str("ease-in-out")),
    ]));
    frames.push(&runtime::obj(&[
        ("opacity", JsValue::from_f64(1.0)),
        ("translate", JsValue::from_str("0 0")),
        ("scale", JsValue::from_str("1")),
    ]));
    let motion = dom::call(
        d.as_ref(),
        "animate",
        &[frames.into(), JsValue::from_f64(255.0)],
    );
    if !motion.is_undefined() && !motion.is_null() {
        if let Some(ctx) = state.borrow_mut().context.as_mut() {
            ctx.motion = Some(motion);
        }
    }
}

pub fn open(
    state: &SharedState,
    id: &str,
    origin: &web_sys::Element,
    from_archive: bool,
    x: Option<f64>,
) {
    if from_archive && (!archive_page(state) || state.borrow().restoring.is_some()) {
        return;
    }
    let Some(room) = find(id, from_archive) else {
        return;
    };
    {
        let s = state.borrow();
        if !available(&room)
            || s.busy
            || helpers::dialog_open(&s.confirm.dialog)
            || helpers::dialog_open(&s.actions.dialog)
        {
            return;
        }
    }
    let row = helpers::closest(origin, ".room-tile");
    let actions = {
        let mut s = state.borrow_mut();
        let token = s.alloc_token();
        s.context = Some(MenuContext {
            token,
            room: room.clone(),
            id: id.to_string(),
            origin: origin.clone(),
            row,
            x,
            motion: None,
        });
        s.actions.clone()
    };

    let mut nodes: Vec<web_sys::Node> = Vec::new();
    let manage = helpers::bool_prop(&room, "can_manage") == Some(true) && helpers::is_owner();
    let archived = helpers::is_truthy(&dom::get(&room, "archived"));
    let pinned = helpers::is_truthy(&dom::get(&room, "pinned"));

    if manage && !archived {
        let st = state.clone();
        let rm = room.clone();
        let b = action(
            state,
            &dom::t("common.newName"),
            "rename",
            move |_| rename(&st, &rm),
            "rename-icon",
        );
        nodes.push(b.into());
    }
    if helpers::bool_prop(&room, "can_pin") == Some(true) {
        let st = state.clone();
        let next_pinned = !pinned;
        let label = if pinned {
            dom::t("room.unpin")
        } else {
            dom::t("room.pin")
        };
        let b = action(
            state,
            &label,
            "pin",
            move |_| {
                let st2 = st.clone();
                let args = runtime::obj(&[("pinned", JsValue::from_bool(next_pinned))]);
                let surface = st2.borrow().actions.clone();
                spawn_local(async move {
                    mutate(&st2, surface, false, "chat_pin_room", args).await;
                });
            },
            "pin-icon",
        );
        nodes.push(b.into());
    }
    if manage {
        if !archived {
            let st = state.clone();
            let b = action(
                state,
                &dom::t("room.archive"),
                "archive",
                move |_| {
                    let st2 = st.clone();
                    let args = runtime::obj(&[("archived", JsValue::from_bool(true))]);
                    let surface = st2.borrow().actions.clone();
                    spawn_local(async move {
                        mutate(&st2, surface, false, "admin_archive_room", args).await;
                    });
                },
                "archive-icon",
            );
            nodes.push(b.into());
        }
        let st = state.clone();
        let rm = room.clone();
        let b = action(
            state,
            &dom::t("common.delete"),
            "delete",
            move |trigger| ask_delete(&st, &rm, trigger.as_ref()),
            "delete-icon",
        );
        nodes.push(b.into());
    }

    let st_close = state.clone();
    let cancel = cancel_button(move || close(&st_close, true, false));
    let _ = cancel.set_attribute("aria-label", &dom::t("common.close"));
    let close_icon = helpers::icon("close-icon");
    helpers::replace_children_slice(cancel.as_ref(), &[close_icon.into()]);
    nodes.push(cancel.into());

    helpers::replace_children_slice(&actions.panel, &nodes);
    let _ = actions.dialog.set_attribute("data-menu", "");
    let room_name = helpers::str_prop(&room, "name").unwrap_or_default();
    show(state, &actions, &room_name, &actions.title);
    place_menu(state, true);
}

fn rename(state: &SharedState, room: &JsValue) {
    reset_menu(state);
    let form = helpers::el("form", "", None);
    let label = helpers::el("label", "", Some(&dom::t("room.name")));
    let input = helpers::el("input", "", None).unchecked_into::<web_sys::HtmlInputElement>();
    input.set_id("rename-room-name");
    input.set_required(true);
    input.set_max_length(80);
    let _ = input.set_attribute("autocomplete", "off");
    let current_name = helpers::str_prop(room, "name").unwrap_or_default();
    input.set_value(&current_name);
    let _ = label.append_child(&input);

    let row = helpers::el("div", "row room-footer", None);
    let save = helpers::el("button", "primary", Some(&dom::t("common.save")))
        .unchecked_into::<web_sys::HtmlButtonElement>();
    save.set_id("rename-room-save");
    save.set_type("submit");
    let st_cancel = state.clone();
    let cancel = cancel_button(move || close(&st_cancel, true, false));
    helpers::set_form_ink(cancel.as_ref(), "common.cancel", "cancel");
    helpers::set_form_ink(save.as_ref(), "common.save", "confirm");
    helpers::append_nodes(&row, &[cancel.into(), save.into()]);
    helpers::append_nodes(&form, &[label.into(), row.into()]);

    let st_submit = state.clone();
    let input_submit = input.clone();
    helpers::set_on_event(&form, "submit", move |e| {
        e.prevent_default();
        let name = input_submit.value().trim().to_string();
        if name.is_empty() {
            input_submit.set_custom_validity(&dom::t("room.nameRequired"));
            let _ = input_submit.report_validity();
            return;
        }
        let st = st_submit.clone();
        let surface = st.borrow().actions.clone();
        let args = runtime::obj(&[("name", JsValue::from_str(&name))]);
        spawn_local(async move {
            mutate(&st, surface, false, "admin_rename_room", args).await;
        });
    });

    let input_in = input.clone();
    helpers::set_on_event(input.as_ref(), "input", move |_| {
        input_in.set_custom_validity("");
    });

    let actions = state.borrow().actions.clone();
    helpers::replace_children_slice(&actions.panel, &[form.into()]);
    show(state, &actions, &dom::t("common.newName"), input.as_ref());
    input.select();
}

async fn mutate(state: &SharedState, surface: Surface, is_confirm: bool, op: &str, args: JsValue) {
    let session = helpers::session_version();
    let (target, busy) = {
        let s = state.borrow();
        (s.context.clone(), s.busy)
    };
    let Some(target) = target else {
        return;
    };
    if !helpers::dialog_open(&surface.dialog) || busy || !helpers::me().is_truthy() {
        return;
    }
    let owner_only = op != "chat_pin_room";
    if owner_only
        && (!helpers::is_owner() || helpers::bool_prop(&target.room, "can_manage") != Some(true))
    {
        return;
    }
    if !owner_only && helpers::bool_prop(&target.room, "can_pin") != Some(true) {
        return;
    }
    let room_version = dom::get(&target.room, "room_version");
    if owner_only && !helpers::is_safe_integer(&room_version) {
        return;
    }

    let data = runtime::obj(&[("room_id", JsValue::from_str(&target.id))]);
    helpers::copy_fields(&data, &args);
    if owner_only {
        dom::set(&data, "expected_version", &room_version);
    }

    state.borrow_mut().busy = true;
    let _ = surface.dialog.set_attribute("aria-busy", "true");
    helpers::set_hidden(&surface.status, true);
    let enabled: Vec<web_sys::Element> = helpers::query_all(&surface.panel, "button,input")
        .into_iter()
        .filter(|node| !helpers::is_element_disabled(node))
        .collect();
    for node in &enabled {
        helpers::set_element_disabled(node, true);
    }

    let api_res = runtime::request("api", &[JsValue::from_str(op), data]).await;
    let result = match api_res {
        Ok(res) => {
            if session != helpers::session_version() {
                // JS finally runs even on early return.
                return;
            }
            if helpers::bool_prop(&res, "ok") != Some(true) {
                Err(helpers::make_error("unconfirmed room action"))
            } else {
                Ok(())
            }
        }
        Err(e) => Err(e),
    };

    match result {
        Ok(()) => {
            let refresh_res = runtime::request("refresh", &[]).await;
            if session == helpers::session_version() {
                match refresh_res {
                    Ok(_) => {
                        close(state, false, true);
                        restore_focus(state, Some(&target));
                        if op == "admin_delete_room" {
                            helpers::notice(&dom::t("room.deleted"));
                        }
                        if op == "chat_pin_room" {
                            let tile =
                                helpers::all_selector(".room-tile")
                                    .into_iter()
                                    .find(|node| {
                                        helpers::get_dataset(node, "roomId").as_deref()
                                            == Some(&target.id)
                                    });
                            let folio =
                                tile.and_then(|t| t.query_selector(".folio").ok().flatten());
                            if let Some(f) = folio {
                                let _ = runtime::try_invoke("pulseInk", &[f.into()]);
                            }
                        }
                        if op == "admin_archive_room" {
                            helpers::notice(&dom::t("room.archivedNotice"));
                            if let Some(alert) = runtime::find("alert") {
                                let frames = js_sys::Array::new();
                                frames.push(&runtime::obj(&[
                                    ("opacity", JsValue::from_f64(0.15)),
                                    ("translate", JsValue::from_str("0 -4px")),
                                ]));
                                frames.push(&runtime::obj(&[
                                    ("opacity", JsValue::from_f64(1.0)),
                                    ("translate", JsValue::from_str("0 0")),
                                ]));
                                let _ = runtime::try_invoke(
                                    "inkMotion",
                                    &[alert.into(), frames.into(), JsValue::from_f64(180.0)],
                                );
                            }
                        }
                    }
                    Err(_) => {
                        close(state, true, true);
                        helpers::notice(&dom::t("room.savedNoRefresh"));
                    }
                }
            }
        }
        Err(error) => {
            let still_same_context = state
                .borrow()
                .context
                .as_ref()
                .map(|c| c.token == target.token)
                .unwrap_or(false);
            if session == helpers::session_version() && still_same_context {
                let changed = helpers::err_code_is(&error, &["CONFLICT", "NOT_FOUND", "FORBIDDEN"])
                    || helpers::err_status(&error).is_none();
                if changed {
                    helpers::run_refresh_bg();
                    let st_cancel = state.clone();
                    let cancel = cancel_button(move || {
                        if is_confirm {
                            cancel_delete(&st_cancel);
                        } else {
                            close(&st_cancel, true, false);
                        }
                    });
                    helpers::replace_children_slice(&surface.panel, &[cancel.clone().into()]);
                    helpers::focus_no_scroll(cancel.as_ref());
                }
                let text = if helpers::err_code_is(&error, &["CONFLICT"]) {
                    dom::t("room.stale")
                } else {
                    helpers::explain(&error)
                };
                surface.status.set_text_content(Some(&text));
                helpers::set_hidden(&surface.status, false);
            }
        }
    }

    if session == helpers::session_version() {
        state.borrow_mut().busy = false;
        let _ = surface.dialog.remove_attribute("aria-busy");
        for node in &enabled {
            helpers::set_element_disabled(node, false);
        }
    }
}

pub fn cancel_delete(state: &SharedState) {
    let confirm = {
        let mut s = state.borrow_mut();
        if s.busy {
            return;
        }
        s.clear_hold();
        s.confirm.clone()
    };
    let st = state.clone();
    let done = wasm_bindgen::closure::Closure::once_into_js(move || {
        close(&st, true, false);
    });
    confirm.dismiss(done);
}

fn ask_delete(state: &SharedState, room: &JsValue, trigger: &web_sys::Element) {
    let (actions_dialog, confirm) = {
        let s = state.borrow();
        let same_room = s
            .context
            .as_ref()
            .map(|c| helpers::is_same_js(&c.room, room))
            .unwrap_or(false);
        if s.busy
            || !helpers::dialog_open(&s.actions.dialog)
            || helpers::dialog_open(&s.confirm.dialog)
            || !same_room
        {
            return;
        }
        (s.actions.dialog.clone(), s.confirm.clone())
    };
    let source: JsValue = trigger.get_bounding_client_rect().into();
    helpers::dialog_close(&actions_dialog);
    reset_menu(state);

    let b = helpers::el("button", "delete-commit room-hold", None);
    b.set_id("hold-room-delete");
    let _ = b.set_attribute("type", "button");
    let _ = b.set_attribute("aria-label", &dom::t("room.holdDeleteLabel"));
    let label = helpers::el("span", "room-hold-label", None);
    label.set_attribute("aria-hidden", "true").ok();
    let idle = helpers::el("span", "room-hold-idle", Some(&dom::t("room.holdDelete")));
    let ready_span = helpers::el(
        "span",
        "room-hold-ready",
        Some(&dom::t("room.releaseDelete")),
    );
    helpers::append_nodes(&label, &[idle.into(), ready_span.into()]);
    helpers::append_nodes(&b, &[helpers::icon("delete-icon").into(), label.into()]);

    let instruction = helpers::el("p", "sr-only", Some(&dom::t("room.holdDeleteInstructions")));
    instruction.set_id("hold-room-instruction");
    let feedback = helpers::el("span", "sr-only", None);
    let _ = feedback.set_attribute("role", "status");
    let _ = b.set_attribute("aria-describedby", "hold-room-instruction");
    let _ = b.set_attribute("aria-keyshortcuts", "Space Enter");

    let arm = {
        let state = state.clone();
        let b = b.clone();
        let feedback = feedback.clone();
        move |pointer: bool, pointer_id: i32, key: String, x: f64, y: f64, at: f64| {
            let token = {
                let mut s = state.borrow_mut();
                if s.hold.is_some() || s.busy || s.confirm.closing() {
                    return;
                }
                s.alloc_token()
            };
            feedback.set_text_content(Some(""));
            let _ = b.set_attribute("data-holding", "");
            let st_timer = state.clone();
            let b_timer = b.clone();
            let fb_timer = feedback.clone();
            let timer = helpers::set_timeout(HOLD_TIME_MS, move || {
                let mut s = st_timer.borrow_mut();
                let Some(h) = s.hold.as_mut() else {
                    return;
                };
                if h.token != token {
                    return;
                }
                h.ready = true;
                let _ = b_timer.set_attribute("data-held", "");
                fb_timer.set_text_content(Some(&dom::t("room.releaseDeleteFeedback")));
            });
            state.borrow_mut().hold = Some(HoldState {
                token,
                button: b.clone(),
                feedback: feedback.clone(),
                pointer,
                pointer_id,
                key,
                x,
                y,
                at,
                ready: false,
                timer: Some(timer),
            });
        }
    };

    let within_button = {
        let b = b.clone();
        move |x: f64, y: f64| -> bool {
            let hit = helpers::element_from_point(x, y);
            helpers::contains_node(&b, hit.as_deref())
        }
    };

    let release_hold = {
        let state = state.clone();
        let b = b.clone();
        let room = room.clone();
        let within_button = within_button.clone();
        move |is_pointer: bool,
              pointer_id: i32,
              button_num: i16,
              key: &str,
              x: f64,
              y: f64,
              at: f64| {
            let complete = {
                let mut s = state.borrow_mut();
                let Some(started) = s.hold.as_ref() else {
                    return;
                };
                if !helpers::is_same_js(started.button.as_ref(), b.as_ref()) {
                    return;
                }
                let matched = if started.pointer {
                    is_pointer && pointer_id == started.pointer_id
                } else {
                    !is_pointer && key == started.key
                };
                if !matched {
                    return;
                }
                let outside = started.pointer
                    && (button_num != 0
                        || !within_button(x, y)
                        || (x - started.x).hypot(y - started.y) > 12.0);
                let ok = started.ready && !outside && (at - started.at) >= HOLD_TIME_F64;
                s.clear_hold();
                ok
            };
            if complete {
                let st = state.clone();
                let confirm_surface = {
                    let s = st.borrow();
                    let same = s
                        .context
                        .as_ref()
                        .map(|c| helpers::is_same_js(&c.room, &room))
                        .unwrap_or(false);
                    if !same {
                        return;
                    }
                    Surface {
                        dialog: s.confirm.dialog.clone(),
                        title: s.confirm.dialog.clone(),
                        panel: s.confirm.panel.clone(),
                        status: s.confirm.status.clone(),
                    }
                };
                let Some(room_id) = helpers::str_prop(&room, "id") else {
                    return;
                };
                let args = runtime::obj(&[("confirm_room_id", JsValue::from_str(&room_id))]);
                spawn_local(async move {
                    mutate(&st, confirm_surface, true, "admin_delete_room", args).await;
                });
            }
        }
    };

    {
        let arm = arm.clone();
        let b_cap = b.clone();
        helpers::set_on_event(&b, "pointerdown", move |e| {
            let Ok(pe) = e.dyn_into::<web_sys::PointerEvent>() else {
                return;
            };
            if !pe.is_primary() || pe.button() != 0 {
                return;
            }
            arm(
                true,
                pe.pointer_id(),
                String::new(),
                pe.client_x() as f64,
                pe.client_y() as f64,
                pe.time_stamp(),
            );
            let _ = b_cap.set_pointer_capture(pe.pointer_id());
        });
    }
    {
        let release = release_hold.clone();
        helpers::set_on_event(&b, "pointerup", move |e| {
            let Ok(pe) = e.dyn_into::<web_sys::PointerEvent>() else {
                return;
            };
            release(
                true,
                pe.pointer_id(),
                pe.button(),
                "",
                pe.client_x() as f64,
                pe.client_y() as f64,
                pe.time_stamp(),
            );
        });
    }
    {
        let st = state.clone();
        let within = within_button.clone();
        helpers::set_on_event(&b, "pointermove", move |e| {
            let Ok(pe) = e.dyn_into::<web_sys::PointerEvent>() else {
                return;
            };
            let should_clear = {
                let s = st.borrow();
                match s.hold.as_ref() {
                    Some(h) if h.pointer && h.pointer_id == pe.pointer_id() => {
                        let x = pe.client_x() as f64;
                        let y = pe.client_y() as f64;
                        !within(x, y) || (x - h.x).hypot(y - h.y) > 12.0
                    }
                    _ => false,
                }
            };
            if should_clear {
                st.borrow_mut().clear_hold();
            }
        });
    }
    for evt in ["pointercancel", "lostpointercapture", "blur"] {
        let st = state.clone();
        helpers::set_on_event(&b, evt, move |_| {
            st.borrow_mut().clear_hold();
        });
    }
    helpers::set_on_event(&b, "contextmenu", |e| e.prevent_default());
    {
        let arm = arm.clone();
        helpers::set_on_event(&b, "keydown", move |e| {
            let Ok(ke) = e.dyn_into::<web_sys::KeyboardEvent>() else {
                return;
            };
            let key = ke.key();
            if (key != " " && key != "Enter") || ke.alt_key() || ke.meta_key() || ke.ctrl_key() {
                return;
            }
            ke.prevent_default();
            if !ke.repeat() {
                arm(false, 0, key, 0.0, 0.0, ke.time_stamp());
            }
        });
    }
    {
        let release = release_hold.clone();
        helpers::set_on_event(&b, "keyup", move |e| {
            let Ok(ke) = e.dyn_into::<web_sys::KeyboardEvent>() else {
                return;
            };
            let key = ke.key();
            if key != " " && key != "Enter" {
                return;
            }
            ke.prevent_default();
            release(false, 0, 0, &key, 0.0, 0.0, ke.time_stamp());
        });
    }
    {
        let st = state.clone();
        let fb = feedback.clone();
        let inst = instruction.clone();
        helpers::set_on_event(&b, "click", move |e| {
            e.prevent_default();
            let detail = e
                .dyn_ref::<web_sys::MouseEvent>()
                .map(|m| m.detail())
                .unwrap_or(0);
            let s = st.borrow();
            if detail == 0 && !s.busy && s.hold.is_none() {
                fb.set_text_content(inst.text_content().as_deref());
            }
        });
    }

    let st_cancel = state.clone();
    let cancel = cancel_button(move || cancel_delete(&st_cancel));
    helpers::replace_children_slice(
        &confirm.panel,
        &[
            cancel.clone().into(),
            b.into(),
            instruction.into(),
            feedback.into(),
        ],
    );
    let room_name = helpers::str_prop(room, "name").unwrap_or_default();
    confirm.show(
        &room_name,
        &dom::t("room.deleteWarning"),
        cancel.as_ref(),
        &source,
    );
}

fn press_target(target: Option<web_sys::Element>) -> Option<PressTarget> {
    let target = target?;
    let tile = helpers::closest(&target, ".room-tile")?;
    let label = helpers::closest(&target, ".room-link,.archive-view")?;
    let action = tile.query_selector("[data-room-action]").ok().flatten()?;
    let opener = if helpers::matches_selector(&label, ".room-link") {
        label
    } else {
        action.clone()
    };
    let id = helpers::get_dataset(&action, "roomAction")?;
    let archived = helpers::get_dataset(&tile, "archived")
        .map(|s| !s.is_empty())
        .unwrap_or(false);
    Some(PressTarget {
        opener,
        tile,
        id,
        archived,
    })
}

pub fn bind_global_listeners(state: &SharedState) {
    let (confirm_dialog, actions_dialog) = {
        let s = state.borrow();
        (s.confirm.dialog.clone(), s.actions.dialog.clone())
    };
    let st_layer = state.clone();
    let dismiss = helpers::make_fn0(move || cancel_delete(&st_layer));
    helpers::store_on_target(confirm_dialog.as_ref(), &dismiss);
    let _ = runtime::try_invoke("bindLayer", &[confirm_dialog.into(), dismiss]);

    let st_cancel = state.clone();
    helpers::listen(actions_dialog.as_ref(), "cancel", move |e| {
        e.prevent_default();
        close(&st_cancel, true, false);
    });

    let st_click = state.clone();
    let ad = actions_dialog.clone();
    helpers::listen(actions_dialog.as_ref(), "click", move |e| {
        if let Some(t) = helpers::event_target_element(&e) {
            if helpers::is_same_js(t.as_ref(), ad.as_ref()) {
                close(&st_click, true, false);
            }
        }
    });

    let win = helpers::window();
    let doc = helpers::document();

    let st_resize = state.clone();
    helpers::listen(win.as_ref(), "resize", move |_| {
        place_menu(&st_resize, false);
    });
    if let Some(vv) = win.visual_viewport() {
        let st_vv = state.clone();
        helpers::listen(vv.as_ref(), "resize", move |_| {
            place_menu(&st_vv, false);
        });
    }

    let st_pd = state.clone();
    helpers::listen_opt(doc.as_ref(), "pointerdown", true, false, move |e| {
        let Ok(pe) = e.dyn_into::<web_sys::PointerEvent>() else {
            return;
        };
        {
            let mut s = st_pd.borrow_mut();
            s.clear_press();
            s.ignore_click = None;
            if !pe.is_primary() && s.hold.is_some() {
                s.clear_hold();
            }
        }
        let client_x = pe.client_x() as f64;
        let client_y = pe.client_y() as f64;
        if !pe.is_primary()
            || pe.pointer_type() != "touch"
            || !helpers::in_app_swipe_area(client_x)
            || helpers::open_dialog_exists("dialog[open]:not(#room-drawer,#management)")
        {
            return;
        }
        let Some(start) = press_target(helpers::event_target_element(pe.as_ref())) else {
            return;
        };
        let token = st_pd.borrow_mut().alloc_token();
        let start_id = start.id.clone();
        let start_opener = start.opener.clone();
        let start_tile = start.tile.clone();
        let start_archived = start.archived;
        let st_timer = st_pd.clone();
        let timer = helpers::set_timeout(500, move || {
            if !helpers::selection_is_collapsed() {
                st_timer.borrow_mut().clear_press();
                return;
            }
            let current = if start_tile.is_connected() {
                Some(PressTarget {
                    opener: start_opener.clone(),
                    tile: start_tile.clone(),
                    id: start_id.clone(),
                    archived: start_archived,
                })
            } else {
                press_target(helpers::element_from_point(client_x, client_y))
            };
            let Some(cur) = current else {
                st_timer.borrow_mut().clear_press();
                return;
            };
            if cur.id != start_id {
                st_timer.borrow_mut().clear_press();
                return;
            }
            {
                let mut s = st_timer.borrow_mut();
                if s.press.as_ref().map(|p| p.token) != Some(token) {
                    return;
                }
                s.ignore_click = Some(cur.id.clone());
                s.clear_press();
            }
            open(
                &st_timer,
                &cur.id,
                &cur.opener,
                cur.archived,
                Some(client_x),
            );
        });
        st_pd.borrow_mut().press = Some(PressState {
            token,
            tile: start.tile,
            id: start.id,
            pointer: pe.pointer_id(),
            x: client_x,
            y: client_y,
            timer: Some(timer),
        });
    });

    let st_pm = state.clone();
    helpers::listen_opt(doc.as_ref(), "pointermove", false, true, move |e| {
        let Ok(pe) = e.dyn_into::<web_sys::PointerEvent>() else {
            return;
        };
        let clear = {
            let s = st_pm.borrow();
            match s.press.as_ref() {
                Some(p) if p.pointer == pe.pointer_id() => {
                    (pe.client_x() as f64 - p.x).hypot(pe.client_y() as f64 - p.y) > 10.0
                }
                _ => false,
            }
        };
        if clear {
            st_pm.borrow_mut().clear_press();
        }
    });

    for evt in ["pointerup", "pointercancel", "visibilitychange"] {
        let st = state.clone();
        helpers::listen_opt(doc.as_ref(), evt, true, false, move |_| {
            st.borrow_mut().clear_press();
        });
    }

    let st_scroll = state.clone();
    helpers::listen_opt(doc.as_ref(), "scroll", true, false, move |e| {
        let clear = {
            let s = st_scroll.borrow();
            match s.press.as_ref() {
                Some(p) => {
                    let target_node = helpers::event_target_node(&e);
                    target_node
                        .map(|n| n.contains(Some(p.tile.as_ref())))
                        .unwrap_or(false)
                }
                None => false,
            }
        };
        if clear {
            st_scroll.borrow_mut().clear_press();
        }
    });

    let st_vis = state.clone();
    helpers::listen(doc.as_ref(), "visibilitychange", move |_| {
        st_vis.borrow_mut().clear_hold();
    });

    let st_blur = state.clone();
    helpers::listen(win.as_ref(), "blur", move |_| {
        let mut s = st_blur.borrow_mut();
        s.clear_press();
        s.clear_hold();
    });

    let st_doc_click = state.clone();
    helpers::listen_opt(doc.as_ref(), "click", true, false, move |e| {
        let ignore = st_doc_click.borrow().ignore_click.clone();
        let Some(ignore_id) = ignore else {
            return;
        };
        let detail = e
            .dyn_ref::<web_sys::MouseEvent>()
            .map(|m| m.detail())
            .unwrap_or(0);
        let pointer_type = e
            .dyn_ref::<web_sys::PointerEvent>()
            .map(|p| p.pointer_type())
            .unwrap_or_default();
        if detail == 0 && pointer_type != "touch" {
            return;
        }
        let target_el = helpers::event_target_element(&e);
        let target_node = helpers::event_target_node(&e);
        let matched_press = press_target(target_el)
            .map(|p| p.id == ignore_id)
            .unwrap_or(false);
        let inside_dialog = {
            let s = st_doc_click.borrow();
            helpers::dialog_open(&s.actions.dialog)
                && helpers::contains_node(&s.actions.dialog, target_node.as_ref())
        };
        if matched_press || inside_dialog {
            e.prevent_default();
            e.stop_immediate_propagation();
            st_doc_click.borrow_mut().ignore_click = None;
        }
    });

    let st_ctx = state.clone();
    helpers::listen(doc.as_ref(), "contextmenu", move |e| {
        let Some(start) = press_target(helpers::event_target_element(&e)) else {
            return;
        };
        e.prevent_default();
        {
            let mut s = st_ctx.borrow_mut();
            s.clear_press();
            s.ignore_click = Some(start.id.clone());
        }
        let x = e
            .dyn_ref::<web_sys::MouseEvent>()
            .map(|m| m.client_x() as f64)
            .filter(|v| *v != 0.0);
        open(&st_ctx, &start.id, &start.opener, start.archived, x);
    });

    let st_kd = state.clone();
    helpers::listen(doc.as_ref(), "keydown", move |e| {
        let Ok(ke) = e.dyn_into::<web_sys::KeyboardEvent>() else {
            return;
        };
        let key = ke.key();
        if key != "ContextMenu" && !(key == "F10" && ke.shift_key()) {
            return;
        }
        let Some(start) = press_target(helpers::event_target_element(ke.as_ref())) else {
            return;
        };
        ke.prevent_default();
        open(&st_kd, &start.id, &start.opener, start.archived, None);
    });
}
