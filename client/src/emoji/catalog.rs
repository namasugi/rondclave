use std::collections::HashMap;

use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;

use super::{js_string, try_call};
use crate::dom;

const TONES_JA: [&str; 5] = [
    "薄い肌色",
    "やや薄い肌色",
    "中間の肌色",
    "やや濃い肌色",
    "濃い肌色",
];

const TONES_EN: [&str; 5] = [
    "light skin tone",
    "medium-light skin tone",
    "medium skin tone",
    "medium-dark skin tone",
    "dark skin tone",
];

#[derive(Clone)]
pub(crate) struct CatalogItem {
    pub(crate) glyph: String,
    pub(crate) category: String,
    pub(crate) label: String,
    pub(crate) english: String,
    pub(crate) names: [String; 3],
    pub(crate) words: String,
    pub(crate) text: String,
}

struct FoldFns {
    normalize: Option<js_sys::Function>,
    to_lower: Option<js_sys::Function>,
}

impl FoldFns {
    fn new() -> Self {
        let string_ctor = dom::get(&js_sys::global(), "String");
        let proto = dom::get(&string_ctor, "prototype");
        let normalize = dom::get(&proto, "normalize")
            .dyn_into::<js_sys::Function>()
            .ok();
        let to_lower = dom::get(&proto, "toLowerCase")
            .dyn_into::<js_sys::Function>()
            .ok();
        Self {
            normalize,
            to_lower,
        }
    }

    fn fold(&self, input: &str) -> String {
        let mut js_val = JsValue::from_str(input);
        if let Some(ref normalize) = self.normalize {
            if let Ok(res) = js_sys::Reflect::apply(
                normalize,
                &js_val,
                &js_sys::Array::of1(&JsValue::from_str("NFKC")),
            ) {
                js_val = res;
            }
        }
        if let Some(ref to_lower) = self.to_lower {
            if let Ok(res) = js_sys::Reflect::apply(to_lower, &js_val, &js_sys::Array::new()) {
                js_val = res;
            }
        }
        let raw = js_val.as_string().unwrap_or_else(|| input.to_string());
        let mut out = String::with_capacity(raw.len());
        for c in raw.chars() {
            if c == '\u{fe0f}' {
                continue;
            }
            if ('\u{30a1}'..='\u{30f6}').contains(&c) {
                if let Some(hiragana) = char::from_u32(c as u32 - 96) {
                    out.push(hiragana);
                    continue;
                }
            }
            out.push(c);
        }
        out
    }
}

pub(crate) fn fold_str(s: &str) -> String {
    FoldFns::new().fold(s)
}

struct RawEntry {
    category: String,
    entry: js_sys::Array,
}

struct ResolveCtx<'a> {
    palette: &'a [String],
    raw_by_index: &'a HashMap<usize, RawEntry>,
    tones_ja_fold: &'a [String; 5],
    tones_en_fold: &'a [String; 5],
    folder: &'a FoldFns,
}

