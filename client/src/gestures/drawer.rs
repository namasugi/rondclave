use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{future_to_promise, spawn_local, JsFuture};
use web_sys::{
    Element, Event, HtmlElement, KeyboardEvent, MediaQueryList, PointerEvent, TouchEvent,
};

use crate::dom;
use crate::runtime;

use super::reply_author::{reply_bubble, SWIPE_REPLY_CONTROL};
use super::swipe;
use super::util::{
    animate_el, any_open_dialog_except_drawer, assign_style_object, client_rects_len, closest,
    computed_style, dialog_close, dialog_is_open, dialog_show_modal, doc, doc_query_selector,
    document_hidden, el_style, element_from_point, focus_no_scroll, html_el_has_attr, inner_width,
    js_len, js_num, js_strict_eq, listen_media_change, listen_opts, make_el, make_icon,
    match_media, matches_selector, node_contains_el, phone_matches, query_selector,
    selection_is_collapsed, set_on_prop, target_element, window,
};

const INKS: [&str; 4] = [
    "underline",
    "underline-sweep",
    "underline-wave",
    "underline-dry",
];

struct ChoiceState {
    id: JsValue,
    cls: String,
    seq: JsValue,
    pen: Element,
    animation: JsValue,
}

struct DragState {
    closing: bool,
    left: bool,
    right: bool,
    view: JsValue,
    id: i32,
    x: f64,
    y: f64,
    time: f64,
    locked: bool,
    sign: f64,
    info: bool,
    width: f64,
}

struct DrawerState {
    dialog: Element,
    panel: Element,
    shade: Element,
    opener: Element,
    head: Element,
    behind: Element,
    reduce: Option<MediaQueryList>,
    drag: Option<DragState>,
    motion: Option<JsValue>,
    dim: Option<JsValue>,
    stack_motion: Option<JsValue>,
    onfinish_cb: Option<Closure<dyn FnMut()>>,
    progress: f64,
    swiped: bool,
    choice: Option<ChoiceState>,
    settled_ink: Option<(JsValue, &'static str)>,
    latest_ink: Option<&'static str>,
}

thread_local! {
    static DRAWER: RefCell<Option<Rc<RefCell<DrawerState>>>> = const { RefCell::new(None) };
    static DRAWER_HANDLE: RefCell<Option<JsValue>> = const { RefCell::new(None) };
}

impl DrawerState {
    fn reduce_matches(&self) -> bool {
        self.reduce
            .as_ref()
            .map(|m| m.matches())
            .unwrap_or_else(super::util::reduced_motion)
    }

    fn current_ink(&self) -> &'static str {
        let active = runtime::read("active");
        let active_id = if active.is_truthy() {
            dom::get(&active, "id")
        } else {
            JsValue::UNDEFINED
        };
        if let Some((ref id, ink)) = self.settled_ink {
            if js_strict_eq(id, &active_id) {
                return ink;
            }
        }
        INKS[0]
    }

