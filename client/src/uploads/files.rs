use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{future_to_promise, spawn_local, JsFuture};

use crate::dom;
use crate::runtime;

use super::{
    append_nodes, atob_string, binary_to_bytes, bytes_to_base64, can_write_active, hidden_set,
    is_avatar_type, is_downloading, is_hex_64, is_image_type, is_thenable, make_button, make_el,
    make_icon, mime_base, replace_children_js, same_js, set_downloading, weak_deref, weak_new,
    window, BYTE_LIMIT, MIB, PART_BYTES, STATE, THUMB_MAX_BYTES,
};

fn object_urls_set() -> js_sys::Set {
    let raw = runtime::read("objectURLs");
    raw.dyn_into::<js_sys::Set>()
        .unwrap_or_else(|_| wasm_bindgen::throw_str("objectURLs binding must be a Set"))
}

pub(crate) fn object_url(blob: &web_sys::Blob) -> JsValue {
    let urls = object_urls_set();
    match web_sys::Url::create_object_url_with_blob(blob) {
        Ok(url) => {
            let val = JsValue::from_str(&url);
            urls.add(&val);
            val
        }
        Err(_) => JsValue::UNDEFINED,
    }
}

pub(crate) fn release(url: &JsValue) {
    if !url.is_truthy() {
        return;
    }
    if object_urls_set().delete(url) {
        if let Some(s) = url.as_string() {
            let _ = web_sys::Url::revoke_object_url(&s);
        }
    }
}

pub(crate) fn release_previews(view: &JsValue) {
    STATE.with(|s| {
        if let Some(ref observer) = s.borrow().visible_thumbnails {
            observer.disconnect();
        }
    });
    if !view.is_truthy() {
        return;
    }
    let thumbs = dom::get(view, "thumbnails");
    let values = dom::call(&thumbs, "values", &[]);
    if let Some(iter) = js_sys::try_iter(&values).ok().flatten() {
        for record in iter.flatten() {
            release(&dom::get(&record, "url"));
        }
    }
}

pub(crate) fn discard_files(draft: &JsValue) {
    let files = dom::get(draft, "files");
    if let Some(arr) = files.dyn_ref::<js_sys::Array>() {
        for idx in 0..arr.length() {
            let f = arr.get(idx);
            release(&dom::get(&f, "thumbnail"));
        }
    }
    dom::set(draft, "files", js_sys::Array::new().as_ref());
    dom::set(draft, "fileError", &JsValue::from_str(""));
}

fn format_number(val: f64, max_fraction_digits: Option<u32>) -> String {
    let loc = runtime::try_invoke("locale", &[]).unwrap_or(JsValue::UNDEFINED);
    let num = JsValue::from_f64(val);
    let formatted = if let Some(digits) = max_fraction_digits {
        let opts = runtime::obj(&[("maximumFractionDigits", JsValue::from(digits))]);
        dom::call(&num, "toLocaleString", &[loc, opts])
    } else {
        dom::call(&num, "toLocaleString", &[loc])
    };
    formatted.as_string().unwrap_or_else(|| val.to_string())
}

pub(crate) fn file_label(file: &JsValue) -> web_sys::Element {
    let label = make_el("span", "file-name", None);
    let name = dom::get(file, "name").as_string().unwrap_or_default();
    let size = dom::get(file, "size").as_f64().unwrap_or(0.0);
    let size_text = if size >= MIB as f64 {
        format!("{} MiB", format_number(size / MIB as f64, Some(2)))
    } else if size < 1024.0 {
        format!("{} B", size)
    } else {
        format!("{} KiB", format_number((size / 1024.0).ceil(), None))
    };
    let bdi = make_el("bdi", "", Some(&name));
    let small = make_el("small", "", Some(&size_text));
    append_nodes(label.as_ref(), &[bdi.into(), small.into()]);
    label
}

pub(crate) fn draw_files(draft: &JsValue) {
    let staged = runtime::id("draft-files");
    let files = dom::get(draft, "files");
    let arr = files.dyn_ref::<js_sys::Array>();
    let len = arr.map(|a| a.length()).unwrap_or(0);
    hidden_set(&staged, len == 0);

    let file_error_el = runtime::id("file-error");
    let err_val = dom::get(draft, "fileError");
    let has_err = err_val.is_truthy();
    hidden_set(&file_error_el, !has_err);
    file_error_el.set_text_content(Some(err_val.as_string().as_deref().unwrap_or("")));
    if has_err {
        runtime::id("draft-tray").set_scroll_top(0);
    }

    let sending_or_attempt =
        dom::get(draft, "sending").is_truthy() || dom::get(draft, "attempt").is_truthy();

    let mut nodes: Vec<JsValue> = Vec::with_capacity(len as usize);
    if let Some(arr) = arr {
        for idx in 0..arr.length() {
            let f = arr.get(idx);
            let line = make_el("div", "file", None);
            let thumb = dom::get(&f, "thumbnail");
            if thumb.is_truthy() {
                let img = make_el("img", "file-thumb", None)
                    .unchecked_into::<web_sys::HtmlImageElement>();
                img.set_alt("");
                if let Some(src) = thumb.as_string() {
                    img.set_src(&src);
                }
                dom::listen(img.as_ref(), "error", |ev| {
                    if let Some(target) = ev
                        .current_target()
                        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
                    {
                        target.remove();
                    }
                });
                let _ = line.append_child(&img);
            } else {
                let _ = line.append_child(&make_icon("clip-icon"));
            }

            let draft_click = draft.clone();
            let f_click = f.clone();
            let remove = make_button("", "plain remove-file", move || {
                let active = runtime::read("active");
                let active_draft = if active.is_truthy() {
                    dom::get(&active, "draft")
                } else {
                    JsValue::UNDEFINED
                };
                if dom::get(&draft_click, "attempt").is_truthy()
                    || dom::get(&draft_click, "sending").is_truthy()
                    || !same_js(&draft_click, &active_draft)
                {
                    return;
                }
                let next = js_sys::Array::new();
                if let Some(cur) = dom::get(&draft_click, "files").dyn_ref::<js_sys::Array>() {
                    for j in 0..cur.length() {
                        let value = cur.get(j);
                        if !same_js(&value, &f_click) {
                            next.push(&value);
                        }
                    }
                }
                dom::set(&draft_click, "files", next.as_ref());
                release(&dom::get(&f_click, "thumbnail"));
                dom::set(&draft_click, "fileError", &JsValue::from_str(""));
                draw_files(&draft_click);
                let _ = runtime::try_invoke("updateComposer", &[]);
            });

            let file_obj = dom::get(&f, "file");
            let file_name = dom::get(&file_obj, "name");
            let _ = remove.set_attribute(
                "aria-label",
                &dom::tr("attachment.removeNamed", &[("name", file_name)]),
            );
            let _ = remove.append_child(&make_icon("close-icon"));
            remove.set_disabled(sending_or_attempt);
            append_nodes(
                line.as_ref(),
                &[file_label(&file_obj).into(), remove.into()],
            );
            nodes.push(line.into());
        }
    }
    replace_children_js(staged.as_ref(), &nodes);
}

