use std::cell::RefCell;
use std::rc::Rc;

use js_sys::{Array, Function, Object, Promise, Reflect};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{spawn_local, JsFuture};
use web_sys::{
    AddEventListenerOptions, Blob, Element, Event, File, FocusOptions, HtmlAnchorElement,
    HtmlButtonElement, HtmlDialogElement, HtmlElement, HtmlImageElement, HtmlOutputElement,
    KeyboardEvent, MutationObserver, MutationObserverInit, PointerEvent, ResizeObserver, Url,
};

use super::{close, is_image_type, language, sanitize_name, t, tr, MAX_FILE_BYTES, STATE};

const SVG_NS: &str = "http://www.w3.org/2000/svg";
const MAX_SCALE: f64 = 8.0;
const MIN_SCALE: f64 = 1.0;
const ZOOM_STEP: f64 = 1.5;
const PAN_STEP: f64 = 40.0;

#[derive(Clone, Copy)]
struct Point {
    x: f64,
    y: f64,
}

#[derive(Clone, Copy)]
struct Contact {
    x: f64,
    y: f64,
    spread: f64,
}

struct ViewerState {
    dialog: HtmlDialogElement,
    stage: HtmlElement,
    image: HtmlImageElement,
    exit: HtmlButtonElement,
    reset: HtmlButtonElement,
    zoom: HtmlOutputElement,
    minus: HtmlButtonElement,
    plus: HtmlButtonElement,
    save: HtmlAnchorElement,
    share: HtmlButtonElement,
    status: Element,
    payload: JsValue,
    url: String,
    scale: f64,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    entry: Option<JsValue>,
    pointers: Vec<(i32, Point)>,
    status_key: Option<&'static str>,
    zoom_locale: Option<String>,
    zoom_format: Option<JsValue>,
    closed: bool,
}

impl ViewerState {
    fn set_status(&mut self, key: Option<&'static str>) {
        self.status_key = key;
        let text = match key {
            Some("media.shareFailed") => t(
                "media.shareFailed",
                "共有できません。「保存」をお試しください。",
            ),
            Some("media.previewFailed") => t(
                "media.previewFailed",
                "表示できません。「保存」をお試しください。",
            ),
            Some(other) => t(other, other),
            None => String::new(),
        };
        self.status.set_text_content(Some(&text));
    }

    fn draw_zoom(&mut self) {
        let next = language();
        if self.zoom_locale.as_deref() != Some(next.as_str()) {
            self.zoom_locale = Some(next.clone());
            self.zoom_format = build_percent_formatter(&next);
        }
        let formatted = self
            .zoom_format
            .as_ref()
            .and_then(|fmt| {
                crate::dom::call(fmt, "format", &[JsValue::from_f64(self.scale)]).as_string()
            })
            .unwrap_or_else(|| format!("{}%", (self.scale * 100.0).round() as i64));
        self.zoom.set_text_content(Some(&formatted));
        let fallback = format!("{}、拡大率をリセット", formatted);
        let label = tr(
            "media.resetZoomLabel",
            &fallback,
            &[("zoom", JsValue::from_str(&formatted))],
        );
        let _ = self.reset.set_attribute("aria-label", &label);
    }

    fn refresh_locale(&mut self) {
        let items = [
            (&self.exit, "media.close", "画像を閉じる"),
            (&self.reset, "media.resetZoom", "拡大率をリセット"),
            (&self.minus, "media.zoomOut", "縮小"),
            (&self.plus, "media.zoomIn", "拡大"),
            (&self.share, "media.share", "画像を共有"),
        ];
        for (control, key, fallback) in items {
            let text = t(key, fallback);
            let _ = control.set_attribute("aria-label", &text);
            control.set_title(&text);
        }
        self.save.set_text_content(Some(&t("common.save", "保存")));
        self.share
            .set_text_content(Some(&t("common.share", "共有")));
        if let Some(key) = self.status_key {
            self.set_status(Some(key));
        }
        self.draw_zoom();
    }

