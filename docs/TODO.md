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
- Done: JS **transform** for `poll` extensions (`src/extensions/transform.rs` + `transform_runner.mjs`, migration 0005 `extension.transform_language`/`transform_code`; language `node` only). Opt-in with `TRANSFORM_PROVIDER=local` (+ `TRANSFORM_NODE_BINARY`, `TRANSFORM_TIMEOUT_SECONDS`=5, `TRANSFORM_MEMORY_LIMIT_MB`=128, `TRANSFORM_MAX_OUTPUT_BYTES`=1 MiB). Needs Node >= 24. Sandbox: fresh `node --permission` (no grants) `--disallow-code-generation-from-strings --no-addons --max-old-space-size`, empty env, user code in a null-prototype `node:vm` context (no `process`/`require`/`fetch`/timers => no network, no fs), `vm` timeout plus parent hard kill, capped stdout. Input = polled `source_N` + `data` + `trmnl`; output object replaces them; failure logs and keeps untransformed data (larapaper behavior). Not done: transform for `static` kind, `fetch()` inside transforms, `transform_error` column, web form fields (set via `Attrs`/API only), `http` provider.
- Done: recurring iCal events (RRULE/RDATE/EXDATE) expand to occurrences in `[now-7d, now+45d]` (larapaper window). Supported: FREQ DAILY/WEEKLY/MONTHLY/YEARLY, INTERVAL, COUNT, UNTIL, BYDAY (with ordinals), BYMONTHDAY (negatives), BYMONTH, TZID/DST. Rules with other parts (BYSETPOS, BYWEEKNO, BYYEARDAY, BYHOUR...) are left unexpanded (master event as before). Caps: 1000 occurrences, ~110 y scan. Non-recurring events are not window-filtered.
- Not done: `image` webhook upload (WP-E reuses `webhook_token`).

## WP-D mashups (done) / remaining

- Done: `render::mashup` (8 layouts, slot-size table, `build`/`html`/`render_screen`/`render_item`, scale classes `screen--scale-*` / `screen--text-scale-*`); migration `0003_mashup.sql` (`extension.template_{half_horizontal,half_vertical,quadrant,shared}`, `playlist_item.mashup`/`text_scale_level`, `device.scale_level`); `generate::markup_for_size` (shared + size template, fallback `template`); `web/playlists_mashup.rs` (create/edit mashup items from the playlist item form); mashup screens re-render after `extension_screen` jobs.
- Not done: catalog/recipe import-export of per-size templates (`catalog::transform` still folds half/quadrant into `template`; zip export only has `template.html.liquid`); `scale_level` is applied only to mashup screens (single-extension screens keep `{{ extension.css_classes }}`); Chromium render of a mashup is untested (no `#[ignore]` test); a mashup slot with `TRMNL_SKIP_DISPLAY` is not honoured; editing a mashup cannot change its device/model.
