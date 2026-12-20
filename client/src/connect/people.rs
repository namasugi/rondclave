use std::cell::RefCell;
use std::collections::HashMap;

use js_sys::{Array, Map, Object, Reflect};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlElement, HtmlInputElement, KeyboardEvent, MediaQueryList};

use crate::dom::{call, document, get, listen, on_locale, set, t};
use crate::nav::settings::{begin_back_heading, seek_back_heading, settle_back_heading};
use crate::runtime;

use super::muse_bridge::clear_muse_panel;
use super::muse_bridge::mount_or_refresh_muse_panel;
use super::policy::{
    build_agent_type_badge, compute_connection_policy, create_el, create_icon, set_localized_text,
};

struct ViewDef {
    heading: &'static str,
    parent: Option<&'static str>,
    opener_id: Option<&'static str>,
}

struct SwipeState {
    front: Element,
    under: Element,
    profile: Option<Element>,
    top: f64,
    progress: f64,
    motion: Option<JsValue>,
    under_motion: Option<JsValue>,
    profile_motion: Option<JsValue>,
    on_finish: Option<Closure<dyn FnMut()>>,
}

struct PeopleState {
    installed: bool,
    deck: Option<Element>,
    scroll: Option<Element>,
    title: Option<Element>,
    views: HashMap<&'static str, ViewDef>,
    view: &'static str,
    selected: Option<JsValue>,
    records: Map,
    ready: bool,
    active_view_motion: Option<JsValue>,
    swipe: Option<SwipeState>,
    retired_on_finish: Option<Closure<dyn FnMut()>>,
    scrolls: HashMap<&'static str, f64>,
    status_key: Option<String>,
    status_locale_bound: bool,
}

impl PeopleState {
    fn new() -> Self {
        let mut views = HashMap::new();
        views.insert(
            "list",
            ViewDef {
                heading: "settings.participants",
                parent: None,
                opener_id: None,
            },
        );
        views.insert(
            "invite",
            ViewDef {
                heading: "participants.invite",
                parent: Some("list"),
                opener_id: Some("people-invite-open"),
            },
        );
        views.insert(
            "add",
            ViewDef {
                heading: "participants.addAi",
                parent: Some("list"),
                opener_id: Some("people-add-open"),
            },
        );
        views.insert(
            "detail",
            ViewDef {
                heading: "people.person",
                parent: Some("list"),
                opener_id: None,
            },
        );
        views.insert(
            "connect",
            ViewDef {
                heading: "people.connect",
                parent: Some("detail"),
                opener_id: Some("people-connect-open"),
            },
        );
        views.insert(
            "permissions",
            ViewDef {
                heading: "people.access",
                parent: Some("detail"),
                opener_id: Some("people-permissions-open"),
            },
        );
        views.insert(
            "inbox",
            ViewDef {
                heading: "people.notifications",
                parent: Some("detail"),
                opener_id: Some("people-inbox-open"),
            },
        );
        views.insert(
            "audit",
            ViewDef {
                heading: "aiManagement.audit",
                parent: Some("list"),
                opener_id: Some("people-audit-open"),
            },
        );
        Self {
            installed: false,
            deck: None,
            scroll: None,
            title: None,
            views,
            view: "list",
            selected: None,
            records: Map::new(),
            ready: false,
            active_view_motion: None,
            swipe: None,
            retired_on_finish: None,
            scrolls: HashMap::new(),
            status_key: None,
            status_locale_bound: false,
        }
    }

    fn person(&self) -> Option<JsValue> {
        let sel = self.selected.as_ref()?;
        let val = self.records.get(sel);
        if val.is_undefined() {
            None
        } else {
            Some(val)
        }
    }

    fn clear_swipe_motion(swipe: &mut SwipeState, retired: &mut Option<Closure<dyn FnMut()>>) {
        if let Some(motion) = swipe.motion.as_ref() {
            set(motion, "onfinish", &JsValue::NULL);
            let _ = call(motion, "cancel", &[]);
        }
        if let Some(motion) = swipe.under_motion.as_ref() {
            let _ = call(motion, "cancel", &[]);
        }
        if let Some(motion) = swipe.profile_motion.as_ref() {
            let _ = call(motion, "cancel", &[]);
        }
        if let Some(cb) = swipe.on_finish.take() {
            *retired = Some(cb);
        }
    }
}

thread_local! {
    static STATE: RefCell<PeopleState> = RefCell::new(PeopleState::new());
}

fn view_key(name: &str) -> Option<&'static str> {
    match name {
        "list" => Some("list"),
        "invite" => Some("invite"),
        "add" => Some("add"),
        "detail" => Some("detail"),
        "connect" => Some("connect"),
        "permissions" => Some("permissions"),
        "inbox" => Some("inbox"),
        "audit" => Some("audit"),
        _ => None,
    }
}

pub(crate) fn current_view() -> &'static str {
    STATE.with(|s| s.borrow().view)
}

fn is_current_route() -> bool {
    let settings_view = runtime::read("settingsView");
    call(&settings_view, "route", &[]).as_string().as_deref() == Some("agents")
}

fn pane(key: &str) -> Element {
    runtime::id(&format!("people-{key}"))
}

fn set_hidden(el: &Element, hidden: bool) {
    if let Some(html) = el.dyn_ref::<HtmlElement>() {
        html.set_hidden(hidden);
    } else if hidden {
        let _ = el.set_attribute("hidden", "");
    } else {
        let _ = el.remove_attribute("hidden");
    }
}

fn set_input_value(id: &str, value: &str) {
    let el = runtime::id(id);
    if let Some(input) = el.dyn_ref::<HtmlInputElement>() {
        input.set_value(value);
    } else {
        set(&el, "value", &JsValue::from_str(value));
    }
}

fn focus_no_scroll(el: &Element) {
    if let Some(html) = el.dyn_ref::<HtmlElement>() {
        let opts = web_sys::FocusOptions::new();
        opts.set_prevent_scroll(true);
        let _ = html.focus_with_options(&opts);
    }
}

