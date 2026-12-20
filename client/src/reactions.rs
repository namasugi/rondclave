use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Animation, Element, FocusOptions, HtmlButtonElement, HtmlElement};

use crate::{dom, runtime};

mod menu;
mod sync;

use sync::react;

type FinishClosureSlot = Rc<RefCell<Option<Closure<dyn FnMut()>>>>;

const SVG_NS: &str = "http://www.w3.org/2000/svg";

thread_local! {
    static REACTION_POPS: js_sys::WeakMap = js_sys::WeakMap::new();
}

pub(crate) fn same_value(a: &JsValue, b: &JsValue) -> bool {
    if let (Some(x), Some(y)) = (a.as_f64(), b.as_f64()) {
        x == y
    } else {
        js_sys::Object::is(a, b)
    }
}

pub(crate) fn is_active_view(view: &JsValue) -> bool {
    js_sys::Object::is(&runtime::read("active"), view)
}

pub(crate) fn can_write_room(room: &JsValue) -> bool {
    runtime::invoke("canWrite", std::slice::from_ref(room)).is_truthy()
}

pub(crate) fn me_id() -> JsValue {
    let me = runtime::read("me");
    dom::get(&me, "id")
}

pub(crate) fn seq_to_string(seq: &JsValue) -> String {
    if let Some(n) = seq.as_f64() {
        js_sys::Number::from(n)
            .to_string_with_radix(10)
            .ok()
            .and_then(|s| s.as_string())
            .unwrap_or_else(|| n.to_string())
    } else {
        js_string(seq)
    }
}

pub(crate) fn js_string(value: &JsValue) -> String {
    match crate::shell::js_string(value) {
        Ok(s) => s,
        Err(err) => wasm_bindgen::throw_val(err),
    }
}

pub(crate) fn el(tag: &str, cls: &str, text: Option<&str>) -> Element {
    let element = dom::document()
        .create_element(tag)
        .expect("create_element should succeed");
    if !cls.is_empty() {
        element.set_class_name(cls);
    }
    if let Some(content) = text {
        element.set_text_content(Some(content));
    }
    element
}

pub(crate) fn icon(id: &str) -> Element {
    let doc = dom::document();
    let svg = doc
        .create_element_ns(Some(SVG_NS), "svg")
        .expect("create svg");
    let use_el = doc
        .create_element_ns(Some(SVG_NS), "use")
        .expect("create svg use");
    let _ = svg.set_attribute("class", "icon");
    let _ = svg.set_attribute("aria-hidden", "true");
    let _ = use_el.set_attribute("href", &format!("#{id}"));
    let _ = svg.append_child(&use_el);
    svg
}

pub(crate) fn run_action(
    btn: Option<HtmlButtonElement>,
    f: impl FnOnce() -> Result<JsValue, JsValue>,
) {
    let session = runtime::read("sessionVersion");
    if let Some(ref b) = btn {
        b.set_disabled(true);
    }
    let result = f();
    match result {
        Err(e) => {
            if js_sys::Object::is(&session, &runtime::read("sessionVersion")) {
                let msg = runtime::invoke("explain", &[e]);
                let _ = runtime::invoke("notice", &[msg]);
            }
            if let Some(ref b) = btn {
                b.set_disabled(false);
            }
        }
        Ok(val) => {
            if let Some(promise) = val.dyn_ref::<js_sys::Promise>().cloned() {
                wasm_bindgen_futures::spawn_local(async move {
                    if let Err(e) = wasm_bindgen_futures::JsFuture::from(promise).await {
                        if js_sys::Object::is(&session, &runtime::read("sessionVersion")) {
                            let msg = runtime::invoke("explain", &[e]);
                            let _ = runtime::invoke("notice", &[msg]);
                        }
                    }
                    if let Some(ref b) = btn {
                        b.set_disabled(false);
                    }
                });
            } else if let Some(ref b) = btn {
                b.set_disabled(false);
            }
        }
    }
}

