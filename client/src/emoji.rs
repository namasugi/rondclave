use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlButtonElement};

use crate::{dom, runtime};

mod catalog;
mod history;
mod picker;

use catalog::{load_catalog, to_js_array, CatalogItem};
use history::HistoryState;

const SVG_NS: &str = "http://www.w3.org/2000/svg";

pub(crate) const CATEGORIES: &[(&str, &str, &str)] = &[
    ("Smileys & Emotion", "emoji.smileys", "表情と気持ち"),
    ("People & Body", "emoji.people", "人と手"),
    ("Animals & Nature", "emoji.animals", "動物と自然"),
    ("Food & Drink", "emoji.food", "食べ物と飲み物"),
    ("Travel & Places", "emoji.travel", "旅行と場所"),
    ("Activities", "emoji.activities", "活動"),
    ("Objects", "emoji.objects", "もの"),
    ("Symbols", "emoji.symbols", "記号"),
    ("Flags", "emoji.flags", "旗"),
];

pub(crate) fn lookup_category(value: &str) -> Option<(&'static str, &'static str)> {
    CATEGORIES
        .iter()
        .find(|(id, _, _)| *id == value)
        .map(|(_, key, fallback)| (*key, *fallback))
}

pub(crate) struct EmojiState {
    pub(crate) palette: Vec<String>,
    pub(crate) history: HistoryState,
    pub(crate) catalog_data: Option<Rc<Vec<CatalogItem>>>,
    pub(crate) catalog_promise: Option<js_sys::Promise>,
}

impl EmojiState {
    fn new(palette: Vec<String>) -> Self {
        let history = HistoryState::new(&palette);
        Self {
            palette,
            history,
            catalog_data: None,
            catalog_promise: None,
        }
    }
}

pub(crate) fn palette_from_js(value: &JsValue) -> Vec<String> {
    let Some(arr) = value.dyn_ref::<js_sys::Array>() else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(arr.length() as usize);
    for i in 0..arr.length() {
        out.push(arr.get(i).as_string().unwrap_or_default());
    }
    out
}

pub(crate) fn js_string(value: &JsValue) -> String {
    match crate::shell::js_string(value) {
        Ok(s) => s,
        Err(err) => wasm_bindgen::throw_val(err),
    }
}

pub(crate) fn try_call(obj: &JsValue, name: &str, args: &[JsValue]) -> Result<JsValue, JsValue> {
    if obj.is_null() || obj.is_undefined() {
        return Err(js_sys::TypeError::new(&format!("cannot call {name} on nullish value")).into());
    }
    let func_val = js_sys::Reflect::get(obj, &JsValue::from_str(name))?;
    let Some(func) = func_val.dyn_ref::<js_sys::Function>() else {
        return Err(js_sys::TypeError::new(&format!("{name} is not a function")).into());
    };
    let arr = js_sys::Array::new_with_length(args.len() as u32);
    for (idx, arg) in args.iter().enumerate() {
        arr.set(idx as u32, arg.clone());
    }
    js_sys::Reflect::apply(func, obj, &arr)
}

pub(crate) fn call_fn(func: &JsValue, args: &[JsValue]) -> JsValue {
    let Some(f) = func.dyn_ref::<js_sys::Function>() else {
        return JsValue::UNDEFINED;
    };
    let arr = js_sys::Array::new_with_length(args.len() as u32);
    for (idx, arg) in args.iter().enumerate() {
        arr.set(idx as u32, arg.clone());
    }
    js_sys::Reflect::apply(f, &JsValue::UNDEFINED, &arr).unwrap_or(JsValue::UNDEFINED)
}

pub(crate) fn try_call_fn(func: &JsValue, args: &[JsValue]) -> Result<JsValue, JsValue> {
    let Some(f) = func.dyn_ref::<js_sys::Function>() else {
        return Ok(JsValue::UNDEFINED);
    };
    let arr = js_sys::Array::new_with_length(args.len() as u32);
    for (idx, arg) in args.iter().enumerate() {
        arr.set(idx as u32, arg.clone());
    }
    js_sys::Reflect::apply(f, &JsValue::UNDEFINED, &arr)
}

pub(crate) fn t(key: &str, fallback: &str) -> String {
    let ui = dom::ui();
    if ui.is_truthy() {
        let func = dom::get(&ui, "t");
        if func.is_function() {
            let res = dom::call(&ui, "t", &[JsValue::from_str(key)]);
            if !res.is_null() && !res.is_undefined() {
                return js_string(&res);
            }
        }
    }
    fallback.to_string()
}

pub(crate) fn language() -> String {
    let ui = dom::ui();
    if ui.is_truthy() {
        let func = dom::get(&ui, "locale");
        if func.is_function() {
            let res = dom::call(&ui, "locale", &[]);
            if let Some(s) = res.as_string() {
                if !s.is_empty() {
                    return s;
                }
            }
        }
    }
    if let Some(doc_el) = dom::document().document_element() {
        if let Some(lang) = doc_el.get_attribute("lang") {
            if !lang.is_empty() {
                return lang;
            }
        }
    }
    "ja".to_string()
}

