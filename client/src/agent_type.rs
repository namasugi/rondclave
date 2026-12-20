use wasm_bindgen::prelude::*;

const AGENT_TYPES: &[(&str, &str)] = &[
    ("dots", "Dots"),
    ("codex", "Codex"),
    ("claude_duet", "Claude Duet"),
    ("claude_code", "Claude Code"),
    ("muse", "Muse"),
    ("grokbot", "GrokBot"),
    ("gemini", "Gemini"),
    ("other", ""),
];

fn find_agent_type(kind: &str) -> Option<(&'static str, &'static str)> {
    AGENT_TYPES.iter().copied().find(|(k, _)| *k == kind)
}

pub fn label(kind: Option<&str>) -> String {
    match kind.and_then(find_agent_type) {
        Some((_, fixed)) if !fixed.is_empty() => fixed.to_string(),
        Some(_) => crate::dom::t("agentType.other"),
        None => crate::dom::t("agentType.unknown"),
    }
}

pub fn glyph(kind: Option<&str>) -> String {
    match kind.and_then(find_agent_type) {
        Some((key, _)) => format!("agent-type-{key}"),
        None => "agent-type-other".to_string(),
    }
}

#[wasm_bindgen(js_name = "agentTypeLabel")]
pub fn agent_type_label(kind: JsValue) -> String {
    let owned = kind.as_string();
    label(owned.as_deref())
}

#[wasm_bindgen(js_name = "agentTypeGlyph")]
pub fn agent_type_glyph(kind: JsValue) -> String {
    let owned = kind.as_string();
    glyph(owned.as_deref())
}

#[wasm_bindgen(js_name = "getAgentTypes")]
pub fn get_agent_types() -> JsValue {
    let obj = js_sys::Object::new();
    for &(key, display) in AGENT_TYPES {
        let _ = js_sys::Reflect::set(
            obj.as_ref(),
            &JsValue::from_str(key),
            &JsValue::from_str(display),
        );
    }
    js_sys::Object::freeze(&obj).into()
}
