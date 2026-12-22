//! Liquid templating with the trmnl/terminus extension filters (spec jobs.md §4.1).
//! `{% template name %}...{% endtemplate %}` blocks are hoisted into partials usable via `{% render 'name' %}`.
use std::fmt;

use anyhow::{Result, anyhow};
use chrono::{DateTime, Datelike, NaiveDate, NaiveDateTime, TimeZone, Utc};
use liquid::partials::{EagerCompiler, InMemorySource};
use liquid_core::parser::{FilterArguments, ParameterReflection};
use liquid_core::{Display_filter, Expression, Filter, FilterReflection, ParseFilter, Runtime, Value, ValueView};
use rand::Rng;
use serde_json::{Value as J, json};

type F = fn(&J, &[J]) -> std::result::Result<J, String>;

#[derive(Clone)]
struct Parse(&'static str, F);

impl FilterReflection for Parse {
    fn name(&self) -> &str {
        self.0
    }
    fn description(&self) -> &str {
        "terminus filter"
    }
    fn positional_parameters(&self) -> &'static [ParameterReflection] {
        &[]
    }
    fn keyword_parameters(&self) -> &'static [ParameterReflection] {
        &[]
    }
}

impl ParseFilter for Parse {
    fn parse(&self, arguments: FilterArguments) -> liquid_core::Result<Box<dyn Filter>> {
        Ok(Box::new(Run { name: self.0, f: self.1, args: arguments.positional.collect() }))
    }
    fn reflection(&self) -> &dyn FilterReflection {
        self
    }
}

#[derive(Debug, Display_filter)]
#[name = "terminus_filter"]
struct Run {
    name: &'static str,
    f: F,
    args: Vec<Expression>,
}

impl fmt::Debug for Parse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl Filter for Run {
    fn evaluate(&self, input: &dyn ValueView, runtime: &dyn Runtime) -> liquid_core::Result<Value> {
        let to_j = |v: &dyn ValueView| serde_json::to_value(v.to_value()).unwrap_or(J::Null);
        let args = self.args.iter().map(|e| Ok(to_j(&e.evaluate(runtime)?))).collect::<liquid_core::Result<Vec<_>>>()?;
        let out = (self.f)(&to_j(input), &args).map_err(|e| liquid_core::Error::with_msg(format!("{}: {e}", self.name)))?;
        liquid_core::model::to_value(&out).map_err(|e| liquid_core::Error::with_msg(e.to_string()))
    }
}

fn s(v: &J) -> String {
    match v {
        J::String(s) => s.clone(),
        J::Null => String::new(),
        o => o.to_string(),
    }
}

fn int(v: &J) -> i64 {
    match v {
        J::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)).unwrap_or(0),
        J::String(t) => t.trim().parse::<f64>().map(|f| f as i64).unwrap_or(0),
        _ => 0,
    }
}

fn arg(a: &[J], i: usize) -> Option<&J> {
    a.get(i).filter(|v| !v.is_null())
}

fn arg_s(a: &[J], i: usize, d: &str) -> String {
    arg(a, i).map(s).unwrap_or_else(|| d.to_owned())
}

fn parse_time(v: &J) -> std::result::Result<DateTime<Utc>, String> {
    let t = s(v);
    let t = t.trim();
    if t == "now" || t == "today" {
        return Ok(Utc::now());
    }
    if !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()) {
        return Utc.timestamp_opt(t.parse().map_err(|_| "bad timestamp")?, 0).single().ok_or_else(|| "bad timestamp".to_owned());
    }
    if let Ok(d) = DateTime::parse_from_rfc3339(t).or_else(|_| DateTime::parse_from_rfc2822(t)) {
        return Ok(d.with_timezone(&Utc));
    }
    for f in ["%Y-%m-%d %H:%M:%S", "%Y-%m-%dT%H:%M:%S", "%Y-%m-%d %H:%M", "%Y/%m/%d %H:%M:%S"] {
        if let Ok(d) = NaiveDateTime::parse_from_str(t, f) {
            return Ok(d.and_utc());
        }
    }
    for f in ["%Y-%m-%d", "%Y/%m/%d", "%d %b %Y", "%B %d, %Y"] {
        if let Ok(d) = NaiveDate::parse_from_str(t, f) {
            return Ok(d.and_hms_opt(0, 0, 0).unwrap().and_utc());
        }
    }
    Err(format!("no time information in {t:?}"))
}

