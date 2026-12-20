use super::helpers::{
    is_nonzero_finite, px, set_getter, set_method, store_listener_on_target, surface, window,
};
use crate::dom::{call, get};
use js_sys::{Function, Object, Reflect};
use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Element, Event, EventTarget, HtmlElement, ResizeObserver};

pub struct AnchorInner {
    panel: HtmlElement,
    frame: Element,
    origin: Option<Function>,
    frame_id: i32,
    until: f64,
    observer: Option<ResizeObserver>,
    observer_cb: Option<Closure<dyn FnMut(JsValue)>>,
    follow_cb: Option<Closure<dyn FnMut(f64)>>,
    running: bool,
    above: bool,
}

#[derive(Clone)]
pub struct AnchorHandle {
    inner: Rc<RefCell<AnchorInner>>,
}

impl AnchorHandle {
    pub fn above(&self) -> bool {
        self.inner.borrow().above
    }

    pub fn start(&self) {
        let (frame, origin, needs_observer) = {
            let mut st = self.inner.borrow_mut();
            st.running = true;
            let has_ro = !Reflect::get(&js_sys::global(), &JsValue::from_str("ResizeObserver"))
                .unwrap_or(JsValue::UNDEFINED)
                .is_undefined();
            if has_ro && st.observer.is_none() {
                let weak = Rc::downgrade(&self.inner);
                let cb = Closure::wrap(Box::new(move |_entries: JsValue| {
                    if let Some(rc) = weak.upgrade() {
                        AnchorHandle { inner: rc }.update(56.0);
                    }
                }) as Box<dyn FnMut(JsValue)>);
                if let Ok(ro) = ResizeObserver::new(cb.as_ref().unchecked_ref()) {
                    st.observer = Some(ro);
                    st.observer_cb = Some(cb);
                }
            }
            (st.frame.clone(), st.origin.clone(), st.observer.clone())
        };

        if let Some(ro) = needs_observer {
            ro.observe(&frame);
            if let Some(origin_fn) = origin {
                if let Ok(val) = origin_fn.call0(&JsValue::UNDEFINED) {
                    if let Some(source) = val.dyn_ref::<Element>() {
                        ro.observe(source);
                    }
                }
            }
        }

        // The bell can still be travelling on the sidebar's folding surface.
        self.update(360.0);
        self.place();
    }

    pub fn stop(&self) {
        let frame_id = {
            let mut st = self.inner.borrow_mut();
            st.running = false;
            if let Some(ro) = st.observer.as_ref() {
                ro.disconnect();
            }
            let fid = st.frame_id;
            st.until = 0.0;
            st.frame_id = 0;
            fid
        };
        if frame_id != 0 {
            let _ = window().cancel_animation_frame(frame_id);
        }
    }

    pub fn place(&self) {
        let surf = surface();
        if !get(&surf, "bounds").is_function() {
            return;
        }
        let (panel, frame, origin) = {
            let st = self.inner.borrow();
            (st.panel.clone(), st.frame.clone(), st.origin.clone())
        };

        let container = frame.get_bounding_client_rect();
        let trigger_rect = origin
            .as_ref()
            .and_then(|f| f.call0(&JsValue::UNDEFINED).ok())
            .and_then(|v| v.dyn_into::<Element>().ok())
            .map(|el| el.get_bounding_client_rect());

        let areas = call(&surf, "bounds", &[JsValue::from(container.clone())]);
        let areas_left = get(&areas, "left").as_f64().unwrap_or(0.0);
        let areas_right = get(&areas, "right").as_f64().unwrap_or(0.0);
        let width = (areas_right - areas_left).clamp(0.0, 420.0);

        let vertical_trigger = match trigger_rect.as_ref() {
            Some(r) if is_nonzero_finite(r.height()) => JsValue::from(r.clone()),
            _ => JsValue::NULL,
        };
        let position = call(
            &surf,
            "vertical",
            &[areas.clone(), vertical_trigger, JsValue::from_f64(154.0)],
        );
        let above = get(&position, "above").is_truthy();
        let edge = get(&position, "edge").as_f64().unwrap_or(0.0);
        let space = get(&position, "space").as_f64().unwrap_or(0.0);

        self.inner.borrow_mut().above = above;

        let trig_right = trigger_rect
            .as_ref()
            .map(|r| r.right())
            .filter(|&r| is_nonzero_finite(r))
            .unwrap_or(areas_right);
        let x = call(
            &surf,
            "clamp",
            &[
                JsValue::from_f64(trig_right - width),
                JsValue::from_f64(areas_left),
                JsValue::from_f64(areas_right - width),
            ],
        )
        .as_f64()
        .unwrap_or(areas_left);

        let style = panel.style();
        let vars = [
            ("--panel-left", px(x - container.left())),
            (
                "--panel-top",
                if above {
                    "auto".to_string()
                } else {
                    px(edge - container.top())
                },
            ),
            (
                "--panel-bottom",
                if above {
                    px(container.bottom() - edge)
                } else {
                    "auto".to_string()
                },
            ),
            ("--panel-width", px(width)),
            ("--panel-height", px(space)),
        ];
        for (key, value) in &vars {
            if style.get_property_value(key).unwrap_or_default() != *value {
                let _ = style.set_property(key, value);
            }
        }
    }

