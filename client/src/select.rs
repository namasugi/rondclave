mod control;
mod dom;
mod view;

use std::cell::RefCell;
use std::collections::HashMap;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{
    Element, HtmlElement, HtmlFieldSetElement, HtmlFormElement, HtmlLabelElement,
    HtmlOptionElement, HtmlSelectElement, MutationObserver, MutationObserverInit, MutationRecord,
    Node, ResizeObserver,
};

use dom::{
    document, is_function, listen_with_options, queue_microtask, same_node, window, ElRef,
    ValueProp,
};

const SELECT_READY_PROP: &str = "--rclv-select-ready";
const MESSAGES_ID: &str = "messages";

pub(crate) struct Record {
    pub(crate) field: ElRef<HtmlSelectElement>,
    pub(crate) trigger: ElRef<HtmlElement>,
    pub(crate) value: ElRef<HtmlElement>,
    pub(crate) error: ElRef<HtmlElement>,
    pub(crate) list_id: String,
    pub(crate) observer: MutationObserver,
}

pub(crate) struct OptionEntry {
    pub(crate) row: HtmlElement,
    pub(crate) option: HtmlOptionElement,
}

pub(crate) struct OpenMenu {
    pub(crate) record_id: u32,
    pub(crate) popup: HtmlElement,
    pub(crate) entries: Vec<OptionEntry>,
    pub(crate) active: isize,
    pub(crate) typed: String,
    pub(crate) last_type: f64,
    pub(crate) observer: Option<ResizeObserver>,
    pub(crate) _observer_cb: Option<Closure<dyn FnMut()>>,
    pub(crate) mousedown_cb: Closure<dyn Fn(web_sys::Event)>,
    pub(crate) click_cb: Closure<dyn Fn(web_sys::Event)>,
}

pub(crate) struct State {
    pub(crate) enhanced: js_sys::WeakMap,
    pub(crate) records: HashMap<u32, Record>,
    pub(crate) value_props: Vec<ValueProp>,
    pub(crate) serial: u32,
    pub(crate) current: Option<OpenMenu>,
    pub(crate) frame: i32,
    pub(crate) raf_cb: Closure<dyn FnMut()>,
    pub(crate) messages_host: Option<ElRef<Element>>,
    pub(crate) _lang_observer: Option<MutationObserver>,
    pub(crate) _body_observer: Option<MutationObserver>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    static LOAD_LISTENER: RefCell<Option<Closure<dyn FnMut()>>> = const { RefCell::new(None) };
}

pub(crate) fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|cell| {
        let mut guard = cell.try_borrow_mut().ok()?;
        guard.as_mut().map(f)
    })
}

pub(crate) fn is_initialized() -> bool {
    STATE.with(|cell| cell.borrow().is_some())
}

pub(crate) fn lookup_record_id(state: &State, field: &HtmlSelectElement) -> Option<u32> {
    let val = state.enhanced.get(field.as_ref());
    val.as_f64().map(|n| n as u32)
}

pub(crate) fn prune_dead_records() {
    let dead: Vec<MutationObserver> = with_state(|state| {
        let mut observers = Vec::new();
        state.records.retain(|_, record| {
            if record.field.deref().is_some() {
                true
            } else {
                observers.push(record.observer.clone());
                false
            }
        });
        observers
    })
    .unwrap_or_default();

    for observer in dead {
        observer.disconnect();
    }
}

fn css_ready() -> bool {
    let Some(win) = window() else {
        return false;
    };
    let Some(root) = document().document_element() else {
        return false;
    };
    let Ok(Some(style)) = win.get_computed_style(&root) else {
        return false;
    };
    style
        .get_property_value(SELECT_READY_PROP)
        .ok()
        .map(|val| val.trim() == "1")
        .unwrap_or(false)
}

fn schedule_retry_on_load() {
    let already_listening = LOAD_LISTENER.with(|cell| cell.borrow().is_some());
    if already_listening {
        return;
    }
    let Some(win) = window() else {
        return;
    };
    let cb = Closure::wrap(Box::new(move || {
        LOAD_LISTENER.with(|cell| {
            cell.borrow_mut().take();
        });
        enhance_selects();
    }) as Box<dyn FnMut()>);
    let opts = web_sys::AddEventListenerOptions::new();
    opts.set_once(true);
    let _ = win.add_event_listener_with_callback_and_add_event_listener_options(
        "load",
        cb.as_ref().unchecked_ref(),
        &opts,
    );
    LOAD_LISTENER.with(|cell| {
        *cell.borrow_mut() = Some(cb);
    });
}