fn remove_style_prop(el: &Element, prop: &str) {
    if let Some(html) = el.dyn_ref::<HtmlElement>() {
        let _ = html.style().remove_property(prop);
    }
}

fn set_style_prop(el: &Element, prop: &str, val: &str) {
    if let Some(html) = el.dyn_ref::<HtmlElement>() {
        let _ = html.style().set_property(prop, val);
    }
}

fn bump_page_version() {
    let next = runtime::read("pageVersion").as_f64().unwrap_or(0.0) + 1.0;
    runtime::write("pageVersion", &JsValue::from_f64(next));
}

fn run_sync(f: impl FnOnce() -> JsValue + 'static, trigger: Option<&Element>) {
    let closure = Closure::once(f);
    let mut args = vec![closure.as_ref().clone()];
    if let Some(el) = trigger {
        args.push(el.clone().into());
    }
    let _ = runtime::invoke("run", &args);
    drop(closure);
}

fn current_person() -> Option<JsValue> {
    STATE.with(|s| s.borrow().person())
}

fn list_row(id: &JsValue) -> Option<Element> {
    let id_str = id.as_string().unwrap_or_default();
    let escaped = web_sys::css::escape(&id_str);
    let selector = format!(".people-row[data-person-id=\"{escaped}\"]");
    let deck = STATE.with(|s| s.borrow().deck.clone())?;
    deck.query_selector(&selector).ok().flatten()
}

fn able(key: &str) -> bool {
    if matches!(key, "list" | "invite" | "add" | "audit") {
        return true;
    }
    let Some(p) = current_person() else {
        return false;
    };
    let role = get(&p, "role").as_string();
    if role.as_deref() == Some("owner") {
        return false;
    }
    if key == "detail" {
        return true;
    }
    if get(&p, "disabled").is_truthy() {
        return false;
    }
    if key == "permissions" {
        return true;
    }
    if role.as_deref() != Some("agent") {
        return false;
    }
    if key == "connect" {
        return true;
    }
    let me = runtime::read("me");
    let policy = compute_connection_policy(&p, &me);
    policy.has_setup(key)
        || policy.has_legacy(key)
        || (key == "inbox" && policy.has_legacy("webhook"))
}

fn clean_view(from: &str) {
    runtime::invoke("clearToken", &[]);
    match from {
        "invite" => {
            runtime::invoke("clearInvite", &[]);
        }
        "add" => {
            let form = runtime::id("add-agent");
            let _ = call(&form, "reset", &[]);
        }
        "detail" => {
            let profile = runtime::id("people-profile");
            if let Ok(Some(form)) = profile.query_selector(".agent-name-form") {
                form.remove();
            }
            if let Ok(Some(actions)) = profile.query_selector(".agent-actions") {
                set_hidden(&actions, false);
            }
        }
        "connect" => {
            runtime::invoke("resetRoomKeys", &[]);
            clear_muse_panel();
        }
        "inbox" => {
            runtime::invoke("clearAgentInbox", &[]);
            set_input_value("inbox-agent", "");
        }
        "permissions" => {
            set_input_value("grant-room", "");
            set_input_value("grant-person", "");
            runtime::invoke("updateGrant", &[]);
        }
        _ => {}
    }
}

fn update_identity(key: &str) {
    let p = if matches!(key, "detail" | "connect" | "permissions" | "inbox") {
        current_person()
    } else {
        None
    };
    if let Some(person) = p {
        if key == "detail" {
            runtime::invoke("detail", &[person]);
        } else {
            runtime::invoke("paintPeopleProfile", &[person, JsValue::from_bool(true)]);
        }
    } else {
        runtime::invoke(
            "paintPeopleProfile",
            &[JsValue::from_bool(false), JsValue::from_bool(true)],
        );
    }
}

fn select_connect_method(method: &str, focus_tab: bool, reload: bool, force: bool) {
    let Some(p) = current_person() else {
        return;
    };
    let me = runtime::read("me");
    let policy = compute_connection_policy(&p, &me);
    let tabs: Vec<&'static str> = ["remote", "http", "muse"]
        .into_iter()
        .filter(|k| policy.has_setup(k))
        .collect();
    let next = if tabs.contains(&method) {
        method
    } else {
        tabs.first().copied().unwrap_or("")
    };

    let active_method = runtime::read("activeConnectMethod")
        .as_string()
        .unwrap_or_default();
    if !force && next == active_method && reload {
        if focus_tab {
            let selector = format!("[role=\"tab\"][data-connection=\"{next}\"]");
            if let Ok(Some(tab)) = runtime::id("people-methods").query_selector(&selector) {
                focus_no_scroll(&tab);
            }
        }
        return;
    }

    if !active_method.is_empty() && active_method != next {
        bump_page_version();
    }
    runtime::write("activeConnectMethod", &JsValue::from_str(next));

    if reload {
        let remote_keys = runtime::read("remoteMcpKeys");
        let _ = call(&remote_keys, "reset", &[]);
        runtime::invoke("resetLegacyRoomKeys", &[]);
        runtime::invoke("clearToken", &[]);
        clear_muse_panel();
    }

    if let Ok(nodes) = runtime::id("people-methods").query_selector_all("[role=\"tab\"]") {
        for i in 0..nodes.length() {
            let Some(node) = nodes.get(i) else { continue };
            let Ok(tab) = node.dyn_into::<Element>() else {
                continue;
            };
            let selected = tab.get_attribute("data-connection").as_deref() == Some(next);
            let _ = tab.set_attribute("aria-selected", if selected { "true" } else { "false" });
            if let Some(html) = tab.dyn_ref::<HtmlElement>() {
                html.set_tab_index(if selected { 0 } else { -1 });
            }
            if selected && focus_tab {
                focus_no_scroll(&tab);
            }
        }
    }

    set_hidden(&runtime::id("people-remote"), next != "remote");
    set_hidden(&runtime::id("people-http"), next != "http");
    set_hidden(&runtime::id("people-muse"), next != "muse");

    if !reload || next.is_empty() {
        return;
    }

    match next {
        "remote" => {
            let remote_keys = runtime::read("remoteMcpKeys");
            let _ = call(&remote_keys, "openFor", &[get(&p, "id")]);
        }
        "http" => {
            let origin = get(&get(&js_sys::global(), "location"), "origin")
                .as_string()
                .unwrap_or_default();
            set_input_value("http-api-url", &format!("{origin}/api/"));
            runtime::invoke("localTokenAction", std::slice::from_ref(&p));
            run_sync(move || runtime::invoke("loadLegacyRoomKeys", &[p]), None);
        }
        "muse" => {
            mount_or_refresh_muse_panel(p);
        }
        _ => {}
    }
}

