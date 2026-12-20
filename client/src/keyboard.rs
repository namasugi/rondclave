use std::cell::RefCell;

use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlElement, HtmlTextAreaElement, MediaQueryList, VisualViewport, Window};

use crate::{dom, runtime};

mod diagnostics;

const EDITING_FIELD: &str = "textarea:not([readonly]):enabled,input:not([readonly]):enabled\
:is(:not([type]),[type=text],[type=search],[type=email],[type=url],[type=tel],[type=password],[type=number])";
const KEYBOARD_SETTLE_MS: i32 = 360;
const KEYBOARD_NATIVE_CLOSE_GRACE_MS: f64 = 540.0;
const PADDING_MOTION_MS: i32 = 270;
const INSET_MOTION_ATTR: &str = "data-keyboard-inset-motion";

#[derive(Clone)]
struct KeyboardPresentation {
    size: String,
    correction: f64,
    typing: bool,
    native_height: f64,
    top: f64,
}

#[derive(Clone, Copy)]
struct DockBlur {
    width: f64,
    started: f64,
    inset: f64,
}

struct ScreenMotion {
    id: u64,
    current: f64,
    frame: Option<f64>,
    now: f64,
    duration: f64,
    typing: bool,
    start_at: f64,
    correction: f64,
    native_height: f64,
}

struct ProbeState {
    id: u64,
    edit: Element,
    opening: bool,
    width: f64,
    until: f64,
    previous: [f64; 3],
}

struct PendingZero {
    since: f64,
    frames: u32,
}

struct Callbacks {
    fit_frame: Closure<dyn FnMut(f64)>,
    motion_frame: Closure<dyn FnMut(f64)>,
    probe_frame: Closure<dyn FnMut(f64)>,
    settle_timer: Closure<dyn FnMut()>,
    padding_timer: Closure<dyn FnMut()>,
    copy_layout_click: Option<Closure<dyn FnMut() -> js_sys::Promise>>,
    hide_keys_click: Option<Closure<dyn FnMut()>>,
}

struct KeyboardState {
    initialized: bool,
    window: Window,
    root: Element,
    viewport: Option<VisualViewport>,
    installed: Option<MediaQueryList>,
    reduce_motion: Option<MediaQueryList>,

    frame: Option<f64>,
    normal_height: f64,
    normal_width: f64,
    last_obscured: f64,
    keyboard_visible: bool,
    resized_keyboard: bool,
    viewport_at_zero: bool,
    pending_zero: Option<PendingZero>,
    probe_until: f64,
    layout_requested: bool,
    keyboard_settle: Option<f64>,

    keyboard_probe: Option<f64>,
    probe_id: u64,
    probe_state: Option<ProbeState>,
    dock_blur: Option<DockBlur>,
    keyboard_presentation: Option<KeyboardPresentation>,
    motion_id: u64,
    screen_motion: Option<ScreenMotion>,
    padding_motion_timer: Option<f64>,

    callbacks: Callbacks,
}

thread_local! {
    static STATE: RefCell<Option<KeyboardState>> = const { RefCell::new(None) };
}

fn with_state<R>(f: impl FnOnce(&mut KeyboardState) -> R) -> R {
    STATE.with(|slot| {
        if slot.borrow().is_none() {
            *slot.borrow_mut() = Some(KeyboardState::new());
        }
        let mut guard = slot.borrow_mut();
        f(guard.as_mut().expect("keyboard state initialized"))
    })
}

fn with_state_opt<R>(f: impl FnOnce(&mut KeyboardState) -> R) -> Option<R> {
    STATE.with(|slot| {
        let mut guard = slot.borrow_mut();
        guard.as_mut().map(f)
    })
}

fn window() -> Window {
    web_sys::window().expect("window should exist")
}

fn inner_size(win: &Window) -> (f64, f64) {
    let w = win
        .inner_width()
        .ok()
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let h = win
        .inner_height()
        .ok()
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    (w, h)
}

fn perf_now(win: &Window) -> f64 {
    win.performance().map(|p| p.now()).unwrap_or(0.0)
}

fn matches_editing_field(el: &Element) -> bool {
    el.matches(EDITING_FIELD).unwrap_or(false)
}

fn matches_media(mql: Option<&MediaQueryList>) -> bool {
    mql.map(|m| m.matches()).unwrap_or(false)
}

fn is_standalone(installed: Option<&MediaQueryList>, win: &Window) -> bool {
    if matches_media(installed) {
        return true;
    }
    let nav = win.navigator();
    dom::get(nav.as_ref(), "standalone").as_bool() == Some(true)
}

fn doc_hidden() -> bool {
    dom::document().hidden()
}

