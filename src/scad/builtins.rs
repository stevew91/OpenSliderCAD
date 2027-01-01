//! OpenSCAD's built-in functions.

use super::eval::Evaluator;
use super::value::{Num, Value, format_number, range_len};

/// Sine of degrees, exact at multiples of 30 and 90.
pub fn sin_deg(x: f64) -> f64 {
    if !x.is_finite() {
        return f64::NAN;
    }
    let r = x.rem_euclid(360.0);
    let (r, sign) = if r >= 180.0 { (r - 180.0, -1.0) } else { (r, 1.0) };
    let r = if r > 90.0 { 180.0 - r } else { r };
    sign * match r {
        0.0 => 0.0,
        30.0 => 0.5,
        90.0 => 1.0,
        r if r > 45.0 => (90.0 - r).to_radians().cos(),
        r => r.to_radians().sin(),
    }
}

pub fn cos_deg(x: f64) -> f64 {
    sin_deg(x + 90.0)
}

/// Degrees, exact where the angle is a whole multiple of 30 or 45.
fn degrees(rad: f64) -> f64 {
    let d = rad.to_degrees();
    let r = d.round();
    if (d - r).abs() < 1e-13 * r.abs().max(1.0) { r } else { d }
}

/// The value of a built-in function, `None` when there is no such function.
/// Parameters that go in but are in no formula that comes out are noted.
pub fn call(ev: &mut Evaluator<'_>, name: &str, a: &[Value]) -> Option<Value> {
    let v = value(ev, name, a)?;
    // These look at what a value is, not at its size.
    if name != "len" && !name.starts_with("is_") {
        ev.note_lost(a, &v);
    }
    Some(v)
}

