use super::anchor::{create_anchor, AnchorHandle};
use super::helpers::{
    animate_el, arr2, arr3, call_bool, cancel_anim, client_xy, closest_el, closest_js,
    computed_style, doc_hidden, has_animate, is_hidden, is_reduced, js_num_str, listen_opts,
    obj_with, opt_el, opt_fn, pixels, px, reduced_motion_query, root_zoomed, selection_collapsed,
    set_getter, set_method, spread_with, style_prop, surface, toolbar_frame_inner, window,
};
use crate::dom::{call, clear_timeout, document, get, set, set_timeout};
use js_sys::{Function, Object};
use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Element, Event, HtmlElement, MediaQueryList, PointerEvent, TouchEvent};

struct DragStart {
    handle: bool,
    vertical: bool,
    direction: f64,
    rightward: bool,
    x: f64,
    y: f64,
    dy: f64,
    offset_x: f64,
    offset: f64,
    height: f64,
    drag: bool,
    go_back: bool,
    samples: Vec<(f64, f64)>,
}

struct SheetState {
    panel: HtmlElement,
    grip: Element,
    dismiss: Option<Function>,
    scroll: Option<Element>,
    shade: Option<HtmlElement>,
    origin: Option<Function>,
    mark: Option<Element>,
    entry_title: Option<Element>,
    mobile: Option<MediaQueryList>,
    blocked: Option<Function>,
    back: Option<JsValue>,
    can_back: Option<Function>,
    reduced: Option<MediaQueryList>,
    attached: Option<AnchorHandle>,

    motion: Option<JsValue>,
    dim: Option<JsValue>,
    size: Option<JsValue>,
    start: Option<DragStart>,
    launch: Option<JsValue>,
    source_lift: Option<JsValue>,
    returning_drop: Option<JsValue>,
    closing: bool,
    close_callback: Option<Function>,
    fold: Option<Object>,
    from_trigger: bool,
    pressed: Option<JsValue>,
    contents: Vec<JsValue>,

    suppress_click: bool,
    suppress_timer: Option<f64>,

    settled_cb: Option<Closure<dyn FnMut(JsValue)>>,
    on_finish_cb: Option<Closure<dyn FnMut()>>,
    plate_cb: Option<Closure<dyn FnMut() -> JsValue>>,
    panel_cb: Option<Closure<dyn FnMut() -> JsValue>>,
    suppress_cb: Option<Closure<dyn FnMut()>>,
}

#[derive(Clone)]
struct SheetHandle {
    state: Rc<RefCell<SheetState>>,
}

impl SheetState {
    fn still(&self) -> bool {
        is_reduced(&self.reduced) || !has_animate(self.panel.as_ref())
    }

    fn clear_contents(&mut self) {
        let items = std::mem::take(&mut self.contents);
        for anim in items {
            cancel_anim(&anim);
        }
    }

    fn clear_suppress_timer(&mut self) {
        if let Some(id) = self.suppress_timer.take() {
            clear_timeout(&window(), id);
        }
    }

    fn mobile_matches(&self) -> bool {
        self.mobile.as_ref().is_some_and(|m| m.matches())
    }

    fn presented(&self) -> Object {
        let css = computed_style(self.panel.as_ref());
        let frame = obj_with(&[
            (
                "translate",
                JsValue::from_str(&style_prop(&css, "translate")),
            ),
            ("scale", JsValue::from_str(&style_prop(&css, "scale"))),
            ("opacity", JsValue::from_str(&style_prop(&css, "opacity"))),
        ]);
        if self.from_trigger {
            set(
                frame.as_ref(),
                "borderRadius",
                &JsValue::from_str(&style_prop(&css, "border-radius")),
            );
        }
        frame
    }

    fn shade_opacity(&self) -> JsValue {
        match self.shade.as_ref() {
            Some(s) => JsValue::from_str(&style_prop(&computed_style(s.as_ref()), "opacity")),
            None => JsValue::from_f64(1.0),
        }
    }

    fn fade_contents_in(&mut self) {
        let timing = obj_with(&[
            ("delay", JsValue::from_f64(115.0)),
            ("duration", JsValue::from_f64(200.0)),
            ("fill", JsValue::from_str("backwards")),
        ]);
        let kf = obj_with(&[("opacity", arr2(&0.0.into(), &1.0.into()))]);
        let children = self.panel.children();
        let len = children.length();
        for i in 0..len {
            if let Some(item) = children.item(i) {
                if !is_hidden(&item) {
                    self.contents
                        .push(animate_el(&item, kf.as_ref(), timing.as_ref()));
                }
            }
        }
    }

    fn stage_handoff(&mut self, travel: f64, unfold: f64) {
        let Some(entry_title) = self.entry_title.clone() else {
            return;
        };
        let title_timing = obj_with(&[
            ("fill", JsValue::from_str("backwards")),
            ("easing", JsValue::from_str("cubic-bezier(.25,.55,.36,1)")),
            ("delay", JsValue::from_f64(travel + unfold * 0.59)),
            ("duration", JsValue::from_f64(108.0)),
        ]);
        let title_kf = obj_with(&[("opacity", arr2(&0.0.into(), &1.0.into()))]);
        self.contents.push(animate_el(
            &entry_title,
            title_kf.as_ref(),
            title_timing.as_ref(),
        ));

        let item_timing = obj_with(&[
            ("fill", JsValue::from_str("backwards")),
            ("easing", JsValue::from_str("cubic-bezier(.25,.55,.36,1)")),
            ("delay", JsValue::from_f64(travel + unfold * 0.71)),
            ("duration", JsValue::from_f64(130.0)),
        ]);
        let item_kf = arr2(
            obj_with(&[
                ("opacity", JsValue::from_f64(0.0)),
                ("visibility", JsValue::from_str("hidden")),
            ])
            .as_ref(),
            obj_with(&[
                ("opacity", JsValue::from_f64(1.0)),
                ("visibility", JsValue::from_str("visible")),
            ])
            .as_ref(),
        );

        let children = self.panel.children();
        let len = children.length();
        for i in 0..len {
            if let Some(item) = children.item(i) {
                if item.is_same_node(Some(self.grip.as_ref())) || is_hidden(&item) {
                    continue;
                }
                self.contents
                    .push(animate_el(&item, &item_kf, item_timing.as_ref()));
            }
        }
    }

