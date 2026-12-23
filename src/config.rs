//! Settings, read once from the environment (names are the UPPERCASE of the Ruby setting).
//! Owner: foundation. Add a field here (and to `from_lookup`) when a new setting is needed.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use rand::RngCore;

#[derive(Clone, Debug)]
pub struct Config {
    // --- process / infra (not Ruby settings) ---
    pub database_url: String,
    pub bind: String,
    /// Root of served/stored files (`uploads/`, `fonts/`, ...). Ruby: `public/`.
    pub public_root: PathBuf,
    pub chrome_url: Option<String>,
    /// `CHROME_SHARES_FS`: keep `file://` vendor/font links with a remote `CHROME_URL`. Only valid with the bundled `renderer` (or one that opens html as a `file://` page and mounts `public_root/vendor` and fonts read-only at the same absolute paths); NOT stock browserless (about:blank blocks `file://` subresources).
    pub chrome_shares_fs: bool,
    // --- Ruby settings (19) ---
    pub allowed_uris: Vec<String>,
    pub api_access_token_period: i64,
    pub app_secret: String,
    /// True when `APP_SECRET` was unset and a random per-process secret is in use.
    pub app_secret_generated: bool,
    pub api_uri: Option<String>,
    pub ferrum_default_timeout: u64,
    pub ferrum_process_timeout: u64,
    /// Max seconds a manual (button) wake waits for a fresh extension render before serving the cached screen.
    pub manual_refresh_timeout: u64,
    pub fonts_root: PathBuf,
    pub git_latest_sha: Option<String>,
    pub git_tag: Option<String>,
    pub firmware_synchronizer: bool,
    pub font_synchronizer: bool,
    pub model_synchronizer: bool,
    pub seed_example_recipes: bool,
    pub http_timeout_connect: u64,
    pub http_timeout_read: u64,
    pub http_timeout_write: u64,
    pub rack_attack_allowed_subnets: Vec<String>,
    pub sensors_path: PathBuf,
    /// Base URL of the TRMNL website/API (gallery recipes and archives). `TRMNL_API_URI`.
    pub trmnl_api_uri: String,
    /// Community recipe catalog YAML. `CATALOG_URL`.
    pub catalog_url: String,
    /// Optional custom firmware catalogue JSON. `TRMNL_FIRMWARE_CATALOGUE_URL`.
    pub firmware_catalogue_url: Option<String>,
    /// Extra hosts allowed for catalogue binary URLs (default: the catalogue host only). `TRMNL_FIRMWARE_CATALOGUE_HOST_ALLOWLIST`, comma-separated.
    pub firmware_catalogue_host_allowlist: Vec<String>,
    /// Tests only: accept http catalogue/binary URLs.
    pub firmware_catalogue_allow_http: bool,
    pub session_inactivity_limit: i64,
    pub session_lifetime_limit: i64,
    pub session_expiration_enabled: bool,
    /// JS transform sandbox; `None` unless `TRANSFORM_PROVIDER=local`. `TRANSFORM_NODE_BINARY`, `TRANSFORM_TIMEOUT_SECONDS`, `TRANSFORM_MEMORY_LIMIT_MB`, `TRANSFORM_MAX_OUTPUT_BYTES`.
    pub transform: Option<crate::extensions::transform::Settings>,
    // KEYVALUE_URL (Redis) is intentionally dropped: queue + throttling live in-process / SQLite.
}

/// 100 years, used when session expiration is disabled.
pub const NO_EXPIRY_SECS: i64 = 3_155_760_000;

impl Config {
    /// Whether `file://` vendor/font links are usable: Chrome runs here, or the remote one shares our filesystem.
    pub fn vendor_local(&self) -> bool {
        self.chrome_url.is_none() || self.chrome_shares_fs
    }

    pub fn from_env() -> Result<Self> {
        Self::from_lookup(|k| std::env::var(k).ok())
    }

    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let s = |k: &str| get(k).filter(|v| !v.trim().is_empty());
        let int = |k: &str, d: i64| -> Result<i64> { s(k).map_or(Ok(d), |v| v.trim().parse().with_context(|| format!("{k} must be an integer"))) };
        let pos = |k: &str, d: u64| -> Result<u64> {
            let v = int(k, d as i64)?;
            if v <= 0 {
                bail!("{k} must be greater than 0");
            }
            Ok(v as u64)
        };
        let boolean = |k: &str, d: bool| -> Result<bool> {
            match s(k).map(|v| v.to_lowercase()) {
                None => Ok(d),
                Some(v) => match v.as_str() {
                    "true" | "1" | "yes" | "on" | "t" => Ok(true),
                    "false" | "0" | "no" | "off" | "f" => Ok(false),
                    _ => bail!("{k} must be a boolean"),
                },
            }
        };
        let list = |k: &str| -> Vec<String> { s(k).map(|v| v.split(',').map(|i| i.trim().to_owned()).filter(|i| !i.is_empty()).collect()).unwrap_or_default() };
        let public_root = PathBuf::from(s("PUBLIC_ROOT").unwrap_or_else(|| "public".into()));

        let mut app_secret_generated = false;
        let app_secret = match s("APP_SECRET") {
            Some(v) if v.len() >= 64 => v,
            Some(_) => bail!("APP_SECRET must be at least 64 characters"),
            None => {
                app_secret_generated = true;
                tracing::warn!(
                    "APP_SECRET is not set: using a random per-process secret. All web sessions, remember-me cookies and API tokens become invalid on every restart. Set APP_SECRET (64+ chars) in production."
                );
                let mut b = [0u8; 40];
                rand::rng().fill_bytes(&mut b);
                hex::encode(b)
            }
        };
        let expiry = boolean("SESSION_EXPIRATION_ENABLED", true)?;
        let period = if expiry { int("API_ACCESS_TOKEN_PERIOD", 1800)? } else { NO_EXPIRY_SECS };

