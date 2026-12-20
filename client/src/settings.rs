mod archive;
mod i18n;

use crate::dom::{call, document, listen, on_locale, set, t, ui};
use archive::{
    create_archive, dispose as dispose_archive, render as render_archive, snapshot,
    update as update_archive, ArchiveState,
};
use i18n::{
    bind_ink_actions, bind_static_attrs, bind_template_texts, by_id, form_action_glyph,
    refresh_static_i18n, svg_icon, AttrBinding, InkActionBinding, TextBinding,
};
use js_sys::{Function, Object};
use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlElement, HtmlSelectElement, HtmlTemplateElement};

const TEMPLATE_HTML: &str = include_str!("settings/template.html");

struct PageEntry {
    id: &'static str,
    title: &'static str,
    trigger: Option<&'static str>,
    icon: Option<&'static str>,
    owner: Option<bool>,
}

const PAGES: &[PageEntry] = &[
    PageEntry {
        id: "settings",
        title: "settings.title",
        trigger: None,
        icon: None,
        owner: None,
    },
    PageEntry {
        id: "agents",
        title: "settings.participants",
        trigger: Some("manage-people"),
        icon: Some("people"),
        owner: Some(true),
    },
    PageEntry {
        id: "settings-notifications",
        title: "push.title",
        trigger: Some("open-settings-notifications"),
        icon: Some("bell-icon"),
        owner: Some(false),
    },
    PageEntry {
        id: "settings-security",
        title: "settings.security",
        trigger: Some("open-settings-security"),
        icon: Some("lock-icon"),
        owner: Some(false),
    },
    PageEntry {
        id: "settings-archive",
        title: "settings.archive",
        trigger: Some("open-settings-archive"),
        icon: Some("archive-icon"),
        owner: Some(true),
    },
    PageEntry {
        id: "settings-data",
        title: "settings.data",
        trigger: Some("open-settings-data"),
        icon: Some("download-icon"),
        owner: Some(true),
    },
];

const NAV_ORDER: &[&str] = &[
    "settings-notifications",
    "settings-security",
    "agents",
    "settings-archive",
    "settings-data",
];

const LANGUAGE_NAMES: &[(&str, &str)] = &[
    ("en", "English"),
    ("ja", "日本語"),
    ("zh-Hans", "简体中文"),
    ("zh-Hant", "繁體中文"),
    ("es", "Español"),
    ("pt-BR", "Português (Brasil)"),
];

fn page_title(page_id: &str) -> &'static str {
    PAGES
        .iter()
        .find(|p| p.id == page_id)
        .map(|p| p.title)
        .unwrap_or("settings.title")
}

fn find_page(page_id: &str) -> Option<&'static PageEntry> {
    PAGES.iter().find(|p| p.id == page_id)
}

#[wasm_bindgen(js_name = getSettingsPages)]
pub fn get_settings_pages() -> JsValue {
    let root = Object::new();
    for page in PAGES {
        let entry = Object::new();
        set(entry.as_ref(), "title", &JsValue::from_str(page.title));
        if let Some(trigger) = page.trigger {
            set(entry.as_ref(), "trigger", &JsValue::from_str(trigger));
        }
        if let Some(icon) = page.icon {
            set(entry.as_ref(), "icon", &JsValue::from_str(icon));
        }
        if let Some(owner) = page.owner {
            set(entry.as_ref(), "owner", &JsValue::from_bool(owner));
        }
        set(root.as_ref(), page.id, entry.as_ref());
    }
    root.into()
}

struct SettingsState {
    route: Option<String>,
    passkey_add_label: String,
    key_status_fn: Option<Function>,
    release_label: String,
    people_heading: String,
    disposed: bool,

    shade: Option<Element>,
    card: Option<Element>,
    mark: Option<Element>,
    back_btn: Option<HtmlElement>,
    title_label: Option<Element>,
    panes: Vec<(&'static str, HtmlElement)>,
    passkey_btn: Option<Element>,
    passkey_span: Option<Element>,
    key_status_el: Option<Element>,
    release_span: Option<Element>,
    language_select: Option<HtmlSelectElement>,
    system_option: Option<Element>,

    text_bindings: Vec<TextBinding>,
    attr_bindings: Vec<AttrBinding>,
    ink_bindings: Vec<InkActionBinding>,
    archive: Rc<RefCell<ArchiveState>>,
}

impl SettingsState {
    fn sync_route(&self) {
        if self.disposed {
            return;
        }
        let is_root = self.route.as_deref() == Some("settings");
        if let Some(mark) = &self.mark {
            if is_root {
                mark.set_attribute("data-settings-root", "")
                    .expect("set data-settings-root");
            } else {
                mark.remove_attribute("data-settings-root")
                    .expect("remove data-settings-root");
            }
        }
        if let Some(back_btn) = &self.back_btn {
            back_btn.set_hidden(self.route.is_none() || is_root);
        }
        self.sync_title();
        for (id, pane) in &self.panes {
            pane.set_hidden(self.route.as_deref() != Some(*id));
        }
    }

