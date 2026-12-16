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
        let row: Map<String, Value> = headers
            .iter()
            .enumerate()
            .map(|(i, h)| (h.to_owned(), rec.get(i).filter(|v| !v.is_empty()).map_or(Value::Null, |v| Value::String(v.to_owned()))))
            .collect();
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

struct Prop {
    name: String,
    value: String,
}

fn unfold(text: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for line in text.lines() {
        match line.strip_prefix([' ', '\t']) {
            Some(rest) if !out.is_empty() => out.last_mut().unwrap().push_str(rest),
            _ => out.push(line.to_owned()),
        }
    }
    out
}

fn parse_prop(line: &str) -> Option<Prop> {
    let (head, value) = line.split_once(':')?;
    let name = head.split_once(';').map_or(head, |(n, _)| n);
    Some(Prop { name: name.to_ascii_uppercase(), value: value.replace("\\n", "\n").replace("\\,", ",").replace("\\;", ";").replace("\\\\", "\\") })
}

/// iCalendar date/date-time to RFC 3339 (floating and zoned times are taken as UTC).
fn rfc3339(v: &str) -> Value {
    let v = v.trim().trim_end_matches('Z');
    let parsed = if v.len() == 8 {
        chrono::NaiveDate::parse_from_str(v, "%Y%m%d").ok().and_then(|d| d.and_hms_opt(0, 0, 0))
    } else {
        chrono::NaiveDateTime::parse_from_str(v, "%Y%m%dT%H%M%S").ok()
    };
    parsed.map_or(Value::Null, |d| Value::String(d.and_utc().to_rfc3339()))
}

fn rrule(v: &str) -> Value {
    Value::Object(v.split(';').filter_map(|kv| kv.split_once('=')).map(|(k, v)| (k.to_ascii_lowercase(), Value::String(v.to_owned()))).collect())
}

fn event_to_h(props: &[Prop]) -> Value {
    let first = |n: &str| props.iter().find(|p| p.name == n);
    let s = |n: &str| Value::String(first(n).map(|p| p.value.clone()).unwrap_or_default());
    let all = |n: &str| Value::Array(props.iter().filter(|p| p.name == n).map(|p| Value::String(p.value.clone())).collect());
    let split = |n: &str, f: fn(&str) -> Value| Value::Array(props.iter().filter(|p| p.name == n).flat_map(|p| p.value.split(',').map(f)).collect());
    let date = |n: &str| first(n).map_or(Value::Null, |p| rfc3339(&p.value));
    let int = |n: &str| json!(first(n).and_then(|p| p.value.trim().parse::<i64>().ok()).unwrap_or(0));
    let geo: Vec<Value> = first("GEO").map(|p| p.value.split(';').filter_map(|x| x.parse::<f64>().ok()).map(|f| json!(f)).collect()).unwrap_or_default();
    json!({
        "alarm": {},
        "attachments": all("ATTACH"),
        "attendees": all("ATTENDEE"),
        "categories": split("CATEGORIES", |v| Value::String(v.to_owned())),
        "classification": s("CLASS"),
        "color": s("COLOR"),
        "comments": all("COMMENT"),
        "contacts": all("CONTACT"),
        "created_at": date("CREATED"),
        "description": s("DESCRIPTION"),
        "duration": {},
        "end_at": date("DTEND"),
        "exceptions": split("EXDATE", rfc3339),
        "geocoordinates": geo,
        "images": all("IMAGE"),
        "location": s("LOCATION"),
        "name": s("NAME"),
        "organizer": s("ORGANIZER"),
        "priority": int("PRIORITY"),
        "recurrence_id": date("RECURRENCE-ID"),
        "recurrence_rule": props.iter().filter(|p| p.name == "RRULE").map(|p| rrule(&p.value)).collect::<Vec<_>>(),
        "recurrences": split("RDATE", rfc3339),
        "related_to": all("RELATED-TO"),
        "request_status": all("REQUEST-STATUS"),
        "resources": all("RESOURCES"),
        "sequence": int("SEQUENCE"),
        "start_at": date("DTSTART"),
        "status": s("STATUS"),
        "summary": s("SUMMARY"),
        "synced_at": date("DTSTAMP"),
        "time_transparency": s("TRANSP"),
        "uid": s("UID"),
        "updated_at": date("LAST-MODIFIED"),
        "url": s("URL"),
    })
}

/// iCalendar text to a list of calendar hashes (Ruby `Icalendar::Parser#parse.map(&:to_h)`; common fields only,
/// `alarm`/`duration`/`timezone`/`refresh_interval` are left empty).
pub fn from_calendar(body: &[u8]) -> Result<Value, String> {
    let text = String::from_utf8_lossy(body);
    let mut calendars = vec![];
    let mut cal: Option<(Vec<Prop>, Vec<Value>)> = None;
    let mut event: Option<Vec<Prop>> = None;
    let mut depth = 0usize; // nested components (VALARM, VTIMEZONE...) are skipped
    for line in unfold(&text) {
        let Some(p) = parse_prop(&line) else { continue };
        match (p.name.as_str(), p.value.as_str()) {
            ("BEGIN", "VCALENDAR") => cal = Some((vec![], vec![])),
            ("END", "VCALENDAR") => {
                let (props, events) = cal.take().ok_or("Unbalanced VCALENDAR")?;
                let s = |n: &str| Value::String(props.iter().find(|p| p.name == n).map(|p| p.value.clone()).unwrap_or_default());
                calendars.push(json!({
                    "categories": [], "color": s("COLOR"), "description": [], "events": events, "images": [], "ip_method": s("METHOD"),
                    "name": s("NAME"), "product_identifier": s("PRODID"), "refresh_interval": {}, "scale": s("CALSCALE"), "source": s("SOURCE"),
                    "timezone": {}, "uid": s("UID"), "updated_at": props.iter().find(|p| p.name == "LAST-MODIFIED").map_or(Value::Null, |p| rfc3339(&p.value)),
                    "url": s("URL"), "version": s("VERSION"),
                }));
            }
            ("BEGIN", "VEVENT") if cal.is_some() => event = Some(vec![]),
            ("END", "VEVENT") => {
                if let (Some(e), Some(c)) = (event.take(), cal.as_mut()) {
                    c.1.push(event_to_h(&e));
                }
            }
            ("BEGIN", _) => depth += 1,
            ("END", _) => depth = depth.saturating_sub(1),
            _ if depth > 0 => {}
            _ => match (&mut event, &mut cal) {
                (Some(e), _) => e.push(p),
                (None, Some(c)) => c.0.push(p),
                _ => {}
            },
        }
    }
    Ok(Value::Array(calendars))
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
