use crate::surface::dom_util::{
    computed_color, computed_float, element_rect, get_computed_prop, get_prop, offset_width,
    performance_now, read_rect, rect_to_js, remove_dataset, remove_style_prop, set_dataset, set_fn,
    set_prop, set_style_prop,
};
use crate::surface::liquid::{directional, skin, Liquid};
use crate::surface::math::{clamp, js_num, lerp, rejoin, unit, LocalRect};
use crate::surface::raf;
use js_sys::{Function, Object};
use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::Element;

struct RestoreParams {
    started: f64,
    duration: f64,
    before: ShownState,
    layer: Option<Element>,
    bead: Option<Function>,
    anchor: Option<crate::surface::math::Rect>,
    motion: Option<Function>,
}

#[derive(Clone)]
struct ShownState {
    w: f64,
    button: f64,
    gap: f64,
    offsets: Vec<f64>,
}

struct LiftState {
    toolbar: Element,
    trigger: Element,
    others: Vec<Element>,
    width: f64,
    margin: f64,
    from_width: f64,
    vector: bool,
    initial: Vec<f64>,
    shown: Option<ShownState>,
    start: Option<Vec<f64>>,
    resting: Option<f64>,
    raf_id: u64,
    back_water: Option<Liquid>,
}

impl LiftState {
    fn natural(&self) -> &'static str {
        if self
            .toolbar
            .closest("[data-searching]")
            .ok()
            .flatten()
            .is_some()
        {
            "100%"
        } else {
            "164px"
        }
    }

    fn place(&mut self, w: f64, button: f64, gap: f64, offsets: Vec<f64>) {
        set_style_prop(&self.toolbar, "--source-width", &format!("{}px", js_num(w)));
        set_style_prop(
            &self.trigger,
            "--source-button-width",
            &format!("{}px", js_num(button)),
        );
        set_style_prop(&self.trigger, "--source-gap", &format!("{}px", js_num(gap)));
        for (node, off) in self.others.iter().zip(offsets.iter()) {
            set_style_prop(node, "translate", &format!("{}px", js_num(*off)));
        }
        self.shown = Some(ShownState {
            w,
            button,
            gap,
            offsets,
        });
    }

    fn reset(&mut self) {
        raf::cancel(self.raf_id);
        self.raf_id = 0;
        if let Some(w) = self.back_water.take() {
            w.remove();
        }
        if self.shown.is_some() {
            set_style_prop(&self.toolbar, "--source-width", self.natural());
            set_style_prop(
                &self.trigger,
                "--source-button-width",
                &format!("{}px", js_num(self.width)),
            );
            set_style_prop(
                &self.trigger,
                "--source-gap",
                &format!("{}px", js_num(self.margin)),
            );
            let _ = self.toolbar.get_bounding_client_rect();
        }
        remove_dataset(&self.toolbar, "data-toolbar-lift");
        remove_dataset(&self.trigger, "data-toolbar-lifted");
        remove_style_prop(&self.toolbar, "--source-width");
        remove_style_prop(&self.trigger, "--source-button-width");
        remove_style_prop(&self.trigger, "--source-gap");
        for node in &self.others {
            remove_style_prop(node, "translate");
        }
        self.resting = None;
        self.shown = None;
        self.start = None;
    }

    fn begin(&mut self) {
        set_dataset(&self.toolbar, "data-toolbar-lift", "");
        set_dataset(&self.trigger, "data-toolbar-lifted", "");
        set_style_prop(&self.toolbar, "--source-width", self.natural());
        set_style_prop(
            &self.trigger,
            "--source-button-width",
            &format!("{}px", js_num(self.width)),
        );
        set_style_prop(
            &self.trigger,
            "--source-gap",
            &format!("{}px", js_num(self.margin)),
        );
        self.resting = Some(element_rect(&self.toolbar).width);
        let zeros = vec![0.0; self.others.len()];
        self.place(self.from_width, self.width, self.margin, zeros);
        let start: Vec<f64> = self
            .others
            .iter()
            .zip(self.initial.iter())
            .map(|(node, init_left)| init_left - element_rect(node).left)
            .collect();
        self.start = Some(start.clone());
        self.place(self.from_width, self.width, self.margin, start);
    }

    fn shift(&mut self, growth: f64) {
        let (Some(_), Some(resting), Some(start)) = (&self.shown, self.resting, &self.start) else {
            return;
        };
        let offsets: Vec<f64> = start.iter().map(|v| v * (1.0 - growth)).collect();
        self.place(
            lerp(self.from_width, resting - self.width - self.margin, growth),
            self.width * (1.0 - growth),
            self.margin * (1.0 - growth),
            offsets,
        );
    }

    fn home(&mut self) -> JsValue {
        if self.shown.is_none() {
            return rect_to_js(element_rect(&self.trigger));
        }
        let old = self.shown.clone().unwrap();
        set_style_prop(&self.toolbar, "--source-width", self.natural());
        set_style_prop(
            &self.trigger,
            "--source-button-width",
            &format!("{}px", js_num(self.width)),
        );
        set_style_prop(
            &self.trigger,
            "--source-gap",
            &format!("{}px", js_num(self.margin)),
        );
        let target = element_rect(&self.trigger);
        self.resting = Some(element_rect(&self.toolbar).width);
        self.place(old.w, old.button, old.gap, old.offsets);
        rect_to_js(target)
    }

    fn paint_restore(&mut self, now: f64, params: &RestoreParams) -> bool {
        if self.shown.is_none() {
            return false;
        }
        let RestoreParams {
            started,
            duration,
            before,
            layer,
            bead,
            anchor,
            motion,
        } = params;
        let raw = clamp((now - started) / duration, 0.0, 1.0);
        let t = if motion.is_some() {
            rejoin(raw).width
        } else {
            raw.powf(1.65)
        };
        if raw == 1.0 {
            self.reset();
            return false;
        }
        let resting = self.resting.unwrap_or(before.w);
        let offsets: Vec<f64> = before.offsets.iter().map(|v| v * (1.0 - t)).collect();
        self.place(
            lerp(before.w, resting, t),
            lerp(before.button, self.width, t),
            lerp(before.gap, self.margin, t),
            offsets,
        );
        if let (Some(back_water), Some(layer_el), Some(bead_fn)) =
            (&self.back_water, layer.as_ref(), bead.as_ref())
        {
            let plate_val = bead_fn
                .call0(&JsValue::UNDEFINED)
                .unwrap_or(JsValue::UNDEFINED);
            let plate_el = plate_val.dyn_ref::<Element>();
            if let Some(plate) = plate_el {
                let orb = element_rect(plate);
                let bar = element_rect(&self.toolbar);
                let layout = element_rect(layer_el);
                if orb.width < 130.0 && orb.height < 150.0 {
                    let cx = orb.left + orb.width / 2.0;
                    let cy = orb.top + orb.height / 2.0;
                    let seed = anchor.map(|a| {
                        [
                            a.left + a.width / 2.0 - layout.left,
                            a.top + a.height / 2.0 - layout.top,
                        ]
                    });
                    let pos = motion
                        .as_ref()
                        .and_then(|m| m.call1(&JsValue::UNDEFINED, &JsValue::from_f64(raw)).ok());
                    let pos_heading = pos.as_ref().and_then(|p| {
                        let h = get_prop(p, "heading");
                        if h.is_null() || h.is_undefined() {
                            return None;
                        }
                        let arr = js_sys::Array::from(&h);
                        if arr.length() >= 2 {
                            Some([arr.get(0).as_f64()?, arr.get(1).as_f64()?])
                        } else {
                            None
                        }
                    });
                    let heading = pos_heading.or_else(|| {
                        seed.map(|s| unit(cx - layout.left - s[0], cy - layout.top - s[1]))
                    });
                    let r = 20.0_f64.min(orb.width / 2.0).min(orb.height / 2.0);
                    let box_r = LocalRect {
                        x: bar.left - layout.left,
                        y: bar.top - layout.top,
                        w: bar.width,
                        h: bar.height,
                    };
                    let strain = back_water.draw(
                        Some(box_r),
                        [cx - layout.left, cy - layout.top],
                        r,
                        seed,
                        heading,
                        true,
                    );
                    if let Some(hd) = heading {
                        skin(Some(plate), hd, strain);
                    }
                } else {
                    back_water.hide();
                }
            } else {
                back_water.hide();
            }
        }
        true
    }
}

