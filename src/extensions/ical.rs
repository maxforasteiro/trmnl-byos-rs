//! iCalendar (`text/calendar`) parser producing Ruby `Icalendar::Parser#parse.map(&:to_h)`-shaped hashes, plus
//! event alarms (`VALARM`), ISO-8601 durations, `TZID` aware dates and the calendar `VTIMEZONE`.

use chrono::{DateTime, Datelike, Duration, FixedOffset, NaiveDate, NaiveDateTime, TimeZone, Utc, Weekday};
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

const WINDOW_BACK_DAYS: i64 = 7;
const WINDOW_AHEAD_DAYS: i64 = 45;
/// Hard stop for the day-by-day scan (about 110 years from DTSTART) and for emitted occurrences per event.
const MAX_SCAN_DAYS: i64 = 40_000;
const MAX_OCCURRENCES: usize = 1_000;

/// DTSTART/EXDATE/RDATE/UNTIL value as a local wall-clock time plus the zone it is read in.
fn local_parts(p: &Prop, v: &str) -> Option<(NaiveDateTime, Option<chrono_tz::Tz>, bool)> {
    let v = v.trim();
    let utc = v.ends_with('Z');
    let v = v.trim_end_matches('Z');
    let date_only = v.len() == 8;
    let d = if date_only { NaiveDate::parse_from_str(v, "%Y%m%d").ok()?.and_hms_opt(0, 0, 0)? } else { NaiveDateTime::parse_from_str(v, "%Y%m%dT%H%M%S").ok()? };
    let tz = (!utc && !date_only).then(|| p.param("TZID").and_then(|z| z.parse::<chrono_tz::Tz>().ok())).flatten();
    Some((d, tz, date_only))
}

fn to_instant(d: NaiveDateTime, tz: Option<chrono_tz::Tz>) -> Option<DateTime<FixedOffset>> {
    match tz {
        Some(tz) => tz.from_local_datetime(&d).earliest().map(|l| l.fixed_offset()),
        None => Some(d.and_utc().fixed_offset()),
    }
}

fn weekday_of(code: &str) -> Option<Weekday> {
    Some(match code {
        "MO" => Weekday::Mon,
        "TU" => Weekday::Tue,
        "WE" => Weekday::Wed,
        "TH" => Weekday::Thu,
        "FR" => Weekday::Fri,
        "SA" => Weekday::Sat,
        "SU" => Weekday::Sun,
        _ => return None,
    })
}

fn days_in_month(d: NaiveDate) -> u32 {
    let (y, m) = if d.month() == 12 { (d.year() + 1, 1) } else { (d.year(), d.month() + 1) };
    NaiveDate::from_ymd_opt(y, m, 1).and_then(|n| n.pred_opt()).map_or(31, |l| l.day())
}

struct Rule {
    freq: String,
    interval: i64,
    count: Option<usize>,
    until: Option<DateTime<FixedOffset>>,
    by_day: Vec<(Option<i32>, Weekday)>,
    by_month_day: Vec<i32>,
    by_month: Vec<u32>,
}

impl Rule {
    /// `None` when the rule is invalid or uses parts this expander does not implement (BYSETPOS, BYWEEKNO, ...).
    fn parse(v: &str, tz: Option<chrono_tz::Tz>) -> Option<Rule> {
        let mut r = Rule { freq: String::new(), interval: 1, count: None, until: None, by_day: vec![], by_month_day: vec![], by_month: vec![] };
        for (k, v) in v.split(';').filter_map(|kv| kv.split_once('=')) {
            let list = || v.split(',');
            match k.to_ascii_uppercase().as_str() {
                "FREQ" => r.freq = v.to_ascii_uppercase(),
                "INTERVAL" => r.interval = v.parse().ok().filter(|n| *n > 0)?,
                "COUNT" => r.count = Some(v.parse().ok()?),
                "UNTIL" => {
                    let fake = Prop { name: "UNTIL".into(), params: vec![], value: String::new() };
                    let (d, _, date_only) = local_parts(&fake, v)?;
                    let end = if v.ends_with('Z') { to_instant(d, None)? } else { to_instant(if date_only { d + Duration::days(1) - Duration::seconds(1) } else { d }, tz)? };
                    r.until = Some(end);
                }
                "BYDAY" => {
                    for t in list() {
                        let (n, code) = t.split_at(t.len().checked_sub(2)?);
                        r.by_day.push((if n.is_empty() { None } else { Some(n.parse().ok()?) }, weekday_of(&code.to_ascii_uppercase())?));
                    }
                }
                "BYMONTHDAY" => r.by_month_day = list().map(|x| x.parse().ok()).collect::<Option<_>>()?,
                "BYMONTH" => r.by_month = list().map(|x| x.parse().ok()).collect::<Option<_>>()?,
                "WKST" => {}
                _ => return None,
            }
        }
        matches!(r.freq.as_str(), "DAILY" | "WEEKLY" | "MONTHLY" | "YEARLY").then_some(r)
    }