    fn adjust(&mut self, next: f64, left: f64, top: f64) {
        if self.closed {
            return;
        }
        let next = if next.is_finite() { next } else { self.scale };
        self.scale = next.clamp(MIN_SCALE, MAX_SCALE);
        let x_bound = ((self.width * self.scale - self.stage.client_width() as f64) / 2.0).max(0.0);
        let y_bound =
            ((self.height * self.scale - self.stage.client_height() as f64) / 2.0).max(0.0);
        self.x = clamp_sym(left, x_bound);
        self.y = clamp_sym(top, y_bound);
        let transform = format!(
            "translate(-50%, -50%) translate({}px, {}px) scale({})",
            self.x, self.y, self.scale
        );
        let _ = self.image.style().set_property("transform", &transform);
        self.draw_zoom();
        let at_min = self.width == 0.0 || self.scale == MIN_SCALE;
        let at_max = self.width == 0.0 || self.scale == MAX_SCALE;
        self.minus.set_disabled(at_min);
        self.reset.set_disabled(at_min);
        self.plus.set_disabled(at_max);
        let _ = self
            .stage
            .class_list()
            .toggle_with_force("enlarged", self.scale > MIN_SCALE);
    }

    fn fit(&mut self) {
        if self.closed {
            return;
        }
        let nw = self.image.natural_width();
        let nh = self.image.natural_height();
        if nw == 0 || nh == 0 {
            return;
        }
        let k = (self.stage.client_width() as f64 / nw as f64)
            .min(self.stage.client_height() as f64 / nh as f64);
        self.width = nw as f64 * k;
        self.height = nh as f64 * k;
        let _ = self
            .image
            .style()
            .set_property("width", &format!("{}px", self.width));
        let _ = self
            .image
            .style()
            .set_property("height", &format!("{}px", self.height));
        let (scale, x, y) = (self.scale, self.x, self.y);
        self.adjust(scale, x, y);
    }

    fn resize_by(&mut self, ratio: f64, before: Point, after: Point) {
        if self.closed || !ratio.is_finite() || ratio <= 0.0 {
            return;
        }
        let next = (self.scale * ratio).clamp(MIN_SCALE, MAX_SCALE);
        // The same image point should stay directly under the moving midpoint.
        let left = after.x + (self.x - before.x) * next / self.scale;
        let top = after.y + (self.y - before.y) * next / self.scale;
        self.adjust(next, left, top);
    }

    fn contact(&self) -> Contact {
        let a = self
            .pointers
            .first()
            .map(|(_, p)| *p)
            .unwrap_or(Point { x: 0.0, y: 0.0 });
        let b = self.pointers.get(1).map(|(_, p)| *p).unwrap_or(a);
        let rect = self.stage.get_bounding_client_rect();
        Contact {
            x: (a.x + b.x - rect.width()) / 2.0 - rect.left(),
            y: (a.y + b.y - rect.height()) / 2.0 - rect.top(),
            spread: 1.0_f64.max((a.x - b.x).hypot(a.y - b.y)),
        }
    }

    fn set_pointer(&mut self, id: i32, pt: Point) {
        if let Some((_, existing)) = self.pointers.iter_mut().find(|(pid, _)| *pid == id) {
            *existing = pt;
        } else {
            self.pointers.push((id, pt));
        }
    }

    fn remove_pointer(&mut self, id: i32) {
        self.pointers.retain(|(pid, _)| *pid != id);
    }
}

pub(crate) struct Showing {
    state: Rc<RefCell<ViewerState>>,
    trigger: Option<HtmlElement>,
    resize_observer: ResizeObserver,
    locale_observer: MutationObserver,
    on_key: Closure<dyn FnMut(KeyboardEvent)>,
    on_gesture_start: Closure<dyn FnMut(Event)>,
    _owned_closures: Vec<OwnedClosure>,
}

#[allow(dead_code)]
enum OwnedClosure {
    Event(Closure<dyn FnMut(Event)>),
    Pointer(Closure<dyn FnMut(PointerEvent)>),
    Unit(Closure<dyn FnMut()>),
}