fn prep(key: &str) {
    update_identity(key);
    let Some(p) = current_person() else {
        return;
    };
    match key {
        "connect" => connection_methods(&p, true),
        "inbox" => {
            let id_str = get(&p, "id").as_string().unwrap_or_default();
            set_input_value("inbox-agent", &id_str);
            let _ = runtime::invoke("requestAgentInbox", &[]);
        }
        "permissions" => {
            runtime::invoke("defaultPermission", std::slice::from_ref(&p));
            runtime::invoke("delegatedPermission", std::slice::from_ref(&p));
            let id_str = get(&p, "id").as_string().unwrap_or_default();
            set_input_value("grant-person", &id_str);
            runtime::invoke("updateGrant", &[]);
        }
        _ => {}
    }
}

fn tab_meta(key: &'static str) -> (&'static str, &'static str) {
    match key {
        "remote" => ("remoteMcp.title", "remote"),
        "http" => ("HTTP API", "http"),
        "muse" => ("agentType.muse", "muse"),
        _ => ("", ""),
    }
}

fn legacy_meta(key: &str) -> Option<(&'static str, &'static str)> {
    match key {
        "remote" => Some(("remoteMcp.title", "link-icon")),
        "http" => Some(("roomKey.title", "lock-icon")),
        "local" => Some(("people.localToken", "options")),
        "inbox" => Some(("people.notifications", "bell-icon")),
        "scheduled" => Some(("agentType.poll", "number-icon")),
        "muse" => Some(("agentType.muse", "agent-type-muse")),
        "dots_wake" => Some(("agentType.wake", "bell-icon")),
        "webhook" => Some(("webhook.title", "link-icon")),
        _ => None,
    }
}

fn connection_methods(p: &JsValue, refresh: bool) {
    let me = runtime::read("me");
    let policy = compute_connection_policy(p, &me);
    let saved = get(p, "configured_connections");
    let tabs: Vec<&'static str> = ["remote", "http", "muse"]
        .into_iter()
        .filter(|k| policy.has_setup(k))
        .collect();

    let tabs_container = runtime::id("people-methods");
    let focused_tab_key = document()
        .active_element()
        .filter(|active| tabs_container.contains(Some(active)))
        .and_then(|active| active.get_attribute("data-connection"));

    let mut tab_nodes: Vec<Element> = Vec::with_capacity(tabs.len());
    for (idx, &key) in tabs.iter().enumerate() {
        let (label, saved_key) = tab_meta(key);
        let configured = get(&saved, saved_key).is_truthy();
        let btn = create_el("button", "connect-tab", None);
        if let Some(b) = btn.dyn_ref::<web_sys::HtmlButtonElement>() {
            b.set_type("button");
            b.set_tab_index(if idx == 0 { 0 } else { -1 });
        }
        btn.set_id(&format!("people-{key}-open"));
        let _ = btn.set_attribute("role", "tab");
        let _ = btn.set_attribute("aria-controls", &format!("people-{key}"));
        let _ = btn.set_attribute("data-connection", key);

        let text = create_el("span", "", None);
        if key == "http" {
            text.set_text_content(Some(label));
        } else {
            set_localized_text(&text, label);
        }
        let _ = btn.append_child(&text);

        if configured {
            let dot = create_el("span", "connect-dot", None);
            let _ = dot.set_attribute("aria-hidden", "true");
            let sr = create_el("span", "sr-only", None);
            set_localized_text(&sr, "connect.configured");
            let _ = btn.append_child(&dot);
            let _ = btn.append_child(&sr);
        }

        let target = btn.clone();
        listen(&target, "click", move |_| {
            select_connect_method(key, false, true, false);
        });

        let btn_for_key = btn.clone();
        listen(&target, "keydown", move |ev| {
            let Ok(ke) = ev.dyn_into::<KeyboardEvent>() else {
                return;
            };
            let k = ke.key();
            if !matches!(k.as_str(), "ArrowRight" | "ArrowLeft" | "Home" | "End") {
                return;
            }
            let Ok(list) = runtime::id("people-methods").query_selector_all("[role=\"tab\"]")
            else {
                return;
            };
            let len = list.length() as i32;
            if len == 0 {
                return;
            }
            let mut cur = -1i32;
            for i in 0..list.length() {
                if let Some(item) = list.get(i) {
                    if item.is_same_node(Some(&btn_for_key)) {
                        cur = i as i32;
                        break;
                    }
                }
            }
            let next_idx = match k.as_str() {
                "ArrowRight" => (cur + 1).rem_euclid(len),
                "ArrowLeft" => (cur - 1).rem_euclid(len),
                "Home" => 0,
                "End" => len - 1,
                _ => -1,
            };
            if next_idx >= 0 {
                if let Some(next_node) = list.get(next_idx as u32) {
                    if let Ok(next_el) = next_node.dyn_into::<Element>() {
                        if let Some(conn) = next_el.get_attribute("data-connection") {
                            ke.prevent_default();
                            select_connect_method(&conn, true, true, false);
                        }
                    }
                }
            }
        });

        tab_nodes.push(btn);
    }
    replace_children(&tabs_container, &tab_nodes);
    set_hidden(&tabs_container, tabs.is_empty());
    set_hidden(&runtime::id("people-methods-empty"), !tabs.is_empty());

    let existing_container = runtime::id("people-existing-methods");
    let mut legacy_nodes: Vec<Element> = Vec::with_capacity(policy.legacy.len());
    for key in &policy.legacy {
        let Some((label, glyph)) = legacy_meta(key) else {
            continue;
        };
        let row = create_el("div", "people-nav", None);
        row.set_id(&format!("people-{key}-method"));
        let _ = row.set_attribute("data-connection", key);
        let body = create_el("span", "people-nav-text", None);
        let title_node = create_el("strong", "", None);
        set_localized_text(&title_node, label);
        let _ = body.append_child(&title_node);
        let _ = row.append_child(&create_icon(glyph));
        let _ = row.append_child(&body);
        legacy_nodes.push(row);
    }
    replace_children(&existing_container, &legacy_nodes);
    set_hidden(
        &runtime::id("people-legacy-methods"),
        policy.legacy.is_empty(),
    );

    let active_method = runtime::read("activeConnectMethod")
        .as_string()
        .unwrap_or_default();
    let preferred = if tabs.contains(&active_method.as_str()) {
        active_method.as_str()
    } else {
        tabs.first().copied().unwrap_or("")
    };
    let changed = preferred != active_method;
    select_connect_method(
        preferred,
        focused_tab_key.is_some() && tabs.contains(&preferred),
        refresh || changed,
        refresh || changed,
    );
}

