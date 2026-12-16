//! Tiny Dry::Schema `Params` equivalent: coerce string/JSON input, collect `{key: [messages]}` errors.

use serde_json::{Map, Value};

use crate::models::Attrs;

#[derive(Clone, Copy, PartialEq)]
pub enum Ty {
    Int,
    Float,
    Bool,
    Str,
    Obj,
    Arr,
}

#[derive(Clone)]
pub struct F {
    pub key: &'static str,
    ty: Ty,
    required: bool,
    nullable: bool,
    filled: bool,
    min: Option<f64>,
    pattern: Option<&'static str>,
}

pub fn f(key: &'static str, ty: Ty) -> F {
    F { key, ty, required: false, nullable: false, filled: false, min: None, pattern: None }
}

impl F {
    pub fn req(mut self) -> Self {
        self.required = true;
        self
    }
    pub fn null(mut self) -> Self {
        self.nullable = true;
        self
    }
    pub fn filled(mut self) -> Self {
        self.filled = true;
        self
    }
    pub fn min(mut self, m: f64) -> Self {
        self.min = Some(m);
        self
    }
    pub fn re(mut self, p: &'static str) -> Self {
        self.pattern = Some(p);
        self
    }
}

pub const MAC: &str = r"^[0-9A-F]{2}(:[0-9A-F]{2}){5}$";
pub const SEMVER: &str = r"^\d+\.\d+\.\d+$";

fn coerce(v: &Value, ty: Ty) -> Result<Value, &'static str> {
    match ty {
        Ty::Int => match v {
            Value::Number(n) if n.is_i64() || n.is_u64() => Ok(v.clone()),
            Value::Number(n) => n.as_f64().filter(|f| f.fract() == 0.0).map(|f| Value::from(f as i64)).ok_or("must be an integer"),
            Value::String(s) => s.trim().parse::<i64>().map(Value::from).map_err(|_| "must be an integer"),
            _ => Err("must be an integer"),
        },
        Ty::Float => match v {
            Value::Number(n) => n.as_f64().map(Value::from).ok_or("must be a float"),
            Value::String(s) => s.trim().parse::<f64>().ok().filter(|f| f.is_finite()).map(Value::from).ok_or("must be a float"),
            _ => Err("must be a float"),
        },
        Ty::Bool => match v {
            Value::Bool(_) => Ok(v.clone()),
            Value::Number(n) if n.as_i64() == Some(1) => Ok(true.into()),
            Value::Number(n) if n.as_i64() == Some(0) => Ok(false.into()),
            Value::String(s) => match s.to_lowercase().as_str() {
                "true" | "1" | "on" | "t" | "yes" | "y" => Ok(true.into()),
                "false" | "0" | "off" | "f" | "no" | "n" => Ok(false.into()),
                _ => Err("must be boolean"),
            },
            _ => Err("must be boolean"),
        },
        Ty::Str => v.is_string().then(|| v.clone()).ok_or("must be a string"),
        Ty::Obj => v.is_object().then(|| v.clone()).ok_or("must be a hash"),
        Ty::Arr => v.is_array().then(|| v.clone()).ok_or("must be an array"),
    }
}

fn check_one(field: &F, v: &Value) -> Result<Value, String> {
    // Params treats "" as nil for non-string types.
    let blank = v.is_null() || (field.ty != Ty::Str && v.as_str().is_some_and(str::is_empty));
    if blank {
        return if field.nullable { Ok(Value::Null) } else { Err("must be filled".into()) };
    }
    let out = coerce(v, field.ty).map_err(str::to_owned)?;
    let empty = out.as_str().is_some_and(|s| s.trim().is_empty()) || out.as_array().is_some_and(Vec::is_empty);
    if field.filled && empty {
        return Err("must be filled".into());
    }
    if let (Some(min), Some(n)) = (field.min, out.as_f64())
        && n < min
    {
        return Err(format!("must be greater than or equal to {min}"));
    }
    if let (Some(p), Some(s)) = (field.pattern, out.as_str())
        && !regex::Regex::new(p).expect("static pattern").is_match(s)
    {
        return Err("is in invalid format".into());
    }
    Ok(out)
}

/// Validate `input` against `fields`. Unknown keys are dropped. Errors: `{key: ["msg"]}`.
pub fn check(input: &Value, fields: &[F]) -> Result<Attrs, Map<String, Value>> {
    let empty = Map::new();
    let obj = input.as_object().unwrap_or(&empty);
    let mut out = Attrs::new();
    let mut errors = Map::new();
    for fl in fields {
        match obj.get(fl.key) {
            None if fl.required => {
                errors.insert(fl.key.into(), serde_json::json!(["is missing"]));
            }
            None => {}
            Some(v) => match check_one(fl, v) {
                Ok(v) => {
                    out.insert(fl.key.into(), v);
                }
                Err(m) => {
                    errors.insert(fl.key.into(), serde_json::json!([m]));
                }
            },
        }
    }
    if errors.is_empty() { Ok(out) } else { Err(errors) }
}

/// Fetch the wrapped root hash (`{"device": {...}}`). Missing/empty root -> `{root: ["must be filled"]}`.
pub fn root<'a>(body: &'a Value, key: &str) -> Result<&'a Value, Value> {
    match body.get(key) {
        Some(v) if v.as_object().is_some_and(|m| !m.is_empty()) => Ok(v),
        _ => Err(serde_json::json!({ key: ["must be filled"] })),
    }
}

/// Nest field errors under the root key, as Dry does for nested schemas.
pub fn nest(key: &str, errors: Map<String, Value>) -> Value {
    serde_json::json!({ key: errors })
}

/// Parse a time-of-day (`HH:MM[:SS]`) into the stored `HH:MM:SS`.
pub fn time_of_day(s: &str) -> Option<String> {
    chrono::NaiveTime::parse_from_str(s, "%H:%M:%S").or_else(|_| chrono::NaiveTime::parse_from_str(s, "%H:%M")).ok().map(|t| t.format("%H:%M:%S").to_string())
}

/// Parse a timestamp (RFC 3339 or `YYYY-MM-DD HH:MM[:SS]`) into the stored UTC `YYYY-MM-DD HH:MM:SS`.
pub fn timestamp(s: &str) -> Option<String> {
    use chrono::{DateTime, NaiveDateTime};
    if let Ok(d) = DateTime::parse_from_rfc3339(s) {
        return Some(d.naive_utc().format("%Y-%m-%d %H:%M:%S").to_string());
    }
    ["%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%d %H:%M"]
        .iter()
        .find_map(|f| NaiveDateTime::parse_from_str(s, f).ok())
        .map(|d| d.format("%Y-%m-%d %H:%M:%S").to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn coerces_and_reports() {
        let fields = [f("a", Ty::Int).req(), f("b", Ty::Bool), f("c", Ty::Str).re(MAC), f("d", Ty::Float).min(0.0)];
        let ok = check(&json!({"a":"3","b":"off","d":"1.5","zz":1}), &fields).unwrap();
        assert_eq!(ok["a"], 3);
        assert_eq!(ok["b"], false);
        assert!(!ok.contains_key("zz"));
        let e = check(&json!({"b":"x","c":"nope","d":-1}), &fields).unwrap_err();
        assert_eq!(e["a"][0], "is missing");
        assert_eq!(e["b"][0], "must be boolean");
        assert_eq!(e["c"][0], "is in invalid format");
        assert_eq!(e["d"][0], "must be greater than or equal to 0");
    }
}
