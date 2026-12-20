use crate::surface::dom_util::{
    append_el, computed_float, create_svg, css_supports, get_computed_prop, prepend_el,
    remove_style_prop, set_style_prop, toggle_attr,
};
use crate::surface::math::{
    clamp, dot, fmt2, js_num, parse_color_channels, smooth, unit, LocalRect,
};
use std::cell::Cell;
use web_sys::Element;

thread_local! {
    static LIQUID_ID: Cell<u64> = const { Cell::new(0) };
}

fn next_liquid_id() -> u64 {
    LIQUID_ID.with(|id| {
        let next = id.get() + 1;
        id.set(next);
        next
    })
}

pub fn directional(toolbar: &Element) -> bool {
    get_computed_prop(toolbar, "--toolbar-directional-drop").trim() == "1"
}

pub fn skin(plate: Option<&Element>, heading: [f64; 2], strain: f64) {
    let Some(plate) = plate else { return };
    if strain <= 0.001 {
        remove_style_prop(plate, "--drop-stretch");
        return;
    }
    let angle = heading[1].atan2(heading[0]);
    let val = format!(
        "rotate({}rad) scale({},{})",
        js_num(angle),
        js_num(1.0 + 0.23 * strain),
        js_num(1.0 - 0.09 * strain)
    );
    set_style_prop(plate, "--drop-stretch", &val);
}

struct GradientInfo {
    gradient: Element,
    start_stop: Element,
    shade: Element,
    channels: Vec<f64>,
}

pub struct Liquid {
    svg: Element,
    path: Element,
    pull: Option<Element>,
    grad: Option<GradientInfo>,
}

impl Liquid {
    pub fn new(host: &Element, vector: bool) -> Option<Self> {
        let svg = create_svg("svg")?;
        let path = create_svg("path")?;
        let _ = svg.set_attribute("class", "lift-liquid");
        let _ = svg.set_attribute("aria-hidden", "true");
        let _ = svg.set_attribute("focusable", "false");

        let pull = if vector {
            let p = create_svg("path")?;
            append_el(&svg, &p);
            Some(p)
        } else {
            None
        };

        let shade = if pull.is_some() {
            host.query_selector(".layer-shade").ok().flatten()
        } else {
            None
        };

        let grad = shade.and_then(|shade_el| {
            let bg = get_computed_prop(&shade_el, "background-color");
            let channels = parse_color_channels(&bg);
            if channels.len() >= 3 && css_supports("stop-color", "color-mix(in srgb, white, black)")
            {
                let defs = create_svg("defs")?;
                let gradient = create_svg("linearGradient")?;
                let start_stop = create_svg("stop")?;
                let end_stop = create_svg("stop")?;
                let grad_id = format!("toolbar-water-tone-{}", next_liquid_id());
                let _ = gradient.set_attribute("id", &grad_id);
                let _ = gradient.set_attribute("gradientUnits", "userSpaceOnUse");
                let _ = start_stop.set_attribute("offset", "0");
                let _ = end_stop.set_attribute("offset", "1");
                set_style_prop(&end_stop, "stop-color", "var(--tile)");
                append_el(&gradient, &start_stop);
                append_el(&gradient, &end_stop);
                append_el(&defs, &gradient);
                prepend_el(&svg, &defs);
                let fill = format!("url(#{grad_id})");
                set_style_prop(&path, "fill", &fill);
                if let Some(p) = &pull {
                    set_style_prop(p, "fill", &fill);
                }
                Some(GradientInfo {
                    gradient,
                    start_stop,
                    shade: shade_el,
                    channels,
                })
            } else {
                None
            }
        });

        append_el(&svg, &path);
        prepend_el(host, &svg);
        Some(Self {
            svg,
            path,
            pull,
            grad,
        })
    }

    pub fn hide(&self) {
        let _ = self.svg.remove_attribute("data-lift-linked");
        let _ = self.svg.remove_attribute("data-lift-pulling");
    }

    pub fn remove(&self) {
        self.svg.remove();
    }

