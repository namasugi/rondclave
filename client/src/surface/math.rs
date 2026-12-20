use std::f64::consts::PI;

pub const EASING: &str = "cubic-bezier(.22,.78,.23,1)";

#[derive(Clone, Copy, Debug)]
pub struct Rect {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    pub fn is_valid(&self) -> bool {
        self.width > 0.0
            && self.height > 0.0
            && (self.left + self.top + self.width + self.height).is_finite()
    }

    pub fn center(&self) -> [f64; 2] {
        [self.left + self.width / 2.0, self.top + self.height / 2.0]
    }
}

#[derive(Clone, Copy, Debug)]
pub struct LocalRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl LocalRect {
    pub fn center(&self) -> [f64; 2] {
        [self.x + self.w / 2.0, self.y + self.h / 2.0]
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ArcPoint {
    pub x: f64,
    pub y: f64,
    pub heading: [f64; 2],
}

#[inline]
pub fn clamp(value: f64, start: f64, end: f64) -> f64 {
    // Matches JS Math.max(start, Math.min(end, value))
    if value.is_nan() || start.is_nan() || end.is_nan() {
        return f64::NAN;
    }
    let m = if value < end { value } else { end };
    if start > m {
        start
    } else {
        m
    }
}

#[inline]
pub fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

#[inline]
pub fn dot(a: [f64; 2], b: [f64; 2]) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

#[inline]
pub fn unit(x: f64, y: f64) -> [f64; 2] {
    let length = x.hypot(y);
    if length != 0.0 && length.is_finite() {
        [x / length, y / length]
    } else {
        [0.0, -1.0]
    }
}

#[inline]
pub fn smooth(a: f64, b: f64, n: f64) -> f64 {
    let t = clamp((n - a) / (b - a), 0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
pub fn arc(from: [f64; 2], to: [f64; 2], t: f64, rise: f64) -> ArcPoint {
    let dx = to[0] - from[0];
    let dy = to[1] - from[1];
    let [ux, uy] = unit(dx, dy);
    let bend = (PI * t).sin() * rise;
    let drift = PI * (PI * t).cos() * rise;
    ArcPoint {
        x: from[0] + dx * t + uy * bend,
        y: from[1] + dy * t - ux * bend,
        heading: unit(dx + uy * drift, dy - ux * drift),
    }
}

#[inline]
pub fn bend_limit(length: f64) -> f64 {
    11.0_f64.min(length * 0.07)
}

#[inline]
pub fn flowering(t: f64) -> f64 {
    t * (0.65 + t * (1.7 - 1.35 * t))
}

// Travel first, then dip into the surface and spring back as the slot opens.
pub struct Rejoin {
    pub approach: f64,
    pub dip: f64,
    pub width: f64,
}

pub fn rejoin(phase: f64) -> Rejoin {
    Rejoin {
        approach: (phase / 0.64).min(1.0),
        dip: 5.0 * smooth(0.53, 0.67, phase) - 7.0 * smooth(0.67, 0.85, phase)
            + 2.0 * smooth(0.85, 1.0, phase),
        width: smooth(0.64, 0.96, phase),
    }
}

pub fn flight_fraction(phase: f64, length: f64, peel: bool) -> f64 {
    if !peel || length <= 160.0 {
        return phase * phase * (3.0 - 2.0 * phase);
    }
    let connect = 0.22;
    let head = 0.47;
    let reach = 0.42_f64.min(86.0 / length);
    let tangent = reach * 0.51;
    let speed = (reach - tangent) / (head - connect);
    if phase < connect {
        let f = phase / connect;
        let slope = speed * connect / tangent;
        tangent * f * f * (3.0 - slope + f * (slope - 2.0))
    } else if phase < head {
        tangent + (phase - connect) * speed
    } else {
        let f = (phase - head) / (1.0 - head);
        let slope = speed * (1.0 - head) / (1.0 - reach);
        reach + (1.0 - reach) * f * (slope + f * (3.0 - 2.0 * slope + f * (slope - 2.0)))
    }
}

pub fn frame_css(box_r: Rect, source: Rect, across: f64, down: f64) -> (String, String) {
    let dx = source.left + source.width / 2.0 - (box_r.left + box_r.width / 2.0);
    let dy = source.top + source.height / 2.0 - (box_r.top + box_r.height / 2.0);
    let sx = source.width / box_r.width;
    let sy = source.height / box_r.height;
    let translate = format!(
        "{}px {}px",
        js_num(dx * (1.0 - across)),
        js_num(dy * (1.0 - down))
    );
    let scale = format!(
        "{} {}",
        js_num(sx + (1.0 - sx) * across),
        js_num(sy + (1.0 - sy) * down)
    );
    (translate, scale)
}

#[inline]
pub fn js_num(v: f64) -> f64 {
    if v == 0.0 {
        0.0
    } else {
        v
    }
}

#[inline]
pub fn fmt2(v: f64) -> String {
    format!("{v:.2}")
}

/// Matches JS `parseFloat(s) || 0`.
pub fn parse_float_or_zero(s: &str) -> f64 {
    let s = s.trim_start();
    if s.is_empty() {
        return 0.0;
    }
    let bytes = s.as_bytes();
    let mut i = 0;
    if bytes[i] == b'+' || bytes[i] == b'-' {
        i += 1;
    }
    let start_num = i;
    let mut has_digit = false;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        has_digit = true;
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            has_digit = true;
            i += 1;
        }
    }
    if !has_digit {
        // Check Infinity
        let rest = &s[start_num..];
        if rest.starts_with("Infinity") {
            return if bytes[0] == b'-' {
                f64::NEG_INFINITY
            } else {
                f64::INFINITY
            };
        }
        return 0.0;
    }
    if i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
        let exp_start = i;
        i += 1;
        if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
            i += 1;
        }
        let exp_digits = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == exp_digits {
            i = exp_start;
        }
    }
    let parsed = s[..i].parse::<f64>().unwrap_or(0.0);
    if parsed.is_nan() || parsed == 0.0 {
        0.0
    } else {
        parsed
    }
}

/// Matches JS `str.match(/[\d.]+/g)?.map(Number)`.
pub fn parse_color_channels(color: &str) -> Vec<f64> {
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    for (idx, b) in color.bytes().enumerate() {
        let ok = b.is_ascii_digit() || b == b'.';
        match (ok, start) {
            (true, None) => start = Some(idx),
            (false, Some(s)) => {
                let val = color[s..idx].parse::<f64>().unwrap_or(f64::NAN);
                out.push(val);
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        let val = color[s..].parse::<f64>().unwrap_or(f64::NAN);
        out.push(val);
    }
    out
}
