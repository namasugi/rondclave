mod files;
mod mentions;
mod menu;

use std::cell::RefCell;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

use crate::dom;
use crate::runtime;

pub(crate) const MIB: usize = 1024 * 1024;
pub(crate) const BYTE_LIMIT: f64 = (20 * MIB) as f64;
pub(crate) const PART_BYTES: usize = 768 * 1024;
pub(crate) const THUMB_MAX_BYTES: usize = 32768;

pub(crate) struct UploadsState {
    pub(crate) downloading: bool,
    pub(crate) attachment_layout: Option<i32>,
    pub(crate) attachment_entry: Option<JsValue>,
    pub(crate) attachment_raf_cb: Option<Closure<dyn FnMut()>>,
    pub(crate) visible_thumbnails: Option<web_sys::IntersectionObserver>,
    pub(crate) visible_thumbnails_cb: Option<Closure<dyn FnMut(js_sys::Array)>>,
    pub(crate) attachment_resize: Option<web_sys::ResizeObserver>,
    pub(crate) attachment_resize_cb: Option<Closure<dyn FnMut()>>,
    pub(crate) fit_menu_cb: Option<Closure<dyn FnMut()>>,
    pub(crate) visibility_thumb_cb: Option<Closure<dyn FnMut(web_sys::Event)>>,
}

impl UploadsState {
    const fn new() -> Self {
        Self {
            downloading: false,
            attachment_layout: None,
            attachment_entry: None,
            attachment_raf_cb: None,
            visible_thumbnails: None,
            visible_thumbnails_cb: None,
            attachment_resize: None,
            attachment_resize_cb: None,
            fit_menu_cb: None,
            visibility_thumb_cb: None,
        }
    }
}

thread_local! {
    pub(crate) static STATE: RefCell<UploadsState> = const { RefCell::new(UploadsState::new()) };
}

pub(crate) fn window() -> web_sys::Window {
    web_sys::window().expect("window should exist")
}

pub(crate) fn make_el(tag: &str, cls: &str, text: Option<&str>) -> web_sys::Element {
    let element = dom::document()
        .create_element(tag)
        .expect("createElement failed");
    if !cls.is_empty() {
        element.set_class_name(cls);
    }
    if let Some(text) = text {
        element.set_text_content(Some(text));
    }
    element
}

pub(crate) fn make_icon(id: &str) -> web_sys::Element {
    let ns = "http://www.w3.org/2000/svg";
    let doc = dom::document();
    let svg = doc
        .create_element_ns(Some(ns), "svg")
        .expect("createElementNS svg failed");
    let use_el = doc
        .create_element_ns(Some(ns), "use")
        .expect("createElementNS use failed");
    let _ = svg.set_attribute("class", "icon");
    let _ = svg.set_attribute("aria-hidden", "true");
    let _ = use_el.set_attribute("href", &format!("#{id}"));
    let _ = svg.append_child(&use_el);
    svg
}

pub(crate) fn make_button(
    label: &str,
    cls: &str,
    handler: impl FnMut() + 'static,
) -> web_sys::HtmlButtonElement {
    let b = make_el("button", cls, Some(label)).unchecked_into::<web_sys::HtmlButtonElement>();
    b.set_type("button");
    let inner = Closure::wrap(Box::new(handler) as Box<dyn FnMut()>);
    let inner_js = inner.into_js_value();
    dom::listen(b.as_ref(), "click", move |ev| {
        let target = ev
            .current_target()
            .map(Into::into)
            .unwrap_or(JsValue::UNDEFINED);
        let _ = runtime::try_invoke("run", &[inner_js.clone(), target]);
    });
    b
}

pub(crate) fn is_image_type(mime: &str) -> bool {
    matches!(
        mime,
        "image/png" | "image/jpeg" | "image/gif" | "image/webp"
    )
}

pub(crate) fn is_avatar_type(mime: &str) -> bool {
    matches!(mime, "image/png" | "image/jpeg" | "image/webp")
}

