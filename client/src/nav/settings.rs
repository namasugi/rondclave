use std::cell::RefCell;
use std::cmp::Ordering;

use js_sys::Array;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Animation, Element, EventTarget, HtmlDialogElement, HtmlElement};

use crate::dom;
use crate::nav::helpers::{
    animate_el, animation_finished, bump_page_version, cancel_js_animation, el, focus,
    focus_no_scroll, has_animate, is_truthy, js_string_or_empty, media_matches, optional_call,
    remove_style, set_style,
};
use crate::runtime;

struct HeadingLayers {
    next: String,
    ink: Vec<(HtmlElement, Animation)>,
    incoming: Animation,
    onfinish: Option<Closure<dyn FnMut()>>,
}

struct HeadingState {
    installed: bool,
    layers: Option<HeadingLayers>,
}

struct BackState {
    installed: bool,
    child: Option<HtmlElement>,
    outgoing: Option<Animation>,
    incoming: Option<Animation>,
    progress: f64,
    onfinish: Option<Closure<dyn FnMut()>>,
    gen: u64,
}

thread_local! {
    static HEADING: RefCell<HeadingState> = const {
        RefCell::new(HeadingState {
            installed: false,
            layers: None,
        })
    };
    static BACK: RefCell<BackState> = const {
        RefCell::new(BackState {
            installed: false,
            child: None,
            outgoing: None,
            incoming: None,
            progress: 0.0,
            onfinish: None,
            gen: 0,
        })
    };
    static MANAGEMENT_PAGE_ENTRY: RefCell<Option<JsValue>> = const { RefCell::new(None) };
    static CLOSE_MANAGE_DONE: RefCell<Option<Closure<dyn FnMut()>>> = const { RefCell::new(None) };
}

fn settings_route() -> String {
    let view = runtime::read("settingsView");
    js_string_or_empty(&dom::call(&view, "route", &[]))
}

fn settings_page(name: &str) -> JsValue {
    let pages = runtime::read("settingsPages");
    dom::get(&pages, name)
}

fn cancel_page_entry() {
    let prev = MANAGEMENT_PAGE_ENTRY.with(|cell| cell.borrow_mut().take());
    if let Some(anim) = prev {
        cancel_js_animation(&anim);
    }
}

fn set_page_entry(anim: JsValue) {
    MANAGEMENT_PAGE_ENTRY.with(|cell| {
        *cell.borrow_mut() = if is_truthy(&anim) { Some(anim) } else { None };
    });
}

fn heading_mark(grip: &Element, home: bool) -> (HtmlElement, Element) {
    let mark_class = if home {
        "settings-leading-ink"
    } else {
        "settings-leading-ink settings-leading-back"
    };
    let mark = el("span", mark_class, None);
    let source_mark = if home {
        runtime::id("settings-mark")
    } else {
        runtime::id("manage-back")
            .query_selector(".icon")
            .ok()
            .flatten()
            .expect("missing back icon")
    };
    let glyph = source_mark
        .clone_node_with_deep(true)
        .expect("clone glyph")
        .unchecked_into::<Element>();
    let _ = glyph.remove_attribute("id");
    let _ = glyph.remove_attribute("data-settings-root");
    let _ = glyph.set_attribute("focusable", "false");
    let _ = mark.set_attribute("aria-hidden", "true");
    let _ = mark.append_child(&glyph);
    let _ = grip.append_child(&mark);
    let _ = grip.set_attribute("data-heading-ink", "");

    (mark, glyph)
}

// Keep the real label and button accessible until navigation commits.
pub(crate) fn begin_back_heading(key: &str, home: bool) {
    heading_reset();
    let grip = runtime::id("manage-grip");
    let heading = runtime::id("settings-title");
    heading_mark(&grip, home);
    for text in [
        runtime::id("settings-title-label")
            .text_content()
            .unwrap_or_default(),
        dom::t(key),
    ] {
        let ink = el("span", "settings-title-ink", Some(&text));
        let _ = ink.set_attribute("aria-hidden", "true");
        let _ = heading.append_child(&ink);
    }
    let _ = heading.set_attribute("data-animating", "");
    let _ = grip.set_attribute("data-back-heading", "");
}

