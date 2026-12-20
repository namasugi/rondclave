use std::cell::RefCell;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

thread_local! {
    static APP: RefCell<Option<JsValue>> = const { RefCell::new(None) };
}

#[wasm_bindgen(js_name = bindApp)]
pub fn bind_app(bindings: JsValue) {
    APP.with(|cell| {
        *cell.borrow_mut() = if bindings.is_object() && !bindings.is_null() {
            Some(bindings)
        } else {
            None
        };
    });
}

fn app() -> Option<JsValue> {
    APP.with(|cell| cell.borrow().clone())
}

fn has_own(obj: &JsValue, key: &JsValue) -> bool {
    if !obj.is_object() || obj.is_null() {
        return false;
    }
    !js_sys::Object::get_own_property_descriptor::<js_sys::Object>(obj.unchecked_ref(), key)
        .is_undefined()
}

pub fn read(name: &str) -> JsValue {
    let key = JsValue::from_str(name);
    if let Some(bindings) = app() {
        if has_own(&bindings, &key) {
            return js_sys::Reflect::get(&bindings, &key).unwrap_or(JsValue::UNDEFINED);
        }
    }
    js_sys::Reflect::get(&js_sys::global(), &key).unwrap_or(JsValue::UNDEFINED)
}

pub fn write(name: &str, value: &JsValue) {
    let key = JsValue::from_str(name);
    let Some(bindings) = app() else {
        wasm_bindgen::throw_val(
            js_sys::Error::new(&format!(
                "cannot write \"{name}\": app bindings not initialized"
            ))
            .into(),
        );
    };
    if !has_own(&bindings, &key) {
        wasm_bindgen::throw_val(
            js_sys::Error::new(&format!("cannot write unbound app state \"{name}\"")).into(),
        );
    }
    match js_sys::Reflect::set(&bindings, &key, value) {
        Ok(true) => {}
        Ok(false) => wasm_bindgen::throw_val(
            js_sys::TypeError::new(&format!("app binding \"{name}\" is not writable")).into(),
        ),
        Err(err) => wasm_bindgen::throw_val(err),
    }
}

pub fn try_invoke(name: &str, args: &[JsValue]) -> Result<JsValue, JsValue> {
    let key = JsValue::from_str(name);
    let func_val = if let Some(bindings) = app() {
        if has_own(&bindings, &key) {
            js_sys::Reflect::get(&bindings, &key)?
        } else {
            js_sys::Reflect::get(&js_sys::global(), &key)?
        }
    } else {
        js_sys::Reflect::get(&js_sys::global(), &key)?
    };
    let Some(func) = func_val.dyn_ref::<js_sys::Function>() else {
        return Err(js_sys::TypeError::new(&format!("{name} is not a function")).into());
    };
    let arr = js_sys::Array::new_with_length(args.len() as u32);
    for (idx, arg) in args.iter().enumerate() {
        arr.set(idx as u32, arg.clone());
    }
    js_sys::Reflect::apply(func, &JsValue::UNDEFINED, &arr)
}

pub fn invoke(name: &str, args: &[JsValue]) -> JsValue {
    match try_invoke(name, args) {
        Ok(val) => val,
        Err(err) => wasm_bindgen::throw_val(err),
    }
}

pub async fn request(name: &str, args: &[JsValue]) -> Result<JsValue, JsValue> {
    let val = try_invoke(name, args)?;
    let is_thenable = val.is_instance_of::<js_sys::Promise>()
        || (val.is_object()
            && !val.is_null()
            && js_sys::Reflect::get(&val, &JsValue::from_str("then"))
                .map(|then| then.is_function())
                .unwrap_or(false));
    if is_thenable {
        wasm_bindgen_futures::JsFuture::from(js_sys::Promise::resolve(&val)).await
    } else {
        Ok(val)
    }
}

pub fn obj(fields: &[(&str, JsValue)]) -> JsValue {
    let object = js_sys::Object::new();
    for (key, val) in fields {
        let _ = js_sys::Reflect::set(&object, &JsValue::from_str(key), val);
    }
    object.into()
}

pub fn find(name: &str) -> Option<web_sys::Element> {
    crate::dom::document().get_element_by_id(name)
}

pub fn id(name: &str) -> web_sys::Element {
    find(name).unwrap_or_else(|| panic!("missing element #{name}"))
}
