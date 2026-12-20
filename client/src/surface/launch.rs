use crate::surface::dom_util::{
    animate_el, append_el, call_method, cancel_animation, clone_element_deep, computed_color,
    computed_float, create_html, css_supports, doc_hidden, element_rect, element_valid_rect,
    get_computed_prop, get_prop, is_open_dialog, is_reduced, is_truthy, offset_width,
    performance_now, read_rect, remove_dataset, remove_style_prop, set_dataset, set_fn, set_prop,
    set_style_prop,
};
use crate::surface::liquid::{skin, Liquid};
use crate::surface::math::{
    arc, bend_limit, clamp, flight_fraction, flowering, js_num, lerp, rejoin, Rect,
};
use crate::surface::raf;
use js_sys::{Array, Function, Object};
use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{Element, MediaQueryList};

fn make_frame_obj(transform: &str, opacity: f64) -> Object {
    let o = Object::new();
    set_prop(&o, "transform", &JsValue::from_str(transform));
    set_prop(&o, "opacity", &JsValue::from_f64(opacity));
    o
}

fn make_clip_obj(clip_path: &str) -> Object {
    let o = Object::new();
    set_prop(&o, "clipPath", &JsValue::from_str(clip_path));
    o
}

struct LaunchState {
    layer: Element,
    panel: Element,
    source_node: Element,
    source_box: Rect,
    target: Element,
    plate: Element,
    actor: Element,
    water: Option<Liquid>,
    lift: Option<JsValue>,
    settled: Option<Function>,
    reduced: Option<MediaQueryList>,
    from: [f64; 2],
    base_radius: f64,
    paper_radius: f64,
    started: f64,
    travel: f64,
    unfold: f64,
    duration: f64,
    raf_id: u64,
    reverse: JsValue,
    flying: bool,
    active: bool,
}

impl LaunchState {
    fn unmark(&self) {
        self.plate.remove();
        remove_dataset(&self.source_node, "data-carry-hidden");
        remove_dataset(&self.target, "data-carry-hidden");
    }

    fn stop(&mut self) -> bool {
        if !self.active {
            return false;
        }
        self.active = false;
        raf::cancel(self.raf_id);
        self.raf_id = 0;
        cancel_animation(&self.reverse);
        self.reverse = JsValue::UNDEFINED;
        if let Some(w) = self.water.take() {
            w.remove();
        }
        self.unmark();
        remove_style_prop(&self.panel, "clip-path");
        remove_dataset(&self.panel, "data-surface-launch");
        true
    }

    fn position(&self, bounds: Rect, pt: [f64; 2], radius: f64, width: f64, height: f64) {
        let size = format!("{}px", js_num(radius * 2.0));
        set_style_prop(&self.plate, "width", &size);
        set_style_prop(&self.plate, "height", &size);
        set_style_prop(
            &self.plate,
            "transform",
            &format!(
                "translate({}px,{}px)",
                js_num(pt[0] - bounds.left - radius),
                js_num(pt[1] - bounds.top - radius)
            ),
        );
        set_style_prop(&self.actor, "width", &format!("{}px", js_num(width)));
        set_style_prop(&self.actor, "height", &format!("{}px", js_num(height)));
    }
}

enum PaintOutcome {
    Continue,
    Interrupt,
    Complete,
}

