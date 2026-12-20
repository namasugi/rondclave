use wasm_bindgen::JsCast;
use wasm_bindgen::JsValue;

use crate::dom;

const B64URL_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

pub(super) fn js_error(message: &str) -> JsValue {
    js_sys::Error::new(message).into()
}

pub(super) fn is_js_whitespace(c: char) -> bool {
    matches!(
        c,
        '\u{0009}'
            | '\u{000a}'
            | '\u{000b}'
            | '\u{000c}'
            | '\u{000d}'
            | '\u{0020}'
            | '\u{00a0}'
            | '\u{1680}'
            | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

pub(super) fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_whitespace)
}

pub(super) fn is_hex64(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(super) fn is_digits6(s: &str) -> bool {
    s.len() == 6 && s.bytes().all(|b| b.is_ascii_digit())
}

pub(super) fn is_valid_provider_id(s: &str) -> bool {
    let mut bytes = s.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    if !first.is_ascii_lowercase() {
        return false;
    }
    if s.len() > 32 {
        return false;
    }
    bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

pub(super) fn validate_setup_display_name(raw: &str, trimmed: &str) -> Option<&'static str> {
    if trimmed.is_empty()
        || trimmed.chars().all(|c| {
            is_js_whitespace(c)
                || ('\u{200b}'..='\u{200f}').contains(&c)
                || c == '\u{2060}'
                || c == '\u{feff}'
        })
    {
        return Some("auth.displayNameRequired");
    }
    if raw.chars().count() > 80 {
        return Some("profile.displayNameTooLong");
    }
    if raw.chars().any(|c| {
        c.is_control()
            || ('\u{2028}'..='\u{202e}').contains(&c)
            || ('\u{2066}'..='\u{2069}').contains(&c)
    }) {
        return Some("profile.invalid");
    }
    None
}

pub(super) fn encode_bytes(bytes: &[u8]) -> String {
    let mut out = String::with_capacity((bytes.len() * 4).div_ceil(3));
    let mut chunks = bytes.chunks_exact(3);
    for chunk in &mut chunks {
        let n = ((chunk[0] as usize) << 16) | ((chunk[1] as usize) << 8) | (chunk[2] as usize);
        out.push(B64URL_ALPHABET[(n >> 18) & 63] as char);
        out.push(B64URL_ALPHABET[(n >> 12) & 63] as char);
        out.push(B64URL_ALPHABET[(n >> 6) & 63] as char);
        out.push(B64URL_ALPHABET[n & 63] as char);
    }
    match chunks.remainder() {
        [a] => {
            let n = (*a as usize) << 16;
            out.push(B64URL_ALPHABET[(n >> 18) & 63] as char);
            out.push(B64URL_ALPHABET[(n >> 12) & 63] as char);
        }
        [a, b] => {
            let n = ((*a as usize) << 16) | ((*b as usize) << 8);
            out.push(B64URL_ALPHABET[(n >> 18) & 63] as char);
            out.push(B64URL_ALPHABET[(n >> 12) & 63] as char);
            out.push(B64URL_ALPHABET[(n >> 6) & 63] as char);
        }
        _ => {}
    }
    out
}

pub(super) fn encode_buffer(buffer: &JsValue) -> Result<String, JsValue> {
    if !buffer.is_object() || buffer.is_null() {
        return Err(js_error("encoding"));
    }
    let view = js_sys::Uint8Array::new(buffer);
    Ok(encode_bytes(&view.to_vec()))
}

fn decode_char(b: u8) -> Option<u8> {
    match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'-' => Some(62),
        b'_' => Some(63),
        _ => None,
    }
}

pub(super) fn decode_base64url(value: &JsValue) -> Result<js_sys::Uint8Array, JsValue> {
    let Some(s) = value.as_string() else {
        return Err(js_error("encoding"));
    };
    if s.is_empty() || s.len() > 8192 {
        return Err(js_error("encoding"));
    }
    let bytes_in = s.as_bytes();
    if bytes_in.len() % 4 == 1 {
        return Err(js_error("encoding"));
    }
    let mut vals = Vec::with_capacity(bytes_in.len());
    for &b in bytes_in {
        let Some(v) = decode_char(b) else {
            return Err(js_error("encoding"));
        };
        vals.push(v);
    }
    let mut out = Vec::with_capacity((vals.len() * 3) / 4);
    let mut chunks = vals.chunks_exact(4);
    for chunk in &mut chunks {
        let n = ((chunk[0] as u32) << 18)
            | ((chunk[1] as u32) << 12)
            | ((chunk[2] as u32) << 6)
            | (chunk[3] as u32);
        out.push(((n >> 16) & 0xff) as u8);
        out.push(((n >> 8) & 0xff) as u8);
        out.push((n & 0xff) as u8);
    }
    match chunks.remainder() {
        [a, b] => {
            let n = ((*a as u32) << 18) | ((*b as u32) << 12);
            out.push(((n >> 16) & 0xff) as u8);
        }
        [a, b, c] => {
            let n = ((*a as u32) << 18) | ((*b as u32) << 12) | ((*c as u32) << 6);
            out.push(((n >> 16) & 0xff) as u8);
            out.push(((n >> 8) & 0xff) as u8);
        }
        [] => {}
        _ => return Err(js_error("encoding")),
    }
    if encode_bytes(&out) != s {
        return Err(js_error("encoding"));
    }
    Ok(js_sys::Uint8Array::from(&out[..]))
}

