//! JS `transform` step for polled data (larapaper `TransformService` / `LocalTransformProvider`, language `node`).
//!
//! Security model (user code is untrusted). Each run spawns a fresh `node` process:
//! - empty environment, cwd = system temp dir, stdin carries `{code, input, timeout}`, stdout is capped;
//! - `--permission` with no `--allow-*` grants (no fs, child processes, workers, addons, wasi);
//! - `--disallow-code-generation-from-strings --no-addons --max-old-space-size=<MB>`;
//! - the runner evaluates user code in a `node:vm` context with a null-prototype global (no `process`, `require`,
//!   `import()`, `fetch`, sockets or timers), so scripts cannot reach the network at all; only strings cross realms;
//! - `vm` timeout for synchronous code, plus a parent-side hard kill (`kill_on_drop` + tokio timeout) for everything else.
//!
//! Enabled only with `TRANSFORM_PROVIDER=local`. Needs Node >= 24 (stable `--permission`).

use std::{process::Stdio, time::Duration};

use serde_json::{Value, json};
use tokio::{io::AsyncReadExt, io::AsyncWriteExt, process::Command};

const RUNNER: &str = include_str!("transform_runner.mjs");

#[derive(Clone, Debug)]
pub struct Settings {
    pub node_binary: String,
    pub timeout: Duration,
    pub memory_mb: u64,
    pub max_output: usize,
}

/// `env_clear` also drops `PATH`, so look the binary up in the server's own `PATH`.
fn resolve(bin: &str) -> Option<std::path::PathBuf> {
    if bin.contains('/') {
        return Some(bin.into());
    }
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(bin)).find(|p| p.is_file())
}

/// Transform `input` (top-level keys of the polled data, plus `trmnl`) with `code`. The result never has `trmnl`.
pub async fn run(cfg: &Settings, language: &str, code: &str, input: Value) -> Result<Value, String> {
    if !language.trim().eq_ignore_ascii_case("node") {
        return Err(format!("Transform language [{}] is not available on this server", language.trim()));
    }
    if code.trim().is_empty() {
        return Err("Transform code and language are required".into());
    }
    let node = resolve(&cfg.node_binary).ok_or("Transform execution failed")?;
    let mut child = Command::new(node)
        .args(["--permission", "--disallow-code-generation-from-strings", "--no-addons"])
        .arg(format!("--max-old-space-size={}", cfg.memory_mb))
        .args(["--input-type=module", "--eval", RUNNER])
        .env_clear()
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| "Transform execution failed".to_owned())?;
    let request = json!({ "code": code, "input": input, "timeout": cfg.timeout.as_millis() as u64 }).to_string();
    let mut stdin = child.stdin.take().ok_or("Transform execution failed")?;
    let stdout = child.stdout.take().ok_or("Transform execution failed")?;
    let mut stderr = child.stderr.take().ok_or("Transform execution failed")?;
    let limit = cfg.max_output as u64 + 1;
    // keep the first 4 KiB of stderr, drain the rest so the child never blocks on it
    let diag = tokio::spawn(async move {
        let mut err = vec![];
        let _ = (&mut stderr).take(4096).read_to_end(&mut err).await;
        let _ = tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await;
        err
    });
    let work = async {
        // the child may exit before reading everything (e.g. memory limit): a write error shows up as a missing reply
        let _ = stdin.write_all(request.as_bytes()).await;
        drop(stdin);
        let mut out = vec![];
        let _ = stdout.take(limit).read_to_end(&mut out).await;
        out
    };
    // the runner enforces `timeout` itself; the grace period covers startup and stuck microtask loops
    let Ok(out) = tokio::time::timeout(cfg.timeout + Duration::from_secs(2), work).await else {
        diag.abort();
        return Err(format!("Transform timed out after {} seconds", cfg.timeout.as_secs()));
    };
    let _ = child.kill().await;
    let err = diag.await.unwrap_or_default();
    if out.len() as u64 >= limit {
        return Err("Transform output exceeds maximum allowed size".into());
    }
    let Some(reply) = String::from_utf8_lossy(&out).lines().last().and_then(|l| serde_json::from_str::<Value>(l).ok()) else {
        let diag = String::from_utf8_lossy(&err);
        return Err(if diag.contains("heap out of memory") { "Transform exceeded the memory limit".into() } else { "Transform execution failed".into() });
    };
    if reply["ok"] != true {
        return Err(reply["error"].as_str().unwrap_or("Transform execution failed").chars().take(1000).collect());
    }
    let mut output: Value = reply["output"].as_str().and_then(|s| serde_json::from_str(s).ok()).ok_or("Transform must return JSON-serializable data")?;
    if let Some(m) = output.as_object_mut() {
        m.remove("trmnl");
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> Settings {
        Settings { node_binary: "node".into(), timeout: Duration::from_secs(2), memory_mb: 64, max_output: 1 << 20 }
    }

    async fn go(code: &str) -> Result<Value, String> {
        run(&cfg(), "node", code, json!({"source_1": {"n": [1, 2, 3]}, "trmnl": {}})).await
    }

    fn node_ok() -> bool {
        std::process::Command::new("node").arg("--permission").arg("-e").arg("0").output().is_ok_and(|o| o.status.success())
    }

    #[tokio::test]
    async fn transforms_and_strips_trmnl() {
        if !node_ok() {
            return;
        }
        assert_eq!(go("export function run(d){ return {total: d.source_1.n.length, trmnl: 1}; }").await.unwrap(), json!({"total": 3}));
        assert_eq!(go("const transform = async (d) => ({a: 1});").await.unwrap(), json!({"a": 1}));
        assert!(go("let x = 1;").await.unwrap_err().contains("function"));
        assert_eq!(go("function run(){ throw new Error('boom') }").await.unwrap_err(), "boom");
    }

    #[tokio::test]
    async fn sandbox_denies_host_access_and_loops() {
        if !node_ok() {
            return;
        }
        assert!(go("function run(){ return {p: typeof process, r: typeof require, f: typeof fetch}; }").await.unwrap() == json!({"p": "undefined", "r": "undefined", "f": "undefined"}));
        assert!(go("function run(){ return eval('1'); }").await.is_err());
        assert!(go("function run(){ return this.constructor.constructor('return process')().exit; }").await.is_err());
        assert!(go("function run(){ while(true){} }").await.is_err());
        let big = go("function run(){ return {s: 'x'.repeat(5e6)}; }");
        assert_eq!(big.await.unwrap_err(), "Transform output exceeds maximum allowed size");
        assert!(run(&cfg(), "python", "x", json!({})).await.is_err());
    }
}