fn active_element() -> Option<Element> {
    dom::document().active_element()
}

fn js_size_to_opt(size: &JsValue) -> Option<String> {
    if !size.is_truthy() {
        return None;
    }
    size.as_string().filter(|s| !s.is_empty())
}

fn set_screen_height_on(root: &Element, size: Option<&str>) {
    let Some(html) = root.dyn_ref::<HtmlElement>() else {
        return;
    };
    let style = html.style();
    match size.filter(|s| !s.is_empty()) {
        Some(value) => {
            let _ = style.set_property("--screen-height", value);
        }
        None => {
            let _ = style.remove_property("--screen-height");
        }
    }
}

fn set_css_prop(root: &Element, name: &str, value: Option<&str>) {
    let Some(html) = root.dyn_ref::<HtmlElement>() else {
        return;
    };
    let style = html.style();
    match value {
        Some(val) => {
            let _ = style.set_property(name, val);
        }
        None => {
            let _ = style.remove_property(name);
        }
    }
}

fn toggle_attr(el: &Element, name: &str, force: bool) {
    let _ = el.toggle_attribute_with_force(name, force);
}

fn cancel_raf(win: &Window, id: Option<f64>) {
    if let Some(handle) = id {
        if let Ok(func) =
            js_sys::Reflect::get(win.as_ref(), &JsValue::from_str("cancelAnimationFrame"))
                .and_then(|v| v.dyn_into::<js_sys::Function>())
        {
            let _ = func.call1(win.as_ref(), &JsValue::from_f64(handle));
        }
    }
}

fn clear_timeout(win: &Window, id: Option<f64>) {
    if let Some(handle) = id {
        if let Ok(func) = js_sys::Reflect::get(win.as_ref(), &JsValue::from_str("clearTimeout"))
            .and_then(|v| v.dyn_into::<js_sys::Function>())
        {
            let _ = func.call1(win.as_ref(), &JsValue::from_f64(handle));
        }
    }
}

fn request_raf(win: &Window, cb: &Closure<dyn FnMut(f64)>) -> Option<f64> {
    let func = js_sys::Reflect::get(win.as_ref(), &JsValue::from_str("requestAnimationFrame"))
        .ok()?
        .dyn_into::<js_sys::Function>()
        .ok()?;
    func.call1(win.as_ref(), cb.as_ref()).ok()?.as_f64()
}

fn set_timeout(win: &Window, cb: &Closure<dyn FnMut()>, ms: i32) -> Option<f64> {
    let func = js_sys::Reflect::get(win.as_ref(), &JsValue::from_str("setTimeout"))
        .ok()?
        .dyn_into::<js_sys::Function>()
        .ok()?;
    func.call2(win.as_ref(), cb.as_ref(), &JsValue::from_f64(ms as f64))
        .ok()?
        .as_f64()
}

fn is_same_js(a: &JsValue, b: &JsValue) -> bool {
    a == b
}

fn is_same_element(a: &Element, b: &JsValue) -> bool {
    is_same_js(a.as_ref(), b)
}

fn is_phone_media() -> bool {
    dom::get(&runtime::read("phone"), "matches").is_truthy()
}

fn get_scroll_top_f64(el: &Element) -> f64 {
    dom::get(el.as_ref(), "scrollTop")
        .as_f64()
        .unwrap_or_else(|| el.scroll_top() as f64)
}

fn set_scroll_top_f64(el: &Element, value: f64) {
    dom::set(el.as_ref(), "scrollTop", &JsValue::from_f64(value));
}

impl KeyboardState {
    fn new() -> Self {
        let win = window();
        let doc = dom::document();
        let root = doc
            .document_element()
            .expect("documentElement should exist");
        let viewport = win.visual_viewport();
        let installed = win.match_media("(display-mode: standalone)").ok().flatten();
        let reduce_motion = win
            .match_media("(prefers-reduced-motion: reduce)")
            .ok()
            .flatten();
        let (normal_width, normal_height) = inner_size(&win);

        let callbacks = Callbacks {
            fit_frame: Closure::wrap(Box::new(|now: f64| run_scheduled_screen_fit(now))),
            motion_frame: Closure::wrap(Box::new(|timestamp: f64| {
                run_screen_motion_frame(timestamp)
            })),
            probe_frame: Closure::wrap(Box::new(|now: f64| run_keyboard_probe(now))),
            settle_timer: Closure::wrap(Box::new(run_keyboard_settle)),
            padding_timer: Closure::wrap(Box::new(clear_padding_motion_attr)),
            copy_layout_click: None,
            hide_keys_click: None,
        };

        Self {
            initialized: false,
            window: win,
            root,
            viewport,
            installed,
            reduce_motion,
            frame: None,
            normal_height,
            normal_width,
            last_obscured: 0.0,
            keyboard_visible: false,
            resized_keyboard: false,
            viewport_at_zero: false,
            pending_zero: None,
            probe_until: 0.0,
            layout_requested: false,
            keyboard_settle: None,
            keyboard_probe: None,
            probe_id: 0,
            probe_state: None,
            dock_blur: None,
            keyboard_presentation: None,
            motion_id: 0,
            screen_motion: None,
            padding_motion_timer: None,
            callbacks,
        }
    }
}

