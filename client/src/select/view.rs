use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlElement, HtmlOptionElement, ResizeObserver};

use super::control;
use super::dom::{
    call, clamp, document, eligible, focus_prevent_scroll, geometry, get, icon, is_field_disabled,
    is_function, is_option_disabled, same_node, select_option_at, select_options, translate,
    window,
};
use super::{with_state, OpenMenu, OptionEntry};

const CHECK_ICON: &str = "M3.4 9.4l4.3 4.6L17 5.5";
const POPUP_MAX_HEIGHT: f64 = 320.0;
const POPUP_MIN_WIDTH: f64 = 200.0;
const POPUP_MIN_SPACE: f64 = 34.0;
const POPUP_OPEN_MS: f64 = 205.0;

pub(crate) fn refresh(record_id: u32) {
    let Some((field, trigger, value, error)) = with_state(|state| {
        let rec = state.records.get(&record_id)?;
        Some((
            rec.field.deref()?,
            rec.trigger.deref()?,
            rec.value.deref()?,
            rec.error.deref()?,
        ))
    })
    .flatten() else {
        return;
    };

    let selected = select_option_at(&field, field.selected_index());

    let is_disabled = is_field_disabled(&field);
    let label_text = selected
        .as_ref()
        .map(|opt| opt.label())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| translate("common.choose", "選択してください"));
    value.set_text_content(Some(&label_text));

    let is_hidden = field.hidden();
    trigger.set_hidden(is_hidden);
    let is_empty = selected
        .as_ref()
        .map(|opt| opt.value().is_empty())
        .unwrap_or(true);
    let _ = trigger.toggle_attribute_with_force("data-empty", is_empty);
    let _ = trigger.set_attribute("aria-disabled", if is_disabled { "true" } else { "false" });
    let _ = trigger.set_attribute(
        "aria-required",
        if field.required() { "true" } else { "false" },
    );
    trigger.set_tab_index(if is_disabled { -1 } else { 0 });

    let validity = field.validity();
    let mut description = field.get_attribute("aria-describedby").unwrap_or_default();
    if is_hidden || validity.valid() || is_disabled {
        error.set_hidden(true);
        let _ = trigger.remove_attribute("aria-invalid");
    } else if !error.hidden() {
        let err_id = error.id();
        let parts: Vec<&str> = [description.as_str(), err_id.as_str()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect();
        description = parts.join(" ");
    }
    if !description.is_empty() {
        let _ = trigger.set_attribute("aria-describedby", &description);
    } else {
        let _ = trigger.remove_attribute("aria-describedby");
    }

    match field
        .get_attribute("aria-labelledby")
        .filter(|s| !s.is_empty())
    {
        Some(labelled_by) => {
            let _ = trigger.set_attribute("aria-labelledby", &labelled_by);
        }
        None => {
            let _ = trigger.remove_attribute("aria-labelledby");
        }
    }

    let mut names = Vec::new();
    let labels = field.labels();
    for i in 0..labels.length() {
        let Some(node) = labels.get(i) else {
            continue;
        };
        let Ok(cloned) = node.clone_node_with_deep(true) else {
            continue;
        };
        if let Ok(el) = cloned.dyn_into::<Element>() {
            if let Ok(excluded) = el.query_selector_all(
                "select, input, button, [data-rclv-select], .rclv-select-error, svg",
            ) {
                for j in 0..excluded.length() {
                    if let Some(child) = excluded.get(j).and_then(|n| n.dyn_into::<Element>().ok())
                    {
                        child.remove();
                    }
                }
            }
            let text = el.text_content().unwrap_or_default();
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                names.push(trimmed.to_string());
            }
        }
    }

    let aria_label = field
        .get_attribute("aria-label")
        .filter(|s| !s.is_empty())
        .or_else(|| {
            if names.is_empty() {
                None
            } else {
                Some(names.join(" "))
            }
        })
        .unwrap_or_else(|| translate("common.chooseLabel", "選択"));
    let _ = trigger.set_attribute("aria-label", &aria_label);

    if !error.hidden() && validity.value_missing() && !validity.custom_error() {
        let fallback = field.validation_message().unwrap_or_default();
        let msg = translate("common.choose", &fallback);
        error.set_text_content(Some(&msg));
    }

    let should_close = (is_disabled || is_hidden)
        && with_state(|state| {
            state
                .current
                .as_ref()
                .map(|c| c.record_id == record_id)
                .unwrap_or(false)
        })
        .unwrap_or(false);
    if should_close {
        close();
    }
}