fn is_invalid_file_name(name: &str) -> bool {
    name.trim().is_empty()
        || name == "."
        || name == ".."
        || name.chars().count() > 180
        || name.chars().any(|c| {
            matches!(
                c,
                '\\' | '/'
                    | '\u{0000}'..='\u{001f}'
                    | '\u{007f}'..='\u{009f}'
                    | '\u{202a}'..='\u{202e}'
                    | '\u{2066}'..='\u{2069}'
            )
        })
}

pub(crate) fn add_files(files_val: &JsValue) {
    let files = js_sys::Array::from(files_val);
    if !can_write_active() || files.length() == 0 {
        return;
    }
    let active = runtime::read("active");
    let draft = dom::get(&active, "draft");
    if dom::get(&draft, "attempt").is_truthy() || dom::get(&draft, "sending").is_truthy() {
        return;
    }

    let mut all_count = 0u32;
    let mut bytes = 0.0_f64;
    if let Some(existing) = dom::get(&draft, "files").dyn_ref::<js_sys::Array>() {
        all_count += existing.length();
        for idx in 0..existing.length() {
            let entry = existing.get(idx);
            let file = dom::get(&entry, "file");
            bytes += dom::get(&file, "size").as_f64().unwrap_or(0.0);
        }
    }
    let mut has_empty = false;
    let mut has_invalid_name = false;
    for idx in 0..files.length() {
        let file = files.get(idx);
        let size = dom::get(&file, "size").as_f64().unwrap_or(0.0);
        let name = dom::get(&file, "name").as_string().unwrap_or_default();
        all_count += 1;
        bytes += size;
        if size == 0.0 {
            has_empty = true;
        }
        if is_invalid_file_name(&name) {
            has_invalid_name = true;
        }
    }

    let mut other_drafts = 0.0_f64;
    let drafts = runtime::read("drafts");
    let drafts_vals = dom::call(&drafts, "values", &[]);
    if let Some(iter) = js_sys::try_iter(&drafts_vals).ok().flatten() {
        for other in iter.flatten() {
            if !same_js(&other, &draft) {
                if let Some(arr) = dom::get(&other, "files").dyn_ref::<js_sys::Array>() {
                    for idx in 0..arr.length() {
                        let entry = arr.get(idx);
                        let file = dom::get(&entry, "file");
                        other_drafts += dom::get(&file, "size").as_f64().unwrap_or(0.0);
                    }
                }
            }
        }
    }

    let error = if all_count > 4 || bytes > BYTE_LIMIT {
        dom::t("attachment.hint")
    } else if other_drafts + bytes > 2.0 * BYTE_LIMIT {
        dom::t("attachment.draftLimit")
    } else if has_empty {
        dom::t("attachment.emptyFile")
    } else if has_invalid_name {
        dom::t("attachment.invalidFileName")
    } else {
        String::new()
    };

    if error.is_empty() {
        for idx in 0..files.length() {
            if let Ok(file) = files.get(idx).dyn_into::<web_sys::File>() {
                stage_file(&draft, &file);
            }
        }
    }
    dom::set(&draft, "fileError", &JsValue::from_str(&error));
    draw_files(&draft);
    let _ = runtime::try_invoke("updateComposer", &[]);
}