pub(crate) fn quantity(key: &str, count: usize) -> String {
    let ui = dom::ui();
    if ui.is_truthy() {
        let func = dom::get(&ui, "quantity");
        if func.is_function() {
            let res = dom::call(
                &ui,
                "quantity",
                &[JsValue::from_str(key), JsValue::from_f64(count as f64)],
            );
            if let Some(s) = res.as_string() {
                return s;
            }
        }
    }
    let num = js_sys::Number::from(count as f64);
    let locale = language();
    let formatted = dom::call(
        num.as_ref(),
        "toLocaleString",
        &[JsValue::from_str(&locale)],
    )
    .as_string()
    .unwrap_or_else(|| count.to_string());
    format!("{formatted}件")
}

pub(crate) fn el(tag: &str, cls: &str, text: Option<&str>) -> Element {
    let element = dom::document()
        .create_element(tag)
        .expect("create_element should succeed");
    if !cls.is_empty() {
        element.set_class_name(cls);
    }
    if let Some(content) = text {
        element.set_text_content(Some(content));
    }
    element
}

pub(crate) fn icon(id: &str) -> Element {
    let doc = dom::document();
    let svg = doc
        .create_element_ns(Some(SVG_NS), "svg")
        .expect("create svg");
    let use_el = doc
        .create_element_ns(Some(SVG_NS), "use")
        .expect("create svg use");
    let _ = svg.set_attribute("class", "icon");
    let _ = svg.set_attribute("aria-hidden", "true");
    let _ = use_el.set_attribute("href", &format!("#{id}"));
    let _ = svg.append_child(&use_el);
    svg
}

fn report_error(session: &JsValue, err: JsValue) {
    if js_sys::Object::is(session, &runtime::read("sessionVersion")) {
        if let Ok(msg) = runtime::try_invoke("explain", &[err]) {
            let _ = runtime::try_invoke("notice", &[msg]);
        }
    }
}

pub(crate) fn run_action(
    btn: Option<HtmlButtonElement>,
    f: impl FnOnce() -> Result<JsValue, JsValue>,
) {
    let session = runtime::read("sessionVersion");
    if let Some(ref b) = btn {
        b.set_disabled(true);
    }
    match f() {
        Err(err) => {
            report_error(&session, err);
            if let Some(ref b) = btn {
                b.set_disabled(false);
            }
        }
        Ok(val) => {
            let is_thenable = val.is_instance_of::<js_sys::Promise>()
                || (val.is_object() && !val.is_null() && dom::get(&val, "then").is_function());
            if is_thenable {
                let promise = js_sys::Promise::resolve(&val);
                wasm_bindgen_futures::spawn_local(async move {
                    if let Err(err) = wasm_bindgen_futures::JsFuture::from(promise).await {
                        report_error(&session, err);
                    }
                    if let Some(ref b) = btn {
                        b.set_disabled(false);
                    }
                });
            } else if let Some(ref b) = btn {
                b.set_disabled(false);
            }
        }
    }
}

#[wasm_bindgen(js_name = "createEmoji")]
pub fn create_emoji(emoji_palette: JsValue) -> JsValue {
    let state = Rc::new(RefCell::new(EmojiState::new(palette_from_js(
        &emoji_palette,
    ))));
    let api = js_sys::Object::new();

    {
        let st = state.clone();
        let recent_fn = Closure::wrap(Box::new(move |id: JsValue| -> js_sys::Array {
            st.borrow().history.recent(&id)
        }) as Box<dyn FnMut(JsValue) -> js_sys::Array>);
        dom::set(api.as_ref(), "recent", &recent_fn.into_js_value());
    }
    {
        let st = state.clone();
        let track_fn = Closure::wrap(Box::new(
            move |id: JsValue, glyph: JsValue| -> js_sys::Function {
                history::track(st.clone(), &id, &glyph)
            },
        )
            as Box<dyn FnMut(JsValue, JsValue) -> js_sys::Function>);
        dom::set(api.as_ref(), "track", &track_fn.into_js_value());
    }
    {
        let st = state;
        let open_fn = Closure::wrap(Box::new(move |options: JsValue| -> JsValue {
            picker::open(st.clone(), options)
        }) as Box<dyn FnMut(JsValue) -> JsValue>);
        dom::set(api.as_ref(), "open", &open_fn.into_js_value());
    }

    api.into()
}

#[wasm_bindgen(js_name = "emojiFold")]
pub fn emoji_fold(s: &str) -> String {
    catalog::fold_str(s)
}

#[wasm_bindgen(js_name = "loadEmojiCatalog")]
pub fn load_emoji_catalog(emoji_palette: JsValue) -> js_sys::Promise {
    let palette = palette_from_js(&emoji_palette);
    wasm_bindgen_futures::future_to_promise(async move {
        let items = load_catalog(&palette).await?;
        Ok(to_js_array(&items).into())
    })
}