pub(crate) fn close() {
    let taken = with_state(|state| {
        let current = state.current.take()?;
        let frame = state.frame;
        state.frame = 0;
        let trigger = state
            .records
            .get(&current.record_id)
            .and_then(|r| r.trigger.deref());
        Some((current, frame, trigger))
    })
    .flatten();

    let Some((current, frame, trigger)) = taken else {
        return;
    };

    if frame != 0 {
        if let Some(win) = window() {
            let _ = win.cancel_animation_frame(frame);
        }
    }
    if let Some(observer) = current.observer.as_ref() {
        observer.disconnect();
    }
    let _ = current.popup.remove_event_listener_with_callback(
        "mousedown",
        current.mousedown_cb.as_ref().unchecked_ref(),
    );
    let _ = current
        .popup
        .remove_event_listener_with_callback("click", current.click_cb.as_ref().unchecked_ref());
    if current.popup.has_attribute("popover") {
        call(current.popup.as_ref(), "hidePopover", &[]);
    }
    current.popup.remove();
    if let Some(trigger) = trigger {
        let _ = trigger.remove_attribute("aria-activedescendant");
        let _ = trigger.remove_attribute("aria-controls");
        let _ = trigger.set_attribute("aria-expanded", "false");
    }
}

pub(crate) fn position() {
    let snapshot = with_state(|state| {
        state.frame = 0;
        let current = state.current.as_ref()?;
        let trigger = state
            .records
            .get(&current.record_id)
            .and_then(|r| r.trigger.deref());
        Some((trigger, current.popup.clone()))
    })
    .flatten();

    let Some((trigger_opt, popup)) = snapshot else {
        return;
    };
    let Some(trigger) = trigger_opt else {
        close();
        return;
    };
    let Some(geom) = geometry() else {
        close();
        return;
    };

    let r = trigger.get_bounding_client_rect();
    let areas = call(&geom, "bounds", &[]);
    let area_left = get(&areas, "left").as_f64().unwrap_or(0.0);
    let area_right = get(&areas, "right").as_f64().unwrap_or(0.0);
    let area_top = get(&areas, "top").as_f64().unwrap_or(0.0);
    let area_bottom = get(&areas, "bottom").as_f64().unwrap_or(0.0);

    let r_width = r.width();
    let hidden_ancestor = trigger
        .closest("[inert], [hidden], dialog:not([open])")
        .ok()
        .flatten()
        .is_some();
    if r_width == 0.0
        || r_width.is_nan()
        || !trigger.is_connected()
        || hidden_ancestor
        || r.bottom() <= area_top
        || r.top() >= area_bottom
    {
        close();
        return;
    }

    let width = (area_right - area_left)
        .min(r_width.max(POPUP_MIN_WIDTH))
        .max(0.0);
    if width == 0.0 || width.is_nan() {
        close();
        return;
    }

    let style = popup.style();
    let _ = style.set_property("width", &format!("{width}px"));
    let desired = POPUP_MAX_HEIGHT.min((popup.scroll_height() + 2) as f64);
    let vert = call(
        &geom,
        "vertical",
        &[areas, JsValue::from(r.clone()), JsValue::from_f64(desired)],
    );
    let above = get(&vert, "above").is_truthy();
    let edge = get(&vert, "edge").as_f64().unwrap_or(0.0);
    let space = get(&vert, "space").as_f64().unwrap_or(0.0);
    if space < POPUP_MIN_SPACE {
        close();
        return;
    }

    let left = clamp(r.left(), area_left, area_right - width);
    let max_height = POPUP_MAX_HEIGHT.min(space);
    let _ = style.set_property("left", &format!("{left}px"));
    let _ = style.set_property("max-height", &format!("{max_height}px"));
    let top = if above {
        edge - popup.offset_height() as f64
    } else {
        edge
    };
    let _ = style.set_property("top", &format!("{top}px"));
}

pub(crate) fn schedule() {
    let Some(win) = window() else {
        return;
    };
    with_state(|state| {
        if state.current.is_none() || state.frame != 0 {
            return;
        }
        if let Ok(id) = win.request_animation_frame(state.raf_cb.as_ref().unchecked_ref()) {
            state.frame = id;
        }
    });
}

