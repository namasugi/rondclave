//! Standalone Muse service integration page (`startMuseService`).

use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::future_to_promise;
use web_sys::{AbortController, Element, HtmlAnchorElement, MediaQueryList, Node, SvgElement};

use super::copy::{listen_standalone_locale, msg_for, resolve_locale, Locale, SelectTextGuard};
use super::service_panel::{
    mount_panel, MountedPanel, PanelConfig, PanelMode, ReauthFn, RequestFn,
};
use super::shared::{
    create_el, document_hidden, is_login_error, lock_enabled, owner_request, passkey, set_attr,
    LifecycleGuard, ListenerGuard,
};

const SVG_NS: &str = "http://www.w3.org/2000/svg";
const THEME_KEY: &str = "rondclave.theme";

fn apply_theme(doc: &web_sys::Document, media: Option<&MediaQueryList>) {
    let choice = web_sys::window()
        .and_then(|w| w.local_storage().ok().flatten())
        .and_then(|s| s.get_item(THEME_KEY).ok().flatten());
    let theme = match choice.as_deref() {
        Some("dark") => "dark",
        Some("light") => "light",
        _ => {
            if media.is_some_and(|m| m.matches()) {
                "dark"
            } else {
                "light"
            }
        }
    };
    if let Some(root) = doc.document_element() {
        set_attr(&root, "data-theme", theme);
    }
}

struct ServiceApp {
    _panel: MountedPanel,
    _lifecycle: LifecycleGuard,
    _locale_guards: Vec<ListenerGuard>,
    _theme_guards: Vec<ListenerGuard>,
    _select_text: SelectTextGuard,
}

// Standalone page lives for the document lifetime.
thread_local! {
    static SERVICE_APP: RefCell<Option<ServiceApp>> = const { RefCell::new(None) };
}

