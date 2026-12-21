use chrono::{NaiveDateTime, NaiveTime};
use rand::{Rng, RngCore};
use serde::Serialize;
use sqlx::{Executor, FromRow, QueryBuilder, Sqlite};

use super::{Attrs, Table, attrs};
use crate::crud;

pub const FAST_REFRESH: i64 = 20;

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct Device {
    pub id: i64,
    pub label: Option<String>,
    /// `XX:XX:XX:XX:XX:XX` upper-case. Not unique in the DB.
    pub mac_address: Option<String>,
    pub firmware_version: Option<String>,
    pub wifi_signal: i64,
    pub battery_voltage: f64,
    pub battery_charge: f64,
    pub refresh_rate: i64,
    pub image_timeout: i64,
    pub firmware_update: bool,
    pub fast_refresh: bool,
    pub sleep_start_at: Option<NaiveTime>,
    pub sleep_stop_at: Option<NaiveTime>,
    pub model_id: i64,
    pub playlist_id: Option<i64>,
    pub wake_reason: Option<String>,
    pub synced_at: Option<NaiveDateTime>,
    pub charging: bool,
    pub image_cached: bool,
    pub wake_duration: i64,
    pub display_compatibility: bool,
    pub display_profile: String,
    pub firmware_profile: bool,
    pub touch_bar: String,
    pub wifi_band: f64,
    pub api_key: Option<String>,
    /// screen_forward|screen_backward|screen_first|screen_last|screen_refresh|screen_wipe|guest|pause|sleep|identify...
    pub command: String,
    pub firmware_reset: bool,
    pub panel_revision: Option<String>,
    pub screen_id: Option<i64>,
    pub screen_duration: i64,
    pub commanded_at: Option<NaiveDateTime>,
    pub setup_at: Option<NaiveDateTime>,
    pub paused_at: Option<NaiveDateTime>,
    /// TRMNL interface scale (`screen--scale-<v>`): xxsmall..xxlarge.
    pub scale_level: Option<String>,
    /// Custom firmware catalogue build this device updates to; `None` = official TRMNL firmware.
    pub firmware_target: Option<String>,
    /// Firmware row last offered to the device; detects target switches at an unchanged version.
    pub firmware_served_id: Option<i64>,
    /// Same-version offers made for `firmware_served_id` (capped at [`OFFER_CAP`]) and when the first one happened.
    pub firmware_served_count: i64,
    pub firmware_served_at: Option<NaiveDateTime>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

impl Table for Device {
    const TABLE: &'static str = "device";
    const COLUMNS: &'static [&'static str] = &[
        "label",
        "mac_address",
        "firmware_version",
        "wifi_signal",
        "battery_voltage",
        "battery_charge",
        "refresh_rate",
        "image_timeout",
        "firmware_update",
        "fast_refresh",
        "sleep_start_at",
        "sleep_stop_at",
        "model_id",
        "playlist_id",
        "wake_reason",
        "synced_at",
        "charging",
        "image_cached",
        "wake_duration",
        "display_compatibility",
        "display_profile",
        "firmware_profile",
        "touch_bar",
        "wifi_band",
        "api_key",
        "command",
        "firmware_reset",
        "panel_revision",
        "screen_id",
        "screen_duration",
        "commanded_at",
        "setup_at",
        "paused_at",
        "scale_level",
        "firmware_target",
        "firmware_served_id",
        "firmware_served_count",
        "firmware_served_at",
        "created_at",
        "updated_at",
    ];
}
crud!(Device);

fn secs(t: NaiveDateTime) -> i64 {
    t.and_utc().timestamp()
}

pub fn random_alphanumeric(n: usize) -> String {
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut rng = rand::rng();
    (0..n).map(|_| CHARS[rng.random_range(0..CHARS.len())] as char).collect()
}

/// Random locally-administered unicast MAC, `%02X` joined by `:`.
pub fn random_mac() -> String {
    let mut b = [0u8; 6];
    rand::rng().fill_bytes(&mut b);
    b[0] = (b[0] & 0xFC) | 0x02;
    b.iter().map(|x| format!("{x:02X}")).collect::<Vec<_>>().join(":")
}

