use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;

use crate::dom::{call, document, get, set, t, tr};
use crate::runtime::{id, invoke, obj, read, request, try_invoke, write};

use super::{
    get_body_value, is_disabled, is_hidden, is_safe_integer, js_strict_eq, js_to_string, js_trim,
    json_stringify, nullish_default, open_room_inner, run_spawn, set_body_value,
};

const MAX_MESSAGE_CHARS: usize = 8000;
const MAX_MENTIONS: u32 = 16;

fn is_composing() -> bool {
    read("composing").is_truthy()
}

fn set_composing(value: bool) {
    write("composing", &JsValue::from_bool(value));
}

pub(crate) fn update_composer_impl() {
    let active = read("active");
    if !active.is_truthy() {
        return;
    }
    let draft = get(&active, "draft");
    let reply = get(&draft, "reply");
    let reply_alignment = read("replyAlignment");
    if reply_alignment.is_truthy() {
        let reply_seq = if reply.is_null() || reply.is_undefined() {
            JsValue::UNDEFINED
        } else {
            get(&reply, "seq")
        };
        if !js_strict_eq(&get(&reply_alignment, "seq"), &reply_seq) {
            invoke("clearReplyAlignment", &[]);
        }
    }

    let body = get_body_value();
    set(&draft, "body", &body.clone().into());

    let author_mentions = get(&draft, "authorMentions");
    if author_mentions.is_truthy() {
        let map: js_sys::Map = author_mentions.unchecked_into();
        if map.size() > 0 {
            let lower = body.to_lowercase();
            let keys = js_sys::Array::from(&map.keys());
            for i in 0..keys.length() {
                let spelling = keys.get(i);
                let needle = format!("@{}", js_to_string(&spelling));
                if !lower.contains(&needle) {
                    map.delete(&spelling);
                }
            }
        }
    }

    let count = body.chars().count();
    let writable = invoke("canWrite", &[get(&active, "room")]).is_truthy();
    let has_attempt = get(&draft, "attempt").is_truthy();
    let sending = get(&draft, "sending").is_truthy();
    let locked = !writable || has_attempt || sending;
    let quote = get(&draft, "quote");
    let files_len = get(&get(&draft, "files"), "length").as_f64().unwrap_or(0.0);
    let empty = js_trim(&body).is_empty() && !quote.is_truthy() && files_len == 0.0;
    let storage_full = get(&read("control"), "storage_full").is_truthy();
    let can_send = writable
        && !sending
        && count <= MAX_MESSAGE_CHARS
        && !empty
        && (has_attempt || !storage_full);

    let reference = if reply.is_truthy() {
        obj(&[
            ("kind", "reply".into()),
            ("preview", invoke("preview", &[reply])),
        ])
    } else if quote.is_truthy() {
        obj(&[
            ("kind", "quote".into()),
            ("preview", invoke("preview", &[quote])),
        ])
    } else {
        JsValue::UNDEFINED
    };

    call(
        &read("chatShell"),
        "showComposer",
        &[obj(&[
            ("count", JsValue::from_f64(count as f64)),
            ("locked", locked.into()),
            ("sending", sending.into()),
            ("attempt", has_attempt.into()),
            ("canSend", can_send.into()),
            ("reference", reference),
        ])],
    );

    if let Ok(buttons) = document().query_selector_all(".remove-file") {
        for i in 0..buttons.length() {
            if let Some(node) = buttons.item(i) {
                set(node.as_ref(), "disabled", &locked.into());
            }
        }
    }
    if locked {
        invoke("closeAttachmentMenu", &[]);
    }

    let send_error = id("send-error");
    if !is_hidden(&send_error) {
        let draft_tray = id("draft-tray");
        if let (Some(err_el), Some(tray_el)) = (
            send_error.dyn_ref::<web_sys::HtmlElement>(),
            draft_tray.dyn_ref::<web_sys::HtmlElement>(),
        ) {
            draft_tray.set_scroll_top(err_el.offset_top() - tray_el.offset_top());
        }
    }
    invoke("growComposer", &[]);
}

