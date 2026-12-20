use wasm_bindgen::JsCast;
use wasm_bindgen::JsValue;
use wasm_bindgen_futures::JsFuture;
use web_sys::{Element, HtmlElement};

use crate::{dom, runtime};

use super::{inner_size, is_standalone, with_state};

fn js_integer(n: f64) -> JsValue {
    if n.is_finite() {
        JsValue::from_f64(js_sys::Math::round(n))
    } else {
        JsValue::NULL
    }
}

fn integer_opt(n: f64) -> Option<f64> {
    n.is_finite().then(|| js_sys::Math::round(n))
}

fn layout_bottom(node: &Element) -> f64 {
    let Some(html) = node.dyn_ref::<HtmlElement>() else {
        return 0.0;
    };
    let mut y = html.offset_height() as f64;
    let mut current = Some(node.clone());
    while let Some(el) = current {
        let Some(cur_html) = el.dyn_ref::<HtmlElement>() else {
            break;
        };
        y += cur_html.offset_top() as f64;
        current = cur_html.offset_parent();
    }
    y
}

fn is_hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn management_is_open() -> bool {
    dom::get(&runtime::read("management"), "open").is_truthy()
}

fn js_pair(a: JsValue, b: JsValue) -> JsValue {
    let arr = js_sys::Array::new_with_length(2);
    arr.set(0, a);
    arr.set(1, b);
    arr.into()
}

fn js_triple(a: JsValue, b: JsValue, c: JsValue) -> JsValue {
    let arr = js_sys::Array::new_with_length(3);
    arr.set(0, a);
    arr.set(1, b);
    arr.set(2, c);
    arr.into()
}

async fn write_clipboard(text: &str) -> Result<(), JsValue> {
    let nav = super::window().navigator();
    let clipboard = dom::get(nav.as_ref(), "clipboard");
    if clipboard.is_null() || clipboard.is_undefined() {
        return Err(JsValue::from_str("clipboard unavailable"));
    }
    let write_fn = dom::get(&clipboard, "writeText")
        .dyn_into::<js_sys::Function>()
        .map_err(|_| JsValue::from_str("clipboard.writeText unavailable"))?;
    let args = js_sys::Array::of1(&JsValue::from_str(text));
    let ret = js_sys::Reflect::apply(&write_fn, &clipboard, &args)?;
    let promise: js_sys::Promise = ret.dyn_into()?;
    JsFuture::from(promise).await?;
    Ok(())
}