    fn next_ink(&mut self) -> &'static str {
        let active = runtime::read("active");
        let has_active = active.is_truthy();
        let current = self.current_ink();
        let mut available: Vec<&'static str> = Vec::with_capacity(4);
        for &ink in &INKS {
            if self.latest_ink == Some(ink) {
                continue;
            }
            if has_active && ink == current {
                continue;
            }
            available.push(ink);
        }
        let idx = (js_sys::Math::random() * available.len() as f64).floor() as usize;
        let picked = available.get(idx).copied().unwrap_or(INKS[0]);
        self.latest_ink = Some(picked);
        picked
    }

    fn cancel_choice(&mut self) {
        if let Some(choice) = self.choice.take() {
            choice.pen.remove();
            let _ = dom::call(&choice.animation, "cancel", &[]);
        }
    }

    fn reveal(&mut self, value: f64) {
        let clamped = if value.is_nan() {
            f64::NAN
        } else {
            value.clamp(0.0, 1.0)
        };
        self.progress = clamped;
        let panel_face = runtime::try_invoke("boardFace", &[JsValue::from_f64(clamped - 1.0)])
            .unwrap_or(JsValue::UNDEFINED);
        assign_style_object(&self.panel, &panel_face);
        if let Some(style) = el_style(&self.shade) {
            let _ = style.set_property("opacity", &clamped.to_string());
        }
        let behind_face = runtime::try_invoke("boardFace", &[JsValue::from_f64(clamped)])
            .unwrap_or(JsValue::UNDEFINED);
        assign_style_object(&self.behind, &behind_face);
    }

    fn mount(&self) {
        if dialog_is_open(&self.dialog) {
            return;
        }
        let _ = self.dialog.append_child(self.panel.as_ref());
        if let Some(notices) = runtime::find("notices") {
            let _ = self.head.append_child(notices.as_ref());
        }
        dialog_show_modal(&self.dialog);
        let _ = self.opener.set_attribute("aria-expanded", "true");
        focus_no_scroll(&self.head);
        if let Some(current) = query_selector(&self.panel, "[aria-current]") {
            let opts = runtime::obj(&[("block", JsValue::from_str("nearest"))]);
            let _ = dom::call(current.as_ref(), "scrollIntoView", &[opts]);
        }
    }

    fn stop(&mut self) {
        let Some(motion) = self.motion.take() else {
            return;
        };
        let opacity = computed_style(&self.shade)
            .and_then(|s| s.get_property_value("opacity").ok())
            .map(|s| js_sys::Number::from(JsValue::from_str(&s)).value_of())
            .unwrap_or(0.0);
        self.reveal(opacity);
        let _ = js_sys::Reflect::set(&motion, &JsValue::from_str("onfinish"), &JsValue::NULL);
        self.onfinish_cb = None;
        let _ = dom::call(&motion, "cancel", &[]);
        if let Some(dim) = self.dim.take() {
            let _ = dom::call(&dim, "cancel", &[]);
        }
        if let Some(stack) = self.stack_motion.take() {
            let _ = dom::call(&stack, "cancel", &[]);
        }
    }

    fn reset(&mut self) -> bool {
        self.cancel_choice();
        self.drag = None;
        self.stop();
        if !dialog_is_open(&self.dialog) {
            return false;
        }
        let room_order = runtime::read("roomOrder");
        let _ = dom::call(&room_order, "reset", &[]);
        let _ = runtime::try_invoke("setSidebarSearch", &[JsValue::FALSE]);
        dialog_close(&self.dialog);
        if let Some(split) = runtime::find("split") {
            if let Some(notices) = runtime::find("notices") {
                let _ = split.prepend_with_node_2(self.panel.as_ref(), notices.as_ref());
            } else {
                let _ = split.prepend_with_node_1(self.panel.as_ref());
            }
        }
        let _ = self.opener.set_attribute("aria-expanded", "false");
        if let Some(style) = el_style(&self.panel) {
            let _ = style.remove_property("transform");
        }
        if let Some(style) = el_style(&self.shade) {
            let _ = style.remove_property("opacity");
        }
        if let Some(style) = el_style(&self.behind) {
            let _ = style.remove_property("transform");
        }
        self.progress = 0.0;
        true
    }

    fn eligible(&self) -> bool {
        if !runtime::read("me").is_truthy() {
            return false;
        }
        if !phone_matches() || document_hidden() {
            return false;
        }
        let room_info = runtime::read("roomInfo");
        if dom::get(&room_info, "turning").is_truthy() {
            return false;
        }
        if doc_query_selector("dialog[open]:not(#room-drawer), .action-menu").is_some() {
            return false;
        }
        let active = runtime::read("active");
        let chat_shell = runtime::read("chatShell");
        let page = dom::call(&chat_shell, "page", &[]);
        let standalone = matches!(
            page.as_string().as_deref(),
            Some("welcome" | "bookmarks" | "mentions")
        );
        if !active.is_truthy() && !standalone && !dialog_is_open(&self.dialog) {
            return false;
        }
        if swipe::is_swipe_open() {
            return false;
        }
        if runtime::read("composing").is_truthy() {
            return false;
        }
        let candidates = runtime::read("candidates");
        if js_len(&candidates) > 0.0 {
            return false;
        }
        if html_el_has_attr("data-zoomed") {
            return false;
        }
        selection_is_collapsed()
    }
}

fn underline(ink: &str) -> Element {
    let stroke = make_icon(ink);
    let _ = stroke.set_attribute("class", "selected-stroke");
    stroke
}

fn offset_width(el: &Element) -> f64 {
    if let Some(html) = el.dyn_ref::<HtmlElement>() {
        return html.offset_width() as f64;
    }
    js_num(&dom::get(el.as_ref(), "offsetWidth"))
}

