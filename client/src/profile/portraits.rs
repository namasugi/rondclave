use crate::profile::{
    avatar_types_has, el, is_sha256_hex, is_strict_eq, object_url, profiles_map, query_all,
    release_url,
};
use crate::{dom, runtime};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

type ObserverCb = Closure<dyn FnMut(js_sys::Array)>;

thread_local! {
    static PROFILE_FRAME: Cell<i32> = const { Cell::new(0) };
    static PROFILE_FRAME_CB: RefCell<Option<Closure<dyn FnMut()>>> = const { RefCell::new(None) };
    static OBSERVER_CB: RefCell<Option<ObserverCb>> = const { RefCell::new(None) };
}

#[wasm_bindgen(js_name = drawPortrait)]
pub fn draw_portrait(node: JsValue, profile: JsValue) {
    let Some(element) = node.dyn_ref::<web_sys::Element>() else {
        return;
    };
    let previous = element.query_selector("img").ok().flatten();
    let profile_url = dom::get(&profile, "url");
    let prev_src = previous
        .as_ref()
        .map(|el| dom::get(el.as_ref(), "src"))
        .unwrap_or(JsValue::UNDEFINED);

    if is_strict_eq(&prev_src, &profile_url) {
        return;
    }
    if let Some(prev) = previous {
        prev.remove();
    }
    if !profile_url.is_truthy() {
        return;
    }
    let image = el("img", "profile-image");
    if let Ok(img) = image.clone().dyn_into::<web_sys::HtmlImageElement>() {
        img.set_alt("");
        let img_ref = img.clone();
        dom::listen(img.as_ref(), "error", move |_| {
            img_ref.remove();
        });
        if let Some(url) = profile_url.as_string() {
            img.set_src(&url);
        }
        let _ = element.append_child(&img);
    }
}

#[wasm_bindgen(js_name = invalidateProfile)]
pub fn invalidate_profile(id: JsValue) {
    let Some(profiles) = profiles_map() else {
        return;
    };
    let old = profiles.get(&id);
    if !old.is_truthy() {
        return;
    }
    release_url(&dom::get(&old, "url"));
    profiles.delete(&id);
    let target_id = id.as_string();
    for node in query_all(".avatar[data-avatar-id]") {
        if node.get_attribute("data-avatar-id") == target_id && target_id.is_some() {
            draw_portrait(node.into(), JsValue::UNDEFINED);
        }
    }
}

#[wasm_bindgen(js_name = setProfile)]
pub fn set_profile(id: JsValue, version: JsValue) {
    let Some(profiles) = profiles_map() else {
        return;
    };
    let existing = profiles.get(&id);
    let current_ver = {
        let v = dom::get(&existing, "version");
        if v.is_undefined() || v.is_null() {
            JsValue::NULL
        } else {
            v
        }
    };
    if is_strict_eq(&current_ver, &version) {
        return;
    }
    invalidate_profile(id.clone());
    if is_sha256_hex(&version) {
        profiles.set(&id, &runtime::obj(&[("version", version)]));
    }
    schedule_profiles();
    let me = runtime::read("me");
    if is_strict_eq(&id, &dom::get(&me, "id")) {
        crate::profile::update_profile_form();
    }
}

#[wasm_bindgen(js_name = syncProfiles)]
pub fn sync_profiles(list: JsValue) {
    let Some(profiles) = profiles_map() else {
        return;
    };
    let mut current_ids = HashSet::new();
    let mut items = Vec::new();
    if let Ok(Some(iter)) = js_sys::try_iter(&list) {
        for p in iter.flatten() {
            let id = dom::get(&p, "id");
            if let Some(s) = id.as_string() {
                current_ids.insert(s);
            }
            items.push(p);
        }
    }
    let mut stale_ids = Vec::new();
    profiles.for_each(&mut |_, key| {
        let keep = key
            .as_string()
            .map(|s| current_ids.contains(&s))
            .unwrap_or(false);
        if !keep {
            stale_ids.push(key);
        }
    });
    for id in stale_ids {
        invalidate_profile(id);
    }
    for p in items {
        let id = dom::get(&p, "id");
        let raw_ver = dom::get(&p, "avatar_version");
        let ver = if raw_ver.is_undefined() || raw_ver.is_null() {
            JsValue::NULL
        } else {
            raw_ver
        };
        set_profile(id, ver);
    }
    crate::profile::update_profile_form();
}

#[wasm_bindgen(js_name = loadPortrait)]
pub fn load_portrait(node: JsValue) -> js_sys::Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        load_portrait_inner(node).await;
        Ok(JsValue::UNDEFINED)
    })
}