pub(crate) fn make_button(
    label: &str,
    cls: &str,
    mut handler: impl FnMut(web_sys::Event) -> Result<JsValue, JsValue> + 'static,
) -> HtmlButtonElement {
    let b: HtmlButtonElement = el("button", cls, Some(label)).unchecked_into();
    b.set_type("button");
    dom::listen(b.as_ref(), "click", move |ev: web_sys::Event| {
        let btn = ev
            .current_target()
            .and_then(|t| t.dyn_into::<HtmlButtonElement>().ok());
        run_action(btn, || handler(ev));
    });
    b
}

pub(crate) fn focus_no_scroll(el: &HtmlElement) {
    let opts = FocusOptions::new();
    opts.set_prevent_scroll(true);
    let _ = el.focus_with_options(&opts);
}

pub(crate) fn ink_motion(node: &Element, frames: &[JsValue], duration: f64) -> JsValue {
    let arr = js_sys::Array::new();
    for frame in frames {
        arr.push(frame);
    }
    runtime::invoke(
        "inkMotion",
        &[node.clone().into(), arr.into(), JsValue::from_f64(duration)],
    )
}

pub(crate) fn find_reaction(reactions: &js_sys::Array, emoji: &str) -> Option<JsValue> {
    for i in 0..reactions.length() {
        let item = reactions.get(i);
        if dom::get(&item, "emoji").as_string().as_deref() == Some(emoji) {
            return Some(item);
        }
    }
    None
}

pub(crate) fn is_mine(reaction: &JsValue) -> bool {
    if reaction.is_null() || reaction.is_undefined() {
        return false;
    }
    let users_val = dom::get(reaction, "users");
    let Some(users) = users_val.dyn_ref::<js_sys::Array>() else {
        return false;
    };
    let my_id = me_id();
    for i in 0..users.length() {
        let user = users.get(i);
        if same_value(&dom::get(&user, "id"), &my_id) {
            return true;
        }
    }
    false
}

pub(crate) fn my_emoji_set(msg: &JsValue) -> js_sys::Set {
    let set = js_sys::Set::new(&JsValue::UNDEFINED);
    let reactions_val = dom::get(msg, "reactions");
    let Some(reactions) = reactions_val.dyn_ref::<js_sys::Array>() else {
        return set;
    };
    for i in 0..reactions.length() {
        let r = reactions.get(i);
        if is_mine(&r) {
            set.add(&dom::get(&r, "emoji"));
        }
    }
    set
}

pub(crate) fn msg_is_deleted(msg: &JsValue) -> bool {
    dom::get(msg, "kind").as_string().as_deref() == Some("deleted")
}

pub(crate) fn view_entry(view: &JsValue, seq: &JsValue) -> JsValue {
    let entries = dom::get(view, "entries");
    if entries.is_null() || entries.is_undefined() {
        return JsValue::UNDEFINED;
    }
    dom::call(&entries, "get", std::slice::from_ref(seq))
}

pub(crate) fn view_has_entry(view: &JsValue, seq: &JsValue) -> bool {
    let entries = dom::get(view, "entries");
    if entries.is_null() || entries.is_undefined() {
        return false;
    }
    dom::call(&entries, "has", std::slice::from_ref(seq)).is_truthy()
}

pub(crate) fn press_reaction_start(source: &JsValue) -> Option<(Element, JsValue)> {
    let el = source.dyn_ref::<Element>()?.clone();
    let _ = el.set_attribute("data-pick-pending", "");
    let target = el
        .query_selector(".reaction-glyph")
        .ok()
        .flatten()
        .unwrap_or_else(|| el.clone());
    let f1 = runtime::obj(&[
        ("scale", JsValue::from_str(".86")),
        ("translate", JsValue::from_str("0 1px")),
    ]);
    let f2 = runtime::obj(&[
        ("scale", JsValue::from_str("1")),
        ("translate", JsValue::from_str("0 0")),
    ]);
    let contact = ink_motion(&target, &[f1, f2], 125.0);
    Some((el, contact))
}

