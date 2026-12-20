use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;

use crate::dom;
use crate::i18n;
use crate::rooms::helpers;
use crate::rooms::menu::find;
use crate::rooms::state::SharedState;
use crate::runtime;

pub fn render_search(state: &SharedState, text: &str) {
    let Some(area) = runtime::find("sidebar-results") else {
        return;
    };
    let list = runtime::id("rooms");
    let search_key = state.borrow().search_key.clone();
    let has_key = !search_key.is_empty();
    helpers::set_hidden(&area, !has_key);
    helpers::set_hidden(&list, has_key);
    if !has_key {
        helpers::replace_children_empty(&area);
        return;
    }

    let active = helpers::active_element();
    let focused_id = active.and_then(|el| {
        if helpers::contains_node(&area, Some(el.as_ref())) {
            helpers::get_dataset(&el, "roomId")
        } else {
            None
        }
    });

    let results = state.borrow().results.clone();
    let room_drawer = runtime::read("roomDrawer");
    let mut nodes: Vec<web_sys::Node> = Vec::new();
    let mut node_els: Vec<web_sys::Element> = Vec::new();

    for hit in &results {
        let Some(hit_id) = helpers::str_prop(hit, "id") else {
            continue;
        };
        let Some(room) = find(&hit_id, false) else {
            continue;
        };
        let seq_val = dom::get(hit, "match_seq");
        let seq = if helpers::is_safe_integer(&seq_val) {
            seq_val.as_f64().filter(|n| *n > 0.0)
        } else {
            None
        };
        let seq_arg = seq.map(JsValue::from_f64).unwrap_or(JsValue::UNDEFINED);
        let b_val = dom::call(
            &room_drawer,
            "link",
            &[JsValue::from_str("sidebar-hit"), room, seq_arg],
        );
        let Ok(b) = b_val.dyn_into::<web_sys::Element>() else {
            continue;
        };
        helpers::set_dataset(&b, "roomId", &hit_id);
        if let Some(s) = seq {
            helpers::set_dataset(&b, "seq", &s.to_string());
        }
        if let Some(body) = helpers::str_prop(hit, "match_body") {
            if !body.is_empty() {
                let snippet = helpers::el("span", "room-snippet", Some(&body));
                let _ = b.append_child(&snippet);
            }
        }
        node_els.push(b.clone());
        nodes.push(b.into());
    }

    let status_text = if !text.is_empty() {
        text.to_string()
    } else if !node_els.is_empty() {
        i18n::quantity("sidebar.results", node_els.len() as f64)
    } else {
        dom::t("sidebar.noResults")
    };
    let status = helpers::el("p", "sidebar-search-status", Some(&status_text));
    let _ = status.set_attribute("role", "status");

    let mut children: Vec<web_sys::Node> = Vec::with_capacity(nodes.len() + 1);
    children.push(status.into());
    children.extend(nodes);
    helpers::replace_children_slice(&area, &children);

    if let Some(fid) = focused_id {
        let target = node_els
            .into_iter()
            .find(|node| helpers::get_dataset(node, "roomId").as_deref() == Some(&fid))
            .or_else(|| runtime::find("filter"));
        if let Some(t) = target {
            helpers::focus_no_scroll(&t);
        }
    }
}

