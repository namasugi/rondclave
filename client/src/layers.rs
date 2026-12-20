use crate::dom::{call, document, get, on_locale, t, tr};
use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Element, Node, Text};

mod avatar_menu;
mod create_room;
mod notices;
mod quick_switcher;

use avatar_menu::AvatarMenuView;
use create_room::CreateRoomView;
use notices::NoticesView;
use quick_switcher::QuickSwitcherView;

const SVG_NS: &str = "http://www.w3.org/2000/svg";

pub(crate) struct LayersState {
    pub(crate) disposed: bool,
    hosts: Vec<Element>,
    create_room: Option<CreateRoomView>,
    avatar_menu: Option<AvatarMenuView>,
    notices: Option<NoticesView>,
    quick_switcher: Option<QuickSwitcherView>,
}

#[wasm_bindgen]
pub struct LayersHandle {
    state: Rc<RefCell<LayersState>>,
}

#[wasm_bindgen(js_name = mountLayers)]
pub fn mount_layers(hosts: JsValue, actions: JsValue) -> LayersHandle {
    let create_host = host_element(&hosts, "create");
    let avatar_host = host_element(&hosts, "avatar");
    let notices_host = host_element(&hosts, "notifications");
    let quick_host = host_element(&hosts, "quickSwitcher");

    let create_room = create_host.as_ref().map(CreateRoomView::mount);
    let avatar_menu = avatar_host.as_ref().map(AvatarMenuView::mount);
    let decide_cb = get(&actions, "decide").dyn_into::<js_sys::Function>().ok();
    let notices = notices_host
        .as_ref()
        .map(|host| NoticesView::mount(host, decide_cb));

    let state = Rc::new(RefCell::new(LayersState {
        disposed: false,
        hosts: [
            create_host.clone(),
            avatar_host.clone(),
            notices_host.clone(),
            quick_host.clone(),
        ]
        .into_iter()
        .flatten()
        .collect(),
        create_room,
        avatar_menu,
        notices,
        quick_switcher: None,
    }));

    if let Some(host) = quick_host.as_ref() {
        let select_cb = get(&actions, "selectQuickItem")
            .dyn_into::<js_sys::Function>()
            .ok();
        let close_cb = get(&actions, "closeQuickSwitcher")
            .dyn_into::<js_sys::Function>()
            .ok();
        let view = QuickSwitcherView::mount(host, select_cb, close_cb, Rc::downgrade(&state));
        state.borrow_mut().quick_switcher = Some(view);
    }

    if let Some(host) = create_host.as_ref() {
        let weak = Rc::downgrade(&state);
        on_locale(host, move || {
            if let Some(state) = weak.upgrade() {
                let state = state.borrow();
                if !state.disposed {
                    if let Some(view) = state.create_room.as_ref() {
                        view.apply_locale();
                    }
                }
            }
        });
    }

    if let Some(host) = avatar_host.as_ref() {
        let weak = Rc::downgrade(&state);
        on_locale(host, move || {
            if let Some(state) = weak.upgrade() {
                let state = state.borrow();
                if !state.disposed {
                    if let Some(view) = state.avatar_menu.as_ref() {
                        view.apply_locale();
                    }
                }
            }
        });
    }

    if let Some(host) = notices_host.as_ref() {
        let weak = Rc::downgrade(&state);
        on_locale(host, move || {
            if let Some(state) = weak.upgrade() {
                let state = state.borrow();
                if !state.disposed {
                    if let Some(view) = state.notices.as_ref() {
                        view.apply_locale();
                    }
                }
            }
        });
    }

    if let Some(host) = quick_host.as_ref() {
        let weak = Rc::downgrade(&state);
        on_locale(host, move || {
            if let Some(state) = weak.upgrade() {
                let mut state = state.borrow_mut();
                if !state.disposed {
                    if let Some(view) = state.quick_switcher.as_mut() {
                        view.apply_locale();
                    }
                }
            }
        });
    }

    LayersHandle { state }
}

#[wasm_bindgen]
impl LayersHandle {
    #[wasm_bindgen(js_name = "setCreateHint")]
    pub fn set_create_hint(&self, value: String) {
        let mut state = self.state.borrow_mut();
        if state.disposed {
            return;
        }
        if let Some(view) = state.create_room.as_mut() {
            view.set_hint(&value);
        }
    }

    #[wasm_bindgen(js_name = "setCreateSubmit")]
    pub fn set_create_submit(&self, submit_state: String) {
        let mut state = self.state.borrow_mut();
        if state.disposed {
            return;
        }
        if let Some(view) = state.create_room.as_mut() {
            view.set_submit(&submit_state);
        }
    }

    #[wasm_bindgen(js_name = "setAvatarReset")]
    pub fn set_avatar_reset(&self, reset: bool) {
        let mut state = self.state.borrow_mut();
        if state.disposed {
            return;
        }
        if let Some(view) = state.avatar_menu.as_mut() {
            view.set_reset(reset);
        }
    }

    #[wasm_bindgen(js_name = "setRelease")]
    pub fn set_release(&self, version: String, busy: bool) {
        let mut state = self.state.borrow_mut();
        if state.disposed {
            return;
        }
        if let Some(view) = state.notices.as_mut() {
            view.set_release(version, busy);
        }
    }

    #[wasm_bindgen(js_name = "setReleaseStatus")]
    pub fn set_release_status(&self, next: JsValue) {
        let mut state = self.state.borrow_mut();
        if state.disposed {
            return;
        }
        if let Some(view) = state.notices.as_mut() {
            view.set_release_status(&next);
        }
    }

    #[wasm_bindgen(js_name = "setInboxStatus")]
    pub fn set_inbox_status(&self, next: String) {
        let mut state = self.state.borrow_mut();
        if state.disposed {
            return;
        }
        if let Some(view) = state.notices.as_mut() {
            view.set_inbox_status(&next);
        }
    }

