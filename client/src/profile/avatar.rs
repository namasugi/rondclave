use crate::profile::{
    avatar_types_has, focus_no_scroll, is_disabled, is_hidden, is_sha256_hex, is_strict_eq,
    listen_with_options, object_url, profiles_map, query_all, release_url, set_disabled,
    set_hidden, swallow_promise,
};
use crate::{dom, runtime};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

struct ImageCandidate {
    url: JsValue,
    data_base64: String,
}

thread_local! {
    static PROFILE_VERSION: Cell<u32> = const { Cell::new(0) };
    static IMAGE_CANDIDATE: RefCell<Option<ImageCandidate>> = const { RefCell::new(None) };
    static EDITING_PROFILE: Cell<bool> = const { Cell::new(false) };
    static AVATAR_MENU_TRIGGER: RefCell<Option<web_sys::Element>> = const { RefCell::new(None) };
    static AVATAR_MENU_FRAME: Cell<i32> = const { Cell::new(0) };
    static AVATAR_MENU_FRAME_CB: RefCell<Option<Closure<dyn FnMut()>>> = const { RefCell::new(None) };
    static AVATAR_OUTSIDE: Cell<bool> = const { Cell::new(false) };
    static AVATAR_TOUCH: RefCell<Option<(f64, f64, bool)>> = const { RefCell::new(None) };
    static AVATAR_ENTRY: RefCell<Option<JsValue>> = const { RefCell::new(None) };
}

fn avatar_menu() -> web_sys::HtmlDialogElement {
    runtime::id("avatar-menu")
        .dyn_into::<web_sys::HtmlDialogElement>()
        .expect("avatar-menu should be dialog")
}

fn avatar_menu_surface() -> web_sys::HtmlElement {
    runtime::id("avatar-menu-surface")
        .dyn_into::<web_sys::HtmlElement>()
        .expect("avatar-menu-surface should be html element")
}

fn avatar_sources() -> web_sys::Element {
    runtime::id("avatar-sources")
}

fn avatar_reset() -> web_sys::Element {
    runtime::id("avatar-reset")
}

fn avatar_inputs() -> Vec<web_sys::HtmlInputElement> {
    ["avatar-photo", "avatar-camera", "avatar-file"]
        .iter()
        .filter_map(|id| {
            runtime::find(id)?
                .dyn_into::<web_sys::HtmlInputElement>()
                .ok()
        })
        .collect()
}

fn avatar_choices() -> Vec<web_sys::HtmlElement> {
    let sources = avatar_sources();
    let Ok(nodes) = sources.query_selector_all("button") else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(nodes.length() as usize);
    for i in 0..nodes.length() {
        if let Some(el) = nodes
            .item(i)
            .and_then(|n| n.dyn_into::<web_sys::HtmlElement>().ok())
        {
            out.push(el);
        }
    }
    out
}

fn profiles_has_me() -> bool {
    let me = runtime::read("me");
    if !me.is_truthy() {
        return false;
    }
    let me_id = dom::get(&me, "id");
    profiles_map().map(|m| m.has(&me_id)).unwrap_or(false)
}

pub(crate) fn has_pending_avatar() -> bool {
    IMAGE_CANDIDATE.with(|c| c.borrow().is_some()) || EDITING_PROFILE.with(|e| e.get())
}

#[wasm_bindgen(js_name = updateProfileForm)]
pub fn update_profile_form() {
    let pending = IMAGE_CANDIDATE.with(|c| c.borrow().is_some());
    set_hidden(&runtime::id("avatar-current"), pending);
    set_hidden(&runtime::id("avatar-preview"), !pending);
    set_hidden(&runtime::id("avatar-save"), !pending);
    set_hidden(&runtime::id("avatar-cancel"), !pending);
    set_hidden(&runtime::id("avatar-clear"), pending || !profiles_has_me());
    let editing = EDITING_PROFILE.with(|e| e.get());
    for btn in query_all("#my-avatar button") {
        set_disabled(&btn, editing);
    }
}

#[wasm_bindgen(js_name = resetProfileForm)]
pub fn reset_profile_form() {
    PROFILE_VERSION.with(|v| v.set(v.get().wrapping_add(1)));
    IMAGE_CANDIDATE.with(|c| {
        if let Some(old) = c.borrow_mut().take() {
            release_url(&old.url);
        }
    });
    EDITING_PROFILE.with(|e| e.set(false));
    close_avatar_menu(JsValue::FALSE);
    for field in avatar_inputs() {
        field.set_value("");
    }
    let _ = runtime::id("avatar-preview").remove_attribute("src");
    runtime::id("avatar-status").set_text_content(Some(""));
    update_profile_form();
}