fn sync_popup_label_from_trigger(popup: &HtmlElement, trigger: &HtmlElement) {
    if trigger.has_attribute("aria-labelledby") {
        let labelled_by = trigger.get_attribute("aria-labelledby").unwrap_or_default();
        let _ = popup.set_attribute("aria-labelledby", &labelled_by);
        let _ = popup.remove_attribute("aria-label");
    } else {
        let _ = popup.remove_attribute("aria-labelledby");
        let label = trigger.get_attribute("aria-label").unwrap_or_default();
        let _ = popup.set_attribute("aria-label", &label);
    }
}

fn handle_lang_mutation() {
    let doc = document();
    let ids: Vec<u32> = with_state(|state| {
        let Ok(list) = doc.query_selector_all("select") else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for i in 0..list.length() {
            if let Some(el) = list
                .get(i)
                .and_then(|n| n.dyn_into::<HtmlSelectElement>().ok())
            {
                if let Some(id) = lookup_record_id(state, &el) {
                    out.push(id);
                }
            }
        }
        out
    })
    .unwrap_or_default();

    for id in ids {
        view::refresh(id);
    }

    let prev: Option<Option<HtmlOptionElement>> = with_state(|state| {
        let current = state.current.as_ref()?;
        let trigger = state.records.get(&current.record_id)?.trigger.deref()?;
        sync_popup_label_from_trigger(&current.popup, &trigger);
        let active_opt = if current.active >= 0 {
            current
                .entries
                .get(current.active as usize)
                .map(|e| e.option.clone())
        } else {
            None
        };
        Some(active_opt)
    })
    .flatten();

    if let Some(previous) = prev {
        view::draw(previous.as_ref());
    }
}

fn handle_body_mutations(records: js_sys::Array) {
    let doc = document();
    let mut refresh_ids: Vec<u32> = Vec::new();
    let mut install_fields: Vec<HtmlSelectElement> = Vec::new();
    let mut had_removed = false;

    let messages_host = with_state(|state| {
        let cached = state.messages_host.as_ref().and_then(|r| r.deref());
        if let Some(el) = cached {
            if el.is_connected() {
                return Some(el);
            }
        }
        let fresh = doc.get_element_by_id(MESSAGES_ID);
        state.messages_host = fresh.as_ref().map(ElRef::new);
        fresh
    })
    .flatten();

    for i in 0..records.length() {
        let Ok(change) = records.get(i).dyn_into::<MutationRecord>() else {
            continue;
        };
        let kind = change.type_();
        if kind == "attributes" {
            if let Some(fieldset) = change
                .target()
                .and_then(|t| t.dyn_into::<HtmlFieldSetElement>().ok())
            {
                if let Ok(list) = fieldset.query_selector_all("select") {
                    with_state(|state| {
                        for j in 0..list.length() {
                            if let Some(field) = list
                                .get(j)
                                .and_then(|n| n.dyn_into::<HtmlSelectElement>().ok())
                            {
                                if let Some(id) = lookup_record_id(state, &field) {
                                    refresh_ids.push(id);
                                }
                            }
                        }
                    });
                }
            }
            continue;
        }

        let target = change.target();
        if let Some(host) = messages_host.as_ref() {
            if same_node(Some(host.as_ref()), target.as_ref()) || host.contains(target.as_ref()) {
                continue;
            }
        }

        if change.removed_nodes().length() > 0 {
            had_removed = true;
        }

        let added = change.added_nodes();
        for j in 0..added.length() {
            let Some(node) = added.get(j) else {
                continue;
            };
            let Ok(el) = node.dyn_into::<Element>() else {
                continue;
            };
            if let Ok(field) = el.clone().dyn_into::<HtmlSelectElement>() {
                install_fields.push(field);
            } else if el.child_element_count() > 0 {
                if let Ok(list) = el.query_selector_all("select") {
                    for k in 0..list.length() {
                        if let Some(field) = list
                            .get(k)
                            .and_then(|n| n.dyn_into::<HtmlSelectElement>().ok())
                        {
                            install_fields.push(field);
                        }
                    }
                }
            }
        }
    }

    for id in refresh_ids {
        view::refresh(id);
    }
    for field in install_fields {
        control::install(&field);
    }

    let should_close = with_state(|state| {
        let current = state.current.as_ref()?;
        let trigger = state
            .records
            .get(&current.record_id)
            .and_then(|r| r.trigger.deref());
        Some(!trigger.map(|el| el.is_connected()).unwrap_or(false))
    })
    .flatten()
    .unwrap_or(false);

    if should_close {
        view::close();
    }
    if had_removed {
        prune_dead_records();
    }
}