pub const OFFER_CAP: i64 = 3;
pub const OFFER_WINDOW_HOURS: i64 = 24;

impl Device {
    /// `Devices::Defaulter` attributes; caller adds `model_id` (NOT NULL) and overrides.
    pub fn defaults(model_id: i64) -> Attrs {
        attrs(serde_json::json!({
            "api_key": random_alphanumeric(30),
            "firmware_update": true,
            "image_timeout": 0,
            "label": format!("Device {}", random_alphanumeric(5)),
            "mac_address": random_mac(),
            "refresh_rate": 900,
            "screen_duration": 0,
            "command": "screen_forward",
            "setup_at": super::now().format("%Y-%m-%d %H:%M:%S%.f").to_string(),
            "model_id": model_id,
        }))
    }

    pub fn slug(&self) -> String {
        self.mac_address.as_deref().unwrap_or_default().replace(':', "")
    }

    /// Attributes for a per-device interrupt screen: `{device_id, model_id, label: "<label> (<Kind>)", name: "<kind>_<id>", kind}`.
    pub fn screen_attributes(&self, kind: &str) -> Attrs {
        let mut k = kind.chars();
        let cap = k.next().map(|c| c.to_uppercase().collect::<String>() + k.as_str()).unwrap_or_default();
        attrs(serde_json::json!({
            "device_id": self.id,
            "model_id": self.model_id,
            "label": format!("{} ({cap})", self.label.as_deref().unwrap_or_default()),
            "name": format!("{kind}_{}", self.id),
            "kind": kind,
        }))
    }

    pub fn screen_duration_until(&self, at: NaiveDateTime) -> i64 {
        (self.commanded_at.map_or(0, secs) + self.screen_duration - secs(at)).max(0)
    }

    pub fn sleepable(&self, at: NaiveDateTime) -> bool {
        self.command == "sleep" && self.screen_duration_until(at) > 0
    }

    /// Inside the daily sleep window (wraps midnight when stop < start).
    pub fn sleeping(&self, at: NaiveDateTime) -> bool {
        let (Some(start), Some(stop)) = (self.sleep_start_at, self.sleep_stop_at) else { return false };
        let now = at.time();
        if stop < start { now >= start || now <= stop } else { start <= now && now <= stop }
    }

    pub fn asleep(&self, at: NaiveDateTime) -> bool {
        self.sleepable(at) || self.sleeping(at)
    }

    pub fn guested(&self, at: NaiveDateTime) -> bool {
        self.command == "guest" && self.screen_duration_until(at) > 0
    }

    pub fn paused(&self) -> bool {
        self.command == "pause" && self.paused_at.is_some()
    }

    pub fn refreshable(&self, at: NaiveDateTime) -> bool {
        self.command == "screen_refresh" && self.commanded_at.is_some_and(|c| (0..FAST_REFRESH).contains(&(secs(at) - secs(c))))
    }

    /// Seconds until the device should wake.
    pub fn refresh_rate_until_wake(&self, at: NaiveDateTime, play: Option<i64>) -> i64 {
        if self.sleeping(at) {
            let stop = self.sleep_stop_at.unwrap_or_default();
            (stop - at.time()).num_seconds().rem_euclid(86400).max(1)
        } else if self.sleepable(at) {
            self.screen_duration_until(at)
        } else if self.refreshable(at) {
            FAST_REFRESH
        } else if self.guested(at) {
            self.refresh_rate.min(self.screen_duration_until(at)).max(1)
        } else {
            play.unwrap_or(self.refresh_rate)
        }
    }

    pub fn battery_percentage(&self) -> f64 {
        if self.battery_charge > 0.0 {
            return self.battery_charge;
        }
        let raw = ((self.battery_voltage - 3.0) / 0.012 * 100.0).round() / 100.0;
        match raw {
            r if r >= 88.0 => 100.0,
            r if r >= 85.0 => 95.0,
            r if r >= 83.0 => 90.0,
            r if r >= 10.0 => r,
            r if r <= 0.0 => 0.0,
            _ => 1.0,
        }
    }