pub(crate) fn stage_file(draft: &JsValue, file: &web_sys::File) {
    let entry = runtime::obj(&[("file", file.clone().into())]);
    if let Some(arr) = dom::get(draft, "files").dyn_ref::<js_sys::Array>() {
        arr.push(&entry);
    }
    let mime = file.type_();
    if !is_image_type(&mime) && mime != "image/jpg" {
        return;
    }
    let media = dom::get(&js_sys::global(), "RondclaveMedia");
    if !media.is_truthy() {
        return;
    }
    let session = runtime::read("sessionVersion");
    let thumb_promise = dom::call(&media, "thumbnail", &[file.clone().into()]);
    if !is_thenable(&thumb_promise) {
        return;
    }
    let draft_async = draft.clone();
    let entry_async = entry.clone();
    let ready = future_to_promise(async move {
        let Ok(thumb) = JsFuture::from(js_sys::Promise::resolve(&thumb_promise)).await else {
            return Ok(JsValue::UNDEFINED);
        };
        if !thumb.is_truthy() || !same_js(&session, &runtime::read("sessionVersion")) {
            return Ok(JsValue::UNDEFINED);
        }
        let still_present = dom::call(
            &dom::get(&draft_async, "files"),
            "includes",
            std::slice::from_ref(&entry_async),
        )
        .is_truthy();
        if !still_present {
            return Ok(JsValue::UNDEFINED);
        }
        let Some(data_b64) = dom::get(&thumb, "data_base64").as_string() else {
            return Ok(JsValue::UNDEFINED);
        };
        let Ok(binary) = atob_string(&data_b64) else {
            return Ok(JsValue::UNDEFINED);
        };
        let bytes = binary_to_bytes(&binary);
        let thumb_mime = dom::get(&thumb, "mime").as_string().unwrap_or_default();
        if !is_avatar_type(&thumb_mime) || bytes.is_empty() || bytes.len() > THUMB_MAX_BYTES {
            return Ok(JsValue::UNDEFINED);
        }
        let uint8 = js_sys::Uint8Array::from(bytes.as_slice());
        let parts = js_sys::Array::of1(uint8.as_ref());
        let opts = web_sys::BlobPropertyBag::new();
        opts.set_type(&thumb_mime);
        if let Ok(blob) =
            web_sys::Blob::new_with_u8_array_sequence_and_options(parts.as_ref(), &opts)
        {
            dom::set(&entry_async, "preview", &thumb);
            dom::set(&entry_async, "thumbnail", &object_url(&blob));
            let active = runtime::read("active");
            if active.is_truthy() && same_js(&dom::get(&active, "draft"), &draft_async) {
                draw_files(&draft_async);
            }
        }
        Ok(JsValue::UNDEFINED)
    });
    dom::set(&entry, "ready", ready.as_ref());
}

async fn encode_bytes_inner(file: web_sys::Blob) -> Result<String, JsValue> {
    let buffer = JsFuture::from(file.array_buffer()).await?;
    let bytes = js_sys::Uint8Array::new(&buffer);
    if bytes.length() as f64 != file.size() {
        return Err(js_sys::Error::new("read").into());
    }
    let vec = bytes.to_vec();
    Ok(bytes_to_base64(&vec))
}

pub(crate) fn encode_bytes_promise(file: web_sys::Blob) -> js_sys::Promise {
    future_to_promise(async move {
        let b64 = encode_bytes_inner(file).await?;
        Ok(JsValue::from_str(&b64))
    })
}

pub(crate) fn encode_file_promise(entry: JsValue) -> js_sys::Promise {
    future_to_promise(async move {
        let file = dom::get(&entry, "file")
            .dyn_into::<web_sys::Blob>()
            .map_err(|_| js_sys::TypeError::new("file must be a Blob"))?;
        let ready = dom::get(&entry, "ready");
        if is_thenable(&ready) {
            JsFuture::from(js_sys::Promise::resolve(&ready)).await?;
        }
        let mime = mime_base(&dom::get(&entry, "file").pipe_type());
        let data_base64 = encode_bytes_inner(file.clone()).await?;
        Ok(runtime::obj(&[
            ("name", dom::get(file.as_ref(), "name")),
            ("mime", JsValue::from_str(&mime)),
            ("data_base64", JsValue::from_str(&data_base64)),
            ("thumbnail", dom::get(&entry, "preview")),
        ]))
    })
}

trait FileTypeExt {
    fn pipe_type(&self) -> JsValue;
}

impl FileTypeExt for JsValue {
    fn pipe_type(&self) -> JsValue {
        dom::get(self, "type")
    }
}

pub(crate) fn cancel_uploads(attempt: &JsValue) {
    if !attempt.is_truthy()
        || !dom::get(attempt, "viewer").is_truthy()
        || !runtime::read("me").is_truthy()
    {
        return;
    }
    let client_msg_id = dom::get(attempt, "client_msg_id");
    spawn_local(async move {
        let body = runtime::obj(&[("client_msg_id", client_msg_id)]);
        let _ = runtime::request("api", &[JsValue::from_str("chat_cancel_upload"), body]).await;
    });
}

fn check_upload_valid(
    draft: &JsValue,
    attempt: &JsValue,
    session: &JsValue,
) -> Result<(), JsValue> {
    if !same_js(session, &runtime::read("sessionVersion")) {
        return Err(js_sys::Error::new("expired").into());
    }
    let drafts = runtime::read("drafts");
    let room_id = dom::get(attempt, "room_id");
    let current = dom::call(&drafts, "get", &[room_id]);
    if !same_js(&current, draft) {
        return Err(js_sys::Error::new("expired").into());
    }
    Ok(())
}