fn settle_drawer(state_rc: &Rc<RefCell<DrawerState>>, open: bool) {
    let (from, progress, panel, shade, behind, reduced, can_animate) = {
        let mut st = state_rc.borrow_mut();
        st.cancel_choice();
        st.drag = None;
        st.stop();
        if open {
            st.mount();
        }
        if !dialog_is_open(&st.dialog) {
            return;
        }
        let from = st.progress;
        st.reveal(if open { 1.0 } else { 0.0 });
        let reduced = st.reduce_matches();
        let can_animate = dom::get(st.panel.as_ref(), "animate").is_function();
        (
            from,
            st.progress,
            st.panel.clone(),
            st.shade.clone(),
            st.behind.clone(),
            reduced,
            can_animate,
        )
    };

    if reduced || !can_animate || progress == from {
        finish_settle(state_rc, open);
        return;
    }

    let options = runtime::try_invoke("boardTiming", &[JsValue::from_f64(progress - from)])
        .unwrap_or(JsValue::UNDEFINED);
    let p_from = runtime::try_invoke("boardFace", &[JsValue::from_f64(from - 1.0)])
        .unwrap_or(JsValue::UNDEFINED);
    let p_to = runtime::try_invoke("boardFace", &[JsValue::from_f64(progress - 1.0)])
        .unwrap_or(JsValue::UNDEFINED);
    let b_from =
        runtime::try_invoke("boardFace", &[JsValue::from_f64(from)]).unwrap_or(JsValue::UNDEFINED);
    let b_to = runtime::try_invoke("boardFace", &[JsValue::from_f64(progress)])
        .unwrap_or(JsValue::UNDEFINED);

    let panel_frames = js_sys::Array::of2(&p_from, &p_to);
    let shade_frames = runtime::obj(&[(
        "opacity",
        js_sys::Array::of2(&JsValue::from_f64(from), &JsValue::from_f64(progress)).into(),
    )]);
    let behind_frames = js_sys::Array::of2(&b_from, &b_to);

    let motion = animate_el(&panel, panel_frames.as_ref(), &options);
    let dim = animate_el(&shade, &shade_frames, &options);
    let stack = animate_el(&behind, behind_frames.as_ref(), &options);

    let Some(motion_val) = motion else {
        finish_settle(state_rc, open);
        return;
    };

    let rc_done = state_rc.clone();
    let cb = Closure::wrap(Box::new(move || {
        finish_settle(&rc_done, open);
    }) as Box<dyn FnMut()>);
    let _ = js_sys::Reflect::set(&motion_val, &JsValue::from_str("onfinish"), cb.as_ref());

    let mut st = state_rc.borrow_mut();
    st.motion = Some(motion_val);
    st.dim = dim;
    st.stack_motion = stack;
    st.onfinish_cb = Some(cb);
}

fn finish_settle(state_rc: &Rc<RefCell<DrawerState>>, open: bool) {
    let opener = {
        let mut st = state_rc.borrow_mut();
        st.motion = None;
        st.dim = None;
        st.stack_motion = None;
        st.onfinish_cb = None;
        if open {
            return;
        }
        st.reset();
        st.opener.clone()
    };

    let inbox = runtime::read("inbox");
    let inbox_open = dom::get(&inbox, "open").is_truthy();
    let active = runtime::read("active");
    if phone_matches() && !inbox_open {
        let archive = active.is_truthy() && dom::get(&active, "archive").is_truthy();
        let target = if archive {
            runtime::find("archive-return").unwrap_or(opener)
        } else {
            opener
        };
        focus_no_scroll(&target);
    }
    if active.is_truthy() {
        let session = runtime::read("sessionVersion");
        spawn_local(async move {
            if let Err(err) = runtime::request("mark", &[active]).await {
                let now = runtime::read("sessionVersion");
                if js_strict_eq(&session, &now) {
                    let msg = runtime::try_invoke("explain", &[err]).unwrap_or(JsValue::UNDEFINED);
                    let _ = runtime::try_invoke("notice", &[msg]);
                }
            }
        });
    }
}

fn finish_turn(state_rc: &Rc<RefCell<DrawerState>>, open: bool) {
    let info = {
        let mut st = state_rc.borrow_mut();
        let Some(drag) = st.drag.take() else {
            return;
        };
        drag.info
    };
    if info {
        let room_info = runtime::read("roomInfo");
        let _ = dom::call(&room_info, "settle", &[JsValue::from_bool(open)]);
    } else {
        settle_drawer(state_rc, open);
    }
}

fn cancel_drag(state_rc: &Rc<RefCell<DrawerState>>) {
    let locked_closing = {
        let mut st = state_rc.borrow_mut();
        match st.drag.as_ref() {
            Some(drag) if drag.locked => Some(drag.closing),
            Some(_) => {
                st.drag = None;
                None
            }
            None => None,
        }
    };
    if let Some(closing) = locked_closing {
        finish_turn(state_rc, closing);
    }
}

fn select_room(state_rc: &Rc<RefCell<DrawerState>>, room: &JsValue, seq: &JsValue) -> JsValue {
    let is_open = dialog_is_open(&state_rc.borrow().dialog);
    let active = runtime::read("active");
    let active_archive = active.is_truthy() && dom::get(&active, "archive").is_truthy();
    let room_id = dom::get(room, "id");
    let active_id = if active.is_truthy() {
        dom::get(&active, "id")
    } else {
        JsValue::UNDEFINED
    };
    if is_open && !active_archive && js_strict_eq(&room_id, &active_id) && !seq.is_truthy() {
        let _ = runtime::try_invoke("revealRoomTitle", &[]);
        settle_drawer(state_rc, false);
        return JsValue::UNDEFINED;
    }
    let opts = runtime::obj(&[("keepDrawer", JsValue::TRUE)]);
    let load = runtime::try_invoke("openRoom", &[room.clone(), seq.clone(), opts])
        .unwrap_or(JsValue::UNDEFINED);
    if dialog_is_open(&state_rc.borrow().dialog) {
        settle_drawer(state_rc, false);
    }
    load
}

