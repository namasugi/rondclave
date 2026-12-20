mod dom_util;
mod launch;
mod liquid;
mod math;
mod raf;
mod search;
mod toolbar_lift;

use dom_util::{
    animate_el, as_opt_f64, doc_hidden, document, element_valid_rect, get_prop, has_animate,
    is_reduced, opt_arg_f64, read_rect, rect_to_js, reduced_media, set_fn, set_prop, window,
};
use js_sys::{Array, Object};
use math::{clamp, frame_css, parse_float_or_zero, EASING};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use web_sys::Element;

fn inset_val(css: &Option<web_sys::CssStyleDeclaration>, key: &str) -> f64 {
    css.as_ref()
        .and_then(|s| s.get_property_value(key).ok())
        .map(|v| parse_float_or_zero(&v))
        .unwrap_or(0.0)
}

#[wasm_bindgen(js_name = createSurface)]
pub fn create_surface() -> JsValue {
    let reduced = reduced_media();
    let obj = Object::new();

    // bounds(container, gap = 8)
    {
        let f = Closure::wrap(
            Box::new(move |container: JsValue, gap_val: JsValue| -> JsValue {
                let gap = opt_arg_f64(&gap_val, 8.0);
                let win = window();
                let viewport = win.as_ref().and_then(|w| w.visual_viewport());
                let css = document()
                    .and_then(|d| d.document_element())
                    .and_then(|el| win.as_ref()?.get_computed_style(&el).ok().flatten());
                let x = viewport
                    .as_ref()
                    .map(|v| v.offset_left())
                    .filter(|&n| n != 0.0 && !n.is_nan())
                    .unwrap_or(0.0);
                let y = viewport
                    .as_ref()
                    .map(|v| v.offset_top())
                    .filter(|&n| n != 0.0 && !n.is_nan())
                    .unwrap_or(0.0);
                let inner_w = win
                    .as_ref()
                    .and_then(|w| w.inner_width().ok())
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.0);
                let inner_h = win
                    .as_ref()
                    .and_then(|w| w.inner_height().ok())
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.0);
                let vw = viewport
                    .as_ref()
                    .map(|v| v.width())
                    .filter(|&n| n != 0.0 && !n.is_nan())
                    .unwrap_or(inner_w);
                let vh = viewport
                    .as_ref()
                    .map(|v| v.height())
                    .filter(|&n| n != 0.0 && !n.is_nan())
                    .unwrap_or(inner_h);

                let c_left = as_opt_f64(&get_prop(&container, "left")).unwrap_or(f64::NEG_INFINITY);
                let c_right = as_opt_f64(&get_prop(&container, "right")).unwrap_or(f64::INFINITY);
                let c_top = as_opt_f64(&get_prop(&container, "top")).unwrap_or(f64::NEG_INFINITY);
                let c_bottom = as_opt_f64(&get_prop(&container, "bottom")).unwrap_or(f64::INFINITY);

                let out = Object::new();
                set_prop(
                    &out,
                    "left",
                    &JsValue::from_f64(c_left.max(x + inset_val(&css, "--panel-safe-left")) + gap),
                );
                set_prop(
                    &out,
                    "right",
                    &JsValue::from_f64(
                        c_right.min(x + vw - inset_val(&css, "--panel-safe-right")) - gap,
                    ),
                );
                set_prop(
                    &out,
                    "top",
                    &JsValue::from_f64(c_top.max(y + inset_val(&css, "--safe-top")) + gap),
                );
                set_prop(
                    &out,
                    "bottom",
                    &JsValue::from_f64(c_bottom.min(y + vh - inset_val(&css, "--bottom")) - gap),
                );
                out.into()
            }) as Box<dyn FnMut(JsValue, JsValue) -> JsValue>,
        );
        set_fn(&obj, "bounds", &f.into_js_value());
    }

    // vertical({top, bottom}, trigger, desired, preferAbove = false)
    {
        let f = Closure::wrap(Box::new(
            move |area: JsValue,
                  trigger: JsValue,
                  desired: f64,
                  prefer_above: JsValue|
                  -> JsValue {
                let top = get_prop(&area, "top").as_f64().unwrap_or(0.0);
                let bottom = get_prop(&area, "bottom").as_f64().unwrap_or(0.0);
                let trig_top = as_opt_f64(&get_prop(&trigger, "top")).unwrap_or(top);
                let trig_bottom = as_opt_f64(&get_prop(&trigger, "bottom")).unwrap_or(bottom);
                let prefer = prefer_above.is_truthy();

                let start = clamp(trig_top, top, bottom);
                let end = clamp(trig_bottom, top, bottom);
                let below = 0.0_f64.max(bottom - start);
                let above = 0.0_f64.max(end - top);
                let up = if prefer {
                    above >= desired || above >= below
                } else {
                    below < desired && above > below
                };
                let out = Object::new();
                set_prop(&out, "above", &JsValue::from_bool(up));
                set_prop(
                    &out,
                    "edge",
                    &JsValue::from_f64(if up { end } else { start }),
                );
                set_prop(
                    &out,
                    "space",
                    &JsValue::from_f64(if up { above } else { below }),
                );
                out.into()
            },
        )
            as Box<dyn FnMut(JsValue, JsValue, f64, JsValue) -> JsValue>);
        set_fn(&obj, "vertical", &f.into_js_value());
    }

    // clamp(value, start, end)
    {
        let f =
            Closure::wrap(
                Box::new(move |value: f64, start: f64, end: f64| clamp(value, start, end))
                    as Box<dyn FnMut(f64, f64, f64) -> f64>,
            );
        set_fn(&obj, "clamp", &f.into_js_value());
    }

    // frame(box, source, across = 0, down = across)
    {
        let f = Closure::wrap(Box::new(
            move |box_val: JsValue,
                  source_val: JsValue,
                  across_val: JsValue,
                  down_val: JsValue|
                  -> JsValue {
                let (Some(b), Some(s)) = (read_rect(&box_val), read_rect(&source_val)) else {
                    return JsValue::UNDEFINED;
                };
                let across = opt_arg_f64(&across_val, 0.0);
                let down = opt_arg_f64(&down_val, across);
                let (translate, scale) = frame_css(b, s, across, down);
                let out = Object::new();
                set_prop(&out, "translate", &JsValue::from_str(&translate));
                set_prop(&out, "scale", &JsValue::from_str(&scale));
                out.into()
            },
        )
            as Box<dyn FnMut(JsValue, JsValue, JsValue, JsValue) -> JsValue>);
        set_fn(&obj, "frame", &f.into_js_value());
    }

    // open(node, source, duration = 220)
    {
        let red = reduced.clone();
        let f = Closure::wrap(Box::new(
            move |node_val: JsValue, source_val: JsValue, duration_val: JsValue| -> JsValue {
                let Some(node) = node_val.dyn_ref::<Element>() else {
                    return JsValue::UNDEFINED;
                };
                if !has_animate(node) || is_reduced(red.as_ref()) || doc_hidden() {
                    return JsValue::UNDEFINED;
                }
                let (Some(b), Some(s)) = (element_valid_rect(node), read_rect(&source_val)) else {
                    return JsValue::UNDEFINED;
                };
                let duration = opt_arg_f64(&duration_val, 220.0);
                let (translate, scale) = frame_css(b, s, 0.0, 0.0);

                let f0 = Object::new();
                set_prop(&f0, "translate", &JsValue::from_str(&translate));
                set_prop(&f0, "scale", &JsValue::from_str(&scale));
                set_prop(&f0, "opacity", &JsValue::from_f64(0.55));
                set_prop(&f0, "transformOrigin", &JsValue::from_str("center"));

                let f1 = Object::new();
                set_prop(&f1, "translate", &JsValue::from_str("0 0"));
                set_prop(&f1, "scale", &JsValue::from_str("1"));
                set_prop(&f1, "opacity", &JsValue::from_f64(1.0));
                set_prop(&f1, "transformOrigin", &JsValue::from_str("center"));

                let frames = Array::new();
                frames.push(&f0);
                frames.push(&f1);

                let opts = Object::new();
                set_prop(&opts, "duration", &JsValue::from_f64(duration));
                set_prop(&opts, "easing", &JsValue::from_str(EASING));
                set_prop(&opts, "fill", &JsValue::from_str("backwards"));

                animate_el(node, &frames, &opts)
            },
        )
            as Box<dyn FnMut(JsValue, JsValue, JsValue) -> JsValue>);
        set_fn(&obj, "open", &f.into_js_value());
    }

    // ink(node)
    {
        let f = Closure::wrap(Box::new(move |node_val: JsValue| -> JsValue {
            let Some(node) = node_val.dyn_ref::<Element>() else {
                return JsValue::UNDEFINED;
            };
            let Some(box_r) = element_valid_rect(node) else {
                return JsValue::UNDEFINED;
            };
            let color = dom_util::computed_color(node);
            let out = Object::new();
            set_prop(&out, "node", node.as_ref());
            set_prop(&out, "box", &rect_to_js(box_r));
            set_prop(&out, "color", &JsValue::from_str(&color));
            out.into()
        }) as Box<dyn FnMut(JsValue) -> JsValue>);
        set_fn(&obj, "ink", &f.into_js_value());
    }

    // launch(layer, panel, button, source, target, opts)
    {
        let red = reduced.clone();
        let f = Closure::wrap(Box::new(
            move |layer: JsValue,
                  panel: JsValue,
                  button: JsValue,
                  source: JsValue,
                  target: JsValue,
                  opts: JsValue| {
                launch::launch(layer, panel, button, source, target, opts, red.clone())
            },
        )
            as Box<
                dyn FnMut(JsValue, JsValue, JsValue, JsValue, JsValue, JsValue) -> JsValue,
            >);
        set_fn(&obj, "launch", &f.into_js_value());
    }

    // returnDrop(layer, panel, mark, home, clip, lift, done)
    {
        let f = Closure::wrap(Box::new(
            move |layer: JsValue,
                  panel: JsValue,
                  mark: JsValue,
                  home: JsValue,
                  clip: JsValue,
                  lift: JsValue,
                  done: JsValue| {
                launch::return_drop(layer, panel, mark, home, clip, lift, done)
            },
        )
            as Box<
                dyn FnMut(JsValue, JsValue, JsValue, JsValue, JsValue, JsValue, JsValue) -> JsValue,
            >);
        set_fn(&obj, "returnDrop", &f.into_js_value());
    }

    // toolbarLift(trigger, painted)
    {
        let f = Closure::wrap(Box::new(move |trigger: JsValue, painted: JsValue| {
            toolbar_lift::toolbar_lift(trigger, painted)
        }) as Box<dyn FnMut(JsValue, JsValue) -> JsValue>);
        set_fn(&obj, "toolbarLift", &f.into_js_value());
    }

    // search(toolbar, tray, trigger, actions)
    {
        let red = reduced;
        let f = Closure::wrap(Box::new(
            move |toolbar: JsValue, tray: JsValue, trigger: JsValue, actions: JsValue| {
                search::search(toolbar, tray, trigger, actions, red.clone())
            },
        )
            as Box<dyn FnMut(JsValue, JsValue, JsValue, JsValue) -> JsValue>);
        set_fn(&obj, "search", &f.into_js_value());
    }

    // carry()
    {
        let f = Closure::wrap(Box::new(|| {}) as Box<dyn FnMut()>);
        set_fn(&obj, "carry", &f.into_js_value());
    }

    // easing
    set_prop(&obj, "easing", &JsValue::from_str(EASING));

    Object::freeze(&obj).into()
}
