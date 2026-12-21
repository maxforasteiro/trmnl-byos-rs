//! Recipe catalogs: community YAML catalog (larapaper `catalog/index`) and TRMNL recipe archive import.

use std::{
    collections::HashMap,
    io::{Cursor, Read},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

use serde_json::{Value, json};

use crate::models::{Attrs, attrs};

const TTL: Duration = Duration::from_secs(12 * 3600);
const MAX_FILE: u64 = 4_096_000;
const MAX_ENTRIES: usize = 5000;
const ZIP_TIMEOUT: u64 = 60;

pub type Files = Vec<(String, Vec<u8>)>;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub description: String,
    pub author: String,
    pub github: Option<String>,
    pub license: Option<String>,
    pub zip_url: Option<String>,
    pub zip_entry_path: Option<String>,
    pub repo_url: Option<String>,
    pub logo_url: Option<String>,
    pub screenshot_url: Option<String>,
    pub learn_more_url: Option<String>,
}

pub fn client(secs: u64) -> Option<reqwest::Client> {
    reqwest::Client::builder().timeout(Duration::from_secs(secs.max(1))).build().ok()
}

/// `a.b.c` numeric comparison (`version_compare`); missing parts count as 0.
fn version_lt(a: &str, b: &str) -> bool {
    let parts = |v: &str| v.trim_start_matches('v').split('.').map(|p| p.chars().take_while(char::is_ascii_digit).collect::<String>().parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
    let (a, b) = (parts(a), parts(b));
    (0..a.len().max(b.len())).map(|i| (a.get(i).copied().unwrap_or(0), b.get(i).copied().unwrap_or(0))).find(|(x, y)| x != y).is_some_and(|(x, y)| x < y)
}

/// Parse the catalog YAML (map id -> entry). Entries are kept when `byos.byos_rs.compatibility` is true (and
/// `min_version` <= `version`); entries without a `byos_rs` section fall back to `byos.byos_laravel.compatibility`
/// (its `min_version` is a Laravel-app version and is ignored). Sorted by name.
pub fn parse(yaml: &str, version: &str) -> Vec<Entry> {
    let Some(Value::Object(map)) = serde_yaml::from_str::<serde_yaml::Value>(yaml).ok().and_then(|y| serde_json::to_value(y).ok()) else { return vec![] };
    let text = |v: &Value, p: &str| v.pointer(p).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned);
    let mut out: Vec<Entry> = map
        .iter()
        .filter(|(_, p)| {
            if let Some(rs) = p.pointer("/byos/byos_rs") {
                rs.get("compatibility").and_then(Value::as_bool).unwrap_or(false) && text(rs, "/min_version").is_none_or(|m| !version_lt(version, &m))
            } else {
                p.pointer("/byos/byos_laravel/compatibility").and_then(Value::as_bool).unwrap_or(false)
            }
        })
        .map(|(id, p)| Entry {
            id: id.clone(),
            name: text(p, "/name").unwrap_or_else(|| "Unknown Plugin".into()),
            description: ammonia::clean(&text(p, "/author_bio/description").unwrap_or_default()),
            author: text(p, "/author/name").unwrap_or_else(|| "Unknown Author".into()),
            github: text(p, "/author/github"),
            license: text(p, "/license"),
            zip_url: text(p, "/trmnlp/zip_url"),
            zip_entry_path: text(p, "/trmnlp/zip_entry_path"),
            repo_url: text(p, "/trmnlp/repo"),
            logo_url: text(p, "/logo_url"),
            screenshot_url: text(p, "/screenshot_url"),
            learn_more_url: text(p, "/author_bio/learn_more_url"),
        })
        .collect();
    out.sort_by_key(|e| e.name.to_lowercase());
    out
}

type Cache = Mutex<HashMap<String, (Instant, Vec<Entry>)>>;

/// Catalog entries, cached for 12 h per URL. Failures are not cached.
pub async fn load(url: &str, timeout: u64) -> Result<Vec<Entry>, String> {
    static CACHE: OnceLock<Cache> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some((at, v)) = cache.lock().unwrap().get(url)
        && at.elapsed() < TTL
    {
        return Ok(v.clone());
    }
    let err = |_| "Unable to load catalog.".to_owned();
    let body = client(timeout).ok_or("Unable to load catalog.")?.get(url).send().await.map_err(err)?.error_for_status().map_err(err)?.text().await.map_err(err)?;
    let entries = parse(&body, env!("CARGO_PKG_VERSION"));
    cache.lock().unwrap().insert(url.to_owned(), (Instant::now(), entries.clone()));
    Ok(entries)
}