fn delimit(v: &str, group: &str, sep: &str) -> String {
    let ok = {
        let b = v.strip_prefix('-').unwrap_or(v);
        let (i, f) = b.split_once('.').map_or((b, None), |(i, f)| (i, Some(f)));
        !i.is_empty() && i.bytes().all(|c| c.is_ascii_digit()) && f.is_none_or(|f| !f.is_empty() && f.bytes().all(|c| c.is_ascii_digit()))
    };
    if !ok {
        return v.to_owned();
    }
    let (neg, b) = v.strip_prefix('-').map_or(("", v), |r| ("-", r));
    let (int_part, frac) = b.split_once('.').map_or((b, None), |(i, f)| (i, Some(f)));
    let mut out = String::new();
    for (i, c) in int_part.chars().enumerate() {
        if i > 0 && (int_part.len() - i) % 3 == 0 {
            out.push_str(group);
        }
        out.push(c);
    }
    format!("{neg}{out}{}", frac.map(|f| format!("{sep}{f}")).unwrap_or_default())
}

fn named_format(name: &str) -> Option<&'static str> {
    Some(match name {
        "default" => "%Y-%m-%d",
        "short" => "%b %d",
        "long" => "%B %d, %Y",
        _ => return None,
    })
}

fn operand(tok: &str, var: &str, item: &J) -> J {
    let t = tok.trim();
    if let Some(q) = t.strip_prefix('\'').and_then(|x| x.strip_suffix('\'')).or_else(|| t.strip_prefix('"').and_then(|x| x.strip_suffix('"'))) {
        return json!(q);
    }
    match t {
        "true" => return json!(true),
        "false" => return json!(false),
        "nil" | "null" => return J::Null,
        _ => {}
    }
    if let Ok(n) = t.parse::<f64>() {
        return json!(n);
    }
    let mut path = t.split('.');
    if path.next() != Some(var) {
        return J::Null;
    }
    path.fold(item.clone(), |cur, k| cur.get(k).cloned().or_else(|| k.parse::<usize>().ok().and_then(|i| cur.get(i).cloned())).unwrap_or(J::Null))
}

fn compare(l: &J, op: &str, r: &J) -> bool {
    let num = |v: &J| match v {
        J::Number(n) => n.as_f64(),
        J::String(t) => t.trim().parse().ok(),
        _ => None,
    };
    match op {
        "==" => l == r || matches!((num(l), num(r)), (Some(a), Some(b)) if a == b),
        "!=" | "<>" => !compare(l, "==", r),
        "contains" => match l {
            J::String(t) => t.contains(&s(r)),
            J::Array(a) => a.contains(r),
            _ => false,
        },
        _ => match (num(l), num(r)) {
            (Some(a), Some(b)) => match op {
                ">" => a > b,
                ">=" => a >= b,
                "<" => a < b,
                "<=" => a <= b,
                _ => false,
            },
            _ => false,
        },
    }
}

/// Evaluate a Liquid condition (`and`/`or` chains of comparisons or truthy operands) for one item.
fn condition(expr: &str, var: &str, item: &J) -> bool {
    let re = regex::Regex::new(r"\s(==|!=|<>|>=|<=|>|<|contains)\s").unwrap();
    // Liquid evaluates `and`/`or` right to left without precedence; `or` binds loosest here, like Shopify's parser.
    expr.split(" or ").any(|part| {
        part.split(" and ").all(|c| match re.find(c) {
            Some(m) => compare(&operand(&c[..m.start()], var, item), m.as_str().trim(), &operand(&c[m.end()..], var, item)),
            None => !matches!(operand(c, var, item), J::Null | J::Bool(false)),
        })
    })
}

