//! MIME-type specific response parsers (Ruby `Aspects::Extensions::Source`). Failures are plain messages.

use quick_xml::{Reader, events::Event};
use serde_json::{Map, Value, json};

fn upcase_first(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

pub fn from_json(body: &[u8]) -> Result<Value, String> {
    let text = String::from_utf8_lossy(body);
    if text.is_empty() {
        return Ok(json!([]));
    }
    serde_json::from_str(&text).map_err(|e| format!("{}.", upcase_first(&e.to_string())))
}

pub fn from_text(body: &[u8]) -> Value {
    Value::Array(String::from_utf8_lossy(body).split_whitespace().map(|s| Value::String(s.to_owned())).collect())
}

pub fn from_csv(body: &[u8]) -> Result<Value, String> {
    let mut rdr = csv::ReaderBuilder::new().flexible(true).from_reader(body);
    let headers = rdr.headers().map_err(|e| e.to_string())?.clone();
    let mut rows = vec![];
    for rec in rdr.records() {
        let rec = rec.map_err(|e| e.to_string())?;
        let row: Map<String, Value> = headers.iter().enumerate().map(|(i, h)| (h.to_owned(), rec.get(i).filter(|v| !v.is_empty()).map_or(Value::Null, |v| Value::String(v.to_owned())))).collect();
        rows.push(Value::Object(row));
    }
    Ok(Value::Array(rows))
}

struct Node {
    name: String,
    attrs: Map<String, Value>,
    children: Vec<(String, Value)>,
    text: String,
}

fn finish(n: Node) -> Value {
    let text = n.text.trim().to_owned();
    if n.attrs.is_empty() && n.children.is_empty() {
        return if text.is_empty() { Value::Null } else { Value::String(text) };
    }
    let mut map = n.attrs;
    for (k, v) in n.children {
        // child values are never arrays themselves, so an existing array is one we built
        match map.remove(&k) {
            None => {
                map.insert(k, v);
            }
            Some(Value::Array(mut a)) => {
                a.push(v);
                map.insert(k, Value::Array(a));
            }
            Some(prev) => {
                map.insert(k, Value::Array(vec![prev, v]));
            }
        }
    }
    if !text.is_empty() {
        map.insert("#text".into(), Value::String(text));
    }
    Value::Object(map)
}

fn open(e: &quick_xml::events::BytesStart) -> Result<Node, String> {
    let mut attrs = Map::new();
    for a in e.attributes() {
        let a = a.map_err(|e| e.to_string())?;
        let v = a.unescape_value().map_err(|e| e.to_string())?;
        attrs.insert(format!("@{}", String::from_utf8_lossy(a.key.as_ref())), Value::String(v.into_owned()));
    }
    Ok(Node { name: String::from_utf8_lossy(e.name().as_ref()).into_owned(), attrs, children: vec![], text: String::new() })
}

/// Nori-style XML to hash: attributes as `@name`, text as `#text` (or the bare string when alone),
/// repeated siblings become arrays, empty elements `null`.
pub fn from_xml(body: &[u8]) -> Result<Value, String> {
    let text = String::from_utf8_lossy(body);
    let mut reader = Reader::from_str(&text);
    let mut stack: Vec<Node> = vec![];
    let mut root: Option<(String, Value)> = None;
    let mut attach = |stack: &mut Vec<Node>, n: Node| {
        let name = n.name.clone();
        let v = finish(n);
        match stack.last_mut() {
            Some(p) => p.children.push((name, v)),
            None => root = Some((name, v)),
        }
    };
    loop {
        match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(e) => stack.push(open(&e)?),
            Event::Empty(e) => attach(&mut stack, open(&e)?),
            Event::End(_) => {
                let n = stack.pop().ok_or("Unbalanced XML")?;
                attach(&mut stack, n);
            }
            Event::Text(t) => {
                if let Some(n) = stack.last_mut() {
                    n.text.push_str(&t.unescape().map_err(|e| e.to_string())?);
                }
            }
            Event::CData(t) => {
                if let Some(n) = stack.last_mut() {
                    n.text.push_str(&String::from_utf8_lossy(&t.into_inner()));
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if !stack.is_empty() {
        return Err("Unexpected end of XML".into());
    }
    Ok(match root {
        Some((k, v)) => json!({ k: v }),
        None => json!([]),
    })
}

/// iCalendar text to calendar hashes (see [`super::ical`]).
pub fn from_calendar(body: &[u8]) -> Result<Value, String> {
    super::ical::from_ical(body)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_empty_and_error() {
        assert_eq!(from_json(b"").unwrap(), json!([]));
        assert!(from_json(b"{").unwrap_err().ends_with('.'));
    }

    #[test]
    fn csv_rows() {
        assert_eq!(from_csv(b"a,b\n1,\n").unwrap(), json!([{"a": "1", "b": null}]));
    }

    #[test]
    fn xml_nori_shape() {
        let v = from_xml(b"<r><i id=\"1\">x</i><i>y</i><e/></r>").unwrap();
        assert_eq!(v, json!({"r": {"i": [{"@id": "1", "#text": "x"}, "y"], "e": null}}));
        assert_eq!(from_xml(b"").unwrap(), json!([]));
    }

    #[test]
    fn calendar_events() {
        let ics = "BEGIN:VCALENDAR\nVERSION:2.0\nBEGIN:VEVENT\nUID:1\nSUMMARY:Hi\nDTSTART:20250101T100000Z\nEND:VEVENT\nEND:VCALENDAR\n";
        let v = from_calendar(ics.as_bytes()).unwrap();
        assert_eq!(v[0]["version"], "2.0");
        assert_eq!(v[0]["events"][0]["summary"], "Hi");
        assert_eq!(v[0]["events"][0]["start_at"], "2025-01-01T10:00:00+00:00");
    }
}