/// Download a zip and return the plugin files (flat names) of the directory holding `settings.yml`.
pub async fn download(url: &str, entry_path: Option<&str>) -> Result<Files, String> {
    const ERR: &str = "Unable to download archive.";
    let bytes = client(ZIP_TIMEOUT).ok_or(ERR)?.get(url).send().await.map_err(|_| ERR)?.error_for_status().map_err(|_| ERR)?.bytes().await.map_err(|_| ERR)?;
    locate(unzip_tree(&bytes).map_err(|e| format!("Import {e}."))?, entry_path)
}

fn unzip_tree(data: &[u8]) -> anyhow::Result<Files> {
    let mut z = zip::ZipArchive::new(Cursor::new(data))?;
    anyhow::ensure!(z.len() <= MAX_ENTRIES, "archive has too many entries");
    let mut out = vec![];
    for i in 0..z.len() {
        let f = z.by_index(i)?;
        let name = f.name().replace('\\', "/");
        if f.is_dir() || name.starts_with('/') || name.split('/').any(|s| s == "..") {
            continue;
        }
        let mut buf = vec![];
        f.take(MAX_FILE).read_to_end(&mut buf)?;
        out.push((name, buf));
    }
    Ok(out)
}

/// Pick the directory with `settings.yml` (monorepo `entry_path`, its `src/`, or the shallowest one) and flatten it.
pub fn locate(files: Files, entry_path: Option<&str>) -> Result<Files, String> {
    let dir_of = |n: &str| n.rsplit_once('/').map_or("", |(d, _)| d).to_owned();
    let dirs: Vec<String> = files.iter().filter(|(n, _)| n.rsplit('/').next() == Some("settings.yml")).map(|(n, _)| dir_of(n)).collect();
    let e = entry_path.map(|p| p.trim_matches('/')).filter(|p| !p.is_empty());
    let hit = |d: &&String| e.is_some_and(|e| [e.to_owned(), format!("{e}/src")].iter().any(|t| *d == t || d.ends_with(&format!("/{t}"))));
    let dir = dirs
        .iter()
        .filter(hit)
        .min_by_key(|d| d.len())
        .or_else(|| dirs.iter().min_by_key(|d| (!(d.as_str() == "src" || d.ends_with("/src")), d.matches('/').count())))
        .ok_or("Import settings.yml is missing.")?;
    Ok(files.into_iter().filter(|(n, _)| dir_of(n) == *dir).map(|(n, b)| (n.rsplit('/').next().unwrap_or(&n).to_owned(), b)).collect())
}

/// Content hash of a plugin's files; catalog entries carry no version, so this is what "updated" means.
pub fn version(files: &[(String, Vec<u8>)]) -> String {
    use sha2::{Digest, Sha256};
    let mut sorted: Vec<_> = files.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    let mut h = Sha256::new();
    for (n, b) in sorted {
        h.update(n.as_bytes());
        h.update([0]);
        h.update(b);
        h.update([0]);
    }
    hex::encode(&h.finalize()[..8])
}

/// Field `keyname`s of a `custom_fields` list, sorted.
pub fn field_keys(fields: &Value) -> Vec<String> {
    let mut k: Vec<String> = fields.as_array().into_iter().flatten().filter_map(|f| f.get("keyname").and_then(Value::as_str)).map(str::to_owned).collect();
    k.sort();
    k
}