pub(crate) fn highlight(index: isize, scroll: bool) {
    with_state(|state| {
        let Some(current) = state.current.as_mut() else {
            return;
        };
        let Some(trigger) = state
            .records
            .get(&current.record_id)
            .and_then(|r| r.trigger.deref())
        else {
            return;
        };
        for entry in &current.entries {
            let _ = entry.row.remove_attribute("data-active");
        }
        current.active = index;
        let active = if index >= 0 {
            current.entries.get(index as usize)
        } else {
            None
        };
        let Some(active) = active else {
            let _ = trigger.remove_attribute("aria-activedescendant");
            return;
        };
        let _ = trigger.set_attribute("aria-activedescendant", &active.row.id());
        let _ = active.row.set_attribute("data-active", "");
        if scroll {
            let top = active.row.offset_top();
            let bottom = top + active.row.offset_height();
            let scroll_top = current.popup.scroll_top();
            let client_height = current.popup.client_height();
            if top < scroll_top + 4 {
                current.popup.set_scroll_top(top - 4);
            } else if bottom > scroll_top + client_height - 4 {
                current.popup.set_scroll_top(bottom - client_height + 4);
            }
        }
    });
}

pub(crate) fn draw(previous: Option<&HtmlOptionElement>) {
    let Some((field, list_id, popup)) = with_state(|state| {
        let current = state.current.as_ref()?;
        let rec = state.records.get(&current.record_id)?;
        let field = rec.field.deref()?;
        Some((field, rec.list_id.clone(), current.popup.clone()))
    })
    .flatten() else {
        return;
    };

    let doc = document();
    let rows = doc.create_document_fragment();
    let mut entries: Vec<OptionEntry> = Vec::new();
    let mut last_group: Option<Element> = None;

    let options = select_options(&field);
    for option in options {
        if !eligible(&option) {
            continue;
        }
        let group = option.closest("optgroup").ok().flatten();
        if let Some(group_el) = group.as_ref() {
            let is_same = same_node(last_group.as_deref(), Some(group_el.as_ref()));
            if !is_same {
                if let Ok(heading) = doc.create_element("div") {
                    heading.set_class_name("rclv-select-group");
                    let group_label = get(group_el.as_ref(), "label")
                        .as_string()
                        .unwrap_or_default();
                    heading.set_text_content(Some(&group_label));
                    let _ = heading.set_attribute("aria-hidden", "true");
                    let _ = rows.append_child(&heading);
                }
            }
        }

        let Some(row) = doc
            .create_element("div")
            .ok()
            .and_then(|e| e.dyn_into::<HtmlElement>().ok())
        else {
            continue;
        };
        row.set_id(&format!("{list_id}-{}", entries.len()));
        row.set_class_name("rclv-select-option");
        let _ = row.set_attribute("role", "option");
        let _ = row.set_attribute(
            "aria-selected",
            if option.selected() { "true" } else { "false" },
        );
        let opt_label = option.label();
        if let Some(group_el) = group.as_ref() {
            let group_label = get(group_el.as_ref(), "label")
                .as_string()
                .unwrap_or_default();
            if !group_label.is_empty() {
                let _ = row.set_attribute("aria-label", &format!("{group_label}, {opt_label}"));
            }
        }
        if is_option_disabled(&option) {
            let _ = row.set_attribute("aria-disabled", "true");
        }
        if let Ok(label_el) = doc.create_element("span") {
            label_el.set_text_content(Some(&opt_label));
            let _ = row.append_child(&label_el);
        }
        let _ = row.append_child(&icon(CHECK_ICON));
        let _ = rows.append_child(&row);
        entries.push(OptionEntry { row, option });
        last_group = group;
    }

    if entries.is_empty() {
        if let Ok(empty) = doc.create_element("div") {
            empty.set_class_name("rclv-select-group");
            empty.set_text_content(Some(&translate("common.noChoices", "選択肢がありません")));
            let _ = rows.append_child(&empty);
        }
    }

    popup.replace_children_with_node_1(rows.as_ref());

    let retained = previous
        .and_then(|prev| {
            let prev_value = prev.value();
            let prev_label = prev.label();
            entries.iter().position(|entry| {
                !is_option_disabled(&entry.option)
                    && (same_node(Some(entry.option.as_ref()), Some(prev.as_ref()))
                        || (entry.option.value() == prev_value
                            && entry.option.label() == prev_label))
            })
        })
        .map(|i| i as isize)
        .unwrap_or(-1);
    let selected = entries
        .iter()
        .position(|entry| entry.option.selected() && !is_option_disabled(&entry.option))
        .map(|i| i as isize)
        .unwrap_or(-1);
    let enabled = entries
        .iter()
        .position(|entry| !is_option_disabled(&entry.option))
        .map(|i| i as isize)
        .unwrap_or(-1);

    with_state(|state| {
        if let Some(current) = state.current.as_mut() {
            current.entries = entries;
        }
    });

    position();
    let target = if retained >= 0 {
        retained
    } else if selected >= 0 {
        selected
    } else {
        enabled
    };
    highlight(target, true);
}