pub(crate) fn seek_back_heading(progress: f64) {
    set_style(
        &runtime::id("manage-grip"),
        "--back-progress",
        &progress.to_string(),
    );
}

pub(crate) fn settle_back_heading(progress: f64, end: f64, timing: &JsValue) {
    let grip = runtime::id("manage-grip");
    let frame = |p: f64| runtime::obj(&[("--back-progress", p.to_string().into())]);
    // The page animation owns cleanup, including interrupted transitions.
    let frames = Array::of2(&frame(progress), &frame(end));
    if let Some(anim) = animate_el(&grip, &frames, timing) {
        BACK_INK.with(|slot| slot.replace(Some(anim)));
    }
}

thread_local! {
    static BACK_INK: RefCell<Option<Animation>> = const { RefCell::new(None) };
}

fn clear_back_heading() {
    let Some(grip) = runtime::find("manage-grip") else {
        return;
    };
    if !grip.has_attribute("data-back-heading") {
        return;
    }
    if let Some(anim) = BACK_INK.with(|slot| slot.take()) {
        anim.cancel();
    }
    remove_style(&grip, "--back-progress");
    let _ = grip.remove_attribute("data-back-heading");
    let _ = grip.remove_attribute("data-heading-ink");
    let _ = runtime::id("settings-title").remove_attribute("data-animating");
    while let Ok(Some(node)) = grip.query_selector(".settings-leading-ink, .settings-title-ink") {
        node.remove();
    }
}

pub fn heading_reset() {
    clear_back_heading();
    let prev = HEADING.with(|cell| cell.borrow_mut().layers.take());
    let Some(layers) = prev else {
        return;
    };
    for (node, animation) in layers.ink {
        animation.set_onfinish(None);
        animation.cancel();
        node.remove();
    }
    drop(layers.onfinish);
    if let Some(heading) = runtime::find("settings-title") {
        let _ = heading.remove_attribute("data-animating");
    }
    if let Some(grip) = runtime::find("manage-grip") {
        let _ = grip.remove_attribute("data-heading-ink");
    }
}

pub fn heading_cancel_preview() {
    clear_back_heading();
    let label_text = runtime::id("settings-title-label")
        .text_content()
        .unwrap_or_default();
    let should_reset = HEADING.with(|cell| {
        cell.borrow()
            .layers
            .as_ref()
            .map(|l| l.next != label_text)
            .unwrap_or(false)
    });
    if should_reset {
        heading_reset();
    }
}

