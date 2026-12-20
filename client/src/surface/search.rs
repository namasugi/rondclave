use crate::surface::dom_util::{
    append_el, clone_element_deep, computed_color, computed_float, create_html, doc_hidden,
    document, element_rect, get_computed_prop, is_reduced, performance_now, rect_to_js,
    remove_dataset, remove_style_prop, set_dataset, set_fn, set_style_prop, toggle_attr,
    ListenerGuard,
};
use crate::surface::liquid::{directional, skin, Liquid};
use crate::surface::math::{clamp, js_num, lerp, rejoin, smooth, unit, LocalRect};
use crate::surface::raf;
use js_sys::{Array, Function, Object};
use std::cell::RefCell;
use std::f64::consts::PI;
use std::rc::Rc;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{Element, Event, EventTarget, MediaQueryList};

#[derive(Clone)]
struct Measure {
    paper: LocalRect,
    ink: LocalRect,
    buttons: Vec<LocalRect>,
    input: LocalRect,
    color: String,
}

#[derive(Clone, Copy)]
enum StageKey {
    Flight,
    Spread,
}

impl StageKey {
    fn as_str(self) -> &'static str {
        match self {
            StageKey::Flight => "flight",
            StageKey::Spread => "spread",
        }
    }
}

struct Stage {
    key: StageKey,
    start: f64,
    end: f64,
    duration: f64,
    at: f64,
    initial_shrink: f64,
    initial_dip: f64,
}

struct SearchRun {
    closed: Measure,
    open: Measure,
    width: i32,
    actors: [Element; 3],
    glyph: Element,
    slot: f64,
    water: Option<Liquid>,
    flight: f64,
    shrink: f64,
    dip: f64,
    spread: f64,
    opening: bool,
    stages: Vec<Stage>,
}

impl SearchRun {
    fn set_stage_val(&mut self, key: StageKey, val: f64) {
        match key {
            StageKey::Flight => self.flight = val,
            StageKey::Spread => self.spread = val,
        }
    }

    fn get_stage_val(&self, key: StageKey) -> f64 {
        match key {
            StageKey::Flight => self.flight,
            StageKey::Spread => self.spread,
        }
    }
}

struct SearchState {
    toolbar: Element,
    tray: Element,
    foot: Element,
    mark: Element,
    controls: Vec<Element>,
    actions: Vec<Element>,
    reduced: Option<MediaQueryList>,
    run: Option<SearchRun>,
    raf_id: u64,
    _listeners: Vec<ListenerGuard>,
}

fn shape(node: &Element, x: f64, y: f64, w: f64, h: f64) {
    set_style_prop(
        node,
        "transform",
        &format!("translate({}px,{}px)", js_num(x), js_num(y)),
    );
    set_style_prop(node, "width", &format!("{}px", js_num(w)));
    set_style_prop(node, "height", &format!("{}px", js_num(h)));
}

impl SearchState {
    fn measure(&self, stable_ink: bool) -> Measure {
        let bounds = element_rect(&self.foot);
        let rect = |node: &Element| {
            let r = element_rect(node);
            LocalRect {
                x: r.left - bounds.left,
                y: r.top - bounds.top,
                w: r.width,
                h: r.height,
            }
        };
        let mut ink = rect(&self.mark);
        let color = computed_color(&self.mark);
        if stable_ink {
            let sw = computed_float(&self.mark, "width");
            let sh = computed_float(&self.mark, "height");
            let w = if sw != 0.0 && !sw.is_nan() { sw } else { ink.w };
            let h = if sh != 0.0 && !sh.is_nan() { sh } else { ink.h };
            ink = LocalRect {
                x: ink.x + (ink.w - w) / 2.0,
                y: ink.y + (ink.h - h) / 2.0,
                w,
                h,
            };
        }
        Measure {
            paper: rect(&self.toolbar),
            ink,
            buttons: self.controls.iter().map(rect).collect(),
            input: rect(&self.tray),
            color,
        }
    }

    fn finish(&mut self) {
        raf::cancel(self.raf_id);
        self.raf_id = 0;
        let Some(run) = self.run.take() else { return };
        for actor in &run.actors {
            actor.remove();
        }
        if let Some(w) = run.water {
            w.remove();
        }
        for control in &self.controls {
            remove_style_prop(control, "translate");
        }
        remove_dataset(&self.mark, "data-carry-hidden");
        remove_style_prop(&self.toolbar, "--search-reveal");
        remove_style_prop(&self.toolbar, "--search-clip-right");
        remove_dataset(&self.toolbar, "data-search-motion");
        remove_dataset(&self.toolbar, "data-search-ready");
    }