#[wasm_bindgen(js_name = "growComposer")]
pub fn grow_composer() {
    let field_el = runtime::id("body");
    let Ok(field) = field_el.dyn_into::<HtmlTextAreaElement>() else {
        return;
    };
    let active = runtime::read("active");
    if !active.is_truthy() || field.client_width() == 0 {
        return;
    }
    let was_following =
        dom::get(&active, "following").is_truthy() && !dom::get(&active, "historical").is_truthy();
    let text_scroll = field.scroll_top();
    let old_height = field.client_height();
    let style = field.style();
    let _ = style.set_property("height", "auto");
    let next_height = field.scroll_height();
    let _ = style.set_property("height", &format!("{next_height}px"));
    let changed = next_height != old_height;

    let is_focused = active_element().is_some_and(|el| is_same_js(el.as_ref(), field.as_ref()));
    let at_end = field
        .selection_start()
        .ok()
        .flatten()
        .is_some_and(|pos| pos as usize == field.value().encode_utf16().count());
    let candidates = runtime::read("candidates");
    let has_candidates = dom::get(&candidates, "length").is_truthy();

    if is_focused && at_end && (changed || has_candidates) {
        field.set_scroll_top(next_height);
    } else if text_scroll != 0 {
        field.set_scroll_top(text_scroll);
    }
    if was_following {
        let feed = runtime::id("feed");
        feed.set_scroll_top(feed.scroll_height());
    }
}

#[wasm_bindgen(js_name = "screenHeight")]
pub fn screen_height(size: JsValue) {
    let val = js_size_to_opt(&size);
    let root = with_state(|s| s.root.clone());
    set_screen_height_on(&root, val.as_deref());
}

#[wasm_bindgen(js_name = "finishScreenMotion")]
pub fn finish_screen_motion() {
    let pending = with_state(|s| {
        let motion = s.screen_motion.take()?;
        let size = s.keyboard_presentation.as_ref().map(|p| p.size.clone());
        Some((s.window.clone(), s.root.clone(), motion.frame, size))
    });
    if let Some((win, root, frame_id, size)) = pending {
        cancel_raf(&win, frame_id);
        set_screen_height_on(&root, size.as_deref());
    }
}

#[wasm_bindgen(js_name = "revealKeyboardField")]
pub fn reveal_keyboard_field(edit: JsValue) {
    let Ok(edit_el) = edit.dyn_into::<Element>() else {
        return;
    };
    reveal_keyboard_field_el(&edit_el);
}

fn reveal_keyboard_field_el(edit: &Element) {
    if !matches_editing_field(edit) {
        return;
    }
    if let Some(body) = runtime::find("body") {
        if is_same_js(edit.as_ref(), body.as_ref()) {
            return;
        }
    }
    let sidebar_filter = runtime::read("sidebarFilter");
    if is_same_element(edit, &sidebar_filter) {
        return;
    }
    let doc = dom::document();
    let doc_body = doc.body();
    let win = window();

    let mut pane_opt = edit.parent_element();
    while let Some(pane) = pane_opt {
        if doc_body
            .as_ref()
            .is_some_and(|b| is_same_js(pane.as_ref(), b.as_ref()))
        {
            break;
        }
        let next_parent = pane.parent_element();
        let overflows_height = pane.scroll_height() > pane.client_height() + 1;
        let overflow_y = win
            .get_computed_style(&pane)
            .ok()
            .flatten()
            .and_then(|s| s.get_property_value("overflow-y").ok())
            .unwrap_or_default();
        if !overflows_height || !matches!(overflow_y.as_str(), "auto" | "scroll") {
            pane_opt = next_parent;
            continue;
        }
        let input = edit.get_bounding_client_rect();
        let clip = pane.get_bounding_client_rect();
        let top = input.top() - clip.top() - 8.0;
        let bottom = input.bottom() - clip.bottom() + 8.0;
        if top < 0.0 {
            set_scroll_top_f64(&pane, get_scroll_top_f64(&pane) + top);
        } else if bottom > 0.0 {
            set_scroll_top_f64(&pane, get_scroll_top_f64(&pane) + bottom);
        }
        break;
    }
}