    fn fade_contents_out(&mut self, keep_ink: bool) {
        let mut nodes = Vec::new();
        if let Some(et) = self.entry_title.clone() {
            nodes.push(et);
        }
        let children = self.panel.children();
        let len = children.length();
        for i in 0..len {
            if let Some(item) = children.item(i) {
                nodes.push(item);
            }
        }

        let legacy_opacity = if self.entry_title.is_none() {
            Some(style_prop(&computed_style(&self.grip), "opacity"))
        } else {
            None
        };

        let snapshot: Vec<(Element, String, String)> = nodes
            .into_iter()
            .filter(|item| {
                !is_hidden(item) && (!keep_ink || !item.is_same_node(Some(self.grip.as_ref())))
            })
            .map(|item| {
                let css = computed_style(&item);
                let opacity = legacy_opacity
                    .clone()
                    .unwrap_or_else(|| style_prop(&css, "opacity"));
                let visibility = style_prop(&css, "visibility");
                (item, opacity, visibility)
            })
            .collect();

        self.clear_contents();

        let timing = obj_with(&[
            ("duration", JsValue::from_f64(135.0)),
            ("fill", JsValue::from_str("forwards")),
        ]);
        for (item, opacity, visibility) in snapshot {
            let is_entry_title = self
                .entry_title
                .as_ref()
                .is_some_and(|et| et.is_same_node(Some(item.as_ref())));
            let end_opacity = if is_entry_title && !keep_ink {
                opacity.as_str()
            } else {
                "0"
            };
            let kf = arr2(
                obj_with(&[
                    ("opacity", JsValue::from_str(&opacity)),
                    ("visibility", JsValue::from_str(&visibility)),
                ])
                .as_ref(),
                obj_with(&[
                    ("opacity", JsValue::from_str(end_opacity)),
                    ("visibility", JsValue::from_str(&visibility)),
                ])
                .as_ref(),
            );
            self.contents.push(animate_el(&item, &kf, timing.as_ref()));
        }
    }
}

impl SheetHandle {
    fn is_blocked(&self) -> bool {
        let cb = self.state.borrow().blocked.clone();
        call_bool(&cb)
    }

    fn is_can_back(&self) -> bool {
        let cb = self.state.borrow().can_back.clone();
        call_bool(&cb)
    }

    fn finish_handoff(&self) {
        let (launch, source_lift) = {
            let mut st = self.state.borrow_mut();
            st.clear_contents();
            let launch = st.launch.take();
            let source_lift = if launch.is_some() {
                st.source_lift.clone()
            } else {
                None
            };
            (launch, source_lift)
        };
        if launch.is_some() {
            if let Some(sl) = source_lift {
                let _ = call(&sl, "shift", &[JsValue::from_f64(1.0)]);
            }
        }
        if let Some(l) = launch {
            let _ = call(&l, "stop", &[]);
        }
    }

    fn reset(&self) {
        let (motion, dim, size, returning_drop, source_lift, attached, panel, shade) = {
            let mut st = self.state.borrow_mut();
            let motion = st.motion.take();
            if let Some(m) = motion.as_ref() {
                set(m, "onfinish", &JsValue::NULL);
            }
            let dim = st.dim.take();
            let size = st.size.take();
            st.clear_contents();
            (
                motion,
                dim,
                size,
                st.returning_drop.take(),
                st.source_lift.take(),
                st.attached.clone(),
                st.panel.clone(),
                st.shade.clone(),
            )
        };

        if let Some(m) = motion {
            cancel_anim(&m);
        }
        if let Some(d) = dim {
            cancel_anim(&d);
        }
        if let Some(s) = size {
            cancel_anim(&s);
        }
        self.finish_handoff();
        if let Some(rd) = returning_drop {
            let _ = call(&rd, "stop", &[]);
        }
        if let Some(sl) = source_lift {
            let _ = call(&sl, "reset", &[]);
        }

        {
            let mut st = self.state.borrow_mut();
            st.motion = None;
            st.dim = None;
            st.size = None;
            st.start = None;
            st.from_trigger = false;
            st.pressed = None;
            st.closing = false;
            st.close_callback = None;
        }

        if let Some(att) = attached {
            att.stop();
        }
        let style = panel.style();
        let _ = style.remove_property("translate");
        let _ = style.remove_property("scale");
        if let Some(sh) = shade {
            let _ = sh.style().remove_property("opacity");
        }
    }

    fn stop_painting(&self) {
        let (closing, has_drag, motion, dim, source_lift) = {
            let mut st = self.state.borrow_mut();
            if st.closing {
                (true, false, None, None, None)
            } else {
                let has_drag = st.start.as_ref().is_some_and(|s| s.drag);
                let sl = st.source_lift.take();
                let (m, d) = if !has_drag {
                    (st.motion.clone(), st.dim.clone())
                } else {
                    (None, None)
                };
                (false, has_drag, m, d, sl)
            }
        };
        if closing {
            self.complete_close();
            return;
        }
        self.finish_handoff();
        if let Some(sl) = source_lift {
            let _ = call(&sl, "reset", &[]);
        }
        if !has_drag {
            if let Some(m) = motion {
                cancel_anim(&m);
            }
            if let Some(d) = dim {
                cancel_anim(&d);
            }
        }
    }

    fn ensure_settled_cb(&self) -> JsValue {
        let mut st = self.state.borrow_mut();
        if st.settled_cb.is_none() {
            let weak = Rc::downgrade(&self.state);
            st.settled_cb = Some(Closure::wrap(Box::new(move |interrupted: JsValue| {
                let Some(rc) = weak.upgrade() else {
                    return;
                };
                let source_lift = {
                    let mut s = rc.borrow_mut();
                    s.launch = None;
                    if interrupted.is_truthy() {
                        s.clear_contents();
                        s.source_lift.take()
                    } else {
                        None
                    }
                };
                if let Some(sl) = source_lift {
                    let _ = call(&sl, "reset", &[]);
                }
            }) as Box<dyn FnMut(JsValue)>));
        }
        st.settled_cb.as_ref().unwrap().as_ref().clone()
    }

    fn ensure_on_finish_cb(&self) -> JsValue {
        let mut st = self.state.borrow_mut();
        if st.on_finish_cb.is_none() {
            let weak = Rc::downgrade(&self.state);
            st.on_finish_cb = Some(Closure::wrap(Box::new(move || {
                if let Some(rc) = weak.upgrade() {
                    SheetHandle { state: rc }.complete_close();
                }
            }) as Box<dyn FnMut()>));
        }
        st.on_finish_cb.as_ref().unwrap().as_ref().clone()
    }

    fn ensure_plate_cb(&self) -> JsValue {
        let mut st = self.state.borrow_mut();
        if st.plate_cb.is_none() {
            let weak = Rc::downgrade(&self.state);
            st.plate_cb = Some(Closure::wrap(Box::new(move || -> JsValue {
                let Some(rc) = weak.upgrade() else {
                    return JsValue::UNDEFINED;
                };
                let s = rc.borrow();
                s.launch
                    .as_ref()
                    .map(|l| get(l, "plate"))
                    .unwrap_or(JsValue::UNDEFINED)
            }) as Box<dyn FnMut() -> JsValue>));
        }
        st.plate_cb.as_ref().unwrap().as_ref().clone()
    }

