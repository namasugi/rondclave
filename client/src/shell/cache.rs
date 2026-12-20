use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

use crate::dom;
use crate::runtime;

const ERROR_KEYS: &[(&str, &str)] = &[
    ("UNAUTHORIZED", "error.unauthorized"),
    ("REAUTH_REQUIRED", "error.reauthRequired"),
    ("PASSKEY_SAVING", "security.savingPasskey"),
    ("STORAGE_FULL", "error.storageFull"),
    ("FORBIDDEN", "error.forbidden"),
    ("RATE_LIMITED", "error.rateLimited"),
    ("INVALID_INPUT", "error.invalidInput"),
    ("TOO_LONG", "error.tooLong"),
    ("UPLOAD_EXPIRED", "error.uploadExpired"),
    ("CONFLICT", "error.conflict"),
    ("NOT_FOUND", "error.notFound"),
    ("UNAVAILABLE", "error.unavailable"),
];

pub(crate) fn is_hex_64(value: &JsValue) -> bool {
    let Some(s) = value.as_string() else {
        return false;
    };
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn require_me() -> Result<JsValue, JsValue> {
    let me = runtime::read("me");
    if me.is_null() || me.is_undefined() {
        return Err(js_sys::TypeError::new("Cannot read properties of null (me)").into());
    }
    Ok(me)
}

fn js_number(value: &JsValue) -> Result<f64, JsValue> {
    if let Some(n) = value.as_f64() {
        return Ok(n);
    }
    if value.is_undefined() {
        return Ok(f64::NAN);
    }
    if value.is_null() {
        return Ok(0.0);
    }
    if let Some(b) = value.as_bool() {
        return Ok(if b { 1.0 } else { 0.0 });
    }
    let number_fn = js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str("Number"))?
        .dyn_into::<js_sys::Function>()
        .map_err(|_| js_sys::TypeError::new("Number is not a function"))?;
    let coerced = number_fn.call1(&JsValue::UNDEFINED, value)?;
    coerced
        .as_f64()
        .ok_or_else(|| js_sys::TypeError::new("Number() did not return a number").into())
}

fn as_map(val: &JsValue, name: &str) -> Result<js_sys::Map, JsValue> {
    val.clone()
        .dyn_into::<js_sys::Map>()
        .map_err(|_| js_sys::TypeError::new(&format!("{name} is not a Map")).into())
}

#[wasm_bindgen(js_name = "getShellErrors")]
pub fn get_shell_errors() -> JsValue {
    let obj = js_sys::Object::new();
    for &(code, key) in ERROR_KEYS {
        let _ = js_sys::Reflect::set(
            obj.as_ref(),
            &JsValue::from_str(code),
            &JsValue::from_str(key),
        );
    }
    obj.into()
}

#[wasm_bindgen(js_name = "dropCache")]
pub fn drop_cache() {
    let epoch = runtime::read("cacheEpoch").as_f64().unwrap_or(0.0);
    runtime::write("cacheEpoch", &JsValue::from_f64(epoch + 1.0));
    for name in ["pageCache", "thumbCache", "fullFileCache"] {
        let cache = runtime::read(name);
        if let Some(map) = cache.dyn_ref::<js_sys::Map>() {
            map.clear();
        }
    }
}

#[wasm_bindgen(js_name = "viewer")]
pub fn viewer() -> Result<JsValue, JsValue> {
    let me = require_me()?;
    Ok(runtime::obj(&[
        ("id", dom::get(&me, "id")),
        ("role", dom::get(&me, "role")),
        ("generation", dom::get(&me, "generation")),
    ]))
}

#[wasm_bindgen(js_name = "rememberPrivate")]
pub fn remember_private(
    cache: JsValue,
    key: JsValue,
    value: JsValue,
    size: JsValue,
    budget: JsValue,
    max_entries: JsValue,
) -> Result<(), JsValue> {
    let map = as_map(&cache, "cache")?;
    let budget_num = js_number(&budget)?;
    let max_num = if max_entries.is_undefined() {
        64.0
    } else {
        js_number(&max_entries)?
    };

    map.delete(&key);
    let entry = js_sys::Object::new();
    if value.is_object() && !value.is_null() {
        let _ = js_sys::Object::assign(&entry, value.unchecked_ref());
    }
    dom::set(entry.as_ref(), "size", &size);
    map.set(&key, entry.as_ref());

    let mut used = 0.0;
    let iter = map.values();
    loop {
        let step = iter.next()?;
        if step.done() {
            break;
        }
        let item = step.value();
        let item_size = js_number(&dom::get(&item, "size"))?;
        used += item_size;
    }

    while used > budget_num || (map.size() as f64) > max_num {
        let step = map.keys().next()?;
        if step.done() {
            break;
        }
        let oldest = step.value();
        let oldest_item = map.get(&oldest);
        let oldest_size = js_number(&dom::get(&oldest_item, "size"))?;
        used -= oldest_size;
        map.delete(&oldest);
    }
    Ok(())
}