fn install_global_observers() {
    let doc = document();

    if let Ok(list) = doc.query_selector_all("select") {
        for i in 0..list.length() {
            if let Some(field) = list
                .get(i)
                .and_then(|n| n.dyn_into::<HtmlSelectElement>().ok())
            {
                control::install(&field);
            }
        }
    }

    if let Some(root) = doc.document_element() {
        let lang_cb = Closure::wrap(Box::new(move |_records: js_sys::Array| {
            handle_lang_mutation();
        }) as Box<dyn FnMut(js_sys::Array)>);
        if let Ok(observer) = MutationObserver::new(lang_cb.as_ref().unchecked_ref()) {
            let init = MutationObserverInit::new();
            init.set_attributes(true);
            let filter = js_sys::Array::of1(&JsValue::from_str("lang"));
            init.set_attribute_filter(&filter.into());
            let _ = observer.observe_with_options(&root, &init);
            let _ = lang_cb.into_js_value();
            with_state(|state| {
                state._lang_observer = Some(observer);
            });
        }
    }

    if let Some(body) = doc.body() {
        let body_cb = Closure::wrap(Box::new(move |records: js_sys::Array| {
            handle_body_mutations(records);
        }) as Box<dyn FnMut(js_sys::Array)>);
        if let Ok(observer) = MutationObserver::new(body_cb.as_ref().unchecked_ref()) {
            let init = MutationObserverInit::new();
            init.set_child_list(true);
            init.set_subtree(true);
            init.set_attributes(true);
            let filter = js_sys::Array::of1(&JsValue::from_str("disabled"));
            init.set_attribute_filter(&filter.into());
            let _ = observer.observe_with_options(&body, &init);
            let _ = body_cb.into_js_value();
            with_state(|state| {
                state._body_observer = Some(observer);
            });
        }
    }
}