    fn ensure_panel_cb(&self) -> JsValue {
        let mut st = self.state.borrow_mut();
        if st.panel_cb.is_none() {
            let panel = st.panel.clone();
            st.panel_cb =
                Some(Closure::wrap(
                    Box::new(move || -> JsValue { JsValue::from(panel.clone()) })
                        as Box<dyn FnMut() -> JsValue>,
                ));
        }
        st.panel_cb.as_ref().unwrap().as_ref().clone()
    }

    fn schedule_suppress_clear(&self) {
        let cb_js = {
            let mut st = self.state.borrow_mut();
            st.suppress_click = true;
            st.clear_suppress_timer();
            if st.suppress_cb.is_none() {
                let weak = Rc::downgrade(&self.state);
                st.suppress_cb = Some(Closure::wrap(Box::new(move || {
                    if let Some(rc) = weak.upgrade() {
                        let mut s = rc.borrow_mut();
                        s.suppress_click = false;
                        s.suppress_timer = None;
                    }
                }) as Box<dyn FnMut()>));
            }
            st.suppress_cb.as_ref().unwrap().as_ref().clone()
        };
        if let Ok(id) = set_timeout(&window(), cb_js.unchecked_ref(), 400) {
            self.state.borrow_mut().suppress_timer = Some(id);
        }
    }

    fn open(&self, source: JsValue, source_ink: JsValue, keyboard: JsValue, lift: JsValue) {
        self.reset();

        let (attached, panel, shade, mark, has_entry_title, from_below) = {
            let st = self.state.borrow();
            (
                st.attached.clone(),
                st.panel.clone(),
                st.shade.clone(),
                st.mark.clone(),
                st.entry_title.is_some(),
                st.attached.is_none() && st.mobile_matches(),
            )
        };
        if let Some(att) = attached.as_ref() {
            att.start();
        }

        let rect = panel.get_bounding_client_rect();
        let compact = toolbar_frame_inner(
            rect.as_ref(),
            &source,
            &JsValue::UNDEFINED,
            &JsValue::UNDEFINED,
        );
        let from_trigger = compact.is_truthy();
        let fold = if from_trigger {
            compact.unchecked_into::<Object>()
        } else if let Some(att) = attached.as_ref() {
            obj_with(&[
                (
                    "translate",
                    JsValue::from_str(if att.above() { "0 18px" } else { "0 -18px" }),
                ),
                ("scale", JsValue::from_str(".92")),
                ("opacity", JsValue::from_f64(0.0)),
            ])
        } else if from_below {
            obj_with(&[
                (
                    "translate",
                    JsValue::from_str(&format!(
                        "0 {}px",
                        (panel.offset_height() as f64 + 2.0).ceil()
                    )),
                ),
                ("scale", JsValue::from_str("1")),
                ("opacity", JsValue::from_f64(1.0)),
            ])
        } else {
            obj_with(&[
                ("translate", JsValue::from_str("0 12px")),
                ("scale", JsValue::from_str(".94")),
                ("opacity", JsValue::from_f64(0.0)),
            ])
        };

        let is_still = {
            let mut st = self.state.borrow_mut();
            st.pressed = if source.is_null() || source.is_undefined() {
                None
            } else {
                Some(source.clone())
            };
            st.from_trigger = from_trigger;
            st.fold = Some(fold.clone());
            st.still()
        };
        if is_still {
            return;
        }
        if from_trigger && has_entry_title && keyboard.is_truthy() {
            return;
        }

        if from_trigger {
            let travel = if attached.is_some() {
                216.0
            } else if lift.is_truthy() {
                298.0
            } else {
                246.0
            };
            let unfold = if attached.is_some() { 340.0 } else { 370.0 };

            let surf = surface();
            let launch_val = if has_entry_title && get(&surf, "launch").is_function() {
                let settled = self.ensure_settled_cb();
                let opts = obj_with(&[
                    ("travel", JsValue::from_f64(travel)),
                    ("unfold", JsValue::from_f64(unfold)),
                    ("lift", lift.clone()),
                    ("settled", settled),
                ]);
                let dialog = closest_js(panel.as_ref(), "dialog");
                let mark_js = mark
                    .as_ref()
                    .map(|m| JsValue::from(m.clone()))
                    .unwrap_or(JsValue::UNDEFINED);
                let result = call(
                    &surf,
                    "launch",
                    &[
                        dialog,
                        JsValue::from(panel.clone()),
                        source.clone(),
                        source_ink,
                        mark_js,
                        opts.into(),
                    ],
                );
                if result.is_truthy() {
                    Some(result)
                } else {
                    None
                }
            } else {
                None
            };

            if let Some(launch) = launch_val {
                let mut st = self.state.borrow_mut();
                st.launch = Some(launch);
                st.source_lift = if lift.is_null() || lift.is_undefined() {
                    None
                } else {
                    Some(lift)
                };
                st.stage_handoff(travel, unfold);
                if let Some(sh) = st.shade.clone() {
                    let kf = arr3(
                        obj_with(&[("opacity", JsValue::from_f64(0.0))]).as_ref(),
                        obj_with(&[
                            ("opacity", JsValue::from_f64(0.30)),
                            ("offset", JsValue::from_f64(travel / (travel + unfold))),
                        ])
                        .as_ref(),
                        obj_with(&[("opacity", JsValue::from_f64(1.0))]).as_ref(),
                    );
                    let timing = obj_with(&[
                        ("duration", JsValue::from_f64(travel + unfold)),
                        ("fill", JsValue::from_str("backwards")),
                        ("easing", JsValue::from_str("ease-out")),
                    ]);
                    st.dim = Some(animate_el(sh.as_ref(), &kf, timing.as_ref()));
                }
                return;
            }

            // A non-icon control can still open this sheet, but has no ink to lift.
            let paper = style_prop(&computed_style(panel.as_ref()), "border-radius");
            let unfolded_base = toolbar_frame_inner(
                rect.as_ref(),
                &source,
                &JsValue::from_f64(0.78),
                &JsValue::from_f64(0.52),
            );
            let kf0 = spread_with(
                fold.as_ref(),
                &[
                    ("opacity", JsValue::from_f64(0.56)),
                    ("easing", JsValue::from_str("cubic-bezier(.3,.27,.46,.75)")),
                ],
            );
            let kf1 = spread_with(
                &unfolded_base,
                &[
                    ("easing", get(&surf, "easing")),
                    ("opacity", JsValue::from_f64(1.0)),
                    ("offset", JsValue::from_f64(0.40)),
                ],
            );
            let kf2 = obj_with(&[
                ("translate", JsValue::from_str("0 0")),
                ("scale", JsValue::from_str("1")),
                ("borderRadius", JsValue::from_str(&paper)),
                ("opacity", JsValue::from_f64(1.0)),
            ]);
            let timing = obj_with(&[
                (
                    "duration",
                    JsValue::from_f64(if attached.is_some() { 320.0 } else { 360.0 }),
                ),
                ("fill", JsValue::from_str("backwards")),
            ]);
            let motion = animate_el(
                panel.as_ref(),
                &arr3(kf0.as_ref(), kf1.as_ref(), kf2.as_ref()),
                timing.as_ref(),
            );
            let mut st = self.state.borrow_mut();
            st.motion = Some(motion);
            if st.entry_title.is_none() {
                st.fade_contents_in();
            }
        } else {
            let kf0 = spread_with(
                fold.as_ref(),
                &[(
                    "easing",
                    JsValue::from_str(if from_below {
                        "cubic-bezier(.23,.72,.27,1)"
                    } else {
                        "cubic-bezier(.22,.77,.24,1)"
                    }),
                )],
            );
            let kf1 = obj_with(&[
                ("translate", JsValue::from_str("0 0")),
                ("scale", JsValue::from_str("1")),
                ("opacity", JsValue::from_f64(1.0)),
            ]);
            let duration = if from_below { 360.0 } else { 264.0 };
            let motion = animate_el(
                panel.as_ref(),
                &arr2(kf0.as_ref(), kf1.as_ref()),
                &JsValue::from_f64(duration),
            );
            self.state.borrow_mut().motion = Some(motion);
        }

        if let Some(sh) = shade {
            let kf = obj_with(&[("opacity", arr2(&0.0.into(), &1.0.into()))]);
            let timing = obj_with(&[
                ("duration", JsValue::from_f64(230.0)),
                ("easing", JsValue::from_str("ease-out")),
            ]);
            self.state.borrow_mut().dim =
                Some(animate_el(sh.as_ref(), kf.as_ref(), timing.as_ref()));
        }
    }