pub fn start_service() -> Result<(), JsValue> {
    let win = web_sys::window().ok_or_else(|| JsValue::from_str("NO_WINDOW"))?;
    let doc = win
        .document()
        .ok_or_else(|| JsValue::from_str("NO_DOCUMENT"))?;
    let host: Element = doc
        .query_selector("main")?
        .ok_or_else(|| JsValue::from_str("NO_MAIN"))?;

    let mut fallback_nodes: Vec<Node> = Vec::new();
    let children = host.child_nodes();
    for i in 0..children.length() {
        if let Some(n) = children.item(i) {
            fallback_nodes.push(n);
        }
    }
    host.replace_children_with_node_0();

    let result = (|| -> Result<ServiceApp, JsValue> {
        let doc_el = doc.document_element();
        let regular = doc_el
            .as_ref()
            .and_then(|el| el.get_attribute("data-muse-connector"))
            .as_deref()
            == Some("regular");
        let wake_mode = if regular {
            doc_el
                .as_ref()
                .and_then(|el| el.get_attribute("data-muse-wake"))
        } else {
            None
        };
        let base = if regular {
            "/connectors/muse/regular/v2/owner/"
        } else {
            "/connectors/muse/v2/owner/"
        };

        let locale_state = Rc::new(RefCell::new(resolve_locale()));
        let select_text = SelectTextGuard::install(locale_state.clone());

        let screen = Rc::new(RefCell::new(String::new()));
        let need_screen = Rc::new(RefCell::new(false));
        let last_fault = Rc::new(RefCell::new(String::new()));
        let cred_abort: Rc<RefCell<Option<AbortController>>> = Rc::new(RefCell::new(None));

        // Theme setup
        let media = win
            .match_media("(prefers-color-scheme: dark)")
            .ok()
            .flatten();
        apply_theme(&doc, media.as_ref());
        let mut theme_guards = Vec::new();
        if let Some(m) = media.clone() {
            let doc_t = doc.clone();
            let m_cb = m.clone();
            theme_guards.push(ListenerGuard::new(m.into(), "change", move |_| {
                apply_theme(&doc_t, Some(&m_cb));
            }));
        }
        {
            let doc_t = doc.clone();
            let m_cb = media;
            theme_guards.push(ListenerGuard::new(
                win.clone().into(),
                "storage",
                move |ev| {
                    if let Ok(sev) = ev.dyn_into::<web_sys::StorageEvent>() {
                        let key = sev.key();
                        if key.is_none() || key.as_deref() == Some(THEME_KEY) {
                            apply_theme(&doc_t, m_cb.as_ref());
                        }
                    }
                },
            ));
        }

        // Header
        let header: Element = doc.create_element("header")?;
        let back: HtmlAnchorElement = create_el(&doc, "a");
        back.set_class_name("back");
        back.set_href("/");
        let svg: SvgElement = doc.create_element_ns(Some(SVG_NS), "svg")?.unchecked_into();
        set_attr(&svg, "viewBox", "0 0 24 24");
        set_attr(&svg, "aria-hidden", "true");
        let use_el = doc.create_element_ns(Some(SVG_NS), "use")?;
        set_attr(&use_el, "href", "/ink-icons.svg#back-icon");
        let _ = svg.append_child(&use_el);
        let _ = back.append_child(&svg);
        let _ = back.append_child(&doc.create_text_node("Rondclave"));
        let h1: Element = doc.create_element("h1")?;
        let _ = header.append_child(&back);
        let _ = header.append_child(&h1);
        let _ = host.append_child(&header);

        let sync_doc_locale = {
            let doc = doc.clone();
            let h1 = h1.clone();
            move |lang: Locale| {
                let title = msg_for(lang, "serviceTitle", &[]);
                h1.set_text_content(Some(&title));
                if let Some(root) = doc.document_element() {
                    set_attr(&root, "lang", lang.as_str());
                }
                doc.set_title(&format!("{title} · Rondclave"));
            }
        };
        sync_doc_locale(*locale_state.borrow());

        // Request & reauth callbacks
        let request_fn: RequestFn = {
            let screen = screen.clone();
            RequestFn::Rust(Rc::new(
                move |path: String, args: JsValue, timeout_ms: i32| {
                    let key = screen.borrow().clone();
                    let effective_timeout = if timeout_ms > 0 { timeout_ms } else { 12_000 };
                    future_to_promise(async move {
                        owner_request(&key, 2, &path, &args, effective_timeout)
                            .await
                            .map_err(|code| js_sys::Error::new(&code).into())
                    })
                },
            ))
        };

        let reauth_fn: ReauthFn = {
            let screen = screen.clone();
            let need_screen = need_screen.clone();
            let last_fault = last_fault.clone();
            let cred_abort = cred_abort.clone();
            ReauthFn::Rust(Rc::new(move || {
                let controller = AbortController::new().ok();
                let signal = controller.as_ref().map(|c| c.signal());
                *cred_abort.borrow_mut() = controller;
                let screen = screen.clone();
                let need_screen = need_screen.clone();
                let last_fault = last_fault.clone();
                let cred_abort = cred_abort.clone();
                let signal_for_check = signal.clone();
                future_to_promise(async move {
                    let screen_r = screen.clone();
                    let need_r = need_screen.clone();
                    let res = passkey(
                        move || screen_r.borrow().clone(),
                        2,
                        move || {
                            !document_hidden()
                                && !signal_for_check.as_ref().is_some_and(|s| s.aborted())
                        },
                        move || lock_enabled() || *need_r.borrow(),
                        signal.as_ref(),
                    )
                    .await;
                    *cred_abort.borrow_mut() = None;
                    match res {
                        Ok(Some(checked)) => {
                            *screen.borrow_mut() = checked;
                            last_fault.borrow_mut().clear();
                            Ok(JsValue::from_bool(true))
                        }
                        Ok(None) => Ok(JsValue::from_bool(false)),
                        Err(code) => Err(js_sys::Error::new(&code).into()),
                    }
                })
            }))
        };

        let on_fault = {
            let last_fault = last_fault.clone();
            let need_screen = need_screen.clone();
            Rc::new(move |code: &str| {
                *last_fault.borrow_mut() = code.to_string();
                if code == "SCREEN_LOCKED" {
                    *need_screen.borrow_mut() = true;
                }
            })
        };

        let locale_fn = {
            let locale_state = locale_state.clone();
            Rc::new(move || *locale_state.borrow())
        };

        let panel = mount_panel(
            &doc,
            &host,
            PanelConfig {
                mode: PanelMode::Standalone,
                id_prefix: String::new(),
                base: base.to_string(),
                regular,
                wake_mode,
                auto_refresh: true,
                request: request_fn,
                on_reauth: reauth_fn,
                confirm: None,
                is_hidden: None,
                on_fault: Some(on_fault),
                on_key_discarded: None,
                locale_fn,
            },
        );
        let handle = panel.handle();

        // Lifecycle (pagehide / pageshow / visibilitychange)
        let lifecycle = {
            let handle_s = handle.clone();
            let handle_r = handle.clone();
            let cred_abort = cred_abort;
            let last_fault_r = last_fault.clone();
            LifecycleGuard::new(
                move || {
                    if let Some(ctrl) = cred_abort.borrow_mut().take() {
                        ctrl.abort();
                    }
                    screen.borrow_mut().clear();
                    let lock = lock_enabled() || *need_screen.borrow();
                    *last_fault.borrow_mut() = if lock {
                        "SCREEN_LOCKED".to_string()
                    } else {
                        String::new()
                    };
                    handle_s.lock_notice(if lock { Some("screenLocked") } else { None });
                },
                move || {
                    let fault = last_fault_r.borrow().clone();
                    if !is_login_error(&fault) {
                        handle_r.refresh();
                    }
                },
            )
        };

        let locale_guards = listen_standalone_locale(move || {
            let next = resolve_locale();
            *locale_state.borrow_mut() = next;
            sync_doc_locale(next);
            handle.sync_locale();
        });

        Ok(ServiceApp {
            _panel: panel,
            _lifecycle: lifecycle,
            _locale_guards: locale_guards,
            _theme_guards: theme_guards,
            _select_text: select_text,
        })
    })();

    match result {
        Ok(app) => {
            SERVICE_APP.with(|slot| {
                *slot.borrow_mut() = Some(app);
            });
            Ok(())
        }
        Err(err) => {
            host.replace_children_with_node_0();
            for node in fallback_nodes {
                let _ = host.append_child(&node);
            }
            Err(err)
        }
    }
}