fn shallow_clone_object(val: &JsValue) -> Result<js_sys::Object, JsValue> {
    if val.is_null() || val.is_undefined() || !val.is_object() {
        return Err(js_error("encoding"));
    }
    let target = js_sys::Object::new();
    let src: &js_sys::Object = val.unchecked_ref();
    Ok(js_sys::Object::assign(&target, src))
}

fn call_with_this(target: &JsValue, name: &str, args: &js_sys::Array) -> Result<JsValue, JsValue> {
    let func_val = js_sys::Reflect::get(target, &JsValue::from_str(name))?;
    let func = func_val
        .dyn_ref::<js_sys::Function>()
        .ok_or_else(|| js_error("missing method"))?;
    js_sys::Reflect::apply(func, target, args)
}

pub(super) fn options_from_json(options: &JsValue, login: bool) -> Result<JsValue, JsValue> {
    let pkc = dom::get(&js_sys::global(), "PublicKeyCredential");
    if !pkc.is_null() && !pkc.is_undefined() {
        let method_name = if login {
            "parseRequestOptionsFromJSON"
        } else {
            "parseCreationOptionsFromJSON"
        };
        let parser = dom::get(&pkc, method_name);
        if parser.is_function() {
            return call_with_this(&pkc, method_name, &js_sys::Array::of1(options));
        }
    }

    let result = shallow_clone_object(options)?;
    let challenge = decode_base64url(&dom::get(options, "challenge"))?;
    dom::set(result.as_ref(), "challenge", challenge.as_ref());

    if !login {
        let user_raw = dom::get(options, "user");
        let user = shallow_clone_object(&user_raw)?;
        let user_id = decode_base64url(&dom::get(&user_raw, "id"))?;
        dom::set(user.as_ref(), "id", user_id.as_ref());
        dom::set(result.as_ref(), "user", user.as_ref());
    }

    for key in ["allowCredentials", "excludeCredentials"] {
        let list = dom::get(options, key);
        if list.is_truthy() {
            if !js_sys::Array::is_array(&list) {
                return Err(js_error("encoding"));
            }
            let src = list.unchecked_into::<js_sys::Array>();
            let mapped = js_sys::Array::new_with_length(src.length());
            for i in 0..src.length() {
                let item = src.get(i);
                let clone = shallow_clone_object(&item)?;
                let id = decode_base64url(&dom::get(&item, "id"))?;
                dom::set(clone.as_ref(), "id", id.as_ref());
                mapped.set(i, clone.into());
            }
            dom::set(result.as_ref(), key, mapped.as_ref());
        }
    }

    Ok(result.into())
}

pub(super) fn credential_json(key: &JsValue, login: bool) -> Result<JsValue, JsValue> {
    if dom::get(key, "toJSON").is_function() {
        return call_with_this(key, "toJSON", &js_sys::Array::new());
    }
    let r = dom::get(key, "response");
    let response = js_sys::Object::new();
    dom::set(
        response.as_ref(),
        "clientDataJSON",
        &JsValue::from_str(&encode_buffer(&dom::get(&r, "clientDataJSON"))?),
    );
    if login {
        dom::set(
            response.as_ref(),
            "authenticatorData",
            &JsValue::from_str(&encode_buffer(&dom::get(&r, "authenticatorData"))?),
        );
        dom::set(
            response.as_ref(),
            "signature",
            &JsValue::from_str(&encode_buffer(&dom::get(&r, "signature"))?),
        );
        let user_handle = dom::get(&r, "userHandle");
        let encoded_handle = if user_handle.is_truthy() {
            JsValue::from_str(&encode_buffer(&user_handle)?)
        } else {
            JsValue::NULL
        };
        dom::set(response.as_ref(), "userHandle", &encoded_handle);
    } else {
        dom::set(
            response.as_ref(),
            "attestationObject",
            &JsValue::from_str(&encode_buffer(&dom::get(&r, "attestationObject"))?),
        );
        if dom::get(&r, "getTransports").is_function() {
            let transports = call_with_this(&r, "getTransports", &js_sys::Array::new())?;
            dom::set(response.as_ref(), "transports", &transports);
        }
    }

    let out = js_sys::Object::new();
    dom::set(out.as_ref(), "id", &dom::get(key, "id"));
    dom::set(
        out.as_ref(),
        "rawId",
        &JsValue::from_str(&encode_buffer(&dom::get(key, "rawId"))?),
    );
    dom::set(out.as_ref(), "type", &dom::get(key, "type"));
    dom::set(out.as_ref(), "response", response.as_ref());
    let ext = call_with_this(key, "getClientExtensionResults", &js_sys::Array::new())?;
    dom::set(out.as_ref(), "clientExtensionResults", &ext);
    dom::set(
        out.as_ref(),
        "authenticatorAttachment",
        &dom::get(key, "authenticatorAttachment"),
    );
    Ok(out.into())
}

