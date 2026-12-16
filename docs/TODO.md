# TODO (foundation leftovers)

- Rate limiting / UA blocklist layers (docs/spec/api.md §0.2.3).
- Optional: expression index on `screen(json_extract(image_data,'$.id'))`.
- Eager-loading helpers (`with_associations`) are per-model methods only; add as handlers need them.

# Web UI leftovers

- Gallery/catalog import (`extensions/catalog.rs::transform`) handles `---` settings, shared.liquid prepend and half/quadrant fallback; per-layout templates and Ruby's remote transformers are not supported.
- Assets: rebuild `static/` with `assets/build.sh` (needs `npm ci` in `assets/`); `ASSETS_ROOT` overrides the static dir (default `<crate>/static`).
- `tools/gen_popovers.py` regenerates `templates/popovers/**` + `src/web/popovers_data.rs` from the Ruby ERB.

## WP-C data-source engine (done) / remaining

- Done: public `GET|POST /api/webhooks/{token}` (`src/api/webhooks.rs`; `extension.webhook_token` via migration 0002, assigned by a DB trigger so `create` RETURNING rows show `null`, re-read to get it), merge strategies `deep_merge`/`stream`+`stream_limit`, 413 above `MAX_PAYLOAD_BYTES` (5 MiB - 512), payload stored in `extension.data.merge_variables` and exposed to templates as `data` plus top-level keys; iCal parser `src/extensions/ical.rs` (alarms, durations, `TZID`, `VTIMEZONE`); POST bodies (raw string / JSON / form by `Content-Type`); larapaper `data.IDX_n` view (`exchange::idx_view`) next to `source_N`; filters `json parse_json urlEncode strip_html pluralize where_exp`; `TRMNL_SKIP_DISPLAY` (payload flag or `window.TRMNL_SKIP_DISPLAY = true` script) skips the screen upsert.
- Not done: JS **transform** step. No embedded JS engine is a dependency (boa/rquickjs/deno_core are heavy); options: shell out to an external `node`/`deno` with a timeout, or add `boa_engine` behind a cargo feature. Larapaper's `transform_language`/`TransformService` has no Rust column yet.
- Not done: `image` webhook upload (WP-E reuses `webhook_token`), RRULE expansion of recurring iCal events (raw `recurrence_rule` is exposed).
