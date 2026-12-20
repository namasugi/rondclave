use wasm_bindgen::prelude::*;

const SVG_NS: &str = "http://www.w3.org/2000/svg";

const CONFIRM_STROKES: &[&str] = &[
    "M3.3 11.5c.8-.8 1.8-.4 2.3.2 1.7 1.6 3.1 3.3 4.4 5 3.2-4.5 7-8.2 10.4-11.3.9-.7 2 .4 1.2 1.3-3.4 3.6-7.6 8.2-10.6 12.6-.4.6-1.1.8-1.7.2-2.1-2.2-3.6-4.6-5.9-6.4-.6-.5-.5-1.2-.1-1.6Z",
];

const TYPE_STROKES: &[&str] = &[
    "M7.5 2.8c2.7-.3 4.9 1.5 5 4.2.1 2.7-2 4.7-4.4 4.9-2.9.3-5.2-1.3-5.2-4.2 0-2.6 1.9-4.6 4.6-4.9Zm.1 1.8C6 4.8 4.7 6 4.7 7.6c0 1.7 1.4 2.6 3.2 2.5 1.5-.1 2.9-1.4 2.9-3 0-1.6-1.4-2.7-3.2-2.5Z",
    "M17.1 11.3c.5-.4 1-.4 1.4.1l4.1 4.8c.4.5.3 1-.2 1.4l-4.7 4.1c-.5.4-1 .4-1.4-.1l-4-4.6c-.4-.5-.3-.9.2-1.4l4.6-4.3Zm.5 2.1-3.5 3 3 3.4 3.5-3-3-3.4Z",
    "M15.1 4.4c2.8.1 5.2 1.9 5.9 4.3.3.9-1.2 1.4-1.6.6-.9-1.8-2.2-2.9-4.3-3.4-.9-.2-.9-1.6 0-1.5ZM3.6 14.5c.4 2 1.8 3.2 4.3 3.7 1 .2.8 1.7-.1 1.6-3.1-.3-5.1-2-5.8-4.9-.2-.9 1.4-1.4 1.6-.4Z",
];

const PASSKEY_ADD_STROKES: &[&str] = &[
    "M10.2 3.2c3.4 0 6 2.4 5.8 5.8-.2 3.4-3 5.7-6.1 5.5l-1.2-.2-1 1.1.1 1.8-2.2.4.1 2.2-3 .8c-.7.2-1.3-.2-1.3-.9l.2-3.6L6 12c-1-1.1-1.5-2.3-1.4-3.8.1-2.9 2.5-4.9 5.6-5Zm-.2 1.9c-2 .1-3.5 1.4-3.5 3.2 0 1.4.5 2.4 1.5 3.4l-4.6 5.2-.1 1.4.7-.2-.1-1.9 2.2-.5v-1.3l2.1-2.3c.7.4 1.3.6 2 .6 2.1.1 3.7-1.5 3.8-3.7.2-2.2-1.5-4-4-3.9Z",
    "M11.1 6.8c.9.2 1.2 1.2.7 1.9-.5.7-1.8.6-2.1-.1-.4-.9.5-2 1.4-1.8Z",
    "M18.4 12.7c.6-.1 1 .3 1 .9l-.1 2.8 2.6-.1c.7 0 1 .4 1 .9s-.4.9-.9.9l-2.7.1v2.7c0 .6-.4 1-.9 1-.6 0-.9-.3-.9-.9l.1-2.7-2.5.1c-.7 0-1.1-.3-1.1-.9 0-.5.4-.9.9-.9l2.8-.1.1-2.8c0-.6.2-.9.6-1Z",
];

#[wasm_bindgen(js_name = "formActionGlyph")]
pub fn form_action_glyph(mark: &str) -> web_sys::Element {
    let doc = crate::dom::document();
    let svg = doc
        .create_element_ns(Some(SVG_NS), "svg")
        .expect("create svg");
    let _ = svg.set_attribute("class", "icon ink-action-glyph");
    let _ = svg.set_attribute("viewBox", "0 0 24 24");
    let _ = svg.set_attribute("aria-hidden", "true");

    if mark == "edit" || mark == "cancel" {
        let use_el = doc
            .create_element_ns(Some(SVG_NS), "use")
            .expect("create svg use");
        let href = if mark == "edit" {
            "#rename-icon"
        } else {
            "#close-icon"
        };
        let _ = use_el.set_attribute("href", href);
        let _ = svg.append_child(&use_el);
    } else {
        let strokes: &[&str] = match mark {
            "confirm" => CONFIRM_STROKES,
            "type" => TYPE_STROKES,
            "passkey-add" => PASSKEY_ADD_STROKES,
            _ => &[],
        };
        if !strokes.is_empty() {
            let _ = svg.set_attribute("fill", "currentColor");
            for &d in strokes {
                let path = doc
                    .create_element_ns(Some(SVG_NS), "path")
                    .expect("create svg path");
                let _ = path.set_attribute("fill-rule", "evenodd");
                let _ = path.set_attribute("d", d);
                let _ = svg.append_child(&path);
            }
        }
    }
    svg
}