fn value(ev: &mut Evaluator<'_>, name: &str, a: &[Value]) -> Option<Value> {
    let n = |i: usize| a.get(i).and_then(Value::num);
    let one = |f: fn(f64) -> f64| n(0).map_or(Value::Undef, |x| f(x.v).into());
    let kept = |name: &'static str, f: fn(f64) -> f64| {
        n(0).map_or(Value::Undef, |x| Value::Num(Num::call(name, f(x.v), std::slice::from_ref(x))))
    };
    Some(match name {
        "sin" => kept("sin", sin_deg),
        "cos" => kept("cos", cos_deg),
        "tan" => kept("tan", |x| sin_deg(x) / cos_deg(x)),
        "abs" => kept("abs", f64::abs),
        "floor" => kept("floor", f64::floor),
        "ceil" => kept("ceil", f64::ceil),
        "sqrt" => kept("sqrt", f64::sqrt),
        "asin" => one(|x| degrees(x.asin())),
        "acos" => one(|x| degrees(x.acos())),
        "atan" => one(|x| degrees(x.atan())),
        "atan2" => match (n(0), n(1)) {
            (Some(y), Some(x)) => degrees(y.v.atan2(x.v)).into(),
            _ => Value::Undef,
        },
        // Halves away from zero, as C's round().
        "round" => kept("round", f64::round),
        "sign" => kept("sign", |x| if x > 0.0 { 1.0 } else if x < 0.0 { -1.0 } else { 0.0 }),
        "exp" => kept("exp", f64::exp),
        "ln" => kept("ln", f64::ln),
        "log" => match (n(0), n(1)) {
            (Some(b), Some(x)) => (x.v.ln() / b.v.ln()).into(),
            (Some(_), None) => kept("log", f64::log10),
            _ => Value::Undef,
        },
        "pow" => match (n(0), n(1)) {
            (Some(x), Some(y)) => Value::Num(Num::bin('^', x.v.powf(y.v), x, y)),
            _ => Value::Undef,
        },
        "min" | "max" => {
            let items: &[Value] = match a {
                [Value::Vec(v)] => v,
                a => a,
            };
            let nums: Option<Vec<Num>> = items.iter().map(|v| v.num().cloned()).collect();
            match nums {
                Some(nums) if !nums.is_empty() => {
                    let (name, pick): (_, fn(f64, f64) -> f64) =
                        if name == "min" { ("min", f64::min) } else { ("max", f64::max) };
                    let v = nums.iter().map(|x| x.v).reduce(pick).unwrap_or(f64::NAN);
                    Value::Num(Num::call(name, v, &nums))
                }
                _ => Value::Undef,
            }
        }
        "len" => match a {
            [Value::Vec(v)] => (v.len() as f64).into(),
            [Value::Str(s)] => (s.chars().count() as f64).into(),
            _ => {
                ev.warn("len() needs a vector or a text".into());
                Value::Undef
            }
        },
        "norm" => match a.first().and_then(Value::list).map(|l| l.iter().map(|v| v.num().map(|n| n.v)).collect::<Option<Vec<_>>>()) {
            Some(Some(v)) => v.iter().map(|x| x * x).sum::<f64>().sqrt().into(),
            _ => Value::Undef,
        },
        "cross" => cross(a),
        "str" => Value::Str(a.iter().map(Value::text).collect::<String>().into()),
        "chr" => {
            let mut out = String::new();
            a.iter().for_each(|v| chr(v, &mut out));
            Value::Str(out.into())
        }
        "ord" => match a {
            [Value::Str(s)] => s.chars().next().map_or(Value::Undef, |c| f64::from(c as u32).into()),
            _ => Value::Undef,
        },
        "concat" => {
            let mut out = Vec::new();
            for v in a {
                match v {
                    Value::Vec(v) => out.extend(v.iter().cloned()),
                    v => out.push(v.clone()),
                }
            }
            out.into()
        }
        "lookup" => lookup(a),
        "search" => search(ev, a),
        "rands" => rands(ev, a),
        "version" => vec![2021.0.into(), 1.0.into()].into(),
        "version_num" => match a.first().and_then(Value::list) {
            Some(v) => {
                let p = |i: usize| v.get(i).and_then(Value::num).map_or(0.0, |n| n.v);
                (p(0) * 10000.0 + p(1) * 100.0 + p(2)).into()
            }
            None => 20210100.0.into(),
        },
        "parent_module" => {
            let i = n(0).map_or(1.0, |n| n.v);
            let at = ev.modules.len() as f64 - 1.0 - i;
            if i >= 0.0 && at >= 0.0 { Value::Str(ev.modules[at as usize].clone()) } else { Value::Undef }
        }
        "is_undef" => matches!(a, [Value::Undef]).into(),
        "is_bool" => matches!(a, [Value::Bool(_)]).into(),
        "is_num" => matches!(a, [Value::Num(x)] if !x.v.is_nan()).into(),
        "is_string" => matches!(a, [Value::Str(_)]).into(),
        "is_list" => matches!(a, [Value::Vec(_)]).into(),
        "is_function" => matches!(a, [Value::Func(..)]).into(),
        "dxf_dim" | "dxf_cross" => {
            ev.warn(format!("{name}() is not supported by Open Slider CAD yet"));
            Value::Undef
        }
        _ => return None,
    })
}

fn cross(a: &[Value]) -> Value {
    let get = |i: usize| -> Option<Vec<f64>> { a.get(i)?.list()?.iter().map(|v| v.num().map(|n| n.v)).collect() };
    match (get(0).as_deref(), get(1).as_deref()) {
        (Some([a, b]), Some([c, d])) => (a * d - b * c).into(),
        (Some([a, b, c]), Some([x, y, z])) => {
            vec![(b * z - c * y).into(), (c * x - a * z).into(), (a * y - b * x).into()].into()
        }
        _ => Value::Undef,
    }
}

fn chr(v: &Value, out: &mut String) {
    let mut push = |n: f64| {
        if (1.0..1_114_112.0).contains(&n)
            && let Some(c) = char::from_u32(n as u32)
        {
            out.push(c);
        }
    };
    match v {
        Value::Num(n) => push(n.v),
        Value::Vec(items) => items.iter().for_each(|v| chr(v, out)),
        Value::Range { begin, step, end } => {
            let n = range_len(*begin, *step, *end);
            if n < 1_114_112 {
                (0..n).for_each(|i| push(begin + f64::from(i) * step));
            }
        }
        _ => {}
    }
}

