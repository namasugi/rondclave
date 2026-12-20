use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;

use crate::dom::{document, get, listen, t, tr};
use crate::runtime::{self, id, obj};

use super::{is_owner, is_truthy, js_error, js_str, run_task};

fn make_blob(parts: &js_sys::Array, mime: Option<&str>) -> Result<web_sys::Blob, JsValue> {
    match mime {
        Some(mime_type) => {
            let bag = web_sys::BlobPropertyBag::new();
            bag.set_type(mime_type);
            web_sys::Blob::new_with_str_sequence_and_options(parts, &bag)
        }
        None => web_sys::Blob::new_with_str_sequence(parts),
    }
}

fn format_number(count: f64) -> JsValue {
    let ui = crate::dom::ui();
    let val = crate::dom::call(&ui, "number", &[JsValue::from_f64(count)]);
    if val.is_undefined() {
        JsValue::from_f64(count)
    } else {
        val
    }
}

pub(crate) fn download(chunks: &JsValue, mime_type: &JsValue, ext: &JsValue, filename: &JsValue) {
    let doc = document();
    let Ok(link_el) = doc.create_element("a") else {
        return;
    };
    let Ok(link) = link_el.dyn_into::<web_sys::HtmlAnchorElement>() else {
        return;
    };
    let has_filename = is_truthy(filename);
    let raw_type = mime_type.as_string().unwrap_or_default();
    let bag_type = if has_filename {
        raw_type
    } else {
        format!("{raw_type};charset=utf-8")
    };
    let bag = web_sys::BlobPropertyBag::new();
    bag.set_type(&bag_type);
    let blob_res = match chunks.dyn_ref::<js_sys::Array>() {
        Some(arr) => web_sys::Blob::new_with_blob_sequence_and_options(arr, &bag),
        None => {
            web_sys::Blob::new_with_blob_sequence_and_options(&js_sys::Array::of1(chunks), &bag)
        }
    };
    let Ok(blob) = blob_res else {
        return;
    };
    let url = runtime::invoke("objectURL", &[blob.into()]);
    let download_name = if has_filename {
        js_str(filename)
    } else {
        let ext_str = ext.as_string().unwrap_or_default();
        format!("rondclave-{}.{}", js_sys::Date::now() as i64, ext_str)
    };
    link.set_download(&download_name);
    link.set_href(&url.as_string().unwrap_or_default());
    if let Some(body) = doc.body() {
        let _ = body.append_with_node_1(link.as_ref());
    }
    link.click();
    link.remove();

    if let Some(window) = web_sys::window() {
        let url_for_release = url;
        let cb = Closure::once_into_js(move || {
            let _ = runtime::try_invoke("release", &[url_for_release]);
        });
        if let Some(func) = cb.dyn_ref::<js_sys::Function>() {
            let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(func, 60_000);
        }
    }
}

// Indent every user-controlled line as literal text, including room names.
// Markdown readers should never fetch participant-provided embedded images.
pub(crate) fn literal(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    out.push_str("    ");
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    let _ = chars.next();
                }
                out.push_str("\n    ");
            }
            '\n' | '\u{2028}' | '\u{2029}' => {
                out.push_str("\n    ");
            }
            _ => out.push(ch),
        }
    }
    out.push_str("\n\n");
    out
}

