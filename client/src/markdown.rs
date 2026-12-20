use js_sys::{Array, Function, Number, Object, Reflect};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Document, DocumentFragment, Element, HtmlOListElement, Node, Text, Url};

use crate::dom::{document, get, set};

const MAX_DEPTH: usize = 24;
const MAX_NODES: i32 = 4096;
const MAX_UTF16: usize = 16_000;
const MAX_CHARS: usize = 8_000;
const MAX_LINES: usize = 1_024;
const MAX_TABLE_WORK: usize = 8_192;
const MAX_HREF_UTF16: usize = 2_048;

fn is_js_whitespace(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\x0b' | '\x0c' | '\r' | ' ' | '\u{00a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

fn has_http_scheme_and_authority_start(s: &str) -> bool {
    let bytes = s.as_bytes();
    let rest = if bytes.len() >= 7 && bytes[..7].eq_ignore_ascii_case(b"http://") {
        &s[7..]
    } else if bytes.len() >= 8 && bytes[..8].eq_ignore_ascii_case(b"https://") {
        &s[8..]
    } else {
        return false;
    };
    match rest.chars().next() {
        Some(c) => !matches!(c, '/' | '?' | '#' | '\\'),
        None => false,
    }
}

fn has_forbidden_href_char(s: &str) -> bool {
    s.chars().any(|c| {
        is_js_whitespace(c)
            || c == '\\'
            || matches!(
                c,
                '\u{0000}'..='\u{001f}'
                    | '\u{007f}'..='\u{009f}'
                    | '\u{202a}'..='\u{202e}'
                    | '\u{2066}'..='\u{2069}'
            )
    })
}

fn destination(href: &JsValue) -> Option<String> {
    let raw = href.as_string()?;
    if raw.encode_utf16().take(MAX_HREF_UTF16 + 1).count() > MAX_HREF_UTF16
        || !has_http_scheme_and_authority_start(&raw)
        || has_forbidden_href_char(&raw)
    {
        return None;
    }
    let url = Url::new(&raw).ok()?;
    let protocol = url.protocol();
    if (protocol != "https:" && protocol != "http:")
        || url.hostname().is_empty()
        || !url.username().is_empty()
        || !url.password().is_empty()
    {
        return None;
    }
    Some(url.href())
}

fn split_js_lines(source: &str) -> Vec<&str> {
    let bytes = source.as_bytes();
    let mut lines = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\r' => {
                lines.push(&source[start..i]);
                if i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                    i += 2;
                } else {
                    i += 1;
                }
                start = i;
            }
            b'\n' => {
                lines.push(&source[start..i]);
                i += 1;
                start = i;
            }
            _ => i += 1,
        }
    }
    lines.push(&source[start..]);
    lines
}

// GFM fills missing cells, so even a short message can expand into a large
// table. Bound the work before tokenization as well as during DOM creation.
fn bounded(source: &str) -> bool {
    if source.encode_utf16().take(MAX_UTF16 + 1).count() > MAX_UTF16 {
        return false;
    }
    if source.chars().take(MAX_CHARS + 1).count() > MAX_CHARS {
        return false;
    }
    let lines = split_js_lines(source);
    let line_count = lines.len();
    if line_count > MAX_LINES {
        return false;
    }
    for line in lines {
        let pipe_parts = line.as_bytes().iter().filter(|&&b| b == b'|').count() + 1;
        if pipe_parts.saturating_mul(line_count) > MAX_TABLE_WORK {
            return false;
        }
        let quote_parts = line
            .bytes()
            .take_while(|&b| matches!(b, b'\t' | b' ' | b'>'))
            .filter(|&b| b == b'>')
            .count()
            + 1;
        if quote_parts > MAX_DEPTH + 1 {
            return false;
        }
    }
    true
}

fn js_to_string(val: &JsValue) -> String {
    if let Some(s) = val.as_string() {
        return s;
    }
    if val.is_undefined() {
        return "undefined".to_string();
    }
    if val.is_null() {
        return "null".to_string();
    }
    if let Some(b) = val.as_bool() {
        return if b { "true" } else { "false" }.to_string();
    }
    let string_ctor = get(&js_sys::global(), "String");
    if let Some(func) = string_ctor.dyn_ref::<Function>() {
        if let Ok(res) = func.call1(&JsValue::UNDEFINED, val) {
            if let Some(s) = res.as_string() {
                return s;
            }
        }
    }
    String::new()
}