pub(crate) fn prepare_uploads_promise(
    draft: JsValue,
    attempt: JsValue,
    session: JsValue,
) -> js_sys::Promise {
    future_to_promise(async move {
        let out = js_sys::Array::new();
        let entries = dom::get(&draft, "files");
        let Some(entries_arr) = entries.dyn_ref::<js_sys::Array>() else {
            return Ok(out.into());
        };
        let room_id = dom::get(&attempt, "room_id");
        let client_msg_id = dom::get(&attempt, "client_msg_id");
        let viewer = dom::get(&attempt, "viewer");

        for slot in 0..entries_arr.length() {
            let entry = entries_arr.get(slot);
            let file_val = dom::get(&entry, "file");
            let file = file_val
                .clone()
                .dyn_into::<web_sys::Blob>()
                .map_err(|_| js_sys::TypeError::new("file must be a Blob"))?;
            let size = file.size();
            let mime = mime_base(&dom::get(&file_val, "type"));
            let mut ack: Option<JsValue> = None;

            let mut offset = 0.0_f64;
            while offset < size {
                let end = (offset + PART_BYTES as f64).min(size);
                let slice = file.slice_with_f64_and_f64(offset, end)?;
                let data_base64 = encode_bytes_inner(slice).await?;
                let upload_id = ack
                    .as_ref()
                    .map(|a| dom::get(a, "upload_id"))
                    .unwrap_or(JsValue::UNDEFINED);
                let body = runtime::obj(&[
                    ("room_id", room_id.clone()),
                    ("client_msg_id", client_msg_id.clone()),
                    ("viewer", viewer.clone()),
                    ("slot", JsValue::from(slot)),
                    ("size", JsValue::from_f64(size)),
                    ("part", JsValue::from_f64(offset / PART_BYTES as f64)),
                    ("upload_id", upload_id),
                    ("data_base64", JsValue::from_str(&data_base64)),
                ]);
                check_upload_valid(&draft, &attempt, &session)?;
                let current_ack = match runtime::request(
                    "api",
                    &[JsValue::from_str("chat_upload"), body.clone()],
                )
                .await
                {
                    Ok(a) => a,
                    Err(error) => {
                        check_upload_valid(&draft, &attempt, &session)?;
                        let is_rejected =
                            runtime::try_invoke("rejected", std::slice::from_ref(&error))
                                .map(|v| v.is_truthy())
                                .unwrap_or(false);
                        if is_rejected {
                            return Err(error);
                        }
                        runtime::request("api", &[JsValue::from_str("chat_upload"), body]).await?
                    }
                };
                check_upload_valid(&draft, &attempt, &session)?;
                let received = dom::get(&current_ack, "received").as_f64();
                let ack_upload_id = dom::get(&current_ack, "upload_id");
                if !current_ack.is_truthy() || received != Some(end) || !is_hex_64(&ack_upload_id) {
                    return Err(js_sys::Error::new("upload").into());
                }
                ack = Some(current_ack);

                let active = runtime::read("active");
                if active.is_truthy() && same_js(&dom::get(&active, "draft"), &draft) {
                    if let Some(child) = runtime::id("draft-files").children().item(slot) {
                        if let Ok(Some(progress)) = child.query_selector("small") {
                            let pct = ((100.0 * end) / size).floor() as u64;
                            progress.set_text_content(Some(&format!("{pct}%")));
                        }
                    }
                }
                offset += PART_BYTES as f64;
            }

            let ready = dom::get(&entry, "ready");
            if is_thenable(&ready) {
                JsFuture::from(js_sys::Promise::resolve(&ready)).await?;
            }
            check_upload_valid(&draft, &attempt, &session)?;
            let Some(final_ack) = ack else {
                return Err(js_sys::TypeError::new("missing upload acknowledgement").into());
            };
            let sha256 = dom::get(&final_ack, "sha256");
            if !is_hex_64(&sha256) {
                return Err(js_sys::Error::new("digest").into());
            }
            let expected_raster = if mime == "image/jpg" {
                "image/jpeg"
            } else {
                mime.as_str()
            };
            let raster = dom::get(&final_ack, "raster").as_string();
            let thumbnail = if raster.as_deref() == Some(expected_raster) {
                dom::get(&entry, "preview")
            } else {
                JsValue::UNDEFINED
            };
            out.push(&runtime::obj(&[
                ("name", dom::get(&file_val, "name")),
                ("mime", JsValue::from_str(&mime)),
                ("upload_id", dom::get(&final_ack, "upload_id")),
                ("sha256", sha256),
                ("thumbnail", thumbnail),
            ]));
        }
        Ok(out.into())
    })
}

