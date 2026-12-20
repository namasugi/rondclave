use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use js_sys::{Array, Function, Object};
use serde_json::{Map, Value};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Element, Event, EventTarget, HtmlElement, KeyboardEvent, PointerEvent, TouchEvent};

use crate::dom::{call, document, get, set, tr, ui};
use crate::order::{
    call_method, call_opt_method, draw_rooms, el_with, is_hidden, is_truthy, js_to_vec, listen_opts,
};
use crate::runtime::{id, invoke, read};

const HOLD_TO_DRAG_MS: f64 = 230.0;
const ROOM_ORDER_KEY_PREFIX: &str = "rondclave.room-order.v1.";

struct Gesture {
    link: Element,
    tile: Element,
    id: String,
    name: &'static str,
    pointer: i32,
    touch: bool,
    start: f64,
    start_x: f64,
    start_y: f64,
    x: f64,
    y: f64,
    dragging: bool,
    left: f64,
    offset_y: f64,
    tiles: Vec<Element>,
    siblings: Vec<Element>,
    preview: Option<Element>,
    mark: Option<Element>,
    index: Option<isize>,
}

struct RoomOrderInner {
    list: Element,
    panel: Element,
    body: Element,
    announcement: Element,
    drawer: Element,
    key: Option<String>,
    saved: Value,
    gesture: Option<Gesture>,
    frame: Option<i32>,
    pending_draw: bool,
    suppress_click: bool,
    raf_cb: Option<Closure<dyn FnMut()>>,
}

type SharedOrder = Rc<RefCell<RoomOrderInner>>;

thread_local! {
    static ROOM_ORDER: RefCell<Option<SharedOrder>> = const { RefCell::new(None) };
}

fn room_group(room: &JsValue) -> &'static str {
    if get(room, "pinned").as_bool() == Some(true) {
        "pinned"
    } else {
        "regular"
    }
}

fn tile_group(tile: &Element) -> &'static str {
    if tile
        .query_selector(".room-link")
        .ok()
        .flatten()
        .is_some_and(|link| link.has_attribute("data-pinned"))
    {
        "pinned"
    } else {
        "regular"
    }
}

fn query_tiles(list: &Element) -> Vec<Element> {
    let mut out = Vec::new();
    if let Ok(nodes) = list.query_selector_all(".room-tile") {
        for i in 0..nodes.length() {
            if let Some(el) = nodes.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                out.push(el);
            }
        }
    }
    out
}

fn preferences(state: &mut RoomOrderInner) -> &Value {
    let me = read("me");
    let next = if is_truthy(&me) {
        let me_id = crate::order::js_value_to_string(&get(&me, "id"));
        Some(format!("{ROOM_ORDER_KEY_PREFIX}{me_id}"))
    } else {
        None
    };

    if next != state.key {
        state.key = next;
        state.saved = Value::Object(Map::new());
        if let Some(ref key) = state.key {
            if let Some(win) = web_sys::window() {
                if let Ok(Some(storage)) = win.local_storage() {
                    if let Ok(Some(raw)) = storage.get_item(key) {
                        if let Ok(parsed) = serde_json::from_str::<Value>(&raw) {
                            if parsed.is_object() {
                                state.saved = parsed;
                            }
                        }
                    }
                }
            }
        }
    }
    &state.saved
}

fn remember(state: &mut RoomOrderInner, next: Value) {
    state.saved = next;
    if let Some(ref key) = state.key {
        if let Ok(json) = serde_json::to_string(&state.saved) {
            if let Some(win) = web_sys::window() {
                if let Ok(Some(storage)) = win.local_storage() {
                    let _ = storage.set_item(key, &json);
                }
            }
        }
    }
}