pub fn heading_stage(next: &str, duration: f64, home: Option<bool>) {
    let doc = dom::document();
    let heading = runtime::id("settings-title");
    let home = home.unwrap_or_else(|| settings_route() == "settings");

    if duration.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater)
        || media_matches("reducedInkMotion")
        || doc.hidden()
        || !has_animate(&heading)
    {
        heading_reset();
        return;
    }

    let grip = runtime::id("manage-grip");
    let label = runtime::id("settings-title-label");
    let mut previous = label.text_content().unwrap_or_default();
    let mut alpha = 1.0_f64;
    let mut edge = String::from("0% 0%");

    let window = web_sys::window();
    let painted = HEADING.with(|cell| {
        let state = cell.borrow();
        let layers = state.layers.as_ref()?;
        let win = window.as_ref()?;
        let mut candidates: Vec<(String, f64, String)> = Vec::new();
        for (node, _) in &layers.ink {
            if !heading.contains(Some(node.as_ref())) {
                continue;
            }
            if let Ok(Some(css)) = win.get_computed_style(node.as_ref()) {
                let op_str = css.get_property_value("opacity").unwrap_or_default();
                let op = op_str.trim().parse::<f64>().unwrap_or(f64::NAN);
                let mask_pos = css
                    .get_property_value("mask-position")
                    .ok()
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        let v = dom::get(css.as_ref(), "maskPosition");
                        v.as_string()
                    })
                    .unwrap_or_default();
                candidates.push((node.text_content().unwrap_or_default(), op, mask_pos));
            }
        }
        candidates.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(Ordering::Equal));
        candidates.into_iter().next()
    });
    if let Some((text, op, mask_pos)) = painted {
        previous = text;
        alpha = op;
        edge = mask_pos;
    }

    heading_reset();
    if previous == next && alpha > 0.97 {
        return;
    }

    let (mark, glyph) = heading_mark(&grip, home);

    let wet = "80% 0%";
    let dry = "0% 0%";
    let ease = "cubic-bezier(.22,.74,.26,1)";
    let mark_duration = (duration * 0.43).clamp(54.0, 100.0).min(duration * 0.62);
    let title_start = (mark_duration + (duration * 0.12).min(13.0)) / duration;

    let mark_frames = Array::of2(
        &runtime::obj(&[("opacity", 0.0.into()), ("maskPosition", wet.into())]),
        &runtime::obj(&[("opacity", 1.0.into()), ("maskPosition", dry.into())]),
    );
    let mark_timing = runtime::obj(&[
        ("duration", mark_duration.into()),
        ("fill", "both".into()),
        ("easing", ease.into()),
    ]);
    let Some(mark_ink) = animate_el(&glyph, &mark_frames, &mark_timing) else {
        mark.remove();
        let _ = grip.remove_attribute("data-heading-ink");
        return;
    };

    let timing = runtime::obj(&[("duration", duration.into()), ("fill", "both".into())]);
    let mut ink: Vec<(HtmlElement, Animation)> = vec![(mark, mark_ink)];

    let make_ink = |text: &str| -> HtmlElement {
        let node = el("span", "settings-title-ink", Some(text));
        let _ = node.set_attribute("aria-hidden", "true");
        let _ = heading.append_child(&node);
        node
    };

    if previous != next {
        let from = make_ink(&previous);
        let from_frames = Array::of3(
            &runtime::obj(&[
                ("opacity", alpha.into()),
                ("maskPosition", edge.clone().into()),
                ("easing", "ease-out".into()),
            ]),
            &runtime::obj(&[
                ("opacity", 0.0.into()),
                ("maskPosition", edge.clone().into()),
                ("offset", (title_start - 0.08).into()),
            ]),
            &runtime::obj(&[
                ("opacity", 0.0.into()),
                ("maskPosition", edge.clone().into()),
            ]),
        );
        if let Some(anim) = animate_el(from.as_ref(), &from_frames, &timing) {
            ink.push((from, anim));
        } else {
            from.remove();
        }
    }

    let to = make_ink(next);
    let start_frame = |with_meta: bool| -> JsValue {
        let (op, pos) = if previous == next {
            (alpha, edge.as_str())
        } else {
            (0.0, wet)
        };
        if with_meta {
            runtime::obj(&[
                ("opacity", op.into()),
                ("maskPosition", pos.into()),
                ("offset", title_start.into()),
                ("easing", ease.into()),
            ])
        } else {
            runtime::obj(&[("opacity", op.into()), ("maskPosition", pos.into())])
        }
    };
    let to_frames = Array::of3(
        &start_frame(false),
        &start_frame(true),
        &runtime::obj(&[("opacity", 1.0.into()), ("maskPosition", dry.into())]),
    );
    let Some(incoming) = animate_el(to.as_ref(), &to_frames, &timing) else {
        for (node, anim) in ink {
            anim.cancel();
            node.remove();
        }
        to.remove();
        let _ = grip.remove_attribute("data-heading-ink");
        return;
    };
    ink.push((to, incoming.clone()));

    let next_owned = next.to_string();
    let label_clone = label.clone();
    let onfinish = Closure::wrap(Box::new(move || {
        if next_owned == label_clone.text_content().unwrap_or_default() {
            heading_reset();
        }
    }) as Box<dyn FnMut()>);
    incoming.set_onfinish(Some(onfinish.as_ref().unchecked_ref()));

    HEADING.with(|cell| {
        cell.borrow_mut().layers = Some(HeadingLayers {
            next: next.to_string(),
            ink,
            incoming,
            onfinish: Some(onfinish),
        });
    });
    let _ = heading.set_attribute("data-animating", "");
}

