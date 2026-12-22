//! Rack::Attack equivalents: IP safelist, blank User-Agent blocklist, fixed-window throttles (in memory).

use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

use axum::{
    body::Body,
    extract::{ConnectInfo, Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};

use crate::config::Config;

const DEFAULT_SAFE: [&str; 5] = ["10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "127.0.0.1", "::1"];

#[derive(Clone)]
pub struct Guard(Arc<Inner>);

struct Inner {
    safe: Vec<String>,
    /// key -> (window bucket, count, expiry epoch secs)
    hits: Mutex<HashMap<String, (u64, u32, u64)>>,
    /// open long-lived streams per client IP
    streams: Mutex<HashMap<IpAddr, u32>>,
}

/// Resolved client address (inserted as a request extension by [`middleware`]).
#[derive(Clone, Copy)]
pub struct ClientIp(pub IpAddr);

/// Holds one slot of the per-IP stream cap until dropped.
pub struct StreamPermit {
    guard: Guard,
    ip: IpAddr,
}

impl Drop for StreamPermit {
    fn drop(&mut self) {
        let mut m = self.guard.0.streams.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = m.get_mut(&self.ip) {
            *n -= 1;
            if *n == 0 {
                m.remove(&self.ip);
            }
        }
    }
}

pub const MAX_STREAMS_PER_IP: u32 = 10;

fn matches(ip: IpAddr, spec: &str) -> bool {
    let (net, bits) = spec.split_once('/').map_or((spec, None), |(n, b)| (n, b.parse::<u32>().ok()));
    let Ok(net) = net.trim().parse::<IpAddr>() else { return false };
    match (ip, net) {
        (IpAddr::V4(a), IpAddr::V4(n)) => {
            let bits = bits.unwrap_or(32).min(32);
            let mask = if bits == 0 { 0 } else { u32::MAX << (32 - bits) };
            u32::from(a) & mask == u32::from(n) & mask
        }
        (IpAddr::V6(a), IpAddr::V6(n)) => {
            let bits = bits.unwrap_or(128).min(128);
            let mask = if bits == 0 { 0 } else { u128::MAX << (128 - bits) };
            u128::from(a) & mask == u128::from(n) & mask
        }
        _ => false,
    }
}

fn private(ip: IpAddr) -> bool {
    DEFAULT_SAFE.iter().any(|s| matches(ip, s))
}

impl Guard {
    pub fn new(config: &Config) -> Self {
        let mut safe: Vec<String> = DEFAULT_SAFE.iter().map(|s| (*s).to_owned()).collect();
        safe.extend(config.rack_attack_allowed_subnets.iter().cloned());
        Self(Arc::new(Inner { safe, hits: Mutex::new(HashMap::new()), streams: Mutex::new(HashMap::new()) }))
    }

    fn safelisted(&self, ip: IpAddr) -> bool {
        self.0.safe.iter().any(|s| matches(ip, s))
    }

    /// Count a hit; true when the count exceeds `limit` within the current `period`-second window.
    pub fn throttled(&self, key: &str, limit: u32, period: u64) -> bool {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let bucket = now / period;
        let mut hits = self.0.hits.lock().expect("guard lock");
        if hits.len() > 20_000 {
            hits.retain(|_, (_, _, exp)| *exp > now);
        }
        let e = hits.entry(format!("{key}:{period}")).or_insert((bucket, 0, 0));
        if e.0 != bucket {
            *e = (bucket, 0, 0);
        }
        e.2 = (bucket + 1) * period;
        e.1 += 1;
        e.1 > limit
    }

    /// Reserve a streaming-connection slot for `ip`; `None` when it already holds [`MAX_STREAMS_PER_IP`].
    pub fn acquire_stream(&self, ip: IpAddr) -> Option<StreamPermit> {
        let mut m = self.0.streams.lock().unwrap_or_else(|e| e.into_inner());
        let n = m.entry(ip).or_insert(0);
        if *n >= MAX_STREAMS_PER_IP {
            return None;
        }
        *n += 1;
        Some(StreamPermit { guard: self.clone(), ip })
    }

    /// `login` throttle: 5 per 60 s per normalized login.
    pub fn login_throttled(&self, login: &str) -> bool {
        let key: String = login.split_whitespace().collect::<String>().to_lowercase();
        self.throttled(&format!("login:{key}"), 5, 60)
    }
}

/// Like Rack::Request#ip: the right-most address that is not a private/loopback proxy.
fn client_ip(headers: &HeaderMap, peer: Option<IpAddr>) -> IpAddr {
    let mut chain: Vec<IpAddr> = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()).map(|v| v.split(',').filter_map(|p| p.trim().parse().ok()).collect()).unwrap_or_default();
    chain.extend(peer);
    chain.iter().rev().find(|ip| !private(**ip)).or(chain.last()).copied().unwrap_or(IpAddr::from([127, 0, 0, 1]))
}

fn plain(status: StatusCode, body: &'static str) -> Response {
    (status, [(header::CONTENT_TYPE, "text/plain")], Body::from(body)).into_response()
}

pub async fn middleware(State(g): State<Guard>, mut req: Request, next: Next) -> Response {
    let peer = req.extensions().get::<ConnectInfo<SocketAddr>>().map(|c| c.0.ip());
    let ip = client_ip(req.headers(), peer);
    req.extensions_mut().insert(g.clone());
    req.extensions_mut().insert(ClientIp(ip));
    // `/api/setup` hands out device API keys by MAC: throttle it even for safelisted (LAN/proxy) clients.
    let setup_throttled = req.uri().path() == "/api/setup" && g.throttled(&format!("setup:{ip}"), 10, 180);
    if g.safelisted(ip) {
        return if setup_throttled { plain(StatusCode::SERVICE_UNAVAILABLE, "Server Error") } else { next.run(req).await };
    }
    let ua = req.headers().get(header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or_default();
    if ua.trim().is_empty() {
        return plain(StatusCode::FORBIDDEN, "Forbidden\n");
    }
    if g.throttled(&format!("ip:{ip}"), 300, 300) || setup_throttled {
        return plain(StatusCode::SERVICE_UNAVAILABLE, "Server Error");
    }
    next.run(req).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cidr_and_ip() {
        assert!(matches("10.1.2.3".parse().unwrap(), "10.0.0.0/8"));
        assert!(!matches("11.1.2.3".parse().unwrap(), "10.0.0.0/8"));
        let mut h = HeaderMap::new();
        h.insert("x-forwarded-for", "8.8.8.8, 10.0.0.1".parse().unwrap());
        assert_eq!(client_ip(&h, Some("10.0.0.2".parse().unwrap())), "8.8.8.8".parse::<IpAddr>().unwrap());
    }

    #[test]
    fn throttle_counts() {
        let g = Guard::new(&Config::for_test());
        assert!(!(0..5).any(|_| g.login_throttled(" A@b.c ")));
        assert!(g.login_throttled("a@b.c"));
    }

    #[test]
    fn stream_cap_releases_on_drop() {
        let g = Guard::new(&Config::for_test());
        let ip: IpAddr = "8.8.8.8".parse().unwrap();
        let held: Vec<_> = (0..MAX_STREAMS_PER_IP).map(|_| g.acquire_stream(ip).unwrap()).collect();
        assert!(g.acquire_stream(ip).is_none());
        drop(held);
        assert!(g.acquire_stream(ip).is_some());
    }
}