fn ordered_group(state: &mut RoomOrderInner, source: &JsValue, name: &str) -> Vec<JsValue> {
    let mut entries: Vec<Option<JsValue>> = Vec::new();
    let mut index_by_id: HashMap<String, usize> = HashMap::new();

    for room in js_to_vec(source) {
        if room_group(&room) != name {
            continue;
        }
        let room_id = crate::order::js_value_to_string(&get(&room, "id"));
        if let Some(&slot) = index_by_id.get(&room_id) {
            entries[slot] = Some(room);
        } else {
            let slot = entries.len();
            entries.push(Some(room));
            index_by_id.insert(room_id, slot);
        }
    }

    let mut ordered = Vec::new();
    let custom = preferences(state)
        .as_object()
        .and_then(|obj| obj.get(name))
        .and_then(|val| val.as_array())
        .cloned();

    if let Some(list) = custom {
        for item in list {
            if let Some(room_id) = item.as_str() {
                if let Some(slot) = index_by_id.remove(room_id) {
                    if let Some(room) = entries[slot].take() {
                        ordered.push(room);
                    }
                }
            }
        }
    }

    for entry in entries.into_iter().flatten() {
        ordered.push(entry);
    }
    ordered
}

fn display_vec_with(state: &SharedOrder, source: &JsValue) -> Vec<JsValue> {
    let mut guard = state.borrow_mut();
    let mut result = ordered_group(&mut guard, source, "pinned");
    result.extend(ordered_group(&mut guard, source, "regular"));
    result
}

pub(crate) fn display_vec(source: &JsValue) -> Vec<JsValue> {
    let shared = ROOM_ORDER.with(|cell| cell.borrow().clone());
    if let Some(state) = shared {
        display_vec_with(&state, source)
    } else {
        call_method(&read("roomOrder"), "display", std::slice::from_ref(source)).pipe_to_vec()
    }
}

trait PipeToVec {
    fn pipe_to_vec(self) -> Vec<JsValue>;
}

impl PipeToVec for JsValue {
    fn pipe_to_vec(self) -> Vec<JsValue> {
        js_to_vec(&self)
    }
}

fn display_js(state: &SharedOrder, source: &JsValue) -> JsValue {
    let ordered = display_vec_with(state, source);
    let arr = Array::new_with_length(ordered.len() as u32);
    for (idx, item) in ordered.into_iter().enumerate() {
        arr.set(idx as u32, item);
    }
    arr.into()
}

fn prune(state: &SharedOrder, source: &JsValue) {
    let source_vec = js_to_vec(source);
    let mut guard = state.borrow_mut();
    let old = preferences(&mut guard).clone();
    let mut next_map = Map::new();

    if let Some(old_obj) = old.as_object() {
        for name in ["pinned", "regular"] {
            let Some(Value::Array(items)) = old_obj.get(name) else {
                continue;
            };
            let mut ids: HashSet<String> = source_vec
                .iter()
                .filter(|room| room_group(room) == name)
                .map(|room| crate::order::js_value_to_string(&get(room, "id")))
                .collect();
            let kept: Vec<Value> = items
                .iter()
                .filter(|item| item.as_str().is_some_and(|id_str| ids.remove(id_str)))
                .cloned()
                .collect();
            if !kept.is_empty() {
                next_map.insert(name.to_string(), Value::Array(kept));
            }
        }
    }

    let next = Value::Object(next_map);
    if old != next {
        remember(&mut guard, next);
    }
}

fn move_room(state: &SharedOrder, room_id: &str, name: &str, index: isize) -> bool {
    let rooms = read("rooms");
    let (moved_room, announcement_el) = {
        let mut guard = state.borrow_mut();
        let mut order = ordered_group(&mut guard, &rooms, name);
        let Some(from) = order
            .iter()
            .position(|room| crate::order::js_value_to_string(&get(room, "id")) == room_id)
        else {
            return false;
        };
        if index < 0 || index >= order.len() as isize || from as isize == index {
            return false;
        }
        let room = order.remove(from);
        order.insert(index as usize, room.clone());

        let mut updated = preferences(&mut guard)
            .as_object()
            .cloned()
            .unwrap_or_default();
        let id_values: Vec<Value> = order
            .iter()
            .map(|r| Value::String(crate::order::js_value_to_string(&get(r, "id"))))
            .collect();
        updated.insert(name.to_string(), Value::Array(id_values));
        remember(&mut guard, Value::Object(updated));
        (room, guard.announcement.clone())
    };

    draw_rooms();
    let position = call(&ui(), "number", &[JsValue::from_f64((index + 1) as f64)]);
    let text = tr(
        "sidebar.moved",
        &[("name", get(&moved_room, "name")), ("position", position)],
    );
    announcement_el.set_text_content(Some(&text));
    true
}