#[wasm_bindgen(js_name = "showKeyboardGeometry")]
pub fn show_keyboard_geometry(
    size: JsValue,
    native_height: f64,
    target_height: f64,
    typing: bool,
    top: f64,
    now: f64,
    animate: bool,
) {
    let size_str = js_size_to_opt(&size).unwrap_or_default();
    show_keyboard_geometry_inner(
        &size_str,
        native_height,
        target_height,
        typing,
        top,
        now,
        animate,
    );
}

fn show_keyboard_geometry_inner(
    size: &str,
    native_height: f64,
    target_height: f64,
    typing: bool,
    top: f64,
    now: f64,
    animate: bool,
) {
    enum Action {
        Keep,
        Snap { root: Element },
        Start { id: u64 },
    }

    let action = with_state(|s| {
        let previous = s.keyboard_presentation.clone();
        let correction = if typing {
            target_height - native_height
        } else {
            0.0
        };
        s.keyboard_presentation = Some(KeyboardPresentation {
            size: size.to_string(),
            correction,
            typing,
            native_height,
            top,
        });
        let changed = match &previous {
            None => true,
            Some(prev) => {
                (correction - prev.correction).abs() > 2.0
                    || typing != prev.typing
                    || (native_height - prev.native_height).abs() > 2.0
                    || (top - prev.top).abs() > 2.0
            }
        };
        if s.screen_motion.is_some() && !changed && animate {
            return Action::Keep;
        }
        let start_at = s
            .screen_motion
            .as_ref()
            .map(|m| m.current)
            .or_else(|| previous.as_ref().map(|p| p.correction))
            .unwrap_or(f64::NAN);

        if let Some(motion) = s.screen_motion.take() {
            cancel_raf(&s.window, motion.frame);
        }

        let same_typing = previous.as_ref().is_some_and(|p| p.typing == typing);
        if !animate || previous.is_none() || same_typing || (correction - start_at).abs() < 90.0 {
            return Action::Snap {
                root: s.root.clone(),
            };
        }

        let elapsed = if !typing {
            s.dock_blur.map(|b| now - b.started).unwrap_or(0.0)
        } else {
            0.0
        };
        let duration = if typing {
            300.0
        } else if elapsed > 300.0 {
            180.0
        } else {
            300.0
        };

        s.motion_id = s.motion_id.wrapping_add(1);
        let id = s.motion_id;
        s.screen_motion = Some(ScreenMotion {
            id,
            current: start_at,
            frame: None,
            now,
            duration,
            typing,
            start_at,
            correction,
            native_height,
        });
        Action::Start { id }
    });

    match action {
        Action::Keep => {}
        Action::Snap { root } => {
            set_screen_height_on(&root, (!size.is_empty()).then_some(size));
        }
        Action::Start { id } => {
            draw_screen_motion(id, now);
        }
    }
}

fn run_screen_motion_frame(timestamp: f64) {
    let active_id = with_state_opt(|s| s.screen_motion.as_ref().map(|m| m.id)).flatten();
    if let Some(id) = active_id {
        draw_screen_motion(id, timestamp);
    }
}

fn draw_screen_motion(id: u64, timestamp: f64) {
    enum Step {
        Ignore,
        Done { kb_visible: bool },
        Paint { root: Element, height_css: String },
    }

    let step = with_state(|s| {
        let Some(motion) = s.screen_motion.as_mut() else {
            return Step::Ignore;
        };
        if motion.id != id {
            return Step::Ignore;
        }
        let progress = ((timestamp - motion.now) / motion.duration).max(0.0);
        if progress >= 1.0 {
            return Step::Done {
                kb_visible: s.keyboard_visible,
            };
        }
        let eased = if motion.typing {
            1.0 - (1.0 - progress).powf(3.5)
        } else {
            progress * progress * (3.0 - 2.0 * progress)
        };
        motion.current = motion.start_at + (motion.correction - motion.start_at) * eased;
        let height_px = (motion.native_height + motion.current).max(40.0);
        Step::Paint {
            root: s.root.clone(),
            height_css: format!("{height_px}px"),
        }
    });

    match step {
        Step::Ignore => {}
        Step::Done { kb_visible } => {
            finish_screen_motion();
            if kb_visible {
                if let Some(active) = active_element() {
                    reveal_keyboard_field_el(&active);
                }
            }
        }
        Step::Paint { root, height_css } => {
            set_screen_height_on(&root, Some(&height_css));
            with_state(|s| {
                if s.screen_motion.as_ref().is_some_and(|m| m.id == id) {
                    let frame_id = request_raf(&s.window, &s.callbacks.motion_frame);
                    if let Some(motion) = s.screen_motion.as_mut() {
                        if motion.id == id {
                            motion.frame = frame_id;
                        }
                    }
                }
            });
        }
    }
}