fn replace_children(parent: &Element, items: &[Element]) {
    let args = Array::new_with_length(items.len() as u32);
    for (i, item) in items.iter().enumerate() {
        args.set(i as u32, item.clone().into());
    }
    if let Some(f) = get(parent, "replaceChildren").dyn_ref::<js_sys::Function>() {
        let _ = Reflect::apply(f, parent, &args);
    }
}

fn reset_swipe(keep_heading: bool) {
    let Some(mut swipe) = STATE.with(|s| s.borrow_mut().swipe.take()) else {
        return;
    };
    STATE.with(|s| {
        let mut st = s.borrow_mut();
        PeopleState::clear_swipe_motion(&mut swipe, &mut st.retired_on_finish);
    });

    for node in [&swipe.front, &swipe.under] {
        remove_style_prop(node, "translate");
        remove_style_prop(node, "opacity");
    }
    if let Some(profile) = swipe.profile.as_ref() {
        remove_style_prop(profile, "translate");
        remove_style_prop(profile, "--people-gutter");
        let _ = profile.remove_attribute("data-people-sliding");
    }
    if let Ok(Some(preview)) = swipe.under.query_selector(":scope > [data-action-preview]") {
        preview.remove();
    }
    remove_style_prop(&swipe.under, "top");
    set_hidden(&swipe.under, true);
    if let Some(html) = swipe.under.dyn_ref::<HtmlElement>() {
        html.set_inert(false);
    }
    let _ = swipe.under.remove_attribute("aria-hidden");

    if let Some(deck) = STATE.with(|s| s.borrow().deck.clone()) {
        let _ = deck.remove_attribute("data-people-sliding");
        for prop in ["--people-gutter", "--people-start", "--people-height"] {
            remove_style_prop(&deck, prop);
        }
        let _ = deck.remove_attribute("data-people-settling");
    }
    if let Some(scroll) = STATE.with(|s| s.borrow().scroll.clone()) {
        scroll.set_scroll_top(swipe.top as i32);
    }
    if !keep_heading {
        let heading = runtime::read("settingsHeading");
        let _ = call(&heading, "cancelPreview", &[]);
    }
}

fn change(next: &str, back: bool, animate: bool, id: Option<JsValue>) -> bool {
    let Some(next_key) = view_key(next) else {
        return false;
    };
    if !is_current_route() || !runtime::invoke("isOwner", &[]).is_truthy() {
        return false;
    }

    let (previous, previous_selected) = STATE.with(|s| {
        let mut st = s.borrow_mut();
        let prev = st.view;
        let prev_sel = st.selected.clone();
        if let Some(new_id) = id {
            if !new_id.is_null() && !new_id.is_undefined() {
                st.selected = Some(new_id);
            }
        }
        (prev, prev_sel)
    });

    if next_key == previous || !able(next_key) {
        STATE.with(|s| s.borrow_mut().selected = previous_selected);
        return false;
    }

    let scrolled = STATE
        .with(|s| s.borrow().scroll.clone())
        .map(|el| el.scroll_top() as f64)
        .unwrap_or(0.0);

    clean_view(previous);
    reset_swipe(false);

    let prev_motion = STATE.with(|s| {
        let mut st = s.borrow_mut();
        st.scrolls.insert(previous, scrolled);
        if !back {
            st.scrolls.remove(next_key);
        }
        st.active_view_motion.take()
    });
    if let Some(m) = prev_motion {
        let _ = call(&m, "cancel", &[]);
    }

    bump_page_version();

    let (heading_key, prev_opener_id) = STATE.with(|s| {
        let st = s.borrow();
        (
            st.views[next_key].heading,
            st.views.get(previous).and_then(|v| v.opener_id),
        )
    });
    let settings_heading = runtime::read("settingsHeading");
    let _ = call(
        &settings_heading,
        "setPeople",
        &[JsValue::from_str(heading_key), JsValue::from_bool(animate)],
    );

    STATE.with(|s| s.borrow_mut().view = next_key);
    set_hidden(&pane(previous), true);
    let next_pane = pane(next_key);
    set_hidden(&next_pane, false);

    prep(next_key);

    let restored_top = STATE.with(|s| s.borrow().scrolls.get(next_key).copied().unwrap_or(0.0));
    if let Some(scroll) = STATE.with(|s| s.borrow().scroll.clone()) {
        scroll.set_scroll_top(restored_top as i32);
    }

    let opener = if back {
        if previous == "detail" {
            previous_selected.as_ref().and_then(list_row)
        } else {
            prev_opener_id.and_then(runtime::find)
        }
    } else {
        None
    };
    let focus_target = opener
        .filter(|el| el.get_client_rects().length() > 0)
        .or_else(|| STATE.with(|s| s.borrow().title.clone()));
    if let Some(target) = focus_target {
        focus_no_scroll(&target);
    }

    if animate {
        let frames = Array::of2(
            &runtime::obj(&[
                (
                    "translate",
                    JsValue::from_str(if back { "-18px 0" } else { "18px 0" }),
                ),
                ("opacity", JsValue::from_f64(0.48)),
            ]),
            &runtime::obj(&[
                ("translate", JsValue::from_str("0 0")),
                ("opacity", JsValue::from_f64(1.0)),
            ]),
        );
        let motion = runtime::invoke(
            "inkMotion",
            &[next_pane.into(), frames.into(), JsValue::from_f64(190.0)],
        );
        STATE.with(|s| {
            s.borrow_mut().active_view_motion = if motion.is_truthy() {
                Some(motion)
            } else {
                None
            };
        });
    }

    if next_key == "list" {
        STATE.with(|s| s.borrow_mut().selected = None);
    }
    true
}

