use std::cell::RefCell;

use js_sys::{Array, Function, Object, Promise, Reflect, Uint8Array};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{AbortController, HtmlElement};

use crate::dom::{call, document, get, t};
use crate::runtime;

const BASE64URL_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

struct MusePanelCallbacks {
    _is_hidden: Closure<dyn FnMut() -> bool>,
    _request: Closure<dyn FnMut(JsValue, JsValue, JsValue) -> Promise>,
    _on_reauth: Closure<dyn FnMut() -> Promise>,
    _on_key_discarded: Closure<dyn FnMut()>,
    _confirm: Closure<dyn FnMut(JsValue, JsValue, JsValue) -> Promise>,
}

thread_local! {
    static PANEL_CALLBACKS: RefCell<Option<MusePanelCallbacks>> = const { RefCell::new(None) };
    static RETIRED_CALLBACKS: RefCell<Option<MusePanelCallbacks>> = const { RefCell::new(None) };
}

fn store_callbacks(next: MusePanelCallbacks) {
    PANEL_CALLBACKS.with(|slot| {
        let prev = slot.borrow_mut().replace(next);
        if let Some(old) = prev {
            RETIRED_CALLBACKS.with(|retired| {
                *retired.borrow_mut() = Some(old);
            });
        }
    });
}

fn release_callbacks() {
    let taken = PANEL_CALLBACKS.with(|slot| slot.try_borrow_mut().ok().and_then(|mut g| g.take()));
    if let Some(old) = taken {
        RETIRED_CALLBACKS.with(|retired| {
            if let Ok(mut g) = retired.try_borrow_mut() {
                *g = Some(old);
            }
        });
    }
}

pub fn clear_muse_panel() {
    let abort = runtime::read("museReauthAbort");
    if abort.is_truthy() {
        let _ = call(&abort, "abort", &[]);
    }
    runtime::write("museReauthAbort", &JsValue::UNDEFINED);
    let handle = runtime::read("musePanelHandle");
    if handle.is_truthy() {
        let _ = call(&handle, "clear", &[]);
    }
}

pub fn unmount_muse_panel() {
    let handle = runtime::read("musePanelHandle");
    if handle.is_truthy() {
        let _ = call(&handle, "unmount", &[]);
    }
    runtime::write("musePanelHandle", &JsValue::UNDEFINED);
    runtime::write("musePanelKey", &JsValue::from_str(""));
    release_callbacks();
}

pub fn muse_panel_config(p: JsValue) -> JsValue {
    let host = get(&p, "connection_host");
    let regular = get(&host, "muse_regular").as_bool() == Some(true);
    let wake_mode = if regular {
        match get(&host, "muse_wake_mode").as_string().as_deref() {
            Some("normal") => JsValue::from_str("normal"),
            Some("lazy") => JsValue::from_str("lazy"),
            _ => JsValue::UNDEFINED,
        }
    } else {
        JsValue::UNDEFINED
    };
    let base = if regular {
        "/connectors/muse/regular/v2/owner/"
    } else {
        "/connectors/muse/v2/owner/"
    };
    runtime::obj(&[
        ("regular", JsValue::from_bool(regular)),
        ("wakeMode", wake_mode),
        ("base", JsValue::from_str(base)),
    ])
}