#[wasm_bindgen(js_name = "reportedKeyboardInset")]
pub fn reported_keyboard_inset() -> f64 {
    with_state(|s| reported_keyboard_inset_inner(s))
}

fn reported_keyboard_inset_inner(s: &KeyboardState) -> f64 {
    let (_, inner_h) = inner_size(&s.window);
    let vp_h = s
        .viewport
        .as_ref()
        .map(|v| v.height())
        .filter(|h| *h != 0.0 && !h.is_nan())
        .unwrap_or(inner_h);
    let obscured = js_sys::Math::round(inner_h - vp_h);
    let resized = s.normal_height - inner_h;
    0.0_f64.max(obscured).max(resized)
}

#[wasm_bindgen(js_name = "stopKeyboardProbe")]
pub fn stop_keyboard_probe() {
    let cancel = with_state(|s| {
        s.probe_id = s.probe_id.wrapping_add(1);
        s.probe_state = None;
        let handle = s.keyboard_probe.take()?;
        Some((s.window.clone(), handle))
    });
    if let Some((win, handle)) = cancel {
        cancel_raf(&win, Some(handle));
    }
}

#[wasm_bindgen(js_name = "followKeyboardViewport")]
pub fn follow_keyboard_viewport(edit: JsValue, opening: bool) {
    let Ok(edit_el) = edit.dyn_into::<Element>() else {
        return;
    };
    follow_keyboard_viewport_el(&edit_el, opening);
}

fn follow_keyboard_viewport_el(edit: &Element, opening: bool) {
    let (has_viewport, win) = with_state(|s| (s.viewport.is_some(), s.window.clone()));
    if !has_viewport || !is_phone_media() || doc_hidden() {
        return;
    }
    stop_keyboard_probe();

    let (width, inner_h) = inner_size(&win);
    let started = perf_now(&win);
    with_state(|s| {
        let Some(vp) = s.viewport.as_ref() else {
            return;
        };
        if !opening {
            let inset = reported_keyboard_inset_inner(s);
            s.dock_blur = Some(DockBlur {
                width,
                started,
                inset,
            });
        }
        let until = started + KEYBOARD_NATIVE_CLOSE_GRACE_MS;
        let previous = [
            inner_h,
            js_sys::Math::round(vp.height()),
            js_sys::Math::round(vp.offset_top()),
        ];
        s.probe_id = s.probe_id.wrapping_add(1);
        let id = s.probe_id;
        s.probe_state = Some(ProbeState {
            id,
            edit: edit.clone(),
            opening,
            width,
            until,
            previous,
        });
        s.keyboard_probe = request_raf(&s.window, &s.callbacks.probe_frame);
    });
}

fn run_keyboard_probe(now: f64) {
    enum ProbeAction {
        Stop,
        Continue { id: u64, request_fit: bool },
    }

    let action = with_state(|s| {
        s.keyboard_probe = None;
        let Some(vp) = s.viewport.as_ref() else {
            return ProbeAction::Stop;
        };
        let (inner_w, inner_h) = inner_size(&s.window);
        let scale_ok = (vp.scale() - 1.0).abs() < 0.02;
        let Some(probe) = s.probe_state.as_mut() else {
            return ProbeAction::Stop;
        };
        if now >= probe.until || doc_hidden() || inner_w != probe.width || !scale_ok {
            return ProbeAction::Stop;
        }
        let active = active_element();
        if probe.opening {
            if active
                .as_ref()
                .is_none_or(|el| !is_same_js(el.as_ref(), probe.edit.as_ref()))
            {
                return ProbeAction::Stop;
            }
        } else if !s.keyboard_visible || active.as_ref().is_some_and(matches_editing_field) {
            return ProbeAction::Stop;
        }
        let next = [
            inner_h,
            js_sys::Math::round(vp.height()),
            js_sys::Math::round(vp.offset_top()),
        ];
        let changed = next[0] != probe.previous[0]
            || next[1] != probe.previous[1]
            || next[2] != probe.previous[2];
        if changed {
            probe.previous = next;
        }
        ProbeAction::Continue {
            id: probe.id,
            request_fit: changed,
        }
    });

    match action {
        ProbeAction::Stop => {
            with_state(|s| {
                s.probe_state = None;
            });
        }
        ProbeAction::Continue { id, request_fit } => {
            if request_fit {
                request_screen_fit();
            }
            with_state(|s| {
                if s.probe_state.as_ref().is_some_and(|p| p.id == id) {
                    s.keyboard_probe = request_raf(&s.window, &s.callbacks.probe_frame);
                }
            });
        }
    }
}