fn install_global_listeners() {
    let doc = document();
    let doc_target: &web_sys::EventTarget = doc.as_ref();

    // Form reset refreshes all descendant selects and closes any open menu in that form.
    listen_with_options(doc_target, "reset", true, false, |event| {
        let Some(form) = event
            .target()
            .and_then(|t| t.dyn_into::<HtmlFormElement>().ok())
        else {
            return;
        };
        queue_microtask(move || {
            let mut ids = Vec::new();
            if let Ok(list) = form.query_selector_all("select") {
                with_state(|state| {
                    for i in 0..list.length() {
                        if let Some(field) = list
                            .get(i)
                            .and_then(|n| n.dyn_into::<HtmlSelectElement>().ok())
                        {
                            if let Some(id) = lookup_record_id(state, &field) {
                                ids.push(id);
                            }
                        }
                    }
                });
            }
            for id in ids {
                view::refresh(id);
            }
            let should_close = with_state(|state| {
                let current = state.current.as_ref()?;
                let field = state.records.get(&current.record_id)?.field.deref()?;
                let field_form = field.form()?;
                Some(same_node(Some(field_form.as_ref()), Some(form.as_ref())))
            })
            .flatten()
            .unwrap_or(false);
            if should_close {
                view::close();
            }
        });
    });

    // Pointer down outside trigger/popup closes the active menu.
    listen_with_options(doc_target, "pointerdown", true, false, |event| {
        let should_close = with_state(|state| {
            let current = state.current.as_ref()?;
            let trigger = state
                .records
                .get(&current.record_id)
                .and_then(|r| r.trigger.deref());
            let target_node = event.target().and_then(|t| t.dyn_into::<Node>().ok());
            let in_trigger = trigger
                .as_ref()
                .map(|t| t.contains(target_node.as_ref()))
                .unwrap_or(false);
            let in_popup = current.popup.contains(target_node.as_ref());
            Some(!in_trigger && !in_popup)
        })
        .flatten()
        .unwrap_or(false);
        if should_close {
            view::close();
        }
    });

    // Label clicks activate the custom trigger instead of the hidden native select.
    listen_with_options(doc_target, "click", false, false, |event| {
        let Some(el) = event.target().and_then(|t| t.dyn_into::<Element>().ok()) else {
            return;
        };
        if el
            .closest("input,button,select,a,[data-rclv-select]")
            .ok()
            .flatten()
            .is_some()
        {
            return;
        }
        let Some(label) = el
            .closest("label")
            .ok()
            .flatten()
            .and_then(|n| n.dyn_into::<HtmlLabelElement>().ok())
        else {
            return;
        };
        let Some(field) = label
            .control()
            .and_then(|c| c.dyn_into::<HtmlSelectElement>().ok())
        else {
            return;
        };
        let trigger = with_state(|state| {
            let id = lookup_record_id(state, &field)?;
            state.records.get(&id)?.trigger.deref()
        })
        .flatten();
        if let Some(trigger) = trigger {
            event.prevent_default();
            trigger.click();
        }
    });

    // Focus moving outside trigger, body, and popup closes the active menu.
    listen_with_options(doc_target, "focusin", false, false, |event| {
        let should_close = with_state(|state| {
            let current = state.current.as_ref()?;
            let trigger = state
                .records
                .get(&current.record_id)
                .and_then(|r| r.trigger.deref());
            let target = event.target();
            let target_node = target.as_ref().and_then(|t| t.dyn_ref::<Node>());
            let is_trigger = same_node(trigger.as_deref().map(|el| el.as_ref()), target_node);
            let body = document().body();
            let is_body = same_node(body.as_deref().map(|el| el.as_ref()), target_node);
            let in_popup = current.popup.contains(target_node);
            Some(!is_trigger && !is_body && !in_popup)
        })
        .flatten()
        .unwrap_or(false);
        if should_close {
            view::close();
        }
    });

    // Closing the enclosing dialog closes the active menu.
    listen_with_options(doc_target, "close", true, false, |event| {
        let should_close = with_state(|state| {
            let current = state.current.as_ref()?;
            let trigger = state.records.get(&current.record_id)?.trigger.deref()?;
            let dialog = trigger.closest("dialog").ok().flatten()?;
            let target_node = event.target().and_then(|t| t.dyn_into::<Node>().ok())?;
            Some(same_node(Some(dialog.as_ref()), Some(&target_node)))
        })
        .flatten()
        .unwrap_or(false);
        if should_close {
            view::close();
        }
    });

    listen_with_options(doc_target, "visibilitychange", false, false, |_event| {
        if document().hidden() {
            view::close();
        }
    });

    listen_with_options(doc_target, "scroll", true, true, |event| {
        let is_popup = with_state(|state| {
            let current = state.current.as_ref()?;
            let target_node = event.target().and_then(|t| t.dyn_into::<Node>().ok());
            Some(same_node(
                Some(current.popup.as_ref()),
                target_node.as_ref(),
            ))
        })
        .flatten()
        .unwrap_or(false);
        if !is_popup {
            view::schedule();
        }
    });

    if let Some(win) = window() {
        let win_target: &web_sys::EventTarget = win.as_ref();
        listen_with_options(win_target, "pagehide", false, false, |_event| {
            view::close();
        });
        listen_with_options(win_target, "resize", false, true, |_event| {
            view::schedule();
        });
        if let Some(vp) = win.visual_viewport() {
            let vp_target: &web_sys::EventTarget = vp.as_ref();
            listen_with_options(vp_target, "resize", false, true, |_event| {
                view::schedule();
            });
            listen_with_options(vp_target, "scroll", false, true, |_event| {
                view::schedule();
            });
        }
    }
}

#[wasm_bindgen(js_name = enhanceSelects)]
pub fn enhance_selects() {
    if is_initialized() {
        return;
    }
    if !css_ready() {
        if document().ready_state() != "complete" {
            schedule_retry_on_load();
        }
        return;
    }
    let Some(geometry) = dom::geometry() else {
        return;
    };
    if !is_function(&dom::get(&geometry, "bounds")) {
        return;
    }

    let raf_cb = Closure::wrap(Box::new(|| {
        view::position();
    }) as Box<dyn FnMut()>);

    let value_props = dom::value_properties();
    STATE.with(|cell| {
        *cell.borrow_mut() = Some(State {
            enhanced: js_sys::WeakMap::new(),
            records: HashMap::new(),
            value_props,
            serial: 0,
            current: None,
            frame: 0,
            raf_cb,
            messages_host: None,
            _lang_observer: None,
            _body_observer: None,
        });
    });

    install_global_observers();
    install_global_listeners();
}