    fn resize(&self, from: JsValue) {
        let mut st = self.state.borrow_mut();
        if !from.is_truthy()
            || st.launch.is_some()
            || st.closing
            || st.start.as_ref().is_some_and(|s| s.drag)
            || st.still()
        {
            return;
        }
        let from_px = from.as_f64().unwrap_or(0.0);
        if let Some(prev) = st.size.take() {
            cancel_anim(&prev);
        }
        let to = st.panel.offset_height() as f64;
        if (from_px - to).abs() < 8.0 {
            return;
        }
        let kf = obj_with(&[(
            "height",
            arr2(
                &JsValue::from_str(&px(from_px)),
                &JsValue::from_str(&px(to)),
            ),
        )]);
        let timing = obj_with(&[
            ("duration", JsValue::from_f64(230.0)),
            ("easing", JsValue::from_str("cubic-bezier(.2,.8,.25,1)")),
        ]);
        st.size = Some(animate_el(st.panel.as_ref(), kf.as_ref(), timing.as_ref()));
    }

    fn complete_close(&self) {
        let done = self.state.borrow_mut().close_callback.take();
        self.reset();
        if let Some(cb) = done {
            let _ = cb.call0(&JsValue::UNDEFINED);
        }
    }

    fn close(&self, done: Option<Function>) {
        let (is_closing, is_still) = {
            let st = self.state.borrow();
            (st.closing, st.still())
        };
        if is_closing {
            return;
        }
        if is_still {
            self.reset();
            if let Some(cb) = done {
                let _ = cb.call0(&JsValue::UNDEFINED);
            }
            return;
        }

        let (
            y,
            current,
            alpha,
            from_trigger,
            pressed,
            source_lift,
            origin,
            motion,
            dim,
            launch,
            attached,
            panel,
            shade,
            mark,
            fold,
            mobile_matches,
            start_direction,
        ) = {
            let mut st = self.state.borrow_mut();
            st.closing = true;
            st.close_callback = done;
            let y = st.start.as_ref().map(|s| s.dy).unwrap_or(0.0);
            let dir = st.start.as_ref().map(|s| s.direction);
            (
                y,
                st.presented(),
                st.shade_opacity(),
                st.from_trigger,
                st.pressed.clone(),
                st.source_lift.clone(),
                st.origin.clone(),
                st.motion.take(),
                st.dim.take(),
                st.launch.clone(),
                st.attached.clone(),
                st.panel.clone(),
                st.shade.clone(),
                st.mark.clone(),
                st.fold.clone(),
                st.mobile_matches(),
                dir,
            )
        };

        let trigger = source_lift
            .as_ref()
            .map(|sl| call(sl, "home", &[]))
            .filter(|v| v.is_truthy())
            .or_else(|| {
                origin
                    .as_ref()
                    .and_then(|f| f.call0(&JsValue::UNDEFINED).ok())
                    .and_then(|v| v.dyn_into::<Element>().ok())
                    .map(|el| el.get_bounding_client_rect().into())
            })
            .unwrap_or(JsValue::UNDEFINED);

        let target = if from_trigger {
            if get(&trigger, "width").is_truthy() {
                trigger
            } else {
                pressed.unwrap_or(JsValue::UNDEFINED)
            }
        } else {
            JsValue::UNDEFINED
        };

        if let Some(m) = motion {
            cancel_anim(&m);
        }
        if let Some(d) = dim {
            cancel_anim(&d);
        }

        if let Some(l) = launch.as_ref() {
            if get(l, "flying").is_truthy() && y == 0.0 {
                let duration = if attached.is_some() { 155.0 } else { 185.0 };
                let retreat_anim =
                    call(l, "retreat", &[target.clone(), JsValue::from_f64(duration)]);
                if let Some(sl) = source_lift.as_ref() {
                    let plate_cb = self.ensure_plate_cb();
                    let _ = call(
                        sl,
                        "restore",
                        &[
                            JsValue::from_f64(duration),
                            closest_js(panel.as_ref(), "dialog"),
                            plate_cb,
                            target,
                        ],
                    );
                }
                let on_finish = self.ensure_on_finish_cb();
                set(&retreat_anim, "onfinish", &on_finish);
                let mut st = self.state.borrow_mut();
                if let Some(sh) = shade.as_ref() {
                    let kf = obj_with(&[("opacity", arr2(&alpha, &0.0.into()))]);
                    let timing = obj_with(&[
                        ("duration", JsValue::from_f64(duration)),
                        ("fill", JsValue::from_str("forwards")),
                    ]);
                    st.dim = Some(animate_el(sh.as_ref(), kf.as_ref(), timing.as_ref()));
                }
                st.motion = Some(retreat_anim);
                return;
            }
        }

        if let Some(l) = self.state.borrow_mut().launch.take() {
            let clip_path = panel
                .style()
                .get_property_value("clip-path")
                .unwrap_or_default();
            set(current.as_ref(), "clipPath", &JsValue::from_str(&clip_path));
            let _ = call(&l, "stop", &[]);
        }

        if let Some(sl) = source_lift.as_ref() {
            if y == 0.0 && get(&target, "width").is_truthy() {
                let surf = surface();
                if get(&surf, "returnDrop").is_function() {
                    let on_finish = self.ensure_on_finish_cb();
                    let mark_js = mark
                        .as_ref()
                        .map(|m| JsValue::from(m.clone()))
                        .unwrap_or(JsValue::UNDEFINED);
                    let rd = call(
                        &surf,
                        "returnDrop",
                        &[
                            closest_js(panel.as_ref(), "dialog"),
                            JsValue::from(panel.clone()),
                            mark_js,
                            target.clone(),
                            get(current.as_ref(), "clipPath"),
                            sl.clone(),
                            on_finish,
                        ],
                    );
                    if rd.is_truthy() {
                        let rd_dur = get(&rd, "duration");
                        let mut st = self.state.borrow_mut();
                        st.returning_drop = Some(rd);
                        st.fade_contents_out(true);
                        if let Some(sh) = shade.as_ref() {
                            let alpha_num = alpha
                                .as_f64()
                                .or_else(|| alpha.as_string().and_then(|s| s.parse::<f64>().ok()))
                                .unwrap_or(1.0);
                            let kf = arr3(
                                obj_with(&[("opacity", alpha.clone())]).as_ref(),
                                obj_with(&[
                                    ("opacity", JsValue::from_f64(alpha_num * 0.55)),
                                    ("offset", JsValue::from_f64(0.48)),
                                ])
                                .as_ref(),
                                obj_with(&[("opacity", JsValue::from_f64(0.0))]).as_ref(),
                            );
                            let timing = obj_with(&[
                                ("duration", rd_dur),
                                ("fill", JsValue::from_str("forwards")),
                                ("easing", JsValue::from_str("ease-out")),
                            ]);
                            st.dim = Some(animate_el(sh.as_ref(), &kf, timing.as_ref()));
                        }
                        return;
                    }
                }
            }
        }

        let end = if get(&target, "width").is_truthy() && (attached.is_none() || y == 0.0) {
            // Re-measure after a resize, keyboard change or search collapse.
            let style = panel.style();
            let _ = style.remove_property("translate");
            let _ = style.remove_property("scale");
            let tf = toolbar_frame_inner(
                panel.get_bounding_client_rect().as_ref(),
                &target,
                &JsValue::UNDEFINED,
                &JsValue::UNDEFINED,
            );
            self.state.borrow_mut().fade_contents_out(false);
            spread_with(&tf, &[("opacity", JsValue::from_f64(0.35))])
        } else if let Some(att) = attached.as_ref() {
            // Continue the grip's swipe away from the card, not back sideways
            // towards the bell. The pressed edge may be above or below the card.
            let direction = start_direction.unwrap_or(if att.above() { 1.0 } else { -1.0 });
            let dist = direction * (y + 18.0).max(32.0);
            obj_with(&[
                (
                    "translate",
                    JsValue::from_str(&format!("0 {}px", js_num_str(dist))),
                ),
                ("scale", JsValue::from_str("1")),
                ("opacity", JsValue::from_f64(0.0)),
            ])
        } else if mobile_matches {
            obj_with(&[
                (
                    "translate",
                    JsValue::from_str(&format!(
                        "0 {}px",
                        (panel.offset_height() as f64 + 4.0).ceil()
                    )),
                ),
                ("scale", JsValue::from_str("1")),
                ("opacity", JsValue::from_f64(1.0)),
            ])
        } else {
            fold.unwrap_or_else(|| {
                obj_with(&[
                    ("translate", JsValue::from_str("0 32px")),
                    ("scale", JsValue::from_str(".95")),
                    ("opacity", JsValue::from_f64(0.0)),
                ])
            })
        };

        if get(current.as_ref(), "clipPath").is_truthy() {
            set(
                end.as_ref(),
                "clipPath",
                &JsValue::from_str("inset(0 round 50%)"),
            );
        }

        let duration = if y != 0.0 {
            let h = panel.offset_height() as f64;
            (232.0 * (1.0 - y / h)).max(105.0)
        } else if attached.is_some() {
            190.0
        } else {
            246.0
        };
        let easing = if source_lift.is_some() && y == 0.0 {
            "cubic-bezier(.38,.1,.28,1)"
        } else {
            "cubic-bezier(.4,0,.74,.56)"
        };
        let options = obj_with(&[
            ("duration", JsValue::from_f64(duration)),
            ("easing", JsValue::from_str(easing)),
            ("fill", JsValue::from_str("forwards")),
        ]);
        let new_motion = animate_el(
            panel.as_ref(),
            &arr2(current.as_ref(), end.as_ref()),
            options.as_ref(),
        );
        if let Some(sl) = source_lift.as_ref() {
            if y != 0.0 {
                let _ = call(sl, "restore", &[JsValue::from_f64(duration)]);
            } else {
                let panel_cb = self.ensure_panel_cb();
                let _ = call(
                    sl,
                    "restore",
                    &[
                        JsValue::from_f64(duration),
                        closest_js(panel.as_ref(), "dialog"),
                        panel_cb,
                    ],
                );
            }
        }
        let on_finish = self.ensure_on_finish_cb();
        set(&new_motion, "onfinish", &on_finish);

        let mut st = self.state.borrow_mut();
        if let Some(sh) = shade.as_ref() {
            let kf = obj_with(&[("opacity", arr2(&alpha, &0.0.into()))]);
            st.dim = Some(animate_el(sh.as_ref(), kf.as_ref(), options.as_ref()));
        }
        st.motion = Some(new_motion);
    }

