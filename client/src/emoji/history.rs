use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

use super::{js_string, try_call, EmojiState};
use crate::dom;

const MAX_RECENT: usize = 7;

struct PendingPick {
    pick_id: u64,
    id: String,
    newer: HashSet<String>,
}

pub(crate) struct HistoryState {
    allowed: HashSet<String>,
    memory: HashMap<String, Vec<String>>,
    pending: Vec<PendingPick>,
    next_pick_id: u64,
}

impl HistoryState {
    pub(crate) fn new(palette: &[String]) -> Self {
        let allowed = palette.iter().cloned().collect();
        Self {
            allowed,
            memory: HashMap::new(),
            pending: Vec::new(),
            next_pick_id: 1,
        }
    }

    fn storage_key(id: &str) -> String {
        format!("rondclave.emoji.{id}")
    }

    fn local_storage() -> Option<JsValue> {
        let ls = dom::get(&js_sys::global(), "localStorage");
        if ls.is_null() || ls.is_undefined() {
            None
        } else {
            Some(ls)
        }
    }

    fn recent_vec(&self, id: &str) -> Vec<String> {
        let raw_js = if let Some(saved) = self.memory.get(id) {
            return saved
                .iter()
                .take(MAX_RECENT)
                .filter(|g| self.allowed.contains(*g))
                .cloned()
                .collect();
        } else {
            let Some(ls) = Self::local_storage() else {
                return Vec::new();
            };
            let key = JsValue::from_str(&Self::storage_key(id));
            let Ok(item) = try_call(&ls, "getItem", &[key]) else {
                return Vec::new();
            };
            let Some(json_str) = item.as_string() else {
                return Vec::new();
            };
            let Ok(parsed) = js_sys::JSON::parse(&json_str) else {
                return Vec::new();
            };
            parsed
        };

        let Some(arr) = raw_js.dyn_ref::<js_sys::Array>() else {
            return Vec::new();
        };
        let limit = arr.length().min(MAX_RECENT as u32);
        let mut out = Vec::with_capacity(limit as usize);
        for i in 0..limit {
            if let Some(glyph) = arr.get(i).as_string() {
                if self.allowed.contains(&glyph) {
                    out.push(glyph);
                }
            }
        }
        out
    }

    pub(crate) fn recent(&self, id: &JsValue) -> js_sys::Array {
        let id_str = js_string(id);
        let arr = js_sys::Array::new();
        for glyph in self.recent_vec(&id_str) {
            arr.push(&JsValue::from_str(&glyph));
        }
        arr
    }

    fn save_recent(&mut self, id: &str, top: Vec<String>) {
        let arr = js_sys::Array::new();
        for g in &top {
            arr.push(&JsValue::from_str(g));
        }
        if let Some(ls) = Self::local_storage() {
            if let Ok(json) = js_sys::JSON::stringify(&arr) {
                let key = JsValue::from_str(&Self::storage_key(id));
                if try_call(&ls, "setItem", &[key, json.into()]).is_ok() {
                    self.memory.remove(id);
                    return;
                }
            }
        }
        self.memory.insert(id.to_string(), top);
    }

    fn begin_pick(&mut self, id: String) -> u64 {
        let pick_id = self.next_pick_id;
        self.next_pick_id += 1;
        self.pending.push(PendingPick {
            pick_id,
            id,
            newer: HashSet::new(),
        });
        pick_id
    }

    fn finish_pick(&mut self, pick_id: u64, glyph: &str, confirmed: bool) {
        let Some(index) = self.pending.iter().position(|p| p.pick_id == pick_id) else {
            return;
        };
        let pick = self.pending.remove(index);
        if !confirmed || !self.allowed.contains(glyph) {
            return;
        }
        for earlier in self.pending.iter_mut().take(index) {
            if earlier.id == pick.id {
                earlier.newer.insert(glyph.to_string());
            }
        }
        if pick.newer.contains(glyph) {
            return;
        }
        let mut seen = HashSet::new();
        let mut list = Vec::with_capacity(MAX_RECENT + 1);
        for g in self.recent_vec(&pick.id) {
            if g != glyph && seen.insert(g.clone()) {
                list.push(g);
            }
        }
        let insert_at = pick.newer.len().min(list.len());
        list.insert(insert_at, glyph.to_string());
        list.truncate(MAX_RECENT);
        self.save_recent(&pick.id, list);
    }
}

pub(crate) fn track(
    state: Rc<RefCell<EmojiState>>,
    id: &JsValue,
    glyph: &JsValue,
) -> js_sys::Function {
    let id_str = js_string(id);
    let glyph_str = js_string(glyph);
    let pick_id = state.borrow_mut().history.begin_pick(id_str);
    let cb = Closure::once_into_js(move |confirmed: JsValue| {
        state
            .borrow_mut()
            .history
            .finish_pick(pick_id, &glyph_str, confirmed.is_truthy());
    });
    cb.unchecked_into::<js_sys::Function>()
}