pub(crate) fn wire_composer() {
    let body = id("body");

    let on_comp_start = Closure::wrap(Box::new(|| {
        set_composing(true);
        invoke("closeAttachmentMenu", &[]);
        invoke("closeMentions", &[]);
    }) as Box<dyn FnMut()>);
    set(
        body.as_ref(),
        "oncompositionstart",
        &on_comp_start.into_js_value(),
    );

    let on_comp_end = Closure::wrap(Box::new(|| {
        set_composing(false);
        update_composer_impl();
        let _ = invoke("suggest", &[]);
    }) as Box<dyn FnMut()>);
    set(
        body.as_ref(),
        "oncompositionend",
        &on_comp_end.into_js_value(),
    );

    let on_blur = Closure::wrap(Box::new(|| {
        set_composing(false);
        invoke("flushTypingIdle", &[]);
    }) as Box<dyn FnMut()>);
    set(body.as_ref(), "onblur", &on_blur.into_js_value());

    let on_input = Closure::wrap(Box::new(|| {
        invoke("closeAttachmentMenu", &[]);
        update_composer_impl();
        invoke("pulseTyping", &[]);
        let _ = invoke("suggest", &[]);
    }) as Box<dyn FnMut()>);
    set(body.as_ref(), "oninput", &on_input.into_js_value());

    let on_keydown = Closure::wrap(Box::new(|event: web_sys::Event| {
        let Ok(e) = event.dyn_into::<web_sys::KeyboardEvent>() else {
            return;
        };
        if is_composing() || e.is_composing() || e.key_code() == 229 {
            return;
        }
        let key = e.key();
        let candidates = read("candidates");
        let cand_len = get(&candidates, "length").as_f64().unwrap_or(0.0) as u32;
        if cand_len > 0 && !e.meta_key() && !e.ctrl_key() && !e.shift_key() {
            if key == "ArrowDown" || key == "ArrowUp" {
                e.prevent_default();
                let selected = read("selected").as_f64().unwrap_or(0.0);
                let delta = if key == "ArrowDown" { 1.0 } else { -1.0 };
                invoke("selectCandidate", &[JsValue::from_f64(selected + delta)]);
                return;
            }
            if key == "Enter" || key == "Tab" {
                e.prevent_default();
                let selected = read("selected").as_f64().unwrap_or(0.0) as u32;
                let choice = get(&candidates, &selected.to_string());
                invoke("chooseMention", &[choice]);
                return;
            }
            if key == "ArrowLeft" || key == "ArrowRight" {
                invoke("closeMentions", &[]);
            }
        }
        if key == "Enter" && (e.meta_key() || e.ctrl_key()) && !is_disabled(&id("send")) {
            e.prevent_default();
            if let Ok(form) = id("composer").dyn_into::<web_sys::HtmlFormElement>() {
                let _ = form.request_submit();
            }
        }
    }) as Box<dyn FnMut(web_sys::Event)>);
    set(body.as_ref(), "onkeydown", &on_keydown.into_js_value());

    let cancel_reply = id("cancel-reply");
    let on_cancel_reply = Closure::wrap(Box::new(|| {
        let draft = get(&read("active"), "draft");
        set(&draft, "reply", &JsValue::NULL);
        set(&draft, "quote", &JsValue::NULL);
        update_composer_impl();
    }) as Box<dyn FnMut()>);
    set(
        cancel_reply.as_ref(),
        "onclick",
        &on_cancel_reply.into_js_value(),
    );

    let abandon = id("abandon");
    let on_abandon = Closure::wrap(Box::new(|| {
        let active = read("active");
        if !active.is_truthy() {
            return;
        }
        let draft = get(&active, "draft");
        if get(&draft, "sending").is_truthy() {
            return;
        }
        let confirmed = web_sys::window()
            .and_then(|w| w.confirm_with_message(&t("message.discardUncertain")).ok())
            .unwrap_or(false);
        if !confirmed {
            return;
        }
        invoke("cancelUploads", &[get(&draft, "attempt")]);
        set(&draft, "attempt", &JsValue::NULL);
        set(&draft, "reply", &JsValue::NULL);
        set(&draft, "quote", &JsValue::NULL);
        invoke("discardFiles", std::slice::from_ref(&draft));
        invoke("drawFiles", &[draft]);
        set_body_value(&"".into());
        update_composer_impl();
    }) as Box<dyn FnMut()>);
    set(abandon.as_ref(), "onclick", &on_abandon.into_js_value());

    let composer = id("composer");
    let on_submit = Closure::wrap(Box::new(|event: web_sys::Event| {
        event.prevent_default();
        let view = read("active");
        let room = if view.is_truthy() {
            get(&view, "room")
        } else {
            JsValue::UNDEFINED
        };
        if !invoke("canWrite", &[room]).is_truthy() || is_composing() || is_disabled(&id("send")) {
            return;
        }
        let draft = get(&view, "draft");
        invoke("clearNotice", &[]);
        invoke("closeMentions", &[]);
        invoke("flushTypingIdle", &[]);
        let session = read("sessionVersion");
        let retrying = get(&draft, "attempt").is_truthy();
        set(&draft, "sending", &true.into());
        invoke("clearReplyAlignment", &[]);
        update_composer_impl();

        run_spawn(None, async move {
            submit_composer(view, draft, session, retrying).await
        });
    }) as Box<dyn FnMut(web_sys::Event)>);
    set(composer.as_ref(), "onsubmit", &on_submit.into_js_value());
}

