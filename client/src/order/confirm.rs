use std::cell::RefCell;
use std::rc::Rc;

use js_sys::{Array, Function, Object};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Element, FocusOptions, HtmlDialogElement, HtmlElement};

use crate::dom::{call, document, get, set};
use crate::order::{el_with, is_nullish, is_truthy, set_hidden};
use crate::runtime::{id, invoke, read};

struct ConfirmState {
    dialog: HtmlDialogElement,
    card: Element,
    paper: Element,
    shade: Element,
    subject: Element,
    warning: Element,
    panel: Element,
    status: Element,
    source: Option<JsValue>,
    closing: bool,
    animations: Vec<JsValue>,
    finish_cb: Option<Closure<dyn FnMut()>>,
}

impl ConfirmState {
    fn can_animate(&self) -> bool {
        !document().hidden()
            && !is_truthy(&get(&read("reducedInkMotion"), "matches"))
            && get(self.card.as_ref(), "animate").is_function()
    }

    fn stop(&mut self) {
        for anim in self.animations.drain(..) {
            set(&anim, "onfinish", &JsValue::NULL);
            let _ = call(&anim, "cancel", &[]);
        }
        self.finish_cb = None;
        let _ = self.card.remove_attribute("data-forming");
    }
}

fn build_frame(
    rect: &JsValue,
    source: &JsValue,
    x: Option<f64>,
    y: Option<f64>,
    extra: &[(&str, JsValue)],
) -> JsValue {
    let args = match (x, y) {
        (Some(xv), Some(yv)) => vec![
            rect.clone(),
            source.clone(),
            JsValue::from_f64(xv),
            JsValue::from_f64(yv),
        ],
        _ => vec![rect.clone(), source.clone()],
    };
    let frame = invoke("toolbarFrame", &args);
    let out = Object::new();
    if let Some(frame_obj) = frame.dyn_ref::<Object>() {
        let _ = Object::assign(&out, frame_obj);
    }
    for (k, v) in extra {
        set(&out, k, v);
    }
    out.into()
}

fn opacity_of(el: &Element) -> String {
    web_sys::window()
        .and_then(|win| win.get_computed_style(el).ok().flatten())
        .and_then(|css| css.get_property_value("opacity").ok())
        .unwrap_or_default()
}