pub(crate) fn release_press_state(source: &Element, contact: &JsValue) {
    if let Some(anim) = contact.dyn_ref::<Animation>() {
        anim.cancel();
    }
    let _ = source.remove_attribute("data-pick-pending");
}

fn cancel_reaction_pop(glyph: &Element) {
    let prev = REACTION_POPS.with(|map| map.get(glyph.unchecked_ref::<js_sys::Object>()));
    if let Some(anim) = prev.dyn_ref::<Animation>() {
        anim.cancel();
    }
}

#[wasm_bindgen(js_name = "closeEmojiDialog")]
pub fn close_emoji_dialog(view: JsValue, seq: JsValue) {
    let picker = dom::get(&view, "emojiDialog");
    if !picker.is_truthy() {
        return;
    }
    if seq.is_undefined() || same_value(&dom::get(&picker, "seq"), &seq) {
        let _ = dom::call(&picker, "close", &[]);
    }
}

#[wasm_bindgen(js_name = "myEmoji")]
pub fn my_emoji(msg: JsValue) -> JsValue {
    my_emoji_set(&msg).into()
}

#[wasm_bindgen(js_name = "closeActions")]
pub fn close_actions(restore: JsValue) {
    let owner = dom::document()
        .query_selector(".more[aria-expanded=\"true\"]")
        .ok()
        .flatten();
    let Some(owner) = owner else {
        return;
    };
    let _ = owner.set_attribute("aria-expanded", "false");
    if let Some(article) = owner.closest("article").ok().flatten() {
        if let Some(menu) = article.query_selector(".action-menu").ok().flatten() {
            menu.remove();
        }
    }
    let active = runtime::read("active");
    if active.is_truthy() && !dom::get(&active, "historical").is_truthy() {
        let following = runtime::invoke("atBottom", &[]);
        dom::set(&active, "following", &following);
    }
    if restore.is_truthy() {
        if let Some(html_owner) = owner.dyn_ref::<HtmlElement>() {
            focus_no_scroll(html_owner);
        }
    }
}

#[wasm_bindgen(js_name = "startReference")]
pub fn start_reference(view: JsValue, msg: JsValue, quote: JsValue) {
    if !is_active_view(&view)
        || !can_write_room(&dom::get(&view, "room"))
        || !view_has_entry(&view, &dom::get(&msg, "seq"))
        || msg_is_deleted(&msg)
    {
        return;
    }
    let draft = dom::get(&view, "draft");
    if dom::get(&draft, "attempt").is_truthy() || dom::get(&draft, "sending").is_truthy() {
        let _ = runtime::invoke(
            "notice",
            &[JsValue::from_str(&dom::t("message.checkDelivery"))],
        );
        return;
    }
    close_actions(JsValue::from_bool(false));
    clear_reply_alignment();
    let is_quote = quote.is_truthy();
    let null = JsValue::NULL;
    dom::set(&draft, "quote", if is_quote { &msg } else { &null });
    dom::set(&draft, "reply", if is_quote { &null } else { &msg });
    if !is_quote {
        let pin = runtime::obj(&[
            ("view", view.clone()),
            ("seq", dom::get(&msg, "seq")),
            ("lead", JsValue::from_f64(0.0)),
        ]);
        runtime::write("replyAlignment", &pin);
        dom::set(&view, "following", &JsValue::from_bool(false));
    }
    let _ = runtime::invoke("updateComposer", &[]);
    if let Some(body) = runtime::id("body").dyn_ref::<HtmlElement>() {
        focus_no_scroll(body);
    }
    if !is_quote {
        align_reply();
    }
}

