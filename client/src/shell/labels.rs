use std::cell::{Cell, RefCell};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

use crate::dom;
use crate::runtime;
use crate::shell;

type ObserverHolder = (web_sys::MutationObserver, Closure<dyn FnMut()>);

thread_local! {
    static UI_LABELS: js_sys::WeakMap = js_sys::WeakMap::new();
    static LABEL_KIND_SYM: js_sys::Symbol = js_sys::Symbol::for_("rondclave.shell.uiLabel.v1");
    static OBSERVER_INIT: Cell<bool> = const { Cell::new(false) };
    static OBSERVER_HOLDER: RefCell<Option<ObserverHolder>> =
        const { RefCell::new(None) };
}

fn call_js_to_string(func: &JsValue) -> Result<String, JsValue> {
    let f = func
        .dyn_ref::<js_sys::Function>()
        .ok_or_else(|| js_sys::TypeError::new("message is not a function"))?;
    let val = f.call0(&JsValue::UNDEFINED)?;
    shell::js_string(&val)
}

fn call_js_to_js_value(func: &JsValue) -> Result<JsValue, JsValue> {
    let f = func
        .dyn_ref::<js_sys::Function>()
        .ok_or_else(|| js_sys::TypeError::new("message is not a function"))?;
    f.call0(&JsValue::UNDEFINED)
}

fn clear_children(node: &web_sys::Element) -> Result<(), JsValue> {
    let replace = dom::get(node.as_ref(), "replaceChildren");
    if let Some(f) = replace.dyn_ref::<js_sys::Function>() {
        let _ = f.call0(node.as_ref())?;
    } else {
        while let Some(child) = node.last_child() {
            let _ = node.remove_child(&child)?;
        }
    }
    Ok(())
}

fn replace_children(node: &web_sys::Element, items: &js_sys::Array) -> Result<(), JsValue> {
    let replace = dom::get(node.as_ref(), "replaceChildren");
    if let Some(f) = replace.dyn_ref::<js_sys::Function>() {
        let _ = js_sys::Reflect::apply(f, node.as_ref(), items)?;
    } else {
        clear_children(node)?;
        append_items(node, items)?;
    }
    Ok(())
}

fn append_items(node: &web_sys::Element, items: &js_sys::Array) -> Result<(), JsValue> {
    let append = dom::get(node.as_ref(), "append");
    if let Some(f) = append.dyn_ref::<js_sys::Function>() {
        let _ = js_sys::Reflect::apply(f, node.as_ref(), items)?;
    } else {
        let doc = dom::document();
        for i in 0..items.length() {
            let item = items.get(i);
            if let Some(child) = item.dyn_ref::<web_sys::Node>() {
                let _ = node.append_child(child)?;
            } else {
                let text = doc.create_text_node(&shell::js_string(&item)?);
                let _ = node.append_child(&text)?;
            }
        }
    }
    Ok(())
}

fn make_descriptor(
    kind: &str,
    msg: &JsValue,
    target: Option<&JsValue>,
    accessible: Option<&JsValue>,
) -> js_sys::Object {
    let desc = js_sys::Object::new();
    LABEL_KIND_SYM.with(|sym| {
        let _ = js_sys::Reflect::set(desc.as_ref(), sym.as_ref(), &JsValue::from_str(kind));
    });
    dom::set(desc.as_ref(), "msg", msg);
    if let Some(t) = target {
        dom::set(desc.as_ref(), "target", t);
    }
    if let Some(a) = accessible {
        dom::set(desc.as_ref(), "acc", a);
    }
    desc
}

fn apply_entry(node: &web_sys::Element, entry: &JsValue) -> Result<(), JsValue> {
    if entry.is_null() || entry.is_undefined() {
        return Ok(());
    }
    if let Some(func) = entry.dyn_ref::<js_sys::Function>() {
        let _ = func.call0(&JsValue::UNDEFINED)?;
        return Ok(());
    }
    let kind = LABEL_KIND_SYM.with(|sym| {
        js_sys::Reflect::get(entry, sym.as_ref())
            .ok()
            .and_then(|v| v.as_string())
    });
    let Some(kind) = kind else {
        return Ok(());
    };
    let msg = dom::get(entry, "msg");
    match kind.as_str() {
        "text" => {
            let text_val = call_js_to_js_value(&msg)?;
            let text_node = dom::get(entry, "target");
            let data = if text_val.is_null() || text_val.is_undefined() {
                String::new()
            } else {
                shell::js_string(&text_val)?
            };
            if let Some(text) = text_node.dyn_ref::<web_sys::Text>() {
                text.set_data(&data);
            }
        }
        "ink" => {
            let caption_val = call_js_to_js_value(&msg)?;
            let caption_node = dom::get(entry, "target");
            if let Some(caption) = caption_node.dyn_ref::<web_sys::Element>() {
                let text = if caption_val.is_null() || caption_val.is_undefined() {
                    String::new()
                } else {
                    shell::js_string(&caption_val)?
                };
                caption.set_text_content(Some(&text));
            }
            let acc = dom::get(entry, "acc");
            let acc_str = call_js_to_string(&acc)?;
            if let Some(html) = node.dyn_ref::<web_sys::HtmlElement>() {
                html.set_title(&acc_str);
                let title = html.title();
                let _ = node.set_attribute("aria-label", &title);
            } else {
                dom::set(node.as_ref(), "title", &JsValue::from_str(&acc_str));
                let title = dom::get(node.as_ref(), "title")
                    .as_string()
                    .unwrap_or(acc_str);
                let _ = node.set_attribute("aria-label", &title);
            }
        }
        "option" => {
            let label = call_js_to_string(&msg)?;
            if let Some(option) = node.dyn_ref::<web_sys::HtmlOptionElement>() {
                option.set_text(&label);
            }
        }
        _ => {}
    }
    Ok(())
}

