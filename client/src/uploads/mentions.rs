use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{future_to_promise, JsFuture};

use crate::dom;
use crate::runtime;

use super::{
    append_nodes, focus_no_scroll, hidden_set, make_button, make_el, replace_children_js,
    run_async_on_button, utf16_len, weak_deref, weak_new,
};

const DEFAULT_MENTION_PATTERN: &str =
    r"(^|[^a-zA-Z0-9_+./-])@([a-zA-Z0-9_-]{1,48})(?![a-zA-Z0-9_-])";
const PREFIX_PATTERN: &str = r"(?:^|[^a-zA-Z0-9_+./-])@([\p{L}\p{N}\p{M}_-]{0,80})$";
const REST_PATTERN: &str = r"^[a-zA-Z0-9_-]*";
const BLOCK_SEP_PATTERN: &str = r"[\r\n]|^(?:[ \t#>`~]|(?:[-+*]|\d+[.)])\s)";
const SPACER_PATTERN: &str = r"[a-zA-Z0-9_+./-]$";
const BACKTICK_RUN_PATTERN: &str = r"`+";

fn clone_mention_pattern() -> js_sys::RegExp {
    let raw = runtime::read("mentionPattern");
    if let Some(re) = raw.dyn_ref::<js_sys::RegExp>() {
        let src: String = re.source().into();
        let flags: String = re.flags().into();
        let ensured = if flags.contains('g') {
            flags
        } else {
            format!("{flags}g")
        };
        return js_sys::RegExp::new(&src, &ensured);
    }
    js_sys::RegExp::new(DEFAULT_MENTION_PATTERN, "g")
}

fn for_each_mention(value: &str, mut f: impl FnMut(u32, u32, u32, String)) {
    let re = clone_mention_pattern();
    while let Some(m) = re.exec(value) {
        let index = dom::get(m.as_ref(), "index").as_f64().unwrap_or(0.0) as u32;
        let full = m.get(0).as_string().unwrap_or_default();
        let lead = m.get(1).as_string().unwrap_or_default();
        let handle = m.get(2).as_string().unwrap_or_default();
        f(index, utf16_len(&lead), utf16_len(&full), handle);
        if full.is_empty() {
            re.set_last_index(re.last_index().saturating_add(1));
        }
    }
}

pub(crate) fn mention_ids(source: &JsValue) -> js_sys::Set {
    let ids = js_sys::Set::new(&JsValue::UNDEFINED);
    let Some(src) = source.as_string() else {
        return ids;
    };
    if !src.contains('@') {
        return ids;
    }
    let md = dom::get(&js_sys::global(), "RondclaveMarkdown");
    if !md.is_truthy() {
        return ids;
    }
    let ids_ref = ids.clone();
    let cb = Closure::wrap(Box::new(move |node: JsValue, value: JsValue| {
        if let Some(s) = value.as_string() {
            for_each_mention(&s, |_idx, _lead, _full, handle| {
                ids_ref.add(&JsValue::from_str(&handle.to_lowercase()));
            });
        }
        dom::call(&node, "append", &[value]);
    }) as Box<dyn FnMut(JsValue, JsValue)>);
    let _ = dom::call(&md, "render", &[source.clone(), cb.as_ref().clone()]);
    ids
}