fn finish_heading_update(next: &str) {
    let should_reset = HEADING.with(|cell| {
        cell.borrow()
            .layers
            .as_ref()
            .map(|l| l.next != next || animation_finished(l.incoming.as_ref()))
            .unwrap_or(false)
    });
    if should_reset {
        heading_reset();
    }
}

pub fn heading_set(next_page: &str, animate: bool) {
    let page = settings_page(next_page);
    let key = dom::get(&page, "title").as_string().unwrap_or_default();
    let next = dom::t(&key);
    if animate {
        heading_stage(&next, 218.0, Some(next_page == "settings"));
    }
    let view = runtime::read("settingsView");
    dom::call(&view, "setRoute", &[JsValue::from_str(next_page)]);
    finish_heading_update(&next);
}

pub fn heading_set_people(key: &str, animate: bool) {
    let next = dom::t(key);
    if animate {
        heading_stage(&next, 196.0, None);
    }
    let view = runtime::read("settingsView");
    dom::call(&view, "peopleHeading", &[JsValue::from_str(key)]);
    finish_heading_update(&next);
}

#[wasm_bindgen]
pub struct SettingsHeading;

#[wasm_bindgen]
impl SettingsHeading {
    pub fn set(&self, next_page: &str, animate: bool) {
        heading_set(next_page, animate);
    }

    #[wasm_bindgen(js_name = setPeople)]
    pub fn set_people(&self, key: &str, animate: bool) {
        heading_set_people(key, animate);
    }

    pub fn stage(&self, next: &str, duration: f64, home: JsValue) {
        heading_stage(next, duration, home.as_bool());
    }

    pub fn reset(&self) {
        heading_reset();
    }

    #[wasm_bindgen(js_name = cancelPreview)]
    pub fn cancel_preview(&self) {
        heading_cancel_preview();
    }
}

#[wasm_bindgen(js_name = installSettingsHeading)]
pub fn install_settings_heading() -> SettingsHeading {
    let needs_install = HEADING.with(|cell| {
        let mut state = cell.borrow_mut();
        if state.installed {
            false
        } else {
            state.installed = true;
            true
        }
    });
    if needs_install {
        let reduced = runtime::read("reducedInkMotion");
        if let Some(target) = reduced.dyn_ref::<EventTarget>() {
            dom::listen(target, "change", |_| heading_reset());
        }
        let doc = dom::document();
        dom::listen(doc.as_ref(), "visibilitychange", |_| {
            if dom::document().hidden() {
                heading_reset();
            }
        });
    }
    SettingsHeading
}

fn back_frames(value: f64) -> (String, String, String) {
    (
        format!("{}% 0", value * 100.0),
        format!("{}% 0", (value - 1.0) * 17.0),
        format!("{}", 0.82 + 0.18 * value),
    )
}

pub fn settings_back_settling() -> bool {
    BACK.with(|cell| cell.borrow().outgoing.is_some())
}

pub fn settings_back_reset() {
    let (child, outgoing, incoming, onfinish) = BACK.with(|cell| {
        let mut state = cell.borrow_mut();
        state.gen += 1;
        state.progress = 0.0;
        (
            state.child.take(),
            state.outgoing.take(),
            state.incoming.take(),
            state.onfinish.take(),
        )
    });
    let Some(child) = child else {
        return;
    };
    if let Some(out) = outgoing {
        out.set_onfinish(None);
        out.cancel();
    }
    if let Some(inc) = incoming {
        inc.cancel();
    }
    drop(onfinish);
    let _ = child.remove_attribute("data-settings-sliding");
    remove_style(child.as_ref(), "translate");
    let parent = runtime::id("settings").unchecked_into::<HtmlElement>();
    remove_style(parent.as_ref(), "translate");
    remove_style(parent.as_ref(), "opacity");
    parent.set_hidden(settings_route() != "settings");
    parent.set_inert(false);
    let _ = parent.remove_attribute("aria-hidden");
    let pages = runtime::id("settings-pages");
    let _ = pages.remove_attribute("data-settings-settling");
    heading_cancel_preview();
}