fn clear_padding_motion_attr() {
    let root = with_state(|s| {
        s.padding_motion_timer = None;
        s.root.clone()
    });
    let _ = root.remove_attribute(INSET_MOTION_ATTR);
}

#[wasm_bindgen(js_name = "animateKeyboardPadding")]
pub fn animate_keyboard_padding(animate: bool, typing: bool, top: f64, correction: Option<f64>) {
    animate_keyboard_padding_inner(animate, typing, top, correction.unwrap_or(0.0));
}

fn animate_keyboard_padding_inner(animate: bool, typing: bool, top: f64, correction: f64) {
    with_state(|s| {
        if !animate {
            clear_timeout(&s.window, s.padding_motion_timer.take());
            let _ = s.root.remove_attribute(INSET_MOTION_ATTR);
        } else if typing {
            clear_timeout(&s.window, s.padding_motion_timer.take());
            toggle_attr(&s.root, INSET_MOTION_ATTR, top > 2.0 || correction < -55.0);
        } else if s.keyboard_presentation.as_ref().is_some_and(|p| p.typing)
            && s.root.has_attribute(INSET_MOTION_ATTR)
        {
            clear_timeout(&s.window, s.padding_motion_timer.take());
            let _ = s.root.set_attribute(INSET_MOTION_ATTR, "");
            s.padding_motion_timer =
                set_timeout(&s.window, &s.callbacks.padding_timer, PADDING_MOTION_MS);
        }
    });
}

fn run_keyboard_settle() {
    let should_request = with_state(|s| {
        s.keyboard_settle = None;
        if !s.keyboard_visible {
            return false;
        }
        let active_editing = active_element().is_some_and(|el| matches_editing_field(&el));
        if !active_editing {
            if let Some(blur) = s.dock_blur {
                let remaining =
                    KEYBOARD_NATIVE_CLOSE_GRACE_MS - (perf_now(&s.window) - blur.started);
                let (inner_w, _) = inner_size(&s.window);
                if remaining > 0.0
                    && blur.width == inner_w
                    && blur.inset > 90.0
                    && reported_keyboard_inset_inner(s) >= blur.inset - 24.0
                {
                    s.keyboard_settle =
                        set_timeout(&s.window, &s.callbacks.settle_timer, remaining as i32);
                    return false;
                }
            }
            s.keyboard_visible = false;
            s.resized_keyboard = false;
            s.dock_blur = None;
        }
        true
    });
    if should_request {
        request_screen_fit();
    }
}

#[wasm_bindgen(js_name = "fitScreen")]
pub fn fit_screen() {
    let active_editing = active_element().is_some_and(|el| matches_editing_field(&el));
    with_state(|s| {
        clear_timeout(&s.window, s.keyboard_settle.take());
        if s.keyboard_visible || active_editing {
            s.keyboard_settle =
                set_timeout(&s.window, &s.callbacks.settle_timer, KEYBOARD_SETTLE_MS);
        }
    });
    request_screen_fit();
}

#[wasm_bindgen(js_name = "requestScreenFit")]
pub fn request_screen_fit() {
    with_state(|s| {
        s.layout_requested = true;
    });
    schedule_screen_fit();
}

#[wasm_bindgen(js_name = "scheduleScreenFit")]
pub fn schedule_screen_fit() {
    with_state(|s| {
        if s.frame.is_some() {
            return;
        }
        s.frame = request_raf(&s.window, &s.callbacks.fit_frame);
    });
}