pub(crate) fn decorate_markdown(root: &web_sys::Element) {
    if let Ok(codes) = root.query_selector_all("pre > code") {
        for idx in 0..codes.length() {
            let Some(code_node) = codes.item(idx) else {
                continue;
            };
            let Ok(code) = code_node.dyn_into::<web_sys::HtmlElement>() else {
                continue;
            };
            let Some(pre_el) = code.parent_element() else {
                continue;
            };
            let pre = pre_el.unchecked_into::<web_sys::HtmlElement>();
            let box_el = make_el("div", "code-block", None);
            let label = code
                .dataset()
                .get("language")
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| dom::t("markdown.code"));
            let tools = make_el("div", "row code-tools", None);

            let copy = make_el("button", "copy-code mini", Some(&dom::t("common.copy")))
                .unchecked_into::<web_sys::HtmlButtonElement>();
            copy.set_type("button");

            let box_weak = weak_new(box_el.as_ref());
            let code_weak = weak_new(code.as_ref());
            dom::listen(copy.as_ref(), "click", move |ev| {
                let Some(copy_btn) = ev
                    .current_target()
                    .and_then(|t| t.dyn_into::<web_sys::HtmlButtonElement>().ok())
                else {
                    return;
                };
                let copy_target: JsValue = copy_btn.clone().into();
                let box_weak = box_weak.clone();
                let code_weak = code_weak.clone();
                run_async_on_button(&copy_btn, async move {
                    let code_val = weak_deref(&code_weak);
                    let Some(code_el) = code_val.dyn_ref::<web_sys::Node>() else {
                        return Ok(JsValue::UNDEFINED);
                    };
                    let text = code_el.text_content().unwrap_or_default();
                    let clipboard = super::window().navigator().clipboard();
                    let copied = JsFuture::from(clipboard.write_text(&text)).await.is_ok();
                    if copied {
                        let _ = runtime::try_invoke("pulseInk", &[copy_target]);
                        let _ = runtime::try_invoke(
                            "notice",
                            &[JsValue::from_str(&dom::t("markdown.codeCopied"))],
                        );
                    } else {
                        let box_val = weak_deref(&box_weak);
                        let Some(box_node) = box_val.dyn_ref::<web_sys::Node>() else {
                            return Ok(JsValue::UNDEFINED);
                        };
                        if !box_node.is_connected() {
                            return Ok(JsValue::UNDEFINED);
                        }
                        if let Ok(Some(selection)) = super::window().get_selection() {
                            if let Ok(range) = dom::document().create_range() {
                                let _ = range.select_node_contents(code_el);
                                let _ = selection.remove_all_ranges();
                                let _ = selection.add_range(&range);
                            }
                        }
                        let _ = runtime::try_invoke(
                            "notice",
                            &[JsValue::from_str(&dom::t("markdown.manualCopy"))],
                        );
                    }
                    Ok(JsValue::UNDEFINED)
                });
            });

            let copy_label = dom::tr(
                "markdown.copyLabel",
                &[("language", JsValue::from_str(&label))],
            );
            let _ = copy.set_attribute("aria-label", &copy_label);
            let span = make_el("span", "", Some(&label));
            append_nodes(tools.as_ref(), &[span.into(), copy.into()]);
            let _ = pre.before_with_node_1(box_el.as_ref());
            pre.set_tab_index(0);
            append_nodes(box_el.as_ref(), &[tools.into(), pre.into()]);
        }
    }

    if let Ok(tables) = root.query_selector_all(".md-table-wrap") {
        let table_label = dom::t("markdown.table");
        for idx in 0..tables.length() {
            let Some(node) = tables.item(idx) else {
                continue;
            };
            if let Ok(table) = node.dyn_into::<web_sys::HtmlElement>() {
                table.set_tab_index(0);
                let _ = table.set_attribute("aria-label", &table_label);
            }
        }
    }
}

pub(crate) fn mentioned_as(msg: &JsValue, id: &JsValue) -> JsValue {
    let handles = dom::get(msg, "mention_handles");
    if handles.is_object()
        && !handles.is_null()
        && js_sys::Object::has_own(handles.unchecked_ref::<js_sys::Object>(), id)
    {
        js_sys::Reflect::get(&handles, id).unwrap_or_else(|_| id.clone())
    } else {
        id.clone()
    }
}

fn mention_tag(id: &str, spelling: &str) -> web_sys::Element {
    let b = make_el("bdi", "mention", Some(&format!("@{spelling}")));
    if let Some(html) = b.dyn_ref::<web_sys::HtmlElement>() {
        let _ = html.dataset().set("id", id);
    } else {
        let _ = b.set_attribute("data-id", id);
    }
    b
}