pub fn settings_back_reveal(distance: f64) {
    let pages = runtime::id("settings-pages");
    let width = pages.client_width();
    if media_matches("reducedInkMotion")
        || !has_animate(&pages)
        || width == 0
        || settings_back_settling()
    {
        return;
    }
    let parent = runtime::id("settings").unchecked_into::<HtmlElement>();
    let needs_child = BACK.with(|cell| cell.borrow().child.is_none());
    if needs_child {
        let route = settings_route();
        let child = runtime::id(&route).unchecked_into::<HtmlElement>();
        cancel_page_entry();
        let key = dom::get(&settings_page("settings"), "title")
            .as_string()
            .unwrap_or_default();
        begin_back_heading(&key, true);
        let _ = child.set_attribute("data-settings-sliding", "");
        parent.set_inert(true);
        let _ = parent.set_attribute("aria-hidden", "true");
        parent.set_hidden(false);
        BACK.with(|cell| cell.borrow_mut().child = Some(child));
    }
    let progress = (distance / width as f64).clamp(0.0, 1.0);
    seek_back_heading(progress);
    let (front_translate, under_translate, under_opacity) = back_frames(progress);
    let child = BACK.with(|cell| {
        let mut state = cell.borrow_mut();
        state.progress = progress;
        state.child.clone()
    });
    if let Some(child) = child {
        set_style(child.as_ref(), "translate", &front_translate);
    }
    set_style(parent.as_ref(), "translate", &under_translate);
    set_style(parent.as_ref(), "opacity", &under_opacity);
}

pub fn settings_back_settle(accepted: bool) {
    let end = if accepted { 1.0 } else { 0.0 };
    let (child, progress) = BACK.with(|cell| {
        let state = cell.borrow();
        (state.child.clone(), state.progress)
    });
    let doc = dom::document();
    let reduced = media_matches("reducedInkMotion");
    let hidden = doc.hidden();

    let done = move || {
        settings_back_reset();
        if accepted {
            show_management("settings", JsValue::UNDEFINED, Some(false));
        }
    };

    if child.is_none() || reduced || hidden || end == progress {
        done();
        return;
    }

    let child = child.unwrap();
    let parent = runtime::id("settings");
    let pages = runtime::id("settings-pages");
    let (start_front, start_under, start_op) = back_frames(progress);
    let (end_front, end_under, end_op) = back_frames(end);
    let _ = pages.set_attribute("data-settings-settling", "");
    let duration = 110.0 + 170.0 * (end - progress).abs();
    let timing = runtime::obj(&[
        ("duration", duration.into()),
        ("easing", "cubic-bezier(.2,.78,.26,1)".into()),
        ("fill", "forwards".into()),
    ]);
    settle_back_heading(progress, end, &timing);

    let out_frames = Array::of2(
        &runtime::obj(&[("translate", start_front.into())]),
        &runtime::obj(&[("translate", end_front.into())]),
    );
    let in_frames = Array::of2(
        &runtime::obj(&[
            ("translate", start_under.into()),
            ("opacity", start_op.parse::<f64>().unwrap_or(1.0).into()),
        ]),
        &runtime::obj(&[
            ("translate", end_under.into()),
            ("opacity", end_op.parse::<f64>().unwrap_or(1.0).into()),
        ]),
    );

    let outgoing = animate_el(child.as_ref(), &out_frames, &timing);
    let incoming = animate_el(&parent, &in_frames, &timing);
    let Some(outgoing) = outgoing else {
        if let Some(inc) = incoming {
            inc.cancel();
        }
        done();
        return;
    };

    let turn_gen = BACK.with(|cell| {
        let mut state = cell.borrow_mut();
        state.gen += 1;
        state.gen
    });
    let onfinish = Closure::wrap(Box::new(move || {
        let current = BACK.with(|cell| cell.borrow().gen);
        if current == turn_gen {
            settings_back_reset();
            if accepted {
                show_management("settings", JsValue::UNDEFINED, Some(false));
            }
        }
    }) as Box<dyn FnMut()>);
    outgoing.set_onfinish(Some(onfinish.as_ref().unchecked_ref()));

    BACK.with(|cell| {
        let mut state = cell.borrow_mut();
        state.outgoing = Some(outgoing);
        state.incoming = incoming;
        state.onfinish = Some(onfinish);
    });
}