fn run_scheduled_screen_fit(now: f64) {
    let probe_action = with_state(|s| {
        s.frame = None;
        let offset_le_zero = s
            .viewport
            .as_ref()
            .is_some_and(|vp| js_sys::Math::round(vp.offset_top()) <= 0.0);
        let probing = !s.layout_requested && s.viewport_at_zero && offset_le_zero;
        s.layout_requested = false;
        if probing {
            return Some(now < s.probe_until);
        }
        None
    });
    if let Some(reschedule) = probe_action {
        if reschedule {
            schedule_screen_fit();
        }
        return;
    }

    let edit = active_element();
    let editing = edit.as_ref().is_some_and(matches_editing_field);
    let body_el = runtime::find("body");
    let sidebar_filter = runtime::read("sidebarFilter");
    let is_body_edit = edit
        .as_ref()
        .zip(body_el.as_ref())
        .is_some_and(|(e, b)| is_same_js(e.as_ref(), b.as_ref()));
    let is_sidebar_filter = edit
        .as_ref()
        .is_some_and(|e| is_same_element(e, &sidebar_filter));
    let phone_matches = is_phone_media();

    struct FitOutcome {
        unzoomed: bool,
        keyboard: bool,
        top: f64,
        inner_h: f64,
        laid_out_height: f64,
        size: String,
        animate: bool,
        reschedule: bool,
    }

    let zoom_state = with_state(|s| {
        let unzoomed = s
            .viewport
            .as_ref()
            .is_none_or(|vp| (vp.scale() - 1.0).abs() < 0.02);
        toggle_attr(&s.root, "data-zoomed", !unzoomed);
        unzoomed
    });

    if !zoom_state {
        runtime::invoke("dismissSwipe", &[]);
        runtime::invoke("stopReplyGesture", &[]);
        runtime::invoke("clearReplyAlignment", &[]);
    }

    let edit_bottom = if !is_body_edit && editing && !is_sidebar_filter {
        edit.as_ref().map(|e| e.get_bounding_client_rect().bottom())
    } else {
        None
    };

    let outcome = with_state(|s| {
        let (inner_w, inner_h) = inner_size(&s.window);
        let unzoomed = zoom_state;
        let rotated = inner_w != s.normal_width;
        if rotated {
            s.keyboard_visible = false;
            s.resized_keyboard = false;
        }
        if (!editing && !s.keyboard_visible) || inner_w != s.normal_width {
            s.normal_height = inner_h;
            s.normal_width = inner_w;
        }
        let vp_height = s
            .viewport
            .as_ref()
            .map(|vp| vp.height())
            .filter(|h| *h != 0.0 && !h.is_nan())
            .unwrap_or(inner_h);
        let height = js_sys::Math::round(vp_height);
        let obscured = 0.0_f64.max(js_sys::Math::round(inner_h - height));
        let resized = 0.0_f64.max(js_sys::Math::round(s.normal_height - inner_h));
        let top_offset = s
            .viewport
            .as_ref()
            .map(|vp| 0.0_f64.max(js_sys::Math::round(vp.offset_top())))
            .unwrap_or(0.0);
        let standalone = is_standalone(s.installed.as_ref(), &s.window);
        let opening_pan = standalone && resized > 90.0 && top_offset > 2.0;
        let overlay = unzoomed
            && if s.keyboard_visible {
                obscured > 2.0 || top_offset > 2.0
            } else {
                editing && (obscured > 55.0 || opening_pan)
            };
        let shrinking = unzoomed
            && !overlay
            && if s.resized_keyboard {
                resized > 2.0
            } else {
                editing && resized > 90.0
            };
        let keyboard = overlay || shrinking;
        let top = if overlay { top_offset } else { 0.0 };
        let could_pan = is_body_edit || edit_bottom.is_some_and(|b| b > height - 12.0);
        let zero = overlay
            && could_pan
            && top == 0.0
            && obscured > 55.0
            && (!s.keyboard_visible || obscured > s.last_obscured);

        if zero && !s.viewport_at_zero {
            let pending = s.pending_zero.get_or_insert(PendingZero {
                since: now,
                frames: 0,
            });
            pending.frames += 1;
            if pending.frames <= 3 || now - pending.since < 96.0 {
                return None;
            }
            s.probe_until = now + 100.0;
        }
        s.pending_zero = None;
        s.viewport_at_zero = zero;
        s.keyboard_visible = keyboard;
        s.resized_keyboard = shrinking;
        s.last_obscured = obscured;

        toggle_attr(&s.root, "data-typing", keyboard);
        if keyboard {
            let travel = obscured.max(resized).max(top);
            set_css_prop(&s.root, "--keyboard-travel", Some(&format!("{travel}px")));
        } else {
            set_css_prop(&s.root, "--keyboard-travel", None);
        }
        let reschedule = zero && now < s.probe_until;
        toggle_attr(&s.root, "data-installed", standalone);
        let animate = s.viewport.is_some()
            && phone_matches
            && unzoomed
            && !rotated
            && !doc_hidden()
            && !matches_media(s.reduce_motion.as_ref());
        let laid_out_height = if keyboard {
            if overlay {
                height
            } else {
                inner_h
            }
        } else {
            inner_h
        };
        let size = if overlay || (standalone && unzoomed) {
            if keyboard {
                format!("{laid_out_height}px")
            } else {
                "100%".to_string()
            }
        } else {
            String::new()
        };
        if !size.is_empty() {
            set_css_prop(&s.root, "--screen-top", Some(&format!("{top}px")));
        } else {
            set_css_prop(&s.root, "--screen-top", None);
        }

        Some(FitOutcome {
            unzoomed,
            keyboard,
            top,
            inner_h,
            laid_out_height,
            size,
            animate,
            reschedule,
        })
    });

    let Some(outcome) = outcome else {
        schedule_screen_fit();
        return;
    };

    if outcome.reschedule {
        schedule_screen_fit();
    }

    animate_keyboard_padding_inner(
        outcome.animate,
        outcome.keyboard,
        outcome.top,
        outcome.laid_out_height - outcome.inner_h,
    );
    show_keyboard_geometry_inner(
        &outcome.size,
        outcome.inner_h,
        outcome.laid_out_height,
        outcome.keyboard,
        outcome.top,
        now,
        outcome.animate,
    );
    if !outcome.keyboard {
        with_state(|s| {
            s.dock_blur = None;
        });
    }
    if !outcome.unzoomed {
        return;
    }
    grow_composer();
    if outcome.keyboard {
        let animating = with_state(|s| s.screen_motion.is_some());
        if !animating {
            if let Some(el) = edit.as_ref() {
                reveal_keyboard_field_el(el);
            }
        }
    }
}