pub(crate) fn text_with_mentions(msg: &JsValue) -> web_sys::DocumentFragment {
    let text = make_el("div", "text markdown", None);
    let mut ids_order: Vec<(String, String)> = Vec::new();
    let mut ids_map: HashMap<String, usize> = HashMap::new();
    let mentions_val = dom::get(msg, "mentions");
    if let Some(iter) = js_sys::try_iter(&mentions_val).ok().flatten() {
        for item in iter.flatten() {
            let spelling = mentioned_as(msg, &item).as_string().unwrap_or_default();
            let id = item.as_string().unwrap_or_default();
            if let Some(&pos) = ids_map.get(&spelling) {
                ids_order[pos].1 = id;
            } else {
                let pos = ids_order.len();
                ids_order.push((spelling.clone(), id));
                ids_map.insert(spelling, pos);
            }
        }
    }

    let lookup_map: HashMap<String, String> = ids_order
        .iter()
        .map(|(spelling, id)| (spelling.clone(), id.clone()))
        .collect();
    let found: Rc<RefCell<HashSet<String>>> = Rc::new(RefCell::new(HashSet::new()));

    let body = dom::get(msg, "body");
    let has_body = body.is_truthy();
    if has_body {
        let md = dom::get(&js_sys::global(), "RondclaveMarkdown");
        if md.is_truthy() {
            let lookup_map = Rc::new(lookup_map);
            let found_cb = found.clone();
            let inline = Closure::wrap(Box::new(move |parent: JsValue, value: JsValue| {
                let js_str = value
                    .dyn_ref::<js_sys::JsString>()
                    .cloned()
                    .unwrap_or_else(|| {
                        js_sys::JsString::from(value.as_string().unwrap_or_default())
                    });
                let rust_str = value.as_string().unwrap_or_default();
                let mut start: u32 = 0;
                for_each_mention(&rust_str, |idx, lead_len, full_len, handle| {
                    let key = handle.to_lowercase();
                    if let Some(id) = lookup_map.get(&key) {
                        let before = js_str.slice(start, idx + lead_len);
                        let tag = mention_tag(id, &handle);
                        dom::call(&parent, "append", &[before.into(), tag.into()]);
                        found_cb.borrow_mut().insert(id.clone());
                        start = idx + full_len;
                    }
                });
                let tail = js_str.slice(start, js_str.length());
                dom::call(&parent, "append", &[tail.into()]);
            }) as Box<dyn FnMut(JsValue, JsValue)>);
            let rendered = dom::call(&md, "render", &[body.clone(), inline.as_ref().clone()]);
            append_nodes(text.as_ref(), &[rendered]);
        } else {
            text.set_text_content(body.as_string().as_deref());
        }
        decorate_markdown(&text);
    }

    let labels = make_el("div", "mentions", None);
    let found_ref = found.borrow();
    for (spelling, id) in &ids_order {
        if !found_ref.contains(id) {
            let _ = labels.append_child(&mention_tag(id, spelling));
        }
    }

    let block = dom::document().create_document_fragment();
    if labels.child_element_count() > 0 {
        let _ = block.append_child(&labels);
    }
    if has_body {
        let _ = block.append_child(&text);
    }
    block
}

pub(crate) fn close_mentions() {
    let lookup = runtime::read("lookup").as_f64().unwrap_or(0.0) + 1.0;
    runtime::write("lookup", &JsValue::from_f64(lookup));
    runtime::write("candidates", &js_sys::Array::new().into());
    let menu = runtime::id("mention-options");
    hidden_set(&menu, true);
    replace_children_js(menu.as_ref(), &[]);
    let _ = runtime::id("body").remove_attribute("aria-activedescendant");
    let _ = runtime::id("mention").set_attribute("aria-expanded", "false");
}