    fn legacy(&self, box_r: Option<LocalRect>, x: f64, y: f64, radius: f64) {
        let Some(b_rect) = box_r else {
            self.hide();
            return;
        };
        if radius < 8.0 {
            self.hide();
            return;
        }
        let bx = clamp(x, b_rect.x, b_rect.x + b_rect.w);
        let by = clamp(y, b_rect.y, b_rect.y + b_rect.h);
        let dx = x - bx;
        let dy = y - by;
        let d = dx.hypot(dy);
        let gap = d - radius;
        if !(-3.0..46.0).contains(&gap) {
            self.hide();
            return;
        }
        let ux = dx / d;
        let uy = dy / d;
        let nx = -uy;
        let ny = ux;
        let thickness =
            10.0_f64.min(radius * 0.58) * (1.0 - clamp(gap, 0.0, 46.0) / 46.0).powf(0.8);
        let back = (radius * radius - thickness * thickness).sqrt();
        let a = [bx - ux * 5.0, by - uy * 5.0];
        let b = [x - ux * back, y - uy * back];
        let left = a[0].min(b[0]) - 15.0;
        let top = a[1].min(b[1]) - 15.0;
        let w = (a[0] - b[0]).abs() + 30.0;
        let h = (a[1] - b[1]).abs() + 30.0;
        let vertex = |p: [f64; 2], normal: f64, along: f64| -> String {
            format!(
                "{} {}",
                fmt2(p[0] - left + normal * nx + along * ux),
                fmt2(p[1] - top + normal * ny + along * uy)
            )
        };
        let reach = (a[0] - b[0]).hypot(a[1] - b[1]);
        let neck = thickness * 0.38;
        let d_attr = format!(
            "M{} C{} {} {} L{} C{} {} {} Z",
            vertex(a, thickness, 0.0),
            vertex(a, neck, reach * 0.55),
            vertex(b, neck, -reach * 0.4),
            vertex(b, thickness, 0.0),
            vertex(b, -thickness, 0.0),
            vertex(b, -neck, -reach * 0.4),
            vertex(a, -neck, reach * 0.55),
            vertex(a, -thickness, 0.0),
        );
        let _ = self.path.set_attribute("d", &d_attr);
        let _ = self.svg.set_attribute("width", &js_num(w).to_string());
        let _ = self.svg.set_attribute("height", &js_num(h).to_string());
        set_style_prop(
            &self.svg,
            "transform",
            &format!("translate({}px,{}px)", js_num(left), js_num(top)),
        );
        let _ = self.svg.set_attribute("data-lift-linked", "");
    }