fn encode_base64url(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(BASE64URL_ALPHABET[((n >> 18) & 0x3f) as usize] as char);
        out.push(BASE64URL_ALPHABET[((n >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(BASE64URL_ALPHABET[((n >> 6) & 0x3f) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(BASE64URL_ALPHABET[(n & 0x3f) as usize] as char);
        }
    }
    out
}

fn decode_val(b: u8) -> Option<u8> {
    match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'-' => Some(62),
        b'_' => Some(63),
        _ => None,
    }
}

fn decode_base64url(input: &str) -> Option<Vec<u8>> {
    let raw = input.as_bytes();
    if raw.is_empty() || raw.len() > 8192 || raw.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity((raw.len() * 3) / 4);
    let mut i = 0;
    while i < raw.len() {
        let rem = raw.len() - i;
        let c0 = decode_val(raw[i])?;
        let c1 = decode_val(raw[i + 1])?;
        if rem == 2 {
            out.push((c0 << 2) | (c1 >> 4));
            break;
        }
        let c2 = decode_val(raw[i + 2])?;
        if rem == 3 {
            out.push((c0 << 2) | (c1 >> 4));
            out.push((c1 << 4) | (c2 >> 2));
            break;
        }
        let c3 = decode_val(raw[i + 3])?;
        out.push((c0 << 2) | (c1 >> 4));
        out.push((c1 << 4) | (c2 >> 2));
        out.push((c2 << 6) | c3);
        i += 4;
    }
    Some(out)
}

pub fn base64url_encode(buffer: JsValue) -> String {
    let bytes = Uint8Array::new(&buffer).to_vec();
    encode_base64url(&bytes)
}

pub fn base64url_decode(value: JsValue) -> Result<Uint8Array, JsValue> {
    let Some(text) = value.as_string() else {
        return Err(js_sys::Error::new("INVALID_RESPONSE").into());
    };
    let Some(bytes) = decode_base64url(&text) else {
        return Err(js_sys::Error::new("INVALID_RESPONSE").into());
    };
    Ok(Uint8Array::from(bytes.as_slice()))
}

fn clone_object(source: &JsValue) -> Object {
    let out = Object::new();
    if source.is_object() && !source.is_null() {
        let _ = Object::assign(&out, source.unchecked_ref());
    }
    out
}

fn is_stale(signal: &web_sys::AbortSignal, session: &JsValue) -> bool {
    if signal.aborted() {
        return true;
    }
    let current = runtime::read("sessionVersion");
    if !Object::is(&current, session) {
        return true;
    }
    document().hidden()
}

pub fn verify_muse_owner() -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let global = js_sys::global();
        let secure = get(&global, "isSecureContext").is_truthy();
        let window_obj = get(&global, "window");
        let pkc = get(&window_obj, "PublicKeyCredential");
        let navigator = get(&global, "navigator");
        let credentials = get(&navigator, "credentials");
        if !secure || !pkc.is_truthy() || !credentials.is_truthy() || document().hidden() {
            return Ok(JsValue::from_bool(false));
        }

        let prev_abort = runtime::read("museReauthAbort");
        if prev_abort.is_truthy() {
            let _ = call(&prev_abort, "abort", &[]);
        }

        let controller = AbortController::new()?;
        let controller_js: JsValue = controller.clone().into();
        runtime::write("museReauthAbort", &controller_js);
        let signal = controller.signal();
        let session = runtime::read("sessionVersion");

        let outcome = async {
            let begin = runtime::request(
                "request",
                &[
                    JsValue::from_str("/auth/begin"),
                    runtime::obj(&[("mode", JsValue::from_str("login"))]),
                    runtime::obj(&[("checkSessionOnDenied", JsValue::from_bool(true))]),
                ],
            )
            .await?;

            let options = get(&begin, "options");
            let ticket = get(&begin, "ticket");
            if is_stale(&signal, &session) || !options.is_truthy() || !ticket.is_string() {
                return Ok::<JsValue, JsValue>(JsValue::from_bool(false));
            }

            let parser = get(&pkc, "parseRequestOptionsFromJSON");
            let public_key = if parser.is_truthy() {
                let parser_fn = parser.dyn_into::<Function>().map_err(|_| {
                    js_sys::TypeError::new("parseRequestOptionsFromJSON is not a function")
                })?;
                Reflect::apply(&parser_fn, &pkc, &Array::of1(&options))?
            } else {
                let cloned = clone_object(&options);
                let challenge = base64url_decode(get(&options, "challenge"))?;
                let _ = Reflect::set(&cloned, &JsValue::from_str("challenge"), &challenge);
                let allow = get(&options, "allowCredentials");
                if allow.is_truthy() && Array::is_array(&allow) {
                    let src = allow.unchecked_into::<Array>();
                    let mapped = Array::new_with_length(src.length());
                    for i in 0..src.length() {
                        let item = src.get(i);
                        let item_obj = clone_object(&item);
                        let id = base64url_decode(get(&item, "id"))?;
                        let _ = Reflect::set(&item_obj, &JsValue::from_str("id"), &id);
                        mapped.set(i, item_obj.into());
                    }
                    let _ = Reflect::set(&cloned, &JsValue::from_str("allowCredentials"), &mapped);
                }
                cloned.into()
            };

            let get_fn = get(&credentials, "get")
                .dyn_into::<Function>()
                .map_err(|_| js_sys::TypeError::new("credentials.get is not a function"))?;
            let get_opts =
                runtime::obj(&[("publicKey", public_key), ("signal", signal.clone().into())]);
            let cred_promise = Reflect::apply(&get_fn, &credentials, &Array::of1(&get_opts))?;
            let credential =
                wasm_bindgen_futures::JsFuture::from(Promise::resolve(&cred_promise)).await?;

            if is_stale(&signal, &session)
                || !credential.is_truthy()
                || get(&credential, "type").as_string().as_deref() != Some("public-key")
            {
                return Ok(JsValue::from_bool(false));
            }

            let resp = get(&credential, "response");
            let to_json = get(&credential, "toJSON");
            let response = if to_json.is_truthy() {
                call(&credential, "toJSON", &[])
            } else {
                let user_handle_raw = get(&resp, "userHandle");
                let user_handle = if user_handle_raw.is_truthy() {
                    JsValue::from_str(&base64url_encode(user_handle_raw))
                } else {
                    JsValue::NULL
                };
                runtime::obj(&[
                    ("id", get(&credential, "id")),
                    (
                        "rawId",
                        JsValue::from_str(&base64url_encode(get(&credential, "rawId"))),
                    ),
                    ("type", get(&credential, "type")),
                    (
                        "authenticatorAttachment",
                        get(&credential, "authenticatorAttachment"),
                    ),
                    (
                        "clientExtensionResults",
                        call(&credential, "getClientExtensionResults", &[]),
                    ),
                    (
                        "response",
                        runtime::obj(&[
                            (
                                "clientDataJSON",
                                JsValue::from_str(&base64url_encode(get(&resp, "clientDataJSON"))),
                            ),
                            (
                                "signature",
                                JsValue::from_str(&base64url_encode(get(&resp, "signature"))),
                            ),
                            (
                                "authenticatorData",
                                JsValue::from_str(&base64url_encode(get(
                                    &resp,
                                    "authenticatorData",
                                ))),
                            ),
                            ("userHandle", user_handle),
                        ]),
                    ),
                ])
            };

            let checked = runtime::request(
                "request",
                &[
                    JsValue::from_str("/auth/finish"),
                    runtime::obj(&[("ticket", ticket), ("response", response)]),
                    runtime::obj(&[("checkSessionOnDenied", JsValue::from_bool(true))]),
                ],
            )
            .await?;

            let current_session = runtime::read("sessionVersion");
            if !Object::is(&session, &current_session)
                || get(&checked, "status").as_string().as_deref() != Some("signed_in")
            {
                return Ok(JsValue::from_bool(false));
            }

            runtime::invoke("stopLive", &[]);
            if runtime::read("deltaEnabled").is_truthy() {
                runtime::invoke("retryDelta", &[JsValue::from_f64(0.0)]);
            } else {
                runtime::invoke("connectLive", &[]);
            }
            Ok(JsValue::from_bool(!is_stale(&signal, &session)))
        }
        .await;

        let active_abort = runtime::read("museReauthAbort");
        if Object::is(&active_abort, &controller_js) {
            runtime::write("museReauthAbort", &JsValue::UNDEFINED);
        }

        outcome
    })
}