    fn along(&mut self, opening: bool, mut now: f64) {
        let Some(run) = self.run.as_mut() else { return };
        let targets: [(StageKey, f64, f64); 2] = if opening {
            [
                (StageKey::Flight, 1.0, 216.0),
                (StageKey::Spread, 1.0, 330.0),
            ]
        } else {
            [
                (StageKey::Spread, 0.0, 235.0),
                (StageKey::Flight, 0.0, 344.0),
            ]
        };
        let mut stages = Vec::new();
        for (key, end, time) in targets {
            let start = run.get_stage_val(key);
            let distance = (end - start).abs();
            if distance < 0.001 {
                run.set_stage_val(key, end);
                continue;
            }
            let duration = 60.0_f64.max(time * distance);
            stages.push(Stage {
                key,
                start,
                end,
                duration,
                at: now,
                initial_shrink: run.shrink,
                initial_dip: run.dip,
            });
            now += duration;
        }
        run.opening = opening;
        run.stages = stages;
    }

    fn paint(&mut self, now: f64) -> bool {
        let Some(run) = self.run.as_mut() else {
            return false;
        };
        if doc_hidden()
            || is_reduced(self.reduced.as_ref())
            || !self.foot.is_connected()
            || self.foot.client_height() == 0
            || self.foot.client_width() != run.width
        {
            self.finish();
            return false;
        }

        while let Some(first) = run.stages.first() {
            if now >= first.at + first.duration {
                let s = run.stages.remove(0);
                run.set_stage_val(s.key, s.end);
            } else {
                break;
            }
        }
        let Some(stage) = run.stages.first() else {
            self.finish();
            return false;
        };
        let stage_key = stage.key;
        let t = clamp((now - stage.at) / stage.duration, 0.0, 1.0);
        let mut travel = t;
        if matches!(stage_key, StageKey::Flight) {
            if run.opening {
                let u = smooth(0.0, 1.0, t);
                run.shrink = lerp(stage.initial_shrink, 1.0, u);
                run.dip = stage.initial_dip * (1.0 - u);
            } else {
                let step = rejoin(t);
                travel = step.approach;
                run.shrink = stage.initial_shrink * (1.0 - step.width);
                run.dip = stage.initial_dip * (1.0 - travel) + step.dip * stage.start;
            }
        } else {
            run.shrink = 1.0;
            run.dip = 0.0;
        }
        let val = lerp(stage.start, stage.end, smooth(0.0, 1.0, travel));
        run.set_stage_val(stage_key, val);

        let flight = run.flight;
        let spread = run.spread;
        let opening = run.opening;
        let [stock_x, stock_y] = run.closed.ink.center();
        let [land_x, land_y] = run.open.ink.center();
        let lift = 8.0_f64.min((land_x - stock_x).abs() * 0.16);
        let dx = land_x - stock_x;
        let dy = land_y - stock_y;
        let ink_x = stock_x + dx * flight;
        let ink_y = stock_y + dy * flight;
        let climb = (PI * flight).sin() * lift - run.dip;
        let heading = unit(dx, dy - PI * (PI * flight).cos() * lift);
        let size = 40.0;
        let radius = size / 2.0;

        let base = &run.actors[0];
        let paper = &run.actors[1];
        let plate = &run.actors[2];

        shape(plate, ink_x - radius, ink_y - climb - radius, size, size);
        set_style_prop(
            &run.glyph,
            "width",
            &format!(
                "{}px",
                js_num(lerp(run.closed.ink.w, run.open.ink.w, flight))
            ),
        );
        set_style_prop(
            &run.glyph,
            "height",
            &format!(
                "{}px",
                js_num(lerp(run.closed.ink.h, run.open.ink.h, flight))
            ),
        );
        let landed = flight == 1.0;
        let _ = plate
            .class_list()
            .toggle_with_force("surface-launch-landed", landed);
        set_style_prop(
            &run.glyph,
            "color",
            if landed {
                &run.open.color
            } else {
                &run.closed.color
            },
        );
        set_style_prop(
            plate,
            "--search-round-fill",
            &js_num(1.0 - 1.0_f64.min(spread * 7.0)).to_string(),
        );
        set_dataset(&self.toolbar, "data-search-motion", stage_key.as_str());

        let origin = run.closed.paper;
        let destination = run.open.paper;
        let shrink = run.slot * run.shrink;
        let remaining = LocalRect {
            x: origin.x + shrink / 2.0,
            y: origin.y,
            w: origin.w - shrink,
            h: origin.h,
        };
        shape(base, remaining.x, remaining.y, remaining.w, remaining.h);
        set_style_prop(
            base,
            "opacity",
            &js_num(1.0 - 1.0_f64.min(spread * 5.0)).to_string(),
        );
        if landed {
            if let Some(w) = &run.water {
                w.hide();
            }
        }
        let stretch = if landed {
            0.0
        } else {
            run.water
                .as_ref()
                .map(|w| {
                    w.draw(
                        Some(remaining),
                        [ink_x, ink_y - climb],
                        radius,
                        Some([stock_x, stock_y]),
                        Some(heading),
                        !opening,
                    )
                })
                .unwrap_or(0.0)
        };
        skin(Some(plate), heading, stretch);
        shape(
            paper,
            lerp(land_x - radius, destination.x, spread),
            lerp(land_y - radius, destination.y, spread),
            lerp(size, destination.w, spread),
            lerp(size, destination.h, spread),
        );
        set_style_prop(
            paper,
            "border-radius",
            &format!("{}px", js_num(lerp(radius, 13.0, spread))),
        );
        set_style_prop(paper, "opacity", if landed { "1" } else { "0" });

        let current = if opening { &run.open } else { &run.closed };
        for (i, button) in self.controls.iter().enumerate() {
            let actual = current.buttons[i].center();
            let mut from = run.closed.buttons[i].center();
            let to = run.open.buttons[i].center();
            if i != 0 {
                from[0] -= shrink / 2.0;
            }
            let frac = if i != 0 { spread } else { flight };
            let px = lerp(from[0], to[0], frac);
            let py = lerp(from[1], to[1], frac);
            let climb_i = if i != 0 { 0.0 } else { climb };
            set_style_prop(
                button,
                "translate",
                &format!(
                    "{}px {}px",
                    js_num(px - actual[0]),
                    js_num(py - actual[1] - climb_i)
                ),
            );
        }
        let ink_reveal = if opening {
            clamp((spread - 0.26) / 0.4, 0.0, 1.0)
        } else {
            0.0
        };
        set_style_prop(
            &self.toolbar,
            "--search-reveal",
            &js_num(ink_reveal).to_string(),
        );
        let clip_right = 0.0_f64.max(
            run.open.input.w
                - (land_x + radius + (destination.x + destination.w - land_x - radius) * spread
                    - run.open.input.x),
        );
        set_style_prop(
            &self.toolbar,
            "--search-clip-right",
            &format!("{}px", js_num(clip_right)),
        );
        toggle_attr(&self.toolbar, "data-search-ready", ink_reveal > 0.55);
        true
    }
}