/// Minimal English pluralizer (Laravel `Str::plural` for the common regular forms).
fn plural(w: &str) -> String {
    let lower = w.to_lowercase();
    let vowel_y = |l: &str| l.len() > 1 && l.ends_with('y') && !matches!(l.as_bytes()[l.len() - 2], b'a' | b'e' | b'i' | b'o' | b'u');
    if ["s", "x", "z", "ch", "sh"].iter().any(|e| lower.ends_with(e)) {
        format!("{w}es")
    } else if vowel_y(&lower) {
        format!("{}ies", &w[..w.len() - 1])
    } else {
        format!("{w}s")
    }
}

const FILTERS: &[(&str, F)] = &[
    ("append_random", |v, a| Ok(json!(format!("{}{}{:04x}", s(v), arg_s(a, 0, ""), rand::rng().random::<u16>())))),
    ("days_ago", |v, a| {
        let tz: chrono_tz::Tz = arg_s(a, 0, "Etc/UTC").parse().map_err(|_| "unknown time zone")?;
        Ok(json!((Utc::now().with_timezone(&tz).date_naive() - chrono::Duration::days(int(v))).to_string()))
    }),
    ("find_by", |v, a| {
        let (k, want) = (arg_s(a, 0, ""), a.get(1).cloned().unwrap_or(J::Null));
        Ok(v.as_array().and_then(|l| l.iter().find(|e| e.get(&k) == Some(&want)).cloned()).unwrap_or(J::Null))
    }),
    ("group_by", |v, a| {
        let k = arg_s(a, 0, "");
        let mut m = serde_json::Map::new();
        for e in v.as_array().into_iter().flatten() {
            let key = s(e.get(&k).unwrap_or(&J::Null));
            m.entry(key).or_insert_with(|| json!([])).as_array_mut().unwrap().push(e.clone());
        }
        Ok(J::Object(m))
    }),
    ("l_date", |v, a| {
        if s(v).trim().is_empty() {
            return Ok(v.clone());
        }
        let t = parse_time(v)?;
        let f = arg_s(a, 0, "default");
        let f = if f.contains('%') { f } else { named_format(&f).ok_or("unknown format")?.to_owned() };
        Ok(json!(t.format(&f).to_string()))
    }),
    ("l_word", |v, _| Ok(v.clone())),
    ("map_to_i", |v, _| Ok(json!(v.as_array().into_iter().flatten().map(int).collect::<Vec<_>>()))),
    ("markdown_to_html", |v, _| {
        let mut out = String::new();
        pulldown_cmark::html::push_html(&mut out, pulldown_cmark::Parser::new(&s(v)));
        Ok(json!(out))
    }),
    ("number_to_currency", |v, a| {
        let (unit, group, sep) = (arg_s(a, 0, "$"), arg_s(a, 1, ","), arg_s(a, 2, "."));
        let precision = arg(a, 3).map(int).unwrap_or(2);
        let r = delimit(&s(v), &group, &sep);
        let (d, c) = r.split_once(sep.as_str()).unwrap_or((&r, ""));
        Ok(json!(if precision <= 0 {
            format!("{unit}{d}")
        } else {
            let p = precision as usize;
            format!("{unit}{d}{sep}{:0<p$}", c.chars().take(p).collect::<String>())
        }))
    }),
    ("number_with_delimiter", |v, a| Ok(json!(delimit(&s(v), &arg_s(a, 0, ","), &arg_s(a, 1, "."))))),
    ("ordinalize", |v, a| {
        let t = parse_time(v)?;
        let d = t.day();
        let suffix = if (11..=13).contains(&(d % 100)) {
            "th"
        } else {
            match d % 10 {
                1 => "st",
                2 => "nd",
                3 => "rd",
                _ => "th",
            }
        };
        Ok(json!(t.format(&arg_s(a, 0, "").replace("<<ordinal_day>>", &format!("{d}{suffix}"))).to_string()))
    }),
    ("qr_code", |v, a| {
        use qrcode::{EcLevel, QrCode, render::svg};
        let size = arg(a, 0).map(int).unwrap_or(11).max(1) as u32;
        let level = match arg_s(a, 1, "").to_lowercase().as_str() {
            "l" => EcLevel::L,
            "m" => EcLevel::M,
            "q" => EcLevel::Q,
            _ => EcLevel::H,
        };
        let code = QrCode::with_error_correction_level(s(v), level).map_err(|e| e.to_string())?;
        let svg = code.render::<svg::Color>().module_dimensions(size, size).dark_color(svg::Color("#000")).light_color(svg::Color("#fff")).build();
        let svg = svg.replacen("<svg ", "<svg class=\"qr-code\" shape-rendering=\"crispEdges\" ", 1);
        Ok(json!(if arg_s(a, 2, "responsive") == "responsive" { svg } else { svg.replace(" viewBox=", " data-viewbox=") }))
    }),
    ("random_number", |_, a| {
        let (min, max) = (arg(a, 0).map(int), arg(a, 1).map(int));
        let (lo, hi) = match (min, max) {
            (None, _) => (0, 100),
            (Some(m), None) => (0, m),
            (Some(a), Some(b)) => (a.min(b), a.max(b)),
        };
        Ok(json!(rand::rng().random_range(lo..=hi)))
    }),
    // `<`, `>`, `&` only occur inside JSON strings, so escaping them keeps the value while making `{{ x | json }}` safe in `<script>`.
    ("json", |v, _| {
        let out = serde_json::to_string(v).map_err(|e| e.to_string())?;
        Ok(json!(out.replace('<', "\\u003c").replace('>', "\\u003e").replace('&', "\\u0026").replace('\u{2028}', "\\u2028").replace('\u{2029}', "\\u2029")))
    }),
    ("parse_json", |v, _| Ok(serde_json::from_str::<J>(&s(v)).unwrap_or(J::Null))),
    ("urlEncode", |v, _| Ok(json!(serde_urlencoded::to_string([("", s(v))]).unwrap_or_default().trim_start_matches('=').replace('+', "%20")))),
    ("strip_html", |v, _| Ok(json!(regex::Regex::new(r"(?s)<[^>]*>").unwrap().replace_all(&s(v), "")))),
    ("pluralize", |v, a| {
        let n = arg(a, 0).map_or(2, int);
        let w = s(v);
        Ok(json!(if n == 1 { format!("{n} {w}") } else { format!("{n} {}", plural(&w)) }))
    }),
    ("where_exp", |v, a| {
        let (var, expr) = (arg_s(a, 0, ""), arg_s(a, 1, ""));
        Ok(match v {
            J::Array(l) => J::Array(l.iter().filter(|i| condition(&expr, &var, i)).cloned().collect()),
            J::Object(m) => J::Array(m.values().filter(|i| condition(&expr, &var, i)).cloned().collect()),
            J::String(t) => json!([t]),
            _ => json!([]),
        })
    }),
    ("sample", |v, _| {
        let l = v.as_array().map(Vec::as_slice).unwrap_or_default();
        Ok(if l.is_empty() { J::Null } else { l[rand::rng().random_range(0..l.len())].clone() })
    }),
];