fn cancel_frame(frame_id: i32) {
    if let Some(win) = web_sys::window() {
        let _ = win.cancel_animation_frame(frame_id);
    }
}

fn schedule_target(state: &SharedOrder) {
    let mut guard = state.borrow_mut();
    if guard.raf_cb.is_none() {
        let weak_state = Rc::downgrade(state);
        let cb = Closure::wrap(Box::new(move || {
            if let Some(shared) = weak_state.upgrade() {
                target(&shared, true);
            }
        }) as Box<dyn FnMut()>);
        guard.raf_cb = Some(cb);
    }
    let Some(win) = web_sys::window() else {
        return;
    };
    if let Some(cb) = guard.raf_cb.as_ref() {
        let func: &Function = cb.as_ref().unchecked_ref();
        if let Ok(frame_id) = win.request_animation_frame(func) {
            guard.frame = Some(frame_id);
        }
    }
}

fn end_drag(state: &SharedOrder, commit: bool) {
    let (g, frame, flush, panel) = {
        let mut guard = state.borrow_mut();
        let Some(g) = guard.gesture.take() else {
            return;
        };
        let frame = guard.frame.take();
        if g.dragging {
            guard.suppress_click = true;
        }
        let flush = guard.pending_draw;
        guard.pending_draw = false;
        (g, frame, flush, guard.panel.clone())
    };

    if let Some(frame_id) = frame {
        cancel_frame(frame_id);
    }
    if let Some(mark) = g.mark {
        let _ = mark.remove_attribute("data-room-drop");
    }
    let _ = g.tile.remove_attribute("data-room-dragging");
    let _ = panel.remove_attribute("data-room-reordering");
    if let Some(preview) = g.preview {
        preview.remove();
    }

    if commit {
        if let Some(index) = g.index {
            if move_room(state, &g.id, g.name, index) {
                return;
            }
        }
    }
    if flush {
        draw_rooms();
    }
}