pub(crate) fn mention_prefix() -> Option<String> {
    let field = runtime::id("body").unchecked_into::<web_sys::HtmlTextAreaElement>();
    let sel_start = field.selection_start().ok().flatten()?;
    let sel_end = field.selection_end().ok().flatten()?;
    if sel_start != sel_end || field.read_only() || runtime::read("composing").is_truthy() {
        return None;
    }
    let full = js_sys::JsString::from(field.value());
    let before_js = full.slice(0, sel_start);
    let before_len = before_js.length();
    if before_len > 16000 {
        return None;
    }
    let before: String = before_js.clone().into();
    let re = js_sys::RegExp::new(PREFIX_PATTERN, "u");
    let matched = re.exec(&before)?;
    let prefix = matched.get(1).as_string()?;
    if before.contains('`') || before.contains("~~~") {
        let last_line = before.split('\n').next_back().unwrap_or("");
        let plain = last_line.replace("\\`", "");
        let tick_re = js_sys::RegExp::new(BACKTICK_RUN_PATTERN, "g");
        let mut count = 0usize;
        while tick_re.exec(&plain).is_some() {
            count += 1;
        }
        if count % 2 == 1 {
            return None;
        }
        let marker = "rclv_cursor_preview";
        let prefix_len = utf16_len(&prefix);
        let probe_head: String = before_js
            .slice(0, before_len.saturating_sub(prefix_len))
            .into();
        let probe = format!("{probe_head}{marker}");
        let ids = mention_ids(&JsValue::from_str(&probe));
        if !ids.has(&JsValue::from_str(marker)) {
            return None;
        }
    }
    Some(prefix)
}

pub(crate) fn choose_mention(person: &JsValue) {
    let prefix = mention_prefix();
    let field = runtime::id("body").unchecked_into::<web_sys::HtmlTextAreaElement>();
    close_mentions();
    let Some(prefix) = prefix else {
        return;
    };
    if !runtime::read("active").is_truthy() || field.read_only() {
        return;
    }
    let Ok(Some(end)) = field.selection_start() else {
        return;
    };
    let full = js_sys::JsString::from(field.value());
    let after: String = full.slice(end, full.length()).into();
    let rest_re = js_sys::RegExp::new(REST_PATTERN, "");
    let rest_len = rest_re
        .exec(&after)
        .and_then(|m| m.get(0).as_string())
        .map(|s| utf16_len(&s))
        .unwrap_or(0);
    let replacement = format!("@{} ", super::public_id(person));
    let start = end.saturating_sub(utf16_len(&prefix) + 1);
    let _ = dom::call(
        field.as_ref(),
        "setRangeText",
        &[
            JsValue::from_str(&replacement),
            JsValue::from(start),
            JsValue::from(end + rest_len),
            JsValue::from_str("end"),
        ],
    );
    focus_no_scroll(field.as_ref());
    let _ = runtime::try_invoke("updateComposer", &[]);
}