#[wasm_bindgen(js_name = "alignReply")]
pub fn align_reply() {
    let pin = runtime::read("replyAlignment");
    if !pin.is_truthy() {
        return;
    }
    let feed = runtime::id("feed");
    let seq = dom::get(&pin, "seq");
    let row = runtime::find(&format!("msg-{}", seq_to_string(&seq)));
    let pin_view = dom::get(&pin, "view");
    let active = runtime::read("active");
    let reply_seq = dom::get(&dom::get(&dom::get(&active, "draft"), "reply"), "seq");
    if !js_sys::Object::is(&pin_view, &active) || row.is_none() || !same_value(&reply_seq, &seq) {
        clear_reply_alignment();
        return;
    }
    let row = row.unwrap();
    let prev_lead = dom::get(&pin, "lead").as_f64().unwrap_or(0.0);
    let feed_scroll_top = feed.scroll_top() as f64;
    let desired = feed_scroll_top - prev_lead + row.get_bounding_client_rect().bottom()
        - feed.get_bounding_client_rect().bottom()
        + 6.0;
    let lead = (-desired).max(0.0).ceil();
    if lead != prev_lead {
        dom::set(&pin, "lead", &JsValue::from_f64(lead));
        if let Some(html_feed) = feed.dyn_ref::<HtmlElement>() {
            let _ = html_feed
                .style()
                .set_property("--reply-lead", &format!("{lead}px"));
        }
    }
    let next_top = (desired + lead).max(0.0);
    feed.set_scroll_top(next_top as i32);
    dom::set(&pin, "top", &JsValue::from_f64(feed.scroll_top() as f64));
    let feed_box = runtime::invoke("feedBox", &[]);
    dom::set(&pin_view, "box", &feed_box);
}

#[wasm_bindgen(js_name = "clearReplyAlignment")]
pub fn clear_reply_alignment() {
    let pin = runtime::read("replyAlignment");
    if !pin.is_truthy() {
        return;
    }
    runtime::write("replyAlignment", &JsValue::NULL);
    let feed = runtime::id("feed");
    let lead = dom::get(&pin, "lead").as_f64().unwrap_or(0.0);
    let top = feed.scroll_top() as f64 - lead;
    if let Some(html_feed) = feed.dyn_ref::<HtmlElement>() {
        let _ = html_feed.style().remove_property("--reply-lead");
    }
    if lead != 0.0 {
        feed.set_scroll_top(top.max(0.0) as i32);
    }
}

#[wasm_bindgen(js_name = "mine")]
pub fn mine(reaction: JsValue) -> bool {
    is_mine(&reaction)
}

#[wasm_bindgen(js_name = "whoReacted")]
pub fn who_reacted(reaction: JsValue) -> String {
    let users_val = dom::get(&reaction, "users");
    let Some(users) = users_val.dyn_ref::<js_sys::Array>() else {
        return String::new();
    };
    let active = runtime::read("active");
    let names = dom::get(&active, "names");
    let handles = dom::get(&active, "handles");
    let mut parts = Vec::with_capacity(users.length() as usize);
    for i in 0..users.length() {
        let user = users.get(i);
        let id = dom::get(&user, "id");
        let name_override = if names.is_truthy() {
            dom::call(&names, "get", std::slice::from_ref(&id))
        } else {
            JsValue::UNDEFINED
        };
        let name = if name_override.is_truthy() {
            js_string(&name_override)
        } else {
            js_string(&dom::get(&user, "display_name"))
        };
        let handle_override = if handles.is_truthy() {
            dom::call(&handles, "get", &[id])
        } else {
            JsValue::UNDEFINED
        };
        let handle = if handle_override.is_truthy() {
            js_string(&handle_override)
        } else {
            js_string(&runtime::invoke("publicID", &[user]))
        };
        parts.push(format!("{name} (@{handle})"));
    }
    parts.join("、")
}

#[wasm_bindgen(js_name = "canPin")]
pub fn can_pin(room: JsValue) -> bool {
    can_write_room(&room)
}