async fn export_ndjson() -> Result<(), JsValue> {
    if !is_owner() {
        return Ok(());
    }
    let progress = id("progress");
    let chunks = js_sys::Array::new();
    let mut after_seq: f64 = 0.0;
    let mut through_seq: Option<f64> = None;
    let mut count: f64 = 0.0;

    let result: Result<(), JsValue> = async {
        loop {
            let params = obj(&[
                ("after_seq", JsValue::from_f64(after_seq)),
                (
                    "through_seq",
                    through_seq
                        .map(JsValue::from_f64)
                        .unwrap_or(JsValue::UNDEFINED),
                ),
            ]);
            let res = runtime::request("api", &[JsValue::from_str("admin_export"), params]).await?;
            let res_through = get(&res, "through_seq");
            let current_through = match through_seq {
                Some(v) => v,
                None => {
                    if !js_sys::Number::is_safe_integer(&res_through) {
                        return Err(js_error("snapshot"));
                    }
                    let v = res_through.as_f64().unwrap();
                    through_seq = Some(v);
                    v
                }
            };
            let messages = get(&res, "messages");
            let has_more = get(&res, "has_more");
            let Some(has_more) = has_more.as_bool() else {
                return Err(js_error("snapshot"));
            };
            if res_through.as_f64() != Some(current_through) || !js_sys::Array::is_array(&messages)
            {
                return Err(js_error("snapshot"));
            }
            let msgs = messages.unchecked_into::<js_sys::Array>();
            let mut last = after_seq;
            for idx in 0..msgs.length() {
                let m = msgs.get(idx);
                let seq_val = get(&m, "seq");
                if !js_sys::Number::is_safe_integer(&seq_val) {
                    return Err(js_error("cursor"));
                }
                let seq = seq_val.as_f64().unwrap();
                if seq <= last || seq > current_through {
                    return Err(js_error("cursor"));
                }
                last = seq;
            }
            let next_after = get(&res, "next_after_seq");
            let bad_cursor = next_after.as_f64() != Some(last)
                || if has_more {
                    last <= after_seq || last >= current_through
                } else {
                    last != current_through
                };
            if bad_cursor {
                return Err(js_error("cursor"));
            }

            let lines = js_sys::Array::new();
            let sections = [
                ("room", get(&res, "rooms")),
                ("identity", get(&res, "identities")),
                ("event", get(&res, "events")),
                ("message", msgs.clone().into()),
            ];
            for (kind, rows) in sections {
                if let Some(row_arr) = rows.dyn_ref::<js_sys::Array>() {
                    for idx in 0..row_arr.length() {
                        let data = row_arr.get(idx);
                        let record = obj(&[("type", JsValue::from_str(kind)), ("data", data)]);
                        let serialized = js_sys::JSON::stringify(&record)?;
                        let mut line = serialized.as_string().unwrap_or_default();
                        line.push('\n');
                        lines.push(&JsValue::from_str(&line));
                    }
                }
            }
            chunks.push(make_blob(&lines, None)?.as_ref());
            count += msgs.length() as f64;
            progress.set_text_content(Some(&tr(
                "data.exportProgress",
                &[("count", format_number(count))],
            )));
            if !has_more {
                break;
            }
            after_seq = last;
        }
        download(
            chunks.as_ref(),
            &JsValue::from_str("application/x-ndjson"),
            &JsValue::from_str("jsonl"),
            &JsValue::UNDEFINED,
        );
        Ok(())
    }
    .await;

    progress.set_text_content(Some(""));
    result
}