fn choose_room_async(
    state_rc: Rc<RefCell<DrawerState>>,
    label: Element,
    cls: String,
    id: JsValue,
    seq: JsValue,
) -> js_sys::Promise {
    // Run the synchronous prefix immediately so animation & choice state exist
    // during the trusted click turn.
    let anim_to_await: Option<(JsValue, &'static str, Element)> = {
        let mut st = state_rc.borrow_mut();
        let already_same = st
            .choice
            .as_ref()
            .and_then(|c| c.pen.parent_node())
            .map(|p| p == *label.as_ref())
            .unwrap_or(false);
        let blocked = dialog_is_open(&st.dialog) && st.motion.is_some() && st.progress == 0.0;
        if already_same || blocked {
            return js_sys::Promise::resolve(&JsValue::UNDEFINED);
        }
        st.cancel_choice();
        let ink = st.next_ink();
        let can_animate = !st.reduce_matches()
            && dom::get(label.as_ref(), "animate").is_function()
            && !document_hidden();
        if can_animate {
            let pen = underline(ink);
            let _ = pen.class_list().add_1("drawing");
            let _ = label.append_child(pen.as_ref());
            let kf1 = runtime::obj(&[("clipPath", JsValue::from_str("inset(0 100% 0 0)"))]);
            let kf2 = runtime::obj(&[
                ("clipPath", JsValue::from_str("inset(0 0% 0 0)")),
                ("offset", JsValue::from_f64(0.84)),
            ]);
            let kf3 = runtime::obj(&[("clipPath", JsValue::from_str("inset(0 0% 0 0)"))]);
            let frames = js_sys::Array::of3(&kf1, &kf2, &kf3);
            let opts = runtime::obj(&[
                ("duration", JsValue::from_f64(225.0)),
                ("easing", JsValue::from_str("cubic-bezier(.32,.14,.48,1)")),
            ]);
            if let Some(animation) = animate_el(&pen, frames.as_ref(), &opts) {
                st.choice = Some(ChoiceState {
                    id: id.clone(),
                    cls,
                    seq: seq.clone(),
                    pen: pen.clone(),
                    animation: animation.clone(),
                });
                Some((animation, ink, pen))
            } else {
                pen.remove();
                None
            }
        } else {
            None
        }
    };

    if anim_to_await.is_none() {
        let rooms = runtime::read("rooms");
        let allowed = find_room_by_id(&rooms, &id);
        let Some(allowed) = allowed else {
            return js_sys::Promise::resolve(&JsValue::UNDEFINED);
        };
        let ink = state_rc.borrow().latest_ink.unwrap_or(INKS[0]);
        state_rc.borrow_mut().settled_ink = Some((id.clone(), ink));
        let active = runtime::read("active");
        let active_id = if active.is_truthy() {
            dom::get(&active, "id")
        } else {
            JsValue::UNDEFINED
        };
        if js_strict_eq(&id, &active_id) {
            let sidebar = runtime::read("sidebarView");
            let _ = dom::call(&sidebar, "markCurrent", &[id, JsValue::from_str(ink)]);
        }
        let ret = select_room(&state_rc, &allowed, &seq);
        return js_sys::Promise::resolve(&ret);
    }

    let (animation, ink, pen) = anim_to_await.unwrap();
    future_to_promise(async move {
        let fin = dom::get(&animation, "finished");
        let promise = js_sys::Promise::resolve(&fin);
        if JsFuture::from(promise).await.is_err() {
            let mut st = state_rc.borrow_mut();
            let same_anim = st
                .choice
                .as_ref()
                .map(|c| js_sys::Object::is(&c.animation, &animation))
                .unwrap_or(false);
            if same_anim {
                st.cancel_choice();
            }
            return Ok(JsValue::UNDEFINED);
        }
        let visible = {
            let mut st = state_rc.borrow_mut();
            let same_anim = st
                .choice
                .as_ref()
                .map(|c| js_sys::Object::is(&c.animation, &animation))
                .unwrap_or(false);
            if !same_anim {
                return Ok(JsValue::UNDEFINED);
            }
            let visible = client_rects_len(&pen) > 0;
            st.cancel_choice();
            visible
        };
        if !visible || document_hidden() || any_open_dialog_except_drawer() {
            return Ok(JsValue::UNDEFINED);
        }
        let rooms = runtime::read("rooms");
        let Some(allowed) = find_room_by_id(&rooms, &id) else {
            return Ok(JsValue::UNDEFINED);
        };
        state_rc.borrow_mut().settled_ink = Some((id.clone(), ink));
        let active = runtime::read("active");
        let active_id = if active.is_truthy() {
            dom::get(&active, "id")
        } else {
            JsValue::UNDEFINED
        };
        if js_strict_eq(&id, &active_id) {
            let sidebar = runtime::read("sidebarView");
            let _ = dom::call(&sidebar, "markCurrent", &[id, JsValue::from_str(ink)]);
        }
        let ret = select_room(&state_rc, &allowed, &seq);
        if ret.is_instance_of::<js_sys::Promise>() {
            JsFuture::from(ret.unchecked_into::<js_sys::Promise>()).await
        } else {
            Ok(ret)
        }
    })
}