#[wasm_bindgen]
pub struct SettingsBack;

#[wasm_bindgen]
impl SettingsBack {
    pub fn reveal(&self, distance: f64) {
        settings_back_reveal(distance);
    }

    pub fn settle(&self, accepted: bool) {
        settings_back_settle(accepted);
    }

    pub fn reset(&self) {
        settings_back_reset();
    }

    #[wasm_bindgen(getter)]
    pub fn settling(&self) -> bool {
        settings_back_settling()
    }
}

#[wasm_bindgen(js_name = installSettingsBack)]
pub fn install_settings_back() -> SettingsBack {
    let needs_install = BACK.with(|cell| {
        let mut state = cell.borrow_mut();
        if state.installed {
            false
        } else {
            state.installed = true;
            true
        }
    });
    if needs_install {
        let phone = runtime::read("phone");
        if let Some(target) = phone.dyn_ref::<EventTarget>() {
            dom::listen(target, "change", |_| settings_back_reset());
        }
        let doc = dom::document();
        dom::listen(doc.as_ref(), "visibilitychange", |_| {
            if dom::document().hidden() {
                settings_back_reset();
            }
        });
    }
    SettingsBack
}

#[wasm_bindgen(js_name = leaveManagementPage)]
pub fn leave_management_page() {
    match settings_route().as_str() {
        "agents" => {
            dom::call(&runtime::read("peopleConfirm"), "reset", &[]);
            dom::call(&runtime::read("people"), "reset", &[]);
            crate::nav::clear_token();
            runtime::invoke("clearAccess", &[]);
            runtime::invoke("resetRoomKeys", &[]);
        }
        "settings" => {
            runtime::invoke("resetProfileForm", &[]);
            runtime::invoke("closeProfileEditor", &[]);
        }
        "settings-archive" => {
            dom::call(&runtime::read("roomManagement"), "leaveArchive", &[]);
        }
        "settings-notifications" => {
            dom::call(&runtime::read("webPush"), "leave", &[]);
        }
        _ => {}
    }
}

#[wasm_bindgen(js_name = goBackSettings)]
pub fn go_back_settings() {
    let people = runtime::read("people");
    if !is_truthy(&dom::call(&people, "back", &[])) {
        show_management("settings", JsValue::UNDEFINED, Some(true));
    }
}