    fn cancel(&self) {
        let (go_back_target, drag_snapshot) = {
            let mut st = self.state.borrow_mut();
            if st.closing {
                return;
            }
            let Some(start) = st.start.as_ref() else {
                return;
            };
            if start.go_back {
                st.start = None;
                (st.back.clone(), None)
            } else if !start.drag {
                st.start = None;
                (None, None)
            } else {
                let current = st.presented();
                let alpha = st.shade_opacity();
                st.start = None;
                let style = st.panel.style();
                let _ = style.remove_property("translate");
                let _ = style.remove_property("scale");
                if let Some(sh) = st.shade.as_ref() {
                    let _ = sh.style().remove_property("opacity");
                }
                if st.still() {
                    (None, None)
                } else {
                    (
                        None,
                        Some((current, alpha, st.panel.clone(), st.shade.clone())),
                    )
                }
            }
        };

        if let Some(back) = go_back_target {
            let _ = call(&back, "settle", &[JsValue::FALSE]);
            return;
        }
        if let Some((current, alpha, panel, shade)) = drag_snapshot {
            let spring = obj_with(&[
                ("duration", JsValue::from_f64(235.0)),
                ("easing", JsValue::from_str("cubic-bezier(.17,.81,.28,1)")),
            ]);
            let end = obj_with(&[
                ("translate", JsValue::from_str("0 0")),
                ("scale", JsValue::from_str("1")),
                ("opacity", JsValue::from_f64(1.0)),
            ]);
            let m = animate_el(
                panel.as_ref(),
                &arr2(current.as_ref(), end.as_ref()),
                spring.as_ref(),
            );
            let mut st = self.state.borrow_mut();
            st.motion = Some(m);
            if let Some(sh) = shade {
                let kf = obj_with(&[("opacity", arr2(&alpha, &1.0.into()))]);
                st.dim = Some(animate_el(sh.as_ref(), kf.as_ref(), spring.as_ref()));
            }
        }
    }