fn resolve_entry(
    ctx: &ResolveCtx<'_>,
    index: usize,
    resolved: &mut HashMap<usize, CatalogItem>,
    depth: usize,
) -> Option<CatalogItem> {
    if let Some(existing) = resolved.get(&index) {
        return Some(existing.clone());
    }
    if depth > 16 {
        return None;
    }
    let raw = ctx.raw_by_index.get(&index)?;
    let glyph = ctx.palette.get(index)?.clone();
    let folded_glyph = ctx.folder.fold(&glyph);
    let entry = &raw.entry;
    let second = entry.get(1);

    let item = if let Some(base_f64) = second.as_f64() {
        let base_idx = base_f64 as usize;
        let base = resolve_entry(ctx, base_idx, resolved, depth + 1)?;
        let len = entry.length();
        let (label, english, folded_label, folded_english, folded_words, include_base_names) =
            if len == 3 {
                let t = entry.get(2).as_f64().unwrap_or(0.0) as usize;
                let ja = *TONES_JA.get(t)?;
                let en = *TONES_EN.get(t)?;
                let ja_f = &ctx.tones_ja_fold[t];
                let en_f = &ctx.tones_en_fold[t];
                let words = if base.words.is_empty() {
                    format!("{ja_f} {en_f}")
                } else {
                    format!("{} {ja_f} {en_f}", base.words)
                };
                (
                    format!("{}: {ja}", base.label),
                    format!("{}: {en}", base.english),
                    format!("{}: {ja_f}", base.names[1]),
                    format!("{}: {en_f}", base.names[2]),
                    words,
                    true,
                )
            } else if len == 4 {
                let t1 = entry.get(2).as_f64().unwrap_or(0.0) as usize;
                let t2 = entry.get(3).as_f64().unwrap_or(0.0) as usize;
                let ja1 = *TONES_JA.get(t1)?;
                let ja2 = *TONES_JA.get(t2)?;
                let en1 = *TONES_EN.get(t1)?;
                let en2 = *TONES_EN.get(t2)?;
                let ja1_f = &ctx.tones_ja_fold[t1];
                let ja2_f = &ctx.tones_ja_fold[t2];
                let en1_f = &ctx.tones_en_fold[t1];
                let en2_f = &ctx.tones_en_fold[t2];
                let words = if base.words.is_empty() {
                    format!("{ja1_f} {ja2_f} {en1_f} {en2_f}")
                } else {
                    format!("{} {ja1_f} {ja2_f} {en1_f} {en2_f}", base.words)
                };
                (
                    format!("{}: {ja1} {ja2}", base.label),
                    format!("{}: {en1}, {en2}", base.english),
                    format!("{}: {ja1_f} {ja2_f}", base.names[1]),
                    format!("{}: {en1_f}, {en2_f}", base.names[2]),
                    words,
                    true,
                )
            } else {
                let sl = js_string(&entry.get(2));
                let se = js_string(&entry.get(3));
                let extra_val = entry.get(4);
                let folded_extra = if extra_val.is_truthy() {
                    ctx.folder.fold(&js_string(&extra_val))
                } else {
                    String::new()
                };
                let words = match (base.words.is_empty(), folded_extra.is_empty()) {
                    (false, false) => format!("{} {folded_extra}", base.words),
                    (false, true) => base.words.clone(),
                    (true, false) => folded_extra,
                    (true, true) => String::new(),
                };
                (
                    format!("{}: {sl}", base.label),
                    format!("{}: {se}", base.english),
                    format!("{}: {}", base.names[1], ctx.folder.fold(&sl)),
                    format!("{}: {}", base.names[2], ctx.folder.fold(&se)),
                    words,
                    false,
                )
            };
        let names = [folded_glyph, folded_label, folded_english];
        let base_tokens = if include_base_names {
            format!("{} {} ", base.names[1], base.names[2])
        } else {
            String::new()
        };
        let text = format!(
            " {} {} {} {base_tokens}{folded_words} ",
            names[0], names[1], names[2]
        );
        CatalogItem {
            glyph,
            category: raw.category.clone(),
            label,
            english,
            names,
            words: folded_words,
            text,
        }
    } else {
        let raw_label = js_string(&second);
        let raw_english = js_string(&entry.get(2));
        let raw_words = entry.get(3);
        let folded_label = ctx.folder.fold(&raw_label);
        let folded_english = ctx.folder.fold(&raw_english);
        let folded_words = if raw_words.is_truthy() {
            ctx.folder.fold(&js_string(&raw_words))
        } else {
            String::new()
        };
        let names = [folded_glyph, folded_label, folded_english];
        let text = format!(" {} {} {} {folded_words} ", names[0], names[1], names[2]);
        CatalogItem {
            glyph,
            category: raw.category.clone(),
            label: raw_label,
            english: raw_english,
            names,
            words: folded_words,
            text,
        }
    };

    resolved.insert(index, item.clone());
    Some(item)
}