#[wasm_bindgen(js_name = stageAvatar)]
pub fn stage_avatar(file: JsValue) -> js_sys::Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        stage_avatar_inner(file).await;
        Ok(JsValue::UNDEFINED)
    })
}

async fn canvas_to_png_blob(canvas: &web_sys::HtmlCanvasElement) -> JsValue {
    let canvas = canvas.clone();
    let promise = js_sys::Promise::new(&mut |resolve, _reject| {
        let cb = Closure::once(move |blob: JsValue| {
            let _ = resolve.call1(&JsValue::UNDEFINED, &blob);
        });
        let js_cb = cb.into_js_value();
        let _ = canvas.to_blob_with_type(js_cb.unchecked_ref(), "image/png");
    });
    wasm_bindgen_futures::JsFuture::from(promise)
        .await
        .unwrap_or(JsValue::NULL)
}

async fn stage_avatar_inner(file: JsValue) {
    reset_profile_form();
    if !file.is_truthy() {
        return;
    }
    let file_type = dom::get(&file, "type");
    let file_size = dom::get(&file, "size").as_f64().unwrap_or(0.0);
    if !avatar_types_has(&file_type) || file_size <= 0.0 || file_size > (12 * 1024 * 1024) as f64 {
        runtime::id("avatar-status").set_text_content(Some(&dom::t("profile.avatarInvalid")));
        return;
    }

    let version = PROFILE_VERSION.with(|v| v.get());
    let original = object_url(&file);
    EDITING_PROFILE.with(|e| e.set(true));
    update_profile_form();

    let result = stage_avatar_decode_and_crop(&original, version).await;
    if result.is_err() && PROFILE_VERSION.with(|v| v.get()) == version {
        runtime::id("avatar-status").set_text_content(Some(&dom::t("profile.avatarUnreadable")));
    }

    release_url(&original);
    if PROFILE_VERSION.with(|v| v.get()) == version {
        EDITING_PROFILE.with(|e| e.set(false));
        update_profile_form();
    }
}

async fn stage_avatar_decode_and_crop(original: &JsValue, version: u32) -> Result<(), JsValue> {
    let image = web_sys::HtmlImageElement::new()?;
    if let Some(src) = original.as_string() {
        image.set_src(&src);
    }
    wasm_bindgen_futures::JsFuture::from(image.decode()).await?;
    if PROFILE_VERSION.with(|v| v.get()) != version {
        return Ok(());
    }
    let w = image.natural_width();
    let h = image.natural_height();
    let side = w.min(h);
    if side == 0 || (w as u64) * (h as u64) > 65_000_000 {
        return Err(js_sys::Error::new("dimensions").into());
    }

    let canvas = dom::document()
        .create_element("canvas")?
        .dyn_into::<web_sys::HtmlCanvasElement>()?;

    for limit in [256u32, 160u32] {
        let dim = limit.min(side);
        canvas.set_width(dim);
        canvas.set_height(dim);
        let pen = canvas
            .get_context("2d")?
            .ok_or_else(|| JsValue::from(js_sys::Error::new("canvas")))?
            .dyn_into::<web_sys::CanvasRenderingContext2d>()?;
        dom::set(
            pen.as_ref(),
            "imageSmoothingQuality",
            &JsValue::from_str("high"),
        );
        pen.draw_image_with_html_image_element_and_sw_and_sh_and_dx_and_dy_and_dw_and_dh(
            &image,
            (w - side) as f64 / 2.0,
            (h - side) as f64 / 2.0,
            side as f64,
            side as f64,
            0.0,
            0.0,
            dim as f64,
            dim as f64,
        )?;

        let blob = canvas_to_png_blob(&canvas).await;
        if PROFILE_VERSION.with(|v| v.get()) != version {
            return Ok(());
        }
        let blob_size = dom::get(&blob, "size").as_f64().unwrap_or(0.0);
        if !blob.is_truthy() || blob_size > (128 * 1024) as f64 {
            continue;
        }
        let encoded =
            runtime::request("encodeFile", &[runtime::obj(&[("file", blob.clone())])]).await?;
        if PROFILE_VERSION.with(|v| v.get()) != version {
            return Ok(());
        }
        let data_base64 = dom::get(&encoded, "data_base64")
            .as_string()
            .unwrap_or_default();
        let url = object_url(&blob);
        IMAGE_CANDIDATE.with(|c| {
            *c.borrow_mut() = Some(ImageCandidate {
                url: url.clone(),
                data_base64,
            });
        });
        if let Some(url_str) = url.as_string() {
            let preview = runtime::id("avatar-preview");
            dom::set(preview.as_ref(), "src", &JsValue::from_str(&url_str));
        }
        runtime::id("avatar-status").set_text_content(Some(&dom::t("profile.imagePreview")));
        return Ok(());
    }
    Err(js_sys::Error::new("size").into())
}