fn paint_launch(state: &Rc<RefCell<LaunchState>>, now: f64) -> bool {
    let outcome = {
        let mut s = state.borrow_mut();
        if !s.active {
            return false;
        }
        let mark = element_valid_rect(&s.target);
        let card = element_valid_rect(&s.panel);
        let (Some(mark), Some(card)) = (mark, card) else {
            return {
                s.stop();
                let lift = s.lift.clone();
                let settled = s.settled.clone();
                drop(s);
                if let Some(l) = &lift {
                    call_method(l, "reset", &[]);
                }
                if let Some(cb) = &settled {
                    let _ = cb.call1(&JsValue::UNDEFINED, &JsValue::from_bool(true));
                }
                false
            };
        };
        if doc_hidden()
            || is_reduced(s.reduced.as_ref())
            || !is_open_dialog(s.layer.as_ref())
            || !s.source_node.is_connected()
        {
            PaintOutcome::Interrupt
        } else {
            let end = mark.center();
            let x = end[0] - card.left;
            let y = end[1] - card.top;
            let radius = s
                .base_radius
                .min(x)
                .min(y)
                .min(card.width - x)
                .min(card.height - y);
            if radius < 8.0 {
                PaintOutcome::Interrupt
            } else {
                let elapsed = now - s.started;
                if elapsed < s.travel {
                    let phase = clamp(elapsed / s.travel, 0.0, 1.0);
                    let dx = end[0] - s.from[0];
                    let dy = end[1] - s.from[1];
                    let length = dx.hypot(dy);
                    let t = flight_fraction(phase, length, s.lift.is_some());
                    let layout = element_rect(&s.layer);
                    let pt = arc(s.from, end, t, bend_limit(length));
                    let bead = lerp(s.base_radius, radius, t);
                    s.position(
                        layout,
                        [pt.x, pt.y],
                        bead,
                        lerp(s.source_box.width, mark.width, t),
                        lerp(s.source_box.height, mark.height, t),
                    );
                    if let Some(lift) = s.lift.clone() {
                        let growth = 1.0 - (1.0 - phase).powf(2.25);
                        let plate = s.plate.clone();
                        let from = s.from;
                        drop(s);
                        call_method(&lift, "shift", &[JsValue::from_f64(growth)]);
                        let bar_val = call_method(&lift, "rect", &[]);
                        let bar_left = get_prop(&bar_val, "left").as_f64().unwrap_or(0.0);
                        let bar_top = get_prop(&bar_val, "top").as_f64().unwrap_or(0.0);
                        let bar_w = get_prop(&bar_val, "width").as_f64().unwrap_or(0.0);
                        let bar_h = get_prop(&bar_val, "height").as_f64().unwrap_or(0.0);
                        let s2 = state.borrow();
                        if !s2.active {
                            return false;
                        }
                        let strain = s2
                            .water
                            .as_ref()
                            .map(|w| {
                                w.draw(
                                    Some(crate::surface::math::LocalRect {
                                        x: bar_left - layout.left,
                                        y: bar_top - layout.top,
                                        w: bar_w,
                                        h: bar_h,
                                    }),
                                    [pt.x - layout.left, pt.y - layout.top],
                                    bead,
                                    Some([from[0] - layout.left, from[1] - layout.top]),
                                    Some(pt.heading),
                                    false,
                                )
                            })
                            .unwrap_or(0.0);
                        skin(Some(&plate), pt.heading, strain);
                    }
                    return true;
                } else {
                    let into = elapsed - s.travel;
                    let ready = flowering(clamp(into / s.unfold, 0.0, 1.0));
                    let first_land = s.flying;
                    if first_land {
                        s.flying = false;
                        let lift = s.lift.clone();
                        if let Some(w) = &s.water {
                            w.hide();
                        }
                        remove_style_prop(&s.plate, "--drop-stretch");
                        set_dataset(&s.panel, "data-surface-launch", "expand");
                        let _ = s.plate.class_list().add_1("surface-launch-landed");
                        set_style_prop(&s.actor, "color", &computed_color(&s.target));
                        if let Some(l) = lift {
                            drop(s);
                            call_method(&l, "shift", &[JsValue::from_f64(1.0)]);
                            s = state.borrow_mut();
                            if !s.active {
                                return false;
                            }
                        }
                    }
                    if s.plate.is_connected() {
                        s.position(element_rect(&s.layer), end, radius, mark.width, mark.height);
                        if into >= 100.0 {
                            s.unmark();
                        }
                    }
                    if elapsed >= s.duration {
                        PaintOutcome::Complete
                    } else {
                        let i0 = (y - radius) * (1.0 - ready);
                        let i1 = (card.width - x - radius) * (1.0 - ready);
                        let i2 = (card.height - y - radius) * (1.0 - ready);
                        let i3 = (x - radius) * (1.0 - ready);
                        let r = lerp(radius, s.paper_radius, ready);
                        set_style_prop(
                            &s.panel,
                            "clip-path",
                            &format!(
                                "inset({}px {}px {}px {}px round {}px)",
                                js_num(i0),
                                js_num(i1),
                                js_num(i2),
                                js_num(i3),
                                js_num(r)
                            ),
                        );
                        PaintOutcome::Continue
                    }
                }
            }
        }
    };

    match outcome {
        PaintOutcome::Continue => true,
        PaintOutcome::Interrupt => {
            let (lift, settled) = {
                let mut s = state.borrow_mut();
                s.stop();
                (s.lift.clone(), s.settled.clone())
            };
            if let Some(l) = &lift {
                call_method(l, "reset", &[]);
            }
            if let Some(cb) = &settled {
                let _ = cb.call1(&JsValue::UNDEFINED, &JsValue::from_bool(true));
            }
            false
        }
        PaintOutcome::Complete => {
            let settled = {
                let mut s = state.borrow_mut();
                s.stop();
                s.settled.clone()
            };
            if let Some(cb) = &settled {
                let _ = cb.call0(&JsValue::UNDEFINED);
            }
            false
        }
    }
}

