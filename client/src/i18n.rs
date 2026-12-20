use std::cell::RefCell;
use std::collections::HashMap;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;

mod catalogs {
    include!(concat!(env!("OUT_DIR"), "/i18n_catalogs.rs"));
}

const DEFAULT_LOCALE: Locale = Locale::En;
const LOCALE_KEY: &str = "rondclave.locale.v1";
const LOCALE_COUNT: usize = 6;

const LANGUAGE_NAMES: &[(&str, &str)] = &[
    ("en", "English"),
    ("ja", "日本語"),
    ("zh-Hans", "简体中文"),
    ("zh-Hant", "繁體中文"),
    ("es", "Español"),
    ("pt-BR", "Português (Brasil)"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Locale {
    En,
    Ja,
    ZhHans,
    ZhHant,
    Es,
    PtBR,
}

impl Locale {
    pub const fn as_tag(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Ja => "ja",
            Self::ZhHans => "zh-Hans",
            Self::ZhHant => "zh-Hant",
            Self::Es => "es",
            Self::PtBR => "pt-BR",
        }
    }

    const fn index(self) -> usize {
        match self {
            Self::En => 0,
            Self::Ja => 1,
            Self::ZhHans => 2,
            Self::ZhHant => 3,
            Self::Es => 4,
            Self::PtBR => 5,
        }
    }

    fn from_tag(tag: &str) -> Option<Self> {
        match tag {
            "en" => Some(Self::En),
            "ja" => Some(Self::Ja),
            "zh-Hans" => Some(Self::ZhHans),
            "zh-Hant" => Some(Self::ZhHant),
            "es" => Some(Self::Es),
            "pt-BR" => Some(Self::PtBR),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalePreference {
    System,
    Fixed(Locale),
}

impl LocalePreference {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Fixed(locale) => locale.as_tag(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RequestOrigin {
    User,
    External,
}

type Catalog = Box<[String]>;

struct PendingFetch {
    seq: u64,
    signal: Option<web_sys::AbortSignal>,
    preference: LocalePreference,
    target: Locale,
    persist: bool,
}

enum FetchOutcome {
    Stale,
    Committed,
    Failed(LocalePreference),
}

struct I18nState {
    initialized: bool,
    preference: LocalePreference,
    locale: Locale,
    catalogs: [Option<Catalog>; LOCALE_COUNT],
    listeners_attached: bool,
    request_seq: u64,
    active_abort: Option<web_sys::AbortController>,
    cached_locale: Option<Locale>,
    number_format: Option<JsValue>,
    plural_rules: Option<JsValue>,
    date_formats: HashMap<String, JsValue>,
}

impl I18nState {
    fn new() -> Self {
        let preference = read_preference();
        let locale = resolve_locale(preference);
        Self {
            initialized: false,
            preference,
            locale,
            catalogs: Default::default(),
            listeners_attached: false,
            request_seq: 0,
            active_abort: None,
            cached_locale: None,
            number_format: None,
            plural_rules: None,
            date_formats: HashMap::new(),
        }
    }

    fn sync_format_cache(&mut self, current: Locale) {
        if self.cached_locale != Some(current) {
            self.cached_locale = Some(current);
            self.number_format = None;
            self.plural_rules = None;
            self.date_formats.clear();
        }
    }

    fn apply_state(&mut self, preference: LocalePreference, locale: Locale) {
        self.preference = preference;
        self.locale = locale;
        self.sync_format_cache(locale);
    }

    fn cancel_pending(&mut self) -> Option<web_sys::AbortController> {
        self.request_seq = self.request_seq.wrapping_add(1);
        self.active_abort.take()
    }

    fn begin_fetch(
        &mut self,
        preference: LocalePreference,
        target: Locale,
        persist: bool,
    ) -> (Option<web_sys::AbortController>, PendingFetch) {
        let prev = self.cancel_pending();
        let signal = web_sys::AbortController::new().ok().map(|ctrl| {
            let sig = ctrl.signal();
            self.active_abort = Some(ctrl);
            sig
        });
        let job = PendingFetch {
            seq: self.request_seq,
            signal,
            preference,
            target,
            persist,
        };
        (prev, job)
    }
}

thread_local! {
    static STATE: RefCell<I18nState> = RefCell::new(I18nState::new());
}

fn js_error(message: &str) -> JsValue {
    js_sys::Error::new(message).into()
}

fn parse_catalog(messages: &JsValue) -> Result<Catalog, JsValue> {
    if !messages.is_object() || messages.is_null() || js_sys::Array::is_array(messages) {
        return Err(js_error("Invalid locale catalog: expected object"));
    }
    let obj = messages.unchecked_ref::<js_sys::Object>();
    let expected_len = catalogs::KEYS.len();
    let key_count = js_sys::Object::keys(obj).length() as usize;
    if key_count != expected_len {
        return Err(js_error(&format!(
            "Invalid locale catalog: expected {expected_len} keys, got {key_count}"
        )));
    }

    let mut values = Vec::with_capacity(expected_len);
    for &key in catalogs::KEYS {
        let key_js = JsValue::from_str(key);
        let desc = js_sys::Reflect::get_own_property_descriptor(obj, &key_js)
            .map_err(|_| js_error(&format!("Invalid locale catalog: unreadable key '{key}'")))?;
        if desc.is_undefined() {
            return Err(js_error(&format!(
                "Invalid locale catalog: missing key '{key}'"
            )));
        }
        if crate::dom::get(&desc, "enumerable").as_bool() != Some(true) {
            return Err(js_error(&format!(
                "Invalid locale catalog: non-enumerable key '{key}'"
            )));
        }
        let text = crate::dom::get(&desc, "value").as_string().ok_or_else(|| {
            js_error(&format!(
                "Invalid locale catalog: non-string value for '{key}'"
            ))
        })?;
        values.push(text);
    }

    Ok(values.into_boxed_slice())
}

async fn fetch_catalog(
    locale: Locale,
    signal: Option<&web_sys::AbortSignal>,
) -> Result<Catalog, JsValue> {
    let window = web_sys::window().ok_or_else(|| js_error("window unavailable"))?;
    let init = web_sys::RequestInit::new();
    init.set_method("GET");
    init.set_credentials(web_sys::RequestCredentials::Omit);
    if let Some(sig) = signal {
        init.set_signal(Some(sig));
    }
    let url = format!("/locales/{}.json", locale.as_tag());
    let resp: web_sys::Response = JsFuture::from(window.fetch_with_str_and_init(&url, &init))
        .await?
        .dyn_into()
        .map_err(|_| js_error("Invalid fetch response"))?;
    if !resp.ok() {
        return Err(js_error(&format!(
            "Failed to load locale {}: HTTP {}",
            locale.as_tag(),
            resp.status()
        )));
    }
    let json = JsFuture::from(resp.json()?).await?;
    parse_catalog(&json)
}

pub fn ensure_listeners() {
    let should_attach = STATE.with(|state| {
        let mut st = state.borrow_mut();
        if st.listeners_attached {
            false
        } else {
            st.listeners_attached = true;
            true
        }
    });
    if !should_attach {
        return;
    }
    let Some(window) = web_sys::window() else {
        return;
    };
    let target: web_sys::EventTarget = window.into();
    crate::dom::listen(&target, "storage", |event| {
        if let Some(storage_ev) = event.dyn_ref::<web_sys::StorageEvent>() {
            let key = storage_ev.key();
            if key.is_none() || key.as_deref() == Some(LOCALE_KEY) {
                let next = storage_ev
                    .new_value()
                    .map(|val| preference_from_str(&val))
                    .unwrap_or(LocalePreference::System);
                request_preference(next, RequestOrigin::External);
            }
        }
    });
    crate::dom::listen(&target, "languagechange", |_event| {
        if current_preference() == LocalePreference::System {
            request_preference(LocalePreference::System, RequestOrigin::External);
        }
    });
}

fn preference_from_str(value: &str) -> LocalePreference {
    Locale::from_tag(value).map_or(LocalePreference::System, LocalePreference::Fixed)
}

fn read_preference() -> LocalePreference {
    let Some(window) = web_sys::window() else {
        return LocalePreference::System;
    };
    let Ok(Some(storage)) = window.local_storage() else {
        return LocalePreference::System;
    };
    match storage.get_item(LOCALE_KEY) {
        Ok(Some(value)) => preference_from_str(&value),
        _ => LocalePreference::System,
    }
}

fn write_preference(preference: LocalePreference) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let Ok(Some(storage)) = window.local_storage() else {
        return;
    };
    match preference {
        LocalePreference::System => {
            let _ = storage.remove_item(LOCALE_KEY);
        }
        LocalePreference::Fixed(locale) => {
            let _ = storage.set_item(LOCALE_KEY, locale.as_tag());
        }
    }
}

fn sync_language_selector(preference: LocalePreference) {
    let Some(doc) = web_sys::window().and_then(|w| w.document()) else {
        return;
    };
    if let Some(el) = doc.get_element_by_id("app-language") {
        if let Ok(select) = el.dyn_into::<web_sys::HtmlSelectElement>() {
            let value = preference.as_str();
            if select.value() != value {
                select.set_value(value);
            }
        }
    }
}

fn device_locale(tags: &[String]) -> Locale {
    let intl = crate::dom::get(&js_sys::global(), "Intl");
    let locale_ctor = crate::dom::get(&intl, "Locale");
    let Some(ctor_fn) = locale_ctor.dyn_ref::<js_sys::Function>() else {
        return DEFAULT_LOCALE;
    };

    for tag in tags {
        let args = js_sys::Array::of1(&JsValue::from_str(tag));
        let Ok(parsed) = js_sys::Reflect::construct(ctor_fn, &args) else {
            continue;
        };
        let language = crate::dom::get(&parsed, "language").as_string();
        match language.as_deref() {
            Some("en") => return Locale::En,
            Some("ja") => return Locale::Ja,
            Some("es") => return Locale::Es,
            Some("pt") => return Locale::PtBR,
            Some("zh") => {
                let script = crate::dom::get(&parsed, "script")
                    .as_string()
                    .unwrap_or_default();
                if script == "Hant" {
                    return Locale::ZhHant;
                }
                if script == "Hans" {
                    return Locale::ZhHans;
                }
                if !script.is_empty() {
                    continue;
                }
                let region = crate::dom::get(&parsed, "region")
                    .as_string()
                    .unwrap_or_default();
                return if region == "TW" || region == "HK" || region == "MO" {
                    Locale::ZhHant
                } else {
                    Locale::ZhHans
                };
            }
            _ => {}
        }
    }
    DEFAULT_LOCALE
}

fn resolve_locale(preference: LocalePreference) -> Locale {
    if let LocalePreference::Fixed(locale) = preference {
        return locale;
    }
    let Some(window) = web_sys::window() else {
        return DEFAULT_LOCALE;
    };
    let navigator = window.navigator();
    let languages = navigator.languages();
    let mut tags = Vec::new();
    for i in 0..languages.length() {
        if let Some(tag) = languages.get(i).as_string() {
            tags.push(tag);
        }
    }
    if tags.is_empty() {
        if let Some(language) = navigator.language() {
            if !language.is_empty() {
                tags.push(language);
            }
        }
    }
    device_locale(&tags)
}

fn apply_document_locale(locale: Locale) {
    let Some(doc) = web_sys::window().and_then(|w| w.document()) else {
        return;
    };
    if let Some(root) = doc.document_element() {
        let tag = locale.as_tag();
        if root.get_attribute("lang").as_deref() != Some(tag) {
            let _ = root.set_attribute("lang", tag);
        }
        if root.has_attribute("data-rclv-main") {
            if let Ok(Some(title)) = doc.query_selector("head title") {
                title.set_text_content(Some(if locale == Locale::Ja {
                    "Rondclave（ロンドクレイヴ）"
                } else {
                    "Rondclave"
                }));
            }
        }
    }
}

fn apply_committed_locale(preference: LocalePreference, selected: Locale, persist: bool) {
    if persist {
        write_preference(preference);
    }
    apply_document_locale(selected);
    crate::dom::notify_locale();
}

async fn finish_fetch(pending: PendingFetch) {
    let result = fetch_catalog(pending.target, pending.signal.as_ref()).await;
    let outcome = STATE.with(|state| {
        let mut st = state.borrow_mut();
        if st.request_seq != pending.seq {
            return FetchOutcome::Stale;
        }
        st.active_abort = None;
        match result {
            Ok(catalog) => {
                st.catalogs[pending.target.index()] = Some(catalog);
                st.apply_state(pending.preference, pending.target);
                FetchOutcome::Committed
            }
            Err(_) => FetchOutcome::Failed(st.preference),
        }
    });
    match outcome {
        FetchOutcome::Stale => {}
        FetchOutcome::Committed => {
            apply_committed_locale(pending.preference, pending.target, pending.persist);
        }
        FetchOutcome::Failed(prev_pref) => {
            sync_language_selector(prev_pref);
        }
    }
}

fn request_preference(preference: LocalePreference, origin: RequestOrigin) {
    let target = resolve_locale(preference);
    let persist = matches!(origin, RequestOrigin::User);
    let (prev_abort, pending) = STATE.with(|state| {
        let mut st = state.borrow_mut();
        if !st.initialized || st.catalogs[target.index()].is_some() {
            let prev = st.cancel_pending();
            st.apply_state(preference, target);
            (prev, None)
        } else {
            let (prev, job) = st.begin_fetch(preference, target, persist);
            (prev, Some(job))
        }
    });
    if let Some(prev) = prev_abort {
        prev.abort();
    }

    match pending {
        Some(job) => wasm_bindgen_futures::spawn_local(finish_fetch(job)),
        None => apply_committed_locale(preference, target, persist),
    }
}

pub fn active_locale() -> Locale {
    ensure_listeners();
    STATE.with(|state| state.borrow().locale)
}

pub fn current_preference() -> LocalePreference {
    ensure_listeners();
    STATE.with(|state| state.borrow().preference)
}

fn has_key(key: &str) -> bool {
    catalogs::KEYS.binary_search(&key).is_ok()
}

fn lookup_pattern(key: &str) -> Option<String> {
    let current = active_locale();
    let idx = catalogs::KEYS.binary_search(&key).ok()?;
    STATE.with(|state| {
        let st = state.borrow();
        let get_from = |locale: Locale| {
            st.catalogs[locale.index()]
                .as_ref()
                .and_then(|cat| cat.get(idx))
        };
        get_from(current).or_else(|| get_from(Locale::En)).cloned()
    })
}

pub fn t_plain(key: &str) -> String {
    lookup_pattern(key).unwrap_or_else(|| key.to_string())
}

pub fn t_args(key: &str, args: &[(&str, JsValue)]) -> String {
    let pattern = lookup_pattern(key).unwrap_or_else(|| key.to_string());
    if args.is_empty() || !pattern.contains('{') {
        return pattern;
    }
    replace_placeholders(&pattern, |name| {
        args.iter()
            .find(|(k, _)| *k == name)
            .map(|(_, val)| js_to_string(val))
    })
}

fn t_with_js_vars(key: &str, variables: &JsValue) -> String {
    let pattern = lookup_pattern(key).unwrap_or_else(|| key.to_string());
    if !variables.is_object() || variables.is_null() || !pattern.contains('{') {
        return pattern;
    }
    replace_placeholders(&pattern, |name| {
        if has_own(variables, name) {
            Some(js_to_string(&crate::dom::get(variables, name)))
        } else {
            None
        }
    })
}

fn replace_placeholders(pattern: &str, mut lookup: impl FnMut(&str) -> Option<String>) -> String {
    let bytes = pattern.as_bytes();
    let mut out = String::with_capacity(pattern.len());
    let mut pos = 0;

    while let Some(rel) = pattern[pos..].find('{') {
        let start = pos + rel;
        out.push_str(&pattern[pos..start]);

        let name_start = start + 1;
        if name_start < bytes.len() && bytes[name_start].is_ascii_alphabetic() {
            let mut name_end = name_start + 1;
            while name_end < bytes.len()
                && (bytes[name_end].is_ascii_alphanumeric() || bytes[name_end] == b'_')
            {
                name_end += 1;
            }
            if name_end < bytes.len() && bytes[name_end] == b'}' {
                let name = &pattern[name_start..name_end];
                if let Some(replacement) = lookup(name) {
                    out.push_str(&replacement);
                } else {
                    out.push_str(&pattern[start..=name_end]);
                }
                pos = name_end + 1;
                continue;
            }
        }
        out.push('{');
        pos = name_start;
    }

    out.push_str(&pattern[pos..]);
    out
}

fn has_own(obj: &JsValue, key: &str) -> bool {
    if !obj.is_object() || obj.is_null() {
        return false;
    }
    let target = obj.unchecked_ref::<js_sys::Object>();
    match js_sys::Reflect::get_own_property_descriptor(target, &JsValue::from_str(key)) {
        Ok(desc) => !desc.is_undefined(),
        Err(_) => false,
    }
}

fn js_to_string(val: &JsValue) -> String {
    if let Some(s) = val.as_string() {
        return s;
    }
    if val.is_null() {
        return "null".to_string();
    }
    if val.is_undefined() {
        return "undefined".to_string();
    }
    if let Some(b) = val.as_bool() {
        return if b { "true" } else { "false" }.to_string();
    }
    let string_fn_val = crate::dom::get(&js_sys::global(), "String");
    if let Some(string_fn) = string_fn_val.dyn_ref::<js_sys::Function>() {
        if let Ok(result) = string_fn.call1(&JsValue::UNDEFINED, val) {
            if let Some(s) = result.as_string() {
                return s;
            }
        }
    }
    String::new()
}

fn construct_intl(name: &str, args: &js_sys::Array) -> JsValue {
    let intl = crate::dom::get(&js_sys::global(), "Intl");
    let ctor_val = crate::dom::get(&intl, name);
    let Some(ctor) = ctor_val.dyn_ref::<js_sys::Function>() else {
        return JsValue::UNDEFINED;
    };
    js_sys::Reflect::construct(ctor, args).unwrap_or(JsValue::UNDEFINED)
}

pub fn format_number(value: f64) -> String {
    let current = active_locale();
    let formatter = STATE.with(|state| {
        let mut st = state.borrow_mut();
        st.sync_format_cache(current);
        if let Some(fmt) = st.number_format.clone() {
            fmt
        } else {
            let args = js_sys::Array::of1(&JsValue::from_str(current.as_tag()));
            let fmt = construct_intl("NumberFormat", &args);
            st.number_format = Some(fmt.clone());
            fmt
        }
    });
    crate::dom::call(&formatter, "format", &[JsValue::from_f64(value)])
        .as_string()
        .unwrap_or_else(|| value.to_string())
}

fn plural_select(count: f64) -> String {
    let current = active_locale();
    let rules = STATE.with(|state| {
        let mut st = state.borrow_mut();
        st.sync_format_cache(current);
        if let Some(existing) = st.plural_rules.clone() {
            existing
        } else {
            let args = js_sys::Array::of1(&JsValue::from_str(current.as_tag()));
            let created = construct_intl("PluralRules", &args);
            st.plural_rules = Some(created.clone());
            created
        }
    });
    crate::dom::call(&rules, "select", &[JsValue::from_f64(count)])
        .as_string()
        .unwrap_or_else(|| "other".to_string())
}

#[wasm_bindgen(js_name = "t")]
pub fn t_js(key: &str, variables: JsValue) -> String {
    t_with_js_vars(key, &variables)
}

#[wasm_bindgen(js_name = "locale")]
pub fn locale_js() -> String {
    active_locale().as_tag().to_string()
}

#[wasm_bindgen(js_name = "localePreference")]
pub fn locale_preference_js() -> String {
    current_preference().as_str().to_string()
}

#[wasm_bindgen(js_name = "prepareLocale")]
pub async fn prepare_locale(tag: String, messages: JsValue) -> Result<(), JsValue> {
    let boot_locale = Locale::from_tag(&tag)
        .ok_or_else(|| js_error(&format!("Unsupported locale tag: {tag}")))?;
    let catalog = parse_catalog(&messages)?;

    let latest_pref = read_preference();
    let desired_locale = resolve_locale(latest_pref);
    let fallback_pref = if resolve_locale(LocalePreference::System) == boot_locale {
        LocalePreference::System
    } else {
        LocalePreference::Fixed(boot_locale)
    };

    let (active_after_install, prev_abort, pending) = STATE.with(|state| {
        let mut st = state.borrow_mut();
        st.initialized = true;
        st.catalogs[boot_locale.index()] = Some(catalog);
        if desired_locale == boot_locale || st.catalogs[desired_locale.index()].is_some() {
            let prev = st.cancel_pending();
            st.apply_state(latest_pref, desired_locale);
            (desired_locale, prev, None)
        } else {
            st.apply_state(fallback_pref, boot_locale);
            let (prev, job) = st.begin_fetch(latest_pref, desired_locale, false);
            (boot_locale, prev, Some(job))
        }
    });
    if let Some(prev) = prev_abort {
        prev.abort();
    }

    ensure_listeners();
    apply_document_locale(active_after_install);

    if let Some(job) = pending {
        finish_fetch(job).await;
    }

    Ok(())
}

#[wasm_bindgen(js_name = "setLocalePreference")]
pub fn set_locale_preference(value: &str) {
    ensure_listeners();
    request_preference(preference_from_str(value), RequestOrigin::User);
}

#[wasm_bindgen(js_name = "dateTime")]
pub fn date_time(options: JsValue) -> JsValue {
    let current = active_locale();
    let cache_key = js_sys::JSON::stringify(&options)
        .ok()
        .and_then(|s| s.as_string())
        .unwrap_or_else(|| "undefined".to_string());

    STATE.with(|state| {
        let mut st = state.borrow_mut();
        st.sync_format_cache(current);
        if let Some(fmt) = st.date_formats.get(&cache_key) {
            return fmt.clone();
        }
        let args = js_sys::Array::of2(&JsValue::from_str(current.as_tag()), &options);
        let fmt = construct_intl("DateTimeFormat", &args);
        st.date_formats.insert(cache_key, fmt.clone());
        fmt
    })
}

#[wasm_bindgen(js_name = "number")]
pub fn number_js(value: f64) -> String {
    format_number(value)
}

#[wasm_bindgen(js_name = "quantity")]
pub fn quantity(key: &str, count: f64) -> String {
    let singular = format!("{key}.one");
    let chosen = if plural_select(count) == "one" && has_key(&singular) {
        singular.as_str()
    } else {
        key
    };
    t_args(
        chosen,
        &[("count", JsValue::from_str(&format_number(count)))],
    )
}

#[wasm_bindgen(js_name = "applyLocaleToDocument")]
pub fn apply_locale_to_document() {
    apply_document_locale(active_locale());
}

#[wasm_bindgen(js_name = "getLanguageNames")]
pub fn get_language_names() -> JsValue {
    let obj = js_sys::Object::new();
    for &(tag, label) in LANGUAGE_NAMES {
        let _ = js_sys::Reflect::set(
            obj.as_ref(),
            &JsValue::from_str(tag),
            &JsValue::from_str(label),
        );
    }
    obj.into()
}