    fn update(&self, ms: f64) {
        let should_schedule = {
            let mut st = self.inner.borrow_mut();
            if !st.running {
                return;
            }
            let now = window().performance().map(|p| p.now()).unwrap_or(0.0);
            st.until = st.until.max(now + ms);
            if st.frame_id == 0 {
                if st.follow_cb.is_none() {
                    let weak = Rc::downgrade(&self.inner);
                    st.follow_cb = Some(Closure::wrap(Box::new(move |t: f64| {
                        let handle = match weak.upgrade() {
                            Some(rc) => AnchorHandle { inner: rc },
                            None => return,
                        };
                        handle.follow(t);
                    })
                        as Box<dyn FnMut(f64)>));
                }
                true
            } else {
                false
            }
        };

        if should_schedule {
            let cb_js = self
                .inner
                .borrow()
                .follow_cb
                .as_ref()
                .map(|c| c.as_ref().clone());
            if let Some(cb) = cb_js {
                if let Ok(id) = window().request_animation_frame(cb.unchecked_ref()) {
                    let mut st = self.inner.borrow_mut();
                    if st.running {
                        st.frame_id = id;
                    } else {
                        drop(st);
                        let _ = window().cancel_animation_frame(id);
                    }
                }
            }
        }
    }

    fn follow(&self, now: f64) {
        let running = {
            let mut st = self.inner.borrow_mut();
            st.frame_id = 0;
            st.running
        };
        if !running {
            return;
        }
        self.place();
        let next_cb = {
            let st = self.inner.borrow();
            if st.running && now < st.until {
                st.follow_cb.as_ref().map(|c| c.as_ref().clone())
            } else {
                None
            }
        };
        if let Some(cb) = next_cb {
            if let Ok(id) = window().request_animation_frame(cb.unchecked_ref()) {
                let mut st = self.inner.borrow_mut();
                if st.running {
                    st.frame_id = id;
                } else {
                    drop(st);
                    let _ = window().cancel_animation_frame(id);
                }
            }
        }
    }

    pub fn into_js(self) -> JsValue {
        let obj = Object::new();

        let above_handle = self.clone();
        let above_fn =
            Closure::wrap(Box::new(move || above_handle.above()) as Box<dyn FnMut() -> bool>);
        let above_js = above_fn.into_js_value();
        set_getter(&obj, "above", above_js.unchecked_ref());

        let start_handle = self.clone();
        let start_fn = Closure::wrap(Box::new(move || start_handle.start()) as Box<dyn FnMut()>);
        let start_js = start_fn.into_js_value();
        set_method(&obj, "start", &start_js);

        let stop_handle = self;
        let stop_fn = Closure::wrap(Box::new(move || stop_handle.stop()) as Box<dyn FnMut()>);
        let stop_js = stop_fn.into_js_value();
        set_method(&obj, "stop", &stop_js);

        obj.into()
    }
}

pub fn create_anchor(panel: HtmlElement, frame: Element, origin: Option<Function>) -> AnchorHandle {
    let inner = Rc::new(RefCell::new(AnchorInner {
        panel,
        frame,
        origin,
        frame_id: 0,
        until: 0.0,
        observer: None,
        observer_cb: None,
        follow_cb: None,
        running: false,
        above: false,
    }));
    let handle = AnchorHandle {
        inner: inner.clone(),
    };

    let resized_handle = handle.clone();
    let resized = Closure::wrap(Box::new(move |_ev: Event| {
        resized_handle.update(56.0);
    }) as Box<dyn FnMut(Event)>);
    let resized_js = resized.into_js_value();
    let resized_fn: &Function = resized_js.unchecked_ref();

    let win = window();
    let _ = win.add_event_listener_with_callback("resize", resized_fn);
    store_listener_on_target(win.as_ref(), &resized_js);

    if let Some(vv) = win.visual_viewport() {
        let vv_target: &EventTarget = vv.as_ref();
        let _ = vv_target.add_event_listener_with_callback("resize", resized_fn);
        let _ = vv_target.add_event_listener_with_callback("scroll", resized_fn);
    }

    handle
}
