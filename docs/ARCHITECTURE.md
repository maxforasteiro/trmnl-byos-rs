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

- Refresh-token flow (`POST /api/jwt`, `user_jwt_refresh_key`) and login/logout/register routes: API/web agents (helpers exist in `auth.rs`, `models/user_auth.rs`).
- Rack::Attack equivalents (rate limit, UA blocklist) are not implemented: add as tower layers in `lib.rs::app` (coordinate with foundation).
- Firmware rows need a downloaded file: seed only covers palettes + models (`data/firmware.json` is embedded as `db::FIRMWARE` for the sync job).
- `Extension::to_cron` is an approximation of Ruby's Croner mapping (week interval > 1 ignored). Cron is evaluated in UTC.
- Static serving (`/uploads`, `/fonts`, `/assets`) is not wired: web agent mounts `tower_http::services::ServeDir` on `config.public_root`.

## Render module API (`src/render`, render agent)
All fns are plain async/sync Rust; no router. Errors are `anyhow::Error` (jobs map them to retries) unless noted.
- `render::render_screen(&AppState, RenderRequest) -> anyhow::Result<Screen>`: mold build (model from `model_id` or the device's model),
  HTML/Unprocessed/Preprocessed pipeline, store file, **upsert on `(name, model_id)`**, delete replaced file. `RenderRequest { model_id, device_id,
  extension_id, template_id, name, label, kind, mode, source: Source }`; `Source::{Html(String), Image{location, preprocessed}}` (`location` = path or http(s) URL).
  `RenderRequest::html(name,label,html)` / `::image(..)` / `..Default::default()` helpers.
- `render::render_screen_cached(&AppState, RenderRequest)`: Ruby `Screens::Creator` (welcome/sleep/identify): returns existing screen for `(device_id, model_id, kind)` else renders and inserts.
- `render::delete_screen(&AppState, screen_id)`: deletes row and image file. `render::store_upload(&AppState, screen_id, bytes, filename)`: validate (png/bmp by magic), promote to store, replace screen image (old file deleted via `store_delete` job in 60 s).
- `render::storage`: `put(root, bytes, ext) -> id`, `path(root, id)`, `delete(root, id)`; layout `<public_root>/uploads/<hex32>.<ext>`, cache in `uploads/cache/`.
- `render::liquid::render(template, &serde_json::Value) -> Result<String>` (all trmnl filters + `{% template %}` tag); `render::sanitize::sanitize(html) -> String`;
  `render::layout::extension_document(content, screen_variables) -> String` (Ruby `extension.html.erb` wrapper).
- `render::image`: `convert(png_bytes, &Mold) -> Result<Vec<u8>>`, `write_png`, `write_bmp3`, dither fns.
- Chromium: `render::chromium::screenshot(&Config, html, width, height) -> Result<Vec<u8>>` (headless Chrome CLI; honours `CHROME_BIN` env, else probes common paths).
