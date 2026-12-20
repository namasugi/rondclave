use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{
    Event, EventInit, HtmlElement, HtmlOptionElement, HtmlSelectElement, KeyboardEvent,
    MutationObserver, MutationObserverInit,
};

use super::dom::{
    define_value_property, document, eligible, focus_el, focus_prevent_scroll, fold, icon,
    is_field_disabled, is_option_disabled, listen_with_options, now_ms, same_node, select_options,
    ElRef,
};
use super::{view, with_state, Record};

const CHEVRON_ICON: &str = "M3.4 7.1l6.5 6.4 6.7-6.7";
const FIELD_ATTR_FILTER: &[&str] = &[
    "label",
    "value",
    "selected",
    "disabled",
    "hidden",
    "required",
    "aria-label",
    "aria-labelledby",
    "aria-describedby",
];

pub(crate) fn choose(option: Option<HtmlOptionElement>) {
    let Some(field) = with_state(|state| {
        let current = state.current.as_ref()?;
        state.records.get(&current.record_id)?.field.deref()
    })
    .flatten() else {
        return;
    };

    view::close();

    let Some(option) = option else {
        return;
    };
    let owner = option.closest("select").ok().flatten();
    if !same_node(owner.as_deref(), Some(field.as_ref()))
        || !eligible(&option)
        || is_option_disabled(&option)
        || is_field_disabled(&field)
        || option.selected()
    {
        return;
    }

    let options = select_options(&field);
    let mut index: i32 = -1;
    for (i, candidate) in options.iter().enumerate() {
        if same_node(Some(candidate.as_ref()), Some(option.as_ref())) {
            index = i as i32;
            break;
        }
    }
    field.set_selected_index(index);

    let init = EventInit::new();
    init.set_bubbles(true);
    if let Ok(input_ev) = Event::new_with_event_init_dict("input", &init) {
        let _ = field.dispatch_event(&input_ev);
    }
    if let Ok(change_ev) = Event::new_with_event_init_dict("change", &init) {
        let _ = field.dispatch_event(&change_ev);
    }
}

pub(crate) fn navigate(key: &str) {
    let target = with_state(|state| {
        let current = state.current.as_ref()?;
        let enabled: Vec<usize> = current
            .entries
            .iter()
            .enumerate()
            .filter_map(|(i, entry)| {
                if is_option_disabled(&entry.option) {
                    None
                } else {
                    Some(i)
                }
            })
            .collect();
        if enabled.is_empty() {
            return None;
        }
        let pos: isize = if current.active >= 0 {
            enabled
                .iter()
                .position(|&idx| idx == current.active as usize)
                .map(|p| p as isize)
                .unwrap_or(-1)
        } else {
            -1
        };
        let last = enabled.len() as isize - 1;
        let next = match key {
            "Home" => 0,
            "End" => last,
            "PageUp" => pos - 5,
            "PageDown" => pos + 5,
            "ArrowUp" => {
                if pos < 0 {
                    last
                } else {
                    pos - 1
                }
            }
            _ => pos + 1,
        };
        let clamped = next.clamp(0, last) as usize;
        Some(enabled[clamped] as isize)
    })
    .flatten();

    if let Some(index) = target {
        view::highlight(index, true);
    }
}

pub(crate) fn type_ahead(key: &str) {
    let letter = fold(key);
    let now = now_ms();
    let matched = with_state(|state| {
        let current = state.current.as_mut()?;
        let len = current.entries.len();
        let mut query = if now - current.last_type < 700.0 {
            format!("{}{}", current.typed, letter)
        } else {
            letter.clone()
        };
        if query != letter && query == letter.repeat(query.chars().count()) {
            query = letter.clone();
        }
        current.last_type = now;
        current.typed = query.clone();
        if len == 0 {
            return None;
        }
        let offset = if query == letter {
            (current.active + 1).max(0) as usize
        } else {
            current.active.max(0) as usize
        };
        for i in 0..len {
            let at = (i + offset) % len;
            let option = &current.entries[at].option;
            if !is_option_disabled(option) && fold(&option.label()).starts_with(&query) {
                return Some(at as isize);
            }
        }
        None
    })
    .flatten();

    if let Some(index) = matched {
        view::highlight(index, true);
    }
}