pub(super) async fn copy_layout_check() {
    if !runtime::invoke("isOwner", &[]).is_truthy() {
        return;
    }
    let output = runtime::id("layout-check-result");
    let fallback = runtime::id("layout-check-text");
    let doc = dom::document();
    let Some(body) = doc.body() else {
        return;
    };
    let Ok(probe) = doc.create_element("div") else {
        return;
    };
    if let Some(probe_html) = probe.dyn_ref::<HtmlElement>() {
        probe_html.style().set_css_text(
            "position:fixed;inset:0;visibility:hidden;pointer-events:none;\
padding:env(safe-area-inset-top,0px) 0 env(safe-area-inset-bottom,0px)",
        );
    }
    let _ = body.append_child(&probe);

    let win = super::window();
    let css = win.get_computed_style(&probe).ok().flatten();
    let safe_top = css
        .as_ref()
        .and_then(|c| c.get_property_value("padding-top").ok())
        .map(|v| js_sys::parse_float(&v))
        .unwrap_or(f64::NAN);
    let safe_bottom = css
        .as_ref()
        .and_then(|c| c.get_property_value("padding-bottom").ok())
        .map(|v| js_sys::parse_float(&v))
        .unwrap_or(f64::NAN);

    let app = runtime::id("app");
    let room = runtime::id("room");
    let composer = runtime::id("composer");
    let line = composer.query_selector(".write-line").ok().flatten();
    let room_shown = !room.dyn_ref::<HtmlElement>().is_some_and(|el| el.hidden())
        && !composer
            .dyn_ref::<HtmlElement>()
            .is_some_and(|el| el.hidden());

    let release = runtime::read("runningAppRelease");
    let build_str = dom::get(&release, "build").as_string().unwrap_or_default();
    let build_val = if is_hex64(&build_str) {
        JsValue::from_str(&build_str[..12])
    } else {
        JsValue::NULL
    };

    let (standalone, root_client_h, root_typing, visual_val) = with_state(|s| {
        let st = is_standalone(s.installed.as_ref(), &s.window);
        let client_h = s.root.client_height() as f64;
        let typing = s.root.has_attribute("data-typing");
        let vis = s.viewport.as_ref().map(|vp| {
            let scale = integer_opt(vp.scale() * 100.0).unwrap_or(0.0) / 100.0;
            js_triple(
                js_integer(vp.height()),
                js_integer(vp.offset_top()),
                JsValue::from_f64(scale),
            )
        });
        (st, client_h, typing, vis.unwrap_or(JsValue::NULL))
    });

    let launch = if standalone { "home" } else { "browser" };
    let screen = win.screen().ok();
    let screen_w = screen
        .as_ref()
        .and_then(|s| s.width().ok())
        .map(|w| w as f64)
        .unwrap_or(f64::NAN);
    let screen_h = screen
        .as_ref()
        .and_then(|s| s.height().ok())
        .map(|h| h as f64)
        .unwrap_or(f64::NAN);
    let dpr = integer_opt(win.device_pixel_ratio() * 100.0).unwrap_or(0.0) / 100.0;
    let (inner_w, inner_h) = inner_size(&win);
    let fixed_h = probe
        .dyn_ref::<HtmlElement>()
        .map(|el| el.offset_height() as f64)
        .unwrap_or(f64::NAN);
    let app_top = app
        .dyn_ref::<HtmlElement>()
        .map(|el| el.offset_top() as f64)
        .unwrap_or(f64::NAN);
    let app_h = app
        .dyn_ref::<HtmlElement>()
        .map(|el| el.offset_height() as f64)
        .unwrap_or(f64::NAN);
    let scroll_y = win.scroll_y().unwrap_or(f64::NAN);

    let composer_val = if room_shown {
        if let Some(line_el) = line.as_ref() {
            let line_bottom = layout_bottom(line_el);
            let comp_pad = win
                .get_computed_style(&composer)
                .ok()
                .flatten()
                .and_then(|c| c.get_property_value("padding-bottom").ok())
                .map(|v| js_sys::parse_float(&v))
                .unwrap_or(f64::NAN);
            js_triple(
                js_integer(layout_bottom(&app) - line_bottom),
                js_integer(layout_bottom(&room) - line_bottom),
                js_integer(comp_pad),
            )
        } else {
            JsValue::NULL
        }
    } else {
        JsValue::NULL
    };

    let sizes = js_sys::Object::new();
    dom::set(sizes.as_ref(), "build", &build_val);
    dom::set(sizes.as_ref(), "launch", &JsValue::from_str(launch));
    dom::set(
        sizes.as_ref(),
        "screen",
        &js_pair(js_integer(screen_w), js_integer(screen_h)),
    );
    dom::set(sizes.as_ref(), "dpr", &JsValue::from_f64(dpr));
    dom::set(
        sizes.as_ref(),
        "inner",
        &js_pair(js_integer(inner_w), js_integer(inner_h)),
    );
    dom::set(sizes.as_ref(), "client", &js_integer(root_client_h));
    dom::set(sizes.as_ref(), "visual", &visual_val);
    dom::set(
        sizes.as_ref(),
        "safe",
        &js_pair(js_integer(safe_top), js_integer(safe_bottom)),
    );
    dom::set(sizes.as_ref(), "fixed", &js_integer(fixed_h));
    dom::set(
        sizes.as_ref(),
        "app",
        &js_pair(js_integer(app_top), js_integer(app_h)),
    );
    dom::set(sizes.as_ref(), "scrollY", &js_integer(scroll_y));
    dom::set(sizes.as_ref(), "typing", &JsValue::from_bool(root_typing));
    dom::set(sizes.as_ref(), "composer", &composer_val);

    probe.remove();

    let json = js_sys::JSON::stringify(sizes.as_ref())
        .ok()
        .and_then(|s| s.as_string())
        .unwrap_or_else(|| "{}".to_string());
    let report = format!("Rondclave layout v1 {json}");

    if let Some(fb_html) = fallback.dyn_ref::<HtmlElement>() {
        fb_html.set_hidden(true);
    }
    fallback.set_text_content(Some(""));

    match write_clipboard(&report).await {
        Ok(()) => {
            if management_is_open() {
                let copied = dom::t("common.copied");
                output.set_text_content(Some(&copied));
            }
        }
        Err(_) => {
            if !management_is_open() {
                return;
            }
            let manual = dom::t("release.copyDiagnosticManually");
            output.set_text_content(Some(&manual));
            fallback.set_text_content(Some(&report));
            if let Some(fb_html) = fallback.dyn_ref::<HtmlElement>() {
                fb_html.set_hidden(false);
            }
        }
    }
}

pub(super) fn clear_layout_check() {
    let result = runtime::id("layout-check-result");
    let text = runtime::id("layout-check-text");
    text.set_text_content(Some(""));
    result.set_text_content(Some(""));
    if let Some(text_html) = text.dyn_ref::<HtmlElement>() {
        text_html.set_hidden(true);
    }
}