    pub fn wifi_percentage(&self) -> i64 {
        match self.wifi_signal {
            0 => 0,
            s if s <= -91 => 10,
            -90..=-81 => 20,
            -80..=-71 => 30,
            -70..=-67 => 40,
            -66..=-62 => 50,
            -61..=-57 => 60,
            -56..=-52 => 70,
            -51..=-47 => 80,
            -46..=-40 => 90,
            _ => 100,
        }
    }

    pub async fn model<'c, E: Executor<'c, Database = Sqlite>>(&self, e: E) -> sqlx::Result<Option<super::model::Model>> {
        super::model::Model::find(e, self.model_id).await
    }

    /// Make exactly `ids` the devices on `playlist_id` (others on it get NULL).
    pub async fn mirror_playlist<'c, E: Executor<'c, Database = Sqlite>>(e: E, ids: &[i64], playlist_id: i64) -> sqlx::Result<u64> {
        let mut qb = QueryBuilder::new("UPDATE device SET playlist_id = CASE WHEN id IN (");
        let mut sep = qb.separated(", ");
        for id in ids {
            sep.push_bind(*id);
        }
        if ids.is_empty() {
            qb.push("NULL");
        }
        qb.push(") THEN ").push_bind(playlist_id).push(" ELSE NULL END WHERE playlist_id = ").push_bind(playlist_id);
        if !ids.is_empty() {
            qb.push(" OR id IN (");
            let mut sep = qb.separated(", ");
            for id in ids {
                sep.push_bind(*id);
            }
            qb.push(")");
        }
        Ok(qb.build().execute(e).await?.rows_affected())
    }

    /// A different version always updates. At the same version (a target switch, no signal confirms the install) the offer
    /// repeats until [`OFFER_CAP`] offers or [`OFFER_WINDOW_HOURS`] since the first one, so a lost response or failed OTA is retried but never loops.
    pub fn firmware_needs_update(&self, fw: &super::firmware::Firmware, at: NaiveDateTime) -> bool {
        if !self.firmware_update {
            return false;
        }
        if self.firmware_version.as_deref() != Some(fw.version.as_str()) {
            return true;
        }
        match self.firmware_served_id {
            Some(id) if id == fw.id => self.firmware_served_count < OFFER_CAP && self.firmware_served_at.is_some_and(|s| at - s < chrono::Duration::hours(OFFER_WINDOW_HOURS)),
            Some(_) => true,
            None => self.firmware_target.is_some() || self.firmware_served_count < 0,
        }
    }

    /// Record an offer made by `/api/display` (never by `/api/current_screen`). Version-differing offers mark the cap so reaching the version ends it.
    pub async fn record_firmware_offer(&self, pool: &sqlx::SqlitePool, fw: &super::firmware::Firmware, at: NaiveDateTime) -> sqlx::Result<()> {
        let same = self.firmware_version.as_deref() == Some(fw.version.as_str());
        let (count, since) = match (self.firmware_served_id == Some(fw.id), same) {
            (_, false) => (OFFER_CAP, self.firmware_served_at.filter(|_| self.firmware_served_id == Some(fw.id)).unwrap_or(at)),
            (true, true) => (self.firmware_served_count + 1, self.firmware_served_at.unwrap_or(at)),
            (false, true) => (1, at),
        };
        if self.firmware_served_id == Some(fw.id) && self.firmware_served_count == count {
            return Ok(());
        }
        sqlx::query("UPDATE device SET firmware_served_id = ?, firmware_served_count = ?, firmware_served_at = ? WHERE id = ?").bind(fw.id).bind(count).bind(since).bind(self.id).execute(pool).await?;
        Ok(())
    }

    /// Find by `api_key`; with no attrs return the device, else update it (bumps `updated_at`). `None` if unknown.
    pub async fn update_by_api_key(conn: &mut sqlx::SqliteConnection, api_key: &str, a: &Attrs) -> sqlx::Result<Option<Self>> {
        let Some(device) = Self::find_by(&mut *conn, &attrs(serde_json::json!({ "api_key": api_key }))).await? else { return Ok(None) };
        if a.is_empty() { Ok(Some(device)) } else { Self::update(&mut *conn, device.id, a).await }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac_is_locally_administered() {
        let m = random_mac();
        assert_eq!(m.len(), 17);
        assert_eq!(u8::from_str_radix(&m[0..2], 16).unwrap() & 0x03, 0x02);
    }
}