pub(crate) fn keys(event: &KeyboardEvent, record_id: u32) {
    let Some(field) = with_state(|state| state.records.get(&record_id)?.field.deref()).flatten()
    else {
        return;
    };
    if is_field_disabled(&field) || event.is_composing() || event.meta_key() || event.ctrl_key() {
        return;
    }

    let key = event.key();
    let shown = with_state(|state| {
        state
            .current
            .as_ref()
            .map(|c| c.record_id == record_id)
            .unwrap_or(false)
    })
    .unwrap_or(false);

    if shown && key == "Tab" {
        view::close();
        return;
    }
    if shown && (key == "Escape" || (event.alt_key() && key == "ArrowUp")) {
        event.prevent_default();
        event.stop_propagation();
        view::close();
        return;
    }
    if event.alt_key() && key != "ArrowDown" {
        return;
    }

    let enter = key == "Enter" || key == " ";
    let movement = matches!(
        key.as_str(),
        "ArrowDown" | "ArrowUp" | "Home" | "End" | "PageUp" | "PageDown"
    );
    let letter = !enter && key.chars().count() == 1;
    if !enter && !movement && !letter {
        return;
    }

    event.prevent_default();
    if !shown {
        view::open(record_id);
        let is_open = with_state(|state| state.current.is_some()).unwrap_or(false);
        if !is_open {
            return;
        }
        if letter {
            type_ahead(&key);
        } else if key == "Home" || key == "End" {
            navigate(&key);
        }
    } else if enter {
        let active_opt = with_state(|state| {
            let current = state.current.as_ref()?;
            if current.active >= 0 {
                current
                    .entries
                    .get(current.active as usize)
                    .map(|e| e.option.clone())
            } else {
                None
            }
        })
        .flatten();
        choose(active_opt);
    } else if letter {
        type_ahead(&key);
    } else if !event.alt_key() {
        navigate(&key);
    }
}