pub(crate) fn can_write_active() -> bool {
    let active = runtime::read("active");
    if !active.is_truthy() {
        return false;
    }
    let room = dom::get(&active, "room");
    runtime::try_invoke("canWrite", &[room])
        .map(|v| v.is_truthy())
        .unwrap_or(false)
}

pub(crate) fn same_js(a: &JsValue, b: &JsValue) -> bool {
    js_sys::Object::is(a, b)
}

pub(crate) fn is_thenable(val: &JsValue) -> bool {
    val.is_instance_of::<js_sys::Promise>()
        || (val.is_object() && !val.is_null() && dom::get(val, "then").is_function())
}

pub(crate) fn focus_no_scroll(el: &web_sys::HtmlElement) {
    let opts = web_sys::FocusOptions::new();
    opts.set_prevent_scroll(true);
    let _ = el.focus_with_options(&opts);
}

pub(crate) fn is_hex_64(val: &JsValue) -> bool {
    let Some(s) = val.as_string() else {
        return false;
    };
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(crate) fn weak_new(obj: &JsValue) -> JsValue {
    let ctor = dom::get(&js_sys::global(), "WeakRef");
    if let Some(ctor_fn) = ctor.dyn_ref::<js_sys::Function>() {
        if let Ok(wr) = js_sys::Reflect::construct(ctor_fn, &js_sys::Array::of1(obj)) {
            return wr;
        }
    }
    obj.clone()
}

pub(crate) fn weak_deref(weak: &JsValue) -> JsValue {
    if weak.is_null() || weak.is_undefined() {
        return JsValue::UNDEFINED;
    }
    if dom::get(weak, "deref").is_function() {
        dom::call(weak, "deref", &[])
    } else {
        weak.clone()
    }
}

pub(crate) fn mime_base(mime_val: &JsValue) -> String {
    mime_val
        .as_string()
        .unwrap_or_default()
        .split(';')
        .next()
        .unwrap_or_default()
        .to_string()
}

pub(crate) fn bytes_to_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as usize;
        let b1 = if chunk.len() > 1 {
            chunk[1] as usize
        } else {
            0
        };
        let b2 = if chunk.len() > 2 {
            chunk[2] as usize
        } else {
            0
        };
        out.push(TABLE[b0 >> 2] as char);
        out.push(TABLE[((b0 & 0x03) << 4) | (b1 >> 4)] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((b1 & 0x0f) << 2) | (b2 >> 6)] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[b2 & 0x3f] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub(crate) fn atob_string(b64: &str) -> Result<String, JsValue> {
    window().atob(b64)
}

pub(crate) fn binary_to_bytes(binary: &str) -> Vec<u8> {
    // Window::atob returns a string of Latin-1 code units (0..=255), which Rust converts to UTF-8.
    binary.chars().map(|c| c as u8).collect()
}

pub(crate) fn set_downloading(val: bool) {
    STATE.with(|s| s.borrow_mut().downloading = val);
    runtime::write("downloading", &JsValue::from_bool(val));
}

pub(crate) fn is_downloading() -> bool {
    STATE.with(|s| s.borrow().downloading)
}

pub(crate) fn utf16_len(s: &str) -> u32 {
    s.encode_utf16().count() as u32
}

pub(crate) fn public_id(person: &JsValue) -> String {
    runtime::try_invoke("publicID", std::slice::from_ref(person))
        .ok()
        .and_then(|v| v.as_string())
        .unwrap_or_default()
}

pub(crate) fn append_nodes(parent: &web_sys::Node, nodes: &[JsValue]) {
    let args = js_sys::Array::new_with_length(nodes.len() as u32);
    for (idx, node) in nodes.iter().enumerate() {
        args.set(idx as u32, node.clone());
    }
    if let Some(append_fn) = dom::get(parent.as_ref(), "append").dyn_ref::<js_sys::Function>() {
        let _ = js_sys::Reflect::apply(append_fn, parent.as_ref(), &args);
    }
}

pub(crate) fn replace_children_js(parent: &web_sys::Node, nodes: &[JsValue]) {
    let args = js_sys::Array::new_with_length(nodes.len() as u32);
    for (idx, node) in nodes.iter().enumerate() {
        args.set(idx as u32, node.clone());
    }
    if let Some(rc_fn) = dom::get(parent.as_ref(), "replaceChildren").dyn_ref::<js_sys::Function>()
    {
        let _ = js_sys::Reflect::apply(rc_fn, parent.as_ref(), &args);
    }
}

pub(crate) fn hidden_set(el: &web_sys::Element, hidden: bool) {
    if let Some(html) = el.dyn_ref::<web_sys::HtmlElement>() {
        html.set_hidden(hidden);
    } else {
        dom::set(el.as_ref(), "hidden", &JsValue::from_bool(hidden));
    }
}

pub(crate) fn is_hidden(el: &web_sys::Element) -> bool {
    if let Some(html) = el.dyn_ref::<web_sys::HtmlElement>() {
        html.hidden()
    } else {
        dom::get(el.as_ref(), "hidden").is_truthy()
    }
}

pub(crate) fn run_async_on_button(
    b: &web_sys::HtmlButtonElement,
    fut: impl std::future::Future<Output = Result<JsValue, JsValue>> + 'static,
) {
    let session = runtime::read("sessionVersion");
    b.set_disabled(true);
    let b_weak = weak_new(b.as_ref());
    wasm_bindgen_futures::spawn_local(async move {
        let res = fut.await;
        if same_js(&session, &runtime::read("sessionVersion")) {
            if let Err(err) = res {
                let explained =
                    runtime::try_invoke("explain", &[err]).unwrap_or(JsValue::UNDEFINED);
                let _ = runtime::try_invoke("notice", &[explained]);
            }
        }
        if let Some(el) = weak_deref(&b_weak).dyn_ref::<web_sys::HtmlButtonElement>() {
            el.set_disabled(false);
        }
    });
}

pub(crate) fn active_element() -> Option<web_sys::Element> {
    dom::document().active_element()
}

#[wasm_bindgen(js_name = initUploads)]
pub fn init_uploads() -> JsValue {
    mentions::wire_mentions();
    let attachment_resize = menu::wire_attachment_menu();
    let visible_thumbnails = files::wire_thumbnails();
    runtime::obj(&[
        ("attachmentResize", attachment_resize),
        ("visibleThumbnails", visible_thumbnails),
    ])
}

#[wasm_bindgen(js_name = mentionIDs)]
pub fn mention_ids_js(source: JsValue) -> JsValue {
    mentions::mention_ids(&source).into()
}

#[wasm_bindgen(js_name = decorateMarkdown)]
pub fn decorate_markdown_js(root: web_sys::Element) {
    mentions::decorate_markdown(&root);
}

#[wasm_bindgen(js_name = mentionedAs)]
pub fn mentioned_as_js(msg: JsValue, id: JsValue) -> JsValue {
    mentions::mentioned_as(&msg, &id)
}

#[wasm_bindgen(js_name = textWithMentions)]
pub fn text_with_mentions_js(msg: JsValue) -> web_sys::DocumentFragment {
    mentions::text_with_mentions(&msg)
}

#[wasm_bindgen(js_name = closeMentions)]
pub fn close_mentions_js() {
    mentions::close_mentions();
}

#[wasm_bindgen(js_name = mentionPrefix)]
pub fn mention_prefix_js() -> JsValue {
    match mentions::mention_prefix() {
        Some(p) => JsValue::from_str(&p),
        None => JsValue::UNDEFINED,
    }
}

#[wasm_bindgen(js_name = chooseMention)]
pub fn choose_mention_js(person: JsValue) {
    mentions::choose_mention(&person);
}

#[wasm_bindgen(js_name = mentionAuthor)]
pub fn mention_author_js(view: JsValue, msg: JsValue) {
    mentions::mention_author(&view, &msg);
}

#[wasm_bindgen(js_name = selectCandidate)]
pub fn select_candidate_js(i: f64) {
    mentions::select_candidate(i);
}

#[wasm_bindgen(js_name = suggest)]
pub fn suggest_js() -> js_sys::Promise {
    mentions::suggest()
}

#[wasm_bindgen(js_name = objectURL)]
pub fn object_url_js(blob: web_sys::Blob) -> JsValue {
    files::object_url(&blob)
}

#[wasm_bindgen(js_name = release)]
pub fn release_js(url: JsValue) {
    files::release(&url);
}

#[wasm_bindgen(js_name = releasePreviews)]
pub fn release_previews_js(view: JsValue) {
    files::release_previews(&view);
}

#[wasm_bindgen(js_name = discardFiles)]
pub fn discard_files_js(draft: JsValue) {
    files::discard_files(&draft);
}

#[wasm_bindgen(js_name = fileLabel)]
pub fn file_label_js(file: JsValue) -> web_sys::Element {
    files::file_label(&file)
}

#[wasm_bindgen(js_name = drawFiles)]
pub fn draw_files_js(draft: JsValue) {
    files::draw_files(&draft);
}

#[wasm_bindgen(js_name = addFiles)]
pub fn add_files_js(files: JsValue) {
    files::add_files(&files);
}

#[wasm_bindgen(js_name = closeAttachmentMenu)]
pub fn close_attachment_menu_js(restore: Option<bool>) {
    menu::close_attachment_menu(restore.unwrap_or(false));
}

#[wasm_bindgen(js_name = placeAttachmentMenu)]
pub fn place_attachment_menu_js() {
    menu::place_attachment_menu();
}

#[wasm_bindgen(js_name = fitAttachmentMenu)]
pub fn fit_attachment_menu_js() {
    menu::fit_attachment_menu();
}

#[wasm_bindgen(js_name = openAttachmentMenu)]
pub fn open_attachment_menu_js(focus: JsValue) {
    menu::open_attachment_menu(&focus);
}

#[wasm_bindgen(js_name = preserveAttachmentFocus)]
pub fn preserve_attachment_focus_js(e: web_sys::Event) {
    menu::preserve_attachment_focus(&e);
}

#[wasm_bindgen(js_name = stageFile)]
pub fn stage_file_js(draft: JsValue, file: web_sys::File) {
    files::stage_file(&draft, &file);
}

#[wasm_bindgen(js_name = encodeBytes)]
pub fn encode_bytes_js(file: web_sys::Blob) -> js_sys::Promise {
    files::encode_bytes_promise(file)
}

#[wasm_bindgen(js_name = encodeFile)]
pub fn encode_file_js(entry: JsValue) -> js_sys::Promise {
    files::encode_file_promise(entry)
}

#[wasm_bindgen(js_name = cancelUploads)]
pub fn cancel_uploads_js(attempt: JsValue) {
    files::cancel_uploads(&attempt);
}

#[wasm_bindgen(js_name = prepareUploads)]
pub fn prepare_uploads_js(draft: JsValue, attempt: JsValue, session: JsValue) -> js_sys::Promise {
    files::prepare_uploads_promise(draft, attempt, session)
}

#[wasm_bindgen(js_name = fileBytes)]
pub fn file_bytes_js(file: JsValue, seq: JsValue, thumbnail: Option<bool>) -> js_sys::Promise {
    files::file_bytes_promise(file, seq, thumbnail.unwrap_or(false))
}

#[wasm_bindgen(js_name = paintThumbnail)]
pub fn paint_thumbnail_js(record: JsValue) {
    files::paint_thumbnail(&record);
}

#[wasm_bindgen(js_name = fillThumbnails)]
pub fn fill_thumbnails_js(view: JsValue) {
    files::fill_thumbnails(&view);
}

#[wasm_bindgen(js_name = loadThumbnail)]
pub fn load_thumbnail_js(view: JsValue, record: JsValue) -> js_sys::Promise {
    files::load_thumbnail_promise(view, record)
}

#[wasm_bindgen(js_name = attachments)]
pub fn attachments_js(view: JsValue, files: JsValue, seq: JsValue) -> web_sys::Element {
    files::attachments(&view, &files, &seq)
}
