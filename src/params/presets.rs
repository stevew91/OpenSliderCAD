//! OpenSCAD's parameter sets: the `.json` file beside a script.

use serde_json::{Map, Value, json};

use super::rewrite::{Edit, number_text, set};
use super::{ParamValue, Parameter};

/// The parameter sets of a file. Anything in it that is not known here is
/// kept when it is written again.
#[derive(Debug, Clone, Default)]
pub struct Presets(Map<String, Value>);

const SETS: &str = "parameterSets";

impl Presets {
    pub fn read(json: &str) -> Result<Self, String> {
        match serde_json::from_str(json) {
            Ok(Value::Object(map)) => Ok(Presets(map)),
            Ok(_) => Err("this is no parameter set file".into()),
            Err(e) => Err(format!("this parameter set file cannot be read: {e}")),
        }
    }

    pub fn write(&self) -> String {
        let mut map = self.0.clone();
        map.entry(SETS).or_insert_with(|| json!({}));
        map.insert("fileFormatVersion".into(), "1".into());
        format!("{:#}\n", Value::Object(map))
    }

    pub fn names(&self) -> Vec<&str> {
        self.0.get(SETS).and_then(Value::as_object).map_or(Vec::new(), |m| m.keys().map(String::as_str).collect())
    }

    /// Saves the parameters' present values under a name.
    pub fn save(&mut self, name: &str, params: &[Parameter]) {
        let values: Map<String, Value> = params.iter().map(|p| (p.name.clone(), text(&p.value).into())).collect();
        if let Some(sets) = self.0.entry(SETS).or_insert_with(|| json!({})).as_object_mut() {
            sets.insert(name.to_owned(), Value::Object(values));
        }
    }

    pub fn remove(&mut self, name: &str) {
        if let Some(sets) = self.0.get_mut(SETS).and_then(Value::as_object_mut) {
            sets.shift_remove(name);
        }
    }

    /// The edits that give the script a set's values. Values of another kind
    /// than the parameter's are left out, as OpenSCAD does.
    pub fn apply(&self, name: &str, params: &[Parameter]) -> Vec<Edit> {
        let Some(values) = self.0.get(SETS).and_then(|s| s.get(name)).and_then(Value::as_object) else {
            return Vec::new();
        };
        params
            .iter()
            .filter_map(|p| Some((p, parse(values.get(&p.name)?.as_str()?, &p.value)?)))
            .flat_map(|(p, v)| set(p, &v))
            .collect()
    }
}

fn text(v: &ParamValue) -> String {
    match v {
        ParamValue::Str(s) => s.clone(),
        v => super::rewrite::value_text(v),
    }
}

fn parse(text: &str, like: &ParamValue) -> Option<ParamValue> {
    let finite = |s: &str| s.trim().parse::<f64>().ok().filter(|v| v.is_finite());
    Some(match like {
        ParamValue::Str(_) => ParamValue::Str(text.to_owned()),
        ParamValue::Bool(_) => ParamValue::Bool(text.trim().parse().ok()?),
        ParamValue::Num(_) => ParamValue::Num(finite(text)?),
        ParamValue::Vector(old) => {
            let inner = text.trim().strip_prefix('[')?.strip_suffix(']')?;
            let v: Vec<f64> = inner.split(',').map(finite).collect::<Option<_>>()?;
            if v.len() != old.len() {
                return None;
            }
            ParamValue::Vector(v)
        }
        // Source text from a file is not put into a script unread.
        ParamValue::Other(_) => return None,
    })
}

/// How a number is shown beside its slider.
pub fn shown(v: f64, step: f64) -> String {
    number_text(v, Some(step))
}
