//! iCalendar (`text/calendar`) parser producing Ruby `Icalendar::Parser#parse.map(&:to_h)`-shaped hashes, plus
//! event alarms (`VALARM`), ISO-8601 durations, `TZID` aware dates and the calendar `VTIMEZONE`.

use chrono::{NaiveDate, NaiveDateTime, TimeZone};
use serde_json::{Value, json};

struct Prop {
    name: String,
    params: Vec<(String, String)>,
    value: String,
}

impl Prop {
    fn param(&self, key: &str) -> Option<&str> {
        self.params.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }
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

/// RFC 5545 TEXT unescape in a single pass (`\n`, `\,`, `\;`, `\\`).
fn unescape(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut it = v.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n' | 'N') => out.push('\n'),
            Some(o) => out.push(o),
            None => out.push('\\'),
        }
    }
    out
}

/// Split at the first `:` outside double quotes, and the head at `;` outside quotes.
fn parse_prop(line: &str) -> Option<Prop> {
    let mut quoted = false;
    let colon = line.char_indices().find(|(_, c)| {
        if *c == '"' {
            quoted = !quoted;
        }
        *c == ':' && !quoted
    })?;
    let (head, value) = (&line[..colon.0], &line[colon.0 + 1..]);
    let (mut parts, mut cur, mut q) = (vec![], String::new(), false);
    for c in head.chars() {
        match c {
            '"' => q = !q,
            ';' if !q => parts.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    parts.push(cur);
    let name = parts.remove(0).to_ascii_uppercase();
    let params = parts.iter().filter_map(|p| p.split_once('=')).map(|(k, v)| (k.to_ascii_uppercase(), v.to_owned())).collect();
    Some(Prop { name, params, value: unescape(value) })
}

/// Date/date-time to RFC 3339. `Z` is UTC, `TZID` zones keep their local offset, floating times are taken as UTC.
fn rfc3339_prop(p: &Prop) -> Value {
    let v = p.value.trim();
    let utc = v.ends_with('Z');
    let v = v.trim_end_matches('Z');
    let parsed: Option<NaiveDateTime> =
        if v.len() == 8 { NaiveDate::parse_from_str(v, "%Y%m%d").ok().and_then(|d| d.and_hms_opt(0, 0, 0)) } else { NaiveDateTime::parse_from_str(v, "%Y%m%dT%H%M%S").ok() };
    let Some(d) = parsed else { return Value::Null };
    let tz = (!utc && v.len() != 8).then(|| p.param("TZID").and_then(|z| z.parse::<chrono_tz::Tz>().ok())).flatten();
    match tz {
        Some(tz) => tz.from_local_datetime(&d).earliest().map_or_else(|| Value::String(d.and_utc().to_rfc3339()), |l| Value::String(l.to_rfc3339())),
        None => Value::String(d.and_utc().to_rfc3339()),
    }
}

/// ISO-8601/RFC 5545 duration (`-P1DT2H30M`, `PT15M`, `P2W`) as `(past, weeks, days, hours, minutes, seconds)`.
fn parse_duration(v: &str) -> Option<(bool, i64, i64, i64, i64, i64)> {
    let v = v.trim();
    let (past, v) = match v.as_bytes().first()? {
        b'-' => (true, &v[1..]),
        b'+' => (false, &v[1..]),
        _ => (false, v),
    };
    let rest = v.strip_prefix('P')?;
    let (mut w, mut d, mut h, mut m, mut s) = (0, 0, 0, 0, 0);
    let (mut num, mut time, mut any) = (String::new(), false, false);
    for c in rest.chars() {
        match c {
            'T' => time = true,
            '0'..='9' => num.push(c),
            _ => {
                let n: i64 = std::mem::take(&mut num).parse().ok()?;
                any = true;
                match (c, time) {
                    ('W', false) => w = n,
                    ('D', false) => d = n,
                    ('H', true) => h = n,
                    ('M', true) => m = n,
                    ('S', true) => s = n,
                    _ => return None,
                }
            }
        }
    }
    (any && num.is_empty()).then_some((past, w, d, h, m, s))
}

fn duration_hash(v: &str) -> Value {
    parse_duration(v)
        .map_or_else(|| json!({}), |(past, weeks, days, hours, minutes, seconds)| json!({ "weeks": weeks, "days": days, "hours": hours, "minutes": minutes, "seconds": seconds, "past": past }))
}

fn duration_seconds(v: &str) -> Option<i64> {
    parse_duration(v).map(|(past, w, d, h, m, s)| (if past { -1 } else { 1 }) * (((w * 7 + d) * 24 + h) * 3600 + m * 60 + s))
}

fn rrule(v: &str) -> Value {
    Value::Object(v.split(';').filter_map(|kv| kv.split_once('=')).map(|(k, v)| (k.to_ascii_lowercase(), Value::String(v.to_owned()))).collect())
}

fn alarm_to_h(props: &[Prop]) -> Value {
    let first = |n: &str| props.iter().find(|p| p.name == n);
    let s = |n: &str| Value::String(first(n).map(|p| p.value.clone()).unwrap_or_default());
    let trigger = first("TRIGGER");
    let absolute = trigger.is_some_and(|p| p.param("VALUE") == Some("DATE-TIME"));
    json!({
        "action": s("ACTION"),
        "attendees": props.iter().filter(|p| p.name == "ATTENDEE").map(|p| p.value.clone()).collect::<Vec<_>>(),
        "description": s("DESCRIPTION"),
        "duration": first("DURATION").map_or_else(|| json!({}), |p| duration_hash(&p.value)),
        "repeat": first("REPEAT").and_then(|p| p.value.trim().parse::<i64>().ok()).unwrap_or(0),
        "summary": s("SUMMARY"),
        "trigger": trigger.map_or(Value::Null, |p| Value::String(p.value.clone())),
        "trigger_at": trigger.filter(|_| absolute).map_or(Value::Null, rfc3339_prop),
        "trigger_related": trigger.and_then(|p| p.param("RELATED")).map_or("START", |r| r),
        "trigger_seconds": trigger.filter(|_| !absolute).and_then(|p| duration_seconds(&p.value)),
    })
}

fn event_to_h(props: &[Prop], alarms: &[Vec<Prop>]) -> Value {
    let first = |n: &str| props.iter().find(|p| p.name == n);
    let s = |n: &str| Value::String(first(n).map(|p| p.value.clone()).unwrap_or_default());
    let all = |n: &str| Value::Array(props.iter().filter(|p| p.name == n).map(|p| Value::String(p.value.clone())).collect());
    let split = |n: &str, f: fn(&str) -> Value| Value::Array(props.iter().filter(|p| p.name == n).flat_map(|p| p.value.split(',').map(f)).collect());
    let dates = |n: &str| {
        Value::Array(
            props.iter().filter(|p| p.name == n).flat_map(|p| p.value.split(',').map(|v| rfc3339_prop(&Prop { name: p.name.clone(), params: p.params.clone(), value: v.to_owned() }))).collect(),
        )
    };
    let date = |n: &str| first(n).map_or(Value::Null, rfc3339_prop);
    let int = |n: &str| json!(first(n).and_then(|p| p.value.trim().parse::<i64>().ok()).unwrap_or(0));
    let geo: Vec<Value> = first("GEO").map(|p| p.value.split(';').filter_map(|x| x.parse::<f64>().ok()).map(|f| json!(f)).collect()).unwrap_or_default();
    let alarms: Vec<Value> = alarms.iter().map(|a| alarm_to_h(a)).collect();
    let duration = first("DURATION");
    // DTEND wins; otherwise DTSTART + DURATION.
    let end_at = match (first("DTEND"), first("DTSTART"), duration.and_then(|d| duration_seconds(&d.value))) {
        (Some(e), ..) => rfc3339_prop(e),
        (None, Some(st), Some(secs)) => {
            rfc3339_prop(st).as_str().and_then(|v| chrono::DateTime::parse_from_rfc3339(v).ok()).map_or(Value::Null, |d| Value::String((d + chrono::Duration::seconds(secs)).to_rfc3339()))
        }
        _ => Value::Null,
    };
    json!({
        "alarm": alarms.first().cloned().unwrap_or_else(|| json!({})),
        "alarms": alarms,
        "attachments": all("ATTACH"),
        "attendees": all("ATTENDEE"),
        "categories": split("CATEGORIES", |v| Value::String(v.to_owned())),
        "classification": s("CLASS"),
        "color": s("COLOR"),
        "comments": all("COMMENT"),
        "contacts": all("CONTACT"),
        "created_at": date("CREATED"),
        "description": s("DESCRIPTION"),
        "duration": duration.map_or_else(|| json!({}), |d| duration_hash(&d.value)),
        "end_at": end_at,
        "exceptions": dates("EXDATE"),
        "geocoordinates": geo,
        "images": all("IMAGE"),
        "location": s("LOCATION"),
        "name": s("NAME"),
        "organizer": s("ORGANIZER"),
        "priority": int("PRIORITY"),
        "recurrence_id": date("RECURRENCE-ID"),
        "recurrence_rule": props.iter().filter(|p| p.name == "RRULE").map(|p| rrule(&p.value)).collect::<Vec<_>>(),
        "recurrences": dates("RDATE"),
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

#[derive(Default)]
struct Cal {
    props: Vec<Prop>,
    events: Vec<Value>,
    timezone: Vec<Prop>,
}

/// iCalendar text to a list of calendar hashes.
pub fn from_ical(body: &[u8]) -> Result<Value, String> {
    let text = String::from_utf8_lossy(body);
    let mut calendars = vec![];
    let mut cal: Option<Cal> = None;
    let mut event: Option<(Vec<Prop>, Vec<Vec<Prop>>)> = None;
    let mut alarm: Option<Vec<Prop>> = None;
    let mut in_tz = false;
    let mut depth = 0usize; // other nested components (STANDARD, DAYLIGHT, VTODO...) are skipped
    for line in unfold(&text) {
        let Some(p) = parse_prop(&line) else { continue };
        let kind = p.value.to_ascii_uppercase();
        match (p.name.as_str(), kind.as_str()) {
            ("BEGIN", "VCALENDAR") => cal = Some(Cal::default()),
            ("END", "VCALENDAR") => {
                let c = cal.take().ok_or("Unbalanced VCALENDAR")?;
                calendars.push(calendar_to_h(&c));
            }
            ("BEGIN", "VEVENT") if cal.is_some() && depth == 0 => event = Some((vec![], vec![])),
            ("END", "VEVENT") if depth == 0 => {
                if let (Some((props, alarms)), Some(c)) = (event.take(), cal.as_mut()) {
                    c.events.push(event_to_h(&props, &alarms));
                }
            }
            ("BEGIN", "VALARM") if event.is_some() && depth == 0 => alarm = Some(vec![]),
            ("END", "VALARM") if depth == 0 => {
                if let (Some(a), Some((_, alarms))) = (alarm.take(), event.as_mut()) {
                    alarms.push(a);
                }
            }
            ("BEGIN", "VTIMEZONE") if cal.is_some() && depth == 0 => in_tz = true,
            ("END", "VTIMEZONE") if depth == 0 => in_tz = false,
            ("BEGIN", _) => depth += 1,
            ("END", _) => depth = depth.saturating_sub(1),
            _ if depth > 0 => {}
            _ => match (&mut alarm, &mut event, &mut cal) {
                (Some(a), ..) => a.push(p),
                (None, Some((e, _)), _) => e.push(p),
                (None, None, Some(c)) if in_tz => c.timezone.push(p),
                (None, None, Some(c)) => c.props.push(p),
                _ => {}
            },
        }
    }
    Ok(Value::Array(calendars))
}

fn calendar_to_h(c: &Cal) -> Value {
    let find = |n: &str| c.props.iter().find(|p| p.name == n);
    let s = |n: &str| Value::String(find(n).map(|p| p.value.clone()).unwrap_or_default());
    let tz = |n: &str| Value::String(c.timezone.iter().find(|p| p.name == n).map(|p| p.value.clone()).unwrap_or_default());
    let timezone = if c.timezone.is_empty() {
        json!({})
    } else {
        json!({ "tzid": tz("TZID"), "url": tz("TZURL"), "last_modified": c.timezone.iter().find(|p| p.name == "LAST-MODIFIED").map_or(Value::Null, rfc3339_prop) })
    };
    json!({
        "categories": [], "color": s("COLOR"), "description": [], "events": c.events, "images": [], "ip_method": s("METHOD"),
        "name": s("NAME"), "product_identifier": s("PRODID"), "refresh_interval": find("REFRESH-INTERVAL").map_or_else(|| json!({}), |p| duration_hash(&p.value)),
        "scale": s("CALSCALE"), "source": s("SOURCE"), "timezone": timezone, "uid": s("UID"),
        "updated_at": find("LAST-MODIFIED").map_or(Value::Null, rfc3339_prop), "url": s("URL"), "version": s("VERSION"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ICS: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nREFRESH-INTERVAL;VALUE=DURATION:P1D\r\n\
BEGIN:VTIMEZONE\r\nTZID:Europe/Berlin\r\nBEGIN:STANDARD\r\nTZOFFSETFROM:+0200\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\n\
BEGIN:VEVENT\r\nUID:1\r\nSUMMARY:Lunch\\, team\r\n with fold\r\nDTSTART;TZID=Europe/Berlin:20250115T120000\r\nDURATION:PT1H30M\r\n\
EXDATE;VALUE=DATE:20250201,20250202\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT15M\r\nDESCRIPTION:Soon\r\nEND:VALARM\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:2\r\nDTSTART;VALUE=DATE:20250301\r\nDTEND;VALUE=DATE:20250302\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

    #[test]
    fn events_alarm_duration_timezone() {
        let v = from_ical(ICS.as_bytes()).unwrap();
        let cal = &v[0];
        assert_eq!(cal["refresh_interval"], json!({"weeks": 0, "days": 1, "hours": 0, "minutes": 0, "seconds": 0, "past": false}));
        assert_eq!(cal["timezone"]["tzid"], "Europe/Berlin");
        let e = &cal["events"][0];
        assert_eq!(e["summary"], "Lunch, teamwith fold");
        assert_eq!(e["start_at"], "2025-01-15T12:00:00+01:00");
        assert_eq!(e["end_at"], "2025-01-15T13:30:00+01:00");
        assert_eq!(e["duration"]["minutes"], 30);
        assert_eq!(e["exceptions"], json!(["2025-02-01T00:00:00+00:00", "2025-02-02T00:00:00+00:00"]));
        assert_eq!(e["alarm"]["trigger"], "-PT15M");
        assert_eq!(e["alarm"]["trigger_seconds"], -900);
        assert_eq!(e["alarms"].as_array().unwrap().len(), 1);
        assert_eq!(cal["events"][1]["start_at"], "2025-03-01T00:00:00+00:00");
        assert_eq!(cal["events"][1]["alarm"], json!({}));
    }

    #[test]
    fn durations() {
        assert_eq!(duration_seconds("P1W"), Some(604_800));
        assert_eq!(duration_seconds("-P1DT2H"), Some(-93_600));
        assert_eq!(duration_seconds("PT"), None);
        assert_eq!(duration_seconds("P1H"), None);
    }

    #[test]
    fn escapes_and_quoted_params() {
        let p = parse_prop("ATTENDEE;CN=\"Doe; John:x\":mailto:a@b.c").unwrap();
        assert_eq!((p.param("CN"), p.value.as_str()), (Some("Doe; John:x"), "mailto:a@b.c"));
        assert_eq!(unescape("a\\nb\\\\n\\;"), "a\nb\\n;");
    }
}