    #[wasm_bindgen(js_name = "setPending")]
    pub fn set_pending(&self, requests: JsValue) {
        let mut state = self.state.borrow_mut();
        if state.disposed {
            return;
        }
        if let Some(view) = state.notices.as_mut() {
            view.set_pending(&requests);
        }
    }

    #[wasm_bindgen(js_name = "clearInbox")]
    pub fn clear_inbox(&self) {
        let mut state = self.state.borrow_mut();
        if state.disposed {
            return;
        }
        if let Some(view) = state.notices.as_mut() {
            view.clear_inbox();
        }
    }

    #[wasm_bindgen(js_name = "setQuickSwitcherRooms")]
    pub fn set_quick_switcher_rooms(&self, rooms: JsValue) {
        let mut state = self.state.borrow_mut();
        if state.disposed {
            return;
        }
        if let Some(view) = state.quick_switcher.as_mut() {
            view.set_rooms(&rooms);
        }
    }

    #[wasm_bindgen(js_name = "resetQuickSwitcher")]
    pub fn reset_quick_switcher(&self, rooms: JsValue) {
        let mut state = self.state.borrow_mut();
        if state.disposed {
            return;
        }
        if let Some(view) = state.quick_switcher.as_mut() {
            view.reset(&rooms);
        }
    }

    pub fn dispose(&self) {
        let mut state = self.state.borrow_mut();
        if state.disposed {
            return;
        }
        state.disposed = true;
        if let Some(mut notices) = state.notices.take() {
            notices.dispose();
        }
        state.create_room = None;
        state.avatar_menu = None;
        state.quick_switcher = None;
        for host in state.hosts.drain(..) {
            clear_children(&host);
        }
    }
}

fn host_element(hosts: &JsValue, key: &str) -> Option<Element> {
    get(hosts, key).dyn_into::<Element>().ok()
}

pub(crate) fn elem(tag: &str) -> Element {
    document()
        .create_element(tag)
        .expect("create_element should succeed")
}

pub(crate) fn svg_elem(tag: &str) -> Element {
    document()
        .create_element_ns(Some(SVG_NS), tag)
        .expect("create_element_ns should succeed")
}

pub(crate) fn glyph(name: &str, class: &str) -> Element {
    let svg = svg_elem("svg");
    set_attr(&svg, "class", class);
    set_attr(&svg, "aria-hidden", "true");
    let use_el = svg_elem("use");
    set_attr(&use_el, "href", &format!("#{name}"));
    append(&svg, &use_el);
    svg
}

pub(crate) fn set_glyph_href(svg: &Element, name: &str) {
    if let Some(use_el) = svg.first_element_child() {
        set_attr(&use_el, "href", &format!("#{name}"));
    }
}

pub(crate) fn text_node(value: &str) -> Text {
    document().create_text_node(value)
}

pub(crate) fn set_text(node: &Text, value: &str) {
    node.set_data(value);
}

pub(crate) fn set_attr(el: &Element, name: &str, value: &str) {
    let _ = el.set_attribute(name, value);
}

pub(crate) fn remove_attr(el: &Element, name: &str) {
    let _ = el.remove_attribute(name);
}

pub(crate) fn set_bool_attr(el: &Element, name: &str, present: bool) {
    if present {
        set_attr(el, name, "");
    } else {
        remove_attr(el, name);
    }
}

pub(crate) fn set_hidden(el: &Element, hidden: bool) {
    set_bool_attr(el, "hidden", hidden);
}

pub(crate) fn set_disabled(el: &Element, disabled: bool) {
    set_bool_attr(el, "disabled", disabled);
}

pub(crate) fn append(parent: &Node, child: &Node) {
    let _ = parent.append_child(child);
}

pub(crate) fn clear_children(parent: &Node) {
    while let Some(child) = parent.first_child() {
        let _ = parent.remove_child(&child);
    }
}

pub(crate) fn tr_from_js(key: &str, variables: Option<&JsValue>) -> String {
    let Some(vars) = variables.filter(|v| v.is_object() && !v.is_null()) else {
        return t(key);
    };
    let keys = js_sys::Object::keys(&js_sys::Object::from(vars.clone()));
    let owned: Vec<(String, JsValue)> = keys
        .iter()
        .filter_map(|k| {
            let name = k.as_string()?;
            let val = get(vars, &name);
            if val.is_undefined() || val.is_null() {
                None
            } else {
                Some((name, val))
            }
        })
        .collect();
    let refs: Vec<(&str, JsValue)> = owned
        .iter()
        .map(|(name, val)| (name.as_str(), val.clone()))
        .collect();
    tr(key, &refs)
}

pub(crate) fn str_prop(obj: &JsValue, key: &str) -> Option<String> {
    get(obj, key).as_string()
}

pub(crate) fn bool_prop(obj: &JsValue, key: &str) -> Option<bool> {
    get(obj, key).as_bool()
}

pub(crate) fn num_prop(obj: &JsValue, key: &str) -> Option<f64> {
    get(obj, key).as_f64()
}

pub(crate) fn call_void(func: Option<&js_sys::Function>, args: &[JsValue]) {
    let Some(func) = func else { return };
    let arr = js_sys::Array::new();
    for arg in args {
        arr.push(arg);
    }
    let _ = func.apply(&JsValue::UNDEFINED, &arr);
}

pub(crate) fn scroll_into_view_nearest(el: &Element) {
    let opts = js_sys::Object::new();
    let _ = js_sys::Reflect::set(
        &opts,
        &JsValue::from_str("block"),
        &JsValue::from_str("nearest"),
    );
    let _ = call(el.as_ref(), "scrollIntoView", &[opts.into()]);
}
