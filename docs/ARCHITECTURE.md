# Architecture and ownership

Single binary (`src/main.rs`) over a library (`src/lib.rs`). `lib.rs::app(state)` = `/up` + `api::router()` + `web::router()`.
Handlers get `State<AppState>` (`db: SqlitePool`, `config: Arc<Config>`, `jobs: jobs::Queue`, `cookie_key`).

## Module map and owners

| Path | Owner | Notes |
|---|---|---|
| `Cargo.toml`, `src/main.rs`, `src/lib.rs`, `src/config.rs`, `src/db.rs`, `src/state.rs`, `src/error.rs`, `migrations/`, `data/` | foundation | Additive-only changes by others; if you need a new dep, add one line to `Cargo.toml` and `git pull --rebase` first. Schema changes: new `migrations/000N_*.sql`, never edit `0001`. |
| `src/models/*` | foundation (data layer) | One file per table. Extra repository fns go in the model's file; if two agents need the same model file, keep edits to separate `impl` blocks and rebase often. |
| `src/api/**` | API agent | `api::router()` returns routes already prefixed with `/api`. |
| `src/web/**`, `templates/`, `public/` | web agent | Also owns `src/auth.rs` after foundation (login/register/logout flows reuse its helpers). |
| `src/render/**` | render agent | HTML -> PNG/BMP pipeline, storage of screen images. Expose plain async fns; no router. |
| `src/jobs/handlers.rs` | jobs agent | Implements each `jobs::kind::*`. `queue.rs`/`scheduler.rs` are foundation: change only if a spec requires it. |
| `tests/common/mod.rs` | foundation | Add new helpers; do not change existing signatures. Each agent adds its own `tests/<area>.rs`. |

Do not add `mod` lines to another owner's `mod.rs` for your own files: add submodules inside your own tree.

## Conventions

- **Errors**: handlers return `AppResult<T>` (`error::AppError`). `?` on `sqlx::Error` maps to RFC 7807 problems
  (unique -> 409, check/enum, FK, not-null -> 422, `RowNotFound` -> 404). To get the offending value into the message use
  `AppError::from_db(err, Some(&attrs)).instance("/api/...")`. Validation: `AppError::validation(type_anchor, instance, errors_json)`.
- **Models**: runtime `sqlx` queries only (no `query!`, no live DB needed to build). Writes take `Attrs` (JSON object; column
  whitelist enforced by `Table::COLUMNS`). Common fns via `crud!`: `all find find_by where_ search create update delete delete_where`;
  all are generic over an sqlx `Executor` (`&pool` or `&mut *tx`). `update` sets `updated_at` (except `screen_template`, `device_sensor`).
  Orderings follow data.md §2 (`Model`/`Palette` by label, `Screen` by `updated_at DESC`, logs/sensors DESC...).
  `find_by` returns the first match (Ruby raised on >1).
- **Types**: ids `i64`; timestamps `NaiveDateTime` (UTC; stored `YYYY-MM-DD HH:MM:SS.fff`); times `NaiveTime`; booleans `bool`
  (0/1 + CHECK); JSON/array columns `Json<..>`; enums are `String` + SQL `CHECK` (violations surface as `invalid_enum`).
  When writing, pass timestamps as `"YYYY-MM-DD HH:MM:SS"` strings in `Attrs`.
- **Transactions**: use `pool.begin()`, pass `&mut *tx`. Multi-step repo fns that need one take `&SqlitePool` (e.g. `Playlist::create_with_items`).
  Never hold a pooled connection while calling something that uses the pool: the in-memory test pool has a single connection.
- **Jobs**: `state.jobs.enqueue(kind, json!([args...]))` / `enqueue_in(kind, args, Duration)`. Args are always a JSON array.
  Extension create/update/delete must call `jobs::scheduler::sync_extension(pool, &ext, old_name)` / `scheduler::delete(pool, "extension-<name>")`
  (and enqueue `exchange_refresh` on exchange create/update).
- **Auth**: web routes take `auth::WebUser`, management API routes take `auth::ApiUser`. Device endpoints (`/api/setup|display|log`) use headers only.
- **Config**: read from `state.config`; never `std::env` in handlers. Add settings in `config.rs`.
- **Tests**: `tests/common::TestApp::new()` / `::seeded()` (embedded palettes+models). Use `json(method, uri, auth, body)`; assert with `body_json`.
- **Style**: `cargo fmt` is not enforced yet (no rustfmt config); keep `cargo clippy --all-targets` warning-free.