#[wasm_bindgen(js_name = "editable")]
pub fn editable(view: JsValue, msg: JsValue) -> bool {
    if !view.is_truthy() || dom::get(&view, "archive").is_truthy() {
        return false;
    }
    if !can_write_room(&dom::get(&view, "room")) {
        return false;
    }
    if dom::get(&msg, "kind").as_string().as_deref() != Some("text") {
        return false;
    }
    let author = dom::get(&msg, "author");
    same_value(&dom::get(&author, "id"), &me_id()) && !dom::get(&msg, "deleted").is_truthy()
}

#[wasm_bindgen(js_name = "parseTimestamp")]
pub fn parse_timestamp(value: JsValue) -> JsValue {
    if let Some(n) = value.as_f64() {
        if js_sys::Number::is_safe_integer(&value) {
            return js_sys::Date::new(&JsValue::from_f64(n * 1000.0)).into();
        }
    }
    if let Some(s) = value.as_string() {
        if !s.is_empty() {
            let d = js_sys::Date::new(&value);
            if !d.get_time().is_nan() {
                return d.into();
            }
        }
    }
    JsValue::NULL
}

#[wasm_bindgen(js_name = "pressReaction")]
pub fn press_reaction(source: JsValue) -> JsValue {
    let Some((el, contact)) = press_reaction_start(&source) else {
        return JsValue::UNDEFINED;
    };
    Closure::once_into_js(move || {
        release_press_state(&el, &contact);
    })
}

#[wasm_bindgen(js_name = "popReaction")]
pub fn pop_reaction(glyph: JsValue) {
    let Some(el) = glyph.dyn_ref::<Element>() else {
        return;
    };
    cancel_reaction_pop(el);
    let f1 = runtime::obj(&[
        ("opacity", JsValue::from_f64(0.55)),
        ("scale", JsValue::from_str(".38")),
        ("translate", JsValue::from_str("0 5px")),
        ("rotate", JsValue::from_str("-16deg")),
    ]);
    let f2 = runtime::obj(&[
        ("opacity", JsValue::from_f64(1.0)),
        ("scale", JsValue::from_str("1.55")),
        ("translate", JsValue::from_str("0 -5px")),
        ("rotate", JsValue::from_str("9deg")),
        ("offset", JsValue::from_f64(0.41)),
        ("easing", JsValue::from_str("ease-in-out")),
    ]);
    let f3 = runtime::obj(&[
        ("opacity", JsValue::from_f64(1.0)),
        ("scale", JsValue::from_str(".87")),
        ("translate", JsValue::from_str("0 1px")),
        ("rotate", JsValue::from_str("-4deg")),
        ("offset", JsValue::from_f64(0.73)),
        ("easing", JsValue::from_str("ease-out")),
    ]);
    let f4 = runtime::obj(&[
        ("opacity", JsValue::from_f64(1.0)),
        ("scale", JsValue::from_str("1")),
        ("translate", JsValue::from_str("0 0")),
        ("rotate", JsValue::from_str("0deg")),
    ]);
    let motion = ink_motion(el, &[f1, f2, f3, f4], 325.0);
    if motion.is_truthy() {
        REACTION_POPS.with(|map| {
            map.set(el.unchecked_ref::<js_sys::Object>(), &motion);
        });
    }
}