fn find_room_by_id(rooms: &JsValue, id: &JsValue) -> Option<JsValue> {
    if !js_sys::Array::is_array(rooms) {
        return None;
    }
    let arr = rooms.unchecked_ref::<js_sys::Array>();
    for i in 0..arr.length() {
        let r = arr.get(i);
        let rid = dom::get(&r, "id");
        if js_strict_eq(&rid, id) {
            return Some(r);
        }
    }
    None
}

fn run_choose_promise(promise: js_sys::Promise) {
    let session = runtime::read("sessionVersion");
    spawn_local(async move {
        if let Err(err) = JsFuture::from(promise).await {
            let now = runtime::read("sessionVersion");
            if js_strict_eq(&session, &now) {
                let msg = runtime::try_invoke("explain", &[err]).unwrap_or(JsValue::UNDEFINED);
                let _ = runtime::try_invoke("notice", &[msg]);
            }
        }
    });
}

fn link_element(
    state_rc: &Rc<RefCell<DrawerState>>,
    cls: &str,
    room: &JsValue,
    seq: &JsValue,
) -> Element {
    let b = make_el("button", cls, None);
    let _ = b.set_attribute("type", "button");
    let tag = if cls == "room-link" { "span" } else { "strong" };
    let room_name = dom::get(room, "name").as_string().unwrap_or_default();
    let label = make_el(tag, "room-name", Some(&room_name));
    let _ = b.append_child(label.as_ref());

    let room_id = dom::get(room, "id");
    let active = runtime::read("active");
    let active_id = if active.is_truthy() {
        dom::get(&active, "id")
    } else {
        JsValue::UNDEFINED
    };

    if cls == "room-link" && js_strict_eq(&room_id, &active_id) {
        let _ = b.set_attribute("aria-current", "page");
        let ink = state_rc.borrow().current_ink();
        let stroke = underline(ink);
        let _ = label.append_child(stroke.as_ref());
    }

    // A live unread-count refresh can rebuild this row while the pen is moving.
    let choice_pen = state_rc.borrow().choice.as_ref().and_then(|c| {
        if js_strict_eq(&c.id, &room_id) && c.cls == cls && js_strict_eq(&c.seq, seq) {
            Some(c.pen.clone())
        } else {
            None
        }
    });
    if let Some(pen) = choice_pen {
        let _ = label.append_child(pen.as_ref());
    }

    let rc = state_rc.clone();
    let cls_owned = cls.to_string();
    let seq_owned = seq.clone();
    set_on_prop(b.as_ref(), "onclick", move |_| {
        let promise = choose_room_async(
            rc.clone(),
            label.clone(),
            cls_owned.clone(),
            room_id.clone(),
            seq_owned.clone(),
        );
        run_choose_promise(promise);
    });

    b
}