pub fn launch(
    layer_val: JsValue,
    panel_val: JsValue,
    button_val: JsValue,
    source_val: JsValue,
    target_val: JsValue,
    opts_val: JsValue,
    reduced: Option<MediaQueryList>,
) -> JsValue {
    let Some(layer) = layer_val.dyn_ref::<Element>().cloned() else {
        return JsValue::UNDEFINED;
    };
    let Some(panel) = panel_val.dyn_ref::<Element>().cloned() else {
        return JsValue::UNDEFINED;
    };
    let Some(target) = target_val.dyn_ref::<Element>().cloned() else {
        return JsValue::UNDEFINED;
    };
    let Some(button) = read_rect(&button_val) else {
        return JsValue::UNDEFINED;
    };
    let Some(destination) = element_valid_rect(&target) else {
        return JsValue::UNDEFINED;
    };
    let _ = destination;
    if !is_open_dialog(layer.as_ref())
        || source_val.is_null()
        || source_val.is_undefined()
        || is_reduced(reduced.as_ref())
        || doc_hidden()
        || !css_supports("clip-path", "inset(0 round 1px)")
    {
        return JsValue::UNDEFINED;
    }
    let Some(source_node) = get_prop(&source_val, "node").dyn_into::<Element>().ok() else {
        return JsValue::UNDEFINED;
    };
    let Some(source_box) = read_rect(&get_prop(&source_val, "box")) else {
        return JsValue::UNDEFINED;
    };
    let source_color = get_prop(&source_val, "color")
        .as_string()
        .unwrap_or_default();

    let travel = get_prop(&opts_val, "travel").as_f64().unwrap_or(0.0);
    let unfold = get_prop(&opts_val, "unfold").as_f64().unwrap_or(0.0);
    let settled = get_prop(&opts_val, "settled").dyn_into::<Function>().ok();
    let lift_raw = get_prop(&opts_val, "lift");
    let lift = if is_truthy(&lift_raw) {
        Some(lift_raw)
    } else {
        None
    };

    let (Some(plate), Some(actor)) = (create_html("span"), clone_element_deep(&source_node)) else {
        return JsValue::UNDEFINED;
    };
    let _ = plate.set_attribute("class", "surface-launch");
    let _ = plate.set_attribute("aria-hidden", "true");
    let _ = actor.remove_attribute("id");
    let _ = actor.set_attribute("class", "surface-carry");
    let _ = actor.set_attribute("focusable", "false");
    set_style_prop(&actor, "color", &source_color);
    append_el(&plate, &actor);
    append_el(&layer, &plate);

    let pos = get_computed_prop(&plate, "position");
    let display = get_computed_prop(&plate, "display");
    if pos != "absolute" || display != "grid" {
        plate.remove();
        return JsValue::UNDEFINED;
    }

    let water = lift.as_ref().and_then(|l| {
        let vec = is_truthy(&get_prop(l, "vector"));
        Liquid::new(&layer, vec)
    });
    if let Some(l) = &lift {
        call_method(l, "begin", &[]);
    }
    set_dataset(&source_node, "data-carry-hidden", "");
    set_dataset(&target, "data-carry-hidden", "");

    let from = source_box.center();
    let base_radius = clamp(button.width.min(button.height) / 2.0, 16.0, 21.0);
    let paper_radius = computed_float(&panel, "border-radius");
    let started = performance_now();
    let duration = travel + unfold;

    set_style_prop(&panel, "clip-path", "inset(50% round 50%)");
    set_dataset(&panel, "data-surface-launch", "travel");

    let state = Rc::new(RefCell::new(LaunchState {
        layer,
        panel,
        source_node,
        source_box,
        target,
        plate: plate.clone(),
        actor,
        water,
        lift,
        settled,
        reduced,
        from,
        base_radius,
        paper_radius,
        started,
        travel,
        unfold,
        duration,
        raf_id: 0,
        reverse: JsValue::UNDEFINED,
        flying: true,
        active: true,
    }));

    let keep = paint_launch(&state, started);
    if !state.borrow().active {
        return JsValue::UNDEFINED;
    }
    if keep {
        let st_tick = Rc::clone(&state);
        let id = raf::schedule(Box::new(move |now| paint_launch(&st_tick, now)));
        state.borrow_mut().raf_id = id;
    }

    let obj = Object::new();
    set_prop(&obj, "plate", plate.as_ref());
    {
        let st = Rc::clone(&state);
        let f = Closure::wrap(Box::new(move || {
            st.borrow_mut().stop();
        }) as Box<dyn FnMut()>);
        set_fn(&obj, "stop", &f.into_js_value());
    }
    {
        let st = Rc::clone(&state);
        let f = Closure::wrap(Box::new(move |box_val: JsValue, dur: f64| -> JsValue {
            let mut s = st.borrow_mut();
            raf::cancel(s.raf_id);
            s.raf_id = 0;
            if let Some(w) = &s.water {
                w.hide();
            }
            let target_pt = read_rect(&box_val).map(|b| b.center()).unwrap_or(s.from);
            let bounds = element_rect(&s.layer);
            let radius = offset_width(&s.plate) / 2.0;
            let start_transform = crate::surface::dom_util::get_style_prop(&s.plate, "transform");
            let end_transform = format!(
                "translate({}px,{}px)",
                js_num(target_pt[0] - bounds.left - radius),
                js_num(target_pt[1] - bounds.top - radius)
            );
            let frames = Array::new();
            frames.push(&make_frame_obj(&start_transform, 1.0));
            frames.push(&make_frame_obj(&end_transform, 0.45));
            let opts = Object::new();
            set_prop(&opts, "duration", &JsValue::from_f64(dur));
            set_prop(&opts, "fill", &JsValue::from_str("forwards"));
            set_prop(
                &opts,
                "easing",
                &JsValue::from_str("cubic-bezier(.28,.05,.38,1)"),
            );
            let anim = animate_el(&s.plate, &frames, &opts);
            s.reverse = anim.clone();
            anim
        }) as Box<dyn FnMut(JsValue, f64) -> JsValue>);
        set_fn(&obj, "retreat", &f.into_js_value());
    }
    {
        let st = Rc::clone(&state);
        let getter =
            Closure::wrap(Box::new(move || st.borrow().flying) as Box<dyn FnMut() -> bool>);
        let desc = Object::new();
        set_prop(&desc, "get", &getter.into_js_value());
        set_prop(&desc, "enumerable", &JsValue::from_bool(true));
        set_prop(&desc, "configurable", &JsValue::from_bool(true));
        let _ = Object::define_property(&obj, &JsValue::from_str("flying"), &desc);
    }
    obj.into()
}