    pub fn draw(
        &self,
        box_r: Option<LocalRect>,
        [x, y]: [f64; 2],
        radius: f64,
        seed: Option<[f64; 2]>,
        heading: Option<[f64; 2]>,
        merging: bool,
    ) -> f64 {
        let (Some(pull), Some(seed), Some(heading)) = (&self.pull, seed, heading) else {
            if let Some(pull) = &self.pull {
                let _ = pull.remove_attribute("d");
            }
            let _ = self.svg.remove_attribute("data-lift-pulling");
            self.legacy(box_r, x, y, radius);
            return 0.0;
        };
        let Some(b_rect) = box_r else {
            self.hide();
            return 0.0;
        };
        if radius < 8.0 {
            self.hide();
            return 0.0;
        }
        let [ux, uy] = heading;
        let nx = -uy;
        let ny = ux;
        let progress = dot([x - seed[0], y - seed[1]], heading);
        if progress <= 0.4 {
            self.hide();
            return 0.0;
        }

        let l = b_rect.x;
        let t = b_rect.y;
        let w = b_rect.w;
        let h = b_rect.h;
        let r = 13.0_f64.min(w / 2.0).min(h / 2.0);
        let cx = l + w / 2.0;
        let cy = t + h / 2.0;
        let outside = |px: f64, py: f64| -> f64 {
            let dx = (px - cx).abs() - (w / 2.0 - r);
            let dy = (py - cy).abs() - (h / 2.0 - r);
            dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - r
        };
        let gap = outside(x, y) - radius;
        // Reach out sooner on approach, then widen the bridge as the drop lands.
        let reach = if merging { 48.0 } else { 34.0 };
        let stretch = smooth(0.4, 19.0, progress) * (1.0 - smooth(reach - 12.0, reach + 16.0, gap));
        if stretch <= 0.001 {
            self.hide();
            return 0.0;
        }
        let sx = clamp(seed[0], l + r, l + w - r);
        let sy = clamp(seed[1], t + r, t + h - r);
        let mut lo = 0.0;
        let mut hi = w.hypot(h);
        for _ in 0..11 {
            let d = (lo + hi) / 2.0;
            if outside(sx + d * ux, sy + d * uy) <= 0.0 {
                lo = d;
            } else {
                hi = d;
            }
        }
        let ax = sx + lo * ux;
        let ay = sy + lo * uy;
        let [ex, ey] = unit(
            outside(ax + 0.5, ay) - outside(ax - 0.5, ay),
            outside(ax, ay + 0.5) - outside(ax, ay - 0.5),
        );
        let mut tx = -ey;
        let mut ty = ex;
        if dot([tx, ty], [nx, ny]) < 0.0 {
            tx = -tx;
            ty = -ty;
        }
        let protrude = 20.0 * stretch;
        let neck_on = gap > -5.0 && gap < reach;
        let pinch = 1.0 - smooth(2.0, reach, gap);
        let mouth = 10.0 + 7.0 * stretch;
        let neck = 0.36_f64.max(radius * (if merging { 0.50 } else { 0.31 }) * pinch);
        let back = (radius * radius - neck * neck).max(0.0).sqrt();
        let bx = x - ux * back;
        let by = y - uy * back;

        // The crest reaches 20px and the mouth 17px. Bound the SVG to the
        // painted bridge even for a diagonal approach to the end button.
        let pad = 22.0;
        let left = ax - pad + (if neck_on { bx - ax } else { 0.0 }).min(0.0);
        let top = ay - pad + (if neck_on { by - ay } else { 0.0 }).min(0.0);
        let span_x = 2.0 * pad + if neck_on { (bx - ax).abs() } else { 0.0 };
        let span_y = 2.0 * pad + if neck_on { (by - ay).abs() } else { 0.0 };
        let vertex =
            |px: f64, py: f64| -> String { format!("{} {}", fmt2(px - left), fmt2(py - top)) };
        let root = |side: f64, wide: f64, inset: f64| -> String {
            vertex(
                ax + tx * side * wide - ex * inset,
                ay + ty * side * wide - ey * inset,
            )
        };
        let crest = |distance: f64, side: f64| -> String {
            vertex(
                ax + ux * distance + nx * side,
                ay + uy * distance + ny * side,
            )
        };

        let pull_d = format!(
            "M{} C{} {} {} C{} {} {} Z",
            root(1.0, mouth, 6.0),
            root(1.0, mouth * 0.7, 2.0),
            crest(protrude, 6.0 * stretch),
            crest(protrude, 0.0),
            crest(protrude, -6.0 * stretch),
            root(-1.0, mouth * 0.7, 2.0),
            root(-1.0, mouth, 6.0),
        );
        let _ = pull.set_attribute("d", &pull_d);

        if neck_on {
            let point = |side: f64, forward: f64| -> String {
                vertex(bx + nx * side + ux * forward, by + ny * side + uy * forward)
            };
            let reach = (bx - ax).hypot(by - ay);
            let throat = 0.18_f64.max(neck * 0.38);
            let path_d = format!(
                "M{} C{} {} {} L{} C{} {} {} Z",
                root(1.0, mouth * 0.54, 6.0),
                crest(reach * 0.49, throat),
                point(throat, -reach * 0.33),
                point(neck, 3.0),
                point(-neck, 3.0),
                point(-throat, -reach * 0.33),
                crest(reach * 0.49, -throat),
                root(-1.0, mouth * 0.54, 6.0),
            );
            let _ = self.path.set_attribute("d", &path_d);
        } else {
            let _ = self.path.remove_attribute("d");
        }

        if let Some(g) = &self.grad {
            let c3 = g.channels.get(3).copied().unwrap_or(1.0);
            let alpha = c3 * computed_float(&g.shade, "opacity");
            let paint = format!(
                "rgb({} {} {})",
                js_num(g.channels[0]),
                js_num(g.channels[1]),
                js_num(g.channels[2])
            );
            set_style_prop(
                &g.start_stop,
                "stop-color",
                &format!(
                    "color-mix(in srgb, var(--tile), {paint} {}%)",
                    js_num(alpha * 100.0)
                ),
            );
            let tip = 23.0_f64.max(dot([bx - ax, by - ay], heading));
            let _ = g
                .gradient
                .set_attribute("x1", &js_num(ax - left + ux * 5.0).to_string());
            let _ = g
                .gradient
                .set_attribute("y1", &js_num(ay - top + uy * 5.0).to_string());
            let _ = g
                .gradient
                .set_attribute("x2", &js_num(ax - left + ux * tip).to_string());
            let _ = g
                .gradient
                .set_attribute("y2", &js_num(ay - top + uy * tip).to_string());
        }

        let _ = self.svg.set_attribute("width", &js_num(span_x).to_string());
        let _ = self
            .svg
            .set_attribute("height", &js_num(span_y).to_string());
        set_style_prop(
            &self.svg,
            "transform",
            &format!("translate({}px,{}px)", js_num(left), js_num(top)),
        );
        toggle_attr(&self.svg, "data-lift-linked", neck_on);
        let _ = self.svg.set_attribute("data-lift-pulling", "");
        stretch
    }
}