impl Showing {
    pub(crate) fn close(self) {
        let doc = crate::dom::document();
        let _ = doc.remove_event_listener_with_callback_and_bool(
            "keydown",
            self.on_key.as_ref().unchecked_ref(),
            true,
        );
        self.resize_observer.disconnect();
        self.locale_observer.disconnect();

        let url = {
            let mut st = self.state.borrow_mut();
            st.closed = true;
            let _ = st.stage.remove_event_listener_with_callback(
                "gesturestart",
                self.on_gesture_start.as_ref().unchecked_ref(),
            );
            st.stage.set_onpointerdown(None);
            st.stage.set_onpointermove(None);
            st.stage.set_onpointerup(None);
            st.stage.set_onpointercancel(None);
            st.stage.set_onlostpointercapture(None);
            st.dialog.set_oncancel(None);
            st.dialog.set_onclick(None);
            st.image.set_onload(None);
            st.image.set_onerror(None);
            st.exit.set_onclick(None);
            st.reset.set_onclick(None);
            st.minus.set_onclick(None);
            st.plus.set_onclick(None);
            st.share.set_onclick(None);
            let _ = st.image.remove_attribute("src");
            let _ = st.save.remove_attribute("href");
            st.entry = None;
            st.payload = JsValue::UNDEFINED;
            st.zoom_format = None;
            st.pointers.clear();
            st.dialog.close();
            st.dialog.remove();
            std::mem::take(&mut st.url)
        };

        if !url.is_empty() {
            let _ = Url::revoke_object_url(&url);
        }

        if let Some(trigger) = &self.trigger {
            if trigger.is_connected() {
                let opts = FocusOptions::new();
                opts.set_prevent_scroll(true);
                let _ = trigger.focus_with_options(&opts);
            }
        }

        // Defer dropping closures until the current event handler unwinds
        // (close() may be invoked synchronously from exit.onclick, oncancel, or on_key).
        let deferred = (
            self.on_key,
            self.on_gesture_start,
            self._owned_closures,
            self.state,
            self.resize_observer,
            self.locale_observer,
        );
        spawn_local(async move {
            drop(deferred);
        });
    }
}

fn clamp_sym(value: f64, bound: f64) -> f64 {
    let b = if bound.is_finite() {
        bound.max(0.0)
    } else {
        0.0
    };
    let clamped = if value.is_finite() {
        value.max(-b).min(b)
    } else {
        0.0
    };
    if clamped == 0.0 {
        0.0
    } else {
        clamped
    }
}

fn build_percent_formatter(locale: &str) -> Option<JsValue> {
    let intl = crate::dom::get(&js_sys::global(), "Intl");
    let ctor_val = crate::dom::get(&intl, "NumberFormat");
    let ctor = ctor_val.dyn_ref::<Function>()?;
    let opts = Object::new();
    crate::dom::set(&opts, "style", &JsValue::from_str("percent"));
    crate::dom::set(&opts, "maximumFractionDigits", &JsValue::from_f64(0.0));
    Reflect::construct(ctor, &Array::of2(&JsValue::from_str(locale), &opts)).ok()
}

fn event_point(ev: &PointerEvent) -> Point {
    let x = crate::dom::get(ev.as_ref(), "clientX")
        .as_f64()
        .unwrap_or_else(|| ev.client_x() as f64);
    let y = crate::dom::get(ev.as_ref(), "clientY")
        .as_f64()
        .unwrap_or_else(|| ev.client_y() as f64);
    Point { x, y }
}