fn source_to_string(source: &JsValue) -> String {
    if source.is_null() || source.is_undefined() {
        String::new()
    } else {
        js_to_string(source)
    }
}

fn text_content_string(val: &JsValue) -> String {
    if val.is_null() || val.is_undefined() {
        String::new()
    } else {
        js_to_string(val)
    }
}

fn extract_code_lang(lang_val: &JsValue) -> Option<String> {
    let raw = lang_val.as_string()?;
    let trimmed = raw.trim_matches(is_js_whitespace);
    let first = trimmed.split(is_js_whitespace).next()?;
    if first.is_empty() || first.len() > 32 {
        return None;
    }
    if first
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'+' | b'#' | b'.' | b'-'))
    {
        Some(first.to_string())
    } else {
        None
    }
}

fn fallback_fragment(doc: &Document, output: &DocumentFragment, text: &str) -> JsValue {
    while let Some(last) = output.last_child() {
        let _ = output.remove_child(&last);
    }
    if let Ok(plain) = doc.create_element("p") {
        plain.set_text_content(Some(text));
        let _ = output.append_child(&plain);
    }
    output.clone().into()
}

struct Renderer {
    doc: Document,
    remaining: i32,
    plain_runs: Vec<Text>,
}

impl Renderer {
    fn new(doc: Document) -> Self {
        Self {
            doc,
            remaining: MAX_NODES,
            plain_runs: Vec::new(),
        }
    }

    fn count(&mut self) -> Result<(), ()> {
        self.remaining -= 1;
        if self.remaining < 0 {
            Err(())
        } else {
            Ok(())
        }
    }

    fn child(&mut self, parent: &Node, tag: &str) -> Result<Element, ()> {
        self.count()?;
        let el = self.doc.create_element(tag).map_err(|_| ())?;
        parent.append_child(&el).map_err(|_| ())?;
        Ok(el)
    }

    fn append_text_node(&self, parent: &Node, value: &str) -> Result<Text, ()> {
        let node = self.doc.create_text_node(value);
        parent.append_child(&node).map_err(|_| ())?;
        Ok(node)
    }

    fn render_table_row(
        &mut self,
        section: &Node,
        cells_val: &JsValue,
        header: bool,
        depth: usize,
        decorate: bool,
    ) -> Result<(), ()> {
        if !Array::is_array(cells_val) {
            return Err(());
        }
        let tr = self.child(section, "tr")?;
        let cells = cells_val.unchecked_ref::<Array>();
        for idx in 0..cells.length() {
            let cell = cells.get(idx);
            let td = self.child(tr.as_ref(), if header { "th" } else { "td" })?;
            if header {
                let _ = td.set_attribute("scope", "col");
            }
            if let Some(align) = get(&cell, "align").as_string() {
                if matches!(align.as_str(), "left" | "right" | "center") {
                    let _ = td.set_attribute("data-align", &align);
                }
            }
            self.walk(td.as_ref(), &get(&cell, "tokens"), depth, decorate)?;
        }
        Ok(())
    }