fn can_back() -> bool {
    is_current_route()
        && STATE.with(|s| {
            let st = s.borrow();
            st.views.get(st.view).and_then(|v| v.parent).is_some()
        })
}

fn back_nav(animate: bool) -> bool {
    let parent = STATE.with(|s| {
        let st = s.borrow();
        st.views.get(st.view).and_then(|v| v.parent)
    });
    match parent {
        Some(target) => change(target, true, animate, None),
        None => false,
    }
}

fn reduced_motion() -> bool {
    let media = runtime::read("reducedInkMotion");
    get(&media, "matches").is_truthy()
}

fn animate_el(el: &Element, frames: &Array, timing: &JsValue) -> Option<JsValue> {
    let anim = call(
        el.as_ref(),
        "animate",
        &[frames.clone().into(), timing.clone()],
    );
    if anim.is_truthy() {
        Some(anim)
    } else {
        None
    }
}

fn preview_swipe(distance: f64) {
    if !can_back() || reduced_motion() || document().hidden() {
        return;
    }
    let deck = match STATE.with(|s| s.borrow().deck.clone()) {
        Some(d) => d,
        None => return,
    };
    let Some(scroll) = STATE.with(|s| s.borrow().scroll.clone()) else {
        return;
    };
    let client_width = scroll.client_width() as f64;
    if client_width <= 0.0 || !get(deck.as_ref(), "animate").is_truthy() {
        return;
    }

    let has_motion = STATE.with(|s| {
        s.borrow()
            .swipe
            .as_ref()
            .and_then(|sw| sw.motion.as_ref())
            .is_some()
    });
    if has_motion {
        return;
    }

    let needs_init = STATE.with(|s| s.borrow().swipe.is_none());
    if needs_init {
        let (prev_motion, cur_view, target_view) = STATE.with(|s| {
            let mut st = s.borrow_mut();
            let pm = st.active_view_motion.take();
            let cv = st.view;
            let tv = st.views[cv].parent;
            (pm, cv, tv)
        });
        if let Some(m) = prev_motion {
            let _ = call(&m, "cancel", &[]);
        }
        let Some(target_view) = target_view else {
            return;
        };
        let front = pane(cur_view);
        let under = pane(target_view);
        let top = scroll.scroll_top() as f64;
        let profile_node = runtime::id("people-profile");
        let slide_profile = target_view == "list" && !profile_node.has_attribute("hidden");
        let viewport = scroll.get_bounding_client_rect();
        let bounds = deck.get_bounding_client_rect();
        let profile = profile_node.get_bounding_client_rect();
        let gutter = (client_width - bounds.width()) / 2.0;
        // Clip both pages to the viewport, or to the area below the sticky identity.
        let start = if target_view == "list" {
            viewport.top()
        } else {
            profile.bottom()
        };
        let (heading, restored) = STATE.with(|s| {
            let st = s.borrow();
            (
                st.views[target_view].heading,
                st.scrolls.get(target_view).copied().unwrap_or_default(),
            )
        });
        begin_back_heading(heading, false);
        set_style_prop(&deck, "--people-gutter", &format!("{gutter}px"));
        set_style_prop(
            &deck,
            "--people-start",
            &format!("{}px", start - bounds.top()),
        );
        set_style_prop(
            &deck,
            "--people-height",
            &format!("{}px", (viewport.bottom() - start).max(0.0)),
        );
        let offset = if slide_profile {
            profile.top() - bounds.top()
        } else {
            0.0
        };
        // The controls live in the profile on detail, but must travel with the
        // returning page while the identity stays fixed on its children.
        let actions = if target_view == "detail" {
            profile_node
                .query_selector(".agent-actions")
                .ok()
                .flatten()
                .and_then(|node| node.clone_node_with_deep(true).ok())
                .and_then(|node| node.dyn_into::<Element>().ok())
        } else {
            None
        };
        let action_offset = if let Some(actions) = actions {
            let _ = actions.set_attribute("data-action-preview", "");
            set_hidden(&actions, false);
            let _ = under.prepend_with_node_1(&actions);
            8.0
        } else {
            0.0
        };
        set_style_prop(
            &under,
            "top",
            &format!("{}px", top + offset - restored - action_offset),
        );
        if let Some(html) = under.dyn_ref::<HtmlElement>() {
            html.set_inert(true);
        }
        let _ = under.set_attribute("aria-hidden", "true");
        let _ = deck.set_attribute("data-people-sliding", "");
        if slide_profile {
            set_style_prop(&profile_node, "--people-gutter", &format!("{gutter}px"));
            let _ = profile_node.set_attribute("data-people-sliding", "");
        }
        set_hidden(&under, false);
        STATE.with(|s| {
            s.borrow_mut().swipe = Some(SwipeState {
                front,
                under,
                profile: if slide_profile {
                    Some(profile_node)
                } else {
                    None
                },
                top,
                progress: 0.0,
                motion: None,
                under_motion: None,
                profile_motion: None,
                on_finish: None,
            });
        });
    }

    let progress = (distance / client_width).clamp(0.0, 1.0);
    seek_back_heading(progress);
    STATE.with(|s| {
        if let Some(sw) = s.borrow_mut().swipe.as_mut() {
            sw.progress = progress;
            set_style_prop(&sw.front, "translate", &format!("{}% 0", progress * 100.0));
            if let Some(profile) = sw.profile.as_ref() {
                set_style_prop(profile, "translate", &format!("{}% 0", progress * 100.0));
            }
            set_style_prop(
                &sw.under,
                "translate",
                &format!("{}% 0", (progress - 1.0) * 17.0),
            );
            set_style_prop(&sw.under, "opacity", &format!("{}", 0.82 + 0.18 * progress));
        }
    });
}