#[wasm_bindgen(js_name = saveAvatar)]
pub fn save_avatar(clear_val: JsValue) -> js_sys::Promise {
    let clear = clear_val.is_truthy();
    wasm_bindgen_futures::future_to_promise(async move {
        save_avatar_inner(clear).await;
        Ok(JsValue::UNDEFINED)
    })
}

async fn save_avatar_inner(clear: bool) {
    let me = runtime::read("me");
    let has_candidate = IMAGE_CANDIDATE.with(|c| c.borrow().is_some());
    if EDITING_PROFILE.with(|e| e.get()) || !me.is_truthy() || (!clear && !has_candidate) {
        return;
    }

    let session = runtime::read("sessionVersion");
    let version = PROFILE_VERSION.with(|v| v.get());
    EDITING_PROFILE.with(|e| e.set(true));
    update_profile_form();

    let payload = if clear {
        runtime::obj(&[("clear", JsValue::TRUE)])
    } else {
        let data_base64 = IMAGE_CANDIDATE
            .with(|c| c.borrow().as_ref().map(|cand| cand.data_base64.clone()))
            .unwrap_or_default();
        runtime::obj(&[
            ("mime", JsValue::from_str("image/png")),
            ("data_base64", JsValue::from_str(&data_base64)),
        ])
    };

    let res = runtime::request("api", &[JsValue::from_str("chat_set_avatar"), payload]).await;
    match res {
        Ok(result) => {
            if !is_strict_eq(&session, &runtime::read("sessionVersion")) {
                return;
            }
            let me_id = dom::get(&me, "id");
            let res_id = dom::get(&result, "id");
            let res_ver = dom::get(&result, "avatar_version");
            let ok_ver = if clear {
                res_ver.is_null()
            } else {
                is_sha256_hex(&res_ver)
            };
            if is_strict_eq(&res_id, &me_id) && ok_ver {
                crate::profile::bump_global_counter("rosterGeneration");
                runtime::write("roster", &JsValue::NULL);
                crate::profile::set_profile(me_id, res_ver);
                if PROFILE_VERSION.with(|v| v.get()) == version {
                    reset_profile_form();
                    let mgmt_open = dom::get(&runtime::read("management"), "open").is_truthy();
                    let route = dom::call(&runtime::read("settingsView"), "route", &[]);
                    if mgmt_open && route.as_string().as_deref() == Some("settings") {
                        focus_no_scroll(&runtime::id("avatar-pick"));
                    }
                    let msg_key = if clear {
                        "profile.avatarRemoved"
                    } else {
                        "profile.avatarSaved"
                    };
                    runtime::id("avatar-status").set_text_content(Some(&dom::t(msg_key)));
                }
            } else if PROFILE_VERSION.with(|v| v.get()) == version {
                runtime::id("avatar-status")
                    .set_text_content(Some(&dom::t("profile.avatarUnconfirmed")));
            }
        }
        Err(_) => {
            if is_strict_eq(&session, &runtime::read("sessionVersion"))
                && PROFILE_VERSION.with(|v| v.get()) == version
            {
                runtime::id("avatar-status")
                    .set_text_content(Some(&dom::t("profile.avatarUnconfirmed")));
            }
        }
    }

    if PROFILE_VERSION.with(|v| v.get()) == version {
        EDITING_PROFILE.with(|e| e.set(false));
        update_profile_form();
    }
}

