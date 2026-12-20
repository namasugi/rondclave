use std::cell::RefCell;

use js_sys::Array;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Animation, Element, EventTarget, HtmlElement};

use crate::dom;
use crate::nav::helpers::{
    animate_el, focus_no_scroll, has_animate, has_open_dialog, is_truthy, media_matches,
    remove_style, set_onclick, set_style,
};
use crate::runtime;

struct RoomInfoState {
    installed: bool,
    progress: f64,
    motion: Option<Animation>,
    under: Option<Animation>,
    onfinish: Option<Closure<dyn FnMut()>>,
    gen: u64,
}

struct TitleState {
    installed: bool,
    timer: Option<f64>,
    timer_cb: Option<Closure<dyn FnMut()>>,
    ink: Option<JsValue>,
}

thread_local! {
    static ROOM_INFO: RefCell<RoomInfoState> = const {
        RefCell::new(RoomInfoState {
            installed: false,
            progress: 0.0,
            motion: None,
            under: None,
            onfinish: None,
            gen: 0,
        })
    };
    static TITLE: RefCell<TitleState> = const {
        RefCell::new(TitleState {
            installed: false,
            timer: None,
            timer_cb: None,
            ink: None,
        })
    };
}

fn chat_main() -> HtmlElement {
    dom::document()
        .query_selector("#split main")
        .ok()
        .flatten()
        .expect("missing #split main")
        .unchecked_into::<HtmlElement>()
}

fn info_el() -> HtmlElement {
    runtime::id("room-info").unchecked_into::<HtmlElement>()
}

fn board_transform(value: f64) -> String {
    let typing = dom::document()
        .document_element()
        .map(|d| d.has_attribute("data-typing"))
        .unwrap_or(false);
    let roll = !media_matches("reducedInkMotion") && !typing;
    let deg = if roll { value * 54.0 } else { 0.0 };
    format!(
        "translateX({}%) perspective(1050px) rotateY({deg}deg)",
        value * 100.0
    )
}

#[wasm_bindgen(js_name = boardFace)]
pub fn board_face(value: f64) -> JsValue {
    runtime::obj(&[("transform", board_transform(value).into())])
}

#[wasm_bindgen(js_name = boardTiming)]
pub fn board_timing(distance: f64) -> JsValue {
    runtime::obj(&[
        ("duration", (318.0 * distance.abs()).into()),
        ("easing", "cubic-bezier(.21,.74,.22,1)".into()),
    ])
}

pub fn room_info_visible() -> bool {
    !info_el().hidden()
}

pub fn room_info_turning() -> bool {
    ROOM_INFO.with(|cell| cell.borrow().motion.is_some())
}

pub fn room_info_reveal(value: f64) {
    let progress = value.clamp(0.0, 1.0);
    ROOM_INFO.with(|cell| cell.borrow_mut().progress = progress);
    let info = info_el();
    let chat = chat_main();
    if info.hidden() {
        info.set_hidden(false);
        info.set_inert(true);
        info.set_scroll_top(0);
        let _ = chat.set_attribute("data-turning", "");
        runtime::invoke("loadRoomParticipants", &[]);
        dom::call(&runtime::read("webPush"), "loadTable", &[]);
        let _ = runtime::try_invoke("loadRoomPins", &[]);
    }
    let _ = chat.remove_attribute("data-covered");
    set_style(info.as_ref(), "transform", &board_transform(1.0 - progress));
    set_style(chat.as_ref(), "transform", &board_transform(-progress));
}

pub fn room_info_reset() {
    let info = info_el();
    if info.hidden() {
        return;
    }
    let (motion, under, onfinish) = ROOM_INFO.with(|cell| {
        let mut state = cell.borrow_mut();
        state.gen += 1;
        state.progress = 0.0;
        (
            state.motion.take(),
            state.under.take(),
            state.onfinish.take(),
        )
    });
    if let Some(m) = motion {
        m.set_onfinish(None);
        m.cancel();
    }
    if let Some(u) = under {
        u.cancel();
    }
    drop(onfinish);
    let chat = chat_main();
    chat.set_inert(false);
    let _ = chat.remove_attribute("data-turning");
    let _ = chat.remove_attribute("data-covered");
    remove_style(chat.as_ref(), "transform");
    remove_style(info.as_ref(), "transform");
    info.set_hidden(true);
    let opener = runtime::id("peek-mobile");
    let _ = opener.set_attribute("aria-expanded", "false");
    runtime::invoke("closeRoomEditor", &[]);
    runtime::invoke("setUiLabel", &[runtime::id("participant-change").into()]);
    runtime::invoke("clearRoomParticipants", &[]);
    dom::call(&runtime::read("webPush"), "clearTable", &[]);
    runtime::invoke("scheduleReads", &[]);
}