struct ReturnDropState {
    layer: Element,
    panel: Element,
    mark: Element,
    plate: Element,
    glyph: Element,
    paper: JsValue,
    source: [f64; 2],
    target: [f64; 2],
    home: Rect,
    radius: f64,
    lift: JsValue,
    water: Option<Liquid>,
    done: Option<Function>,
    raf_id: u64,
    stopped: bool,
    in_onfinish: bool,
    onfinish_cb: Option<Closure<dyn FnMut()>>,
    bead_cb: Option<Closure<dyn FnMut() -> JsValue>>,
    trace_cb: Option<Closure<dyn FnMut(f64) -> JsValue>>,
}

impl ReturnDropState {
    fn stop(&mut self) {
        self.stopped = true;
        set_prop(&self.paper, "onfinish", &JsValue::NULL);
        cancel_animation(&self.paper);
        raf::cancel(self.raf_id);
        self.raf_id = 0;
        self.plate.remove();
        if let Some(water) = self.water.take() {
            water.remove();
        }
        remove_dataset(&self.mark, "data-carry-hidden");
        remove_style_prop(&self.panel, "clip-path");
        if !self.in_onfinish {
            self.onfinish_cb.take();
        }
        self.bead_cb.take();
        self.trace_cb.take();
    }
}

pub fn return_drop(
    layer_val: JsValue,
    panel_val: JsValue,
    mark_val: JsValue,
    home_val: JsValue,
    clip_val: JsValue,
    lift_val: JsValue,
    done_val: JsValue,
) -> JsValue {
    let Some(layer) = layer_val.dyn_ref::<Element>().cloned() else {
        return JsValue::UNDEFINED;
    };
    let Some(panel) = panel_val.dyn_ref::<Element>().cloned() else {
        return JsValue::UNDEFINED;
    };
    let Some(mark) = mark_val.dyn_ref::<Element>().cloned() else {
        return JsValue::UNDEFINED;
    };
    let card = element_rect(&panel);
    let ink = element_valid_rect(&mark);
    let home = read_rect(&home_val);
    let (Some(ink), Some(home)) = (ink, home) else {
        return JsValue::UNDEFINED;
    };
    if !is_open_dialog(layer.as_ref()) || !card.is_valid() {
        return JsValue::UNDEFINED;
    }
    let source = ink.center();
    let target = home.center();
    let x = source[0] - card.left;
    let y = source[1] - card.top;
    let radius = 21.0_f64
        .min(x)
        .min(y)
        .min(card.width - x)
        .min(card.height - y);
    if radius < 10.0 {
        return JsValue::UNDEFINED;
    }

    let (Some(plate), Some(glyph)) = (create_html("span"), clone_element_deep(&mark)) else {
        return JsValue::UNDEFINED;
    };
    let _ = glyph.remove_attribute("id");
    let _ = glyph.set_attribute("class", "surface-carry");
    let _ = glyph.set_attribute("focusable", "false");
    set_style_prop(&glyph, "width", &format!("{}px", js_num(ink.width)));
    set_style_prop(&glyph, "height", &format!("{}px", js_num(ink.height)));
    set_style_prop(&glyph, "color", &computed_color(&mark));
    let _ = plate.set_attribute("class", "surface-launch returning-drop");
    let _ = plate.set_attribute("aria-hidden", "true");
    let size = format!("{}px", js_num(radius * 2.0));
    set_style_prop(&plate, "width", &size);
    set_style_prop(&plate, "height", &size);
    set_style_prop(&plate, "visibility", "hidden");
    append_el(&plate, &glyph);
    append_el(&layer, &plate);

    let fold_time = 148.0;
    let rejoin_time = 392.0;
    let clip_start = if is_truthy(&clip_val) {
        clip_val.as_string().unwrap_or_default()
    } else {
        format!(
            "inset(0 round {})",
            get_computed_prop(&panel, "border-radius")
        )
    };
    let clip_end = format!(
        "inset({}px {}px {}px {}px round {}px)",
        js_num(y - radius),
        js_num(card.width - x - radius),
        js_num(card.height - y - radius),
        js_num(x - radius),
        js_num(radius)
    );
    let frames = Array::new();
    frames.push(&make_clip_obj(&clip_start));
    frames.push(&make_clip_obj(&clip_end));
    let timing = Object::new();
    set_prop(&timing, "duration", &JsValue::from_f64(fold_time));
    set_prop(&timing, "fill", &JsValue::from_str("forwards"));
    set_prop(
        &timing,
        "easing",
        &JsValue::from_str("cubic-bezier(.4,.05,.45,1)"),
    );
    let paper = animate_el(&panel, &frames, &timing);
    let done = done_val.dyn_into::<Function>().ok();

    // A standalone button has no toolbar lift to paint the connecting bridge.
    let water = if lift_val.is_truthy() {
        None
    } else {
        Liquid::new(&layer, true)
    };
    let state = Rc::new(RefCell::new(ReturnDropState {
        water,
        layer,
        panel,
        mark,
        plate,
        glyph,
        paper: paper.clone(),
        source,
        target,
        home,
        radius,
        lift: lift_val,
        done,
        raf_id: 0,
        stopped: false,
        in_onfinish: false,
        onfinish_cb: None,
        bead_cb: None,
        trace_cb: None,
    }));

    let st_finish = Rc::clone(&state);
    let onfinish = Closure::wrap(Box::new(move || {
        let (panel, paper, mark, plate, layer, source, target, home, radius, lift) = {
            let mut s = st_finish.borrow_mut();
            if s.stopped {
                return;
            }
            s.in_onfinish = true;
            set_prop(&s.paper, "onfinish", &JsValue::NULL);
            (
                s.panel.clone(),
                s.paper.clone(),
                s.mark.clone(),
                s.plate.clone(),
                s.layer.clone(),
                s.source,
                s.target,
                s.home,
                s.radius,
                s.lift.clone(),
            )
        };
        set_style_prop(&panel, "clip-path", "inset(50% round 50%)");
        cancel_animation(&paper);
        set_dataset(&mark, "data-carry-hidden", "");
        set_style_prop(&plate, "visibility", "visible");

        let started = performance_now();
        let length = (target[0] - source[0]).hypot(target[1] - source[1]);
        let rise = bend_limit(length);

        let plate_for_bead = plate.clone();
        let bead_cb = Closure::wrap(
            Box::new(move || plate_for_bead.clone().into()) as Box<dyn FnMut() -> JsValue>
        );
        let position = move |phase: f64| {
            let step = rejoin(phase);
            let mut pt = arc(
                target,
                source,
                flight_fraction(1.0 - step.approach, length, true),
                rise,
            );
            pt.y += step.dip;
            pt
        };
        let trace_cb = Closure::wrap(Box::new(move |phase: f64| -> JsValue {
            let pt = position(phase);
            let o = Object::new();
            set_prop(&o, "x", &JsValue::from_f64(pt.x));
            set_prop(&o, "y", &JsValue::from_f64(pt.y));
            let h = Array::new();
            h.push(&JsValue::from_f64(pt.heading[0]));
            h.push(&JsValue::from_f64(pt.heading[1]));
            set_prop(&o, "heading", h.as_ref());
            o.into()
        }) as Box<dyn FnMut(f64) -> JsValue>);

        let bead_js = bead_cb.as_ref().unchecked_ref::<Function>().clone();
        let trace_js = trace_cb.as_ref().unchecked_ref::<Function>().clone();
        {
            let mut s = st_finish.borrow_mut();
            s.bead_cb = Some(bead_cb);
            s.trace_cb = Some(trace_cb);
        }

        let move_tick = {
            let st_m = Rc::clone(&st_finish);
            move |now: f64| -> bool {
                let (stopped, layer_el, plate_el, glyph_el, lift_obj, done_cb) = {
                    let s = st_m.borrow();
                    (
                        s.stopped,
                        s.layer.clone(),
                        s.plate.clone(),
                        s.glyph.clone(),
                        s.lift.clone(),
                        s.done.clone(),
                    )
                };
                if stopped {
                    return false;
                }
                let phase = clamp((now - started) / rejoin_time, 0.0, 1.0);
                let bounds = element_rect(&layer_el);
                let pt = position(phase);
                set_style_prop(
                    &plate_el,
                    "transform",
                    &format!(
                        "translate({}px,{}px)",
                        js_num(pt.x - bounds.left - radius),
                        js_num(pt.y - bounds.top - radius)
                    ),
                );
                if let Some(water) = &st_m.borrow().water {
                    let strain = water.draw(
                        Some(crate::surface::math::LocalRect {
                            x: home.left - bounds.left,
                            y: home.top - bounds.top,
                            w: home.width,
                            h: home.height,
                        }),
                        [pt.x - bounds.left, pt.y - bounds.top],
                        radius,
                        Some([target[0] - bounds.left, target[1] - bounds.top]),
                        Some(pt.heading),
                        true,
                    );
                    skin(Some(&plate_el), pt.heading, strain);
                }
                if phase > 0.84 {
                    let ink_val = call_method(&lift_obj, "ink", &[]);
                    if let Some(color) = ink_val.as_string() {
                        set_style_prop(&glyph_el, "color", &color);
                    }
                }
                if phase == 1.0 {
                    if let Some(cb) = done_cb {
                        let _ = cb.call0(&JsValue::UNDEFINED);
                    }
                    false
                } else {
                    true
                }
            }
        };

        let move_fn = move_tick;
        let keep = move_fn(started);
        if keep {
            let id = raf::schedule(Box::new(move_fn));
            st_finish.borrow_mut().raf_id = id;
        }
        call_method(
            &lift,
            "restore",
            &[
                JsValue::from_f64(rejoin_time),
                layer.into(),
                bead_js.into(),
                crate::surface::dom_util::rect_to_js(home),
                trace_js.into(),
            ],
        );
        st_finish.borrow_mut().in_onfinish = false;
    }) as Box<dyn FnMut()>);

    set_prop(&paper, "onfinish", onfinish.as_ref());
    state.borrow_mut().onfinish_cb = Some(onfinish);

    let obj = Object::new();
    {
        let st = Rc::clone(&state);
        let f = Closure::wrap(Box::new(move || {
            st.borrow_mut().stop();
        }) as Box<dyn FnMut()>);
        set_fn(&obj, "stop", &f.into_js_value());
    }
    set_prop(
        &obj,
        "duration",
        &JsValue::from_f64(fold_time + rejoin_time),
    );
    obj.into()
}