pub fn search(
    toolbar_val: JsValue,
    tray_val: JsValue,
    trigger_val: JsValue,
    actions_val: JsValue,
    reduced: Option<MediaQueryList>,
) -> JsValue {
    let Some(toolbar) = toolbar_val.dyn_ref::<Element>().cloned() else {
        return JsValue::UNDEFINED;
    };
    let Some(tray) = tray_val.dyn_ref::<Element>().cloned() else {
        return JsValue::UNDEFINED;
    };
    let Some(trigger) = trigger_val.dyn_ref::<Element>().cloned() else {
        return JsValue::UNDEFINED;
    };
    let Some(foot) = toolbar.parent_element() else {
        return JsValue::UNDEFINED;
    };
    let Some(mark) = trigger.query_selector(".icon").ok().flatten() else {
        return JsValue::UNDEFINED;
    };
    let actions: Vec<Element> = Array::from(&actions_val)
        .iter()
        .filter_map(|v| v.dyn_into::<Element>().ok())
        .collect();
    let mut controls = Vec::with_capacity(1 + actions.len());
    controls.push(trigger);
    controls.extend(actions.iter().cloned());

    let state = Rc::new(RefCell::new(SearchState {
        toolbar,
        tray,
        foot,
        mark,
        controls,
        actions,
        reduced: reduced.clone(),
        run: None,
        raf_id: 0,
        _listeners: Vec::new(),
    }));

    let mut listeners = Vec::new();
    if let Some(mql) = reduced {
        let weak = Rc::downgrade(&state);
        let mql_check = mql.clone();
        let target: EventTarget = mql.unchecked_into();
        listeners.push(ListenerGuard::attach(
            target,
            "change",
            move |_ev: Event| {
                if mql_check.matches() {
                    if let Some(st) = weak.upgrade() {
                        st.borrow_mut().finish();
                    }
                }
            },
        ));
    }
    if let Some(doc) = document() {
        let weak = Rc::downgrade(&state);
        let target: EventTarget = doc.unchecked_into();
        listeners.push(ListenerGuard::attach(
            target,
            "visibilitychange",
            move |_ev: Event| {
                if doc_hidden() {
                    if let Some(st) = weak.upgrade() {
                        st.borrow_mut().finish();
                    }
                }
            },
        ));
    }
    state.borrow_mut()._listeners = listeners;

    let obj = Object::new();
    {
        let st = Rc::clone(&state);
        let f = Closure::wrap(Box::new(move |opening: bool, apply_val: JsValue| {
            let apply = apply_val.dyn_into::<Function>().ok();
            let call_apply = || {
                if let Some(a) = &apply {
                    let _ = a.call0(&JsValue::UNDEFINED);
                }
            };

            let (width, toolbar_el, reduced_ref, has_run, run_width_matches) = {
                let s = st.borrow();
                let w = s.foot.client_width();
                let has_run = s.run.is_some();
                let rw_match = s.run.as_ref().map(|r| r.width == w).unwrap_or(false);
                (w, s.toolbar.clone(), s.reduced.clone(), has_run, rw_match)
            };
            if width == 0
                || doc_hidden()
                || is_reduced(reduced_ref.as_ref())
                || get_computed_prop(&toolbar_el, "--search-lift").trim() != "1"
            {
                st.borrow_mut().finish();
                call_apply();
                return;
            }
            if has_run && !run_width_matches {
                st.borrow_mut().finish();
            }
            let still_has_run = st.borrow().run.is_some();
            if still_has_run {
                let id = {
                    let mut s = st.borrow_mut();
                    let old = s.raf_id;
                    s.raf_id = 0;
                    old
                };
                raf::cancel(id);
                call_apply();
            } else {
                let before = st.borrow().measure(false);
                set_dataset(&toolbar_el, "data-search-motion", "prep");
                call_apply();
                let after = st.borrow().measure(true);
                let (closed, open) = if opening {
                    (before.clone(), after)
                } else {
                    (after, before.clone())
                };
                if !(open.paper.w > closed.paper.w + 12.0 && closed.ink.w > 0.0 && open.ink.w > 0.0)
                {
                    remove_dataset(&toolbar_el, "data-search-motion");
                    return;
                }
                let (Some(a0), Some(a1), Some(a2)) = (
                    create_html("span"),
                    create_html("span"),
                    create_html("span"),
                ) else {
                    remove_dataset(&toolbar_el, "data-search-motion");
                    return;
                };
                let _ = a0.set_attribute("class", "search-paper");
                let _ = a0.set_attribute("aria-hidden", "true");
                let _ = a1.set_attribute("class", "search-paper");
                let _ = a1.set_attribute("aria-hidden", "true");
                let _ = a2.set_attribute("class", "surface-launch search-round");
                let _ = a2.set_attribute("aria-hidden", "true");

                let mut s = st.borrow_mut();
                let Some(glyph) = clone_element_deep(&s.mark) else {
                    remove_dataset(&toolbar_el, "data-search-motion");
                    return;
                };
                let _ = glyph.set_attribute("class", "surface-carry");
                let _ = glyph.set_attribute("focusable", "false");
                set_style_prop(&glyph, "color", &before.color);
                append_el(&a2, &glyph);
                append_el(&s.foot, &a0);
                append_el(&s.foot, &a1);
                append_el(&s.foot, &a2);
                set_dataset(&s.mark, "data-carry-hidden", "");

                let drops = get_computed_prop(&s.toolbar, "--toolbar-drop").trim() == "1";
                let gap = s
                    .actions
                    .first()
                    .map(|el| computed_float(el, "margin-inline-start"))
                    .unwrap_or(0.0);
                let slot = if drops {
                    closed.buttons[0].w + gap
                } else {
                    0.0
                };
                let water = if drops {
                    Liquid::new(&s.foot, directional(&s.toolbar))
                } else {
                    None
                };
                s.run = Some(SearchRun {
                    closed,
                    open,
                    width,
                    actors: [a0, a1, a2],
                    glyph,
                    slot,
                    water,
                    flight: if opening { 0.0 } else { 1.0 },
                    shrink: if opening { 0.0 } else { 1.0 },
                    dip: 0.0,
                    spread: if opening { 0.0 } else { 1.0 },
                    opening,
                    stages: Vec::new(),
                });
            }

            let now = performance_now();
            let keep = {
                let mut s = st.borrow_mut();
                s.along(opening, now);
                s.paint(now)
            };
            if keep {
                let st_tick = Rc::clone(&st);
                let id = raf::schedule(Box::new(move |n| st_tick.borrow_mut().paint(n)));
                st.borrow_mut().raf_id = id;
            }
        }) as Box<dyn FnMut(bool, JsValue)>);
        set_fn(&obj, "move", &f.into_js_value());
    }
    {
        let st = Rc::clone(&state);
        let f = Closure::wrap(Box::new(move || st.borrow_mut().finish()) as Box<dyn FnMut()>);
        set_fn(&obj, "finish", &f.into_js_value());
    }
    {
        let st = Rc::clone(&state);
        let f = Closure::wrap(Box::new(move || -> JsValue {
            let s = st.borrow();
            let Some(run) = &s.run else {
                return JsValue::UNDEFINED;
            };
            let idx = if run.spread < 0.22 { 0 } else { 1 };
            rect_to_js(element_rect(&run.actors[idx]))
        }) as Box<dyn FnMut() -> JsValue>);
        set_fn(&obj, "footprint", &f.into_js_value());
    }
    obj.into()
}