pub(crate) fn mention_author(view: &JsValue, msg: &JsValue) {
    let field = runtime::id("body").unchecked_into::<web_sys::HtmlTextAreaElement>();
    let active = runtime::read("active");
    if !super::same_js(view, &active) {
        return;
    }
    let can_write = runtime::try_invoke("canWrite", &[dom::get(view, "room")])
        .map(|v| v.is_truthy())
        .unwrap_or(false);
    let me = runtime::read("me");
    let author = dom::get(msg, "author");
    let author_id = dom::get(&author, "id");
    let me_id = if me.is_truthy() {
        dom::get(&me, "id")
    } else {
        JsValue::UNDEFINED
    };
    if !can_write
        || field.read_only()
        || runtime::read("composing").is_truthy()
        || dom::get(msg, "kind").as_string().as_deref() != Some("text")
        || super::same_js(&author_id, &me_id)
    {
        return;
    }
    let handles = dom::get(view, "handles");
    let spelling = if handles.is_truthy() {
        dom::call(&handles, "get", std::slice::from_ref(&author_id))
            .as_string()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| super::public_id(&author))
    } else {
        super::public_id(&author)
    };
    let val = field.value();
    let existing = mention_ids(&JsValue::from_str(&val));
    if !existing.has(&JsValue::from_str(&spelling)) {
        let sep_re = js_sys::RegExp::new(BLOCK_SEP_PATTERN, "");
        let separator = if sep_re.test(&val) { "\n\n" } else { " " };
        let prefix = format!("@{spelling}{separator}");
        let at_start = field.selection_start().ok().flatten() == Some(0)
            && field.selection_end().ok().flatten() == Some(0);
        let _ = dom::call(
            field.as_ref(),
            "setRangeText",
            &[
                JsValue::from_str(&prefix),
                JsValue::from(0u32),
                JsValue::from(0u32),
                JsValue::from_str("preserve"),
            ],
        );
        if at_start {
            let len = utf16_len(&prefix);
            let _ = field.set_selection_range(len, len);
        }
    }
    let draft = dom::get(view, "draft");
    let mut map_val = dom::get(&draft, "authorMentions");
    if map_val.is_null() || map_val.is_undefined() {
        let map = js_sys::Map::new();
        dom::set(&draft, "authorMentions", map.as_ref());
        map_val = map.into();
    }
    if let Some(map) = map_val.dyn_ref::<js_sys::Map>() {
        map.set(&JsValue::from_str(&spelling), &author_id);
    }
    close_mentions();
    focus_no_scroll(field.as_ref());
    let _ = runtime::try_invoke("updateComposer", &[]);
}

pub(crate) fn select_candidate(i: f64) {
    let candidates = runtime::read("candidates");
    let len = candidates
        .dyn_ref::<js_sys::Array>()
        .map(|a| a.length() as i32)
        .unwrap_or(0);
    if len == 0 {
        return;
    }
    let selected = ((i as i32 % len) + len) % len;
    runtime::write("selected", &JsValue::from(selected));
    let rows = runtime::id("mention-options").children();
    for j in 0..rows.length() {
        if let Some(row) = rows.item(j) {
            let is_sel = if j as i32 == selected {
                "true"
            } else {
                "false"
            };
            let _ = row.set_attribute("aria-selected", is_sel);
        }
    }
    if let Some(active_row) = rows.item(selected as u32) {
        let _ = runtime::id("body").set_attribute("aria-activedescendant", &active_row.id());
        let opts = web_sys::ScrollIntoViewOptions::new();
        opts.set_block(web_sys::ScrollLogicalPosition::Nearest);
        active_row.scroll_into_view_with_scroll_into_view_options(&opts);
    }
}