## Known gaps / decisions

- JSON login/refresh are in `src/api/jwt.rs` (`POST /api/login`, `POST /api/jwt`; not `/login`, which the web UI owns). Web login/logout/register: web agent.
- Rack::Attack equivalents live in `src/api/guard.rs` (layer in `lib.rs::app`; client IP from `ConnectInfo` + `X-Forwarded-For`). `Guard` is also injected as a request extension for the login throttle.
- Firmware rows need a downloaded file: seed only covers palettes + models (`data/firmware.json` is embedded as `db::FIRMWARE` for the sync job).
- `Extension::to_cron` mirrors Ruby `Croner` (calendar-aligned `*/N`); cron runs in server-local time (`TZ`).
- Static serving (`/uploads`, `/fonts`, `/assets`) is not wired: web agent mounts `tower_http::services::ServeDir` on `config.public_root`.

## Render module API (`src/render`, render agent)
All fns are async/sync Rust returning `anyhow::Result` (jobs map errors to retries); no router.
- `render::render_screen(&AppState, RenderRequest) -> Screen`: builds the `Mold` (model from `model_id`, else the device's model; palette from the model default),
  runs HTML (Chrome screenshot) or Image (local path/URL, `preprocessed` = no conversion) pipeline, converts (rotate/resize/crop/dither/posterize; PNG or BMP3),
  stores the file, **upserts on `(name, model_id)`**; the replaced file is removed by a `store_delete` job (args `[id]`, 60 s delay).
  `RenderRequest { model_id, device_id, extension_id, template_id, name, label, kind, mode, source }`, `Source::{Html{content, sanitize}, Image{location, preprocessed}}`.
  Helpers: `RenderRequest::{html, image, from_template(&ScreenTemplate, model_id), interrupt(&Device, kind, message)}`.
- `render::render_screen_cached`: Ruby `Screens::Creator` (find by `(device_id, model_id, kind)`, else render + insert).
  `render::render_interrupt(&state, &device, kind, message)`: welcome/sleep/identify cached, error/guest/refresh re-rendered (`generators::KINDS`).
- `render::render_bytes(&state, &req) -> (Mold, Vec<u8>)`: pipeline without DB/storage.
- Files: `render::delete_screen(&state, id)` (row + file), `validate_upload`, `store_upload(&state, screen_id, bytes, filename)` (replace image),
  `create_from_upload(&state, model_id, name, label, bytes, filename)`, job bodies `delete_stored(&state, id)` (`store_delete`) / `delete_cached(&state, id)` (`cache_delete`).
  `render::storage`: `put/put_cache/promote/read/delete/delete_cache/path/valid_id`, layout `<public_root>/uploads/<hex32>.<ext>` (+ `uploads/cache/`); serve `/uploads` via ServeDir on `public_root`.
- Extension flow (jobs agent): `render::liquid::render(template, &json_ctx)` (trmnl filters; `{% template n %}..{% endtemplate %}` blocks become `{% render 'n' %}` partials);
  `render::sanitize::sanitize(fragment)`; `render::layout::extension_document(sanitized, screen_variables)`; then `render_screen` with `Source::Html{content: doc, sanitize: false}`.
- Chrome: `CHROME_BIN` env or probed install path (headless CLI), or `CHROME_URL` (browserless `POST /screenshot`; `CHROME_SHARES_FS=true` keeps `file://` vendor/fonts links and is only valid with the bundled `renderer` binary (or any renderer that opens the html as a `file://` page and mounts `PUBLIC_ROOT/vendor` and the fonts dir read-only at the same absolute paths); NOT with stock browserless, which renders posted html on about:blank where Chromium blocks `file://` subresources). Max 3 concurrent renders.
- Framework assets (`render::vendor`): `plugins.css/js` from trmnl.com are cached in `<PUBLIC_ROOT>/vendor/` (`VENDOR_ROOT` overrides). `main` downloads missing files in the background at startup (local Chrome only; the css gets `/fonts/` rewritten to `file://<FONTS_ROOT>/`); `tools/fetch_vendor.sh` pre-seeds them (Docker build does). The layout links `file://` when both files exist, else the remote URLs. Not committed (~19 MB).
- `render::importer::import(&state, dir)` = Ruby `Screens::Importer` (CLI: `trmnl-byos import <dir>`); sidecar format documented in the module (Ruby's `metapath` format is not reproduced). `render::faux::Faux` = `Screens::Faux`; `static/screen_wiper.png` (800x480 white, absent in Ruby) backs `screen_wipe`.