pub fn mount_or_refresh_muse_panel(p: JsValue) {
    let cfg = muse_panel_config(p.clone());
    let base = get(&cfg, "base");
    let wake_mode = get(&cfg, "wakeMode");
    let wake_str = if wake_mode.is_truthy() {
        wake_mode
    } else {
        JsValue::from_str("")
    };
    let key_arr = Array::of3(&get(&p, "id"), &base, &wake_str);
    let key = js_sys::JSON::stringify(&key_arr)
        .ok()
        .and_then(|s| s.as_string())
        .unwrap_or_default();

    let existing = runtime::read("musePanelHandle");
    let existing_key = runtime::read("musePanelKey")
        .as_string()
        .unwrap_or_default();
    if existing.is_truthy() && existing_key == key {
        let _ = call(&existing, "refresh", &[]);
        return;
    }

    unmount_muse_panel();
    runtime::write("musePanelKey", &JsValue::from_str(&key));

    let is_hidden = Closure::wrap(Box::new(|| {
        let people_view = super::people::current_view();
        let active_method = runtime::read("activeConnectMethod")
            .as_string()
            .unwrap_or_default();
        let settings_view = runtime::read("settingsView");
        let route = call(&settings_view, "route", &[])
            .as_string()
            .unwrap_or_default();
        people_view != "connect" || active_method != "muse" || route != "agents"
    }) as Box<dyn FnMut() -> bool>);

    let request_cb = Closure::wrap(Box::new(|path: JsValue, args: JsValue, timeout: JsValue| {
        let timeout_ms = timeout
            .as_f64()
            .filter(|n| *n != 0.0 && !n.is_nan())
            .unwrap_or(12000.0);
        wasm_bindgen_futures::future_to_promise(async move {
            let opts = runtime::obj(&[
                ("checkSessionOnDenied", JsValue::from_bool(true)),
                ("timeoutMs", JsValue::from_f64(timeout_ms)),
            ]);
            match runtime::request("request", &[path, args, opts]).await {
                Ok(val) => Ok(val),
                Err(err) => {
                    let code = get(&err, "code")
                        .as_string()
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "UNAVAILABLE".to_string());
                    Err(js_sys::Error::new(&code).into())
                }
            }
        })
    })
        as Box<dyn FnMut(JsValue, JsValue, JsValue) -> Promise>);

    let on_reauth = Closure::wrap(Box::new(verify_muse_owner) as Box<dyn FnMut() -> Promise>);

    let on_key_discarded = Closure::wrap(Box::new(|| {
        runtime::invoke(
            "notice",
            &[JsValue::from_str(&t("participants.tokenDiscarded"))],
        );
    }) as Box<dyn FnMut()>);

    let confirm = Closure::wrap(
        Box::new(|title: JsValue, message: JsValue, label: JsValue| {
            let mount = runtime::id("people-muse-mount");
            let trigger: JsValue = match document().active_element() {
                Some(active)
                    if active.is_instance_of::<HtmlElement>() && mount.contains(Some(&active)) =>
                {
                    active.into()
                }
                _ => runtime::find("people-muse-open")
                    .map(Into::into)
                    .unwrap_or(JsValue::NULL),
            };
            let people_confirm = runtime::read("peopleConfirm");
            let res = call(
                &people_confirm,
                "ask",
                &[trigger, label, title, message, JsValue::from_bool(true)],
            );
            Promise::resolve(&res)
        }) as Box<dyn FnMut(JsValue, JsValue, JsValue) -> Promise>,
    );

    let props = runtime::obj(&[
        ("base", base),
        ("regular", get(&cfg, "regular")),
        ("wakeMode", get(&cfg, "wakeMode")),
        ("idPrefix", JsValue::from_str("muse-")),
        ("isHidden", is_hidden.as_ref().clone()),
        ("request", request_cb.as_ref().clone()),
        ("onReauth", on_reauth.as_ref().clone()),
        ("onKeyDiscarded", on_key_discarded.as_ref().clone()),
        ("confirm", confirm.as_ref().clone()),
    ]);

    store_callbacks(MusePanelCallbacks {
        _is_hidden: is_hidden,
        _request: request_cb,
        _on_reauth: on_reauth,
        _on_key_discarded: on_key_discarded,
        _confirm: confirm,
    });

    let mount_el = runtime::id("people-muse-mount");
    let handle = runtime::invoke("mountMusePanel", &[mount_el.into(), props]);
    runtime::write("musePanelHandle", &handle);
    let _ = call(&handle, "refresh", &[]);
}