pub fn install_room_drawer() -> JsValue {
    if let Some(existing) = DRAWER_HANDLE.with(|c| c.borrow().clone()) {
        return existing;
    }

    let dialog = runtime::id("room-drawer");
    let panel = runtime::id("sidebar");
    let shade = runtime::id("drawer-shade");
    let opener = runtime::id("open-drawer");
    let head = query_selector(&panel, ".sidebar-head").expect(".sidebar-head should exist");
    let split = runtime::id("split");
    let behind = query_selector(&split, "main").expect("#split main should exist");
    let reduce = match_media("(prefers-reduced-motion: reduce)");

    let state_rc = Rc::new(RefCell::new(DrawerState {
        dialog: dialog.clone(),
        panel: panel.clone(),
        shade: shade.clone(),
        opener: opener.clone(),
        head,
        behind: behind.clone(),
        reduce,
        drag: None,
        motion: None,
        dim: None,
        stack_motion: None,
        onfinish_cb: None,
        progress: 0.0,
        swiped: false,
        choice: None,
        settled_ink: None,
        latest_ink: None,
    }));

    let document = doc();
    let win = window();

    // pointerdown (capture)
    {
        let rc = state_rc.clone();
        listen_opts(
            document.as_ref(),
            "pointerdown",
            true,
            None,
            move |ev: Event| {
                let Ok(e) = ev.dyn_into::<PointerEvent>() else {
                    return;
                };
                {
                    let mut st = rc.borrow_mut();
                    let cancel_ch = st
                        .choice
                        .as_ref()
                        .map(|c| {
                            let btn = closest(&c.pen, "button");
                            match (btn, target_element(e.as_ref())) {
                                (Some(b), Some(t)) => !node_contains_el(&b, &t),
                                _ => true,
                            }
                        })
                        .unwrap_or(false);
                    if cancel_ch {
                        st.cancel_choice();
                    }
                }
                cancel_drag(&rc); // A second contact never commits the first gesture.
                {
                    let mut st = rc.borrow_mut();
                    st.swiped = false;
                }
                if e.pointer_type() != "touch"
                    || !e.is_primary()
                    || !rc.borrow().eligible()
                    || !swipe::in_app_swipe_area(e.client_x() as f64, swipe::drawer_edge_inset())
                {
                    return;
                }
                let Some(point) = element_from_point(e.client_x() as f64, e.client_y() as f64)
                else {
                    return;
                };
                let is_open = dialog_is_open(&rc.borrow().dialog);
                let room_info = runtime::read("roomInfo");
                let info_visible = dom::get(&room_info, "visible").is_truthy();
                let closing = is_open || info_visible;
                let mut left = is_open;
                let mut right = info_visible;
                if is_open {
                    let d_contains = node_contains_el(&rc.borrow().dialog, &point);
                    if !d_contains
                        || closest(
                            &point,
                            "a,pre,.md-table-wrap,input,textarea,select,[contenteditable]",
                        )
                        .is_some()
                    {
                        return;
                    }
                } else if info_visible {
                    let info_sel = format!("{SWIPE_REPLY_CONTROL},summary,label");
                    if closest(&point, "#room-info").is_none()
                        || closest(&point, &info_sel).is_some()
                    {
                        return;
                    }
                } else if closest(&point, "#bookmarks, #mentions").is_some() {
                    // Result rows are buttons. Reserve taps until horizontal lock.
                    right = true;
                } else {
                    let control = closest(&point, SWIPE_REPLY_CONTROL);
                    if closest(&point, "#welcome, #feed, #room > .pane-header").is_none() {
                        return;
                    }
                    if let Some(ctrl) = control {
                        if !matches_selector(&ctrl, ".author-mention") {
                            return;
                        }
                    }
                    // Assign ownership at contact, not after a short/abandoned delete or
                    // reply. Only the bubble reserves right, and left if deletable.
                    let active = runtime::read("active");
                    let active_archive =
                        active.is_truthy() && dom::get(&active, "archive").is_truthy();
                    right = reply_bubble(&point).is_none();
                    left = active.is_truthy()
                        && !active_archive
                        && swipe::delete_swipe_row(&point).is_none();
                    if !left && !right {
                        return;
                    }
                }
                let active = runtime::read("active");
                rc.borrow_mut().drag = Some(DragState {
                    closing,
                    left,
                    right,
                    view: active,
                    id: e.pointer_id(),
                    x: e.client_x() as f64,
                    y: e.client_y() as f64,
                    time: e.time_stamp(),
                    locked: false,
                    sign: 0.0,
                    info: false,
                    width: 0.0,
                });
            },
        );
    }

    // pointermove (bubble)
    {
        let rc = state_rc.clone();
        listen_opts(
            document.as_ref(),
            "pointermove",
            false,
            None,
            move |ev: Event| {
                let Ok(e) = ev.dyn_into::<PointerEvent>() else {
                    return;
                };
                let matches_drag = rc
                    .borrow()
                    .drag
                    .as_ref()
                    .map(|d| d.id == e.pointer_id())
                    .unwrap_or(false);
                if !matches_drag {
                    return;
                }
                let active = runtime::read("active");
                let should_cancel = {
                    let st = rc.borrow();
                    let d = st.drag.as_ref().unwrap();
                    !st.eligible() || !js_strict_eq(&d.view, &active)
                };
                if should_cancel {
                    cancel_drag(&rc);
                    return;
                }
                let (delta, dy, was_locked) = {
                    let st = rc.borrow();
                    let d = st.drag.as_ref().unwrap();
                    (
                        e.client_x() as f64 - d.x,
                        (e.client_y() as f64 - d.y).abs(),
                        d.locked,
                    )
                };
                if !was_locked {
                    let (elapsed, left, right, closing) = {
                        let st = rc.borrow();
                        let d = st.drag.as_ref().unwrap();
                        (e.time_stamp() - d.time, d.left, d.right, d.closing)
                    };
                    if delta.abs().max(dy) < 10.0 {
                        return;
                    }
                    if elapsed > 400.0 || (dy >= 18.0 && dy > 1.2 * delta.abs()) {
                        cancel_drag(&rc);
                        return;
                    }
                    if delta.abs() < 1.6 * dy {
                        return;
                    }
                    if if delta < 0.0 { !left } else { !right } {
                        cancel_drag(&rc);
                        return;
                    }
                    let room_info = runtime::read("roomInfo");
                    let info_visible = dom::get(&room_info, "visible").is_truthy();
                    let sign = delta.signum();
                    let info = if closing { info_visible } else { delta < 0.0 };
                    let mut st = rc.borrow_mut();
                    st.swiped = true;
                    if !info {
                        st.cancel_choice();
                        st.stop();
                        if !st.reduce_matches() {
                            st.mount();
                        }
                    }
                    let width = if info {
                        offset_width(&st.behind)
                    } else {
                        offset_width(&st.panel)
                    };
                    if let Some(d) = st.drag.as_mut() {
                        d.locked = true;
                        d.sign = sign;
                        d.info = info;
                        d.width = width;
                    }
                }
                let (reduced, info, sign, width, closing) = {
                    let st = rc.borrow();
                    let d = st.drag.as_ref().unwrap();
                    (st.reduce_matches(), d.info, d.sign, d.width, d.closing)
                };
                if reduced {
                    return;
                }
                let distance = delta * sign / width;
                let value = if closing { 1.0 - distance } else { distance };
                if info {
                    let room_info = runtime::read("roomInfo");
                    let _ = dom::call(&room_info, "reveal", &[JsValue::from_f64(value)]);
                } else {
                    rc.borrow_mut().reveal(value);
                }
            },
        );
    }

    // pointerup (bubble)
    {
        let rc = state_rc.clone();
        listen_opts(
            document.as_ref(),
            "pointerup",
            false,
            None,
            move |ev: Event| {
                let Ok(e) = ev.dyn_into::<PointerEvent>() else {
                    return;
                };
                let info = {
                    let st = rc.borrow();
                    let Some(d) = st.drag.as_ref() else {
                        return;
                    };
                    if d.id != e.pointer_id() {
                        return;
                    }
                    let active = runtime::read("active");
                    if !d.locked || !st.eligible() || !js_strict_eq(&d.view, &active) {
                        None
                    } else {
                        let dx = (e.client_x() as f64 - d.x) * d.sign;
                        let dy = (e.client_y() as f64 - d.y).abs();
                        let threshold = 112.0_f64.min(inner_width() * 0.24);
                        let accept = dx >= threshold && dx > 1.8 * dy;
                        Some(accept != d.closing)
                    }
                };
                match info {
                    None => cancel_drag(&rc),
                    Some(open) => finish_turn(&rc, open),
                }
            },
        );
    }

    // Consume a horizontal fling only after axis lock.
    let surfaces = [
        runtime::find("welcome"),
        runtime::find("bookmarks"),
        runtime::find("mentions"),
        runtime::find("feed"),
        runtime::find("room").and_then(|r| query_selector(&r, ".pane-header")),
        runtime::find("room-info"),
        Some(dialog.clone()),
    ];
    for surface in surfaces.into_iter().flatten() {
        let rc = state_rc.clone();
        listen_opts(
            surface.as_ref(),
            "touchmove",
            false,
            Some(false),
            move |ev: Event| {
                let Ok(e) = ev.dyn_into::<TouchEvent>() else {
                    return;
                };
                if rc.borrow().swiped && e.cancelable() && e.touches().length() == 1 {
                    e.prevent_default();
                }
            },
        );
    }

    // A swipe across a room or result button must not also activate it.
    for surface in [
        Some(dialog.clone()),
        runtime::find("bookmarks"),
        runtime::find("mentions"),
    ]
    .into_iter()
    .flatten()
    {
        let rc = state_rc.clone();
        listen_opts(surface.as_ref(), "click", true, None, move |ev: Event| {
            let detail = dom::get(ev.as_ref(), "detail").as_f64().unwrap_or(0.0);
            if rc.borrow().swiped && detail != 0.0 {
                ev.prevent_default();
                ev.stop_propagation();
            }
        });
    }

    {
        let rc = state_rc.clone();
        listen_opts(document.as_ref(), "pointercancel", false, None, move |_| {
            cancel_drag(&rc);
        });
    }
    {
        let rc = state_rc.clone();
        listen_opts(
            document.as_ref(),
            "keydown",
            true,
            None,
            move |ev: Event| {
                let Ok(e) = ev.dyn_into::<KeyboardEvent>() else {
                    return;
                };
                let k = e.key();
                if k != "Enter" && k != " " {
                    rc.borrow_mut().cancel_choice();
                }
            },
        );
    }
    {
        let rc = state_rc.clone();
        listen_opts(
            document.as_ref(),
            "visibilitychange",
            false,
            None,
            move |_| {
                rc.borrow_mut().cancel_choice();
            },
        );
    }
    {
        let rc = state_rc.clone();
        listen_opts(
            document.as_ref(),
            "visibilitychange",
            false,
            None,
            move |_| {
                cancel_drag(&rc);
            },
        );
    }
    {
        let rc = state_rc.clone();
        listen_opts(win.as_ref(), "blur", false, None, move |_| {
            cancel_drag(&rc);
        });
    }
    {
        let phone = runtime::read("phone");
        let rc = state_rc.clone();
        let on_phone_change = move |_ev: Event| {
            let drag_info = rc.borrow().drag.as_ref().map(|d| d.info).unwrap_or(false);
            if drag_info {
                cancel_drag(&rc);
            }
            rc.borrow_mut().reset();
        };
        if let Some(mql) = phone.dyn_ref::<MediaQueryList>() {
            listen_media_change(mql, on_phone_change);
        } else if phone.is_object() {
            let _ = dom::call(
                &phone,
                "addEventListener",
                &[
                    JsValue::from_str("change"),
                    Closure::wrap(Box::new(on_phone_change) as Box<dyn FnMut(Event)>)
                        .into_js_value(),
                ],
            );
        }
    }

    {
        let rc = state_rc.clone();
        set_on_prop(opener.as_ref(), "onclick", move |_| {
            let room_info = runtime::read("roomInfo");
            if !runtime::read("me").is_truthy()
                || !phone_matches()
                || document_hidden()
                || dom::get(&room_info, "visible").is_truthy()
                || doc_query_selector("dialog[open]").is_some()
            {
                return;
            }
            let _ = runtime::try_invoke("closeActions", &[]);
            let _ = runtime::try_invoke("closeMentions", &[]);
            swipe::dismiss_swipe();
            settle_drawer(&rc, true);
        });
    }

    {
        let rc = state_rc.clone();
        set_on_prop(shade.as_ref(), "onclick", move |_| {
            settle_drawer(&rc, false);
        });
    }

    {
        let rc = state_rc.clone();
        set_on_prop(dialog.as_ref(), "oncancel", move |ev: Event| {
            ev.prevent_default();
            settle_drawer(&rc, false);
        });
    }

    DRAWER.with(|c| {
        *c.borrow_mut() = Some(state_rc.clone());
    });

    // Build JS handle matching exact original surface.
    let rc_reset = state_rc.clone();
    let reset_fn = Closure::wrap(
        Box::new(move || -> bool { rc_reset.borrow_mut().reset() }) as Box<dyn FnMut() -> bool>
    );

    let rc_link = state_rc.clone();
    let link_fn = Closure::wrap(Box::new(
        move |cls: String, room: JsValue, seq: JsValue| -> JsValue {
            link_element(&rc_link, &cls, &room, &seq).into()
        },
    ) as Box<dyn FnMut(String, JsValue, JsValue) -> JsValue>);

    let rc_ink = state_rc.clone();
    let current_ink_fn =
        Closure::wrap(
            Box::new(move || -> String { rc_ink.borrow().current_ink().to_string() })
                as Box<dyn FnMut() -> String>,
        );

    let rc_open_label = state_rc.clone();
    let open_label_fn = Closure::wrap(Box::new(move |label: JsValue, id: JsValue| {
        if let Some(el) = label.dyn_ref::<Element>() {
            let promise = choose_room_async(
                rc_open_label.clone(),
                el.clone(),
                "room-link".to_string(),
                id,
                JsValue::UNDEFINED,
            );
            run_choose_promise(promise);
        }
    }) as Box<dyn FnMut(JsValue, JsValue)>);

    let rc_initial = state_rc.clone();
    let initial_fn = Closure::wrap(Box::new(move || {
        let mut st = rc_initial.borrow_mut();
        st.mount();
        st.reveal(1.0);
    }) as Box<dyn FnMut()>);

    let rc_close = state_rc.clone();
    let close_fn = Closure::wrap(Box::new(move || {
        settle_drawer(&rc_close, false);
    }) as Box<dyn FnMut()>);

    let rc_select = state_rc.clone();
    let select_fn = Closure::wrap(Box::new(move |room: JsValue, seq: JsValue| -> JsValue {
        select_room(&rc_select, &room, &seq)
    }) as Box<dyn FnMut(JsValue, JsValue) -> JsValue>);

    let handle = runtime::obj(&[
        ("reset", reset_fn.into_js_value()),
        ("link", link_fn.into_js_value()),
        ("currentInk", current_ink_fn.into_js_value()),
        ("openLabel", open_label_fn.into_js_value()),
        ("initial", initial_fn.into_js_value()),
        ("close", close_fn.into_js_value()),
        ("select", select_fn.into_js_value()),
    ]);

    DRAWER_HANDLE.with(|c| {
        *c.borrow_mut() = Some(handle.clone());
    });
    handle
}