#[wasm_bindgen(js_name = "initKeyboard")]
pub fn init_keyboard() {
    let (already_init, win, viewport, installed, reduce_motion) = with_state(|s| {
        let already = s.initialized;
        s.initialized = true;
        (
            already,
            s.window.clone(),
            s.viewport.clone(),
            s.installed.clone(),
            s.reduce_motion.clone(),
        )
    });
    if already_init {
        fit_screen();
        return;
    }

    if let Some(mql) = reduce_motion {
        dom::listen(mql.as_ref(), "change", |_| {
            let matches = with_state(|s| matches_media(s.reduce_motion.as_ref()));
            if matches {
                finish_screen_motion();
            }
        });
    }

    if let Some(vp) = viewport {
        dom::listen(vp.as_ref(), "resize", |_| fit_screen());
        dom::listen(vp.as_ref(), "scroll", |_| fit_screen());
    }
    dom::listen(win.as_ref(), "resize", |_| fit_screen());
    dom::listen(win.as_ref(), "pageshow", |_| fit_screen());

    if let Some(copy_el) = runtime::find("copy-layout-check") {
        if let Ok(copy_html) = copy_el.dyn_into::<HtmlElement>() {
            let click_cb = Closure::wrap(Box::new(|| {
                wasm_bindgen_futures::future_to_promise(async {
                    diagnostics::copy_layout_check().await;
                    Ok(JsValue::UNDEFINED)
                })
            }) as Box<dyn FnMut() -> js_sys::Promise>);
            copy_html.set_onclick(Some(click_cb.as_ref().unchecked_ref()));
            with_state(|s| {
                s.callbacks.copy_layout_click = Some(click_cb);
            });
        }
    }

    let management = runtime::read("management");
    if let Some(mgmt_target) = management.dyn_ref::<web_sys::EventTarget>() {
        dom::listen(mgmt_target, "close", |_| {
            diagnostics::clear_layout_check();
        });
    }

    if let Some(mql) = installed {
        dom::listen(mql.as_ref(), "change", |_| fit_screen());
    }

    let doc = dom::document();
    dom::listen(doc.as_ref(), "visibilitychange", |_| {
        if doc_hidden() {
            stop_keyboard_probe();
            finish_screen_motion();
            with_state(|s| {
                s.dock_blur = None;
            });
            animate_keyboard_padding_inner(false, false, 0.0, 0.0);
        } else {
            fit_screen();
        }
    });

    fit_screen();

    dom::listen(doc.as_ref(), "focusin", |event| {
        if let Some(target) = event.target().and_then(|t| t.dyn_into::<Element>().ok()) {
            if matches_editing_field(&target) {
                finish_screen_motion();
                with_state(|s| {
                    s.dock_blur = None;
                });
                follow_keyboard_viewport_el(&target, true);
            }
        }
        fit_screen();
    });

    dom::listen(doc.as_ref(), "focusout", |event| {
        if let Some(target) = event.target().and_then(|t| t.dyn_into::<Element>().ok()) {
            if matches_editing_field(&target) {
                stop_keyboard_probe();
                let visible = with_state(|s| s.keyboard_visible);
                if visible {
                    follow_keyboard_viewport_el(&target, false);
                }
            }
        }
        fit_screen();
    });

    if let Some(hide_el) = runtime::find("hide-keys") {
        if let Ok(hide_html) = hide_el.dyn_into::<HtmlElement>() {
            let hide_cb = Closure::wrap(Box::new(|| {
                if let Some(body) = runtime::find("body") {
                    if let Some(html) = body.dyn_ref::<HtmlElement>() {
                        let _ = html.blur();
                    }
                }
            }) as Box<dyn FnMut()>);
            hide_html.set_onclick(Some(hide_cb.as_ref().unchecked_ref()));
            with_state(|s| {
                s.callbacks.hide_keys_click = Some(hide_cb);
            });
        }
    }
}