    fn sync_title(&self) {
        if self.disposed {
            return;
        }
        if let Some(title_label) = &self.title_label {
            let text = match self.route.as_deref() {
                Some("agents") => t(&self.people_heading),
                Some(id) => t(page_title(id)),
                None => t("settings.title"),
            };
            title_label.set_text_content(Some(&text));
        }
    }

    fn sync_passkey(&self) {
        if self.disposed {
            return;
        }
        let initial = self.passkey_add_label == "security.addPasskey";
        let label = t(&self.passkey_add_label);
        if let Some(btn) = &self.passkey_btn {
            if initial {
                btn.set_attribute("class", "ink-action")
                    .expect("passkey class");
            } else {
                btn.remove_attribute("class").expect("remove passkey class");
            }
            btn.set_attribute("aria-label", &label)
                .expect("passkey aria-label");
            btn.set_attribute("title", &label).expect("passkey title");
        }
        if let Some(span) = &self.passkey_span {
            if initial {
                span.set_attribute("class", "ink-action-label")
                    .expect("span class");
            } else {
                span.remove_attribute("class").expect("remove span class");
            }
            span.set_text_content(Some(&label));
        }
    }

    fn sync_key_status(&self) {
        if self.disposed {
            return;
        }
        let Some(el) = &self.key_status_el else {
            return;
        };
        let text = self
            .key_status_fn
            .as_ref()
            .and_then(|f| f.call0(&JsValue::NULL).ok())
            .and_then(|v| v.as_string())
            .unwrap_or_default();
        el.set_text_content(Some(&text));
    }

    fn sync_release_label(&self) {
        if self.disposed {
            return;
        }
        if let Some(span) = &self.release_span {
            span.set_text_content(Some(&t(&self.release_label)));
        }
    }

    fn sync_language(&self) {
        if self.disposed {
            return;
        }
        if let Some(opt) = &self.system_option {
            opt.set_text_content(Some(&t("settings.systemLanguage")));
        }
        if let Some(select) = &self.language_select {
            let pref = call(&ui(), "localePreference", &[])
                .as_string()
                .unwrap_or_else(|| "system".to_string());
            select.set_value(&pref);
        }
    }

    fn refresh_locale(&self) {
        if self.disposed {
            return;
        }
        refresh_static_i18n(&self.text_bindings, &self.attr_bindings, &self.ink_bindings);
        self.sync_title();
        self.sync_passkey();
        self.sync_key_status();
        self.sync_release_label();
        self.sync_language();
        render_archive(&self.archive);
    }