    fn matches(&self, start: NaiveDate, day: NaiveDate) -> bool {
        let n = |a: i64| a.rem_euclid(self.interval) == 0;
        let monday = |d: NaiveDate| d - Duration::days(i64::from(d.weekday().num_days_from_monday()));
        let in_period = match self.freq.as_str() {
            "DAILY" => n((day - start).num_days()),
            "WEEKLY" => n((monday(day) - monday(start)).num_days() / 7),
            "MONTHLY" => n(i64::from(day.year() - start.year()) * 12 + i64::from(day.month()) - i64::from(start.month())),
            _ => n(i64::from(day.year() - start.year())),
        };
        if !in_period {
            return false;
        }
        let (monthly, yearly) = (self.freq == "MONTHLY", self.freq == "YEARLY");
        let month_ok =
            if !self.by_month.is_empty() { self.by_month.contains(&day.month()) } else { !yearly || !self.by_day.is_empty() && self.by_month_day.is_empty() || day.month() == start.month() };
        let dim = days_in_month(day) as i32;
        let md_ok = if !self.by_month_day.is_empty() {
            self.by_month_day.iter().any(|&m| if m < 0 { dim + m + 1 == day.day() as i32 } else { m == day.day() as i32 })
        } else {
            let implicit = (monthly || yearly) && self.by_day.is_empty();
            !implicit || day.day() == start.day()
        };
        let day_ok = if !self.by_day.is_empty() {
            self.by_day.iter().any(|&(nth, wd)| {
                if wd != day.weekday() {
                    return false;
                }
                // ordinals count within the month (yearly without BYMONTH counts within the year)
                let year_scope = yearly && self.by_month.is_empty();
                let (idx, total) = if year_scope {
                    let o = day.ordinal() as i32;
                    let ylen = if NaiveDate::from_ymd_opt(day.year(), 12, 31).is_some_and(|d| d.ordinal() == 366) { 366 } else { 365 };
                    ((o - 1) / 7 + 1, (ylen - o) / 7 + 1)
                } else {
                    ((day.day() as i32 - 1) / 7 + 1, (dim - day.day() as i32) / 7 + 1)
                };
                nth.is_none_or(|n| if n > 0 { n == idx } else { -n == total })
            })
        } else {
            self.freq != "WEEKLY" || day.weekday() == start.weekday()
        };
        month_ok && md_ok && day_ok
    }
}

/// Instants of a recurring event (RRULE and RDATE, minus EXDATE) overlapping the window.
fn occurrences(props: &[Prop], now: DateTime<Utc>) -> Option<Vec<DateTime<FixedOffset>>> {
    let dtstart = props.iter().find(|p| p.name == "DTSTART")?;
    let (start_local, tz, _) = local_parts(dtstart, &dtstart.value)?;
    let rules: Vec<&Prop> = props.iter().filter(|p| p.name == "RRULE").collect();
    let rdates: Vec<DateTime<FixedOffset>> =
        props.iter().filter(|p| p.name == "RDATE").flat_map(|p| p.value.split(',').filter_map(|v| local_parts(p, v).and_then(|(d, z, _)| to_instant(d, z.or(tz))))).collect();
    if rules.is_empty() && rdates.is_empty() {
        return None;
    }
    let mut parsed = vec![];
    for r in rules {
        parsed.push(Rule::parse(&r.value, tz)?);
    }
    let ex_raw: Vec<(NaiveDateTime, Option<chrono_tz::Tz>, bool)> =
        props.iter().filter(|p| p.name == "EXDATE").flat_map(|p| p.value.split(',').filter_map(|v| local_parts(p, v).map(|(d, z, o)| (d, z.or(tz), o)))).collect();
    let excluded = |t: DateTime<FixedOffset>, local: NaiveDateTime| ex_raw.iter().any(|(d, z, only_date)| if *only_date { d.date() == local.date() } else { to_instant(*d, *z) == Some(t) });
    let (from, to) = (now - Duration::days(WINDOW_BACK_DAYS), now + Duration::days(WINDOW_AHEAD_DAYS));
    let in_window = |t: DateTime<FixedOffset>| t >= from && t <= to;
    let mut out: Vec<DateTime<FixedOffset>> = vec![];
    let start0 = to_instant(start_local, tz)?;
    let push = |t: DateTime<FixedOffset>, local: NaiveDateTime, out: &mut Vec<_>| {
        if in_window(t) && !excluded(t, local) && !out.contains(&t) {
            out.push(t);
        }
    };
    for rule in &parsed {
        let mut emitted = 0usize;
        // The scan runs in local wall-clock days; stop once a day is past the window end (or UNTIL / COUNT).
        for i in 0..MAX_SCAN_DAYS {
            let day = start_local.date() + Duration::days(i);
            if !rule.matches(start_local.date(), day) {
                continue;
            }
            let local = day.and_time(start_local.time());
            let Some(t) = to_instant(local, tz) else { continue };
            if t > to || rule.until.is_some_and(|u| t > u) {
                break;
            }
            emitted += 1;
            if rule.count.is_some_and(|c| emitted > c) {
                break;
            }
            push(t, local, &mut out);
            if out.len() >= MAX_OCCURRENCES {
                break;
            }
        }
    }
    for t in rdates {
        push(t, t.naive_local(), &mut out);
    }
    // RDATE-only events still include DTSTART.
    if parsed.is_empty() {
        push(start0, start_local, &mut out);
    }
    out.sort();
    Some(out)
}