fn icon(id: &str) -> Element {
    let doc = crate::dom::document();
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

fn node(tag: &str, id: &str, text: &str) -> Element {
    let el = crate::dom::document()
        .create_element(tag)
        .expect("create media element");
    el.set_id(&format!("media-{id}"));
    if !text.is_empty() {
        el.set_text_content(Some(text));
    }
    el
}

fn button(id: &str, name: &str, text: &str) -> HtmlButtonElement {
    let el = node("button", id, text);
    let b: HtmlButtonElement = el.unchecked_into();
    b.set_type("button");
    let _ = b.set_attribute("aria-label", name);
    b.set_title(name);
    let mark = match id {
        "close" => Some("close-icon"),
        "zoom-out" => Some("minus"),
        "zoom-in" => Some("plus"),
        _ => None,
    };
    if let Some(mark) = mark {
        b.replace_children_with_node_1(&icon(mark));
    }
    b
}

fn can_share_payload(payload: &JsValue) -> bool {
    let Some(win) = web_sys::window() else {
        return false;
    };
    let nav: JsValue = win.navigator().into();
    let share_fn = crate::dom::get(&nav, "share");
    if !share_fn.is_function() {
        return false;
    }
    let can_share_val = crate::dom::get(&nav, "canShare");
    let Some(can_share) = can_share_val.dyn_ref::<Function>() else {
        return false;
    };
    Reflect::apply(can_share, &nav, &Array::of1(payload))
        .map(|v| v.is_truthy())
        .unwrap_or(false)
}

fn trigger_share(state: &Rc<RefCell<ViewerState>>, event: &Event) {
    if !event.is_trusted() {
        return;
    }
    let payload = {
        let mut st = state.borrow_mut();
        if st.closed || st.share.hidden() || st.share.disabled() {
            return;
        }
        st.share.set_disabled(true);
        st.set_status(None);
        st.payload.clone()
    };

    // Call navigator.share synchronously inside the tap handler to retain user activation.
    let call_result = (|| -> Result<Promise, JsValue> {
        let win = web_sys::window().ok_or(JsValue::UNDEFINED)?;
        let nav: JsValue = win.navigator().into();
        let share_fn = crate::dom::get(&nav, "share")
            .dyn_into::<Function>()
            .map_err(|_| JsValue::UNDEFINED)?;
        let ret = Reflect::apply(&share_fn, &nav, &Array::of1(&payload))?;
        Ok(Promise::resolve(&ret))
    })();

    let state_done = state.clone();
    match call_result {
        Ok(promise) => {
            spawn_local(async move {
                let res = JsFuture::from(promise).await;
                let mut st = state_done.borrow_mut();
                if let Err(err) = res {
                    let is_abort =
                        crate::dom::get(&err, "name").as_string().as_deref() == Some("AbortError");
                    if !is_abort && !st.closed {
                        st.set_status(Some("media.shareFailed"));
                    }
                }
                if !st.closed {
                    st.share.set_disabled(false);
                }
            });
        }
        Err(err) => {
            let mut st = state.borrow_mut();
            let is_abort =
                crate::dom::get(&err, "name").as_string().as_deref() == Some("AbortError");
            if !is_abort && !st.closed {
                st.set_status(Some("media.shareFailed"));
            }
            if !st.closed {
                st.share.set_disabled(false);
            }
        }
    }
}

pub(crate) fn open(opts: JsValue) {
    if STATE.with(|s| s.borrow().showing.is_some()) {
        return;
    }
    if opts.is_null() || opts.is_undefined() {
        return;
    }
    let file_val = crate::dom::get(&opts, "file");
    let Some(file_blob) = file_val.dyn_ref::<Blob>() else {
        return;
    };
    let mime = file_blob.type_();
    let size = file_blob.size();
    if !is_image_type(&mime) || size == 0.0 || size > MAX_FILE_BYTES || !size.is_finite() {
        return;
    }

    let raw_name = crate::dom::get(&file_val, "name")
        .as_string()
        .unwrap_or_default();
    let name = sanitize_name(&raw_name);
    let file_ctor_val = crate::dom::get(&js_sys::global(), "File");
    let Some(file_ctor) = file_ctor_val.dyn_ref::<Function>() else {
        return;
    };
    let file_opts = Object::new();
    crate::dom::set(&file_opts, "type", &JsValue::from_str(&mime));
    let Ok(original_val) = Reflect::construct(
        file_ctor,
        &Array::of3(
            &Array::of1(file_blob),
            &JsValue::from_str(&name),
            &file_opts,
        ),
    ) else {
        return;
    };
    let Ok(original) = original_val.dyn_into::<File>() else {
        return;
    };
    let Ok(url) = Url::create_object_url_with_blob(&original) else {
        return;
    };

    let doc = crate::dom::document();
    let trigger_val = crate::dom::get(&opts, "trigger");
    let trigger = if !trigger_val.is_null() && !trigger_val.is_undefined() {
        trigger_val.dyn_into::<HtmlElement>().ok()
    } else {
        doc.active_element()
            .and_then(|el| el.dyn_into::<HtmlElement>().ok())
    };
    let source_val = crate::dom::get(&opts, "source");
    let source = if !source_val.is_null() && !source_val.is_undefined() {
        source_val
    } else if let Some(ref trig) = trigger {
        trig.get_bounding_client_rect().into()
    } else {
        JsValue::UNDEFINED
    };

    let dialog: HtmlDialogElement = node("dialog", "viewer", "").unchecked_into();
    let heading = node("div", "heading", "");
    let caption = node("bdi", "name", &name);
    let exit = button("close", "", "×");
    let _ = heading.append_child(&caption);
    let _ = heading.append_child(&exit);
    let _ = dialog.set_attribute("aria-labelledby", &caption.id());

    let stage: HtmlElement = node("div", "stage", "").unchecked_into();
    let image: HtmlImageElement = node("img", "image", "").unchecked_into();
    image.set_alt(&name);
    image.set_draggable(false);
    let _ = stage.append_child(&image);

    let tools = node("div", "tools", "");
    let zoom: HtmlOutputElement = node("output", "zoom", "").unchecked_into();
    let _ = zoom.set_attribute("aria-live", "off");
    let reset = button("reset", "", "");
    let _ = reset.append_child(&zoom);
    let minus = button("zoom-out", "", "−");
    let plus = button("zoom-in", "", "＋");
    let save: HtmlAnchorElement = node("a", "save", "").unchecked_into();
    save.set_href(&url);
    save.set_download(&name);
    let status = node("div", "status", "");
    let _ = status.set_attribute("role", "status");

    let payload = Object::new();
    crate::dom::set(&payload, "files", &Array::of1(&original));

    let share = button("share", "", "");
    share.set_hidden(true);

    let _ = tools.append_child(&minus);
    let _ = tools.append_child(&reset);
    let _ = tools.append_child(&plus);
    let _ = tools.append_child(&save);
    let _ = tools.append_child(&share);
    let _ = dialog.append_child(&heading);
    let _ = dialog.append_child(&stage);
    let _ = dialog.append_child(&status);
    let _ = dialog.append_child(&tools);

    let state = Rc::new(RefCell::new(ViewerState {
        dialog: dialog.clone(),
        stage: stage.clone(),
        image: image.clone(),
        exit: exit.clone(),
        reset: reset.clone(),
        zoom,
        minus: minus.clone(),
        plus: plus.clone(),
        save,
        share: share.clone(),
        status,
        payload: payload.into(),
        url: url.clone(),
        scale: 1.0,
        x: 0.0,
        y: 0.0,
        width: 0.0,
        height: 0.0,
        entry: None,
        pointers: Vec::new(),
        status_key: None,
        zoom_locale: None,
        zoom_format: None,
        closed: false,
    }));

    let mut owned = Vec::new();

    let on_exit = Closure::wrap(Box::new(|_e: Event| {
        close();
    }) as Box<dyn FnMut(Event)>);
    exit.set_onclick(Some(on_exit.as_ref().unchecked_ref()));
    owned.push(OwnedClosure::Event(on_exit));

    {
        let st_rc = state.clone();
        let on_reset = Closure::wrap(Box::new(move |_e: Event| {
            st_rc.borrow_mut().adjust(1.0, 0.0, 0.0);
        }) as Box<dyn FnMut(Event)>);
        reset.set_onclick(Some(on_reset.as_ref().unchecked_ref()));
        owned.push(OwnedClosure::Event(on_reset));
    }

    {
        let st_rc = state.clone();
        let on_minus = Closure::wrap(Box::new(move |_e: Event| {
            let zero = Point { x: 0.0, y: 0.0 };
            st_rc.borrow_mut().resize_by(1.0 / ZOOM_STEP, zero, zero);
        }) as Box<dyn FnMut(Event)>);
        minus.set_onclick(Some(on_minus.as_ref().unchecked_ref()));
        owned.push(OwnedClosure::Event(on_minus));
    }

    {
        let st_rc = state.clone();
        let on_plus = Closure::wrap(Box::new(move |_e: Event| {
            let zero = Point { x: 0.0, y: 0.0 };
            st_rc.borrow_mut().resize_by(ZOOM_STEP, zero, zero);
        }) as Box<dyn FnMut(Event)>);
        plus.set_onclick(Some(on_plus.as_ref().unchecked_ref()));
        owned.push(OwnedClosure::Event(on_plus));
    }

    {
        let st_rc = state.clone();
        let on_share = Closure::wrap(Box::new(move |e: Event| {
            trigger_share(&st_rc, &e);
        }) as Box<dyn FnMut(Event)>);
        share.set_onclick(Some(on_share.as_ref().unchecked_ref()));
        owned.push(OwnedClosure::Event(on_share));
    }

    {
        let st_rc = state.clone();
        let on_down = Closure::wrap(Box::new(move |e: PointerEvent| {
            let mut st = st_rc.borrow_mut();
            if st.closed || st.width == 0.0 || e.button() != 0 || st.pointers.len() >= 2 {
                return;
            }
            // A pinch/pan that starts during entry uses the settled image frame.
            if let Some(entry) = st.entry.take() {
                let _ = crate::dom::call(&entry, "finish", &[]);
            }
            let pt = event_point(&e);
            let id = e.pointer_id();
            st.set_pointer(id, pt);
            let _ = st.stage.set_pointer_capture(id);
        }) as Box<dyn FnMut(PointerEvent)>);
        stage.set_onpointerdown(Some(on_down.as_ref().unchecked_ref()));
        owned.push(OwnedClosure::Pointer(on_down));
    }

    {
        let st_rc = state.clone();
        let on_move = Closure::wrap(Box::new(move |e: PointerEvent| {
            let mut st = st_rc.borrow_mut();
            let id = e.pointer_id();
            if st.closed || !st.pointers.iter().any(|(pid, _)| *pid == id) {
                return;
            }
            let before = st.contact();
            let pt = event_point(&e);
            st.set_pointer(id, pt);
            let after = st.contact();
            let ratio = after.spread / before.spread;
            st.resize_by(
                ratio,
                Point {
                    x: before.x,
                    y: before.y,
                },
                Point {
                    x: after.x,
                    y: after.y,
                },
            );
        }) as Box<dyn FnMut(PointerEvent)>);
        stage.set_onpointermove(Some(on_move.as_ref().unchecked_ref()));
        owned.push(OwnedClosure::Pointer(on_move));
    }

    {
        let st_rc = state.clone();
        let on_up = Closure::wrap(Box::new(move |e: PointerEvent| {
            st_rc.borrow_mut().remove_pointer(e.pointer_id());
        }) as Box<dyn FnMut(PointerEvent)>);
        let func: &Function = on_up.as_ref().unchecked_ref();
        stage.set_onpointerup(Some(func));
        stage.set_onpointercancel(Some(func));
        stage.set_onlostpointercapture(Some(func));
        owned.push(OwnedClosure::Pointer(on_up));
    }

    let on_gesture_start = Closure::wrap(Box::new(|e: Event| {
        e.prevent_default();
    }) as Box<dyn FnMut(Event)>);
    let gesture_opts = AddEventListenerOptions::new();
    gesture_opts.set_passive(false);
    let _ = stage.add_event_listener_with_callback_and_add_event_listener_options(
        "gesturestart",
        on_gesture_start.as_ref().unchecked_ref(),
        &gesture_opts,
    );

    // A just-disabled control can leave focus on the body. Keep app shortcuts
    // inert in that case too, while respecting the browser's own zoom keys.
    let on_key = {
        let st_rc = state.clone();
        Closure::wrap(Box::new(move |e: KeyboardEvent| {
            if e.is_composing() || e.alt_key() {
                return;
            }
            let key = e.key();
            let mut should_close = false;
            {
                let mut st = st_rc.borrow_mut();
                if st.closed {
                    return;
                }
                if key == "Escape" {
                    should_close = true;
                } else if e.meta_key() || e.ctrl_key() {
                    if key.to_lowercase() != "k" {
                        return;
                    }
                } else if st.width == 0.0 {
                    return;
                } else {
                    let zero = Point { x: 0.0, y: 0.0 };
                    match key.as_str() {
                        "+" | "=" => st.resize_by(ZOOM_STEP, zero, zero),
                        "-" => st.resize_by(1.0 / ZOOM_STEP, zero, zero),
                        "0" => st.adjust(1.0, 0.0, 0.0),
                        "ArrowLeft" => {
                            let (s, x, y) = (st.scale, st.x, st.y);
                            st.adjust(s, x + PAN_STEP, y);
                        }
                        "ArrowRight" => {
                            let (s, x, y) = (st.scale, st.x, st.y);
                            st.adjust(s, x - PAN_STEP, y);
                        }
                        "ArrowUp" => {
                            let (s, x, y) = (st.scale, st.x, st.y);
                            st.adjust(s, x, y + PAN_STEP);
                        }
                        "ArrowDown" => {
                            let (s, x, y) = (st.scale, st.x, st.y);
                            st.adjust(s, x, y - PAN_STEP);
                        }
                        _ => return,
                    }
                }
            }
            e.prevent_default();
            e.stop_propagation();
            if should_close {
                close();
            }
        }) as Box<dyn FnMut(KeyboardEvent)>)
    };

    let on_cancel = Closure::wrap(Box::new(|e: Event| {
        e.prevent_default();
        close();
    }) as Box<dyn FnMut(Event)>);
    dialog.set_oncancel(Some(on_cancel.as_ref().unchecked_ref()));
    owned.push(OwnedClosure::Event(on_cancel));

    {
        let dialog_ref = dialog.clone();
        let on_click = Closure::wrap(Box::new(move |e: Event| {
            if let Some(target) = e.target() {
                let dlg_el: &Element = dialog_ref.as_ref();
                if target.dyn_ref::<Element>() == Some(dlg_el) {
                    close();
                }
            }
        }) as Box<dyn FnMut(Event)>);
        dialog.set_onclick(Some(on_click.as_ref().unchecked_ref()));
        owned.push(OwnedClosure::Event(on_click));
    }

    {
        let st_rc = state.clone();
        let on_load = Closure::wrap(Box::new(move |_e: Event| {
            let mut st = st_rc.borrow_mut();
            if st.closed {
                return;
            }
            st.fit();
            let shareable = can_share_payload(&st.payload);
            st.share.set_hidden(!shareable);
        }) as Box<dyn FnMut(Event)>);
        image.set_onload(Some(on_load.as_ref().unchecked_ref()));
        owned.push(OwnedClosure::Event(on_load));
    }

    {
        let st_rc = state.clone();
        let on_error = Closure::wrap(Box::new(move |_e: Event| {
            let mut st = st_rc.borrow_mut();
            if !st.closed {
                st.set_status(Some("media.previewFailed"));
            }
        }) as Box<dyn FnMut(Event)>);
        image.set_onerror(Some(on_error.as_ref().unchecked_ref()));
        owned.push(OwnedClosure::Event(on_error));
    }

    let on_resize = {
        let st_rc = state.clone();
        Closure::wrap(Box::new(move || {
            st_rc.borrow_mut().fit();
        }) as Box<dyn FnMut()>)
    };
    let resize_observer =
        ResizeObserver::new(on_resize.as_ref().unchecked_ref()).expect("ResizeObserver");
    owned.push(OwnedClosure::Unit(on_resize));

    let on_locale = {
        let st_rc = state.clone();
        Closure::wrap(Box::new(move || {
            let mut st = st_rc.borrow_mut();
            if !st.closed {
                st.refresh_locale();
            }
        }) as Box<dyn FnMut()>)
    };
    let locale_observer =
        MutationObserver::new(on_locale.as_ref().unchecked_ref()).expect("MutationObserver");
    owned.push(OwnedClosure::Unit(on_locale));

    if let Some(doc_el) = doc.document_element() {
        let mopts = MutationObserverInit::new();
        mopts.set_attributes(true);
        mopts.set_attribute_filter(&Array::of1(&JsValue::from_str("lang")));
        let _ = locale_observer.observe_with_options(&doc_el, &mopts);
    }

    state.borrow_mut().refresh_locale();

    let showing = Showing {
        state: state.clone(),
        trigger,
        resize_observer: resize_observer.clone(),
        locale_observer,
        on_key,
        on_gesture_start,
        _owned_closures: owned,
    };

    if let Some(body) = doc.body() {
        let _ = body.append_child(&dialog);
    }
    let _ = dialog.show_modal();
    let _ = doc.add_event_listener_with_callback_and_bool(
        "keydown",
        showing.on_key.as_ref().unchecked_ref(),
        true,
    );
    let focus_opts = FocusOptions::new();
    focus_opts.set_prevent_scroll(true);
    let _ = exit.focus_with_options(&focus_opts);
    resize_observer.observe(&stage);
    state.borrow_mut().adjust(1.0, 0.0, 0.0);
    image.set_src(&url);

    let surface = crate::dom::get(&js_sys::global(), "RondclaveSurface");
    let entry = if !surface.is_null() && !surface.is_undefined() {
        let val = crate::dom::call(
            &surface,
            "open",
            &[dialog.into(), source, JsValue::from_f64(270.0)],
        );
        if val.is_null() || val.is_undefined() {
            None
        } else {
            Some(val)
        }
    } else {
        None
    };
    state.borrow_mut().entry = entry;

    STATE.with(|s| {
        s.borrow_mut().showing = Some(showing);
    });
}
