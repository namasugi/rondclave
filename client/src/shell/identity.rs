use std::cell::RefCell;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

use crate::dom;
use crate::runtime;
use crate::shell;

const SVG_NS: &str = "http://www.w3.org/2000/svg";

thread_local! {
    static INK_PULSES: js_sys::WeakMap = js_sys::WeakMap::new();
    static NOTICE_HIDE_CB: RefCell<Option<Closure<dyn FnMut()>>> = const { RefCell::new(None) };
}

fn require_object<'a>(val: &'a JsValue, name: &str) -> Result<&'a JsValue, JsValue> {
    if val.is_null() || val.is_undefined() {
        return Err(js_sys::TypeError::new(&format!(
            "Cannot read properties of {} ({name})",
            if val.is_null() { "null" } else { "undefined" }
        ))
        .into());
    }
    Ok(val)
}

fn weak_ref(obj: &JsValue) -> Option<JsValue> {
    let ctor = js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str("WeakRef")).ok()?;
    let ctor_fn = ctor.dyn_ref::<js_sys::Function>()?;
    let args = js_sys::Array::of1(obj);
    js_sys::Reflect::construct(ctor_fn, &args).ok()
}

fn weak_deref(weak: &JsValue) -> JsValue {
    dom::call(weak, "deref", &[])
}

fn active_map_get(map_name: &str, key: &JsValue) -> JsValue {
    let active = runtime::read("active");
    if active.is_null() || active.is_undefined() {
        return JsValue::UNDEFINED;
    }
    let map = dom::get(&active, map_name);
    if map.is_null() || map.is_undefined() {
        return JsValue::UNDEFINED;
    }
    let get_fn = dom::get(&map, "get");
    let Some(func) = get_fn.dyn_ref::<js_sys::Function>() else {
        return JsValue::UNDEFINED;
    };
    func.call1(&map, key).unwrap_or(JsValue::UNDEFINED)
}

fn set_text(el: &web_sys::Element, val: &JsValue) -> Result<(), JsValue> {
    if val.is_null() || val.is_undefined() {
        el.set_text_content(Some(""));
    } else {
        el.set_text_content(Some(&shell::js_string(val)?));
    }
    Ok(())
}

fn create_el(
    tag: &str,
    cls: Option<&str>,
    text: Option<&str>,
) -> Result<web_sys::Element, JsValue> {
    let el = dom::document().create_element(tag)?;
    if let Some(c) = cls {
        if !c.is_empty() {
            el.set_class_name(c);
        }
    }
    if let Some(t) = text {
        el.set_text_content(Some(t));
    }
    Ok(el)
}

fn set_element_title(el: &web_sys::Element, title: &str) {
    if let Some(html) = el.dyn_ref::<web_sys::HtmlElement>() {
        html.set_title(title);
    } else {
        let _ = el.set_attribute("title", title);
    }
}

#[wasm_bindgen(js_name = "icon")]
pub fn icon(id: JsValue) -> Result<web_sys::Element, JsValue> {
    let doc = dom::document();
    let svg = doc.create_element_ns(Some(SVG_NS), "svg")?;
    let use_el = doc.create_element_ns(Some(SVG_NS), "use")?;
    svg.set_attribute("class", "icon")?;
    svg.set_attribute("aria-hidden", "true")?;
    let id_str = shell::js_string(&id)?;
    use_el.set_attribute("href", &format!("#{id_str}"))?;
    let _ = svg.append_child(&use_el)?;
    Ok(svg)
}

#[wasm_bindgen(js_name = "tone")]
pub fn tone(id: JsValue) -> Result<String, JsValue> {
    let me = runtime::read("me");
    require_object(&me, "me")?;
    let me_id = dom::get(&me, "id");
    if id == me_id {
        return Ok("mine".to_string());
    }
    let id_str = shell::js_string(&id)?;
    let sum: u32 = id_str
        .chars()
        .map(|c| c as u32)
        .fold(0u32, |acc, cp| acc.wrapping_add(cp));
    Ok(format!("tone{}", sum % 4))
}

