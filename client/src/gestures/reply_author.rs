use std::cell::RefCell;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{spawn_local, JsFuture};
use web_sys::{Element, Event, KeyboardEvent, MediaQueryList, Node, PointerEvent, TouchEvent};

use crate::dom;
use crate::runtime;

use super::swipe;
use super::util::{
    active_element, animate_el, can_write, closest, doc, doc_query_selector, document_hidden,
    el_style, element_from_point, element_rect, html_el_has_attr, inner_width, is_connected,
    js_len, js_strict_eq, listen_media_change, listen_opts, make_el, make_icon, map_get,
    match_media, math_hypot, parse_seq_from_id, performance_now, phone_matches,
    selection_is_collapsed, set_on_prop, target_element, viewport_scale, window,
};

pub const SWIPE_REPLY_CONTROL: &str =
    "button,a,pre,.md-table-wrap,.attachments,.action-menu,input,textarea,select,[contenteditable]";
const SWIPE_REPLY_DISTANCE: f64 = 48.0;
const MENTION_TAP_SLOP: f64 = 8.0;
const MENTION_SCROLL_QUIET: f64 = 120.0;

struct ReplyGesture {
    view: JsValue,
    msg: JsValue,
    row: Element,
    bubble: Element,
    distance: f64,
    id: i32,
    x: f64,
    y: f64,
    time: f64,
    cue: Option<Element>,
    shift: f64,
}

struct BubbleTouch {
    row: Element,
    x: f64,
    y: f64,
    axis: Option<char>,
}

struct AuthorTap {
    action: Element,
    view: JsValue,
    id: i32,
    x: f64,
    y: f64,
    top: f64,
    ready: bool,
}

thread_local! {
    static SWIPE_REPLY_REDUCED: RefCell<Option<MediaQueryList>> = const { RefCell::new(None) };
    static REPLY_GESTURE: RefCell<Option<ReplyGesture>> = const { RefCell::new(None) };
    static BUBBLE_TOUCH: RefCell<Option<BubbleTouch>> = const { RefCell::new(None) };
    static AUTHOR_TAP: RefCell<Option<AuthorTap>> = const { RefCell::new(None) };
    static FEED_SCROLL_AT: RefCell<f64> = const { RefCell::new(f64::NEG_INFINITY) };
    static FEED_SCROLL_TOP: RefCell<f64> = const { RefCell::new(0.0) };
}

fn reduced_matches() -> bool {
    SWIPE_REPLY_REDUCED.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|m| m.matches())
            .unwrap_or_else(super::util::reduced_motion)
    })
}

pub fn reply_bubble(point: &Element) -> Option<Element> {
    closest(point, "article.message:not(.deleted) .bubble")
}

pub fn stop_reply_gesture(animate: bool) {
    let gesture = REPLY_GESTURE.with(|c| c.borrow_mut().take());
    let Some(g) = gesture else {
        return;
    };
    let reduced = reduced_matches();
    if let Some(cue) = g.cue {
        let opacity = el_style(&cue)
            .and_then(|s| s.get_property_value("opacity").ok())
            .map(|s| s.parse::<f64>().unwrap_or(0.0))
            .unwrap_or(0.0);
        if animate && !reduced && opacity > 0.0 {
            let kf1 = runtime::obj(&[("opacity", JsValue::from_str(&opacity.to_string()))]);
            let kf2 = runtime::obj(&[("opacity", JsValue::from_f64(0.0))]);
            let frames = js_sys::Array::of2(&kf1, &kf2);
            let opts = runtime::obj(&[
                ("duration", JsValue::from_f64(135.0)),
                ("easing", JsValue::from_str("ease-out")),
            ]);
            if let Some(fade) = animate_el(&cue, frames.as_ref(), &opts) {
                let fin = dom::get(&fade, "finished");
                if fin.is_object() || fin.is_function() {
                    let promise = js_sys::Promise::resolve(&fin);
                    let cue_rm = cue.clone();
                    spawn_local(async move {
                        let _ = JsFuture::from(promise).await;
                        cue_rm.remove();
                    });
                } else {
                    cue.remove();
                }
            } else {
                cue.remove();
            }
        } else {
            cue.remove();
        }
    }
    let _ = g.bubble.remove_attribute("data-swipe-reply");
    if let Some(style) = el_style(&g.bubble) {
        let _ = style.remove_property("--reply-shift");
    }
    if animate && g.shift != 0.0 && !reduced {
        let kf1 = runtime::obj(&[("translate", JsValue::from_str(&format!("{}px 0", g.shift)))]);
        let kf2 = runtime::obj(&[("translate", JsValue::from_str("0 0"))]);
        let frames = js_sys::Array::of2(&kf1, &kf2);
        let opts = runtime::obj(&[
            ("duration", JsValue::from_f64(195.0)),
            ("easing", JsValue::from_str("cubic-bezier(.2,.78,.25,1)")),
        ]);
        let _ = animate_el(&g.bubble, frames.as_ref(), &opts);
    }
}