async fn load_portrait_inner(node: JsValue) {
    let Some(element) = node.dyn_ref::<web_sys::Element>() else {
        return;
    };
    let Some(id_str) = element.get_attribute("data-avatar-id") else {
        return;
    };
    let id = JsValue::from_str(&id_str);
    let Some(profiles) = profiles_map() else {
        return;
    };
    let profile = profiles.get(&id);
    if !profile.is_truthy() || dom::get(&profile, "url").is_truthy() {
        draw_portrait(node, profile);
        return;
    }
    if dom::get(&profile, "loading").is_truthy() {
        return;
    }
    dom::set(&profile, "loading", &JsValue::TRUE);

    let result = fetch_and_apply_portrait(&id, &id_str, &profile, &profiles).await;
    let _ = result;
    dom::set(&profile, "loading", &JsValue::FALSE);
}

async fn fetch_and_apply_portrait(
    id: &JsValue,
    id_str: &str,
    profile: &JsValue,
    profiles: &js_sys::Map,
) -> Result<(), JsValue> {
    let image = runtime::request(
        "api",
        &[
            JsValue::from_str("chat_avatar"),
            runtime::obj(&[("id", id.clone())]),
        ],
    )
    .await?;

    let latest = profiles.get(id);
    if !js_sys::Object::is(profile, &latest) {
        return Ok(());
    }
    let img_id = dom::get(&image, "id");
    let img_ver = dom::get(&image, "avatar_version");
    let profile_ver = dom::get(profile, "version");
    let mime = dom::get(&image, "mime");
    let data_b64 = dom::get(&image, "data_base64");
    let Some(b64_str) = data_b64.as_string() else {
        return Ok(());
    };
    if !is_strict_eq(&img_id, id)
        || !is_strict_eq(&img_ver, &profile_ver)
        || !avatar_types_has(&mime)
        || b64_str.len() > 175000
    {
        return Ok(());
    }

    let window = web_sys::window().ok_or(JsValue::UNDEFINED)?;
    let binary = window.atob(&b64_str)?;
    let bytes: Vec<u8> = binary.encode_utf16().map(|c| c as u8).collect();
    if bytes.is_empty() || bytes.len() > 128 * 1024 {
        return Ok(());
    }
    let u8_arr = js_sys::Uint8Array::from(bytes.as_slice());
    let parts = js_sys::Array::of1(u8_arr.as_ref());
    let bag = web_sys::BlobPropertyBag::new();
    if let Some(mime_str) = mime.as_string() {
        bag.set_type(&mime_str);
    }
    let blob = web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &bag)?;
    let url = object_url(blob.as_ref());
    dom::set(profile, "url", &url);

    for target in query_all(".avatar[data-avatar-id]") {
        if target.get_attribute("data-avatar-id").as_deref() == Some(id_str) {
            draw_portrait(target.into(), profile.clone());
        }
    }
    Ok(())
}

#[wasm_bindgen(js_name = createVisiblePortraits)]
pub fn create_visible_portraits() -> JsValue {
    let cb = Closure::wrap(Box::new(|entries: js_sys::Array| {
        for i in 0..entries.length() {
            let entry = entries.get(i);
            if let Ok(io_entry) = entry.dyn_into::<web_sys::IntersectionObserverEntry>() {
                let target = io_entry.target();
                if io_entry.is_intersecting() && target.is_connected() {
                    let target_val: JsValue = target.into();
                    wasm_bindgen_futures::spawn_local(async move {
                        load_portrait_inner(target_val).await;
                    });
                }
            }
        }
    }) as Box<dyn FnMut(js_sys::Array)>);
    let observer = web_sys::IntersectionObserver::new(cb.as_ref().unchecked_ref())
        .expect("IntersectionObserver should construct");
    OBSERVER_CB.with(|cell| {
        *cell.borrow_mut() = Some(cb);
    });
    observer.into()
}

#[wasm_bindgen(js_name = scheduleProfiles)]
pub fn schedule_profiles() {
    if PROFILE_FRAME.with(|f| f.get()) != 0 {
        return;
    }
    let Some(window) = web_sys::window() else {
        return;
    };
    let cb = Closure::wrap(Box::new(|| {
        PROFILE_FRAME.with(|f| f.set(0));
        PROFILE_FRAME_CB.with(|c| {
            let _ = c.borrow_mut().take();
        });
        let observer = runtime::read("visiblePortraits");
        dom::call(&observer, "disconnect", &[]);
        if !runtime::read("me").is_truthy() {
            return;
        }
        for node in query_all(".avatar[data-avatar-id]") {
            dom::call(&observer, "observe", &[node.into()]);
        }
    }) as Box<dyn FnMut()>);
    let frame = window
        .request_animation_frame(cb.as_ref().unchecked_ref())
        .unwrap_or(0);
    if frame != 0 {
        PROFILE_FRAME.with(|f| f.set(frame));
        PROFILE_FRAME_CB.with(|c| {
            *c.borrow_mut() = Some(cb);
        });
    }
}