    fn walk(
        &mut self,
        parent: &Node,
        tokens_val: &JsValue,
        depth: usize,
        decorate: bool,
    ) -> Result<(), ()> {
        if depth > MAX_DEPTH || !Array::is_array(tokens_val) {
            return Err(());
        }
        let tokens = tokens_val.unchecked_ref::<Array>();
        for idx in 0..tokens.length() {
            self.count()?;
            let token = tokens.get(idx);
            let token_type = get(&token, "type").as_string().unwrap_or_default();
            match token_type.as_str() {
                "space" | "def" => {}
                "text" => {
                    let sub = get(&token, "tokens");
                    if sub.is_truthy() {
                        self.walk(parent, &sub, depth + 1, decorate)?;
                    } else {
                        let text = js_to_string(&get(&token, "text"));
                        let run = self.append_text_node(parent, &text)?;
                        if decorate && !text.is_empty() {
                            self.plain_runs.push(run);
                        }
                    }
                }
                "escape" => {
                    let text = js_to_string(&get(&token, "text"));
                    self.append_text_node(parent, &text)?;
                }
                "paragraph" => {
                    let p = self.child(parent, "p")?;
                    self.walk(p.as_ref(), &get(&token, "tokens"), depth + 1, decorate)?;
                }
                "heading" => {
                    let tag = match get(&token, "depth").as_f64() {
                        Some(1.0) => "h1",
                        Some(2.0) => "h2",
                        Some(3.0) => "h3",
                        Some(4.0) => "h4",
                        Some(5.0) => "h5",
                        Some(6.0) => "h6",
                        _ => "p",
                    };
                    let heading = self.child(parent, tag)?;
                    self.walk(
                        heading.as_ref(),
                        &get(&token, "tokens"),
                        depth + 1,
                        decorate,
                    )?;
                }
                "strong" | "em" | "del" | "blockquote" => {
                    let el = self.child(parent, &token_type)?;
                    self.walk(el.as_ref(), &get(&token, "tokens"), depth + 1, decorate)?;
                }
                "hr" | "br" => {
                    self.child(parent, &token_type)?;
                }
                "list" => {
                    let ordered = get(&token, "ordered").is_truthy();
                    let list = self.child(parent, if ordered { "ol" } else { "ul" })?;
                    if ordered {
                        let start_val = get(&token, "start");
                        if Number::is_safe_integer(&start_val) {
                            if let Some(start) = start_val.as_f64() {
                                if (i32::MIN as f64..=i32::MAX as f64).contains(&start) {
                                    if let Ok(ol) = list.clone().dyn_into::<HtmlOListElement>() {
                                        ol.set_start(start as i32);
                                    }
                                } else {
                                    let _ = Reflect::set(
                                        list.as_ref(),
                                        &JsValue::from_str("start"),
                                        &start_val,
                                    );
                                }
                            }
                        }
                    }
                    let items_val = get(&token, "items");
                    if !Array::is_array(&items_val) {
                        return Err(());
                    }
                    let items = items_val.unchecked_ref::<Array>();
                    for item_idx in 0..items.length() {
                        let item = items.get(item_idx);
                        let li = self.child(list.as_ref(), "li")?;
                        self.walk(li.as_ref(), &get(&item, "tokens"), depth + 1, decorate)?;
                    }
                }
                "checkbox" => {
                    let mark = if get(&token, "checked").is_truthy() {
                        "☑ "
                    } else {
                        "☐ "
                    };
                    self.append_text_node(parent, mark)?;
                }
                "code" => {
                    let pre = self.child(parent, "pre")?;
                    let code = self.child(pre.as_ref(), "code")?;
                    if let Some(lang) = extract_code_lang(&get(&token, "lang")) {
                        let _ = code.set_attribute("data-language", &lang);
                    }
                    let body = text_content_string(&get(&token, "text"));
                    code.set_text_content(Some(&body));
                }
                "codespan" => {
                    let code = self.child(parent, "code")?;
                    let body = text_content_string(&get(&token, "text"));
                    code.set_text_content(Some(&body));
                }
                "table" => {
                    let wrap = self.child(parent, "div")?;
                    wrap.set_class_name("md-table-wrap");
                    let table = self.child(wrap.as_ref(), "table")?;
                    let thead = self.child(table.as_ref(), "thead")?;
                    self.render_table_row(
                        thead.as_ref(),
                        &get(&token, "header"),
                        true,
                        depth + 1,
                        decorate,
                    )?;
                    let tbody = self.child(table.as_ref(), "tbody")?;
                    let rows_val = get(&token, "rows");
                    if !Array::is_array(&rows_val) {
                        return Err(());
                    }
                    let rows = rows_val.unchecked_ref::<Array>();
                    for row_idx in 0..rows.length() {
                        let cells = rows.get(row_idx);
                        self.render_table_row(tbody.as_ref(), &cells, false, depth + 1, decorate)?;
                    }
                }
                "link" => {
                    let Some(href) = destination(&get(&token, "href")) else {
                        // A disallowed link is literal content, not a clickable target.
                        let raw = js_to_string(&get(&token, "raw"));
                        self.append_text_node(parent, &raw)?;
                        continue;
                    };
                    let anchor = self.child(parent, "a")?;
                    let _ = anchor.set_attribute("href", &href);
                    let _ = anchor.set_attribute("target", "_blank");
                    let _ = anchor.set_attribute("rel", "noopener noreferrer");
                    let _ = anchor.set_attribute("referrerpolicy", "no-referrer");
                    let _ = anchor.set_attribute("title", &href);
                    self.walk(anchor.as_ref(), &get(&token, "tokens"), depth + 1, false)?;
                    if anchor
                        .text_content()
                        .unwrap_or_default()
                        .trim_matches(is_js_whitespace)
                        .is_empty()
                    {
                        anchor.set_text_content(Some(&href));
                    }
                }
                "image" => {
                    // Only the authenticated attachment UI may load images.
                    let alt = get(&token, "text");
                    let chosen = if alt.is_truthy() {
                        alt
                    } else {
                        get(&token, "raw")
                    };
                    self.append_text_node(parent, &js_to_string(&chosen))?;
                }
                "html" => {
                    let raw = get(&token, "raw");
                    if get(&token, "block").is_truthy() {
                        let p = self.child(parent, "p")?;
                        p.set_text_content(Some(&text_content_string(&raw)));
                    } else {
                        self.append_text_node(parent, &js_to_string(&raw))?;
                    }
                }
                _ => {
                    let raw = get(&token, "raw");
                    let fallback = if !raw.is_null() && !raw.is_undefined() {
                        raw
                    } else {
                        let text = get(&token, "text");
                        if !text.is_null() && !text.is_undefined() {
                            text
                        } else {
                            JsValue::from_str("")
                        }
                    };
                    self.append_text_node(parent, &js_to_string(&fallback))?;
                }
            }
        }
        Ok(())
    }
}