fn lookup(a: &[Value]) -> Value {
    let (Some(p), Some(table)) = (a.first().and_then(Value::num), a.get(1).and_then(Value::list)) else {
        return Value::Undef;
    };
    let p = p.v;
    let mut low: Option<(f64, f64)> = None;
    let mut high: Option<(f64, f64)> = None;
    for row in table {
        let Some([k, v, ..]) = row.list() else { continue };
        let (Some(k), Some(v)) = (k.num(), v.num()) else { continue };
        if k.v <= p && low.is_none_or(|l| k.v > l.0) {
            low = Some((k.v, v.v));
        }
        if k.v >= p && high.is_none_or(|h| k.v < h.0) {
            high = Some((k.v, v.v));
        }
    }
    match (low, high) {
        (Some(l), Some(h)) if h.0 > l.0 => {
            let f = (p - l.0) / (h.0 - l.0);
            (h.1 * f + l.1 * (1.0 - f)).into()
        }
        (Some(l), _) => l.1.into(),
        (_, Some(h)) => h.1.into(),
        _ => Value::Undef,
    }
}

fn search(ev: &mut Evaluator<'_>, a: &[Value]) -> Value {
    let [what, table, rest @ ..] = a else {
        return Value::Undef;
    };
    let arg = |i: usize, d: usize| rest.get(i).and_then(Value::num).map_or(d, |n| n.v.max(0.0) as usize);
    let (limit, column) = (arg(0, 1), arg(1, 0));
    let rows: Vec<Value> = match table {
        Value::Str(s) => s.chars().map(|c| Value::Str(c.to_string().into())).collect(),
        Value::Vec(v) => v.to_vec(),
        _ => Vec::new(),
    };
    let hits = |x: &Value| -> Vec<Value> {
        let matches = |row: &Value| {
            (column == 0 && x.same(row)) || row.list().and_then(|r| r.get(column)).is_some_and(|c| x.same(c))
        };
        let all = rows.iter().enumerate().filter(|(_, r)| matches(r)).map(|(i, _)| (i as f64).into());
        if limit == 0 { all.collect() } else { all.take(limit).collect() }
    };
    match what {
        Value::Num(_) => hits(what).into(),
        Value::Str(_) | Value::Vec(_) => {
            let is_text = matches!(what, Value::Str(_));
            let items: Vec<Value> = match what {
                Value::Str(s) => s.chars().map(|c| Value::Str(c.to_string().into())).collect(),
                Value::Vec(v) => v.to_vec(),
                _ => Vec::new(),
            };
            let mut out: Vec<Value> = Vec::new();
            for x in &items {
                let found = hits(x);
                if found.is_empty() && is_text && !matches!(table, Value::Str(_)) {
                    ev.warn(format!("search() did not find {}", x.echo()));
                }
                match (limit, found.first(), is_text) {
                    (1, Some(f), _) => out.push(f.clone()),
                    // A text's characters that are not found leave no entry.
                    (1, None, true) => {}
                    _ => out.push(found.into()),
                }
            }
            out.into()
        }
        _ => Value::Undef,
    }
}

/// Random numbers. The same seed gives the same numbers here every time, but
/// not the numbers OpenSCAD gives for that seed.
fn rands(ev: &mut Evaluator<'_>, a: &[Value]) -> Value {
    let n = |i: usize| a.get(i).and_then(Value::num).map(|n| n.v);
    let (Some(lo), Some(hi), Some(count)) = (n(0), n(1), n(2)) else {
        return Value::Undef;
    };
    if let Some(seed) = n(3) {
        ev.random = seed.to_bits() ^ 0x9E37_79B9_7F4A_7C15;
        ev.warn(format!("rands() with seed {} gives other numbers than OpenSCAD does", format_number(seed)));
    }
    let (lo, hi) = if hi < lo { (hi, lo) } else { (lo, hi) };
    (0..count.abs().min(1e7) as usize)
        .map(|_| {
            // splitmix64
            ev.random = ev.random.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = ev.random;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^= z >> 31;
            (lo + (hi - lo) * ((z >> 11) as f64 / (1u64 << 53) as f64)).into()
        })
        .collect::<Vec<Value>>()
        .into()
}