    fn begin(&self, target: Element, x: f64, y: f64, time: f64) {
        if self.state.borrow().closing || self.is_blocked() || root_zoomed() {
            return;
        }
        if closest_el(
            &target,
            "input,textarea,select,[contenteditable],[data-rclv-select],.rclv-select-popup,[data-avatar-picker]",
        )
        .is_some()
        {
            return;
        }
        let tappable = closest_el(&target, "button,a,label,summary").is_some();
        if self.state.borrow().start.is_some() {
            self.cancel();
        }

        let (handle, direction, vertical_body_ok, can_rightward) = {
            let st = self.state.borrow();
            let handle = st.grip.contains(Some(target.as_ref()));
            // Scrolling the notice list never dismisses it; only the grip owns
            // its vertical dismissal, back towards the edge it opened from.
            let direction = if st.attached.as_ref().is_some_and(|a| !a.above()) {
                -1.0
            } else {
                1.0
            };
            let body = st.attached.is_none()
                && st
                    .scroll
                    .as_ref()
                    .is_some_and(|s| s.contains(Some(target.as_ref())))
                && selection_collapsed();
            let vertical_body_ok = !tappable
                && !handle
                && body
                && st
                    .scroll
                    .as_ref()
                    .is_some_and(|s| s.scroll_top() as f64 <= 1.0)
                && !closest_el(&target, ".content").is_some_and(|c| c.scroll_top() as f64 > 1.0);
            let can_rightward = st.back.is_some() && st.mobile_matches() && (handle || body);
            (handle, direction, vertical_body_ok, can_rightward)
        };

        let vertical = !tappable && (handle || vertical_body_ok);
        let rightward = can_rightward && self.is_can_back();
        if !vertical && !rightward {
            return;
        }
        self.state.borrow_mut().start = Some(DragStart {
            handle,
            vertical,
            direction,
            rightward,
            x,
            y,
            dy: 0.0,
            offset_x: 0.0,
            offset: 0.0,
            height: 0.0,
            drag: false,
            go_back: false,
            samples: vec![(time, 0.0)],
        });
    }

    fn handle_move(&self, ev: &Event, point: Option<(f64, f64)>) {
        if self.state.borrow().start.is_none() || self.state.borrow().closing {
            return;
        }
        let Some((px_val, py_val)) = point else {
            self.cancel();
            return;
        };
        if !ev.cancelable() || self.is_blocked() {
            self.cancel();
            return;
        }

        let timestamp = ev.time_stamp();
        let mut preview_back: Option<(JsValue, f64)> = None;
        let mut need_finish_handoff = false;
        let mut anims_to_cancel: Vec<JsValue> = Vec::new();

        {
            let mut st = self.state.borrow_mut();
            if st.closing {
                return;
            }
            let Some(start) = st.start.as_ref() else {
                return;
            };
            let right = px_val - start.x;
            let dx = right.abs();
            let dy = start.direction * (py_val - start.y);

            if !start.drag {
                if dx < 4.0 && dy.abs() < 4.0 {
                    return;
                }
                if start.go_back || (start.rightward && right >= 14.0 && right > dy.abs() * 1.3) {
                    if let Some(s) = st.start.as_mut() {
                        s.go_back = true;
                    }
                    ev.prevent_default();
                    if let Some(back) = st.back.clone() {
                        preview_back = Some((back, right));
                    }
                } else if !start.vertical {
                    if dy.abs() >= 12.0 && dy.abs() > dx {
                        st.start = None;
                    }
                    return;
                } else if start.handle {
                    // A grip owns the gesture but stays undecided through small
                    // sideways motion. Classify from the net path, not its first step.
                    ev.prevent_default();
                    if dy < 6.0 || dy < dx * 0.9 {
                        return;
                    }
                } else if (dy < -6.0 && -dy > dx) || (dx >= 15.0 && dx > dy.abs() * 1.25) {
                    st.start = None;
                    return;
                } else if dy < 6.0 || dy < dx * 1.3 {
                    return;
                }

                if preview_back.is_none() {
                    let visual = st.presented();
                    let translate_str = get(visual.as_ref(), "translate")
                        .as_string()
                        .unwrap_or_default();
                    let mut parts = translate_str.split(' ');
                    let x_part = parts.next().unwrap_or("");
                    let y_part = parts.next().unwrap_or("");
                    let offset_x = pixels(x_part, st.panel.offset_width() as f64);
                    let offset = pixels(y_part, st.panel.offset_height() as f64);
                    let scale_str = get(visual.as_ref(), "scale")
                        .as_string()
                        .unwrap_or_default();
                    let _ = st.panel.style().set_property("scale", &scale_str);
                    need_finish_handoff = true;
                    if let Some(m) = st.motion.as_ref() {
                        anims_to_cancel.push(m.clone());
                    }
                    if let Some(d) = st.dim.as_ref() {
                        anims_to_cancel.push(d.clone());
                    }
                    if let Some(sz) = st.size.as_ref() {
                        anims_to_cancel.push(sz.clone());
                    }
                    let height = st.panel.offset_height() as f64;
                    if let Some(s) = st.start.as_mut() {
                        s.offset_x = offset_x;
                        s.offset = offset;
                        s.drag = true;
                        s.height = height;
                    }
                }
            }
        }

        if let Some((back, right)) = preview_back {
            let _ = call(&back, "preview", &[JsValue::from_f64(right)]);
            return;
        }
        if need_finish_handoff {
            self.finish_handoff();
        }
        for anim in anims_to_cancel {
            cancel_anim(&anim);
        }

        ev.prevent_default();
        let mut st = self.state.borrow_mut();
        let panel = st.panel.clone();
        let shade = st.shade.clone();
        let Some(start) = st.start.as_mut() else {
            return;
        };
        let dy = start.direction * (py_val - start.y);
        start.dy = dy.max(0.0);
        start.samples.push((timestamp, dy));
        while start.samples.len() > 2 && timestamp - start.samples[1].0 > 100.0 {
            start.samples.remove(0);
        }
        let tx = px(start.offset_x);
        let ty = px(start.offset + start.direction * start.dy);
        let _ = panel
            .style()
            .set_property("translate", &format!("{tx} {ty}"));
        if let Some(sh) = shade {
            let opacity = (1.0 - start.dy / start.height).max(0.12);
            let _ = sh.style().set_property("opacity", &js_num_str(opacity));
        }
    }