enum SendOutcome {
    Returned,
    Confirmed(JsValue),
}

async fn submit_composer(
    view: JsValue,
    draft: JsValue,
    session: JsValue,
    retrying: bool,
) -> Result<(), JsValue> {
    let mut staging: Option<JsValue> = None;

    let send_result = perform_send(&view, &draft, &session, retrying, &mut staging).await;
    let mut rethrow: Option<JsValue> = None;
    let mut confirmed: Option<JsValue> = None;

    match send_result {
        Ok(SendOutcome::Confirmed(sent)) => confirmed = Some(sent),
        Ok(SendOutcome::Returned) => {}
        Err(err) => {
            if js_strict_eq(&read("sessionVersion"), &session) {
                if !get(&draft, "attempt").is_truthy() {
                    if let Some(ref st) = staging {
                        invoke("cancelUploads", std::slice::from_ref(st));
                    }
                    if staging.is_some() && get(&err, "code").is_truthy() {
                        rethrow = Some(err);
                    } else {
                        invoke("notice", &[t("message.invalidSendContext").into()]);
                    }
                } else if invoke("rejected", std::slice::from_ref(&err)).is_truthy() {
                    write("roster", &JsValue::NULL);
                    if !retrying {
                        invoke("cancelUploads", &[get(&draft, "attempt")]);
                        set(&draft, "attempt", &JsValue::NULL);
                    }
                    rethrow = Some(err);
                } else if !js_strict_eq(&get(&read("active"), "id"), &get(&view, "id")) {
                    invoke("notice", &[t("message.otherRoomUnconfirmed").into()]);
                }
            }
        }
    }

    set(&draft, "sending", &false.into());
    if js_strict_eq(&get(&read("active"), "draft"), &draft) {
        if staging.is_some() {
            invoke("drawFiles", std::slice::from_ref(&draft));
        }
        update_composer_impl();
    }

    if let Some(err) = rethrow {
        return Err(err);
    }
    let Some(sent) = confirmed else {
        return Ok(());
    };

    let refresh_res = async {
        if read("deltaEnabled").is_truthy() {
            if js_strict_eq(&read("active"), &view) {
                try_invoke("acceptDeltaMessage", &[view.clone(), sent.clone()])?;
            }
            return Ok(());
        }
        let view_last = get(&view, "last").as_f64().unwrap_or(0.0);
        let sent_seq = get(&sent, "seq").as_f64().unwrap_or(0.0);
        if js_strict_eq(&read("active"), &view) && view_last < sent_seq {
            open_room_inner(get(&view, "room"), JsValue::UNDEFINED, JsValue::UNDEFINED).await?;
        }
        let current_active = read("active");
        if js_strict_eq(&get(&current_active, "id"), &get(&view, "id"))
            && !get(&current_active, "loaded").is_truthy()
        {
            invoke("notice", &[t("message.sentNeedsReload").into()]);
            return Ok(());
        }
        request("refresh", &[]).await?;
        Ok::<(), JsValue>(())
    }
    .await;

    if refresh_res.is_err() {
        invoke("notice", &[t("message.sentRefreshFailed").into()]);
    }
    Ok(())
}