pub(super) fn provider_origin(value: &str) -> bool {
    let Ok(origin) = web_sys::Url::new(value) else {
        return false;
    };
    let loc_host = web_sys::window()
        .and_then(|w| w.location().hostname().ok())
        .unwrap_or_default();
    let proto = origin.protocol();
    let port = origin.port();
    let host = origin.hostname();
    let origin_str = origin.origin();
    let local = loc_host == "localhost"
        && proto == "http:"
        && !port.is_empty()
        && matches!(host.as_str(), "localhost" | "127.0.0.1" | "[::1]");
    value == origin_str && (proto == "https:" || local)
}

pub(super) fn failure_text(
    error: &JsValue,
    mode: &str,
    finishing: bool,
    linked: bool,
    explain: &js_sys::Function,
) -> String {
    let name = dom::get(error, "name").as_string().unwrap_or_default();
    if name == "NotAllowedError" || (name == "AbortError" && !finishing) {
        return dom::t("auth.notAllowed");
    }
    if name == "InvalidStateError" {
        return dom::t("auth.passkeyRegistered");
    }
    if name == "SecurityError" || name == "NotSupportedError" {
        return dom::t("auth.passkeyUnsupportedOrigin");
    }
    let code = dom::get(error, "code").as_string().unwrap_or_default();
    if code == "REAUTH_REQUIRED" || code == "RATE_LIMITED" {
        return explain
            .call1(&JsValue::UNDEFINED, error)
            .ok()
            .and_then(|v| v.as_string())
            .unwrap_or_default();
    }
    let status_val = dom::get(error, "status");
    let status_truthy = status_val.is_truthy();
    if finishing && !status_truthy {
        return dom::t("auth.resultUnconfirmed");
    }
    if status_truthy {
        if let Some(status) = status_val.as_f64() {
            if status < 500.0 {
                let key = match mode {
                    "setup" => {
                        if code == "INVALID_INPUT" {
                            "profile.invalid"
                        } else {
                            "auth.setupInvalid"
                        }
                    }
                    "invite" => {
                        if linked {
                            "auth.joinFailedLinked"
                        } else {
                            "auth.inviteInvalidName"
                        }
                    }
                    "recover" => "auth.recoveryFailed",
                    "confirm_add" => "auth.verifyExisting",
                    "add" => "auth.addFailed",
                    "login" => "auth.signInFailed",
                    _ => return dom::t("auth.prepareFailed"),
                };
                return dom::t(key);
            }
        }
    }
    dom::t("auth.prepareFailed")
}

pub(super) fn call_credentials(
    login: bool,
    public_key: &JsValue,
    signal: &web_sys::AbortSignal,
) -> Result<JsValue, JsValue> {
    let win = web_sys::window().ok_or_else(|| js_error("window"))?;
    let nav: JsValue = win.navigator().into();
    let creds = dom::get(&nav, "credentials");
    let opts = js_sys::Object::new();
    dom::set(opts.as_ref(), "publicKey", public_key);
    dom::set(opts.as_ref(), "signal", signal.as_ref());
    let name = if login { "get" } else { "create" };
    call_with_this(&creds, name, &js_sys::Array::of1(opts.as_ref()))
}

pub(super) fn can_use_passkeys() -> bool {
    let Some(win) = web_sys::window() else {
        return false;
    };
    let secure = dom::get(win.as_ref(), "isSecureContext").is_truthy();
    let has_pkc = dom::get(win.as_ref(), "PublicKeyCredential").is_truthy();
    let nav: JsValue = win.navigator().into();
    let has_creds = dom::get(&nav, "credentials").is_truthy();
    secure && has_pkc && has_creds
}

pub(super) fn user_activation_inactive() -> bool {
    let Some(win) = web_sys::window() else {
        return false;
    };
    let nav: JsValue = win.navigator().into();
    let activation = dom::get(&nav, "userActivation");
    if activation.is_null() || activation.is_undefined() {
        return false;
    }
    dom::get(&activation, "isActive").as_bool() == Some(false)
}