pub(crate) fn install(field: &HtmlSelectElement) {
    let should_skip = with_state(|state| state.enhanced.has(field.as_ref())).unwrap_or(true);
    if should_skip || field.multiple() || field.size() > 1 {
        return;
    }

    let doc = document();
    let Some(trigger) = doc
        .create_element("div")
        .ok()
        .and_then(|el| el.dyn_into::<HtmlElement>().ok())
    else {
        return;
    };
    let Some(value) = doc
        .create_element("span")
        .ok()
        .and_then(|el| el.dyn_into::<HtmlElement>().ok())
    else {
        return;
    };
    let Some(error) = doc
        .create_element("span")
        .ok()
        .and_then(|el| el.dyn_into::<HtmlElement>().ok())
    else {
        return;
    };

    let Some((record_id, list_id)) = with_state(|state| {
        state.serial += 1;
        let id = state.serial;
        (id, format!("rclv-select-{id}"))
    }) else {
        return;
    };

    trigger.set_class_name("rclv-select-trigger");
    let _ = trigger.set_attribute("data-rclv-select", "");
    let _ = trigger.set_attribute("role", "combobox");
    let _ = trigger.set_attribute("aria-expanded", "false");
    let _ = trigger.set_attribute("aria-haspopup", "listbox");

    value.set_class_name("rclv-select-value");
    let _ = trigger.append_child(&value);
    let _ = trigger.append_child(&icon(CHEVRON_ICON));

    error.set_class_name("rclv-select-error");
    error.set_id(&format!("{list_id}-error"));
    let _ = error.set_attribute("role", "alert");
    error.set_hidden(true);

    let observer_cb = Closure::wrap(Box::new(move |_records: js_sys::Array| {
        view::refresh(record_id);
        let prev: Option<Option<HtmlOptionElement>> = with_state(|state| {
            let current = state.current.as_ref()?;
            if current.record_id != record_id {
                return None;
            }
            let opt = if current.active >= 0 {
                current
                    .entries
                    .get(current.active as usize)
                    .map(|e| e.option.clone())
            } else {
                None
            };
            Some(opt)
        })
        .flatten();
        if let Some(previous) = prev {
            view::draw(previous.as_ref());
        }
    }) as Box<dyn FnMut(js_sys::Array)>);

    let Ok(observer) = MutationObserver::new(observer_cb.as_ref().unchecked_ref()) else {
        return;
    };
    let _ = observer_cb.into_js_value();

    let props_snapshot: Vec<(&'static str, JsValue, js_sys::Function)> = with_state(|state| {
        state
            .enhanced
            .set(field.as_ref(), &JsValue::from_f64(record_id as f64));
        state.records.insert(
            record_id,
            Record {
                field: ElRef::new(field),
                trigger: ElRef::new(&trigger),
                value: ElRef::new(&value),
                error: ElRef::new(&error),
                list_id,
                observer: observer.clone(),
            },
        );
        state
            .value_props
            .iter()
            .map(|p| (p.key, p.get.clone(), p.set.clone()))
            .collect()
    })
    .unwrap_or_default();

    let _ = field.after_with_node_2(trigger.as_ref(), error.as_ref());
    let _ = field.class_list().add_1("rclv-select-native");
    field.set_tab_index(-1);
    let _ = field.set_attribute("aria-hidden", "true");
    view::refresh(record_id);

    // Override instance value and selectedIndex so programmatic writes update the combobox UI.
    for (key, getter, orig_setter) in props_snapshot {
        let setter_cb = Closure::wrap(Box::new(move |val: JsValue| {
            let target_field =
                with_state(|state| state.records.get(&record_id)?.field.deref()).flatten();
            if let Some(target_field) = target_field {
                let _ = orig_setter.call1(target_field.as_ref(), &val);
            }
            view::refresh(record_id);
            let is_current = with_state(|state| {
                state
                    .current
                    .as_ref()
                    .map(|c| c.record_id == record_id)
                    .unwrap_or(false)
            })
            .unwrap_or(false);
            if is_current {
                view::draw(None);
            }
        }) as Box<dyn FnMut(JsValue)>);
        let setter_js = setter_cb.into_js_value();
        define_value_property(field, key, &getter, &setter_js);
    }

    let field_target: &web_sys::EventTarget = field.as_ref();
    listen_with_options(field_target, "change", false, false, move |_event| {
        view::refresh(record_id);
    });
    listen_with_options(field_target, "input", false, false, move |_event| {
        view::refresh(record_id);
    });
    listen_with_options(field_target, "click", false, false, |event| {
        event.prevent_default();
    });
    listen_with_options(field_target, "invalid", false, false, move |event| {
        event.prevent_default();
        let refs = with_state(|state| {
            let rec = state.records.get(&record_id)?;
            Some((rec.field.deref()?, rec.trigger.deref()?, rec.error.deref()?))
        })
        .flatten();
        let Some((field, trigger, error)) = refs else {
            return;
        };
        let msg = field.validation_message().unwrap_or_default();
        error.set_text_content(Some(&msg));
        error.set_hidden(false);
        let _ = trigger.set_attribute("aria-invalid", "true");
        view::refresh(record_id);
        let should_focus = match field.form() {
            Some(form) => {
                let first_invalid = form
                    .query_selector(":invalid:not(form):not(fieldset)")
                    .ok()
                    .flatten();
                same_node(first_invalid.as_deref(), Some(field.as_ref()))
            }
            None => true,
        };
        if should_focus {
            focus_el(&trigger);
        }
    });

    let trigger_target: &web_sys::EventTarget = trigger.as_ref();
    listen_with_options(trigger_target, "click", false, false, move |event| {
        event.prevent_default();
        let refs = with_state(|state| {
            let rec = state.records.get(&record_id)?;
            let is_open = state
                .current
                .as_ref()
                .map(|c| c.record_id == record_id)
                .unwrap_or(false);
            Some((rec.field.deref()?, rec.trigger.deref()?, is_open))
        })
        .flatten();
        let Some((field, trigger, is_open)) = refs else {
            return;
        };
        if is_field_disabled(&field) {
            return;
        }
        focus_prevent_scroll(&trigger);
        if is_open {
            view::close();
        } else {
            view::open(record_id);
        }
    });
    listen_with_options(trigger_target, "keydown", false, false, move |event| {
        if let Ok(key_ev) = event.dyn_into::<KeyboardEvent>() {
            keys(&key_ev, record_id);
        }
    });
    listen_with_options(trigger_target, "touchstart", false, true, |event| {
        event.stop_propagation();
    });

    let init = MutationObserverInit::new();
    init.set_subtree(true);
    init.set_child_list(true);
    init.set_character_data(true);
    init.set_attributes(true);
    let filter = js_sys::Array::new();
    for attr in FIELD_ATTR_FILTER {
        filter.push(&JsValue::from_str(attr));
    }
    init.set_attribute_filter(&filter.into());
    let _ = observer.observe_with_options(field, &init);
}