    fn release(&self, ev: &Event, is_touch: bool) {
        if self.state.borrow().start.is_none() || self.state.borrow().closing {
            return;
        }
        let (px_val, py_val) = if is_touch {
            if let Some(te) = ev.dyn_ref::<TouchEvent>() {
                if te.touches().length() > 0 {
                    self.cancel();
                    return;
                }
                if let Some(p) = te.changed_touches().get(0) {
                    client_xy(p.as_ref())
                } else {
                    client_xy(ev.as_ref())
                }
            } else {
                client_xy(ev.as_ref())
            }
        } else {
            client_xy(ev.as_ref())
        };

        let timestamp = ev.time_stamp();
        let (go_back_info, drag_info) = {
            let mut st = self.state.borrow_mut();
            let Some(start) = st.start.as_ref() else {
                return;
            };
            let right = px_val - start.x;
            let dx = right.abs();
            let dy = start.direction * (py_val - start.y);
            if start.go_back {
                if ev.cancelable() {
                    ev.prevent_default();
                }
                let mobile_ok = st.mobile_matches();
                let back = st.back.clone();
                st.start = None;
                (Some((back, mobile_ok, right, dy)), None)
            } else if !start.drag {
                (None, Some(None))
            } else {
                if ev.cancelable() {
                    ev.prevent_default();
                }
                let near = start
                    .samples
                    .iter()
                    .find(|&&(t, _)| timestamp - t <= 110.0 && timestamp - t >= 8.0);
                let velocity = near
                    .map(|&(t, y)| (dy - y) / (timestamp - t))
                    .unwrap_or(0.0);
                let travel = if st.attached.is_some() {
                    (start.height * 0.13).clamp(32.0, 50.0)
                } else {
                    (start.height * 0.16).clamp(38.0, 72.0)
                };
                (None, Some(Some((dx, dy, travel, velocity))))
            }
        };

        if let Some((back, mobile_ok, right, dy)) = go_back_info {
            self.schedule_suppress_clear();
            let accepted = !self.is_blocked()
                && mobile_ok
                && !doc_hidden()
                && self.is_can_back()
                && right >= 52.0
                && right >= dy.abs() * 1.3;
            if let Some(b) = back {
                let _ = call(&b, "settle", &[JsValue::from_bool(accepted)]);
            }
            return;
        }

        match drag_info {
            Some(None) | None => self.cancel(),
            Some(Some((dx, dy, travel, velocity))) => {
                if !self.is_blocked()
                    && dy >= dx * 0.88
                    && (dy >= travel || (dy >= 23.0 && velocity >= 0.44))
                {
                    let dismiss = {
                        let mut st = self.state.borrow_mut();
                        if let Some(s) = st.start.as_mut() {
                            s.dy = dy;
                        }
                        st.dismiss.clone()
                    };
                    if let Some(f) = dismiss {
                        let _ = f.call0(&JsValue::UNDEFINED);
                    }
                } else {
                    self.cancel();
                }
            }
        }
    }
}