pub fn search(state: &SharedState, immediate: bool, background: bool) {
    let (Some(input_el), Some(area)) = (runtime::find("filter"), runtime::find("sidebar-results"))
    else {
        return;
    };
    let raw_val = input_el
        .dyn_ref::<web_sys::HtmlInputElement>()
        .map(|i| i.value())
        .unwrap_or_default();
    let query: String = raw_val.trim().chars().take(100).collect();

    let (version, session, show_searching) = {
        let mut s = state.borrow_mut();
        s.search_version += 1;
        let version = s.search_version;
        let session = helpers::session_version();
        if let Some(timer) = s.search_timer.take() {
            timer.cancel();
        }
        if query != s.search_key || query.is_empty() {
            s.results.clear();
        }
        s.search_key = query.clone();
        let show_searching = !background || s.results.is_empty();
        (version, session, show_searching)
    };

    if query.is_empty() {
        let _ = area.remove_attribute("aria-busy");
        render_search(state, "");
        return;
    }
    if !helpers::me().is_truthy() {
        return;
    }
    if show_searching {
        render_search(state, &dom::t("sidebar.searching"));
    }
    let _ = area.set_attribute("aria-busy", "true");

    let dispatch = {
        let state = state.clone();
        let area = area.clone();
        let query = query.clone();
        move || {
            let st = state.clone();
            let area = area.clone();
            let query = query.clone();
            spawn_local(async move {
                let args = runtime::obj(&[("query", JsValue::from_str(&query))]);
                let res =
                    runtime::request("api", &[JsValue::from_str("chat_list_rooms"), args]).await;
                if version != st.borrow().search_version || session != helpers::session_version() {
                    if version == st.borrow().search_version {
                        let _ = area.remove_attribute("aria-busy");
                    }
                    return;
                }
                match res {
                    Ok(list) if js_sys::Array::is_array(&list) => {
                        let arr: &js_sys::Array = list.unchecked_ref();
                        let mut vec = Vec::with_capacity(arr.length() as usize);
                        for i in 0..arr.length() {
                            vec.push(arr.get(i));
                        }
                        st.borrow_mut().results = vec;
                        render_search(&st, "");
                    }
                    Ok(_) => {
                        st.borrow_mut().results.clear();
                        let err = helpers::make_error("search");
                        render_search(&st, &helpers::explain(&err));
                    }
                    Err(e) => {
                        st.borrow_mut().results.clear();
                        render_search(&st, &helpers::explain(&e));
                    }
                }
                if version == st.borrow().search_version {
                    let _ = area.remove_attribute("aria-busy");
                }
            });
        }
    };

    if immediate {
        dispatch();
    } else {
        let d = dispatch;
        let timer = helpers::set_timeout(200, d);
        state.borrow_mut().search_timer = Some(timer);
    }
}

pub fn wire_search_inputs(state: &SharedState) {
    if let Some(filter) = runtime::find("filter") {
        let _ = filter.set_attribute("aria-controls", "sidebar-results");
        let st_in = state.clone();
        helpers::listen(filter.as_ref(), "input", move |_| {
            search(&st_in, false, false);
        });
        helpers::listen(filter.as_ref(), "keydown", |e| {
            let Ok(ke) = e.dyn_into::<web_sys::KeyboardEvent>() else {
                return;
            };
            if ke.key() != "ArrowDown" || ke.is_composing() {
                return;
            }
            if let Some(area) = runtime::find("sidebar-results") {
                if !helpers::is_hidden(&area) {
                    if let Some(first) = area.query_selector(".sidebar-hit").ok().flatten() {
                        ke.prevent_default();
                        helpers::focus_no_scroll(&first);
                    }
                }
            }
        });
    }
    if let Some(form) = runtime::find("filter-form") {
        let st_sub = state.clone();
        helpers::listen(form.as_ref(), "submit", move |e| {
            e.prevent_default();
            search(&st_sub, true, false);
        });
    }
}

pub fn reconcile_search(state: &SharedState) {
    let has_key = !state.borrow().search_key.is_empty();
    if !has_key {
        return;
    }
    {
        let mut s = state.borrow_mut();
        s.results.retain(|room| {
            helpers::str_prop(room, "id")
                .and_then(|id| find(&id, false))
                .is_some()
        });
    }
    let searching = runtime::find("sidebar-results")
        .and_then(|a| a.get_attribute("aria-busy"))
        .as_deref()
        == Some("true");
    let text = if searching {
        dom::t("sidebar.searching")
    } else {
        String::new()
    };
    render_search(state, &text);
}

pub fn reset_search(state: &SharedState) {
    {
        let mut s = state.borrow_mut();
        s.search_version += 1;
        if let Some(timer) = s.search_timer.take() {
            timer.cancel();
        }
        s.results.clear();
        s.search_key.clear();
    }
    if let Some(area) = runtime::find("sidebar-results") {
        let _ = area.remove_attribute("aria-busy");
    }
    render_search(state, "");
}