fn target(state: &SharedOrder, scroll: bool) {
    let (
        list,
        panel,
        body,
        tile,
        g_x,
        g_y,
        start_x,
        left,
        offset_y,
        tiles,
        siblings,
        preview,
        prev_mark,
    ) = {
        let guard = state.borrow();
        let Some(g) = guard.gesture.as_ref() else {
            return;
        };
        if !g.dragging {
            return;
        }
        let Some(preview) = g.preview.clone() else {
            return;
        };
        (
            guard.list.clone(),
            guard.panel.clone(),
            guard.body.clone(),
            g.tile.clone(),
            g.x,
            g.y,
            g.start_x,
            g.left,
            g.offset_y,
            g.tiles.clone(),
            g.siblings.clone(),
            preview,
            g.mark.clone(),
        )
    };

    if is_hidden(&list) || !tile.is_connected() || panel.get_client_rects().length() == 0 {
        end_drag(state, false);
        return;
    }

    let win = web_sys::window().expect("window should exist");
    let scroller = if win
        .get_computed_style(&body)
        .ok()
        .flatten()
        .and_then(|s| s.get_property_value("overflow-y").ok())
        .as_deref()
        == Some("visible")
    {
        panel
    } else {
        body
    };
    let box_rect = scroller.get_bounding_client_rect();
    if scroll && g_x >= box_rect.left() && g_x <= box_rect.right() && !tiles.is_empty() {
        let top = tiles[0].get_bounding_client_rect().top();
        let bottom = tiles[tiles.len() - 1].get_bounding_client_rect().bottom();
        let raw = if g_y < box_rect.top() + 36.0 && top < box_rect.top() {
            (g_y - box_rect.top() - 36.0) / 36.0
        } else if g_y > box_rect.bottom() - 36.0 && bottom > box_rect.bottom() {
            (g_y - box_rect.bottom() + 36.0) / 36.0
        } else {
            0.0
        };
        let factor = raw.clamp(-1.0, 1.0);
        if factor != 0.0 {
            let current = get(scroller.as_ref(), "scrollTop").as_f64().unwrap_or(0.0);
            set(
                scroller.as_ref(),
                "scrollTop",
                &JsValue::from_f64(current + factor * 16.0),
            );
        }
    }

    let mut left_idx = 0usize;
    let mut right_idx = siblings.len();
    while left_idx < right_idx {
        let mid = (left_idx + right_idx) / 2;
        let b = siblings[mid].get_bounding_client_rect();
        if g_y < b.top() + b.height() / 2.0 {
            right_idx = mid;
        } else {
            left_idx = mid + 1;
        }
    }

    let after = left_idx == siblings.len();
    let mark = if after {
        siblings[siblings.len() - 1].clone()
    } else {
        siblings[left_idx].clone()
    };
    let side = if after { "after" } else { "before" };

    let same_mark = prev_mark
        .as_ref()
        .is_some_and(|prev| prev.is_same_node(Some(mark.as_ref())));
    if !same_mark || mark.get_attribute("data-room-drop").as_deref() != Some(side) {
        if let Some(prev) = prev_mark {
            let _ = prev.remove_attribute("data-room-drop");
        }
        let _ = mark.set_attribute("data-room-drop", side);
    }

    let nudge = (g_x - start_x).clamp(-15.0, 15.0);
    if let Some(html) = preview.dyn_ref::<HtmlElement>() {
        let _ = html.style().set_property(
            "translate",
            &format!("{}px {}px", left + nudge, g_y - offset_y),
        );
    }

    {
        let mut guard = state.borrow_mut();
        if let Some(g) = guard.gesture.as_mut() {
            if g.dragging {
                g.index = Some(left_idx as isize);
                g.mark = Some(mark);
            }
        }
    }

    if scroll {
        schedule_target(state);
    }
}