fn room_info_done(open: bool) {
    let onfinish = ROOM_INFO.with(|cell| {
        let mut state = cell.borrow_mut();
        state.motion = None;
        state.under = None;
        state.onfinish.take()
    });
    drop(onfinish);
    if open {
        let chat = chat_main();
        let info = info_el();
        // No lingering transformed stacking context on either settled face.
        let _ = chat.set_attribute("data-covered", "");
        remove_style(chat.as_ref(), "transform");
        remove_style(info.as_ref(), "transform");
    } else {
        room_info_reset();
        let opener = runtime::id("peek-mobile");
        focus_no_scroll(&opener);
        let active = runtime::read("active");
        if is_truthy(&active) {
            let mark_task = Closure::once_into_js(move || runtime::invoke("mark", &[active]));
            runtime::invoke("run", &[mark_task]);
        }
    }
}

pub fn room_info_settle(open: bool) {
    let active = runtime::read("active");
    let info = info_el();
    if !is_truthy(&active) || is_truthy(&dom::get(&active, "archive")) || (!open && info.hidden()) {
        return;
    }
    let (prev_motion, prev_under, prev_cb) = ROOM_INFO.with(|cell| {
        let mut state = cell.borrow_mut();
        state.gen += 1;
        (
            state.motion.take(),
            state.under.take(),
            state.onfinish.take(),
        )
    });
    if let Some(m) = prev_motion {
        m.set_onfinish(None);
        m.cancel();
    }
    if let Some(u) = prev_under {
        u.cancel();
    }
    drop(prev_cb);

    let from = ROOM_INFO.with(|cell| cell.borrow().progress);
    let target = if open { 1.0 } else { 0.0 };
    room_info_reveal(target);
    let chat = chat_main();
    chat.set_inert(true);
    info.set_inert(!open);
    let opener = runtime::id("peek-mobile");
    let _ = opener.set_attribute("aria-expanded", if open { "true" } else { "false" });
    if open {
        let back = runtime::id("close-info");
        focus_no_scroll(&back);
    }

    if media_matches("reducedInkMotion") || !has_animate(info.as_ref()) || target == from {
        room_info_done(open);
        return;
    }

    let timing = board_timing(target - from);
    let info_frames = Array::of2(&board_face(1.0 - from), &board_face(1.0 - target));
    let chat_frames = Array::of2(&board_face(-from), &board_face(-target));
    let motion = animate_el(info.as_ref(), &info_frames, &timing);
    let under = animate_el(chat.as_ref(), &chat_frames, &timing);
    let Some(motion) = motion else {
        if let Some(u) = under {
            u.cancel();
        }
        room_info_done(open);
        return;
    };

    let turn_gen = ROOM_INFO.with(|cell| cell.borrow().gen);
    let onfinish = Closure::wrap(Box::new(move || {
        let current = ROOM_INFO.with(|cell| cell.borrow().gen);
        if current == turn_gen {
            room_info_done(open);
        }
    }) as Box<dyn FnMut()>);
    motion.set_onfinish(Some(onfinish.as_ref().unchecked_ref()));

    ROOM_INFO.with(|cell| {
        let mut state = cell.borrow_mut();
        state.motion = Some(motion);
        state.under = under;
        state.onfinish = Some(onfinish);
    });
}

#[wasm_bindgen]
pub struct RoomInfo;

#[wasm_bindgen]
impl RoomInfo {
    pub fn reset(&self) {
        room_info_reset();
    }

    pub fn reveal(&self, value: f64) {
        room_info_reveal(value);
    }

    pub fn settle(&self, open: bool) {
        room_info_settle(open);
    }

    #[wasm_bindgen(getter)]
    pub fn visible(&self) -> bool {
        room_info_visible()
    }

    #[wasm_bindgen(getter)]
    pub fn turning(&self) -> bool {
        room_info_turning()
    }
}

#[wasm_bindgen(js_name = installRoomInfo)]
pub fn install_room_info() -> RoomInfo {
    let needs_install = ROOM_INFO.with(|cell| {
        let mut state = cell.borrow_mut();
        if state.installed {
            false
        } else {
            state.installed = true;
            true
        }
    });
    if needs_install {
        let opener = runtime::id("peek-mobile");
        set_onclick(&opener, |_| {
            let active = runtime::read("active");
            if !is_truthy(&active)
                || is_truthy(&dom::get(&active, "archive"))
                || !info_el().hidden()
                || has_open_dialog()
            {
                return;
            }
            runtime::invoke("closeActions", &[]);
            runtime::invoke("closeMentions", &[]);
            runtime::invoke("dismissSwipe", &[]);
            room_info_settle(true);
        });
        let pins_pill = runtime::id("room-pins-pill");
        set_onclick(&pins_pill, |_| {
            let active = runtime::read("active");
            if !is_truthy(&active) || is_truthy(&dom::get(&active, "archive")) || has_open_dialog()
            {
                return;
            }
            runtime::invoke("closeActions", &[]);
            runtime::invoke("closeMentions", &[]);
            runtime::invoke("dismissSwipe", &[]);
            if info_el().hidden() {
                room_info_settle(true);
            }
            if let Some(pins) = runtime::find("room-pins") {
                let opts = runtime::obj(&[("block", "start".into())]);
                dom::call(pins.as_ref(), "scrollIntoView", &[opts]);
            }
        });
        let back = runtime::id("close-info");
        set_onclick(&back, |_| room_info_settle(false));
    }
    RoomInfo
}