#[wasm_bindgen(js_name = "deletionConfirmation")]
pub fn deletion_confirmation(confirm_id: String, label: String) -> JsValue {
    let dialog_el = el_with("dialog", "delete-confirm", None);
    dialog_el.set_id(&confirm_id);
    let shade = el_with("div", "delete-shade", None);
    let _ = shade.set_attribute("aria-hidden", "true");
    let card = el_with("div", "delete-card", None);
    let paper = el_with("div", "delete-paper", None);
    let heading = el_with("header", "delete-heading", None);
    let title = el_with("h2", "", Some(&label));
    let title_id = format!("{confirm_id}-title");
    title.set_id(&title_id);
    let icon = invoke("icon", &[JsValue::from_str("delete-icon")]);
    if let Some(icon_node) = icon.dyn_ref::<web_sys::Node>() {
        let _ = heading.append_child(icon_node);
    }
    let _ = heading.append_child(&title);

    let subject = el_with("p", "delete-subject", None);
    let subject_id = format!("{confirm_id}-subject");
    subject.set_id(&subject_id);
    let _ = subject.set_attribute("dir", "auto");

    let warning = el_with("p", "delete-warning", None);
    let warning_id = format!("{confirm_id}-warning");
    warning.set_id(&warning_id);

    let panel = el_with("div", "delete-panel", None);
    let status = el_with("p", "danger delete-status", None);
    let _ = status.set_attribute("role", "status");
    set_hidden(&status, true);

    let _ = paper.append_child(&heading);
    let _ = paper.append_child(&subject);
    let _ = paper.append_child(&warning);
    let _ = paper.append_child(&panel);
    let _ = paper.append_child(&status);
    let _ = card.append_child(&paper);
    let _ = dialog_el.append_child(&shade);
    let _ = dialog_el.append_child(&card);
    let _ = dialog_el.set_attribute("aria-labelledby", &title_id);
    let _ = dialog_el.set_attribute("aria-describedby", &format!("{subject_id} {warning_id}"));
    let _ = id("app").append_child(&dialog_el);

    let dialog = dialog_el
        .clone()
        .dyn_into::<HtmlDialogElement>()
        .expect("dialog should be HTMLDialogElement");

    let state = Rc::new(RefCell::new(ConfirmState {
        dialog: dialog.clone(),
        card,
        paper,
        shade,
        subject,
        warning,
        panel: panel.clone(),
        status: status.clone(),
        source: None,
        closing: false,
        animations: Vec::new(),
        finish_cb: None,
    }));

    let handle = Object::new();
    set(&handle, "dialog", dialog_el.as_ref());
    set(&handle, "panel", panel.as_ref());
    set(&handle, "status", status.as_ref());

    // show(target, caution, cancel, from)
    let st = Rc::clone(&state);
    let show_fn = Closure::wrap(Box::new(
        move |target: JsValue, caution: JsValue, cancel: JsValue, from: JsValue| {
            let mut guard = st.borrow_mut();
            guard
                .subject
                .set_text_content(Some(&crate::order::js_value_to_string(&target)));
            guard
                .warning
                .set_text_content(Some(&crate::order::js_value_to_string(&caution)));
            set_hidden(&guard.status, true);
            guard.status.set_text_content(Some(""));

            set(&cancel, "autofocus", &JsValue::TRUE);
            let _ = guard.dialog.show_modal();
            if let Some(cancel_el) = cancel.dyn_ref::<HtmlElement>() {
                let opts = FocusOptions::new();
                opts.set_prevent_scroll(true);
                let _ = cancel_el.focus_with_options(&opts);
            }

            let has_source = !is_nullish(&from)
                && get(&from, "width").as_f64().unwrap_or(0.0) > 0.0
                && get(&from, "height").as_f64().unwrap_or(0.0) > 0.0;
            guard.source = if has_source { Some(from) } else { None };
            if !guard.can_animate() || guard.source.is_none() {
                return;
            }
            let rect = guard.card.get_bounding_client_rect();
            if rect.width() == 0.0 || rect.height() == 0.0 {
                return;
            }
            let rect_val: JsValue = rect.into();
            let source_val = guard.source.clone().unwrap();

            let _ = guard.card.set_attribute("data-forming", "");

            let css = web_sys::window()
                .and_then(|win| win.get_computed_style(&guard.card).ok().flatten());
            let border_radius = css
                .as_ref()
                .and_then(|s| s.get_property_value("border-radius").ok())
                .unwrap_or_default();
            let bg_color = css
                .as_ref()
                .and_then(|s| s.get_property_value("background-color").ok())
                .unwrap_or_default();

            let kf0 = build_frame(
                &rect_val,
                &source_val,
                None,
                None,
                &[("backgroundColor", JsValue::from_str("var(--red-dim)"))],
            );
            let kf1 = build_frame(
                &rect_val,
                &source_val,
                Some(0.74),
                Some(0.49),
                &[("offset", JsValue::from_f64(0.42))],
            );
            let kf2 = Object::new();
            set(&kf2, "translate", &JsValue::from_str("0 0"));
            set(&kf2, "scale", &JsValue::from_str("1"));
            set(&kf2, "borderRadius", &JsValue::from_str(&border_radius));
            set(&kf2, "backgroundColor", &JsValue::from_str(&bg_color));
            let card_keyframes = Array::of3(&kf0, &kf1, kf2.as_ref());

            let card_opts = Object::new();
            set(&card_opts, "duration", &JsValue::from_f64(364.0));
            set(
                &card_opts,
                "easing",
                &JsValue::from_str("cubic-bezier(.23,.74,.24,1)"),
            );
            set(&card_opts, "fill", &JsValue::from_str("backwards"));
            let flight = call(
                guard.card.as_ref(),
                "animate",
                &[card_keyframes.into(), card_opts.into()],
            );

            let card_for_finish = guard.card.clone();
            let finish_cb = Closure::wrap(Box::new(move || {
                let _ = card_for_finish.remove_attribute("data-forming");
            }) as Box<dyn FnMut()>);
            set(&flight, "onfinish", finish_cb.as_ref().unchecked_ref());
            guard.finish_cb = Some(finish_cb);

            let paper_kf = Object::new();
            set(
                &paper_kf,
                "opacity",
                &Array::of2(&JsValue::from_f64(0.0), &JsValue::from_f64(1.0)),
            );
            let paper_opts = Object::new();
            set(&paper_opts, "delay", &JsValue::from_f64(112.0));
            set(&paper_opts, "duration", &JsValue::from_f64(190.0));
            set(&paper_opts, "fill", &JsValue::from_str("backwards"));
            let paper_anim = call(
                guard.paper.as_ref(),
                "animate",
                &[paper_kf.into(), paper_opts.into()],
            );

            let shade_kf = Object::new();
            set(
                &shade_kf,
                "opacity",
                &Array::of2(&JsValue::from_f64(0.0), &JsValue::from_f64(1.0)),
            );
            let shade_anim = call(
                guard.shade.as_ref(),
                "animate",
                &[shade_kf.into(), JsValue::from_f64(220.0)],
            );

            guard.animations = vec![flight, paper_anim, shade_anim];
        },
    ) as Box<dyn FnMut(JsValue, JsValue, JsValue, JsValue)>);
    set(&handle, "show", &show_fn.into_js_value());

    // dismiss(done)
    let st = Rc::clone(&state);
    let dismiss_fn = Closure::wrap(Box::new(move |done: JsValue| {
        let should_call_now = {
            let mut guard = st.borrow_mut();
            if guard.closing || !guard.dialog.open() {
                return;
            }
            if !guard.can_animate() {
                true
            } else {
                guard.closing = true;
                let css = web_sys::window()
                    .and_then(|win| win.get_computed_style(&guard.card).ok().flatten());
                let prop = |name: &str| {
                    css.as_ref()
                        .and_then(|s| s.get_property_value(name).ok())
                        .unwrap_or_default()
                };
                let now = Object::new();
                set(&now, "translate", &JsValue::from_str(&prop("translate")));
                set(&now, "scale", &JsValue::from_str(&prop("scale")));
                set(&now, "opacity", &JsValue::from_str(&prop("opacity")));
                set(
                    &now,
                    "borderRadius",
                    &JsValue::from_str(&prop("border-radius")),
                );
                set(
                    &now,
                    "backgroundColor",
                    &JsValue::from_str(&prop("background-color")),
                );

                let alpha = opacity_of(&guard.paper);
                let dim = opacity_of(&guard.shade);
                guard.stop();
                let _ = guard.card.set_attribute("data-forming", "");
                let rect = guard.card.get_bounding_client_rect();

                let end: JsValue = if let Some(ref source_val) = guard.source {
                    if rect.width() != 0.0 && rect.height() != 0.0 {
                        let rect_val: JsValue = rect.into();
                        build_frame(
                            &rect_val,
                            source_val,
                            None,
                            None,
                            &[
                                ("opacity", JsValue::from_f64(0.35)),
                                ("backgroundColor", JsValue::from_str("var(--red-dim)")),
                            ],
                        )
                    } else {
                        let obj = Object::new();
                        set(&obj, "translate", &JsValue::from_str("0 6px"));
                        set(&obj, "scale", &JsValue::from_str(".94"));
                        set(&obj, "opacity", &JsValue::from_f64(0.0));
                        obj.into()
                    }
                } else {
                    let obj = Object::new();
                    set(&obj, "translate", &JsValue::from_str("0 6px"));
                    set(&obj, "scale", &JsValue::from_str(".94"));
                    set(&obj, "opacity", &JsValue::from_f64(0.0));
                    obj.into()
                };

                let timing = Object::new();
                set(&timing, "duration", &JsValue::from_f64(208.0));
                set(
                    &timing,
                    "easing",
                    &JsValue::from_str("cubic-bezier(.4,0,.66,.56)"),
                );
                set(&timing, "fill", &JsValue::from_str("forwards"));

                let flight = call(
                    guard.card.as_ref(),
                    "animate",
                    &[Array::of2(now.as_ref(), &end).into(), timing.clone().into()],
                );

                let paper_kf = Object::new();
                set(
                    &paper_kf,
                    "opacity",
                    &Array::of2(&JsValue::from_str(&alpha), &JsValue::from_f64(0.0)),
                );
                let paper_opts = Object::new();
                set(&paper_opts, "duration", &JsValue::from_f64(120.0));
                set(&paper_opts, "fill", &JsValue::from_str("forwards"));
                let paper_anim = call(
                    guard.paper.as_ref(),
                    "animate",
                    &[paper_kf.into(), paper_opts.into()],
                );

                let shade_kf = Object::new();
                set(
                    &shade_kf,
                    "opacity",
                    &Array::of2(&JsValue::from_str(&dim), &JsValue::from_f64(0.0)),
                );
                let shade_anim = call(
                    guard.shade.as_ref(),
                    "animate",
                    &[shade_kf.into(), timing.into()],
                );

                set(&flight, "onfinish", &done);
                guard.animations = vec![flight, paper_anim, shade_anim];
                false
            }
        };

        if should_call_now {
            if let Some(func) = done.dyn_ref::<Function>() {
                let _ = func.call0(&JsValue::UNDEFINED);
            }
        }
    }) as Box<dyn FnMut(JsValue)>);
    set(&handle, "dismiss", &dismiss_fn.into_js_value());

    // close()
    let st = Rc::clone(&state);
    let close_fn = Closure::wrap(Box::new(move || {
        let mut guard = st.borrow_mut();
        guard.stop();
        guard.source = None;
        guard.closing = false;
        if guard.dialog.open() {
            guard.dialog.close();
        }
        guard.panel.replace_children_with_node_0();
        guard.subject.set_text_content(Some(""));
        guard.warning.set_text_content(Some(""));
        guard.status.set_text_content(Some(""));
        set_hidden(&guard.status, true);
        let _ = guard.dialog.remove_attribute("aria-busy");
    }) as Box<dyn FnMut()>);
    set(&handle, "close", &close_fn.into_js_value());

    // get closing()
    let st = Rc::clone(&state);
    let closing_getter =
        Closure::wrap(Box::new(move || st.borrow().closing) as Box<dyn FnMut() -> bool>);
    let desc = Object::new();
    set(&desc, "get", &closing_getter.into_js_value());
    set(&desc, "enumerable", &JsValue::TRUE);
    set(&desc, "configurable", &JsValue::TRUE);
    Object::define_property(&handle, &JsValue::from_str("closing"), &desc);

    handle.into()
}