async fn perform_send(
    view: &JsValue,
    draft: &JsValue,
    session: &JsValue,
    retrying: bool,
    staging: &mut Option<JsValue>,
) -> Result<SendOutcome, JsValue> {
    let view_id = get(view, "id");
    let draft_files: js_sys::Array = get(draft, "files").unchecked_into();

    if !get(draft, "attempt").is_truthy() {
        let Some(attempt) =
            build_attempt(view_id.clone(), draft, &draft_files, session, staging).await?
        else {
            return Ok(SendOutcome::Returned);
        };
        set(draft, "attempt", &attempt);
    }

    let attempt_val = get(draft, "attempt");
    let sent = match request("api", &["chat_send".into(), attempt_val.clone()]).await {
        Ok(sent) => sent,
        Err(error) => {
            let expired = get(&error, "code").as_string().as_deref() == Some("UPLOAD_EXPIRED");
            if !retrying || !expired || !get(&attempt_val, "viewer").is_truthy() {
                return Err(error);
            }
            // Rebuild only expired temporary upload slots without changing client_msg_id.
            *staging = Some(attempt_val.clone());
            request(
                "api",
                &[
                    "chat_cancel_upload".into(),
                    obj(&[("client_msg_id", get(&attempt_val, "client_msg_id"))]),
                ],
            )
            .await?;
            let files: js_sys::Array = request(
                "prepareUploads",
                &[draft.clone(), attempt_val.clone(), session.clone()],
            )
            .await?
            .unchecked_into();
            let prev_attachments: js_sys::Array = get(&attempt_val, "attachments").unchecked_into();
            for i in 0..files.length() {
                let new_sha = get(&files.get(i), "sha256");
                let old_sha = get(&prev_attachments.get(i), "sha256");
                if !js_strict_eq(&new_sha, &old_sha) {
                    return Err(js_sys::Error::new("changed").into());
                }
            }
            let updated = js_sys::Array::new();
            for i in 0..prev_attachments.length() {
                let copy = js_sys::Object::new();
                js_sys::Object::assign(
                    &copy,
                    &prev_attachments.get(i).unchecked_into::<js_sys::Object>(),
                );
                let copy_val: JsValue = copy.into();
                set(&copy_val, "upload_id", &get(&files.get(i), "upload_id"));
                updated.push(&copy_val);
            }
            set(&attempt_val, "attachments", &updated.into());
            request("api", &["chat_send".into(), attempt_val]).await?
        }
    };

    let attempt = get(draft, "attempt");
    if !send_response_matches(&sent, &view_id, &attempt, &draft_files) {
        return Err(js_sys::Error::new("unconfirmed").into());
    }

    set(draft, "body", &"".into());
    set(draft, "authorMentions", &JsValue::NULL);
    set(draft, "reply", &JsValue::NULL);
    set(draft, "quote", &JsValue::NULL);
    set(draft, "attempt", &JsValue::NULL);
    invoke("discardFiles", std::slice::from_ref(draft));
    set(view, "manualUnread", &false.into());
    set(view, "unreadFirstSeq", &JsValue::UNDEFINED);
    if js_strict_eq(&get(&read("active"), "id"), &view_id) {
        set_body_value(&"".into());
        invoke("drawFiles", std::slice::from_ref(draft));
    }
    Ok(SendOutcome::Confirmed(sent))
}