#[wasm_bindgen(js_name = resetRoomTitle)]
pub fn reset_room_title() {
    let (timer, timer_cb, ink) = TITLE.with(|cell| {
        let mut state = cell.borrow_mut();
        (state.timer.take(), state.timer_cb.take(), state.ink.take())
    });
    if let Some(id) = timer {
        if let Some(win) = web_sys::window() {
            dom::clear_timeout(&win, id);
        }
    }
    drop(timer_cb);
    if let Some(motion) = ink {
        let effect = dom::get(&motion, "effect");
        let target = dom::get(&effect, "target");
        if let Some(el) = target.dyn_ref::<Element>() {
            let _ = el.remove_attribute("data-title-ink");
        }
        dom::call(&motion, "cancel", &[]);
    }
    let _ = runtime::id("title").remove_attribute("data-faded");
}

#[wasm_bindgen(js_name = revealRoomTitle)]
pub fn reveal_room_title() {
    reset_room_title();
    if let Some(win) = web_sys::window() {
        let cb = Closure::wrap(Box::new(|| {
            TITLE.with(|cell| {
                let mut state = cell.borrow_mut();
                state.timer = None;
                state.timer_cb = None;
            });
            let _ = runtime::id("title").set_attribute("data-faded", "");
        }) as Box<dyn FnMut()>);
        if let Ok(timer_id) = dom::set_timeout(&win, cb.as_ref().unchecked_ref(), 5000) {
            TITLE.with(|cell| {
                let mut state = cell.borrow_mut();
                state.timer = Some(timer_id);
                state.timer_cb = Some(cb);
            });
        }
    }

    let label = runtime::id("title").first_element_child();
    let Some(label) = label else {
        return;
    };
    if !media_matches("phone") {
        return;
    }

    let frames = Array::of2(
        &runtime::obj(&[("opacity", 0.0.into()), ("maskPosition", "80% 0%".into())]),
        &runtime::obj(&[("opacity", 1.0.into()), ("maskPosition", "0% 0%".into())]),
    );
    let motion = runtime::invoke(
        "inkMotion",
        &[label.clone().into(), frames.into(), 218.0.into()],
    );
    if !is_truthy(&motion) {
        return;
    }
    TITLE.with(|cell| cell.borrow_mut().ink = Some(motion.clone()));
    let _ = label.set_attribute("data-title-ink", "");

    let finished = dom::get(&motion, "finished");
    if is_truthy(&finished) {
        let promise = js_sys::Promise::resolve(&finished);
        let motion_clone = motion.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let _ = wasm_bindgen_futures::JsFuture::from(promise).await;
            let same = TITLE.with(|cell| {
                cell.borrow()
                    .ink
                    .as_ref()
                    .map(|cur| js_sys::Object::is(cur, &motion_clone))
                    .unwrap_or(false)
            });
            if same {
                let _ = label.remove_attribute("data-title-ink");
                TITLE.with(|cell| cell.borrow_mut().ink = None);
            }
        });
    }
}

pub fn install_room_title_listeners() {
    let needs_install = TITLE.with(|cell| {
        let mut state = cell.borrow_mut();
        if state.installed {
            false
        } else {
            state.installed = true;
            true
        }
    });
    if !needs_install {
        return;
    }
    let reduced = runtime::read("reducedInkMotion");
    if let Some(target) = reduced.dyn_ref::<EventTarget>() {
        dom::listen(target, "change", |_| {
            if media_matches("reducedInkMotion") {
                let ink = TITLE.with(|cell| cell.borrow().ink.clone());
                if let Some(m) = ink {
                    dom::call(&m, "cancel", &[]);
                }
            }
        });
    }
    let phone = runtime::read("phone");
    if let Some(target) = phone.dyn_ref::<EventTarget>() {
        dom::listen(target, "change", |_| {
            if !media_matches("phone") {
                let ink = TITLE.with(|cell| cell.borrow().ink.clone());
                if let Some(m) = ink {
                    dom::call(&m, "cancel", &[]);
                }
            }
        });
    }
}
