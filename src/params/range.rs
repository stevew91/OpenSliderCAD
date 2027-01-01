//! Slider ranges for numbers without an annotation.

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Range {
    pub min: f64,
    pub max: f64,
    pub step: f64,
}

/// Rounds up to a round number: 1, 1.5, 2, 2.5, 3, 4, 5, 6, 8 or 10 times a
/// power of ten.
pub fn nice(x: f64) -> f64 {
    if !(x > 0.0 && x.is_finite()) {
        return 1.0;
    }
    let power = 10f64.powi(x.log10().floor() as i32);
    let m = x / power;
    let up = [1.0, 1.5, 2.0, 2.5, 3.0, 4.0, 5.0, 6.0, 8.0, 10.0].into_iter().find(|s| *s >= m - 1e-9).unwrap_or(10.0);
    tidy(up * power)
}

/// Removes the last digits' noise: 0.30000000000000004 is 0.3.
pub fn tidy(v: f64) -> f64 {
    format!("{v:.12e}").parse().unwrap_or(v)
}

/// The decimal places of a number as written: `2.50` has two.
pub fn decimals_of_literal(text: &str) -> u32 {
    let text = text.trim().trim_start_matches(['-', '+', '(']).trim_end_matches(')');
    let (mantissa, exp) = text.split_once(['e', 'E']).unwrap_or((text, "0"));
    let places = mantissa.split_once('.').map_or(0, |(_, f)| f.len() as i32);
    (places - exp.parse::<i32>().unwrap_or(0)).clamp(0, 9) as u32
}

/// The decimal places needed to write `v` exactly, at most nine.
pub fn decimals_of(v: f64) -> u32 {
    (0..9).find(|d| (v * 10f64.powi(*d as i32)).fract().abs() < 1e-9 || {
        let f = (v * 10f64.powi(*d as i32)).fract().abs();
        1.0 - f < 1e-9
    }).unwrap_or(9)
}

/// A sensible range for the number `v`, written with `decimals` places in the
/// variable `name`.
pub fn guess(name: &str, v: f64, decimals: u32) -> Range {
    let lower = name.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| lower.contains(w));
    let whole = decimals == 0;
    let step = tidy(10f64.powi(-(decimals as i32)));
    let r = |min: f64, max: f64, step: f64| Range { min, max, step };
    let mut out = if name == "$fa" {
        r(1.0, 45.0, step)
    } else if name == "$fs" {
        r(0.1, 5.0, step.min(0.1))
    } else if name == "$fn" || has(&["segments", "facets", "resolution"]) {
        r(0.0, 200.0, 1.0)
    } else if has(&["angle", "rot", "twist", "tilt"]) {
        if v > 0.0 { r(0.0, 360.0, step) } else { r(-180.0, 180.0, step) }
    } else if whole && v >= 0.0 && (has(&["count", "num", "qty"]) || lower.starts_with("n_")) {
        r(0.0, nice(3.0 * v).max(10.0), 1.0)
    } else if has(&["ratio", "factor", "percent"]) && (0.0..=1.0).contains(&v) {
        r(0.0, 1.0, step.min(0.01))
    } else if v > 0.0 {
        r(0.0, nice(3.0 * v), step)
    } else if v < 0.0 {
        let m = nice(-3.0 * v);
        r(-m, m, step)
    } else {
        r(-50.0, 50.0, step)
    };
    // The current value is always on the slider.
    out.min = out.min.min(v);
    out.max = out.max.max(v);
    out
}