#[wasm_bindgen(js_name = showManagement)]
pub fn show_management(next: &str, toolbar_source: JsValue, animate_entry: Option<bool>) {
    let animate_entry = animate_entry.unwrap_or(true);
    let me = runtime::read("me");
    let page = settings_page(next);
    let manage_motion = runtime::read("manageMotion");
    let is_owner = is_truthy(&runtime::invoke("isOwner", &[]));
    let current = settings_route();
    if !is_truthy(&me)
        || !is_truthy(&page)
        || (is_truthy(&dom::get(&page, "owner")) && !is_owner)
        || is_truthy(&dom::get(&manage_motion, "closing"))
        || current == next
    {
        return;
    }

    settings_back_reset();
    cancel_page_entry();
    bump_page_version();
    let previous = current;
    let returning = next == "settings" && !previous.is_empty();
    leave_management_page();

    let title = runtime::id("settings-title");
    let management = runtime::id("management").unchecked_into::<HtmlDialogElement>();
    let was_open = management.open();
    if was_open {
        dom::call(&manage_motion, "finishHandoff", &[]);
    }
    heading_set(next, !previous.is_empty() && was_open && animate_entry);
    let content = runtime::id(next)
        .query_selector(".content")
        .ok()
        .flatten()
        .expect("missing .content");
    runtime::invoke("clearNotice", &[]);
    if !returning {
        content.set_scroll_top(0);
    }

    if !was_open {
        let _ = management.show_modal();
        crate::nav::place_alert();
        let src = if toolbar_source.is_object() && !toolbar_source.is_null() {
            toolbar_source
        } else {
            JsValue::UNDEFINED
        };
        dom::call(
            &manage_motion,
            "open",
            &[
                dom::get(&src, "box"),
                dom::get(&src, "ink"),
                dom::get(&src, "keyboard"),
                dom::get(&src, "lift"),
            ],
        );
    } else {
        if returning {
            let trigger_id = dom::get(&settings_page(&previous), "trigger")
                .as_string()
                .unwrap_or_default();
            let trigger = if trigger_id.is_empty() {
                None
            } else {
                runtime::find(&trigger_id)
            };
            if let Some(trig) = trigger.filter(|t| t.get_client_rects().length() > 0) {
                focus(&trig);
            } else {
                focus(&title);
            }
        } else {
            focus_no_scroll(&title);
        }
        if animate_entry {
            let from_x = if returning { "-22px 0" } else { "22px 0" };
            let frames = Array::of2(
                &runtime::obj(&[("translate", from_x.into()), ("opacity", 0.36.into())]),
                &runtime::obj(&[("translate", "0 0".into()), ("opacity", 1.0.into())]),
            );
            let anim = runtime::invoke("inkMotion", &[content.into(), frames.into(), 210.0.into()]);
            set_page_entry(anim);
        }
    }

    match next {
        "agents" => {
            let load_agents = runtime::read("loadAgents");
            runtime::invoke("run", &[load_agents]);
        }
        "settings-security" => {
            runtime::id("sessions-status").set_text_content(Some(""));
            let _ = runtime::try_invoke("loadKeys", &[]);
            let _ = runtime::try_invoke("loadSessions", &[]);
        }
        "settings-notifications" => {
            let web_push = runtime::read("webPush");
            dom::call(&web_push, "load", &[]);
        }
        "settings-archive" => {
            let room_management = runtime::read("roomManagement");
            dom::call(&room_management, "loadArchived", &[]);
        }
        _ => {}
    }
}

#[wasm_bindgen(js_name = clearManagement)]
pub fn clear_management() {
    settings_back_reset();
    heading_reset();
    cancel_page_entry();
    dom::call(&runtime::read("manageMotion"), "reset", &[]);
    optional_call(&runtime::read("sessionConfirm"), "close", &[]);
    if settings_route().is_empty() {
        return;
    }
    bump_page_version();
    leave_management_page();
    let management = runtime::id("management").unchecked_into::<HtmlDialogElement>();
    management.close();
    dom::call(&runtime::read("settingsView"), "setRoute", &[]);
    runtime::invoke("clearNotice", &[]);
    crate::nav::place_alert();
}

#[wasm_bindgen(js_name = closeManagement)]
pub fn close_management() {
    settings_back_reset();
    let cb = CLOSE_MANAGE_DONE.with(|cell| {
        let mut slot = cell.borrow_mut();
        let closure = slot.get_or_insert_with(|| {
            Closure::wrap(Box::new(|| {
                clear_management();
                let active = runtime::read("active");
                if is_truthy(&active) {
                    let mark_task =
                        Closure::once_into_js(move || runtime::invoke("mark", &[active]));
                    runtime::invoke("run", &[mark_task]);
                }
            }) as Box<dyn FnMut()>)
        });
        closure.as_ref().clone()
    });
    dom::call(&runtime::read("manageMotion"), "close", &[cb]);
}

pub fn current_settings_route() -> String {
    settings_route()
}