#[wasm_bindgen(js_name = "portrait")]
pub fn portrait(
    id: JsValue,
    fallback_only: JsValue,
    deleted: JsValue,
) -> Result<web_sys::Element, JsValue> {
    if deleted.is_truthy() {
        let avatar = create_el("span", Some("avatar deleted-account"), None)?;
        avatar.set_attribute("aria-hidden", "true")?;
        let person_icon = icon(JsValue::from_str("person-icon"))?;
        let _ = avatar.append_child(&person_icon)?;
        return Ok(avatar);
    }
    let variant = tone(id.clone())?;
    let avatar = create_el("span", Some(&format!("avatar {variant}")), None)?;
    avatar.set_attribute("aria-hidden", "true")?;
    let needs_id = variant != "mine" || !fallback_only.is_truthy();
    let coerced_id = if needs_id {
        let id_js = shell::to_js_string(&id)?;
        let id_str = String::from(id_js.clone());
        Some((id_js, id_str))
    } else {
        None
    };
    if variant == "mine" {
        let person_icon = icon(JsValue::from_str("person-icon"))?;
        let _ = avatar.append_child(&person_icon)?;
    } else {
        let (id_js, id_str) = coerced_id.as_ref().expect("id coerced");
        let initial = id_str
            .chars()
            .find(|c| c.is_ascii_alphanumeric())
            .map(|c| c.to_string())
            .unwrap_or_else(|| String::from(id_js.slice(0, 1)));
        let upper = String::from(js_sys::JsString::from(initial.as_str()).to_upper_case());
        avatar.set_text_content(Some(&upper));
    }
    if !fallback_only.is_truthy() {
        let (_, id_str) = coerced_id.as_ref().expect("id coerced");
        avatar.set_attribute("data-avatar-id", id_str)?;
        let _ = runtime::invoke("scheduleProfiles", &[]);
    }
    Ok(avatar)
}

#[wasm_bindgen(js_name = "deletedAccountBadge")]
pub fn deleted_account_badge() -> Result<web_sys::Element, JsValue> {
    create_el(
        "span",
        Some("author-deleted-badge"),
        Some(&dom::t("message.deletedAccount")),
    )
}

#[wasm_bindgen(js_name = "authorDisplay")]
pub fn author_display(author: JsValue) -> Result<JsValue, JsValue> {
    require_object(&author, "author")?;
    let author_id = dom::get(&author, "id");
    let mapped = active_map_get("names", &author_id);
    let name = if mapped.is_truthy() {
        mapped
    } else {
        dom::get(&author, "display_name")
    };
    if dom::get(&author, "deleted").is_truthy() {
        Ok(JsValue::from_str(&dom::tr(
            "message.deletedAuthorLabel",
            &[("name", name)],
        )))
    } else {
        Ok(name)
    }
}

#[wasm_bindgen(js_name = "publicID")]
pub fn public_id(person: JsValue) -> Result<JsValue, JsValue> {
    require_object(&person, "person")?;
    let handle_val = dom::get(&person, "handle");
    if handle_val.is_truthy() {
        Ok(handle_val)
    } else {
        Ok(dom::get(&person, "id"))
    }
}

#[wasm_bindgen(js_name = "drawHandle")]
pub fn draw_handle(label: web_sys::Element, value: JsValue) -> Result<(), JsValue> {
    require_object(&value, "value")?;
    let len = if let Some(s) = value.dyn_ref::<js_sys::JsString>() {
        s.length() as f64
    } else if value.is_object() {
        dom::get(&value, "length").as_f64().unwrap_or(0.0)
    } else {
        0.0
    };
    let text = format!("@{}", shell::js_string(&value)?);
    label.set_text_content(Some(&text));
    let _ = label
        .class_list()
        .toggle_with_force("member-id", len > 16.0)?;
    set_element_title(&label, &text);
    Ok(())
}

#[wasm_bindgen(js_name = "handle")]
pub fn handle(person: JsValue) -> Result<web_sys::Element, JsValue> {
    require_object(&person, "person")?;
    let label = create_el("bdi", None, None)?;
    let person_id = dom::get(&person, "id");
    let id_str = shell::js_string(&person_id)?;
    label.set_attribute("data-handle-id", &id_str)?;
    let mapped = active_map_get("handles", &person_id);
    let value = if mapped.is_truthy() {
        mapped
    } else {
        public_id(person)?
    };
    draw_handle(label.clone(), value)?;
    Ok(label)
}

#[wasm_bindgen(js_name = "nameLabel")]
pub fn name_label(person: JsValue) -> Result<web_sys::Element, JsValue> {
    require_object(&person, "person")?;
    let label = create_el("strong", None, None)?;
    let person_id = dom::get(&person, "id");
    let mapped = active_map_get("names", &person_id);
    let text_val = if mapped.is_truthy() {
        mapped
    } else {
        dom::get(&person, "display_name")
    };
    set_text(&label, &text_val)?;
    let id_str = shell::js_string(&person_id)?;
    label.set_attribute("data-display-id", &id_str)?;
    Ok(label)
}

#[wasm_bindgen(js_name = "displayName")]
pub fn display_name(person: JsValue) -> Result<web_sys::Element, JsValue> {
    let who = create_el("span", Some("who"), None)?;
    let name = name_label(person.clone())?;
    let handle_el = handle(person)?;
    let _ = who.append_child(&name)?;
    let _ = who.append_child(&handle_el)?;
    Ok(who)
}