pub fn toolbar_lift(trigger_val: JsValue, painted_val: JsValue) -> JsValue {
    let Some(trigger) = trigger_val.dyn_ref::<Element>().cloned() else {
        return JsValue::UNDEFINED;
    };
    let Some(toolbar) = trigger.closest("#sidebar-tools").ok().flatten() else {
        return JsValue::UNDEFINED;
    };
    if get_computed_prop(&toolbar, "--toolbar-drop").trim() != "1" {
        return JsValue::UNDEFINED;
    }
    let others: Vec<Element> = toolbar
        .query_selector_all("button")
        .ok()
        .map(|list| {
            (0..list.length())
                .filter_map(|i| list.get(i)?.dyn_into::<Element>().ok())
                .filter(|n| n != &trigger)
                .collect()
        })
        .unwrap_or_default();
    let width = offset_width(&trigger);
    let margin = computed_float(&trigger, "margin-inline-start");
    let painted_w = if painted_val.is_null() || painted_val.is_undefined() {
        0.0
    } else {
        get_prop(&painted_val, "width").as_f64().unwrap_or(0.0)
    };
    let from_width = if painted_w != 0.0 && !painted_w.is_nan() {
        painted_w
    } else {
        element_rect(&toolbar).width
    };
    if width == 0.0 || width.is_nan() || from_width == 0.0 || from_width.is_nan() {
        return JsValue::UNDEFINED;
    }
    let vector = directional(&toolbar);
    let initial: Vec<f64> = others.iter().map(|n| element_rect(n).left).collect();

    let state = Rc::new(RefCell::new(LiftState {
        toolbar,
        trigger,
        others,
        width,
        margin,
        from_width,
        vector,
        initial,
        shown: None,
        start: None,
        resting: None,
        raf_id: 0,
        back_water: None,
    }));

    let obj = Object::new();
    set_prop(&obj, "vector", &JsValue::from_bool(vector));

    {
        let st = Rc::clone(&state);
        let f = Closure::wrap(Box::new(move || st.borrow_mut().begin()) as Box<dyn FnMut()>);
        set_fn(&obj, "begin", &f.into_js_value());
    }
    {
        let st = Rc::clone(&state);
        let f = Closure::wrap(
            Box::new(move |growth: f64| st.borrow_mut().shift(growth)) as Box<dyn FnMut(f64)>
        );
        set_fn(&obj, "shift", &f.into_js_value());
    }
    {
        let st = Rc::clone(&state);
        let f =
            Closure::wrap(Box::new(move || st.borrow_mut().home()) as Box<dyn FnMut() -> JsValue>);
        set_fn(&obj, "home", &f.into_js_value());
    }
    {
        let st = Rc::clone(&state);
        let f = Closure::wrap(Box::new(
            move |duration: f64,
                  layer_val: JsValue,
                  bead_val: JsValue,
                  anchor_val: JsValue,
                  motion_val: JsValue| {
                let (before, vector_flag) = {
                    let s = st.borrow();
                    let Some(before) = s.shown.clone() else {
                        return;
                    };
                    (before, s.vector)
                };
                let started = performance_now();
                let layer = layer_val.dyn_into::<Element>().ok();
                let bead = bead_val.dyn_into::<Function>().ok();
                let anchor = read_rect(&anchor_val);
                let motion = motion_val.dyn_into::<Function>().ok();
                {
                    let mut s = st.borrow_mut();
                    raf::cancel(s.raf_id);
                    s.raf_id = 0;
                    if let Some(w) = s.back_water.take() {
                        w.remove();
                    }
                    if let (Some(l), Some(_)) = (&layer, &bead) {
                        s.back_water = Liquid::new(l, vector_flag && anchor.is_some());
                    }
                }
                let params = RestoreParams {
                    started,
                    duration,
                    before,
                    layer,
                    bead,
                    anchor,
                    motion,
                };
                let keep = st.borrow_mut().paint_restore(started, &params);
                if keep {
                    let st_tick = Rc::clone(&st);
                    let id = raf::schedule(Box::new(move |now| {
                        st_tick.borrow_mut().paint_restore(now, &params)
                    }));
                    st.borrow_mut().raf_id = id;
                }
            },
        )
            as Box<dyn FnMut(f64, JsValue, JsValue, JsValue, JsValue)>);
        set_fn(&obj, "restore", &f.into_js_value());
    }
    {
        let st = Rc::clone(&state);
        let f = Closure::wrap(Box::new(move || st.borrow_mut().reset()) as Box<dyn FnMut()>);
        set_fn(&obj, "reset", &f.into_js_value());
    }
    {
        let st = Rc::clone(&state);
        let f = Closure::wrap(
            Box::new(move || rect_to_js(element_rect(&st.borrow().toolbar)))
                as Box<dyn FnMut() -> JsValue>,
        );
        set_fn(&obj, "rect", &f.into_js_value());
    }
    {
        let st = Rc::clone(&state);
        let f = Closure::wrap(Box::new(move || {
            let s = st.borrow();
            s.trigger
                .query_selector(".icon")
                .ok()
                .flatten()
                .map(|el| computed_color(&el))
                .unwrap_or_default()
        }) as Box<dyn FnMut() -> String>);
        set_fn(&obj, "ink", &f.into_js_value());
    }
    obj.into()
}