fn settle_swipe(accepted: bool) {
    let end = if accepted { 1.0 } else { 0.0 };
    let snapshot = STATE.with(|s| {
        let st = s.borrow();
        let sw = st.swipe.as_ref()?;
        Some((
            sw.front.clone(),
            sw.under.clone(),
            sw.profile.clone(),
            sw.progress,
        ))
    });

    let Some((front, under, profile, progress)) = snapshot else {
        reset_swipe(false);
        if accepted {
            back_nav(false);
        }
        return;
    };
    if reduced_motion() || document().hidden() || (end - progress).abs() == 0.0 {
        reset_swipe(false);
        if accepted {
            back_nav(false);
        }
        return;
    }

    if let Some(deck) = STATE.with(|s| s.borrow().deck.clone()) {
        let _ = deck.set_attribute("data-people-settling", "");
    }
    let duration = 110.0 + 170.0 * (end - progress).abs();
    let timing = runtime::obj(&[
        ("duration", JsValue::from_f64(duration)),
        ("easing", JsValue::from_str("cubic-bezier(.2,.78,.26,1)")),
        ("fill", JsValue::from_str("forwards")),
    ]);

    settle_back_heading(progress, end, &timing);

    let front_frames = Array::of2(
        &runtime::obj(&[(
            "translate",
            JsValue::from_str(&format!("{}% 0", progress * 100.0)),
        )]),
        &runtime::obj(&[(
            "translate",
            JsValue::from_str(&format!("{}% 0", end * 100.0)),
        )]),
    );
    let under_frames = Array::of2(
        &runtime::obj(&[
            (
                "translate",
                JsValue::from_str(&format!("{}% 0", (progress - 1.0) * 17.0)),
            ),
            ("opacity", JsValue::from_f64(0.82 + 0.18 * progress)),
        ]),
        &runtime::obj(&[
            (
                "translate",
                JsValue::from_str(&format!("{}% 0", (end - 1.0) * 17.0)),
            ),
            ("opacity", JsValue::from_f64(0.82 + 0.18 * end)),
        ]),
    );

    let motion = animate_el(&front, &front_frames, &timing);
    let profile_motion = profile
        .as_ref()
        .and_then(|el| animate_el(el, &front_frames, &timing));
    let under_motion = animate_el(&under, &under_frames, &timing);

    let on_finish = Closure::wrap(Box::new(move || {
        reset_swipe(false);
        if accepted {
            back_nav(false);
        }
    }) as Box<dyn FnMut()>);

    if let Some(ref m) = motion {
        set(m, "onfinish", on_finish.as_ref());
        STATE.with(|s| {
            if let Some(sw) = s.borrow_mut().swipe.as_mut() {
                sw.motion = motion;
                sw.profile_motion = profile_motion;
                sw.under_motion = under_motion;
                sw.on_finish = Some(on_finish);
            }
        });
    } else {
        reset_swipe(false);
        if accepted {
            back_nav(false);
        }
    }
}

fn update_status(key: Option<String>) {
    let status_el = runtime::id("people-status");
    let reload_hidden = key.as_deref() != Some("people.loadFailed");

    let need_bind = STATE.with(|s| {
        let mut st = s.borrow_mut();
        st.status_key = key.clone();
        if st.status_locale_bound {
            false
        } else {
            st.status_locale_bound = true;
            true
        }
    });
    if need_bind {
        let target = status_el.clone();
        on_locale(&status_el, move || {
            let current = STATE.with(|s| s.borrow().status_key.clone());
            if let Some(k) = current {
                target.set_text_content(Some(&t(&k)));
            }
        });
    }

    match key {
        Some(k) => {
            let _ = status_el.set_attribute("data-ui-label", "");
            status_el.set_text_content(Some(&t(&k)));
        }
        None => {
            let _ = status_el.remove_attribute("data-ui-label");
            status_el.set_text_content(Some(""));
        }
    }
    set_hidden(&runtime::id("people-reload"), reload_hidden);
}

fn reset_people() {
    reset_swipe(false);
    let prev_motion = STATE.with(|s| s.borrow_mut().active_view_motion.take());
    if let Some(m) = prev_motion {
        let _ = call(&m, "cancel", &[]);
    }
    clear_muse_panel();
    runtime::invoke("resetLegacyRoomKeys", &[]);
    runtime::write("activeConnectMethod", &JsValue::from_str(""));

    let cur_view = STATE.with(|s| {
        let mut st = s.borrow_mut();
        let prev = st.view;
        st.view = "list";
        st.records = Map::new();
        st.selected = None;
        st.ready = false;
        st.scrolls.clear();
        prev
    });
    set_hidden(&pane(cur_view), true);
    set_hidden(&pane("list"), false);

    let settings_view = runtime::read("settingsView");
    let _ = call(
        &settings_view,
        "peopleHeading",
        &[JsValue::from_str("settings.participants")],
    );
    runtime::invoke("paintPeopleProfile", &[]);

    if let Ok(nodes) = document().query_selector_all(
        "#people-local-actions,#people-default-permission,#people-management-toggle",
    ) {
        for i in 0..nodes.length() {
            if let Some(el) = nodes.get(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                replace_children(&el, &[]);
            }
        }
    }
    set_hidden(&runtime::id("people-ai"), true);
    set_hidden(&runtime::id("people-audit-open"), true);
    set_hidden(&runtime::id("people-reload"), true);
    update_status(None);
}