/// A recurring VEVENT becomes one event per occurrence in the window (larapaper's `occurrencesBetween`).
fn expand_event(props: &[Prop], base: Value, now: DateTime<Utc>) -> Vec<Value> {
    let Some(times) = occurrences(props, now) else { return vec![base] };
    let parse = |k: &str| base[k].as_str().and_then(|v| DateTime::parse_from_rfc3339(v).ok());
    let span = parse("start_at").zip(parse("end_at")).map(|(s, e)| e - s);
    times
        .into_iter()
        .map(|t| {
            let mut e = base.clone();
            e["start_at"] = Value::String(t.to_rfc3339());
            if let Some(span) = span {
                e["end_at"] = Value::String((t + span).to_rfc3339());
            }
            e
        })
        .collect()
}

#[derive(Default)]
struct Cal {
    props: Vec<Prop>,
    events: Vec<Value>,
    timezone: Vec<Prop>,
}

/// iCalendar text to a list of calendar hashes.
pub fn from_ical(body: &[u8]) -> Result<Value, String> {
    from_ical_at(body, Utc::now())
}

/// Recurring events are expanded to the occurrences in `[now - 7 d, now + 45 d]` (larapaper's window).
pub fn from_ical_at(body: &[u8], now: DateTime<Utc>) -> Result<Value, String> {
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
                    c.events.extend(expand_event(&props, event_to_h(&props, &alarms), now));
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

    fn expand(rrule: &str, extra: &str, now: &str) -> Vec<String> {
        let ics = format!(
            "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:r\r\nDTSTART;TZID=Europe/Berlin:20250106T090000\r\nDTEND;TZID=Europe/Berlin:20250106T100000\r\n{rrule}{extra}END:VEVENT\r\nEND:VCALENDAR\r\n"
        );
        let now = DateTime::parse_from_rfc3339(now).unwrap().with_timezone(&Utc);
        let v = from_ical_at(ics.as_bytes(), now).unwrap();
        v[0]["events"].as_array().unwrap().iter().map(|e| e["start_at"].as_str().unwrap().to_owned()).collect()
    }

    #[test]
    fn weekly_byday_exdate_count_window() {
        // window: 2025-01-13 .. 2025-03-06
        let now = "2025-01-20T00:00:00Z";
        let got = expand("RRULE:FREQ=WEEKLY;BYDAY=MO,WE\r\n", "EXDATE;TZID=Europe/Berlin:20250115T090000\r\n", now);
        assert_eq!(got[0], "2025-01-13T09:00:00+01:00");
        assert_eq!(got[1], "2025-01-20T09:00:00+01:00");
        assert!(!got.contains(&"2025-01-15T09:00:00+01:00".to_owned()));
        assert!(got.contains(&"2025-02-26T09:00:00+01:00".to_owned()));
        assert!(!got.iter().any(|g| g.starts_with("2025-03-1")));
        // COUNT counts occurrences before the window too
        assert_eq!(expand("RRULE:FREQ=WEEKLY;COUNT=3\r\n", "", now), vec!["2025-01-13T09:00:00+01:00", "2025-01-20T09:00:00+01:00"]);
    }

    #[test]
    fn monthly_ordinal_rdate_until_and_dst() {
        let now = "2025-03-20T00:00:00Z";
        assert_eq!(expand("RRULE:FREQ=MONTHLY;BYDAY=-1FR\r\n", "", now), vec!["2025-03-28T09:00:00+01:00", "2025-04-25T09:00:00+02:00"]);
        assert_eq!(expand("RRULE:FREQ=MONTHLY;BYMONTHDAY=31\r\n", "", now), vec!["2025-03-31T09:00:00+02:00"]);
        assert_eq!(
            expand("RRULE:FREQ=DAILY;INTERVAL=2;UNTIL=20250322T000000Z\r\n", "", now),
            vec!["2025-03-13T09:00:00+01:00", "2025-03-15T09:00:00+01:00", "2025-03-17T09:00:00+01:00", "2025-03-19T09:00:00+01:00", "2025-03-21T09:00:00+01:00"]
        );
        assert_eq!(expand("", "RDATE;TZID=Europe/Berlin:20250401T090000\r\n", now)[0], "2025-04-01T09:00:00+02:00");
    }

    #[test]
    fn unsupported_rule_and_nonrecurring_stay_untouched() {
        assert_eq!(expand("RRULE:FREQ=MONTHLY;BYSETPOS=1;BYDAY=MO\r\n", "", "2025-03-20T00:00:00Z"), vec!["2025-01-06T09:00:00+01:00"]);
        assert_eq!(expand("", "", "2030-01-01T00:00:00Z"), vec!["2025-01-06T09:00:00+01:00"]);
    }
}