async fn file_bytes_inner(
    file: JsValue,
    seq: JsValue,
    thumbnail: bool,
) -> Result<JsValue, JsValue> {
    let expected = if thumbnail {
        dom::get(&file, "thumbnail")
    } else {
        file.clone()
    };
    let max = if thumbnail {
        THUMB_MAX_BYTES as f64
    } else {
        BYTE_LIMIT
    };
    let size_val = dom::get(&expected, "size");
    let size_f = size_val.as_f64().unwrap_or(f64::NAN);
    if !js_sys::Number::is_integer(&size_val) || size_f <= 0.0 || size_f > max {
        return Err(js_sys::Error::new("size").into());
    }
    let expected_size = size_f as usize;
    let scope = runtime::invoke("viewer", &[]);
    let cache = runtime::read(if thumbnail {
        "thumbCache"
    } else {
        "fullFileCache"
    });
    let file_id = dom::get(&file, "id");
    let expected_sha = dom::get(&expected, "sha256");
    let expected_mime = dom::get(&expected, "mime");
    let previewable = dom::get(&file, "previewable");

    let key_arr = js_sys::Array::new();
    key_arr.push(&dom::get(&scope, "id"));
    key_arr.push(&dom::get(&scope, "role"));
    key_arr.push(&dom::get(&scope, "generation"));
    key_arr.push(&file_id);
    key_arr.push(&JsValue::from_bool(thumbnail));
    key_arr.push(&expected_sha);
    key_arr.push(&expected_mime);
    key_arr.push(&size_val);
    key_arr.push(&previewable);
    let key = js_sys::JSON::stringify(&key_arr)?;

    let saved = dom::call(&cache, "get", &[key.clone().into()]);
    let epoch = runtime::read("cacheEpoch");
    let part_bytes_val = dom::get(&file, "part_bytes");
    let chunked = !thumbnail && !part_bytes_val.is_undefined();
    if chunked {
        if part_bytes_val.as_f64() != Some(PART_BYTES as f64) {
            return Ok(JsValue::UNDEFINED);
        }
    } else if expected_size > MIB {
        return Ok(JsValue::UNDEFINED);
    }
    let step = if chunked { PART_BYTES } else { expected_size };
    let mut bytes: Option<js_sys::Uint8Array> = None;

    let mut offset = 0usize;
    while offset < expected_size {
        let part = if chunked {
            JsValue::from_f64((offset / step) as f64)
        } else {
            JsValue::UNDEFINED
        };
        let revision = if saved.is_truthy() {
            expected_sha.clone()
        } else {
            JsValue::UNDEFINED
        };
        let cache_param = runtime::obj(&[
            ("id", dom::get(&scope, "id")),
            ("role", dom::get(&scope, "role")),
            ("generation", dom::get(&scope, "generation")),
            ("revision", revision),
        ]);
        let req = runtime::obj(&[
            ("id", file_id.clone()),
            (
                "variant",
                if thumbnail {
                    JsValue::from_str("thumbnail")
                } else {
                    JsValue::UNDEFINED
                },
            ),
            ("part", part.clone()),
            ("cache", cache_param),
        ]);
        let data = runtime::request("api", &[JsValue::from_str("chat_attachment"), req]).await?;
        if !same_js(&epoch, &runtime::read("cacheEpoch")) {
            return Ok(JsValue::UNDEFINED);
        }
        if same_js(&dom::get(&data, "not_modified"), &JsValue::from_bool(true)) {
            if !saved.is_truthy()
                || !same_js(&file_id, &dom::get(&data, "id"))
                || !same_js(&expected_sha, &dom::get(&data, "revision"))
            {
                return Ok(JsValue::UNDEFINED);
            }
            let _ = dom::call(&cache, "delete", &[key.clone().into()]);
            let _ = dom::call(&cache, "set", &[key.into(), saved.clone()]);
            return Ok(dom::get(&saved, "bytes"));
        }

        let length = step.min(expected_size - offset);
        let data_b64_val = dom::get(&data, "data_base64");
        let Some(data_b64) = data_b64_val.as_string() else {
            return Ok(JsValue::UNDEFINED);
        };
        let expected_b64_len = 4 * length.div_ceil(3);
        let data_previewable = dom::get(&data, "previewable").is_truthy();
        let previewable_ok = if thumbnail {
            data_previewable
        } else {
            data_previewable == previewable.is_truthy()
        };
        if !same_js(&file_id, &dom::get(&data, "id"))
            || dom::get(&data, "size").as_f64() != Some(expected_size as f64)
            || !same_js(&expected_sha, &dom::get(&data, "sha256"))
            || !same_js(&dom::get(&data, "part"), &part)
            || (chunked && dom::get(&data, "part_bytes").as_f64() != Some(step as f64))
            || data_b64.len() != expected_b64_len
            || !same_js(&dom::get(&data, "mime"), &expected_mime)
            || !previewable_ok
        {
            return Ok(JsValue::UNDEFINED);
        }
        let binary = atob_string(&data_b64)?;
        let decoded = binary_to_bytes(&binary);
        if decoded.len() != length {
            return Ok(JsValue::UNDEFINED);
        }
        let buf =
            bytes.get_or_insert_with(|| js_sys::Uint8Array::new_with_length(expected_size as u32));
        let chunk_arr = js_sys::Uint8Array::from(decoded.as_slice());
        buf.set(&chunk_arr, offset as u32);
        offset += step;
    }

    let Some(bytes) = bytes else {
        return Ok(JsValue::UNDEFINED);
    };
    let subtle = window().crypto()?.subtle();
    let digest_promise = subtle.digest_with_str_and_buffer_source("SHA-256", bytes.as_ref())?;
    let digest_buf = JsFuture::from(digest_promise).await?;
    let digest = js_sys::Uint8Array::new(&digest_buf);
    let mut hex = String::with_capacity(digest.length() as usize * 2);
    for b in digest.to_vec() {
        hex.push_str(&format!("{b:02x}"));
    }
    if !same_js(&epoch, &runtime::read("cacheEpoch"))
        || expected_sha.as_string().as_deref() != Some(hex.as_str())
    {
        return Ok(JsValue::UNDEFINED);
    }
    let budget = if thumbnail {
        (2.5 * MIB as f64).round()
    } else {
        (5.5 * MIB as f64).round()
    };
    let max_entries = if thumbnail { 96 } else { 32 };
    let byte_len = bytes.byte_length() as f64;
    if byte_len <= budget {
        let _ = runtime::try_invoke(
            "rememberPrivate",
            &[
                cache,
                key.into(),
                runtime::obj(&[("bytes", bytes.clone().into()), ("seq", seq)]),
                JsValue::from_f64(byte_len),
                JsValue::from_f64(budget),
                JsValue::from(max_entries),
            ],
        );
    }
    Ok(bytes.into())
}

pub(crate) fn file_bytes_promise(file: JsValue, seq: JsValue, thumbnail: bool) -> js_sys::Promise {
    future_to_promise(async move { file_bytes_inner(file, seq, thumbnail).await })
}