#[wasm_bindgen(js_name = "readPage")]
pub fn read_page(args: JsValue) -> js_sys::Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let scope = viewer()?;
        let key_arr = js_sys::Array::new_with_length(4);
        key_arr.set(0, dom::get(&scope, "id"));
        key_arr.set(1, dom::get(&scope, "role"));
        key_arr.set(2, dom::get(&scope, "generation"));
        key_arr.set(3, args.clone());
        let key_str = js_sys::JSON::stringify(key_arr.as_ref())?;
        let key: JsValue = key_str.into();

        let page_cache = as_map(&runtime::read("pageCache"), "pageCache")?;
        let saved = page_cache.get(&key);
        let epoch = runtime::read("cacheEpoch").as_f64().unwrap_or(0.0);

        let payload = js_sys::Object::new();
        if args.is_object() && !args.is_null() {
            let _ = js_sys::Object::assign(&payload, args.unchecked_ref());
        }
        let cache_obj = js_sys::Object::new();
        let _ = js_sys::Object::assign(&cache_obj, scope.unchecked_ref());
        let saved_rev = if saved.is_null() || saved.is_undefined() {
            JsValue::UNDEFINED
        } else {
            dom::get(&saved, "revision")
        };
        dom::set(cache_obj.as_ref(), "revision", &saved_rev);
        dom::set(payload.as_ref(), "cache", cache_obj.as_ref());

        let result =
            runtime::request("api", &[JsValue::from_str("chat_read"), payload.into()]).await?;

        if epoch != runtime::read("cacheEpoch").as_f64().unwrap_or(0.0) {
            return Err(js_sys::Error::new("expired").into());
        }

        if dom::get(&result, "not_modified") == JsValue::TRUE {
            if saved.is_null()
                || saved.is_undefined()
                || dom::get(&saved, "revision") != dom::get(&result, "revision")
            {
                return Err(js_sys::Error::new("revision").into());
            }
            page_cache.delete(&key);
            page_cache.set(&key, &saved);
            let saved_text = dom::get(&saved, "text")
                .as_string()
                .ok_or_else(|| js_sys::Error::new("revision"))?;
            return js_sys::JSON::parse(&saved_text);
        }

        runtime::try_invoke(
            "validatePage",
            &[
                result.clone(),
                dom::get(&args, "room_id"),
                dom::get(&args, "after_seq"),
                dom::get(&args, "before_seq"),
            ],
        )?;

        let revision = dom::get(&result, "revision");
        if is_hex_64(&revision) {
            let text_js = js_sys::JSON::stringify(&result)?;
            let size = (text_js.length() as f64) * 2.0;
            let seqs = js_sys::Array::new();
            let messages = dom::get(&result, "messages");
            if js_sys::Array::is_array(&messages) {
                let arr = messages.unchecked_into::<js_sys::Array>();
                for i in 0..arr.length() {
                    let msg = arr.get(i);
                    if dom::get(&msg, "kind").as_string().as_deref() == Some("text") {
                        seqs.push(&dom::get(&msg, "seq"));
                        let reference = dom::get(&msg, "reference");
                        let ref_seq = if reference.is_null() || reference.is_undefined() {
                            JsValue::UNDEFINED
                        } else {
                            dom::get(&reference, "seq")
                        };
                        seqs.push(&ref_seq);
                    }
                }
            }
            let entry = runtime::obj(&[
                ("text", text_js.into()),
                ("seqs", seqs.into()),
                ("revision", revision),
            ]);
            remember_private(
                page_cache.into(),
                key,
                entry,
                JsValue::from_f64(size),
                JsValue::from_f64((2 * 1024 * 1024) as f64),
                JsValue::from_f64(64.0),
            )?;
        }
        Ok(result)
    })
}