pub fn create_sheet_motion(
    panel_val: JsValue,
    grip_val: JsValue,
    dismiss_val: JsValue,
    options_val: JsValue,
) -> JsValue {
    let panel = panel_val
        .dyn_into::<HtmlElement>()
        .expect("sheetMotion panel must be HTMLElement");
    let grip = grip_val
        .dyn_into::<Element>()
        .expect("sheetMotion grip must be Element");
    let dismiss = opt_fn(dismiss_val);

    let opts = if options_val.is_null() || options_val.is_undefined() {
        JsValue::UNDEFINED
    } else {
        options_val
    };

    let scroll = opt_el(get(&opts, "scroll"));
    let shade = get(&opts, "shade").dyn_into::<HtmlElement>().ok();
    let origin = opt_fn(get(&opts, "origin"));
    let anchor = opt_el(get(&opts, "anchor"));
    let mark = opt_el(get(&opts, "mark"));
    let entry_title = opt_el(get(&opts, "entryTitle"));
    let mobile_val = get(&opts, "mobile");
    let mobile = if mobile_val.is_undefined() {
        crate::runtime::read("phone")
            .dyn_into::<MediaQueryList>()
            .ok()
    } else {
        mobile_val.dyn_into::<MediaQueryList>().ok()
    };
    let blocked = opt_fn(get(&opts, "blocked"));
    let back_val = get(&opts, "back");
    let back = if back_val.is_null() || back_val.is_undefined() {
        None
    } else {
        Some(back_val)
    };
    let can_back = opt_fn(get(&opts, "canBack"));
    let reduced = reduced_motion_query();
    let attached = anchor.map(|frame| create_anchor(panel.clone(), frame, origin.clone()));

    let state = Rc::new(RefCell::new(SheetState {
        panel: panel.clone(),
        grip: grip.clone(),
        dismiss,
        scroll,
        shade,
        origin,
        mark,
        entry_title: entry_title.clone(),
        mobile,
        blocked,
        back,
        can_back,
        reduced: reduced.clone(),
        attached,
        motion: None,
        dim: None,
        size: None,
        start: None,
        launch: None,
        source_lift: None,
        returning_drop: None,
        closing: false,
        close_callback: None,
        fold: None,
        from_trigger: false,
        pressed: None,
        contents: Vec::new(),
        suppress_click: false,
        suppress_timer: None,
        settled_cb: None,
        on_finish_cb: None,
        plate_cb: None,
        panel_cb: None,
        suppress_cb: None,
    }));

    let handle = SheetHandle { state };

    if entry_title.is_some() {
        let h_key = handle.clone();
        listen_opts(panel.as_ref(), "keydown", true, None, move |ev| {
            // A hardware keyboard (or an assistive technology sending Tab) must
            // see the complete tab order before the default navigation happens.
            let key = get(ev.as_ref(), "key").as_string().unwrap_or_default();
            if key == "Tab" && !h_key.state.borrow().closing {
                h_key.finish_handoff();
            }
        });

        if let Some(ref red) = reduced {
            let h_red = handle.clone();
            let red_check = red.clone();
            listen_opts(red.as_ref(), "change", false, None, move |_| {
                if red_check.matches() {
                    h_red.stop_painting();
                }
            });
        }

        let h_vis = handle.clone();
        listen_opts(
            document().as_ref(),
            "visibilitychange",
            false,
            None,
            move |_| {
                if doc_hidden() {
                    h_vis.stop_painting();
                }
            },
        );
    }

    // Touch handlers on panel.
    {
        let h = handle.clone();
        let panel_ref = panel.clone();
        listen_opts(panel.as_ref(), "touchstart", false, Some(true), move |ev| {
            {
                let mut st = h.state.borrow_mut();
                if st.suppress_click {
                    st.suppress_click = false;
                    st.clear_suppress_timer();
                }
            }
            let Some(te) = ev.dyn_ref::<TouchEvent>() else {
                return;
            };
            if te.touches().length() != 1 {
                h.cancel();
                return;
            }
            let Some(point) = te.touches().get(0) else {
                return;
            };
            let (cx, cy) = client_xy(point.as_ref());
            let target = document().element_from_point(cx as f32, cy as f32);
            if let Some(target) = target {
                if panel_ref.contains(Some(target.as_ref())) {
                    h.begin(target, cx, cy, ev.time_stamp());
                }
            }
        });
    }
    {
        let h = handle.clone();
        listen_opts(panel.as_ref(), "touchmove", false, Some(false), move |ev| {
            let point = ev.dyn_ref::<TouchEvent>().and_then(|te| {
                if te.touches().length() == 1 {
                    te.touches().get(0).map(|t| client_xy(t.as_ref()))
                } else {
                    None
                }
            });
            h.handle_move(&ev, point);
        });
    }
    {
        let h = handle.clone();
        listen_opts(panel.as_ref(), "touchend", false, None, move |ev| {
            h.release(&ev, true);
        });
    }
    {
        let h = handle.clone();
        listen_opts(panel.as_ref(), "touchcancel", false, None, move |_| {
            h.cancel();
        });
    }
    {
        let h = handle.clone();
        listen_opts(panel.as_ref(), "click", true, None, move |ev| {
            let should_suppress = {
                let mut st = h.state.borrow_mut();
                if st.suppress_click {
                    st.suppress_click = false;
                    st.clear_suppress_timer();
                    true
                } else {
                    false
                }
            };
            if should_suppress {
                ev.prevent_default();
                ev.stop_propagation();
            }
        });
    }

    // Pointer handlers on grip.
    {
        let h = handle.clone();
        let grip_ref = grip.clone();
        listen_opts(grip.as_ref(), "pointerdown", false, None, move |ev| {
            let Some(pe) = ev.dyn_ref::<PointerEvent>() else {
                return;
            };
            if pe.pointer_type() == "touch" || pe.button() != 0 || !pe.is_primary() {
                return;
            }
            let Some(target) = ev.target().and_then(|t| t.dyn_into::<Element>().ok()) else {
                return;
            };
            if closest_el(&target, "button,a,label,summary").is_some() {
                return;
            }
            let (cx, cy) = client_xy(ev.as_ref());
            h.begin(target, cx, cy, ev.time_stamp());
            if h.state.borrow().start.is_some() {
                ev.prevent_default();
                if ev.is_trusted() {
                    let _ = grip_ref.set_pointer_capture(pe.pointer_id());
                }
            }
        });
    }
    {
        let h = handle.clone();
        listen_opts(grip.as_ref(), "pointermove", false, None, move |ev| {
            let Some(pe) = ev.dyn_ref::<PointerEvent>() else {
                return;
            };
            if pe.pointer_type() != "touch" {
                h.handle_move(&ev, Some(client_xy(ev.as_ref())));
            }
        });
    }
    {
        let h = handle.clone();
        listen_opts(grip.as_ref(), "pointerup", false, None, move |ev| {
            let Some(pe) = ev.dyn_ref::<PointerEvent>() else {
                return;
            };
            if pe.pointer_type() != "touch" {
                h.release(&ev, false);
            }
        });
    }
    {
        let h = handle.clone();
        listen_opts(
            grip.as_ref(),
            "lostpointercapture",
            false,
            None,
            move |ev| {
                let Some(pe) = ev.dyn_ref::<PointerEvent>() else {
                    return;
                };
                if pe.pointer_type() != "touch" {
                    h.cancel();
                }
            },
        );
    }

    // Build controller object.
    let out = Object::new();

    {
        let h = handle.clone();
        let f = Closure::wrap(Box::new(
            move |source: JsValue, source_ink: JsValue, keyboard: JsValue, lift: JsValue| {
                h.open(source, source_ink, keyboard, lift);
            },
        )
            as Box<dyn FnMut(JsValue, JsValue, JsValue, JsValue)>);
        let js_fn = f.into_js_value();
        set_method(&out, "open", &js_fn);
    }
    {
        let h = handle.clone();
        let f = Closure::wrap(Box::new(move |done: JsValue| {
            h.close(opt_fn(done));
        }) as Box<dyn FnMut(JsValue)>);
        let js_fn = f.into_js_value();
        set_method(&out, "close", &js_fn);
    }
    {
        let h = handle.clone();
        let f = Closure::wrap(Box::new(move |from: JsValue| {
            h.resize(from);
        }) as Box<dyn FnMut(JsValue)>);
        let js_fn = f.into_js_value();
        set_method(&out, "resize", &js_fn);
    }
    {
        let h = handle.clone();
        let f = Closure::wrap(Box::new(move || {
            h.reset();
        }) as Box<dyn FnMut()>);
        let js_fn = f.into_js_value();
        set_method(&out, "reset", &js_fn);
    }
    {
        let h = handle.clone();
        let f = Closure::wrap(Box::new(move || {
            h.finish_handoff();
        }) as Box<dyn FnMut()>);
        let js_fn = f.into_js_value();
        set_method(&out, "finishHandoff", &js_fn);
    }
    {
        let h = handle;
        let f =
            Closure::wrap(Box::new(move || h.state.borrow().closing) as Box<dyn FnMut() -> bool>);
        let js_fn = f.into_js_value();
        set_getter(&out, "closing", js_fn.unchecked_ref());
    }

    out.into()
}