pub(crate) fn wire_thumbnails() -> JsValue {
    let cb = Closure::wrap(Box::new(|entries: js_sys::Array| {
        let view = runtime::read("active");
        if !view.is_truthy() {
            return;
        }
        let thumbs = dom::get(&view, "thumbnails");
        for idx in 0..entries.length() {
            let entry = entries.get(idx);
            let target = dom::get(&entry, "target");
            let is_intersecting = dom::get(&entry, "isIntersecting").is_truthy();
            let file_id = dom::get(&dom::get(&target, "dataset"), "fileId");
            let record = dom::call(&thumbs, "get", &[file_id]);
            if !record.is_truthy() || !same_js(&dom::get(&record, "button"), &target) {
                continue;
            }
            dom::set(&record, "visible", &JsValue::from_bool(is_intersecting));
            if is_intersecting {
                dom::set(&record, "failed", &JsValue::from_bool(false));
                if let Some(perf) = window().performance() {
                    dom::set(&record, "lastSeen", &JsValue::from_f64(perf.now()));
                }
            }
        }
        fill_thumbnails(&view);
    }) as Box<dyn FnMut(js_sys::Array)>);

    let init = web_sys::IntersectionObserverInit::new();
    init.set_root(Some(&runtime::id("feed")));
    let observer =
        web_sys::IntersectionObserver::new_with_options(cb.as_ref().unchecked_ref(), &init).ok();
    let observer_js: JsValue = observer
        .as_ref()
        .map(|o| o.clone().into())
        .unwrap_or(JsValue::UNDEFINED);

    let vis_cb = Closure::wrap(Box::new(|_ev: web_sys::Event| {
        let active = runtime::read("active");
        if active.is_truthy() {
            fill_thumbnails(&active);
        }
    }) as Box<dyn FnMut(web_sys::Event)>);
    let _ = dom::document()
        .add_event_listener_with_callback("visibilitychange", vis_cb.as_ref().unchecked_ref());

    STATE.with(|s| {
        let mut st = s.borrow_mut();
        st.visible_thumbnails = observer;
        st.visible_thumbnails_cb = Some(cb);
        st.visibility_thumb_cb = Some(vis_cb);
    });
    observer_js
}

pub(crate) fn paint_thumbnail(record: &JsValue) {
    let image = make_el("img", "image-preview", None).unchecked_into::<web_sys::HtmlImageElement>();
    let file = dom::get(record, "file");
    let alt = dom::get(&file, "name").as_string().unwrap_or_default();
    image.set_alt(&alt);
    dom::listen(image.as_ref(), "error", |ev| {
        if let Some(el) = ev
            .current_target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
        {
            if el.is_connected() {
                let _ = el.replace_with_with_str_1(&dom::t("attachment.openImage"));
            }
        }
    });
    if let Some(url) = dom::get(record, "url").as_string() {
        image.set_src(&url);
    }
    let btn = dom::get(record, "button");
    if let Some(btn_node) = btn.dyn_ref::<web_sys::Node>() {
        replace_children_js(btn_node, &[image.into()]);
    }
}

pub(crate) fn fill_thumbnails(view: &JsValue) {
    if !same_js(view, &runtime::read("active")) || dom::document().hidden() {
        return;
    }
    let thumbs = dom::get(view, "thumbnails");
    let values = dom::call(&thumbs, "values", &[]);
    if let Some(iter) = js_sys::try_iter(&values).ok().flatten() {
        for record in iter.flatten() {
            if dom::get(view, "loadingThumbs").as_f64().unwrap_or(0.0) >= 3.0 {
                break;
            }
            let visible = dom::get(&record, "visible").is_truthy();
            let connected = dom::get(&dom::get(&record, "button"), "isConnected").is_truthy();
            let loading = dom::get(&record, "loading").is_truthy();
            let failed = dom::get(&record, "failed").is_truthy();
            let has_url = dom::get(&record, "url").is_truthy();
            if visible && connected && !loading && !failed && !has_url {
                let _ = load_thumbnail_promise(view.clone(), record);
            }
        }
    }
}