#[wasm_bindgen(js_name = closeAvatarMenu)]
pub fn close_avatar_menu(restore_val: JsValue) {
    let restore = if restore_val.is_undefined() {
        true
    } else {
        restore_val.is_truthy()
    };
    let menu = avatar_menu();
    if !menu.open() {
        return;
    }
    let trigger = AVATAR_MENU_TRIGGER.with(|t| t.borrow_mut().take());
    AVATAR_OUTSIDE.with(|o| o.set(false));
    AVATAR_TOUCH.with(|t| *t.borrow_mut() = None);

    let frame = AVATAR_MENU_FRAME.with(|f| f.replace(0));
    if frame != 0 {
        if let Some(win) = web_sys::window() {
            let _ = win.cancel_animation_frame(frame);
        }
        AVATAR_MENU_FRAME_CB.with(|c| {
            let _ = c.borrow_mut().take();
        });
    }

    AVATAR_ENTRY.with(|e| {
        if let Some(entry) = e.borrow_mut().take() {
            dom::call(&entry, "cancel", &[]);
        }
    });

    if let Some(ref trig) = trigger {
        let _ = trig.set_attribute("aria-expanded", "false");
    }
    menu.close();

    if restore {
        let mgmt_open = dom::get(&runtime::read("management"), "open").is_truthy();
        if let Some(trig) = trigger {
            let rects_len = dom::call(trig.as_ref(), "getClientRects", &[]);
            let has_rects = dom::get(&rects_len, "length").as_f64().unwrap_or(0.0) > 0.0;
            if mgmt_open && !is_disabled(&trig) && has_rects {
                focus_no_scroll(&trig);
            }
        }
    }
}

#[wasm_bindgen(js_name = placeAvatarMenu)]
pub fn place_avatar_menu() {
    let menu = avatar_menu();
    if !menu.open() {
        return;
    }
    let trigger = AVATAR_MENU_TRIGGER.with(|t| t.borrow().clone());
    let Some(trigger) = trigger else {
        return;
    };
    let surface = dom::get(&js_sys::global(), "RondclaveSurface");
    let bounds_fn = dom::get(&surface, "bounds");
    if !bounds_fn.is_function() {
        return;
    }

    let trigger_rect = trigger.get_bounding_client_rect();
    let frame_rect = menu.get_bounding_client_rect();
    let areas = dom::call(&surface, "bounds", &[frame_rect.clone().into()]);
    let menu_surface = avatar_menu_surface();
    let placement = dom::call(
        &surface,
        "vertical",
        &[
            areas.clone(),
            trigger_rect.clone().into(),
            JsValue::from_f64(menu_surface.scroll_height() as f64),
        ],
    );

    let above = dom::get(&placement, "above").is_truthy();
    let edge = dom::get(&placement, "edge").as_f64().unwrap_or(0.0);
    let space = dom::get(&placement, "space").as_f64().unwrap_or(0.0);
    let area_left = dom::get(&areas, "left").as_f64().unwrap_or(0.0);
    let area_right = dom::get(&areas, "right").as_f64().unwrap_or(0.0);
    let max_width: f64 = if is_hidden(&avatar_reset()) {
        194.0
    } else {
        250.0
    };
    let width = max_width.min((area_right - area_left).max(0.0));
    let x = dom::call(
        &surface,
        "clamp",
        &[
            JsValue::from_f64(trigger_rect.left()),
            JsValue::from_f64(area_left),
            JsValue::from_f64(area_right - width),
        ],
    )
    .as_f64()
    .unwrap_or(area_left);

    let style = menu_surface.style();
    let _ = style.set_property("width", &format!("{width}px"));
    let _ = style.set_property("left", &format!("{}px", x - frame_rect.left()));
    if above {
        let _ = style.set_property("top", "auto");
        let _ = style.set_property("bottom", &format!("{}px", frame_rect.bottom() - edge));
    } else {
        let _ = style.set_property("top", &format!("{}px", edge - frame_rect.top()));
        let _ = style.set_property("bottom", "auto");
    }
    let _ = style.set_property("max-height", &format!("{space}px"));
}