fn lift(state: &SharedOrder) {
    let (room_id, pointer, tile, link, name, start_y, list, drawer, panel) = {
        let guard = state.borrow();
        let Some(g) = guard.gesture.as_ref() else {
            return;
        };
        (
            g.id.clone(),
            g.pointer,
            g.tile.clone(),
            g.link.clone(),
            g.name,
            g.start_y,
            guard.list.clone(),
            guard.drawer.clone(),
            guard.panel.clone(),
        )
    };

    if !is_truthy(&call_method(
        &read("roomManagement"),
        "takePressForReorder",
        &[JsValue::from_str(&room_id)],
    )) {
        end_drag(state, false);
        return;
    }

    let r = tile.get_bounding_client_rect();
    let tiles: Vec<Element> = query_tiles(&list)
        .into_iter()
        .filter(|t| tile_group(t) == name)
        .collect();
    let siblings: Vec<Element> = tiles
        .iter()
        .filter(|t| !t.is_same_node(Some(tile.as_ref())))
        .cloned()
        .collect();
    if siblings.is_empty() || r.width() == 0.0 {
        end_drag(state, false);
        return;
    }

    let preview = el_with("div", "room-drag-preview", None);
    set(preview.as_ref(), "inert", &JsValue::TRUE);
    let _ = preview.set_attribute("aria-hidden", "true");
    if let Some(preview_html) = preview.dyn_ref::<HtmlElement>() {
        let _ = preview_html
            .style()
            .set_property("width", &format!("{}px", r.width()));
    }
    if let Ok(face_node) = link.clone_node_with_deep(true) {
        if let Some(face_html) = face_node.dyn_ref::<HtmlElement>() {
            if let Some(win) = web_sys::window() {
                if let Ok(Some(computed)) = win.get_computed_style(&link) {
                    if let Ok(pad) = computed.get_property_value("padding-inline-start") {
                        let _ = face_html.style().set_property("padding-inline-start", &pad);
                    }
                }
            }
        }
        let _ = preview.append_child(&face_node);
    }

    let host = if is_truthy(&get(drawer.as_ref(), "open")) {
        drawer
    } else {
        id("app")
    };
    let _ = host.append_child(&preview);

    let _ = tile.set_attribute("data-room-dragging", "");
    let _ = panel.set_attribute("data-room-reordering", "");

    let still_active = {
        let mut guard = state.borrow_mut();
        if let Some(g) = guard.gesture.as_mut() {
            if g.pointer == pointer && g.tile.is_same_node(Some(tile.as_ref())) {
                g.dragging = true;
                g.left = r.left();
                g.offset_y = start_y - r.top();
                g.tiles = tiles;
                g.siblings = siblings;
                g.preview = Some(preview.clone());
                true
            } else {
                false
            }
        } else {
            false
        }
    };

    if !still_active {
        let _ = tile.remove_attribute("data-room-dragging");
        let _ = panel.remove_attribute("data-room-reordering");
        preview.remove();
        return;
    }

    let _ = link.set_pointer_capture(pointer);
    target(state, true);
}

fn position(state: &SharedOrder, x: f64, y: f64, clock: f64) {
    enum Action {
        None,
        Cancel,
        Lift,
    }
    let action = {
        let mut guard = state.borrow_mut();
        let Some(g) = guard.gesture.as_mut() else {
            return;
        };
        g.x = x;
        g.y = y;
        if g.dragging {
            Action::None
        } else {
            let dx = (x - g.start_x).abs();
            let dy = (y - g.start_y).abs();
            if dx.hypot(dy) < 7.0 {
                Action::None
            } else if (g.touch && clock - g.start < HOLD_TO_DRAG_MS) || dx > dy * 1.35 {
                Action::Cancel
            } else if dy >= 7.0 && dy >= dx * 1.2 {
                Action::Lift
            } else {
                Action::None
            }
        }
    };

    match action {
        Action::None => {}
        Action::Cancel => end_drag(state, false),
        Action::Lift => lift(state),
    }
}

fn release(state: &SharedOrder, x: f64, y: f64) {
    let (panel, dragging) = {
        let mut guard = state.borrow_mut();
        let dragging = {
            let Some(g) = guard.gesture.as_mut() else {
                return;
            };
            if g.dragging {
                g.x = x;
                g.y = y;
            }
            g.dragging
        };
        (guard.panel.clone(), dragging)
    };

    let limit = panel.get_bounding_client_rect();
    if dragging {
        target(state, false);
    }
    let commit = {
        let guard = state.borrow();
        guard.gesture.as_ref().is_some_and(|g| {
            g.dragging
                && g.index.is_some()
                && x >= limit.left()
                && x <= limit.right()
                && y >= limit.top()
                && y <= limit.bottom()
        })
    };
    end_drag(state, commit);
}

fn defer_draw_with(state: &SharedOrder, source: &JsValue) -> bool {
    let list = {
        let guard = state.borrow();
        if guard.gesture.is_none() {
            return false;
        }
        guard.list.clone()
    };

    let mut next: HashMap<String, &'static str> = HashMap::new();
    for room in js_to_vec(source) {
        next.insert(
            crate::order::js_value_to_string(&get(&room, "id")),
            room_group(&room),
        );
    }
    let tiles = query_tiles(&list);
    let same_rooms = is_truthy(&read("me"))
        && !is_hidden(&list)
        && tiles.len() == next.len()
        && tiles.iter().all(|tile| {
            tile.get_attribute("data-room-id")
                .and_then(|room_id| next.get(&room_id).copied())
                == Some(tile_group(tile))
        });

    if same_rooms {
        state.borrow_mut().pending_draw = true;
        return true;
    }

    state.borrow_mut().pending_draw = false;
    end_drag(state, false);
    false
}