fn label_row(row: &Element, p: &JsValue) {
    let public_id = runtime::invoke("publicID", std::slice::from_ref(p));
    let key_arr = Array::new();
    key_arr.push(&get(p, "display_name"));
    key_arr.push(&public_id);
    key_arr.push(&get(p, "role"));
    key_arr.push(&get(p, "disabled"));
    key_arr.push(&get(p, "agent_type"));
    let key = js_sys::JSON::stringify(&key_arr)
        .ok()
        .and_then(|s| s.as_string())
        .unwrap_or_default();

    if row.get_attribute("data-label").as_deref() == Some(key.as_str()) {
        return;
    }
    let _ = row.set_attribute("data-label", &key);

    let who = create_el("span", "people-name", None);
    let display_name = get(p, "display_name").as_string().unwrap_or_default();
    let name = create_el("strong", "", Some(&display_name));
    let _ = name.set_attribute("dir", "auto");
    let handle_text = format!("@{}", public_id.as_string().unwrap_or_default());
    let address = create_el("bdi", "", Some(&handle_text));
    let _ = who.append_child(&name);
    let _ = who.append_child(&address);

    let role = get(p, "role").as_string();
    let is_agent = role.as_deref() == Some("agent");
    let is_owner = role.as_deref() == Some("owner");
    let disabled = get(p, "disabled").is_truthy();

    if is_agent {
        let badge = build_agent_type_badge(get(p, "agent_type").as_string());
        let _ = who.append_child(&badge);
    }

    let mut status_node: Option<Element> = None;
    if is_owner || disabled {
        let pill = create_el("span", "people-pill", None);
        set_localized_text(
            &pill,
            if disabled {
                "participants.disabled"
            } else {
                "common.owner"
            },
        );
        status_node = Some(pill);
    }

    if !is_owner {
        let arrow = create_icon("back-icon");
        let _ = arrow.class_list().add_1("people-next");
        status_node = Some(match status_node {
            Some(pill) => {
                let state = create_el("span", "people-row-state", None);
                let _ = state.append_child(&pill);
                let _ = state.append_child(&arrow);
                state
            }
            None => arrow,
        });
    }

    let portrait_val = runtime::invoke("portrait", &[get(p, "id")]);
    let mut children = Vec::with_capacity(3);
    if let Ok(portrait_el) = portrait_val.dyn_into::<Element>() {
        children.push(portrait_el);
    }
    children.push(who);
    if let Some(st) = status_node {
        children.push(st);
    }
    replace_children(row, &children);
}

fn render_list(root: &Element, rows: &[JsValue]) {
    let mut remaining: HashMap<String, Element> = HashMap::new();
    let children = root.children();
    for i in 0..children.length() {
        if let Some(node) = children.item(i) {
            if let Some(pid) = node.get_attribute("data-person-id") {
                remaining.insert(pid, node);
            }
        }
    }

    for (idx, p) in rows.iter().enumerate() {
        let pid = get(p, "id");
        let pid_str = pid.as_string().unwrap_or_default();
        let node = match remaining.remove(&pid_str) {
            Some(existing) => existing,
            None => {
                let role = get(p, "role").as_string();
                let created = if role.as_deref() == Some("owner") {
                    create_el("div", "people-row owner-row", None)
                } else {
                    let btn = create_el("button", "people-row", None);
                    if let Some(b) = btn.dyn_ref::<web_sys::HtmlButtonElement>() {
                        b.set_type("button");
                    }
                    let btn_for_click = btn.clone();
                    let id_for_click = pid.clone();
                    listen(&btn, "click", move |_| {
                        let id_copy = id_for_click.clone();
                        run_sync(
                            move || {
                                JsValue::from_bool(change("detail", false, true, Some(id_copy)))
                            },
                            Some(&btn_for_click),
                        );
                    });
                    let _ = btn.set_attribute("aria-controls", "people-detail");
                    btn
                };
                let _ = created.set_attribute("data-person-id", &pid_str);
                created
            }
        };

        let current_at_idx = root.children().item(idx as u32);
        if current_at_idx.as_ref() != Some(&node) {
            let _ = root.insert_before(&node, current_at_idx.as_deref());
        }
        label_row(&node, p);
    }

    for (_, leftover) in remaining {
        leftover.remove();
    }
}

fn clone_with_role(src: &JsValue, role: &str) -> JsValue {
    let out = Object::new();
    if src.is_object() && !src.is_null() {
        let _ = Object::assign(&out, src.unchecked_ref());
    }
    let _ = Reflect::set(&out, &JsValue::from_str("role"), &JsValue::from_str(role));
    out.into()
}

fn array_to_vec(val: &JsValue) -> Vec<JsValue> {
    if !Array::is_array(val) {
        return Vec::new();
    }
    let arr = val.clone().unchecked_into::<Array>();
    (0..arr.length()).map(|i| arr.get(i)).collect()
}