fn render(lexer: Option<&Function>, source: &JsValue, append_text: &JsValue) -> JsValue {
    let text = source_to_string(source);
    let doc = document();
    let output = doc.create_document_fragment();
    let Some(lexer_fn) = lexer else {
        return fallback_fragment(&doc, &output, &text);
    };
    if text.is_empty() || !bounded(&text) {
        return fallback_fragment(&doc, &output, &text);
    }

    let opts = Object::new();
    set(opts.as_ref(), "gfm", &JsValue::TRUE);
    set(opts.as_ref(), "breaks", &JsValue::TRUE);

    let decorator = append_text.dyn_ref::<Function>();
    // Do not expose a partially parsed message to a mention collector when
    // a later block exceeds the rendering budget.
    let mut renderer = Renderer::new(doc.clone());
    let ok = (|| -> Result<(), ()> {
        let tokens = lexer_fn
            .call2(
                &JsValue::UNDEFINED,
                &JsValue::from_str(&text),
                opts.as_ref(),
            )
            .map_err(|_| ())?;
        renderer.walk(output.as_ref(), &tokens, 0, decorator.is_some())?;
        let has_text = !output
            .text_content()
            .unwrap_or_default()
            .trim_matches(is_js_whitespace)
            .is_empty();
        let has_hr = output.query_selector("hr").ok().flatten().is_some();
        if !has_text && !has_hr {
            return Err(());
        }
        if let Some(append_fn) = decorator {
            for run in &renderer.plain_runs {
                let replacement = doc.create_document_fragment();
                append_fn
                    .call2(
                        &JsValue::UNDEFINED,
                        replacement.as_ref(),
                        &JsValue::from_str(&run.data()),
                    )
                    .map_err(|_| ())?;
                if replacement.has_child_nodes() {
                    run.replace_with_with_node_1(replacement.as_ref())
                        .map_err(|_| ())?;
                }
            }
        }
        Ok(())
    })();

    if ok.is_ok() {
        output.into()
    } else {
        // Never lose a message because a post is too complex for this view.
        fallback_fragment(&doc, &output, &text)
    }
}

#[wasm_bindgen(js_name = "createMarkdown")]
pub fn create_markdown() -> JsValue {
    let lexer = get(&get(&js_sys::global(), "marked"), "lexer")
        .dyn_into::<Function>()
        .ok();
    let render_fn = Closure::wrap(Box::new(move |source: JsValue, append_text: JsValue| {
        render(lexer.as_ref(), &source, &append_text)
    }) as Box<dyn FnMut(JsValue, JsValue) -> JsValue>)
    .into_js_value();
    let api = Object::new();
    set(api.as_ref(), "render", &render_fn);
    Object::freeze(&api).into()
}