#[wasm_bindgen(js_name = followAvatarMenu)]
pub fn follow_avatar_menu() {
    if !avatar_menu().open() || AVATAR_MENU_FRAME.with(|f| f.get()) != 0 {
        return;
    }
    let Some(win) = web_sys::window() else {
        return;
    };
    let cb = Closure::wrap(Box::new(|| {
        AVATAR_MENU_FRAME.with(|f| f.set(0));
        AVATAR_MENU_FRAME_CB.with(|c| {
            let _ = c.borrow_mut().take();
        });
        if !avatar_menu().open() {
            return;
        }
        place_avatar_menu();
        let card = runtime::id("manage-card");
        let get_anims = dom::get(card.as_ref(), "getAnimations");
        if get_anims.is_function() {
            let anims = dom::call(card.as_ref(), "getAnimations", &[]);
            if let Some(arr) = anims.dyn_ref::<js_sys::Array>() {
                let running = (0..arr.length()).any(|i| {
                    dom::get(&arr.get(i), "playState").as_string().as_deref() == Some("running")
                });
                if running {
                    follow_avatar_menu();
                }
            }
        }
    }) as Box<dyn FnMut()>);
    let frame = win
        .request_animation_frame(cb.as_ref().unchecked_ref())
        .unwrap_or(0);
    if frame != 0 {
        AVATAR_MENU_FRAME.with(|f| f.set(frame));
        AVATAR_MENU_FRAME_CB.with(|c| {
            *c.borrow_mut() = Some(cb);
        });
    }
}

#[wasm_bindgen(js_name = focusAvatarChoice)]
pub fn focus_avatar_choice(index: usize) {
    let choices = avatar_choices();
    for (i, choice) in choices.iter().enumerate() {
        choice.set_tab_index(if i == index { 0 } else { -1 });
    }
    if let Some(target) = choices.get(index) {
        focus_no_scroll(target);
    }
}

#[wasm_bindgen(js_name = openAvatarMenu)]
pub fn open_avatar_menu(trigger_val: JsValue, reset_val: JsValue, index_val: JsValue) {
    let reset = reset_val.is_truthy();
    let index = if index_val.is_undefined() {
        0usize
    } else {
        index_val.as_f64().unwrap_or(0.0) as usize
    };
    let Some(trigger) = trigger_val.dyn_into::<web_sys::Element>().ok() else {
        return;
    };
    let me = runtime::read("me");
    let mgmt_open = dom::get(&runtime::read("management"), "open").is_truthy();
    let closing = dom::get(&runtime::read("manageMotion"), "closing").is_truthy();
    let route = dom::call(&runtime::read("settingsView"), "route", &[]);
    let menu = avatar_menu();
    if !me.is_truthy()
        || EDITING_PROFILE.with(|e| e.get())
        || !mgmt_open
        || closing
        || route.as_string().as_deref() != Some("settings")
        || menu.open()
        || is_hidden(&trigger)
        || (reset && !profiles_has_me())
    {
        return;
    }

    let source = trigger.get_bounding_client_rect();
    AVATAR_MENU_TRIGGER.with(|t| *t.borrow_mut() = Some(trigger.clone()));
    let _ = menu.toggle_attribute_with_force("data-reset", reset);
    dom::call(
        &runtime::read("layersView"),
        "setAvatarReset",
        &[JsValue::from_bool(reset)],
    );
    let _ = menu.show_modal();
    let _ = trigger.set_attribute("aria-expanded", "true");
    place_avatar_menu();
    follow_avatar_menu();
    if reset {
        focus_no_scroll(&runtime::id("avatar-reset-cancel"));
    } else {
        focus_avatar_choice(index);
    }
    let surface = dom::get(&js_sys::global(), "RondclaveSurface");
    if dom::get(&surface, "open").is_function() {
        let entry = dom::call(
            &surface,
            "open",
            &[avatar_menu_surface().into(), source.into()],
        );
        AVATAR_ENTRY.with(|e| *e.borrow_mut() = Some(entry));
    }
}