pub(crate) fn defer_draw(source: &JsValue) -> bool {
    let shared = ROOM_ORDER.with(|cell| cell.borrow().clone());
    if let Some(state) = shared {
        defer_draw_with(&state, source)
    } else {
        is_truthy(&call_method(
            &read("roomOrder"),
            "deferDraw",
            std::slice::from_ref(source),
        ))
    }
}

fn closest_from_event(event: &Event, selector: &str) -> Option<Element> {
    let target = event.target()?;
    let el = target.dyn_into::<Element>().ok()?;
    el.closest(selector).ok().flatten()
}

#[wasm_bindgen(js_name = "installRoomOrder")]
pub fn install_room_order() -> JsValue {
    let doc = document();
    let win = web_sys::window().expect("window should exist");
    let list = id("rooms");
    let panel = id("sidebar");
    let body = list
        .closest(".sidebar-body")
        .ok()
        .flatten()
        .expect("sidebar-body should exist");
    let announcement = el_with("p", "sr-only", None);
    let _ = announcement.set_attribute("role", "status");
    let _ = list.after_with_node_1(&announcement);
    let drawer = id("room-drawer");

    let state: SharedOrder = Rc::new(RefCell::new(RoomOrderInner {
        list: list.clone(),
        panel,
        body,
        announcement,
        drawer,
        key: None,
        saved: Value::Object(Map::new()),
        gesture: None,
        frame: None,
        pending_draw: false,
        suppress_click: false,
        raf_cb: None,
    }));

    ROOM_ORDER.with(|cell| {
        *cell.borrow_mut() = Some(Rc::clone(&state));
    });

    if let Some(doc_target) = doc.dyn_ref::<EventTarget>() {
        // 1. pointerdown (capture)
        let st = Rc::clone(&state);
        listen_opts(doc_target, "pointerdown", true, None, move |event| {
            let Ok(pe) = event.dyn_into::<PointerEvent>() else {
                return;
            };
            let has_gesture = st.borrow().gesture.is_some();
            if has_gesture {
                end_drag(&st, false);
            }
            if pe.is_primary() {
                st.borrow_mut().suppress_click = false;
            }
            let Some(link) =
                closest_from_event(pe.as_ref(), "#rooms .room-link[aria-keyshortcuts]")
            else {
                return;
            };
            let doc = document();
            let zoomed = doc
                .document_element()
                .is_some_and(|el| el.has_attribute("data-zoomed"));
            let other_dialog_open = doc
                .query_selector("dialog[open]:not(#room-drawer)")
                .ok()
                .flatten()
                .is_some();
            let is_touch = pe.pointer_type() == "touch";
            if !pe.is_primary() || pe.button() != 0 || zoomed || other_dialog_open {
                return;
            }
            if is_touch {
                let inset = invoke("drawerEdgeInset", &[]);
                if !is_truthy(&invoke(
                    "inAppSwipeArea",
                    &[JsValue::from_f64(pe.client_x() as f64), inset],
                )) {
                    return;
                }
            }

            let Some(tile) = link.closest(".room-tile").ok().flatten() else {
                return;
            };
            let Some(room_id) = tile.get_attribute("data-room-id") else {
                return;
            };
            let name = tile_group(&tile);
            let x = pe.client_x() as f64;
            let y = pe.client_y() as f64;
            st.borrow_mut().gesture = Some(Gesture {
                link,
                tile,
                id: room_id,
                name,
                pointer: pe.pointer_id(),
                touch: is_touch,
                start: pe.time_stamp(),
                start_x: x,
                start_y: y,
                x,
                y,
                dragging: false,
                left: 0.0,
                offset_y: 0.0,
                tiles: Vec::new(),
                siblings: Vec::new(),
                preview: None,
                mark: None,
                index: None,
            });
        });

        // 2. pointermove (passive)
        let st = Rc::clone(&state);
        listen_opts(doc_target, "pointermove", false, Some(true), move |event| {
            let Ok(pe) = event.dyn_into::<PointerEvent>() else {
                return;
            };
            let matches = st
                .borrow()
                .gesture
                .as_ref()
                .is_some_and(|g| g.pointer == pe.pointer_id());
            if matches {
                position(
                    &st,
                    pe.client_x() as f64,
                    pe.client_y() as f64,
                    pe.time_stamp(),
                );
            }
        });

        // 4. pointerup
        let st = Rc::clone(&state);
        listen_opts(doc_target, "pointerup", false, None, move |event| {
            let Ok(pe) = event.dyn_into::<PointerEvent>() else {
                return;
            };
            let matches = st
                .borrow()
                .gesture
                .as_ref()
                .is_some_and(|g| g.pointer == pe.pointer_id());
            if matches {
                release(&st, pe.client_x() as f64, pe.client_y() as f64);
            }
        });

        // 5. pointercancel
        let st = Rc::clone(&state);
        listen_opts(doc_target, "pointercancel", false, None, move |event| {
            let Ok(pe) = event.dyn_into::<PointerEvent>() else {
                return;
            };
            let matches = st
                .borrow()
                .gesture
                .as_ref()
                .is_some_and(|g| g.pointer == pe.pointer_id());
            if matches {
                end_drag(&st, false);
            }
        });

        // 6. lostpointercapture
        let st = Rc::clone(&state);
        listen_opts(
            doc_target,
            "lostpointercapture",
            false,
            None,
            move |event| {
                let Ok(pe) = event.dyn_into::<PointerEvent>() else {
                    return;
                };
                let target_node = pe.target();
                let matches = st.borrow().gesture.as_ref().is_some_and(|g| {
                    g.dragging
                        && g.pointer == pe.pointer_id()
                        && target_node
                            .as_ref()
                            .and_then(|t| t.dyn_ref::<web_sys::Node>())
                            .is_some_and(|n| g.link.is_same_node(Some(n)))
                });
                if matches {
                    end_drag(&st, false);
                }
            },
        );

        // 9. keydown Escape (capture)
        let st = Rc::clone(&state);
        listen_opts(doc_target, "keydown", true, None, move |event| {
            let Ok(ke) = event.dyn_into::<KeyboardEvent>() else {
                return;
            };
            if ke.key() != "Escape" {
                return;
            }
            let dragging = st.borrow().gesture.as_ref().is_some_and(|g| g.dragging);
            if !dragging {
                return;
            }
            ke.prevent_default();
            ke.stop_immediate_propagation();
            end_drag(&st, false);
        });

        // 11. visibilitychange
        let st = Rc::clone(&state);
        listen_opts(doc_target, "visibilitychange", false, None, move |_| {
            end_drag(&st, false);
        });
    }

    if let Some(list_target) = list.dyn_ref::<EventTarget>() {
        // 3. touchmove (passive: false)
        let st = Rc::clone(&state);
        listen_opts(list_target, "touchmove", false, Some(false), move |event| {
            let Ok(te) = event.dyn_into::<TouchEvent>() else {
                return;
            };
            let is_touch = st.borrow().gesture.as_ref().is_some_and(|g| g.touch);
            if !is_touch || te.touches().length() != 1 {
                return;
            }
            let Some(point) = te.touches().item(0) else {
                return;
            };
            position(
                &st,
                point.client_x() as f64,
                point.client_y() as f64,
                te.time_stamp(),
            );
            let dragging = st.borrow().gesture.as_ref().is_some_and(|g| g.dragging);
            if dragging && te.cancelable() {
                te.prevent_default();
            }
        });

        // 7. click (capture)
        let st = Rc::clone(&state);
        listen_opts(list_target, "click", true, None, move |event| {
            let suppress = st.borrow().suppress_click;
            if !suppress {
                return;
            }
            let detail = get(event.as_ref(), "detail").as_f64().unwrap_or(0.0);
            let is_touch =
                get(event.as_ref(), "pointerType").as_string().as_deref() == Some("touch");
            if detail == 0.0 && !is_touch {
                return;
            }
            event.prevent_default();
            event.stop_immediate_propagation();
            st.borrow_mut().suppress_click = false;
        });

        // 8. keydown Alt+ArrowUp/Down
        let st = Rc::clone(&state);
        listen_opts(list_target, "keydown", false, None, move |event| {
            let Ok(ke) = event.dyn_into::<KeyboardEvent>() else {
                return;
            };
            let Some(link) = closest_from_event(ke.as_ref(), ".room-link[aria-keyshortcuts]")
            else {
                return;
            };
            let key = ke.key();
            if ke.is_composing()
                || !ke.alt_key()
                || ke.ctrl_key()
                || ke.meta_key()
                || ke.shift_key()
                || (key != "ArrowUp" && key != "ArrowDown")
            {
                return;
            }
            ke.prevent_default();
            let Some(tile) = link.closest(".room-tile").ok().flatten() else {
                return;
            };
            let Some(room_id) = tile.get_attribute("data-room-id") else {
                return;
            };
            let name = tile_group(&tile);
            let rooms = read("rooms");
            let at = {
                let mut guard = st.borrow_mut();
                ordered_group(&mut guard, &rooms, name)
                    .iter()
                    .position(|room| crate::order::js_value_to_string(&get(room, "id")) == room_id)
            };
            let Some(at) = at else {
                return;
            };
            let delta: isize = if key == "ArrowUp" { -1 } else { 1 };
            if move_room(&st, &room_id, name, at as isize + delta) {
                if let Some(active) = document().active_element() {
                    let opts = Object::new();
                    set(&opts, "block", &JsValue::from_str("nearest"));
                    call_opt_method(active.as_ref(), "scrollIntoView", &[opts.into()]);
                }
            }
        });
    }

    // 10. window blur
    if let Some(win_target) = win.dyn_ref::<EventTarget>() {
        let st = Rc::clone(&state);
        listen_opts(win_target, "blur", false, None, move |_| {
            end_drag(&st, false);
        });
    }

    // 12. phone media query change
    let phone = read("phone");
    if let Some(phone_target) = phone.dyn_ref::<EventTarget>() {
        let st = Rc::clone(&state);
        listen_opts(phone_target, "change", false, None, move |_| {
            end_drag(&st, false);
        });
    }

    let handle = Object::new();

    let st = Rc::clone(&state);
    let defer_fn = Closure::wrap(
        Box::new(move |source: JsValue| defer_draw_with(&st, &source))
            as Box<dyn FnMut(JsValue) -> bool>,
    );
    set(&handle, "deferDraw", &defer_fn.into_js_value());

    let st = Rc::clone(&state);
    let display_fn = Closure::wrap(Box::new(move |source: JsValue| display_js(&st, &source))
        as Box<dyn FnMut(JsValue) -> JsValue>);
    set(&handle, "display", &display_fn.into_js_value());

    let st = Rc::clone(&state);
    let prune_fn = Closure::wrap(
        Box::new(move |source: JsValue| prune(&st, &source)) as Box<dyn FnMut(JsValue)>
    );
    set(&handle, "prune", &prune_fn.into_js_value());

    let st = Rc::clone(&state);
    let reset_fn = Closure::wrap(Box::new(move || end_drag(&st, false)) as Box<dyn FnMut()>);
    set(&handle, "reset", &reset_fn.into_js_value());

    handle.into()
}