#[wasm_bindgen(js_name = "unstampReaction")]
pub fn unstamp_reaction(chip: JsValue) {
    let Some(chip_el) = chip.dyn_ref::<Element>() else {
        return;
    };
    let doc = dom::document();
    let reduced = dom::get(&runtime::read("reducedInkMotion"), "matches").is_truthy();
    let has_animate = dom::get(chip_el.as_ref(), "animate").is_truthy();
    if !chip_el.is_connected() || reduced || doc.hidden() || !has_animate {
        chip_el.remove();
        return;
    }
    let text = chip_el.text_content().unwrap_or_default();
    let ghost = el("span", "reaction-exit", Some(&text));
    if chip_el.get_attribute("aria-pressed").as_deref() == Some("true") {
        let _ = ghost.set_attribute("data-stamped", "");
    }
    let _ = ghost.set_attribute("aria-hidden", "true");
    let rect = chip_el.get_bounding_client_rect();
    let group = chip_el.parent_element();
    if let Some(ghost_html) = ghost.dyn_ref::<HtmlElement>() {
        let style = ghost_html.style();
        let _ = style.set_property("width", &format!("{}px", rect.width()));
        let _ = style.set_property("height", &format!("{}px", rect.height()));
        if let Some(win) = web_sys::window() {
            if let Ok(Some(computed)) = win.get_computed_style(chip_el) {
                if let Ok(radius) = computed.get_property_value("border-radius") {
                    let _ = style.set_property("border-radius", &radius);
                }
            }
        }
        let _ = style.set_property("opacity", "0");
    }
    let _ = chip_el.replace_with_with_node_1(&ghost);
    let f1 = runtime::obj(&[
        ("opacity", JsValue::from_f64(1.0)),
        ("scale", JsValue::from_str("1")),
    ]);
    let f2 = runtime::obj(&[
        ("opacity", JsValue::from_f64(0.65)),
        ("scale", JsValue::from_str(".9")),
        ("offset", JsValue::from_f64(0.35)),
    ]);
    let f3 = runtime::obj(&[
        ("opacity", JsValue::from_f64(0.0)),
        ("scale", JsValue::from_str(".64")),
        ("translate", JsValue::from_str("0 3px")),
    ]);
    let motion_val = ink_motion(&ghost, &[f1, f2, f3], 156.0);
    let finish = |g: &Element, grp: &Option<Element>| {
        g.remove();
        if let Some(grp_el) = grp {
            if let Some(grp_html) = grp_el.dyn_ref::<HtmlElement>() {
                grp_html.set_hidden(grp_el.child_element_count() == 0);
            }
        }
    };
    let Some(motion) = motion_val.dyn_into::<Animation>().ok() else {
        finish(&ghost, &group);
        return;
    };
    let done = Rc::new(Cell::new(false));
    let slot: FinishClosureSlot = Rc::new(RefCell::new(None));
    let slot_cb = slot.clone();
    let motion_cb = motion.clone();
    let ghost_cb = ghost.clone();
    let group_cb = group.clone();
    let cb = Closure::<dyn FnMut()>::new(move || {
        if done.replace(true) {
            return;
        }
        ghost_cb.remove();
        if let Some(ref grp_el) = group_cb {
            if let Some(grp_html) = grp_el.dyn_ref::<HtmlElement>() {
                grp_html.set_hidden(grp_el.child_element_count() == 0);
            }
        }
        motion_cb.set_onfinish(None);
        motion_cb.set_oncancel(None);
        let _ = slot_cb.borrow_mut().take();
    });
    let func = cb.as_ref().unchecked_ref::<js_sys::Function>();
    motion.set_onfinish(Some(func));
    motion.set_oncancel(Some(func));
    *slot.borrow_mut() = Some(cb);
}

