//! HTTP fetcher for extension exchanges (Ruby `Extensions::Fetcher::Client`).

use std::{str::FromStr, time::Duration};

use base64_free::encode as b64;
use regex::Regex;
use reqwest::{Method, redirect::Policy};
use serde_json::{Map, Value, json};

use super::source;
use crate::config::Config;

/// Minimal base64 (image bodies are stored in the exchange JSON as base64 strings).
mod base64_free {
    pub fn encode(data: &[u8]) -> String {
        const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
        for c in data.chunks(3) {
            let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
            out.push(T[(n >> 18) as usize & 63] as char);
            out.push(T[(n >> 12) as usize & 63] as char);
            out.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
            out.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
        }
        out
    }
}

pub struct Request {
    pub uri: String,
    pub verb: String,
    pub headers: Map<String, Value>,
    pub body: Value,
}

/// Failure shape stored under `errors["source_N"]`.
#[derive(Debug, Clone)]
pub struct FetchError {
    pub uri: String,
    pub code: Option<u16>,
    pub kind: Option<String>,
    pub body: String,
}

impl FetchError {
    fn bare(uri: &str, body: &str) -> Self {
        Self { uri: uri.into(), code: None, kind: None, body: body.into() }
    }

    pub fn to_json(&self) -> Value {
        json!({ "uri": self.uri, "code": self.code, "type": self.kind, "body": self.body })
    }
}

pub fn client(config: &Config) -> reqwest::Result<reqwest::Client> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(config.http_timeout_connect.max(1)))
        .read_timeout(Duration::from_secs(config.http_timeout_read.max(1)))
        .redirect(Policy::limited(5))
        .user_agent(concat!("trmnl-byos/", env!("CARGO_PKG_VERSION"), " (terminus)"))
        .build()
}

fn transport_error(uri: &str, e: &reqwest::Error) -> FetchError {
    let chain = format!("{e:?}").to_lowercase();
    let msg = if e.is_timeout() {
        "Connection timed out"
    } else if chain.contains("certificate") || chain.contains("tls") || chain.contains("ssl") {
        "Unable to secure connection"
    } else if e.is_connect() {
        "Unable to connect"
    } else {
        "Unable to make request"
    };
    FetchError::bare(uri, msg)
}

/// Parse a body by MIME type (`accept` header wins over the response `Content-Type`).
pub fn parse(mime: &str, body: &[u8]) -> Result<Value, String> {
    let json_re = Regex::new(r"application/([[:alnum:]][\w!#&\-^$]*\+)?json").unwrap();
    if json_re.is_match(mime) {
        source::from_json(body)
    } else if mime.starts_with("image/") && mime.len() > 6 {
        Ok(Value::String(b64(body)))
    } else if mime == "text/calendar" {
        source::from_calendar(body)
    } else if mime == "text/csv" {
        source::from_csv(body)
    } else if mime == "text/plain" {
        Ok(source::from_text(body))
    } else if ["text/xml", "application/xml", "application/rss+xml", "application/atom+xml"].contains(&mime) {
        source::from_xml(body)
    } else {
        Err(format!("Unknown MIME Type: {mime}."))
    }
}

/// Request body bytes and the Content-Type to infer when the headers lack one: raw strings are sent verbatim
/// (JSON by default, like larapaper); objects follow an explicit form Content-Type, else JSON.
fn encode_body(body: &Value, content_type: Option<&str>) -> Option<(Vec<u8>, Option<&'static str>)> {
    let inferred = |default: &'static str| content_type.is_none().then_some(default);
    match body {
        Value::String(s) if !s.is_empty() => Some((s.clone().into_bytes(), inferred("application/json"))),
        Value::Object(m) if !m.is_empty() && content_type.is_some_and(|c| c.contains("x-www-form-urlencoded")) => {
            let pairs: Vec<(&String, String)> = m.iter().map(|(k, v)| (k, v.as_str().map_or_else(|| v.to_string(), str::to_owned))).collect();
            Some((serde_urlencoded::to_string(pairs).ok()?.into_bytes(), None))
        }
        Value::Object(m) if !m.is_empty() => Some((serde_json::to_vec(body).ok()?, inferred("application/json"))),
        Value::Array(a) if !a.is_empty() => Some((serde_json::to_vec(body).ok()?, inferred("application/json"))),
        _ => None,
    }
}

pub async fn fetch(client: &reqwest::Client, req: &Request) -> Result<Value, FetchError> {
    let method = Method::from_str(&req.verb.to_uppercase()).map_err(|_| FetchError::bare(&req.uri, "Unable to make request"))?;
    let mut rb = client.request(method, &req.uri);
    for (k, v) in &req.headers {
        let v = v.as_str().map(str::to_owned).unwrap_or_else(|| v.to_string());
        rb = rb.header(k, v);
    }
    if let Some((payload, inferred)) = encode_body(&req.body, req.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-type")).and_then(|(_, v)| v.as_str())) {
        if let Some(ct) = inferred {
            rb = rb.header("content-type", ct);
        }
        rb = rb.body(payload);
    }
    let res = rb.send().await.map_err(|e| transport_error(&req.uri, &e))?;
    let status = res.status();
    let mime = res.headers().get("content-type").and_then(|v| v.to_str().ok()).map(|v| v.split(';').next().unwrap_or("").trim().to_owned()).unwrap_or_default();
    let body = res.bytes().await.map_err(|e| transport_error(&req.uri, &e))?;
    if !status.is_success() {
        return Err(FetchError { uri: req.uri.clone(), code: Some(status.as_u16()), kind: Some(mime), body: String::from_utf8_lossy(&body).into_owned() });
    }
    let accept = req.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("accept")).and_then(|(_, v)| v.as_str()).map(str::to_owned);
    let kind = accept.unwrap_or_else(|| mime.clone());
    parse(&kind, &body).map_err(|msg| FetchError { uri: req.uri.clone(), code: Some(status.as_u16()), kind: Some(kind), body: msg })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_encoding() {
        let (b, ct) = encode_body(&json!("a=1"), None).unwrap();
        assert_eq!((b, ct), (b"a=1".to_vec(), Some("application/json")));
        assert_eq!(encode_body(&json!("raw"), Some("text/plain")).unwrap().1, None);
        assert_eq!(encode_body(&json!({"a": "x y", "b": 2}), Some("application/x-www-form-urlencoded")).unwrap().0, b"a=x+y&b=2");
        assert_eq!(encode_body(&json!({"a": 1}), None).unwrap().0, br#"{"a":1}"#);
        assert!(encode_body(&json!({}), None).is_none() && encode_body(&json!(""), None).is_none());
    }

    #[test]
    fn dispatch_by_mime() {
        assert_eq!(parse("application/hal+json", b"{\"a\":1}").unwrap(), json!({"a": 1}));
        assert_eq!(parse("text/plain", b"a b\nc").unwrap(), json!(["a", "b", "c"]));
        assert_eq!(parse("image/png", b"hi").unwrap(), json!("aGk="));
        assert_eq!(parse("text/html", b"").unwrap_err(), "Unknown MIME Type: text/html.");
    }
}