#[wasm_bindgen(js_name = "button")]
pub fn button(
    label: JsValue,
    cls: JsValue,
    callback: JsValue,
) -> Result<web_sys::Element, JsValue> {
    let el = create_el("button", None, None)?;
    if cls.is_truthy() {
        el.set_class_name(&shell::js_string(&cls)?);
    }
    if !label.is_null() && !label.is_undefined() {
        el.set_text_content(Some(&shell::js_string(&label)?));
    }
    el.set_attribute("type", "button")?;
    let btn_weak = weak_ref(el.as_ref());
    let onclick = Closure::wrap(Box::new(move || {
        let target = btn_weak
            .as_ref()
            .map(weak_deref)
            .unwrap_or(JsValue::UNDEFINED);
        let _ = runtime::invoke("run", &[callback.clone(), target]);
    }) as Box<dyn FnMut()>);
    dom::set(el.as_ref(), "onclick", &onclick.into_js_value());
    Ok(el)
}

#[wasm_bindgen(js_name = "inkMotion")]
pub fn ink_motion(node: JsValue, frames: JsValue, duration: JsValue) -> JsValue {
    let Some(el) = node.dyn_ref::<web_sys::Element>() else {
        return JsValue::UNDEFINED;
    };
    if !el.is_connected() || dom::document().hidden() {
        return JsValue::UNDEFINED;
    }
    let reduced = runtime::read("reducedInkMotion");
    if dom::get(&reduced, "matches").as_bool() == Some(true) {
        return JsValue::UNDEFINED;
    }
    let animate_val = dom::get(&node, "animate");
    let Some(animate_fn) = animate_val.dyn_ref::<js_sys::Function>() else {
        return JsValue::UNDEFINED;
    };
    let options = runtime::obj(&[
        ("duration", duration),
        ("easing", JsValue::from_str("cubic-bezier(.2,.78,.25,1)")),
    ]);
    animate_fn
        .call2(&node, &frames, &options)
        .unwrap_or(JsValue::UNDEFINED)
}

#[wasm_bindgen(js_name = "pulseInk")]
pub fn pulse_ink(node: JsValue) {
    if node.is_null() || node.is_undefined() || !node.is_object() {
        return;
    }
    let prev = INK_PULSES.with(|map| map.get(node.unchecked_ref()));
    if prev.is_object() && !prev.is_null() {
        let _ = dom::call(&prev, "cancel", &[]);
    }
    let f0 = runtime::obj(&[("scale", JsValue::from_str(".92"))]);
    let f1 = runtime::obj(&[
        ("scale", JsValue::from_str("1.10")),
        ("offset", JsValue::from_f64(0.55)),
    ]);
    let f2 = runtime::obj(&[("scale", JsValue::from_str("1"))]);
    let frames = js_sys::Array::of3(&f0, &f1, &f2);
    let motion = ink_motion(node.clone(), frames.into(), JsValue::from_f64(208.0));
    if motion.is_truthy() {
        INK_PULSES.with(|map| {
            map.set(node.unchecked_ref(), &motion);
        });
    }
}

fn clear_notice_timer() {
    let timer = runtime::read("timer");
    if let Some(window) = web_sys::window() {
        if let Some(id) = timer.as_f64() {
            dom::clear_timeout(&window, id);
        }
    }
}

#[wasm_bindgen(js_name = "clearNotice")]
pub fn clear_notice() {
    clear_notice_timer();
    if let Some(alert) = runtime::find("alert") {
        if let Some(html) = alert.dyn_ref::<web_sys::HtmlElement>() {
            html.set_hidden(true);
        } else {
            let _ = alert.set_attribute("hidden", "");
        }
        alert.set_text_content(Some(""));
    }
}

#[wasm_bindgen(js_name = "notice")]
pub fn notice(text: JsValue) -> Result<(), JsValue> {
    if !runtime::read("me").is_truthy() {
        return Ok(());
    }
    clear_notice_timer();
    let alert = runtime::id("alert");
    set_text(&alert, &text)?;
    if let Some(html) = alert.dyn_ref::<web_sys::HtmlElement>() {
        html.set_hidden(false);
    } else {
        let _ = alert.remove_attribute("hidden");
    }
    let Some(window) = web_sys::window() else {
        return Ok(());
    };
    let handle = NOTICE_HIDE_CB.with(|slot| {
        let mut guard = slot.borrow_mut();
        let cb = guard.get_or_insert_with(|| {
            Closure::wrap(Box::new(|| {
                if let Some(alert_el) = runtime::find("alert") {
                    if let Some(html) = alert_el.dyn_ref::<web_sys::HtmlElement>() {
                        html.set_hidden(true);
                    } else {
                        let _ = alert_el.set_attribute("hidden", "");
                    }
                }
            }) as Box<dyn FnMut()>)
        });
        dom::set_timeout(&window, cb.as_ref().unchecked_ref(), 7000)
    });
    if let Ok(id) = handle {
        runtime::write("timer", &JsValue::from_f64(id));
    }
    Ok(())
}