#[wasm_bindgen(js_name = "updateReactions")]
pub fn update_reactions(view: JsValue, msg: JsValue, root: JsValue, changed: JsValue) {
    let root_el = if root.is_undefined() {
        runtime::find(&format!("msg-{}", seq_to_string(&dom::get(&msg, "seq"))))
    } else {
        root.dyn_into::<Element>().ok()
    };
    let Some(root_el) = root_el else {
        return;
    };
    if !is_active_view(&view) {
        return;
    }
    let Some(group) = root_el.query_selector(".reactions").ok().flatten() else {
        return;
    };
    let msg_seq = dom::get(&msg, "seq");
    let emoji_dialog = dom::get(&view, "emojiDialog");
    if emoji_dialog.is_truthy() && same_value(&dom::get(&emoji_dialog, "seq"), &msg_seq) {
        let _ = dom::call(&emoji_dialog, "update", &[my_emoji_set(&msg).into()]);
    }
    let reactions = dom::get(&msg, "reactions")
        .dyn_into::<js_sys::Array>()
        .unwrap_or_else(|_| js_sys::Array::new());
    let group_html = group.dyn_ref::<HtmlElement>();
    if reactions.length() > 0 {
        if let Some(gh) = group_html {
            gh.set_hidden(false);
        }
    }
    let mut live: HashMap<String, Element> = HashMap::new();
    let mut live_order: Vec<String> = Vec::new();
    if let Ok(chips) = group.query_selector_all(".reaction") {
        for i in 0..chips.length() {
            if let Some(node) = chips.item(i) {
                if let Ok(chip_el) = node.dyn_into::<Element>() {
                    let key = chip_el.get_attribute("data-emoji").unwrap_or_default();
                    if !live.contains_key(&key) {
                        live_order.push(key.clone());
                    }
                    live.insert(key, chip_el);
                }
            }
        }
    }
    let mut next_keys = std::collections::HashSet::with_capacity(reactions.length() as usize);
    for i in 0..reactions.length() {
        let r = reactions.get(i);
        next_keys.insert(js_string(&dom::get(&r, "emoji")));
    }
    let doc = dom::document();
    let previous_focus = doc.active_element();
    let had_focus = previous_focus
        .as_ref()
        .is_some_and(|el| group.contains(Some(el.as_ref())));
    let changed_str = changed.as_string();
    for key in live_order {
        if next_keys.contains(&key) {
            continue;
        }
        if let Some(chip_el) = live.remove(&key) {
            if changed_str.as_deref() == Some(key.as_str()) {
                unstamp_reaction(chip_el.into());
            } else {
                chip_el.remove();
            }
        }
    }

    let can_write = can_write_room(&dom::get(&view, "room"));
    let mut after: Option<Element> = None;
    for i in 0..reactions.length() {
        let reaction = reactions.get(i);
        let emoji = js_string(&dom::get(&reaction, "emoji"));
        let count_val = dom::get(&reaction, "count");
        let count_str = js_string(&count_val);
        let chip = match live.remove(&emoji) {
            Some(existing) => existing,
            None => {
                let chip_btn: HtmlButtonElement = el("button", "reaction", None).unchecked_into();
                chip_btn.set_type("button");
                let _ = chip_btn.set_attribute("data-emoji", &emoji);
                let glyph = el("span", "reaction-glyph", Some(&emoji));
                let value = el("span", "reaction-count", None);
                let _ = glyph.set_attribute("aria-hidden", "true");
                let _ = value.set_attribute("aria-hidden", "true");
                let space = doc.create_text_node(" ");
                let _ = chip_btn.append_child(&glyph);
                let _ = chip_btn.append_child(&space);
                let _ = chip_btn.append_child(&value);
                let view_cb = view.clone();
                let seq_cb = msg_seq.clone();
                let emoji_cb = emoji.clone();
                dom::listen(chip_btn.as_ref(), "click", move |ev: web_sys::Event| {
                    let source = ev
                        .current_target()
                        .map(JsValue::from)
                        .unwrap_or(JsValue::UNDEFINED);
                    let current = view_entry(&view_cb, &seq_cb);
                    // react() guards in-flight work; do not pass chip as run's disabled button.
                    run_action(None, || {
                        Ok(react(
                            view_cb.clone(),
                            current,
                            JsValue::from_str(&emoji_cb),
                            JsValue::UNDEFINED,
                            source,
                        )
                        .into())
                    });
                });
                chip_btn.into()
            }
        };
        if let Some(value) = chip.query_selector(".reaction-count").ok().flatten() {
            if value.text_content().as_deref() != Some(count_str.as_str()) {
                value.set_text_content(Some(&count_str));
            }
        }
        if let Some(chip_btn) = chip.dyn_ref::<HtmlButtonElement>() {
            chip_btn.set_disabled(!can_write);
        }
        let pressed = if is_mine(&reaction) { "true" } else { "false" };
        if chip.get_attribute("aria-pressed").as_deref() != Some(pressed) {
            let _ = chip.set_attribute("aria-pressed", pressed);
        }
        let people = who_reacted(reaction);
        let plural = runtime::invoke("pluralRule", std::slice::from_ref(&count_val))
            .as_string()
            .unwrap_or_default();
        let label_key = if plural == "one" {
            "message.reactionPeople.one"
        } else {
            "message.reactionPeople"
        };
        let count_num = runtime::invoke("number", &[count_val]);
        let label = dom::tr(
            label_key,
            &[
                ("emoji", JsValue::from_str(&emoji)),
                ("count", count_num),
                ("names", JsValue::from_str(&people)),
            ],
        );
        if let Some(chip_html) = chip.dyn_ref::<HtmlElement>() {
            if chip_html.title() != people {
                chip_html.set_title(&people);
            }
        }
        if chip.get_attribute("aria-label").as_deref() != Some(label.as_str()) {
            let _ = chip.set_attribute("aria-label", &label);
        }
        let mut next = match after {
            Some(ref prev) => prev.next_element_sibling(),
            None => group.first_element_child(),
        };
        while let Some(ref n) = next {
            if n.matches(".reaction-exit").unwrap_or(false) {
                next = n.next_element_sibling();
            } else {
                break;
            }
        }
        let is_same_next = next
            .as_ref()
            .is_some_and(|n| js_sys::Object::is(n.as_ref(), chip.as_ref()));
        if !is_same_next {
            let _ = group.insert_before(chip.as_ref(), next.as_ref().map(|e| e.as_ref()));
        }
        after = Some(chip.clone());
        if changed_str.as_deref() == Some(emoji.as_str()) {
            if let Some(glyph) = chip.query_selector(".reaction-glyph").ok().flatten() {
                if pressed == "true" {
                    pop_reaction(glyph.into());
                } else {
                    cancel_reaction_pop(&glyph);
                    let _ = runtime::invoke("pulseInk", &[chip.clone().into()]);
                }
            }
        }
    }
    if let Some(gh) = group_html {
        gh.set_hidden(group.child_element_count() == 0);
    }
    let active_el = doc.active_element();
    let body_el = doc.body().map(Element::from);
    let active_is_body = match (active_el.as_ref(), body_el.as_ref()) {
        (Some(a), Some(b)) => js_sys::Object::is(a.as_ref(), b.as_ref()),
        _ => false,
    };
    if had_focus && active_is_body {
        let prev_usable = previous_focus.as_ref().filter(|el| {
            group.contains(Some(el.as_ref()))
                && !el
                    .dyn_ref::<HtmlButtonElement>()
                    .is_some_and(|b| b.disabled())
        });
        let fallback = prev_usable
            .cloned()
            .or_else(|| group.query_selector(".reaction:enabled").ok().flatten())
            .or_else(|| root_el.query_selector(".more").ok().flatten());
        if let Some(fb) = fallback {
            if let Some(fb_html) = fb.dyn_ref::<HtmlElement>() {
                focus_no_scroll(fb_html);
            }
        }
    }
    let Some(menu) = root_el.query_selector(".action-menu").ok().flatten() else {
        return;
    };
    if let Ok(buttons) = menu.query_selector_all(".emoji") {
        for i in 0..buttons.length() {
            if let Some(node) = buttons.item(i) {
                if let Ok(btn_el) = node.dyn_into::<Element>() {
                    let emoji = btn_el.get_attribute("data-emoji").unwrap_or_default();
                    let found = find_reaction(&reactions, &emoji).unwrap_or(JsValue::UNDEFINED);
                    let pressed = if is_mine(&found) { "true" } else { "false" };
                    let _ = btn_el.set_attribute("aria-pressed", pressed);
                }
            }
        }
    }
    if let Some(who_box) = menu.query_selector(".react-who").ok().flatten() {
        who_box.set_text_content(Some(""));
        for i in 0..reactions.length() {
            let r = reactions.get(i);
            let line = format!("{} {}", js_string(&dom::get(&r, "emoji")), who_reacted(r));
            let _ = who_box.append_child(&el("p", "", Some(&line)));
        }
    }
}