fn bind_descriptor(node: &web_sys::Element, desc: &JsValue) -> Result<(), JsValue> {
    UI_LABELS.with(|map| {
        map.set(node.unchecked_ref(), desc);
    });
    node.set_attribute("data-ui-label", "")?;
    apply_entry(node, desc)
}

#[wasm_bindgen(js_name = "bindUiLabel")]
pub fn bind_ui_label(node: web_sys::Element, apply: JsValue) -> Result<(), JsValue> {
    let func = apply
        .dyn_ref::<js_sys::Function>()
        .ok_or_else(|| js_sys::TypeError::new("apply is not a function"))?;
    UI_LABELS.with(|map| {
        map.set(node.unchecked_ref(), func.as_ref());
    });
    node.set_attribute("data-ui-label", "")?;
    let _ = func.call0(&JsValue::UNDEFINED)?;
    Ok(())
}

#[wasm_bindgen(js_name = "setUiLabel")]
pub fn set_ui_label(
    node: web_sys::Element,
    message: JsValue,
    controls: JsValue,
) -> Result<(), JsValue> {
    clear_children(&node)?;
    if !message.is_truthy() {
        UI_LABELS.with(|map| {
            map.delete(node.unchecked_ref());
        });
        node.remove_attribute("data-ui-label")?;
        return Ok(());
    }
    let text = dom::document().create_text_node("");
    let items = js_sys::Array::new();
    items.push(text.as_ref());
    if js_sys::Array::is_array(&controls) {
        let extra = controls.unchecked_into::<js_sys::Array>();
        for i in 0..extra.length() {
            items.push(&extra.get(i));
        }
    }
    append_items(&node, &items)?;
    let desc = make_descriptor("text", &message, Some(text.as_ref()), None);
    bind_descriptor(&node, desc.as_ref())
}

#[wasm_bindgen(js_name = "setFormInk")]
pub fn set_form_ink(
    node: web_sys::Element,
    message: JsValue,
    mark: JsValue,
    accessible: JsValue,
) -> Result<(), JsValue> {
    let accessible = if accessible.is_undefined() {
        message.clone()
    } else {
        accessible
    };
    let has_mark = mark.is_truthy();
    let _ = node
        .class_list()
        .toggle_with_force("ink-action", has_mark)?;
    if !has_mark {
        node.remove_attribute("data-form-ink")?;
        node.remove_attribute("title")?;
        node.remove_attribute("aria-label")?;
        return set_ui_label(node, message, js_sys::Array::new().into());
    }
    let mark_str = shell::js_string(&mark)?;
    node.set_attribute("data-form-ink", &mark_str)?;
    let caption = dom::document().create_element("span")?;
    caption.set_class_name("ink-action-label");
    let glyph = crate::ink::form_action_glyph(&mark_str);
    let items = js_sys::Array::of2(glyph.as_ref(), caption.as_ref());
    replace_children(&node, &items)?;
    let desc = make_descriptor("ink", &message, Some(caption.as_ref()), Some(&accessible));
    bind_descriptor(&node, desc.as_ref())
}

#[wasm_bindgen(js_name = "uiOption")]
pub fn ui_option(message: JsValue, value: JsValue) -> Result<web_sys::HtmlOptionElement, JsValue> {
    let option = if value.is_undefined() {
        web_sys::HtmlOptionElement::new_with_text("")?
    } else {
        let value_str = shell::js_string(&value)?;
        web_sys::HtmlOptionElement::new_with_text_and_value("", &value_str)?
    };
    let desc = make_descriptor("option", &message, None, None);
    bind_descriptor(option.unchecked_ref(), desc.as_ref())?;
    Ok(option)
}

pub fn init_observer() {
    let already = OBSERVER_INIT.with(|flag| {
        if flag.get() {
            true
        } else {
            flag.set(true);
            false
        }
    });
    if already {
        return;
    }
    let cb = Closure::wrap(Box::new(|| {
        let doc = dom::document();
        if let Ok(list) = doc.query_selector_all("[data-ui-label]") {
            let len = list.length();
            for i in 0..len {
                if let Some(el) = list
                    .item(i)
                    .and_then(|n| n.dyn_into::<web_sys::Element>().ok())
                {
                    let entry = UI_LABELS.with(|map| map.get(el.unchecked_ref()));
                    let _ = apply_entry(&el, &entry);
                }
            }
        }
        let active = runtime::read("active");
        if active.is_truthy() {
            let _ = runtime::invoke("renderPresenceBar", &[active]);
        }
    }) as Box<dyn FnMut()>);

    let Ok(observer) = web_sys::MutationObserver::new(cb.as_ref().unchecked_ref()) else {
        return;
    };
    let init = web_sys::MutationObserverInit::new();
    init.set_attributes(true);
    let filter = js_sys::Array::of1(&JsValue::from_str("lang"));
    init.set_attribute_filter(filter.as_ref());
    if let Some(root) = dom::document().document_element() {
        let _ = observer.observe_with_options(&root, &init);
    }
    OBSERVER_HOLDER.with(|slot| {
        *slot.borrow_mut() = Some((observer, cb));
    });
}
