mod muse_bridge;
mod people;
mod policy;

use js_sys::{Promise, Uint8Array};
use wasm_bindgen::prelude::*;

pub use people::PeopleHandle;

#[wasm_bindgen(js_name = connectionPolicy)]
pub fn connection_policy(p: JsValue, hub: JsValue) -> JsValue {
    policy::connection_policy(p, hub)
}

#[wasm_bindgen(js_name = agentTypeBadge)]
pub fn agent_type_badge(kind: JsValue) -> web_sys::Element {
    policy::agent_type_badge(kind)
}

#[wasm_bindgen(js_name = clearMusePanel)]
pub fn clear_muse_panel() {
    muse_bridge::clear_muse_panel();
}

#[wasm_bindgen(js_name = unmountMusePanel)]
pub fn unmount_muse_panel() {
    muse_bridge::unmount_muse_panel();
}

#[wasm_bindgen(js_name = musePanelConfig)]
pub fn muse_panel_config(p: JsValue) -> JsValue {
    muse_bridge::muse_panel_config(p)
}

#[wasm_bindgen(js_name = base64urlEncode)]
pub fn base64url_encode(buffer: JsValue) -> String {
    muse_bridge::base64url_encode(buffer)
}

#[wasm_bindgen(js_name = base64urlDecode)]
pub fn base64url_decode(value: JsValue) -> Result<Uint8Array, JsValue> {
    muse_bridge::base64url_decode(value)
}

#[wasm_bindgen(js_name = verifyMuseOwner)]
pub fn verify_muse_owner() -> Promise {
    muse_bridge::verify_muse_owner()
}

#[wasm_bindgen(js_name = mountOrRefreshMusePanel)]
pub fn mount_or_refresh_muse_panel(p: JsValue) {
    muse_bridge::mount_or_refresh_muse_panel(p);
}

#[wasm_bindgen(js_name = copyAiInstructions)]
pub fn copy_ai_instructions(text: JsValue, trigger: JsValue) -> Promise {
    policy::copy_ai_instructions(text, trigger)
}

#[wasm_bindgen(js_name = remoteMcpInstructions)]
pub fn remote_mcp_instructions() -> String {
    policy::remote_mcp_instructions()
}

#[wasm_bindgen(js_name = localCliInstructions)]
pub fn local_cli_instructions() -> String {
    policy::local_cli_instructions()
}

#[wasm_bindgen(js_name = installPeople)]
pub fn install_people() -> PeopleHandle {
    people::install_people()
}