fn can_swipe_reply() -> bool {
    if !phone_matches() {
        return false;
    }
    let active = runtime::read("active");
    if !active.is_truthy() || !dom::get(&active, "loaded").is_truthy() {
        return false;
    }
    let room = dom::get(&active, "room");
    if !can_write(&room) {
        return false;
    }
    let draft = dom::get(&active, "draft");
    if dom::get(&draft, "sending").is_truthy() || dom::get(&draft, "attempt").is_truthy() {
        return false;
    }
    let room_info = runtime::read("roomInfo");
    if dom::get(&room_info, "visible").is_truthy() {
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
    if document_hidden() {
        return false;
    }
    if doc_query_selector("dialog[open], .action-menu").is_some() {
        return false;
    }
    if html_el_has_attr("data-zoomed") {
        return false;
    }
    selection_is_collapsed()
}

fn moved_off_tap(e: &PointerEvent, tap: &AuthorTap) -> bool {
    math_hypot(e.client_x() as f64 - tap.x, e.client_y() as f64 - tap.y) >= MENTION_TAP_SLOP
}

fn over_author(e: &PointerEvent, action: &Element) -> bool {
    element_from_point(e.client_x() as f64, e.client_y() as f64)
        .and_then(|el| closest(&el, ".author-mention"))
        .as_ref()
        == Some(action)
}

fn cancel_author_tap() {
    AUTHOR_TAP.with(|c| {
        *c.borrow_mut() = None;
    });
}

fn feed_scroll_top(feed: &Element) -> f64 {
    feed.scroll_top() as f64
}

pub fn author_mention_button(view: &JsValue, msg: &JsValue, label: &Node) -> Element {
    let action = make_el("button", "author-mention", None);
    let _ = action.set_attribute("type", "button");
    let _ = action.append_child(label);
    let label_text = label.text_content().unwrap_or_default();
    let aria = dom::tr(
        "message.mentionAuthor",
        &[("name", JsValue::from_str(&label_text))],
    );
    let _ = action.set_attribute("aria-label", &aria);

    // Preserve an already focused composer (including iOS's keyboard).
    set_on_prop(action.as_ref(), "onmousedown", |ev: Event| {
        if let (Some(active), Some(body)) = (active_element(), runtime::find("body")) {
            if active == body {
                ev.prevent_default();
            }
        }
    });

    let action_click = action.clone();
    let view_click = view.clone();
    let msg_click = msg.clone();
    set_on_prop(action.as_ref(), "onclick", move |ev: Event| {
        let tap = AUTHOR_TAP.with(|c| c.borrow_mut().take());
        let has_pointer = dom::get(ev.as_ref(), "pointerType").is_truthy();
        let has_detail = dom::get(ev.as_ref(), "detail").is_truthy();
        if has_pointer || has_detail {
            let Some(tap) = tap else {
                return;
            };
            let current_top = runtime::find("feed")
                .map(|f| feed_scroll_top(&f))
                .unwrap_or(0.0);
            if !tap.ready
                || tap.action != action_click
                || !js_strict_eq(&tap.view, &view_click)
                || (current_top - tap.top).abs() >= 1.0
            {
                return;
            }
        }
        let _ = runtime::try_invoke("mentionAuthor", &[view_click.clone(), msg_click.clone()]);
    });

    action
}

pub fn install_reply_and_author_listeners() {
    SWIPE_REPLY_REDUCED.with(|cell| {
        *cell.borrow_mut() = match_media("(prefers-reduced-motion: reduce)");
    });

    let document = doc();
    let win = window();
    let feed = runtime::find("feed");

    // --- Author tap listeners ---
    listen_opts(document.as_ref(), "pointerdown", true, None, |ev: Event| {
        cancel_author_tap();
        let Ok(e) = ev.dyn_into::<PointerEvent>() else {
            return;
        };
        let Some(target) = target_element(e.as_ref()) else {
            return;
        };
        let Some(action) = closest(&target, "#feed .author-mention") else {
            return;
        };
        let last_scroll = FEED_SCROLL_AT.with(|c| *c.borrow());
        if !e.is_primary()
            || e.button() != 0
            || !over_author(&e, &action)
            || (e.pointer_type() != "mouse"
                && performance_now() - last_scroll < MENTION_SCROLL_QUIET)
            || viewport_scale() > 1.0
            || !selection_is_collapsed()
        {
            return;
        }
        let top = runtime::find("feed")
            .map(|f| feed_scroll_top(&f))
            .unwrap_or(0.0);
        let active = runtime::read("active");
        AUTHOR_TAP.with(|c| {
            *c.borrow_mut() = Some(AuthorTap {
                action,
                view: active,
                id: e.pointer_id(),
                x: e.client_x() as f64,
                y: e.client_y() as f64,
                top,
                ready: false,
            });
        });
    });

    listen_opts(document.as_ref(), "pointermove", true, None, |ev: Event| {
        let Ok(e) = ev.dyn_into::<PointerEvent>() else {
            return;
        };
        let cancel = AUTHOR_TAP.with(|c| {
            let guard = c.borrow();
            matches!(guard.as_ref(), Some(tap) if tap.id == e.pointer_id() && moved_off_tap(&e, tap))
        });
        if cancel {
            cancel_author_tap();
        }
    });

    listen_opts(document.as_ref(), "pointerup", true, None, |ev: Event| {
        let Ok(e) = ev.dyn_into::<PointerEvent>() else {
            return;
        };
        AUTHOR_TAP.with(|c| {
            let mut guard = c.borrow_mut();
            let Some(tap) = guard.as_mut() else {
                return;
            };
            if tap.id != e.pointer_id() {
                return;
            }
            let current_top = runtime::find("feed")
                .map(|f| feed_scroll_top(&f))
                .unwrap_or(0.0);
            if moved_off_tap(&e, tap)
                || !over_author(&e, &tap.action)
                || (current_top - tap.top).abs() >= 1.0
            {
                *guard = None;
            } else {
                tap.ready = true;
            }
        });
    });

    listen_opts(document.as_ref(), "pointercancel", true, None, |_| {
        cancel_author_tap();
    });

    listen_opts(
        document.as_ref(),
        "lostpointercapture",
        true,
        None,
        |ev: Event| {
            let Ok(e) = ev.dyn_into::<PointerEvent>() else {
                return;
            };
            let should_cancel = AUTHOR_TAP.with(|c| {
                c.borrow()
                    .as_ref()
                    .map(|tap| tap.id == e.pointer_id() && !tap.ready)
                    .unwrap_or(false)
            });
            if should_cancel {
                cancel_author_tap();
            }
        },
    );

    listen_opts(document.as_ref(), "visibilitychange", false, None, |_| {
        cancel_author_tap();
    });
    listen_opts(win.as_ref(), "blur", false, None, |_| {
        cancel_author_tap();
    });

    if let Some(ref f) = feed {
        let f_scroll = f.clone();
        listen_opts(f.as_ref(), "scroll", false, Some(true), move |_| {
            let top = feed_scroll_top(&f_scroll);
            let changed = FEED_SCROLL_TOP.with(|cell| {
                let mut prev = cell.borrow_mut();
                if top != *prev {
                    *prev = top;
                    true
                } else {
                    false
                }
            });
            if changed {
                FEED_SCROLL_AT.with(|at| {
                    *at.borrow_mut() = performance_now();
                });
                cancel_author_tap();
            }
        });
    }

    // --- Reply gesture listeners ---
    listen_opts(document.as_ref(), "pointerdown", true, None, |ev: Event| {
        stop_reply_gesture(false);
        BUBBLE_TOUCH.with(|c| {
            *c.borrow_mut() = None;
        });
        let Ok(e) = ev.dyn_into::<PointerEvent>() else {
            return;
        };
        if !e.is_primary()
            || e.pointer_type() != "touch"
            || !can_swipe_reply()
            || !swipe::in_app_swipe_area(e.client_x() as f64, 28.0)
        {
            return;
        }
        let Some(point) = element_from_point(e.client_x() as f64, e.client_y() as f64) else {
            return;
        };
        let Some(bubble) = reply_bubble(&point) else {
            return;
        };
        let Some(row) = closest(&bubble, "article") else {
            return;
        };
        if closest(&point, SWIPE_REPLY_CONTROL).is_some() {
            return;
        }
        let active = runtime::read("active");
        let seq = JsValue::from_f64(parse_seq_from_id(&row.id()));
        let entries = dom::get(&active, "entries");
        let msg = map_get(&entries, &seq);
        if !msg.is_truthy() || dom::get(&msg, "kind").as_string().as_deref() == Some("deleted") {
            return;
        }
        BUBBLE_TOUCH.with(|c| {
            *c.borrow_mut() = Some(BubbleTouch {
                row: row.clone(),
                x: e.client_x() as f64,
                y: e.client_y() as f64,
                axis: None,
            });
        });
        let distance =
            SWIPE_REPLY_DISTANCE.min((inner_width() - e.client_x() as f64 - 4.0).max(30.0));
        REPLY_GESTURE.with(|c| {
            *c.borrow_mut() = Some(ReplyGesture {
                view: active,
                msg,
                row,
                bubble,
                distance,
                id: e.pointer_id(),
                x: e.client_x() as f64,
                y: e.client_y() as f64,
                time: e.time_stamp(),
                cue: None,
                shift: 0.0,
            });
        });
    });

    listen_opts(
        document.as_ref(),
        "pointermove",
        false,
        None,
        |ev: Event| {
            let Ok(e) = ev.dyn_into::<PointerEvent>() else {
                return;
            };
            enum Action {
                None,
                Stop,
            }
            let action = REPLY_GESTURE.with(|c| {
                let mut guard = c.borrow_mut();
                let Some(g) = guard.as_mut() else {
                    return Action::None;
                };
                if e.pointer_id() != g.id {
                    return Action::None;
                }
                let active = runtime::read("active");
                if !can_swipe_reply()
                    || !js_strict_eq(&active, &g.view)
                    || !is_connected(g.row.as_ref())
                {
                    return Action::Stop;
                }
                let dx = e.client_x() as f64 - g.x;
                let dy = (e.client_y() as f64 - g.y).abs();
                if g.cue.is_none() {
                    if dx.abs().max(dy) < 9.0 {
                        return Action::None;
                    }
                    if dx < 1.8 * dy || dx < 0.0 || e.time_stamp() - g.time > 420.0 {
                        return Action::Stop;
                    }
                    let _ = runtime::try_invoke("clearReplyAlignment", &[]);
                    let row_rect = element_rect(&g.row);
                    let bubble_rect = element_rect(&g.bubble);
                    let cue = make_el("span", "reply-gesture-cue", None);
                    let _ = cue.set_attribute("aria-hidden", "true");
                    if let Some(style) = el_style(&cue) {
                        let left = (bubble_rect.left() - row_rect.left() + 4.0).max(0.0);
                        let top = (g.y - row_rect.top() - 15.0)
                            .min(row_rect.height() - 30.0)
                            .max(0.0);
                        let _ = style.set_property("left", &format!("{left}px"));
                        let _ = style.set_property("top", &format!("{top}px"));
                    }
                    let ic = make_icon("reply-icon");
                    let _ = cue.append_child(ic.as_ref());
                    let _ = g.row.append_child(cue.as_ref());
                    let _ = g.bubble.set_attribute("data-swipe-reply", "");
                    g.cue = Some(cue);
                }
                g.shift = if reduced_matches() {
                    0.0
                } else {
                    dx.clamp(0.0, 64.0)
                };
                if let Some(style) = el_style(&g.bubble) {
                    let _ = style.set_property("--reply-shift", &format!("{}px", g.shift));
                }
                if let Some(ref cue) = g.cue {
                    let opacity = ((dx - 9.0) / 34.0).clamp(0.0, 1.0);
                    if let Some(style) = el_style(cue) {
                        let _ = style.set_property("opacity", &opacity.to_string());
                    }
                    let ready = dx >= g.distance && dx > 1.6 * dy;
                    let _ = cue.toggle_attribute_with_force("data-ready", ready);
                }
                Action::None
            });
            if matches!(action, Action::Stop) {
                stop_reply_gesture(false);
            }
        },
    );

    listen_opts(document.as_ref(), "pointerup", false, None, |ev: Event| {
        let Ok(e) = ev.dyn_into::<PointerEvent>() else {
            return;
        };
        let commit_target = REPLY_GESTURE.with(|c| {
            let guard = c.borrow();
            let g = guard.as_ref()?;
            if e.pointer_id() != g.id {
                return None;
            }
            let dx = e.client_x() as f64 - g.x;
            let dy = (e.client_y() as f64 - g.y).abs();
            let active = runtime::read("active");
            let commits = g.cue.is_some()
                && can_swipe_reply()
                && js_strict_eq(&active, &g.view)
                && is_connected(g.row.as_ref())
                && dx >= g.distance
                && dx > 1.6 * dy;
            Some(if commits {
                Some((g.view.clone(), g.msg.clone()))
            } else {
                None
            })
        });
        let Some(commit_opt) = commit_target else {
            return;
        };
        stop_reply_gesture(true);
        // Keep focus in the trusted release event: iOS only opens the software
        // keyboard for this focus while handling the touch, not after an animation.
        if let Some((view, msg)) = commit_opt {
            let _ = runtime::try_invoke("startReference", &[view, msg, JsValue::FALSE]);
        }
    });

    listen_opts(document.as_ref(), "pointercancel", false, None, |_| {
        stop_reply_gesture(true);
    });
    listen_opts(
        document.as_ref(),
        "lostpointercapture",
        false,
        None,
        |ev: Event| {
            let Ok(e) = ev.dyn_into::<PointerEvent>() else {
                return;
            };
            let matches = REPLY_GESTURE.with(|c| {
                c.borrow()
                    .as_ref()
                    .map(|g| g.id == e.pointer_id())
                    .unwrap_or(false)
            });
            if matches {
                stop_reply_gesture(true);
            }
        },
    );
    listen_opts(document.as_ref(), "visibilitychange", false, None, |_| {
        stop_reply_gesture(false);
    });
    listen_opts(win.as_ref(), "blur", false, None, |_| {
        stop_reply_gesture(false);
    });
    let phone = runtime::read("phone");
    if let Some(mql) = phone.dyn_ref::<MediaQueryList>() {
        listen_media_change(mql, |_| {
            stop_reply_gesture(false);
        });
    } else if phone.is_object() {
        let _ = dom::call(
            &phone,
            "addEventListener",
            &[
                JsValue::from_str("change"),
                wasm_bindgen::closure::Closure::wrap(Box::new(|_: Event| {
                    stop_reply_gesture(false);
                }) as Box<dyn FnMut(Event)>)
                .into_js_value(),
            ],
        );
    }

    if let Some(ref f) = feed {
        listen_opts(f.as_ref(), "touchmove", false, Some(false), |ev: Event| {
            let Ok(e) = ev.dyn_into::<TouchEvent>() else {
                return;
            };
            let touches = e.touches();
            if touches.length() != 1 {
                BUBBLE_TOUCH.with(|c| {
                    *c.borrow_mut() = None;
                });
                stop_reply_gesture(false);
                return;
            }
            let Some(point) = touches.item(0) else {
                return;
            };
            let (has_touch, connected, axis) = BUBBLE_TOUCH.with(|c| {
                let mut guard = c.borrow_mut();
                let Some(touch) = guard.as_mut() else {
                    return (false, false, None);
                };
                let conn = is_connected(touch.row.as_ref());
                if conn && touch.axis.is_none() {
                    let dx = (point.client_x() as f64 - touch.x).abs();
                    let dy = (point.client_y() as f64 - touch.y).abs();
                    if dx.max(dy) >= 9.0 {
                        touch.axis = Some(if dx >= 1.8 * dy { 'x' } else { 'y' });
                    }
                }
                (true, conn, touch.axis)
            });
            let has_cue = REPLY_GESTURE.with(|c| {
                c.borrow()
                    .as_ref()
                    .map(|g| g.cue.is_some())
                    .unwrap_or(false)
            });
            if has_cue || (connected && axis == Some('x')) {
                if e.cancelable() {
                    e.prevent_default();
                }
            } else if !has_touch || axis == Some('y') {
                let _ = runtime::try_invoke("clearReplyAlignment", &[]);
            }
        });

        for event_name in ["touchend", "touchcancel"] {
            listen_opts(f.as_ref(), event_name, false, None, |_| {
                BUBBLE_TOUCH.with(|c| {
                    *c.borrow_mut() = None;
                });
            });
        }

        listen_opts(f.as_ref(), "wheel", false, Some(true), |_| {
            let _ = runtime::try_invoke("clearReplyAlignment", &[]);
        });

        listen_opts(f.as_ref(), "keydown", false, None, |ev: Event| {
            let Ok(e) = ev.dyn_into::<KeyboardEvent>() else {
                return;
            };
            if matches!(
                e.key().as_str(),
                "ArrowUp" | "ArrowDown" | "PageUp" | "PageDown" | "Home" | "End" | " "
            ) {
                let _ = runtime::try_invoke("clearReplyAlignment", &[]);
            }
        });
    }
}