    fn clear_refs(&mut self) {
        self.disposed = true;
        dispose_archive(&self.archive);
        if let Some(shade) = self.shade.take() {
            shade.remove();
        }
        if let Some(card) = self.card.take() {
            card.remove();
        }
        self.mark = None;
        self.back_btn = None;
        self.title_label = None;
        self.panes.clear();
        self.passkey_btn = None;
        self.passkey_span = None;
        self.key_status_el = None;
        self.key_status_fn = None;
        self.release_span = None;
        self.language_select = None;
        self.system_option = None;
        self.text_bindings.clear();
        self.attr_bindings.clear();
        self.ink_bindings.clear();
    }
}

#[wasm_bindgen(js_name = mountSettings)]
pub fn mount_settings(host: Element, actions: JsValue) -> JsValue {
    let doc = document();
    let tpl: HtmlTemplateElement = doc
        .create_element("template")
        .expect("create template")
        .unchecked_into();
    tpl.set_inner_html(TEMPLATE_HTML);
    let frag = tpl.content();

    let mut text_bindings = bind_template_texts(&frag);
    let attr_bindings = bind_static_attrs(&frag);
    let ink_bindings = bind_ink_actions(&frag);

    // Populate navigation links from the shared PAGES definition.
    let nav = frag
        .query_selector(".settings-nav")
        .ok()
        .flatten()
        .expect("settings-nav missing");
    for page_id in NAV_ORDER {
        let Some(page) = find_page(page_id) else {
            continue;
        };
        let trigger = page.trigger.expect("nav trigger");
        let icon = page.icon.expect("nav icon");
        let btn = doc.create_element("button").expect("nav button");
        btn.set_attribute("id", trigger).expect("nav id");
        if page.owner == Some(true) {
            btn.set_attribute("data-owner", "").expect("nav owner");
        }
        btn.set_attribute("type", "button").expect("nav type");
        btn.set_attribute("aria-controls", page.id)
            .expect("nav aria-controls");
        btn.append_child(&svg_icon(&format!("#{icon}"), "icon", true))
            .expect("nav icon");
        let span = doc.create_element("span").expect("nav span");
        let text = doc.create_text_node(&t(page.title));
        span.append_child(&text).expect("nav text");
        text_bindings.push(TextBinding {
            node: text,
            key: page.title.to_string(),
        });
        btn.append_child(&span).expect("append span");
        btn.append_child(&svg_icon("#back-icon", "icon settings-next", true))
            .expect("nav next icon");
        let actions_clone = actions.clone();
        let target_id = page.id;
        listen(btn.unchecked_ref(), "click", move |_event| {
            call(&actions_clone, "open", &[JsValue::from_str(target_id)]);
        });
        nav.append_child(&btn).expect("append nav button");
    }

    // Populate language selector options.
    let language_select: HtmlSelectElement = by_id(&frag, "app-language").unchecked_into();
    let system_option = doc.create_element("option").expect("system option");
    system_option
        .set_attribute("value", "system")
        .expect("system value");
    system_option.set_text_content(Some(&t("settings.systemLanguage")));
    language_select
        .append_child(&system_option)
        .expect("append system option");
    for &(tag, label) in LANGUAGE_NAMES {
        let opt = doc.create_element("option").expect("lang option");
        opt.set_attribute("value", tag).expect("opt value");
        opt.set_attribute("lang", tag).expect("opt lang");
        opt.set_text_content(Some(label));
        language_select.append_child(&opt).expect("append lang opt");
    }
    let initial_pref = call(&ui(), "localePreference", &[])
        .as_string()
        .unwrap_or_else(|| "system".to_string());
    language_select.set_value(&initial_pref);
    let lang_select_for_change = language_select.clone();
    listen(language_select.unchecked_ref(), "change", move |_event| {
        let val = lang_select_for_change.value();
        call(&ui(), "setLocalePreference", &[JsValue::from_str(&val)]);
    });

    // Build passkey-add button inner glyph + dynamic label span.
    let passkey_btn = by_id(&frag, "passkey-add");
    passkey_btn
        .append_child(&form_action_glyph("passkey-add"))
        .expect("passkey glyph");
    let passkey_span = doc.create_element("span").expect("passkey span");
    passkey_btn
        .append_child(&passkey_span)
        .expect("append passkey span");

    // Capture stable node references before appending fragment to host.
    let shade = frag
        .query_selector(".layer-shade")
        .ok()
        .flatten()
        .expect("layer-shade missing");
    let card = by_id(&frag, "manage-card");
    let mark = by_id(&frag, "settings-mark");
    let back_btn: HtmlElement = by_id(&frag, "manage-back").unchecked_into();
    let close_btn = by_id(&frag, "close-manage");
    let title_label = by_id(&frag, "settings-title-label");
    let key_status_el = by_id(&frag, "key-status");
    let release_btn = by_id(&frag, "apply-release");
    let release_span = release_btn
        .query_selector("span")
        .ok()
        .flatten()
        .expect("apply-release span missing");
    let archive_status = by_id(&frag, "archive-status");
    let archive_list = frag
        .query_selector("#archived-rooms .archive-list")
        .ok()
        .flatten()
        .expect("archive-list missing");

    let panes = PAGES
        .iter()
        .map(|p| (p.id, by_id(&frag, p.id).unchecked_into::<HtmlElement>()))
        .collect::<Vec<_>>();

    // Wire header back/close buttons.
    {
        let actions_back = actions.clone();
        listen(back_btn.unchecked_ref(), "click", move |_event| {
            call(&actions_back, "back", &[]);
        });
        let actions_close = actions.clone();
        listen(close_btn.unchecked_ref(), "click", move |_event| {
            call(&actions_close, "close", &[]);
        });
    }

    let archive = create_archive(archive_status, archive_list, actions);

    // Mount into host.
    host.append_child(&frag).expect("mount settings fragment");

    let state = Rc::new(RefCell::new(SettingsState {
        route: None,
        passkey_add_label: "security.addPasskey".to_string(),
        key_status_fn: None,
        release_label: "release.check".to_string(),
        people_heading: "settings.participants".to_string(),
        disposed: false,
        shade: Some(shade),
        card: Some(card.clone()),
        mark: Some(mark),
        back_btn: Some(back_btn),
        title_label: Some(title_label),
        panes,
        passkey_btn: Some(passkey_btn),
        passkey_span: Some(passkey_span),
        key_status_el: Some(key_status_el),
        release_span: Some(release_span),
        language_select: Some(language_select),
        system_option: Some(system_option),
        text_bindings,
        attr_bindings,
        ink_bindings,
        archive,
    }));

    // Initial synchronous paint for dynamic controls.
    {
        let s = state.borrow();
        s.sync_route();
        s.sync_passkey();
        s.sync_key_status();
        s.sync_release_label();
    }

    // Re-localize in place when the active locale changes.
    // Holds Rc so the mounted settings UI stays reactive even if the caller
    // drops the handle; clear_refs() breaks the cycle on dispose().
    {
        let s = Rc::clone(&state);
        on_locale(&card, move || {
            s.borrow().refresh_locale();
        });
    }

    let handle = Object::new();

    // route()
    {
        let s = Rc::clone(&state);
        let f = Closure::<dyn FnMut() -> JsValue>::new(move || match s.borrow().route.as_deref() {
            Some(r) => JsValue::from_str(r),
            None => JsValue::UNDEFINED,
        });
        set(handle.as_ref(), "route", &f.into_js_value());
    }

    // archiveState()
    {
        let s = Rc::clone(&state);
        let f = Closure::<dyn FnMut() -> JsValue>::new(move || {
            let archive = Rc::clone(&s.borrow().archive);
            snapshot(&archive)
        });
        set(handle.as_ref(), "archiveState", &f.into_js_value());
    }

    // peopleHeading(key)
    {
        let s = Rc::clone(&state);
        let f = Closure::<dyn FnMut(JsValue)>::new(move |key: JsValue| {
            let Some(key) = key.as_string() else {
                return;
            };
            let mut st = s.borrow_mut();
            if st.disposed {
                return;
            }
            st.people_heading = key;
            st.sync_title();
        });
        set(handle.as_ref(), "peopleHeading", &f.into_js_value());
    }

    // updateArchive(next)
    {
        let s = Rc::clone(&state);
        let f = Closure::<dyn FnMut(JsValue)>::new(move |next: JsValue| {
            let archive = Rc::clone(&s.borrow().archive);
            update_archive(&archive, &next);
        });
        set(handle.as_ref(), "updateArchive", &f.into_js_value());
    }

    // keyStatus(next?)
    {
        let s = Rc::clone(&state);
        let f = Closure::<dyn FnMut(JsValue)>::new(move |next: JsValue| {
            let mut st = s.borrow_mut();
            if st.disposed {
                return;
            }
            st.key_status_fn = next.dyn_into::<Function>().ok();
            st.sync_key_status();
        });
        set(handle.as_ref(), "keyStatus", &f.into_js_value());
    }

    // passkeyLabel(key)
    {
        let s = Rc::clone(&state);
        let f = Closure::<dyn FnMut(JsValue)>::new(move |key: JsValue| {
            let Some(key) = key.as_string() else {
                return;
            };
            let mut st = s.borrow_mut();
            if st.disposed {
                return;
            }
            st.passkey_add_label = key;
            st.sync_passkey();
        });
        set(handle.as_ref(), "passkeyLabel", &f.into_js_value());
    }

    // releaseLabel(key)
    {
        let s = Rc::clone(&state);
        let f = Closure::<dyn FnMut(JsValue)>::new(move |key: JsValue| {
            let Some(key) = key.as_string() else {
                return;
            };
            let mut st = s.borrow_mut();
            if st.disposed {
                return;
            }
            st.release_label = key;
            st.sync_release_label();
        });
        set(handle.as_ref(), "releaseLabel", &f.into_js_value());
    }

    // setRoute(next?)
    {
        let s = Rc::clone(&state);
        let f = Closure::<dyn FnMut(JsValue)>::new(move |next: JsValue| {
            let mut st = s.borrow_mut();
            if st.disposed {
                return;
            }
            st.route = if next.is_null() || next.is_undefined() {
                None
            } else {
                next.as_string()
            };
            st.sync_route();
        });
        set(handle.as_ref(), "setRoute", &f.into_js_value());
    }

    // dispose()
    {
        let s = Rc::clone(&state);
        let f = Closure::<dyn FnMut() -> JsValue>::new(move || {
            s.borrow_mut().clear_refs();
            JsValue::UNDEFINED
        });
        set(handle.as_ref(), "dispose", &f.into_js_value());
    }

    handle.into()
}