pub(crate) fn open(record_id: u32) {
    let Some((field, trigger, list_id)) = with_state(|state| {
        let rec = state.records.get(&record_id)?;
        Some((
            rec.field.deref()?,
            rec.trigger.deref()?,
            rec.list_id.clone(),
        ))
    })
    .flatten() else {
        return;
    };

    if field.hidden() || is_field_disabled(&field) {
        return;
    }

    close();

    let source = trigger.get_bounding_client_rect();
    let doc = document();
    let Some(popup) = doc
        .create_element("div")
        .ok()
        .and_then(|el| el.dyn_into::<HtmlElement>().ok())
    else {
        return;
    };
    popup.set_class_name("rclv-select-popup");
    popup.set_id(&list_id);
    let _ = popup.set_attribute("role", "listbox");
    let _ = trigger.set_attribute("aria-controls", &list_id);
    if trigger.has_attribute("aria-labelledby") {
        let labelled_by = trigger.get_attribute("aria-labelledby").unwrap_or_default();
        let _ = popup.set_attribute("aria-labelledby", &labelled_by);
    } else {
        let label = trigger.get_attribute("aria-label").unwrap_or_default();
        let _ = popup.set_attribute("aria-label", &label);
    }

    let supports_popover = is_function(&get(popup.as_ref(), "showPopover"));
    if supports_popover {
        let _ = popup.set_attribute("popover", "manual");
    }

    let host = trigger
        .closest("dialog")
        .ok()
        .flatten()
        .or_else(|| doc.body().map(|b| b.unchecked_into::<Element>()));
    if let Some(host) = host {
        let _ = host.append_child(&popup);
    }
    if popup.has_attribute("popover") {
        call(popup.as_ref(), "showPopover", &[]);
    }
    let _ = trigger.set_attribute("aria-expanded", "true");

    let mut observer = None;
    let mut observer_cb = None;
    if is_function(&get(&js_sys::global(), "ResizeObserver")) {
        let cb = Closure::wrap(Box::new(|| {
            schedule();
        }) as Box<dyn FnMut()>);
        if let Ok(ro) = ResizeObserver::new(cb.as_ref().unchecked_ref()) {
            ro.observe(&trigger);
            observer = Some(ro);
            observer_cb = Some(cb);
        }
    }

    let mousedown_cb = Closure::wrap(Box::new(|event: web_sys::Event| {
        event.prevent_default();
    }) as Box<dyn Fn(web_sys::Event)>);
    let _ =
        popup.add_event_listener_with_callback("mousedown", mousedown_cb.as_ref().unchecked_ref());

    let click_cb = Closure::wrap(Box::new(move |event: web_sys::Event| {
        let Some(row) = event
            .target()
            .and_then(|t| t.dyn_into::<Element>().ok())
            .and_then(|el| el.closest(".rclv-select-option").ok().flatten())
        else {
            return;
        };
        let picked = with_state(|state| {
            let current = state.current.as_ref()?;
            if current.record_id != record_id {
                return None;
            }
            let entry = current
                .entries
                .iter()
                .find(|candidate| same_node(Some(candidate.row.as_ref()), Some(row.as_ref())))?;
            if is_option_disabled(&entry.option) {
                return None;
            }
            let trigger = state.records.get(&record_id)?.trigger.deref()?;
            Some((trigger, entry.option.clone()))
        })
        .flatten();
        if let Some((trigger, option)) = picked {
            focus_prevent_scroll(&trigger);
            control::choose(Some(option));
        }
    }) as Box<dyn Fn(web_sys::Event)>);
    let _ = popup.add_event_listener_with_callback("click", click_cb.as_ref().unchecked_ref());

    with_state(|state| {
        state.current = Some(OpenMenu {
            record_id,
            popup: popup.clone(),
            entries: Vec::new(),
            active: -1,
            typed: String::new(),
            last_type: 0.0,
            observer,
            _observer_cb: observer_cb,
            mousedown_cb,
            click_cb,
        });
    });

    draw(None);

    let still_open = with_state(|state| {
        state
            .current
            .as_ref()
            .map(|c| same_node(Some(c.popup.as_ref()), Some(popup.as_ref())))
            .unwrap_or(false)
    })
    .unwrap_or(false);
    if still_open {
        if let Some(geom) = geometry() {
            if is_function(&get(&geom, "open")) {
                call(
                    &geom,
                    "open",
                    &[
                        JsValue::from(popup.clone()),
                        JsValue::from(source.clone()),
                        JsValue::from_f64(POPUP_OPEN_MS),
                    ],
                );
            }
        }
    }
}