/// Terminus transformation of a TRMNL plugin (`settings.yml` + liquid templates) into extension attrs + exchanges.
pub fn transform(files: &[(String, Vec<u8>)]) -> Result<(Attrs, Vec<Attrs>), String> {
    let get = |n: &str| files.iter().find(|(name, _)| name == n).map(|(_, b)| String::from_utf8_lossy(b).trim_start_matches('\u{feff}').to_owned());
    let settings = get("settings.yml").ok_or("Import settings.yml is missing.")?;
    // trmnlp files may start with a `---` marker followed by the real document
    let settings = settings.split_once("\n---").filter(|_| settings.starts_with("---")).map_or(settings.as_str(), |(_, r)| r);
    let y: Value = serde_yaml::from_str::<serde_yaml::Value>(settings).ok().and_then(|y| serde_json::to_value(y).ok()).ok_or("Import settings.yml is invalid.")?;
    let name = y.get("name").and_then(Value::as_str).ok_or("Import name is missing.")?.to_owned();
    let slug: String = name.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    let kind = match y.get("strategy").and_then(Value::as_str).unwrap_or("polling") {
        "webhook" => "webhook",
        "static" => "static",
        _ => "poll",
    };
    let first = |names: &[&str]| names.iter().find_map(|n| get(n));
    let body = first(&["full.liquid", "full.html.liquid", "markup_full.liquid", "half_horizontal.liquid", "half_vertical.liquid", "quadrant.liquid"]).ok_or("Import full.liquid is missing.")?;
    let template = match first(&["shared.liquid", "shared.html.liquid"]) {
        Some(shared) => format!("{shared}\n{body}"),
        None => body,
    };
    let mut values = serde_json::Map::new();
    for f in y.get("custom_fields").and_then(Value::as_array).into_iter().flatten() {
        if let (Some(k), Some(d)) = (f.get("keyname").and_then(Value::as_str), f.get("default")) {
            values.insert(k.into(), d.clone());
        }
    }
    let ext = attrs(json!({
        "name": slug, "label": name, "kind": kind, "template": template,
        "fields": y.get("custom_fields").cloned().unwrap_or(json!([])),
        "data": { "values": values },
        "static_body": y.get("static_data").and_then(Value::as_str).and_then(|s| serde_json::from_str::<Value>(s).ok()).unwrap_or(json!({})),
        "description": y.get("description").cloned().unwrap_or(Value::Null),
    }));
    let urls = y.get("polling_url").and_then(Value::as_str).unwrap_or_default().trim().replace(',', "\n");
    let exchanges = if kind == "poll" && !urls.is_empty() {
        let headers: serde_json::Map<String, Value> =
            y.get("polling_headers").and_then(Value::as_str).unwrap_or_default().split('&').filter_map(|kv| kv.split_once('=')).map(|(k, v)| (k.to_owned(), Value::from(v))).collect();
        vec![attrs(json!({ "template": urls, "verb": y.get("polling_verb").and_then(Value::as_str).unwrap_or("get").to_lowercase(), "headers": headers }))]
    } else {
        vec![]
    };
    Ok((ext, exchanges))
}

#[cfg(test)]
mod tests {
    use super::*;

    const YAML: &str = "
b_plugin:
  name: Beta
  license: MIT
  author: {name: Ann}
  author_bio: {description: '<b>hi</b><script>x</script>'}
  byos: {byos_laravel: {compatibility: true, min_version: '9.9.9'}}
  trmnlp: {zip_url: 'https://x/z.zip', zip_entry_path: plugins/b}
a_plugin:
  name: Alpha
  byos: {byos_rs: {compatibility: true, min_version: '0.1.0'}}
c_plugin:
  name: New
  byos: {byos_rs: {compatibility: true, min_version: '2.0'}}
d_plugin:
  name: No
  byos: {byos_laravel: {compatibility: false}}
";

    #[test]
    fn filters_and_maps() {
        let v = parse(YAML, "0.1.0");
        assert_eq!(v.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["a_plugin", "b_plugin"]);
        assert_eq!(v[1].description, "<b>hi</b>");
        assert_eq!(v[1].zip_entry_path.as_deref(), Some("plugins/b"));
        assert_eq!(v[0].author, "Unknown Author");
        assert!(version_lt("0.9", "0.10") && !version_lt("1.0", "1.0.0"));
    }

    #[test]
    fn locates_monorepo_dir() {
        let f = |n: &str| (n.to_owned(), vec![]);
        let files = vec![f("r-main/a/src/settings.yml"), f("r-main/a/src/full.liquid"), f("r-main/b/src/settings.yml"), f("r-main/b/src/full.liquid"), f("r-main/b/readme.md")];
        let got = locate(files.clone(), Some("b")).unwrap();
        assert_eq!(got.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["settings.yml", "full.liquid"]);
        assert!(locate(vec![f("x.txt")], None).is_err());
    }

    #[test]
    fn transform_shared_and_marker() {
        let files: Files = vec![("settings.yml".into(), b"---\nname: Hi There\nstrategy: static\n".to_vec()), ("full.liquid".into(), b"F".to_vec()), ("shared.liquid".into(), b"S".to_vec())];
        let (ext, _) = transform(&files).unwrap();
        assert_eq!(ext["template"], "S\nF");
        assert_eq!(ext["name"], "hi_there");
    }
}