pub(crate) fn init_avatar() {
    let pick = runtime::id("avatar-pick");
    dom::listen(pick.as_ref(), "click", |event| {
        if let Some(target) = event.current_target() {
            open_avatar_menu(target.into(), JsValue::FALSE, JsValue::UNDEFINED);
        }
    });
    dom::listen(pick.as_ref(), "keydown", |event| {
        let Ok(ke) = event.dyn_into::<web_sys::KeyboardEvent>() else {
            return;
        };
        let key = ke.key();
        if key != "ArrowDown" && key != "ArrowUp" {
            return;
        }
        ke.prevent_default();
        let index = if key == "ArrowUp" {
            avatar_choices().len().saturating_sub(1)
        } else {
            0
        };
        if let Some(target) = ke.current_target() {
            open_avatar_menu(
                target.into(),
                JsValue::FALSE,
                JsValue::from_f64(index as f64),
            );
        }
    });

    let clear = runtime::id("avatar-clear");
    dom::listen(clear.as_ref(), "click", |event| {
        if let Some(target) = event.current_target() {
            open_avatar_menu(target.into(), JsValue::TRUE, JsValue::UNDEFINED);
        }
    });

    let cancel = runtime::id("avatar-cancel");
    dom::listen(cancel.as_ref(), "click", |_| {
        reset_profile_form();
        focus_no_scroll(&runtime::id("avatar-pick"));
    });

    let save = runtime::id("avatar-save");
    dom::listen(save.as_ref(), "click", |_| {
        swallow_promise(save_avatar(JsValue::FALSE));
    });

    let reset_cancel = runtime::id("avatar-reset-cancel");
    dom::listen(reset_cancel.as_ref(), "click", |_| {
        close_avatar_menu(JsValue::TRUE);
    });

    let reset_ok = runtime::id("avatar-reset-ok");
    dom::listen(reset_ok.as_ref(), "click", |_| {
        if !avatar_menu().open() || is_hidden(&avatar_reset()) || !profiles_has_me() {
            return;
        }
        close_avatar_menu(JsValue::TRUE);
        swallow_promise(save_avatar(JsValue::TRUE));
    });

    let sources = avatar_sources();
    dom::listen(sources.as_ref(), "keydown", |event| {
        let Ok(ke) = event.dyn_into::<web_sys::KeyboardEvent>() else {
            return;
        };
        if ke.is_composing() {
            return;
        }
        let key = ke.key();
        if key == "Tab" {
            ke.prevent_default();
            close_avatar_menu(JsValue::TRUE);
            return;
        }
        let choices = avatar_choices();
        let n = choices.len() as isize;
        if n == 0 {
            return;
        }
        let active = dom::document().active_element();
        let i = active
            .as_ref()
            .and_then(|a| {
                choices
                    .iter()
                    .position(|c| is_strict_eq(c.as_ref(), a.as_ref()))
            })
            .map(|idx| idx as isize)
            .unwrap_or(-1);
        let next = match key.as_str() {
            "ArrowDown" => (i + 1).rem_euclid(n),
            "ArrowUp" => (i + n - 1).rem_euclid(n),
            "Home" => 0,
            "End" => n - 1,
            _ => return,
        };
        ke.prevent_default();
        focus_avatar_choice(next as usize);
    });

    let menu = avatar_menu();
    dom::listen(menu.as_ref(), "cancel", |event| {
        event.prevent_default();
        event.stop_propagation();
        close_avatar_menu(JsValue::TRUE);
    });

    let menu_el = avatar_menu();
    dom::listen(menu_el.as_ref(), "pointerdown", |event| {
        let is_target = match (event.target(), event.current_target()) {
            (Some(t), Some(c)) => is_strict_eq(t.as_ref(), c.as_ref()),
            _ => false,
        };
        let button = dom::get(event.as_ref(), "button").as_f64().unwrap_or(-1.0);
        AVATAR_OUTSIDE.with(|o| o.set(is_target && button == 0.0));
    });

    let menu_el = avatar_menu();
    dom::listen(menu_el.as_ref(), "click", |event| {
        let is_target = match (event.target(), event.current_target()) {
            (Some(t), Some(c)) => is_strict_eq(t.as_ref(), c.as_ref()),
            _ => false,
        };
        let outside = AVATAR_OUTSIDE.with(|o| o.replace(false)) && is_target;
        if outside {
            close_avatar_menu(JsValue::TRUE);
        }
    });

    let menu_el = avatar_menu();
    listen_with_options(menu_el.as_ref(), "touchstart", true, |event| {
        let is_target = match (event.target(), event.current_target()) {
            (Some(t), Some(c)) => is_strict_eq(t.as_ref(), c.as_ref()),
            _ => false,
        };
        let touches = dom::get(event.as_ref(), "touches");
        let len = dom::get(&touches, "length").as_f64().unwrap_or(0.0);
        let next = if is_target && len == 1.0 {
            let t0 = dom::call(&touches, "item", &[JsValue::from_f64(0.0)]);
            let x = dom::get(&t0, "clientX").as_f64().unwrap_or(0.0);
            let y = dom::get(&t0, "clientY").as_f64().unwrap_or(0.0);
            Some((x, y, false))
        } else {
            None
        };
        AVATAR_TOUCH.with(|t| *t.borrow_mut() = next);
    });

    let menu_el = avatar_menu();
    listen_with_options(menu_el.as_ref(), "touchmove", false, |event| {
        let touches = dom::get(event.as_ref(), "touches");
        let len = dom::get(&touches, "length").as_f64().unwrap_or(0.0);
        if len != 1.0 || !event.cancelable() {
            return;
        }
        let mut prevent = false;
        AVATAR_TOUCH.with(|t| {
            let mut slot = t.borrow_mut();
            if let Some((x0, y0, moved)) = slot.as_mut() {
                let t0 = dom::call(&touches, "item", &[JsValue::from_f64(0.0)]);
                let x = dom::get(&t0, "clientX").as_f64().unwrap_or(0.0);
                let y = dom::get(&t0, "clientY").as_f64().unwrap_or(0.0);
                if (x - *x0).hypot(y - *y0) > 12.0 {
                    *moved = true;
                    prevent = true;
                }
            }
        });
        if prevent {
            event.prevent_default();
        }
    });

    let menu_el = avatar_menu();
    listen_with_options(menu_el.as_ref(), "touchend", false, |event| {
        let touches = dom::get(event.as_ref(), "touches");
        let len = dom::get(&touches, "length").as_f64().unwrap_or(0.0);
        let moved =
            AVATAR_TOUCH.with(|t| t.borrow_mut().take().map(|(_, _, m)| m).unwrap_or(false));
        if moved && len == 0.0 && event.cancelable() {
            event.prevent_default();
            close_avatar_menu(JsValue::TRUE);
        }
    });

    let menu_el = avatar_menu();
    dom::listen(menu_el.as_ref(), "touchcancel", |_| {
        AVATAR_TOUCH.with(|t| *t.borrow_mut() = None);
    });

    if let Some(win) = web_sys::window() {
        dom::listen(win.as_ref(), "resize", |_| follow_avatar_menu());
        if let Some(vv) = win.visual_viewport() {
            dom::listen(vv.as_ref(), "resize", |_| follow_avatar_menu());
            dom::listen(vv.as_ref(), "scroll", |_| follow_avatar_menu());
        }
    }

    let choices = avatar_choices();
    let inputs = avatar_inputs();
    for (i, field) in inputs.into_iter().enumerate() {
        let Some(choice) = choices.get(i).cloned() else {
            continue;
        };
        let start: Rc<RefCell<Option<(JsValue, u32)>>> = Rc::new(RefCell::new(None));

        {
            let start = start.clone();
            let field = field.clone();
            dom::listen(choice.as_ref(), "click", move |_| {
                let mgmt_open = dom::get(&runtime::read("management"), "open").is_truthy();
                if !avatar_menu().open()
                    || is_hidden(&avatar_sources())
                    || !runtime::read("me").is_truthy()
                    || EDITING_PROFILE.with(|e| e.get())
                    || !mgmt_open
                {
                    return;
                }
                *start.borrow_mut() = Some((
                    runtime::read("sessionVersion"),
                    PROFILE_VERSION.with(|v| v.get()),
                ));
                close_avatar_menu(JsValue::TRUE);
                // Native capture/selection must stay in this button's user gesture.
                field.click();
            });
        }
        {
            let start = start.clone();
            let field_clone = field.clone();
            dom::listen(field.as_ref(), "change", move |_| {
                let file = field_clone
                    .files()
                    .and_then(|files| files.get(0))
                    .map(JsValue::from)
                    .unwrap_or(JsValue::UNDEFINED);
                field_clone.set_value("");
                let scope = start.borrow_mut().take();
                if let Some((session, profile_ver)) = scope {
                    let mgmt_open = dom::get(&runtime::read("management"), "open").is_truthy();
                    let route = dom::call(&runtime::read("settingsView"), "route", &[]);
                    if file.is_truthy()
                        && is_strict_eq(&session, &runtime::read("sessionVersion"))
                        && profile_ver == PROFILE_VERSION.with(|v| v.get())
                        && mgmt_open
                        && route.as_string().as_deref() == Some("settings")
                    {
                        swallow_promise(stage_avatar(file));
                    }
                }
            });
        }
        {
            let start = start.clone();
            dom::listen(field.as_ref(), "cancel", move |_| {
                *start.borrow_mut() = None;
            });
        }
    }
}