async fn build_attempt(
    view_id: JsValue,
    draft: &JsValue,
    draft_files: &js_sys::Array,
    session: &JsValue,
    staging: &mut Option<JsValue>,
) -> Result<Option<JsValue>, JsValue> {
    let reply = get(draft, "reply");
    let quote = get(draft, "quote");
    let target = if reply.is_truthy() {
        reply.clone()
    } else {
        quote.clone()
    };
    let raw_body = get(draft, "body").as_string().unwrap_or_default();
    let body = if js_trim(&raw_body).is_empty() {
        String::new()
    } else {
        raw_body
    };
    let tokens: js_sys::Set = try_invoke("mentionIDs", &[body.clone().into()])?.unchecked_into();
    let people: js_sys::Array = if tokens.size() > 0 {
        request("participants", &[true.into(), view_id.clone()])
            .await?
            .unchecked_into()
    } else {
        js_sys::Array::new()
    };

    let targets = js_sys::Map::new();
    for i in 0..people.length() {
        let person = people.get(i);
        let handle = invoke("publicID", std::slice::from_ref(&person));
        targets.set(&handle, &get(&person, "id"));
    }

    let author_mentions = get(draft, "authorMentions");
    if author_mentions.is_truthy() {
        let map: js_sys::Map = author_mentions.unchecked_into();
        let entries = js_sys::Array::from(&map.entries());
        for i in 0..entries.length() {
            let pair: js_sys::Array = entries.get(i).unchecked_into();
            let spelling = pair.get(0);
            let expected_id = pair.get(1);
            if tokens.has(&spelling) && !js_strict_eq(&targets.get(&spelling), &expected_id) {
                invoke(
                    "notice",
                    &[tr("message.mentionUnavailable", &[("handle", spelling)]).into()],
                );
                return Ok(None);
            }
        }
    }

    let mentions = js_sys::Array::new();
    let token_values = js_sys::Array::from(&tokens.values());
    for i in 0..token_values.length() {
        let resolved = targets.get(&token_values.get(i));
        if resolved.is_truthy() {
            mentions.push(&resolved);
        }
    }
    if mentions.length() > MAX_MENTIONS {
        invoke("notice", &[t("message.mentionLimit").into()]);
        return Ok(None);
    }

    let client_msg_id = call(&get(&js_sys::global(), "crypto"), "randomUUID", &[]);
    let reply_to = if reply.is_truthy() {
        get(&reply, "seq")
    } else {
        JsValue::UNDEFINED
    };
    let quote_of = if quote.is_truthy() {
        get(&quote, "seq")
    } else {
        JsValue::UNDEFINED
    };
    let attempt = obj(&[
        ("room_id", view_id.clone()),
        ("body", body.into()),
        ("reply_to", reply_to),
        ("quote_of", quote_of),
        ("client_msg_id", client_msg_id),
        ("mentions", mentions.into()),
    ]);

    let total_bytes: f64 = (0..draft_files.length())
        .map(|i| {
            get(&get(&draft_files.get(i), "file"), "size")
                .as_f64()
                .unwrap_or(0.0)
        })
        .sum();
    let mib = read("MiB").as_f64().unwrap_or((1024 * 1024) as f64);

    let attachments = if total_bytes > mib {
        set(&attempt, "viewer", &invoke("viewer", &[]));
        *staging = Some(attempt.clone());
        request(
            "prepareUploads",
            &[draft.clone(), attempt.clone(), session.clone()],
        )
        .await?
    } else {
        let promises = js_sys::Array::new();
        for i in 0..draft_files.length() {
            let p = try_invoke("encodeFile", &[draft_files.get(i)])?;
            promises.push(&p);
        }
        JsFuture::from(js_sys::Promise::all(&promises)).await?
    };
    set(&attempt, "attachments", &attachments);

    let drafts: js_sys::Map = read("drafts").unchecked_into();
    if !js_strict_eq(&read("sessionVersion"), session)
        || !js_strict_eq(&drafts.get(&view_id), draft)
    {
        return Ok(None);
    }

    let current_reply = get(draft, "reply");
    let current_target = if current_reply.is_truthy() {
        current_reply
    } else {
        get(draft, "quote")
    };
    if target.is_truthy() && !js_strict_eq(&target, &current_target) {
        if let Some(ref st) = staging {
            invoke("cancelUploads", std::slice::from_ref(st));
        }
        invoke("notice", &[t("message.referenceDeletedBeforeSend").into()]);
        return Ok(None);
    }

    Ok(Some(attempt))
}

fn send_response_matches(
    sent: &JsValue,
    view_id: &JsValue,
    attempt: &JsValue,
    draft_files: &js_sys::Array,
) -> bool {
    let sent_atts_val = get(sent, "attachments");
    let atts_ok = if js_sys::Array::is_array(&sent_atts_val) {
        let sent_atts: js_sys::Array = sent_atts_val.unchecked_into();
        sent_atts.length() == draft_files.length()
            && (0..sent_atts.length()).all(|i| {
                let sf = sent_atts.get(i);
                let df = get(&draft_files.get(i), "file");
                js_strict_eq(&get(&sf, "name"), &get(&df, "name"))
                    && js_strict_eq(&get(&sf, "size"), &get(&df, "size"))
            })
    } else {
        false
    };

    is_safe_integer(&get(sent, "seq"))
        && js_strict_eq(&get(sent, "room_id"), view_id)
        && js_strict_eq(&get(&get(sent, "author"), "id"), &get(&read("me"), "id"))
        && js_strict_eq(&get(sent, "body"), &get(attempt, "body"))
        && js_strict_eq(
            &get(sent, "reply_to"),
            &nullish_default(&get(attempt, "reply_to"), JsValue::NULL),
        )
        && js_strict_eq(
            &get(sent, "quote_of"),
            &nullish_default(&get(attempt, "quote_of"), JsValue::NULL),
        )
        && json_stringify(&get(sent, "mentions")) == json_stringify(&get(attempt, "mentions"))
        && atts_ok
}