pub(crate) fn suggest() -> js_sys::Promise {
    close_mentions();
    let version = runtime::read("lookup").as_f64().unwrap_or(0.0);
    let prefix = mention_prefix();
    let Some(prefix) = prefix else {
        return js_sys::Promise::resolve(&JsValue::UNDEFINED);
    };
    if !runtime::read("active").is_truthy() {
        return js_sys::Promise::resolve(&JsValue::UNDEFINED);
    }
    future_to_promise(async move {
        let people_val = match runtime::request("participants", &[]).await {
            Ok(p) => p,
            Err(_) => {
                if runtime::read("lookup").as_f64().unwrap_or(0.0) == version {
                    let _ = runtime::try_invoke(
                        "notice",
                        &[JsValue::from_str(&dom::t("message.mentionsLoadFailed"))],
                    );
                }
                return Ok(JsValue::UNDEFINED);
            }
        };
        if runtime::read("lookup").as_f64().unwrap_or(0.0) != version
            || mention_prefix().as_deref() != Some(prefix.as_str())
        {
            return Ok(JsValue::UNDEFINED);
        }
        let query = prefix.to_lowercase();
        let filtered = js_sys::Array::new();
        if let Some(arr) = people_val.dyn_ref::<js_sys::Array>() {
            for idx in 0..arr.length() {
                if filtered.length() >= 16 {
                    break;
                }
                let person = arr.get(idx);
                let pub_id = super::public_id(&person);
                let display = dom::get(&person, "display_name")
                    .as_string()
                    .unwrap_or_default()
                    .to_lowercase();
                if pub_id.starts_with(&query) || display.starts_with(&query) {
                    filtered.push(&person);
                }
            }
        }
        runtime::write("candidates", filtered.as_ref());
        if filtered.length() == 0 {
            return Ok(JsValue::UNDEFINED);
        }
        let menu = runtime::id("mention-options");
        let mut nodes: Vec<JsValue> = Vec::with_capacity(filtered.length() as usize);
        for i in 0..filtered.length() {
            let person = filtered.get(i);
            let person_click = person.clone();
            let row = make_button("", "mention-option", move || choose_mention(&person_click));
            row.set_tab_index(-1);
            row.set_id(&format!("option-{i}"));
            let person_id = dom::get(&person, "id");
            if let Some(id_str) = person_id.as_string() {
                let _ = row.dataset().set("id", &id_str);
            }
            let _ = row.set_attribute("role", "option");
            dom::listen(row.as_ref(), "mousedown", |ev| {
                ev.prevent_default();
            });
            let portrait =
                runtime::try_invoke("portrait", &[person_id]).unwrap_or(JsValue::UNDEFINED);
            let name = runtime::try_invoke("displayName", &[person]).unwrap_or(JsValue::UNDEFINED);
            append_nodes(row.as_ref(), &[portrait, name]);
            nodes.push(row.into());
        }
        replace_children_js(menu.as_ref(), &nodes);
        hidden_set(&menu, false);
        let _ = runtime::id("mention").set_attribute("aria-expanded", "true");
        select_candidate(0.0);
        Ok(JsValue::UNDEFINED)
    })
}

pub(crate) fn wire_mentions() {
    let mention_btn = runtime::id("mention");
    dom::listen(mention_btn.as_ref(), "click", |_ev| {
        let field = runtime::id("body").unchecked_into::<web_sys::HtmlTextAreaElement>();
        if field.read_only() || runtime::read("composing").is_truthy() {
            return;
        }
        focus_no_scroll(field.as_ref());
        if mention_prefix().is_none() {
            let sel_start = field.selection_start().ok().flatten().unwrap_or(0);
            let sel_end = field.selection_end().ok().flatten().unwrap_or(sel_start);
            let before: String = js_sys::JsString::from(field.value())
                .slice(0, sel_start)
                .into();
            let re = js_sys::RegExp::new(SPACER_PATTERN, "");
            let spacer = if re.test(&before) { " " } else { "" };
            let insert = format!("{spacer}@");
            let _ = dom::call(
                field.as_ref(),
                "setRangeText",
                &[
                    JsValue::from_str(&insert),
                    JsValue::from(sel_start),
                    JsValue::from(sel_end),
                    JsValue::from_str("end"),
                ],
            );
            let _ = runtime::try_invoke("updateComposer", &[]);
        }
        let _ = suggest();
    });

    let body = runtime::id("body");
    dom::listen(body.as_ref(), "click", |_ev| {
        let _ = suggest();
    });

    let doc = dom::document();
    dom::listen(doc.as_ref(), "pointerdown", |ev| {
        let Some(target) = ev
            .target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
        else {
            return;
        };
        if target
            .closest("#mention-options, #body, #mention")
            .ok()
            .flatten()
            .is_none()
        {
            close_mentions();
        }
        if target
            .closest(".action-menu, .more, #emoji-dialog")
            .ok()
            .flatten()
            .is_none()
        {
            let _ = runtime::try_invoke("closeActions", &[]);
        }
    });
}