        let transform = if s("TRANSFORM_PROVIDER").as_deref() == Some("local") {
            Some(crate::extensions::transform::Settings {
                node_binary: s("TRANSFORM_NODE_BINARY").unwrap_or_else(|| "node".into()),
                timeout: std::time::Duration::from_secs(pos("TRANSFORM_TIMEOUT_SECONDS", 5)?),
                memory_mb: pos("TRANSFORM_MEMORY_LIMIT_MB", 128)?.max(16),
                max_output: pos("TRANSFORM_MAX_OUTPUT_BYTES", 1_048_576)? as usize,
            })
        } else {
            None
        };

        Ok(Self {
            database_url: s("DATABASE_URL").unwrap_or_else(|| "sqlite://terminus.db?mode=rwc".into()),
            bind: s("BIND").unwrap_or_else(|| format!("0.0.0.0:{}", s("PORT").unwrap_or_else(|| "2300".into()))),
            chrome_url: s("CHROME_URL"),
            chrome_shares_fs: boolean("CHROME_SHARES_FS", false)?,
            allowed_uris: list("ALLOWED_URIS"),
            api_access_token_period: period,
            app_secret,
            app_secret_generated,
            api_uri: s("API_URI"),
            ferrum_default_timeout: pos("FERRUM_DEFAULT_TIMEOUT", 60)?,
            ferrum_process_timeout: pos("FERRUM_PROCESS_TIMEOUT", 60)?,
            manual_refresh_timeout: pos("MANUAL_REFRESH_TIMEOUT", 8)?,
            fonts_root: s("FONTS_ROOT").map(PathBuf::from).unwrap_or_else(|| public_root.join("fonts")),
            git_latest_sha: s("GIT_LATEST_SHA"),
            git_tag: s("GIT_TAG"),
            firmware_synchronizer: boolean("FIRMWARE_SYNCHRONIZER", true)?,
            font_synchronizer: boolean("FONT_SYNCHRONIZER", true)?,
            model_synchronizer: boolean("MODEL_SYNCHRONIZER", true)?,
            seed_example_recipes: boolean("SEED_EXAMPLE_RECIPES", true)?,
            http_timeout_connect: pos("HTTP_TIMEOUT_CONNECT", 2)?,
            http_timeout_read: pos("HTTP_TIMEOUT_READ", 10)?,
            http_timeout_write: pos("HTTP_TIMEOUT_WRITE", 10)?,
            rack_attack_allowed_subnets: list("RACK_ATTACK_ALLOWED_SUBNETS"),
            trmnl_api_uri: s("TRMNL_API_URI").unwrap_or_else(|| "https://trmnl.com".into()),
            catalog_url: s("CATALOG_URL").unwrap_or_else(|| "https://raw.githubusercontent.com/bnussbau/trmnl-recipe-catalog/refs/heads/main/catalog.yaml".into()),
            firmware_catalogue_url: s("TRMNL_FIRMWARE_CATALOGUE_URL"),
            firmware_catalogue_host_allowlist: list("TRMNL_FIRMWARE_CATALOGUE_HOST_ALLOWLIST"),
            firmware_catalogue_allow_http: false,
            sensors_path: s("SENSORS_PATH").map(PathBuf::from).unwrap_or_else(|| public_root.join("sensors.json")),
            session_inactivity_limit: int("SESSION_INACTIVITY_LIMIT", 1800)?,
            session_lifetime_limit: int("SESSION_LIFETIME_LIMIT", 86400)?,
            session_expiration_enabled: expiry,
            transform,
            public_root,
        })
    }

    /// Deterministic config for tests: random secret, in-memory DB, tmp-free paths.
    pub fn for_test() -> Self {
        Self::from_lookup(|k| (k == "DATABASE_URL").then(|| "sqlite::memory:".to_owned())).expect("default config")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_overrides() {
        let c = Config::from_lookup(|k| match k {
            "SESSION_EXPIRATION_ENABLED" => Some("off".into()),
            "ALLOWED_URIS" => Some("https://a.test, https://b.test".into()),
            _ => None,
        })
        .unwrap();
        assert_eq!(c.api_access_token_period, NO_EXPIRY_SECS);
        assert_eq!(c.allowed_uris.len(), 2);
        assert_eq!(c.app_secret.len(), 80);
        assert_eq!(c.http_timeout_read, 10);
    }

    #[test]
    fn short_secret_rejected() {
        assert!(Config::from_lookup(|k| (k == "APP_SECRET").then(|| "short".into())).is_err());
    }

    #[test]
    fn vendor_local_combinations() {
        let c = |url: Option<&str>, fs: Option<&str>| {
            Config::from_lookup(|k| match k {
                "CHROME_URL" => url.map(Into::into),
                "CHROME_SHARES_FS" => fs.map(Into::into),
                _ => None,
            })
            .unwrap()
            .vendor_local()
        };
        assert!(c(None, None));
        assert!(!c(Some("http://r:3000"), None));
        assert!(!c(Some("http://r:3000"), Some("false")));
        assert!(c(Some("http://r:3000"), Some("true")));
    }
}