async fn export_markdown() -> Result<(), JsValue> {
    if !is_owner() {
        return Ok(());
    }
    let selector = id("export-room")
        .dyn_into::<web_sys::HtmlSelectElement>()
        .expect("export-room should be a select element");
    let selected_id = selector.value();
    let rooms_val = runtime::read("rooms");
    let Some(rooms) = rooms_val.dyn_ref::<js_sys::Array>() else {
        return Ok(());
    };
    let mut found_room: Option<JsValue> = None;
    for idx in 0..rooms.length() {
        let r = rooms.get(idx);
        if get(&r, "id").as_string().as_deref() == Some(selected_id.as_str()) {
            found_room = Some(r);
            break;
        }
    }
    let Some(room) = found_room else {
        return Ok(());
    };

    selector.set_disabled(true);
    let md_progress = id("md-progress");

    let result: Result<(), JsValue> = async {
        let room_id = get(&room, "id");
        let newest = runtime::request(
            "api",
            &[
                JsValue::from_str("chat_read"),
                obj(&[
                    ("room_id", room_id.clone()),
                    ("limit", JsValue::from_f64(1.0)),
                ]),
            ],
        )
        .await?;
        runtime::try_invoke("validatePage", &[newest.clone(), room_id.clone()])?;
        let newest_msgs = get(&newest, "messages");
        let through = newest_msgs
            .dyn_ref::<js_sys::Array>()
            .and_then(|arr| {
                if arr.length() > 0 {
                    get(&arr.get(0), "seq").as_f64()
                } else {
                    None
                }
            })
            .unwrap_or(0.0);

        let room_name = js_str(&get(&room, "name"));
        let room_topic = get(&room, "topic");
        let header_text = if is_truthy(&room_topic) {
            format!("{room_name}\n{}", js_str(&room_topic))
        } else {
            room_name
        };
        let chunks = js_sys::Array::new();
        chunks.push(&JsValue::from_str(&format!(
            "# Rondclave\n\n{}",
            literal(&header_text)
        )));

        let mut after_seq: f64 = 0.0;
        let mut count: f64 = 0.0;
        while after_seq < through {
            let res = runtime::request(
                "api",
                &[
                    JsValue::from_str("chat_read"),
                    obj(&[
                        ("room_id", room_id.clone()),
                        ("after_seq", JsValue::from_f64(after_seq)),
                        ("limit", JsValue::from_f64(100.0)),
                    ]),
                ],
            )
            .await?;
            runtime::try_invoke(
                "validatePage",
                &[res.clone(), room_id.clone(), JsValue::from_f64(after_seq)],
            )?;
            let msgs = get(&res, "messages").unchecked_into::<js_sys::Array>();
            let lines = js_sys::Array::new();
            for idx in 0..msgs.length() {
                let m = msgs.get(idx);
                let seq = get(&m, "seq").as_f64().unwrap_or(0.0);
                if seq > through {
                    break;
                }
                let reply_to = get(&m, "reply_to");
                let quote_of = get(&m, "quote_of");
                let context = if is_truthy(&reply_to) {
                    format!(" · {}", tr("data.markdownReply", &[("number", reply_to)]))
                } else if is_truthy(&quote_of) {
                    format!(" · {}", tr("data.markdownQuote", &[("number", quote_of)]))
                } else {
                    String::new()
                };

                let mut metadata: Vec<String> = Vec::new();
                if let Some(attachments) = get(&m, "attachments").dyn_ref::<js_sys::Array>() {
                    for a_idx in 0..attachments.length() {
                        let f = attachments.get(a_idx);
                        metadata.push(format!(
                            "{} ({} B, SHA-256 {})",
                            tr("data.markdownAttachment", &[("file", get(&f, "name"))]),
                            js_str(&get(&f, "size")),
                            js_str(&get(&f, "sha256")),
                        ));
                    }
                }
                if let Some(mentions) = get(&m, "mentions").dyn_ref::<js_sys::Array>() {
                    for m_idx in 0..mentions.length() {
                        let target_id = mentions.get(m_idx);
                        let handle = runtime::invoke("mentionedAs", &[m.clone(), target_id]);
                        metadata.push(tr("data.markdownRecipient", &[("handle", handle)]));
                    }
                }
                if let Some(reactions) = get(&m, "reactions").dyn_ref::<js_sys::Array>() {
                    for r_idx in 0..reactions.length() {
                        let r = reactions.get(r_idx);
                        let emoji = js_str(&get(&r, "emoji"));
                        let who = js_str(&runtime::invoke("whoReacted", &[r]));
                        metadata.push(format!("{emoji} {who}"));
                    }
                }

                let author = get(&m, "author");
                let author_name = js_str(&get(&author, "display_name"));
                let public_id = js_str(&runtime::invoke("publicID", &[author]));
                let body = if get(&m, "kind").as_string().as_deref() == Some("deleted") {
                    t("message.deleted")
                } else {
                    js_str(&get(&m, "body"))
                };
                let mut block = format!("{author_name} (@{public_id})\n\n{body}");
                if !metadata.is_empty() {
                    block.push_str("\n\n");
                    block.push_str(&metadata.join("\n"));
                }
                let created_at = js_str(&get(&m, "created_at"));
                lines.push(&JsValue::from_str(&format!(
                    "## #{} · {}{}\n\n{}",
                    js_str(&get(&m, "seq")),
                    created_at,
                    context,
                    literal(&block)
                )));
                after_seq = seq;
                count += 1.0;
            }
            if lines.length() == 0 {
                return Err(js_error("cursor"));
            }
            chunks.push(make_blob(&lines, None)?.as_ref());
            md_progress.set_text_content(Some(&tr(
                "data.exportProgress",
                &[("count", format_number(count))],
            )));
        }
        download(
            chunks.as_ref(),
            &JsValue::from_str("text/markdown"),
            &JsValue::from_str("md"),
            &JsValue::UNDEFINED,
        );
        Ok(())
    }
    .await;

    selector.set_disabled(false);
    md_progress.set_text_content(Some(""));
    result
}

pub(crate) fn init() {
    let export_btn = id("export");
    {
        let btn = export_btn.clone();
        listen(export_btn.as_ref(), "click", move |_| {
            let btn = btn.clone();
            spawn_local(run_task(export_ndjson(), Some(btn)));
        });
    }

    let markdown_btn = id("markdown");
    {
        let btn = markdown_btn.clone();
        listen(markdown_btn.as_ref(), "click", move |_| {
            let btn = btn.clone();
            spawn_local(run_task(export_markdown(), Some(btn)));
        });
    }
}