pub(crate) async fn load_catalog(palette: &[String]) -> Result<Vec<CatalogItem>, JsValue> {
    let init = js_sys::Object::new();
    dom::set(init.as_ref(), "mode", &JsValue::from_str("same-origin"));
    dom::set(init.as_ref(), "credentials", &JsValue::from_str("omit"));
    dom::set(init.as_ref(), "redirect", &JsValue::from_str("error"));
    let abort_signal = dom::get(&js_sys::global(), "AbortSignal");
    if abort_signal.is_truthy() && dom::get(&abort_signal, "timeout").is_function() {
        if let Ok(signal) = try_call(&abort_signal, "timeout", &[JsValue::from_f64(15_000.0)]) {
            dom::set(init.as_ref(), "signal", &signal);
        }
    }

    let fetch_val = try_call(
        &js_sys::global(),
        "fetch",
        &[JsValue::from_str("/emoji-search-18.v2.json"), init.into()],
    )?;
    let res = JsFuture::from(js_sys::Promise::resolve(&fetch_val)).await?;
    if !dom::get(&res, "ok").is_truthy() {
        return Err(js_sys::Error::new("emoji").into());
    }
    let json_val = try_call(&res, "json", &[])?;
    let groups = JsFuture::from(js_sys::Promise::resolve(&json_val)).await?;
    let Some(groups_obj) = groups.dyn_ref::<js_sys::Object>() else {
        return Err(js_sys::Error::new("emoji").into());
    };

    let entries = js_sys::Object::entries(groups_obj);
    let mut raw_by_index: HashMap<usize, RawEntry> = HashMap::new();
    let mut ordered: Vec<usize> = Vec::new();
    for i in 0..entries.length() {
        let pair_val = entries.get(i);
        let Some(pair) = pair_val.dyn_ref::<js_sys::Array>() else {
            continue;
        };
        let category = js_string(&pair.get(0));
        let group_val = pair.get(1);
        let Some(group_entries) = group_val.dyn_ref::<js_sys::Array>() else {
            continue;
        };
        for j in 0..group_entries.length() {
            let entry_val = group_entries.get(j);
            let Some(entry) = entry_val.dyn_ref::<js_sys::Array>() else {
                continue;
            };
            let Some(idx_f64) = entry.get(0).as_f64() else {
                continue;
            };
            let idx = idx_f64 as usize;
            raw_by_index.insert(
                idx,
                RawEntry {
                    category: category.clone(),
                    entry: entry.clone(),
                },
            );
            ordered.push(idx);
        }
    }

    let folder = FoldFns::new();
    let tones_ja_fold: [String; 5] = std::array::from_fn(|i| folder.fold(TONES_JA[i]));
    let tones_en_fold: [String; 5] = std::array::from_fn(|i| folder.fold(TONES_EN[i]));
    let ctx = ResolveCtx {
        palette,
        raw_by_index: &raw_by_index,
        tones_ja_fold: &tones_ja_fold,
        tones_en_fold: &tones_en_fold,
        folder: &folder,
    };
    let mut resolved: HashMap<usize, CatalogItem> = HashMap::with_capacity(ordered.len());
    let mut out = Vec::with_capacity(ordered.len());
    for idx in ordered {
        if let Some(item) = resolve_entry(&ctx, idx, &mut resolved, 0) {
            out.push(item);
        }
    }
    Ok(out)
}

pub(crate) fn to_js_array(items: &[CatalogItem]) -> js_sys::Array {
    let arr = js_sys::Array::new_with_length(items.len() as u32);
    for (idx, item) in items.iter().enumerate() {
        let obj = js_sys::Object::new();
        dom::set(obj.as_ref(), "glyph", &JsValue::from_str(&item.glyph));
        dom::set(obj.as_ref(), "category", &JsValue::from_str(&item.category));
        dom::set(obj.as_ref(), "label", &JsValue::from_str(&item.label));
        dom::set(obj.as_ref(), "english", &JsValue::from_str(&item.english));
        let names = js_sys::Array::of3(
            &JsValue::from_str(&item.names[0]),
            &JsValue::from_str(&item.names[1]),
            &JsValue::from_str(&item.names[2]),
        );
        dom::set(obj.as_ref(), "names", names.as_ref());
        dom::set(obj.as_ref(), "_w", &JsValue::from_str(&item.words));
        dom::set(obj.as_ref(), "text", &JsValue::from_str(&item.text));
        arr.set(idx as u32, obj.into());
    }
    arr
}

pub(crate) fn filter_indices(data: &[CatalogItem], raw_query: &str, cat: &str) -> Vec<usize> {
    let text = fold_str(raw_query.trim());
    if text.is_empty() {
        return data
            .iter()
            .enumerate()
            .filter(|(_, item)| cat.is_empty() || item.category == cat)
            .map(|(i, _)| i)
            .collect();
    }
    let terms: Vec<&str> = text.split_whitespace().collect();
    let exact_word = format!(" {text} ");
    let mut r0 = Vec::new();
    let mut r1 = Vec::new();
    let mut r2 = Vec::new();
    for (i, item) in data.iter().enumerate() {
        if !cat.is_empty() && item.category != cat {
            continue;
        }
        if !terms.iter().all(|term| item.text.contains(*term)) {
            continue;
        }
        if item.names[0] == text || item.names[1] == text || item.names[2] == text {
            r0.push(i);
        } else if item.text.contains(&exact_word) {
            r1.push(i);
        } else {
            r2.push(i);
        }
    }
    r0.extend(r1);
    r0.extend(r2);
    r0
}