/// Hoists `{% template name %}body{% endtemplate %}` blocks into partials.
fn hoist_templates(src: &str) -> (String, Vec<(String, String)>) {
    let re = regex::Regex::new(r#"(?s)\{%-?\s*template\s+['"]?([\w./-]+)['"]?\s*-?%\}(.*?)\{%-?\s*endtemplate\s*-?%\}"#).unwrap();
    let parts = re.captures_iter(src).map(|c| (c[1].to_owned(), c[2].to_owned())).collect();
    (re.replace_all(src, "").into_owned(), parts)
}

/// Render `template` with `ctx` (a JSON object).
pub fn render(template: &str, ctx: &J) -> Result<String> {
    let (mut src, partials) = hoist_templates(template);
    let mut source = InMemorySource::new();
    for (n, b) in partials {
        source.add(n, b);
    }
    let mut builder = liquid::ParserBuilder::with_stdlib();
    for (n, f) in FILTERS {
        builder = builder.filter(Parse(n, *f));
    }
    let parser = builder.partials(EagerCompiler::new(source)).build().map_err(|e| anyhow!("{e}"))?;
    // Ruby Liquid is lenient: undefined variables/indexes render empty. liquid-rs errors instead,
    // so on each reported miss either register the path as null or, under a null parent, rewrite
    // the expression to `nil` (keeping `{% if parent %}` falsy), then retry.
    let mut ctx = ctx.clone();
    for _ in 0..200 {
        let tpl = parser.parse(&src).map_err(|e| anyhow!("{e}"))?;
        let globals = liquid::model::to_object(&ctx).unwrap_or_default();
        let msg = match tpl.render(&globals) {
            Ok(out) => return Ok(out),
            Err(e) => e.to_string(),
        };
        let progressed = if msg.contains("Unknown index") && null_parent(&ctx, &msg) {
            nil_expr(&mut src, &msg)
        } else if msg.contains("Unknown variable") || msg.contains("Unknown index") {
            // assigned/captured locals are not in ctx, so filling ctx cannot help: nil the expression
            (msg.contains("Unknown index") && nil_expr(&mut src, &msg)) || fill_missing(&mut ctx, &msg)
        } else {
            false
        };
        if !progressed {
            return Err(anyhow!("{msg}"));
        }
    }
    Err(anyhow!("too many undefined variables"))
}

fn null_parent(ctx: &J, msg: &str) -> bool {
    let Some(v) = ctx_field(msg, "variable") else { return false };
    let mut cur = ctx;
    for seg in v.split('.') {
        cur = match cur {
            J::Object(m) => match m.get(seg) {
                Some(c) => c,
                None => return false,
            },
            J::Array(a) => match seg.parse::<usize>().ok().and_then(|i| a.get(i)) {
                Some(c) => c,
                None => return false,
            },
            _ => return false,
        };
    }
    cur.is_null()
}

// shortcut: only dotted paths (a.b.c) are rewritten under a null parent, not a[0].b; fails with the liquid error otherwise.
fn nil_expr(src: &mut String, msg: &str) -> bool {
    let (Some(v), Some(i)) = (ctx_field(msg, "variable"), ctx_field(msg, "requested index")) else { return false };
    let path = format!("(?:{}|{})", regex::escape(&format!("{v}.{i}")), regex::escape(&format!("{v}[{i}]")));
    let re = regex::Regex::new(&format!(r"(?:^|[^\w.\-])({path}(?:\.[\w-]+)*)(?:[^\w\-]|$)")).unwrap();
    let Some(m) = re.captures(src).and_then(|c| c.get(1)) else { return false };
    src.replace_range(m.range(), "nil");
    true
}

fn ctx_field<'a>(msg: &'a str, key: &str) -> Option<&'a str> {
    msg.lines().find_map(|l| l.trim().strip_prefix(key)?.strip_prefix('='))
}