fn draw(members: JsValue, agents: JsValue) {
    let me = runtime::read("me");
    let owner = clone_with_role(&me, "owner");
    let human: Vec<JsValue> = array_to_vec(&members)
        .into_iter()
        .map(|x| clone_with_role(&x, "member"))
        .collect();
    let mut bots: Vec<JsValue> = array_to_vec(&agents)
        .into_iter()
        .map(|x| clone_with_role(&x, "agent"))
        .collect();
    bots.sort_by_key(|a| if get(a, "disabled").is_truthy() { 1 } else { 0 });

    let mut owner_and_human = Vec::with_capacity(1 + human.len());
    owner_and_human.push(owner.clone());
    owner_and_human.extend(human.iter().cloned());

    let records = Map::new();
    for item in owner_and_human.iter().chain(bots.iter()) {
        records.set(&get(item, "id"), item);
    }

    STATE.with(|s| {
        let mut st = s.borrow_mut();
        st.records = records;
        st.ready = true;
    });

    render_list(&runtime::id("members"), &owner_and_human);
    render_list(&runtime::id("roster"), &bots);
    set_hidden(&runtime::id("membership"), false);
    set_hidden(&runtime::id("people-ai"), false);
    set_hidden(&runtime::id("people-audit-open"), false);
    set_hidden(&runtime::id("people-no-ai"), !bots.is_empty());
    update_status(None);

    let (has_selected, cur_view) = STATE.with(|s| {
        let st = s.borrow();
        (st.selected.is_some(), st.view)
    });
    if has_selected && !able(cur_view) {
        change("list", true, false, None);
        return;
    }

    update_identity(cur_view);
    if cur_view == "connect" {
        if let Some(p) = current_person() {
            connection_methods(&p, false);
        }
    }
    if cur_view == "permissions" {
        if let Some(p) = current_person() {
            runtime::invoke("defaultPermission", std::slice::from_ref(&p));
            runtime::invoke("delegatedPermission", &[p]);
        }
    }
}

#[wasm_bindgen]
pub struct PeopleHandle;

#[wasm_bindgen]
impl PeopleHandle {
    pub fn draw(&self, members: JsValue, agents: JsValue) {
        draw(members, agents);
    }

    pub fn reset(&self) {
        reset_people();
    }

    pub fn status(&self, key: JsValue) {
        let opt = key.as_string().filter(|s| !s.is_empty());
        update_status(opt);
    }

    pub fn preview(&self, distance: f64) {
        preview_swipe(distance);
    }

    pub fn settle(&self, accepted: bool) {
        settle_swipe(accepted);
    }

    #[wasm_bindgen(js_name = resetSwipe)]
    pub fn reset_swipe(&self, opts: JsValue) {
        let keep_heading = get(&opts, "keepHeading").is_truthy();
        reset_swipe(keep_heading);
    }

    pub fn back(&self, animate: JsValue) -> bool {
        let anim = if animate.is_undefined() {
            true
        } else {
            animate.is_truthy()
        };
        back_nav(anim)
    }

    #[wasm_bindgen(js_name = canBack)]
    pub fn can_back(&self) -> bool {
        can_back()
    }

    #[wasm_bindgen(js_name = openInboxFromDetail)]
    pub fn open_inbox_from_detail(&self) -> bool {
        STATE.with(|s| {
            if let Some(v) = s.borrow_mut().views.get_mut("inbox") {
                v.parent = Some("detail");
                v.opener_id = Some("people-inbox-open");
            }
        });
        change("inbox", false, true, None)
    }

    #[wasm_bindgen(js_name = selectConnectMethod)]
    pub fn select_connect_method(&self, method: JsValue, opts: JsValue) {
        let m = method.as_string().unwrap_or_default();
        let focus_tab = get(&opts, "focusTab").is_truthy();
        let reload_raw = get(&opts, "reload");
        let reload = if reload_raw.is_undefined() {
            true
        } else {
            reload_raw.is_truthy()
        };
        let force = get(&opts, "force").is_truthy();
        select_connect_method(&m, focus_tab, reload, force);
    }

    pub fn person(&self) -> JsValue {
        current_person().unwrap_or(JsValue::UNDEFINED)
    }

    #[wasm_bindgen(js_name = selectedView)]
    pub fn selected_view(&self) -> String {
        current_view().to_string()
    }

    #[wasm_bindgen(getter)]
    pub fn settling(&self) -> bool {
        STATE.with(|s| {
            s.borrow()
                .swipe
                .as_ref()
                .and_then(|sw| sw.motion.as_ref())
                .is_some()
        })
    }

    #[wasm_bindgen(getter)]
    pub fn ready(&self) -> bool {
        STATE.with(|s| s.borrow().ready)
    }
}

pub fn install_people() -> PeopleHandle {
    let deck = runtime::id("people-deck");
    let scroll = runtime::id("agents")
        .query_selector(".content")
        .ok()
        .flatten();
    let title = runtime::id("settings-title");

    let (should_bind, openers) = STATE.with(|s| {
        let mut st = s.borrow_mut();
        st.deck = Some(deck);
        st.scroll = scroll;
        st.title = Some(title);
        let first = !st.installed;
        st.installed = true;
        let list: Vec<(&'static str, &'static str)> = st
            .views
            .iter()
            .filter_map(|(&k, v)| v.opener_id.map(|id| (k, id)))
            .collect();
        (first, list)
    });

    if should_bind {
        for (view, opener_id) in openers {
            if let Some(btn) = runtime::find(opener_id) {
                listen(&btn, "click", move |_| {
                    change(view, false, true, None);
                });
            }
        }

        if let Some(reload_btn) = runtime::find("people-reload") {
            let btn_copy = reload_btn.clone();
            listen(&reload_btn, "click", move |_| {
                run_sync(|| runtime::invoke("loadAgents", &[]), Some(&btn_copy));
            });
        }

        let phone = runtime::read("phone");
        if let Some(mql) = phone.dyn_ref::<MediaQueryList>() {
            listen(mql.as_ref(), "change", |_| {
                reset_swipe(false);
            });
        }

        let doc = document();
        listen(doc.as_ref(), "visibilitychange", |_| {
            if document().hidden() {
                reset_swipe(false);
            }
        });
    }

    PeopleHandle
}