pub(crate) fn load_thumbnail_promise(view: JsValue, record: JsValue) -> js_sys::Promise {
    let count = dom::get(&view, "loadingThumbs").as_f64().unwrap_or(0.0) + 1.0;
    dom::set(&view, "loadingThumbs", &JsValue::from_f64(count));
    dom::set(&record, "loading", &JsValue::from_bool(true));
    future_to_promise(async move {
        let file = dom::get(&record, "file");
        let seq = dom::get(&record, "seq");
        if let Ok(bytes) = file_bytes_inner(file.clone(), seq, true).await {
            if bytes.is_truthy() && same_js(&view, &runtime::read("active")) {
                let file_id = dom::get(&file, "id");
                let thumbs = dom::get(&view, "thumbnails");
                let current = dom::call(&thumbs, "get", &[file_id]);
                if same_js(&current, &record) {
                    let thumb_mime = dom::get(&dom::get(&file, "thumbnail"), "mime")
                        .as_string()
                        .unwrap_or_default();
                    let parts = js_sys::Array::of1(&bytes);
                    let opts = web_sys::BlobPropertyBag::new();
                    opts.set_type(&thumb_mime);
                    if let Ok(blob) =
                        web_sys::Blob::new_with_u8_array_sequence_and_options(parts.as_ref(), &opts)
                    {
                        dom::set(&record, "url", &object_url(&blob));
                        paint_thumbnail(&record);
                        // Keep a bounded cache even when many image-heavy pages have been visited.
                        let mut cached: Vec<JsValue> = Vec::new();
                        let vals = dom::call(&thumbs, "values", &[]);
                        if let Some(iter) = js_sys::try_iter(&vals).ok().flatten() {
                            for item in iter.flatten() {
                                if dom::get(&item, "url").is_truthy() {
                                    cached.push(item);
                                }
                            }
                        }
                        if cached.len() > 48 {
                            let oldest = cached
                                .into_iter()
                                .filter(|item| !dom::get(item, "visible").is_truthy())
                                .min_by(|a, b| {
                                    let la = dom::get(a, "lastSeen").as_f64().unwrap_or(f64::NAN);
                                    let lb = dom::get(b, "lastSeen").as_f64().unwrap_or(f64::NAN);
                                    la.total_cmp(&lb)
                                });
                            if let Some(oldest) = oldest {
                                release(&dom::get(&oldest, "url"));
                                dom::set(&oldest, "url", &JsValue::NULL);
                                let btn = dom::get(&oldest, "button");
                                if let Some(btn_node) = btn.dyn_ref::<web_sys::Node>() {
                                    replace_children_js(
                                        btn_node,
                                        &[JsValue::from_str(&dom::t("attachment.openImage"))],
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
        let has_url = dom::get(&record, "url").is_truthy();
        dom::set(&record, "failed", &JsValue::from_bool(!has_url));
        dom::set(&record, "loading", &JsValue::from_bool(false));
        let next_count = dom::get(&view, "loadingThumbs").as_f64().unwrap_or(1.0) - 1.0;
        dom::set(&view, "loadingThumbs", &JsValue::from_f64(next_count));
        fill_thumbnails(&view);
        Ok(JsValue::UNDEFINED)
    })
}

fn sanitize_download_name(name: &str) -> String {
    name.chars()
        .map(|c| {
            if matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '/' | '\\') {
                '_'
            } else {
                c
            }
        })
        .collect()
}

struct FetchTargets {
    entry_weak: JsValue,
    open_weak: JsValue,
    save_weak: JsValue,
}

fn attach_fetch_handler(
    btn: &web_sys::HtmlButtonElement,
    view: JsValue,
    file: JsValue,
    seq: JsValue,
    targets: FetchTargets,
    preview: bool,
) {
    dom::listen(btn.as_ref(), "click", move |ev| {
        let Some(clicked_btn) = ev
            .current_target()
            .and_then(|t| t.dyn_into::<web_sys::HtmlButtonElement>().ok())
        else {
            return;
        };
        let view = view.clone();
        let file = file.clone();
        let seq = seq.clone();
        let entry_weak = targets.entry_weak.clone();
        let open_weak = targets.open_weak.clone();
        let save_weak = targets.save_weak.clone();
        super::run_async_on_button(&clicked_btn, async move {
            if !same_js(&view, &runtime::read("active")) {
                return Ok(JsValue::UNDEFINED);
            }
            let open_val = weak_deref(&open_weak);
            let save_val = weak_deref(&save_weak);
            let entry_val = weak_deref(&entry_weak);
            let source = if preview {
                open_val
                    .dyn_ref::<web_sys::Element>()
                    .map(|el| el.get_bounding_client_rect().into())
            } else {
                None
            };
            if is_downloading() {
                let _ = runtime::try_invoke(
                    "notice",
                    &[JsValue::from_str(&dom::t("attachment.downloadingAnother"))],
                );
                return Ok(JsValue::UNDEFINED);
            }
            let request = if preview {
                let v = dom::get(&view, "previewVersion").as_f64().unwrap_or(0.0) + 1.0;
                dom::set(&view, "previewVersion", &JsValue::from_f64(v));
                Some(v)
            } else {
                None
            };
            set_downloading(true);
            if let Some(el) = open_val.dyn_ref::<web_sys::HtmlButtonElement>() {
                el.set_disabled(true);
            }
            if let Some(el) = save_val.dyn_ref::<web_sys::HtmlButtonElement>() {
                el.set_disabled(true);
            }
            let result = file_bytes_inner(file.clone(), seq.clone(), false).await;
            set_downloading(false);
            if let Some(el) = open_val.dyn_ref::<web_sys::HtmlButtonElement>() {
                el.set_disabled(false);
            }
            if let Some(el) = save_val.dyn_ref::<web_sys::HtmlButtonElement>() {
                el.set_disabled(false);
            }
            let bytes = result?;
            let connected = entry_val
                .dyn_ref::<web_sys::Node>()
                .map(|n| n.is_connected())
                .unwrap_or(false);
            let preview_stale = preview
                && request != Some(dom::get(&view, "previewVersion").as_f64().unwrap_or(0.0));
            if !same_js(&runtime::read("active"), &view) || !connected || preview_stale {
                return Ok(JsValue::UNDEFINED);
            }
            if !bytes.is_truthy() {
                let _ = runtime::try_invoke(
                    "notice",
                    &[JsValue::from_str(&dom::t("attachment.integrityFailed"))],
                );
                return Ok(JsValue::UNDEFINED);
            }
            let raw_name = dom::get(&file, "name").as_string().unwrap_or_default();
            let name = sanitize_download_name(&raw_name);
            if !preview {
                let chunks = js_sys::Array::of1(&bytes);
                let _ = runtime::try_invoke(
                    "download",
                    &[
                        chunks.into(),
                        JsValue::from_str("application/octet-stream"),
                        JsValue::from_str(""),
                        JsValue::from_str(&name),
                    ],
                );
                return Ok(JsValue::UNDEFINED);
            }
            let mime = dom::get(&file, "mime").as_string().unwrap_or_default();
            if !dom::get(&file, "previewable").is_truthy() || !is_image_type(&mime) {
                let _ = runtime::try_invoke(
                    "notice",
                    &[JsValue::from_str(&dom::t("attachment.unsupportedPreview"))],
                );
                return Ok(JsValue::UNDEFINED);
            }
            dom::set(&view, "previewSeq", &seq);
            let media = dom::get(&js_sys::global(), "RondclaveMedia");
            let file_parts = js_sys::Array::of1(&bytes);
            let file_opts = runtime::obj(&[("type", JsValue::from_str(&mime))]);
            let file_ctor = dom::get(&js_sys::global(), "File")
                .dyn_into::<js_sys::Function>()
                .map_err(|_| js_sys::TypeError::new("File constructor missing"))?;
            let ctor_args = js_sys::Array::of3(&file_parts, &JsValue::from_str(&name), &file_opts);
            let preview_file = js_sys::Reflect::construct(&file_ctor, &ctor_args)?;
            let payload = runtime::obj(&[
                ("file", preview_file),
                ("trigger", open_val),
                ("source", source.unwrap_or(JsValue::NULL)),
            ]);
            let _ = dom::call(&media, "open", &[payload]);
            Ok(JsValue::UNDEFINED)
        });
    });
}

pub(crate) fn attachments(view: &JsValue, files: &JsValue, seq: &JsValue) -> web_sys::Element {
    let list = make_el("div", "attachments", None);
    let Some(iter) = js_sys::try_iter(files).ok().flatten() else {
        return list;
    };
    let is_archive = dom::get(view, "archive").is_truthy();
    let media_present = dom::get(&js_sys::global(), "RondclaveMedia").is_truthy();
    let thumbs = dom::get(view, "thumbnails");

    for file in iter.flatten() {
        let entry = make_el("div", "attachment", None);
        let line = make_el("div", "file", None);
        append_nodes(
            line.as_ref(),
            &[make_icon("clip-icon").into(), file_label(&file).into()],
        );
        if is_archive {
            let _ = entry.append_child(&line);
            let _ = list.append_child(&entry);
            continue;
        }

        let file_name = dom::get(&file, "name");
        let save = make_el("button", "plain download-file", None)
            .unchecked_into::<web_sys::HtmlButtonElement>();
        save.set_type("button");
        let _ = save.set_attribute(
            "aria-label",
            &dom::tr("attachment.saveNamed", &[("name", file_name.clone())]),
        );
        save.set_title(&dom::t("attachment.saveFile"));
        let _ = save.append_child(&make_icon("download-icon"));

        let open = make_el("button", "mini preview-file", Some(&dom::t("common.open")))
            .unchecked_into::<web_sys::HtmlButtonElement>();
        open.set_type("button");
        let _ = open.set_attribute(
            "aria-label",
            &dom::tr("attachment.openNamed", &[("name", file_name)]),
        );
        let _ = open.set_attribute("aria-haspopup", "dialog");

        let entry_weak = weak_new(entry.as_ref());
        let open_weak = weak_new(open.as_ref());
        let save_weak = weak_new(save.as_ref());

        attach_fetch_handler(
            &save,
            view.clone(),
            file.clone(),
            seq.clone(),
            FetchTargets {
                entry_weak: entry_weak.clone(),
                open_weak: open_weak.clone(),
                save_weak: save_weak.clone(),
            },
            false,
        );
        attach_fetch_handler(
            &open,
            view.clone(),
            file.clone(),
            seq.clone(),
            FetchTargets {
                entry_weak,
                open_weak,
                save_weak,
            },
            true,
        );

        let mime = dom::get(&file, "mime").as_string().unwrap_or_default();
        if dom::get(&file, "previewable").is_truthy() && is_image_type(&mime) && media_present {
            let thumb = dom::get(&file, "thumbnail");
            let thumb_mime = dom::get(&thumb, "mime").as_string().unwrap_or_default();
            if thumb.is_truthy() && is_avatar_type(&thumb_mime) {
                let w_val = dom::get(&thumb, "width");
                let h_val = dom::get(&thumb, "height");
                let w = w_val.as_f64().unwrap_or(0.0);
                let h = h_val.as_f64().unwrap_or(0.0);
                let ratio = if js_sys::Number::is_integer(&w_val)
                    && js_sys::Number::is_integer(&h_val)
                    && w > 0.0
                    && h > 0.0
                    && w <= 256.0
                    && h <= 256.0
                {
                    w / h
                } else {
                    2.0
                };
                let _ = open.class_list().add_1("thumbnail");
                let style = open.style();
                let _ = style.set_property("aspect-ratio", &ratio.to_string());
                let px = (188.0 * ratio).round().clamp(52.0, 256.0);
                let _ = style.set_property("width", &format!("{px}px"));
                let file_id = dom::get(&file, "id");
                if let Some(id_str) = file_id.as_string() {
                    let _ = open.dataset().set("fileId", &id_str);
                }
                open.set_text_content(Some(&dom::t("attachment.openImage")));
                let existing = dom::call(&thumbs, "get", std::slice::from_ref(&file_id));
                let record = if existing.is_truthy() {
                    existing
                } else {
                    runtime::obj(&[("file", file.clone()), ("seq", seq.clone())])
                };
                let prev_btn = dom::get(&record, "button");
                if prev_btn.is_truthy() && !same_js(&prev_btn, open.as_ref()) {
                    if let Some(prev_el) = prev_btn.dyn_ref::<web_sys::Element>() {
                        STATE.with(|s| {
                            if let Some(ref obs) = s.borrow().visible_thumbnails {
                                obs.unobserve(prev_el);
                            }
                        });
                    }
                }
                dom::set(&record, "button", open.as_ref());
                dom::set(&record, "visible", &JsValue::from_bool(false));
                let _ = dom::call(&thumbs, "set", &[file_id, record.clone()]);
                if dom::get(&record, "url").is_truthy() {
                    paint_thumbnail(&record);
                }
                STATE.with(|s| {
                    if let Some(ref obs) = s.borrow().visible_thumbnails {
                        obs.observe(open.as_ref());
                    }
                });
                let _ = entry.append_child(&open);
            } else {
                let _ = line.append_child(&open);
            }
        }
        let _ = line.append_child(&save);
        let _ = entry.append_child(&line);
        let _ = list.append_child(&entry);
    }
    list
}