/// Sets the missing path named by a liquid error to null; false if no progress is possible.
fn fill_missing(ctx: &mut J, msg: &str) -> bool {
    let (mut path, last): (Vec<&str>, &str) = if msg.contains("Unknown index") {
        match (ctx_field(msg, "variable"), ctx_field(msg, "requested index")) {
            (Some(v), Some(i)) => (v.split('.').collect(), i),
            _ => return false,
        }
    } else {
        match ctx_field(msg, "requested variable") {
            Some(v) => (vec![], v),
            None => return false,
        }
    };
    path.push(last);
    let mut cur = ctx;
    for (n, seg) in path.iter().enumerate() {
        let end = n + 1 == path.len();
        if cur.is_null() {
            *cur = J::Object(Default::default());
        }
        cur = match cur {
            J::Object(m) if end => return m.insert((*seg).to_owned(), J::Null).is_none(),
            J::Object(m) => m.entry((*seg).to_owned()).or_insert(J::Null),
            J::Array(a) => match seg.parse::<usize>() {
                Ok(i) if i < 1000 => {
                    let grew = i >= a.len();
                    if grew {
                        a.resize(i + 1, J::Null);
                    }
                    if end {
                        return grew;
                    }
                    &mut a[i]
                }
                _ => return false,
            },
            _ => return false,
        };
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(t: &str, c: J) -> String {
        render(t, &c).unwrap()
    }

    #[test]
    fn currency_and_delimiter() {
        assert_eq!(r("{{ 1234567.891 | number_with_delimiter }}", json!({})), "1,234,567.891");
        assert_eq!(r("{{ 1234.5 | number_to_currency }}", json!({})), "$1,234.50");
        assert_eq!(r("{{ 'abc' | number_with_delimiter }}", json!({})), "abc");
        assert_eq!(r("{{ 12.999 | number_to_currency: '€', '.', ',', 0 }}", json!({})), "€12");
    }

    #[test]
    fn collections() {
        let c = json!({"l": [{"a": 1, "n": "x"}, {"a": 2, "n": "y"}]});
        assert_eq!(r("{% assign f = l | find_by: 'a', 2 %}{{ f.n }}", c.clone()), "y");
        assert_eq!(r("{% assign g = l | group_by: 'n' %}{{ g.x[0].a }}", c), "1");
        assert_eq!(r("{{ '1,2' | split: ',' | map_to_i | join: '-' }}", json!({})), "1-2");
    }

    #[test]
    fn larapaper_extras() {
        let c = json!({"l": [{"a": 1}, {"a": 5}], "o": {"k": [1, "x"]}});
        assert_eq!(r("{{ o | json }}", c.clone()), r#"{"k":[1,"x"]}"#);
        assert_eq!(r("{{ s | json }}", json!({"s": "</script><b>&"})), r#""\u003c/script\u003e\u003cb\u003e\u0026""#);
        assert_eq!(r("{% assign p = '{\"a\":[1,2]}' | parse_json %}{{ p.a[1] }}", json!({})), "2");
        assert_eq!(r("{{ 'a b&c/d' | urlEncode }}", json!({})), "a%20b%26c%2Fd");
        assert_eq!(r("{{ '<p>Hi <b>there</b></p>' | strip_html }}", json!({})), "Hi there");
        assert_eq!(r("{{ 'box' | pluralize: 1 }}|{{ 'box' | pluralize: 3 }}|{{ 'city' | pluralize }}", json!({})), "1 box|3 boxes|2 cities");
        assert_eq!(r("{% assign w = l | where_exp: 'i', 'i.a > 2' %}{{ w | size }}", c), "1");
    }

    #[test]
    fn dates() {
        assert_eq!(r("{{ '2024-03-02' | ordinalize: '%A <<ordinal_day>>' }}", json!({})), "Saturday 2nd");
        assert_eq!(r("{{ '2024-03-12' | ordinalize: '<<ordinal_day>>' }}", json!({})), "12th");
        assert_eq!(r("{{ 0 | l_date: '%Y' }}", json!({})), "1970");
        assert_eq!(r("{{ '' | l_date: '%Y' }}", json!({})), "");
    }

    #[test]
    fn misc() {
        assert!(r("{{ 'a' | append_random: '-' }}", json!({})).len() == 6);
        assert!(r("{{ 'x' | qr_code }}", json!({})).contains("qr-code"));
        assert_eq!(r("{{ 'hi' | markdown_to_html }}", json!({})).trim(), "<p>hi</p>");
        let n: i64 = r("{{ 0 | random_number: 5, 3 }}", json!({})).parse().unwrap();
        assert!((3..=5).contains(&n));
        assert_eq!(r("{{ x }}", json!({"x": 1})), "1");
    }

    #[test]
    fn template_block() {
        assert_eq!(r("{% template card %}<b>{{ n }}</b>{% endtemplate %}{% render 'card', n: 5 %}", json!({})), "<b>5</b>");
    }

    #[test]
    fn parse_error() {
        assert!(render("{% if %}", &json!({})).is_err());
    }

    #[test]
    fn undefined_is_empty() {
        let c = json!({"a": {}, "n": null, "l": [1]});
        assert_eq!(r("[{{ x }}][{{ w.y.z }}][{{ a.b.c }}][{{ n.b }}][{{ l[5] }}]", c.clone()), "[][][][][]");
        assert_eq!(r("{% if user %}yes{% else %}no{% endif %}{{ user.name }}", c.clone()), "no");
        assert_eq!(r("{{ x | default: 'd' }}", c), "d");
    }
}

#[cfg(test)]
mod repro {
    // regression: assigned local missing key
    use super::*;
    #[test]
    fn assign_index_missing() {
        for c in [json!({"source_1": []}), json!({"source_1": {}}), json!({"source_1": null}), json!({}), json!({"source_1": ""})] {
            let r = render("{% assign quote = source_1[0] %}[{{ quote.a }}]", &c);
            assert_eq!(r.unwrap(), "[]", "{c}");
        }
    }
}
