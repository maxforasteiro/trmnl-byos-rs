# Feature parity: larapaper (PHP/Laravel) vs trmnl-byos-rs

Source: `/Users/maximilianforasteiro/code/larapaper` (read-only clone, Laravel 12 + Livewire/Flux + Sanctum/Fortify + Spatie Laravel Settings/Toggle, `bnussbau/laravel-trmnl-blade`, Browsershot/Puppeteer pipeline).
Target: this repo, a Rust port of **Terminus** (Ruby). Paths without prefix are in this repo; `lp:` paths are in larapaper.

> Method: static read of larapaper routes, models, migrations, services, jobs, MCP, Blade/Liquid views, docs; static read of this repo's `src/`, `migrations/0001_init.sql`, `docs/`. Nothing was executed. Items marked "verify" were not confirmed line-by-line.

## 0. Summary

The two products solve the same device-facing problem but with **different domain models**:

| Concept | larapaper | trmnl-byos-rs (Terminus) |
|---|---|---|
| Content unit | `Plugin` ("recipe"), one table, `plugin_type` = `recipe` / `image_webhook` / `screenshot` | `Extension` (`kind` image/poll/secure/static/webhook) + `ScreenTemplate` ("design") + `Screen` |
| Template language | Blade (`<x-trmnl::...>` components) **or** Liquid (TRMNL framework markup), per-layout markup (full/half_h/half_v/quadrant/shared) | Liquid only, one `template` per extension (+ `{% template %}` blocks) |
| Data sources | `polling` (multi-URL, GET/POST, headers/body), `webhook` (merge strategies), `static` (+ transform) | `poll` via **exchanges** (per-extension request rows), `static_body`, `webhook` (PATCH `/api/extensions/{id}`), `image`, `secure` |
| Display unit | `PlaylistItem` -> plugin (or **mashup** of 2-4 plugins) | `PlaylistItem` -> `Screen` (no mashups) |
| Catalog | trmnl.com recipes.json + a YAML community catalog, install by zip | trmnl.com gallery (`/extensions/gallery`), import by zip |
| Users | per-user ownership, Sanctum tokens, OIDC, passkeys, 2FA | accounts/users, Rodauth-style sessions, JWT |

Biggest gaps (owner priorities first):

1. **Built-in recipe catalog / UI designs**: larapaper ships **9 view files = 8 seeded example recipes** (weather, train/ÖBB, Home Assistant, Zen quotes, this-day-in-history, sunrise/sunset, pollen EU, iCal holidays) + 2 image-type native plugins + 8 mashup layouts + framework layout wrappers. We ship none of the recipes (only `design_welcome.html`). -> **WP-A**, **WP-B**.
2. **Data-source engine**: multi-URL polling with POST body/headers/Liquid substitution, iCal and XML parsers, merge-strategy webhooks, JS **transform** (serverless) step, payload size limits, TRMNL_SKIP_DISPLAY. We have single-source exchange polling + JSON/text/CSV/XML parsers. -> **WP-C**.
3. **Mashups** (8 layouts, 4 sizes) and `text_scale_level`/`scale_level`. -> **WP-D**.
4. Cloud proxy (trmnl.app), OIDC/passkeys/2FA/API-token abilities, MCP server, companion/trmnlp APIs, battery-low notifications, lab toggles. -> **WP-E**/**WP-F** (lower priority).

## 1. Route / endpoint inventory

Legend: **Y** present, **P** partial, **N** absent. `lp:routes/api.php`, `lp:routes/web.php`.

### 1.1 Device-facing API

| larapaper | Behaviour | Rust | Ref |
|---|---|---|---|
| `GET /api/setup` (throttle `device-setup`) | MAC header -> create/return device + api_key, friendly_id, image_url, message; `assign_new_devices` auto-join per user (+`assign_new_devices_until` window) | **Y** (Terminus semantic differs: no auto-join window) | `src/api/device.rs::setup` |
| `GET /api/display` (throttle `device-api`) | `RunDeviceDisplayCycle`: pause -> sleep -> mirror -> playlist; returns `image_url`, `filename`, `refresh_rate`, `update_firmware`, `firmware_url`, `reset_firmware`, `special_function`; telemetry (battery, rssi, fw, charging, USB, sensors header) | **Y** | `src/api/device.rs::display`, `api/interrupts.rs` |
| `POST /api/log` | device logs, `last_log_request` | **Y** | `device.rs::log`, `models/device_log.rs` |
| `GET /api/current_screen` | image of what device currently shows (by `Access-Token`) | **N** (verify; `/api/display` only) | `lp:app/Http/Controllers/Api/Firmware/CurrentScreenController.php` |
| `POST /api/screens` (deprecated) and `POST /api/display/update` (`ability:update-screen`) | push raw `markup` (Blade rendered if allowed) to device_id -> `GenerateScreenJob::dispatchSync` | **P**: `POST /api/screens` exists but is Terminus CRUD, not markup-push-to-device | `src/api/library.rs` |
| `GET/POST /api/display/status` | read/update device status fields by `device_id` (sleep mode, pause, refresh...) | **P** (device PATCH exists) | `api/devices.rs` |
| `GET /api/display/{plugin:uuid}/alias` | public image URL of a recipe rendered per `?device-model=` (default `og_png`), cacheable; needs `plugin.alias` | **N** | `lp:DisplayAliasController.php` |

### 1.2 Management API (Sanctum, `lp:routes/api.php`)

| Endpoint | Rust |
|---|---|
| `GET /api/user`, `GET /api/devices`, `GET/PATCH /api/devices/{id}`, `GET /api/device-models`, `GET /api/playlists`, `PATCH /api/playlists/{id}`, `GET /api/playlists/{id}/items`, `POST /api/playlist-items/{id}/cache/{clear,warm,refresh}` | **P**. We have fuller CRUD for devices/models/screens/playlists/firmware/extensions (+exchanges) under `/api/*` (`src/api/mod.rs`); no `user`, no playlist-item cache endpoints (no per-item image cache concept) |
| Plugin webhooks: `GET/POST /api/custom_plugins/{uuid}` (merge_variables, merge_strategy `deep_merge`/`stream`, `stream_limit`, 413 on oversize, GET returns current `merge_variables`); `POST /api/plugins/{uuid}/webhook` and BC `POST /api/plugin_settings/{uuid}/image` (handler dispatch; image upload PNG/BMP for `image_webhook`) | **P**: webhook extensions are updated via authenticated `PATCH /api/extensions/{id}`; **no public uuid-scoped, unauthenticated webhook URL, no merge strategies, no image upload webhook** (`src/api/extensions.rs`) |
| trmnlp (CLI) compat: `GET /api/me`, `GET/POST /api/plugin_settings`, `DELETE /api/plugin_settings/{trmnlp_id}`, `GET/POST /plugin_settings/{id}/archive` (zip export/import) , `/account` redirect to API tokens | **Y** (`CATALOG_URL`, `extensions/catalog.rs`) |
| TRMNL Companion app: `GET /api/companion/me`, `GET /api/companion/plugin_settings` (recipes with `data_strategy=webhook`, `plugin_id=37`), `POST /api/companion/plugin_settings/{id}/data` | **N** |
| JSON auth | larapaper: Sanctum personal access tokens (UI-created; types normal and `mcp`; abilities e.g. `update-screen`) vs ours `POST /api/login` + `/api/jwt` JWT | **Y (different mechanism)** `src/api/jwt.rs`. Ability-scoped long-lived API tokens: **N** |

### 1.3 Web UI (Livewire/Volt pages)

| larapaper page | Purpose | Rust |
|---|---|---|
| `/dashboard` (`device-dashboard`) | devices, battery/wifi icons, current screen, sensors | **Y** `src/web/dashboard.rs` (verify battery/wifi iconography, sensors) |
| `/devices`, `/devices/{id}/configure`, `/devices/{id}/logs` | device CRUD + extensive configure form, logs | **Y** `src/web/devices.rs`, `devices/logs.rs` |
| `/plugins` (+ `/plugins/recipe/{id}`, `/plugins/markup`, `/plugins/api`, `/plugins/type/{type}`, `/plugins/type/{type}/{id}`) | recipe list/editor (Monaco/CodeMirror), type picker, catalog install, trmnlp import/export, preview per size/device-model, API (polling) editor, webhook info | **P**: `/extensions` (+ `/build`, `/preview`, `/export`, `/import`, `/gallery`, `/clone`, exchanges, sensors) `src/web/extensions.rs`, `extensions/*` |
| Catalog tabs (`livewire/catalog/index` + `trmnl`) | community YAML catalog + TRMNL recipes.json (search, sort `newest`/..., pagination, preview, install) | **Y**: gallery (sort, preview, install) + community YAML catalog `/extensions/catalog` (WP-B done) |
| `/playlists` | playlist items for a device, drag-sort, activate/deactivate, refresh_time, mashup creation, text scale per item | **P**: playlists/items/screens routes `src/web/playlists.rs`; no mashups |
| `/device-models`, `/device-palettes` | model + palette CRUD | **Y** `src/web/models.rs` (palettes inside models UI), verify palette CRUD parity |
| Firmware | `/firmware` list (poll, download, per-model `trmnl`/`trmnl_x`/`trmnl_bwry`) | **Y** `src/web/firmware.rs`, `jobs/sync.rs` |
| Settings: profile, appearance (light/dark), preferences (timezone, assign_new_device_id), security (password, 2FA, passkeys), API tokens (normal/mcp), Lab (feature toggles), Update (version check), Support | per-user settings | **P**: `/me/{login,password,remember}` and `/users` admin only (`src/web/auth_pages.rs`, `users.rs`). No timezone pref, tokens UI, 2FA, passkeys, lab, appearance |
| Auth: login/register/forgot/reset/verify email/confirm password/2FA challenge, OIDC (`/auth/oidc/{redirect,callback}`), passkeys, Fortify | **P**: login/register/logout, throttle, sessions; no reset email, no OIDC/passkeys/2FA |
| Auto-join toggle (`DeviceAutoJoin` header action) | `users.assign_new_devices` | **N** (verify; Terminus has none) |
| `/` welcome page | **P** (home/dashboard) |

## 2. Data model delta (migrations `lp:database/migrations/*`)

| larapaper table/columns | Rust equivalent |
|---|---|
| `users`: timezone, oidc_sub, 2FA cols, `assign_new_devices`, `assign_new_devices_until`, `assign_new_device_id` | `user*` tables; **no** timezone/oidc/2FA/auto-join |
| `devices`: api_key, friendly_id, mac_address, width/height/rotate, `image_format` (`auto`, `png_8bit_grayscale`, `bmp3_1bit_srgb`, `png_8bit_256c`, `png_2bit_4c`), `maximum_compatibility`, `scale_level` (xxsmall..xxlarge), sleep_mode (from/to/enabled) + `sleep_plugin_id`, `pause_until` + `pause_plugin_id`, `special_function`, `mirror_device_id`, `proxy_cloud` + `proxy_cloud_api_key` + `last_refreshed_at`, `battery_notification_sent`, charging/USB telemetry, `last_log_request`, `palette_id`, `device_model_id`, `update_firmware_id` | `device`: sleep window (`sleep_start_at/stop_at`), firmware flags, image_cached, charging, display_profile/compat, playlist_id. **N**: scale_level, rotate per device (model-level), pause, sleep/pause plugin, mirror (we have `/playlists/{id}/mirror`), cloud proxy |
| `device_models`: width/height/bit_depth/colors/rotation/offset/mime_type/kind/css_name/css_device/css_variables/palette_id | `model` (+`model_palette`) **Y** `data/models.json`; `kind` + CSS vars: verify |
| `device_palettes`: framework_class, colors, grays | `palette` **Y** |
| `plugins`: uuid, name, `plugin_type`, `data_strategy`(polling/webhook/static), `data_stale_minutes`, `polling_url` (multi, newline-separated), `polling_verb`, `polling_header` (text), `polling_body`, `data_payload`, `data_payload_updated_at`, `data_timeout_cache`, `render_markup*` (full/half_h/half_v/quadrant/shared), `markup_language` (blade/liquid), `render_markup_view`, `preferred_renderer`, `framework_version`, `no_bleed`, `dark_mode`, `configuration_template` (custom_fields), `configuration`, `trmnlp_id`, `alias`, `current_image`+metadata, `transform_*`, icon fields | `extension`: kind, template, static_body, fields, data, interval/unit/days (schedule), mode (text/dither). Exchanges hold request definitions (`extension_exchange`) |
| `playlists`: `is_active`, `refresh_time`, weekday/time windows (verify) ; `playlist_items`: `order`, `is_active`, `plugin_id`, `mashup` JSON {layout, plugin_ids, name}, `text_scale_level` (small..xlarge), `last_displayed_at` | `playlist`/`playlist_item` with richer scheduling (repeat_interval/type/days/start/stop/hidden) **Y**, but no mashup |
| `device_logs`, `device_sensors` (kinds: `carbon_dioxide`,`humidity`,`pressure`,`temperature`; source `device`/`server`) | **Y** (`device_log`, `device_sensor`) |
| `firmware` (model enum trmnl/trmnl_x/trmnl_bwry) | **Y** `firmware` + `firmware_model` |
| `settings` (Spatie, e.g. catalog warning dismissed, update info), `toggles` | **N** (config via env only) |
| `personal_access_tokens`, `passkeys`, `jobs`, `cache` | n/a / **N** |

## 3. Catalog of built-in UI designs, recipes and layouts  (OWNER PRIORITY 1)

### 3.1 Built-in recipes (`lp:database/seeders/ExampleRecipesSeeder.php`, `lp:resources/views/recipes/*`)

Seeded with `php artisan recipes:seed {user_id}` and via `DevRecipes*` dev commands. All are `data_strategy=polling`, `polling_verb=get`, `framework_version=null`. UUIDs are stable (`ExampleRecipesSeeder::exampleUuids()`). Rust status: **N** for all (we have only `templates/design_welcome.html` and no seeds).

| # | Name | UUID | Source URL (default config) | refresh | Template | Data shape consumed | Notes |
|---|---|---|---|---|---|---|---|
| 1 | ÖBB Departures (also `train-monitor`) | `9e46c6cf-358c-4bfe-8998-436b3a207fec` | `https://dbf.finalrewind.org/Wien%20Hbf%20(Bahnsteige%201-2).json?detailed=1&version=3&limit=8&admode=dep&hafas=%C3%96BB&platforms=1%2C2` (DB "bahn.expert" departure-board JSON) | 15 min | `recipes/train.blade.php` (Blade, `<x-trmnl::table>`/`title`/`label`) | `data.departures[]{scheduledTime, isCancelled, delayDeparture?, train, destination/..., platform}` | German labels (Abfahrt/Aktuell/Zug/Ziel/Steig); `train-monitor.blade.php` variant reads `data.data[]` |
| 2 | Weather | `3b046eda-34e9-4232-b935-c33b989a284b` | `https://api.met.no/weatherapi/locationforecast/2.0/compact?lat=48.2083&lon=16.3731` (MET Norway; needs `User-Agent`) | 60 min | `recipes/weather.blade.php` (grid of `item`/`value`; layout-size aware: `value--xxlarge` on full/half_h) | `properties.timeseries.0.data.instant.details.{air_temperature,wind_speed,relative_humidity,air_pressure_at_sea_level...}` | loads icon from `{TRMNL base}/images/plugins/weather/wi-thermometer.svg` |
| 3 | Zen Quotes | `21464b16-5f5a-4099-a967-f5c915e3da54` | `https://zenquotes.io/api/today` | 720 min | `recipes/zen.blade.php` | JSON array -> `data.data[0].{q,a}` | 13 lines; `title_bar` with icon "Zen Quotes"; short quotes (<300 chars) use `value`, else `value--small` |
| 4 | This Day in History | `8d472959-400f-46ee-afb2-4a9f1cfd521f` | `https://raw.githubusercontent.com/jvivona/tidbyt-data/refs/heads/main/thisdayinhistwikipedia/thisdayinhist.json` | 720 min | `recipes/day-in-history.liquid` (**Liquid**) | `data.metadata.{events,births}[]` indices into `data.events[idx].{year,text}`, `data.births[...]` | two columns "Events" (limit 7) / "Births" (limit 4), `data-list-limit` |
| 5 | Home Assistant | `4349fdad-a273-450b-aa00-3d32f2de788d` | `http://raspberrypi.local:8123/api/states` | 30 min | `recipes/home-assistant.blade.php` | `data.data[]` entities; picks `entity_id == weather.forecast_home` -> `attributes.{temperature,temperature_unit,humidity,...}` | header `Authorization: Bearer YOUR_API_KEY` |
| 6 | Sunrise/Sunset | `be5f7e1f-3ad8-4d66-93b2-36f7d6dcbd80` | `https://suntracker.me/?lat=48.2083&lon=16.3731` | 720 min | `recipes/sunrise-sunset.liquid` (**Liquid**, `size` aware) | `data.today.{sunrise,sunset,...}` (+tomorrow row on full/half_vertical) | |
| 7 | Pollen Forecast (EU) | `82d3ee14-d578-4969-bda5-2bbf825435fe` | `https://air-quality-api.open-meteo.com/v1/air-quality?latitude=48.2083&longitude=16.3731&hourly=alder_pollen,birch_pollen,grass_pollen,mugwort_pollen,ragweed_pollen&current=alder_pollen,birch_pollen,grass_pollen,mugwort_pollen,ragweed_pollen&timezone=Europe%2FVienna&forecast_days=2` | 720 min | `recipes/pollen-forecast-eu.liquid` (165 lines, **Highcharts + Chartkick** from `trmnl.com/js/...`) | `data.current.*_pollen`, `data.hourly.time[]`/`*_pollen[]` | needs charting JS in the render page (see §5) |
| 8 | Holidays (iCal) | `1d98bca4-837d-4b01-b1a1-e3b6e56eca90` | `https://www.officeholidays.com/ics-clean/{{calendar}}` (**URL templating** from custom field) | 720 min | `recipes/holidays-ical.blade.php` | iCal parsed to `data.ical[]{DTSTART,DTEND,SUMMARY,...}` | custom field `calendar` (select: usa, austria, australia, canada, germany, united-kingdom); uses `trmnl.user.time_zone_iana` |

Also in `lp:resources/views/default-screens/{setup,sleep,error}.blade.php`: Blade renders of the interrupt screens (`images:generate-defaults` -> per-device-model PNG/BMP in `storage/app/public/images/default-*`). Rust has equivalents (`render/generators.rs`, `api/interrupts.rs`): **Y**.

Rust plan: recipes become seeded `extension` rows with `template` (Liquid; Blade ones must be ported to TRMNL-framework Liquid, which is the canonical TRMNL format) and exchange rows for the poll URLs (see §4.2). Provide `data/recipes/*.json` (embedded, like `data/models.json`) + a seeding fn on first boot / CLI `trmnl-byos seed-recipes`. Keep UUID-equivalent stable `name` (`train-oebb`, `weather-met-no`, `zen-quotes`, `day-in-history`, `home-assistant`, `sunrise-sunset`, `pollen-eu`, `holidays-ical`).

### 3.2 Native plugin types (`lp:app/Plugins/*`, registered in `PluginServiceProvider`)

| Type key | Output | Behaviour | Rust |
|---|---|---|---|
| `recipe` (default, not a handler) | HTML -> Browsershot image | the recipes above / user-authored | **P** (extensions) |
| `image_webhook` (`ImageWebhookPlugin`) | processed image | public `POST /api/plugin_settings/{uuid}/image` or `/api/plugins/{uuid}/webhook`: body image (multipart `image` or raw/base64, `ProcessPluginImageUpload`), PNG/BMP only, stores at `images/generated/{uuid}.{ext}`, sets `current_image`; returns `{message, image_url}` | **N**. Closest: `image` extension kind (remote URL, `Source::Image`), `render::create_from_upload` |
| `screenshot` (`ScreenshotPlugin`) | image via Browsershot `url()` | config field `url` (required); `data_strategy=static`, 60 min | **N** (we have Chromium CLI in `render/chromium.rs`; add `Source::Url`) |

Handler contract (`PluginHandler`): `key,name,description,icon,output(Html|Image|ProcessedImage),defaultAttributes,fields,settingsPartial,isDataStale,configureBrowserStage,handleWebhook,produce`. Rust analog: a Rust trait or `match` on extension `kind`; guide: `docs/guide/native-plugins.md` (`lp:docs/docs/guides/native-plugins.md`).

### 3.3 Layout templates, framework wrappers

| larapaper | Detail | Rust |
|---|---|---|
| `trmnl-layouts/single.blade.php` | `<x-trmnl::screen>` wrapper: props `noBleed, darkMode, deviceVariant (og|v2|...), deviceOrientation, colorDepth (1bit..), scaleLevel, textScaleLevel, paletteClass, cssVariables, frameworkVersion`; two window-size strategies (`PUPPETEER_WINDOW_SIZE_STRATEGY=v2` default adds `dark-mode`/`no-bleed`) | **P** `src/render/layout.rs::extension_document` (fixed wrapper; CSS vars from model; no per-recipe dark_mode/no_bleed/scale/framework_version) |
| `trmnl-layouts/mashup.blade.php` | wraps in `<x-trmnl::mashup mashup-layout="1Tx1B">` | **N** |
| Framework layout sizes | recipe markup per `size`: `full`, `half_horizontal`, `half_vertical`, `quadrant` (+ `shared` prelude); blank half falls back to `full` markup (`Plugin::getMarkupForSize`); mashup preview layouts mapping (`getPreviewMashupLayoutForSize`: half_vertical->`1Lx1R`, quadrant->`2x2`...) | **N** (single template) |
| `plugins.css/js` framework | selectable `framework_version` (X.Y.Z, normalized on import), base URL override (`TRMNL_BLADE_FRAMEWORK_BASE_URL/CSS_URL/JS_URL`) | **P** `render/vendor.rs` (latest only, cached) |
| Mashup layouts (`PlaylistItem::getAvailableLayouts`) | `1Lx1R`(2), `1Lx2R`(3), `2Lx1R`(3), `1Tx1B`(2), `2Tx1B`(3), `1Tx2B`(3), `2x2`(4) + `full`(1). Per-slot size map: `1Lx1R`->half_vertical x2; `1Tx1B`->half_horizontal x2; `2Lx1R`->[quadrant, quadrant, half_vertical]; `1Lx2R`->[half_vertical, quadrant, quadrant]; `2Tx1B`->[quadrant, quadrant, half_horizontal]; `1Tx2B`->[half_horizontal, quadrant, quadrant]; `2x2`->quadrant x4. Icons `lp:resources/views/flux/icon/mashup-*.blade.php`. Each item: `mashup: {layout, plugin_ids[], name}`; render = per-plugin markup (with its own `size`) concatenated into `slot` of `mashup` layout. CLI `mashup:create`. | **N** |
| `text_scale_level` (per playlist item: small/regular/large/xlarge) and `scale_level` (per device: xxsmall..xxlarge) | passed as CSS scale to `<x-trmnl::screen>` | **N** |
| Blade components: `trmnl::layout/table/title/label/screen/mashup` | provided by the `laravel-trmnl-blade` package (HTML+class emitters over TRMNL framework) | **N** (Liquid users write framework HTML directly) |

Rust plan: do **not** port Blade; keep Liquid. Add `Extension.layouts` (`full`, `half_horizontal`, `half_vertical`, `quadrant`, `shared`) and a `render::mashup` HTML builder reproducing the framework mashup DOM (`<div class="mashup mashup--{layout}"><div class="view view--{size}">...</div>...`; verify exact class names against `https://trmnl.com/css/latest/plugins.css`). See WP-D.

### 3.4 Image rendering options

| Option | larapaper | Rust |
|---|---|---|
| Renderer | Browsershot/Puppeteer (local / `PUPPETEER_DOCKER`; modes `local`/`sidecar`), wait for network idle (`PUPPETEER_WAIT_FOR_NETWORK_IDLE`), disk cache dir/size, private CA SPKI pinning (`PUPPETEER_CA_FILE`/`PUPPETEER_CERT_SPKI_SHA256`), "Chromium over a pipe" lab flag | Chromium CLI or `CHROME_URL` browserless **Y/P** (no network-idle wait, no cert pinning) |
| Conversion | `bnussbau/laravel-trmnl-pipeline` (ImageMagick/Imagick): formats png_8bit_grayscale, bmp3_1bit_srgb, png_8bit_256c, png_2bit_4c, `auto` by model/mime; palettes; rotation/offset; dithering; `maximum_compatibility` | **Y** (`src/render/image.rs`, pure Rust; dithering not byte-identical) |
| Preferred renderer | per-recipe `trmnl-liquid` (external `trmnl-liquid-cli`, `TRMNL_LIQUID_ENABLED/PATH`) for strict TRMNL Liquid compat | **N** (our Rust `liquid` + trmnl filters, leniency emulated) |
| Skip display | payload/markup contains `TRMNL_SKIP_DISPLAY` -> skip item, try next | **N** |
| Cache | `plugin.current_image`; staleness by `data_stale_minutes`/`isDataStale`; pre-render job (lab) | **P** (`screen` upsert per (name, model)) |

## 4. API integrations / data sources  (OWNER PRIORITY 2)

larapaper has **no hard-coded vendor SDK integrations**: every integration is a configured HTTP poll (the 8 recipes above) plus generic mechanisms. Third parties it talks to by default:

| Integration | Where | Purpose | Rust |
|---|---|---|---|
| trmnl.com `/api/models`, `/api/palettes` | `DeviceCatalogService`, `FetchDeviceModelsJob` weekly, `device-models:fetch`; ignored models `vestaboard`,`byod_custom`,`tidbyt`; override `og_plus` default palette `gray-4`; initial models `og_png,og_plus,v2,og_bwry` | **Y** (`jobs/sync.rs`, embedded snapshot) |
| trmnl.com `/recipes.json?sort-by&page`, `/recipes/{id}.json`, `/api/plugin_settings/{id}/archive` | TRMNL recipe catalog browse/preview/install | **P** gallery (browse+import; no preview/sort) |
| Community catalog YAML (`config('app.catalog_url')`, repo `bnussbau/trmnl-recipe-catalog`) | entries keyed by id with `byos.byos_laravel.{compatibility,min_version,renderer}`, `trmnlp.{zip_url,zip_entry_path,repo}`, `author`, `license`, `logo_url`, `screenshot_url`; cached 12 h | **N** |
| trmnl.app cloud proxy (`TRMNL_PROXY_BASE_URL`, `TRMNL_PROXY_REFRESH_MINUTES|CRON`) | per-device `proxy_cloud`+`proxy_cloud_api_key`: `FetchProxyCloudResponses` job calls trmnl.app `/api/display` with device creds, stores returned image when no local plugin scheduled | **N** |
| GitHub release/firmware | `FirmwarePollJob` daily (firmware list), `FirmwareDownloadJob`, `trmnl:firmware:check --download`; `CheckVersionUpdateJob` (app version update badge) | firmware **Y**; update-check **N** |
| OIDC provider (`.well-known/openid-configuration`) | login | **N** |
| Webhook notification target (`WEBHOOK_NOTIFICATION_URL`, `_TOPIC` ntfy-style) / Mail/Slack/Postmark/SES | battery-low notifications (`BatteryLow` notification, channels mail + custom `WebhookChannel`) | **N** |
| Transform runner `byos-transform-runner` (`TRANSFORM_RUNNER_URL/TOKEN`) | external sandbox for PHP/JS/Python/Ruby transforms | **N** |
| Browserless/sidecar Chromium | render | **Y** (`CHROME_URL`) |

### 4.1 Polling engine (`lp:app/Models/Plugin.php::fetchPollingResult`, `parseResponse`, `resolveLiquidVariables`)

Behaviour to reproduce (all **N/P** in Rust exchange engine `src/extensions/fetch.rs`, `exchange.rs`):

1. `polling_url` may contain **multiple URLs** (one per line). Requests run concurrently (`Http::pool`). Result: one URL -> payload is the parsed response object; N URLs -> `{"IDX_0":..., "IDX_1":...}`. A sequential JSON array response is wrapped as `{data: [...]}` when `isSequential`. Failure of one URL -> `{error: 'Failed to fetch data'}` under that key.
2. Verb `get`/`post`; `polling_header` is a text block of `Name: value` lines (`&`-separated in older exports - verify `parsePollingHeaders`); `polling_body` for POST with content-type inference (JSON when body starts with `{`/`[`, form otherwise).
3. **Liquid substitution** in URL/headers/body (`{{ calendar }}`, `{{ trmnl.user.name }}`, `{{ "now" | date: ... }}`; date-format conversion `convertDateFormats`; `containsLiquidForLoop` guard) using the plugin's configuration values (custom fields) + `trmnl` context. Optionally rendered by external `trmnl-liquid`.
4. `HTTP_CLIENT_TIMEOUT` (default 10-15 s); timeouts return `timed_out`, `canServeCachedPayloadOnTimeout` (config `data_timeout_cache` seconds) serves stale payload.
5. **Response parsers** (`Services/Plugin/Parsers`, `ResponseParserRegistry` by Content-Type): `JsonOrTextResponseParser` (JSON, else raw text under key `data`/text), `XmlResponseParser` (xml -> array), `IcalResponseParser` (text/calendar -> `{ical: [events...]}` with `DTSTART`, `DTEND`, `SUMMARY`, `DESCRIPTION`, `LOCATION`, `UID`, expanded RRULEs: verify). Rust already has JSON/text/CSV/XML (`src/extensions/source.rs`); **iCal missing**.
6. Payload limits: `Plugin::maxDataPayloadBytesForWire()` (wire limit), 413 + `{error: 'Data payload exceeds maximum allowed size'}`; static recipe limit separate.
7. Staleness: `data_stale_minutes` vs `data_payload_updated_at`; handler `isDataStale` override.
8. Transform step (see 4.3).

### 4.2 Webhook strategy (`Plugin::mergeWebhookPayload`)

`POST/GET /api/custom_plugins/{uuid}`: body `{merge_variables: {...}, merge_strategy?: 'deep_merge'|'stream'|(default replace?), stream_limit?: int}`; `deep_merge` recursive assoc-array merge; `stream` appends to arrays keeping last `stream_limit`; 400 if no `merge_variables`; 413 oversize; GET returns `{merge_variables: current}`. Companion app uses the same merge via `/api/companion/plugin_settings/{id}/data`. Our `webhook` kind: authenticated PATCH of `data` (`src/api/extensions.rs`). Gap: public uuid URL + strategies + GET.

### 4.3 Transform ("serverless", `lp:app/Services/Plugin/Transform/*`, `lp:docs/docs/usage/transform.md`)

`run(input)` in JS/PHP/Python/Ruby; `TransformService` -> provider `local` (Node binary, **Node permission model, no env, isolated context**, `fetch` bridge <=20 requests, 5 MiB each, `TRANSFORM_TIMEOUT_SECONDS=5`, `TRANSFORM_MEMORY_LIMIT_MB=128`, `TRANSFORM_MAX_OUTPUT_BYTES=1048576`, `TRANSFORM_ALLOW_NETWORK`) or `http` (`TRANSFORM_RUNNER_URL`, bearer token, `GET /manifest` languages). Input for polling: payload top-level keys + `trmnl`; static: only `trmnl`. Output replaces payload (`trmnl` key dropped). On failure polling stores untransformed payload and records `transform_error`/`transform_failed_at`. Rust: **N**. Options: (a) support only the `http` provider (a thin HTTP client, no sandbox in-process), (b) embed a JS engine (`boa`/`rquickjs`) - risk, large dependency. Recommend (a) first, local `rquickjs` later.

### 4.4 Liquid filters and tags (`lp:app/Liquid`)

Custom filters: `json`, `find_by`, `group_by`, `sample`, `parse_json`, `where_exp`, `map_to_i`, `days_ago`, `ordinalize`, `l_date`, `l_word`, `number_with_delimiter`, `random_number`, `number_to_currency`, `urlEncode`, `pluralize`, `markdown_to_html`, `strip_html`, `qr_code` (size, error correction), `append_random`; tags `{% template name %}...{% endtemplate %}` + `{% render %}` via `InlineTemplatesFileSystem` (`PluginRenderTag`, `TemplateTag`); `TrmnlLiquidCompat` normalizations. Rust: **P**/mostly Y (`src/render/liquid.rs`: currency/delimiter, collections, dates, qr, markdown, `template` block). Verify existence of: `where_exp`, `map_to_i`, `sample`, `random_number`, `pluralize`, `strip_html`, `urlEncode`, `append_random`, `l_word`, `days_ago`, `ordinalize`, `parse_json`. Add missing ones (WP-C, file `src/render/liquid.rs` owned by render agent).

### 4.5 Template context passed to recipes (`Plugin::trmnlContext`, render())

`size`, `data` (payload), `config` (custom field values), `trmnl` = {
`system.timestamp_utc`; `user.{utc_offset,name,locale,time_zone_iana}`; `device.{friendly_id,percent_charged,wifi_strength,height,width,model,bit_depth,refresh_interval_seconds,sleep_mode_enabled,sleep_start_time,sleep_end_time}`; `sensors.{latest,all}`; `plugin_settings.{instance_name,strategy,dark_mode,no_screen_padding,polling_headers,polling_url,custom_fields_values,refresh_interval_minutes,data_fetched_utc}` }. Rust: partial (`extensions/generate.rs::context` builds device/sensors/screen_variables; verify keys against this list).

### 4.6 Custom fields (`configuration_template.custom_fields`, `Plugin::validateCustomFieldsList`, `CustomFieldConditions`, `livewire/plugins/partials/config-field.blade.php`)

TRMNL private-plugin form fields: `keyname`, `field_type` (string, text, number, date, time, time_zone, select (options as `[{label: value}]`), url, password, author_bio, copyable, copyable_webhook_url, xhrSelect/xhrSelectSearch (config-modal uses `Http` to fetch options), boolean, code?), `name`, `description`, `default`, `optional`, `help_text`, `multiple`, `placeholder`, conditional visibility rules. YAML editor round trip (`getCustomFieldsEditorYaml`, `configurationTemplateFromCustomFieldsYaml`). Rust: `extension.fields` JSON exists (Terminus "fields") - format differs; verify; adapt importer to map `custom_fields`.

## 5. Import / export

| Feature | larapaper | Rust |
|---|---|---|
| Recipe zip (trmnlp format) | `PluginExportService`: `settings.yml` + `full.liquid`/`full.blade.php` (+ `half_horizontal`, `half_vertical`, `quadrant`, `shared.liquid`); `PluginImportService::importFromZip/importFromUrl` (supports `zip_entry_path`, `framework_version`, `transform` code, `trmnlp_yaml` retained, duplicates allowed) | **P** (`web/extensions/gallery.rs` minimal transformer, `extensions/export`); sidecar format of Terminus differs from trmnlp |
| Archive endpoints | `GET/POST /plugin_settings/{trmnlp_id}/archive` | **N** |
| CLI | `recipes:seed`, `dev:recipes-import`, `dev:recipe-state-extract/import`, `trmnl:screen:generate`, `images:generate-defaults`, `storage:s3:init`, `oidc:test`, `trmnl:firmware:check/update`, `device-models:fetch`, `trmnl:cloud:proxy` | `trmnl-byos import <dir>` only |
| Device import/export, designs import/export | n/a in lp | **Y** (Rust extra) |

## 6. Auth, tokens, security

| Feature | lp | Rust |
|---|---|---|
| Email/password, registration gate (`MULTIUSER_REGISTRATION_ENABLED`), password reset mail, email verification | Fortify | **P** (no mail) |
| 2FA (TOTP + recovery codes) | Fortify cols, settings/security | **N** |
| Passkeys (WebAuthn, `PASSKEYS_ENABLED`) | | **N** |
| OIDC (auth-code, `OIDC_ENABLED/ENDPOINT/CLIENT_ID/CLIENT_SECRET/SCOPES`, redirect `{APP_URL}/auth/oidc/callback`, `users.oidc_sub`) | `OidcProvider`, `OidcController` | **N** (Rust deps lack openid client; use `reqwest` + `jsonwebtoken` already in Cargo) |
| API tokens (Sanctum, UI create; type `mcp`; ability `update-screen`) | `settings/api-tokens` | **N** (JWT only) |
| Throttling | `device-api`, `device-setup` limiters | **Y** (`api/guard.rs`) |
| User Blade execution gating (`INSECURE_BLADE_ALLOW_PHP_EXECUTION`) | | n/a (no Blade) |
| TRUSTED_PROXIES, FORCE_HTTPS | | **P** (X-Forwarded-For only) |

## 7. MCP server (`lp:app/Mcp`, lab flag `TOGGLE_MCP`, token type `mcp`)

Laravel MCP server exposing 6 tools for the authenticated user's recipes: `list-recipes`, `get-recipe` (markup, render settings, data strategy, payload), `create-recipe` (name, markup_language, data_strategy polling|webhook|static, polling_url, data_stale_minutes), `update-recipe-markup` (markup {full,half_horizontal,half_vertical,quadrant,shared}, markup_language), `update-recipe-settings` (markup_language, preferred_renderer `trmnl-liquid`, framework_version, data_strategy, polling_url, polling_verb get|post, data_stale_minutes; returns webhook URL), `render-recipe` (id, size) -> HTML. Rust: **N**. Plan: implement MCP over streamable HTTP (JSON-RPC 2.0, `POST /mcp`, bearer token) mapping to extension CRUD + `extensions::generate::build_html`. No MCP crate needed; hand-rolled `initialize`, `tools/list`, `tools/call` is ~300 lines. (WP-F)

## 8. Scheduled jobs (`lp:routes/console.php`)

| Job | Schedule | Rust |
|---|---|---|
| `FirmwarePollJob` | daily | **Y** (firmware sync) |
| `CleanupDeviceLogsJob` | daily (retention) | verify (`device_log` cleanup) |
| `FetchDeviceModelsJob` | weekly | **Y** model synchronizer |
| `NotifyDeviceBatteryLowJob` | daily 10:00; threshold `NOTIFICATION_BATTERYLOW_WARNATPERCENT=20`, flag `battery_notification_sent` reset when above threshold | **N** |
| `PrerenderUpcomingPlaylistItemsJob` | every minute when lab toggle on: pre-renders next item (`RenderPlaylistItemImageJob`) | **N** (Rust scheduler renders extension screens on schedule; mashups would need this) |
| `FetchProxyCloudResponses` | `TRMNL_PROXY_REFRESH_CRON` or every N min | **N** |
| `CheckVersionUpdateJob` | version check | **N** |
| `GenerateScreenJob`, `FirmwareDownloadJob` | on demand | **P/Y** |

## 9. Device features delta

| Feature | lp | Rust |
|---|---|---|
| Sleep window + custom sleep recipe (`sleep_plugin_id`) | **Y** | window **Y**; custom sleep screen **N** |
| Pause (`pause_until`, `pause_plugin_id`, max pause seconds) | | **P** (device command `pause` exists per ARCHITECTURE; no plugin) |
| Special function / refresh rate, `update_firmware_id`, reset firmware | | **Y** |
| Mirror device | `mirror_device_id` | **Y** (playlist mirror) |
| Per-device `rotate`, `width/height` override, `image_format`, `maximum_compatibility`, `scale_level` | | **N/P** |
| Sensors via `X-Sensors`-style header (`make=..;model=..;kind=..;value=..;unit=..;created_at=..`, records separated by `,`) | `DeviceSensorService` | **Y** (`device_sensor`, `jobs/sync` "sensors") |
| Battery percent/voltage curve, wifi strength buckets | `Device::battery_percent`, `wifi_strength` | **P/verify** |
| Auto-join (`assign_new_devices`) | per user | **N** |
| QR code service | `QrCodeService` (liquid `qr_code`, setup screens) | **Y** (`qrcode` crate) |
| Device-facing "no content yet" screen | `setup-logo` default | **Y** |

## 10. Config / env delta

Present in lp, missing in Rust `src/config.rs`: `TRMNL_PROXY_*`, `TRMNL_IMAGE_URL_TIMEOUT`, `HTTP_CLIENT_TIMEOUT` (we have `HTTP_TIMEOUT_*`), `MULTIUSER_REGISTRATION_ENABLED`, `PASSKEYS_ENABLED`, `OIDC_*`, `TRANSFORM_*`, `TRMNL_BLADE_FRAMEWORK_*`, `PUPPETEER_*`, `TOGGLE_*`, `NOTIFICATION_BATTERYLOW_WARNATPERCENT`, `WEBHOOK_NOTIFICATION_URL/TOPIC`, `APP_TIMEZONE`/`APP_LOCALE`, `TRUSTED_PROXIES`, `FORCE_HTTPS`, `TRMNL_LIQUID_*`, mail/slack keys, S3 (`storage:s3:init`).

## 11. i18n / notifications / misc

* i18n: only `lang/de/custom_plugins.php` (labels for custom plugin forms); `app.locale` config; `l_date/l_word` Liquid filters take locale. Rust: no i18n, `l_date` partial. Low value; skip except `l_word` locale table if needed by recipes.
* Notifications: `BatteryLow` (mail + webhook channel). **N**.
* Update check, "Support" page, lab flags (`toggles` table, only user 1 may flip): **N**. Rust uses env only; skip.

## 12. Prioritized work packages

Dependencies: WP-A -> WP-B (uses WP-A seeds); WP-C independent; WP-D after WP-A schema; WP-E, WP-F independent. Ownership respects `docs/ARCHITECTURE.md`: foundation (`migrations/`, `models/`, `config.rs`, `data/`), API, web (`src/web`, `templates/`), render (`src/render`), jobs (`src/jobs/handlers.rs`). Each WP creates **new files** where possible and lists the few shared files it must touch (additive).

### WP-A: Built-in recipe catalog (8 recipes + seeding)  [owner priority 1]
Files owned: `data/recipes/*.json` (new), `src/extensions/recipes.rs` (new), `tests/recipes_seed.rs` (new); additive: `src/extensions/mod.rs` (one `pub mod`), `src/main.rs` (one boot call + CLI subcommand `seed-recipes`), `src/db.rs` (embed const).
Brief: Port larapaper's 8 example recipes (§3.1) to seeded `extension` rows. For each: `name`/`label`/`description`/`kind='poll'`, `interval/unit` from refresh minutes, a TRMNL-framework **Liquid** `template` (port from `lp:resources/views/recipes/*`; Blade ones `weather`, `train`, `train-monitor`, `home-assistant`, `zen`, `holidays-ical` must be hand-translated to framework HTML using `layout`, `grid`, `item`, `value`, `label`, `title_bar`; the two `.liquid` files copy as-is), one `extension_exchange` row per poll URL (see `src/models/extension_exchange.rs` for columns; `template` = URL, headers JSON; set `User-Agent: trmnl-byos-rs` for MET Norway; Home Assistant header placeholder `Authorization: Bearer YOUR_API_KEY`), and `fields` for holidays (`calendar` select). Seed idempotently by `name` on boot behind env `SEED_EXAMPLE_RECIPES` (default true), and add subcommand `trmnl-byos seed-recipes`. Holidays needs iCal parsing: depend on WP-C for `text/calendar` parsing; until WP-C lands seed it disabled (`interval unit none`). Pollen recipe needs Highcharts/Chartkick `<script src>`: check `render::sanitize` allows script from `trmnl.com`; if not, report and render the numeric part only. Acceptance: `cargo test recipes_seed` verifies 8 rows, idempotence, each template renders with a fixture JSON through `render::liquid::render` without error; manual Chromium render documented in the PR.

### WP-B: Recipe catalog browsing parity (TRMNL recipes + community YAML catalog)
Files owned: `src/web/extensions/catalog.rs` (new), `src/extensions/catalog.rs` (new), `tests/web_catalog.rs` (new), `templates/popovers/extensions/catalog/*` (new); additive edits in `src/web/extensions/gallery.rs` (reuse install function, owned by web agent) and `src/config.rs` (`CATALOG_URL` default `https://raw.githubusercontent.com/bnussbau/trmnl-recipe-catalog/main/catalog.yaml` - verify exact URL in `lp:config/app.php::catalog_url`).
Brief: Add `/extensions/catalog`: fetch + cache (12 h in-memory/SQLite) the community YAML (`serde_yaml` already a dependency), filter entries whose `byos.byos_laravel.compatibility` is true (and ours: add `byos.byos_rs` optional) and `min_version`, map to cards (`name`, `author.name`, `license`, `logo_url`, `screenshot_url`, sanitized `author_bio.description` via `ammonia`), install via `trmnlp.zip_url`/`zip_entry_path` using the existing gallery importer. For TRMNL recipes extend gallery with `sort-by=newest|oldest|popular|..` (read allowed values from `lp:resources/views/livewire/catalog/trmnl.blade.php::ALLOWED_SORTS`), single recipe preview (`/recipes/{id}.json`, fallback to `?search=`), 10 s timeouts. Acceptance: tests with a stub HTTP server (wiremock-style via `axum` in-test) cover filter/min_version/install.

### WP-C: Data-source engine parity (multi-URL poll, POST bodies, iCal, webhook merge, filters, payload limits)  [owner priority 2]
Files owned: `src/extensions/fetch.rs`, `src/extensions/exchange.rs`, `src/extensions/source.rs` (add `from_ical`), `src/render/liquid.rs` (missing filters only, tests inline), `src/api/webhooks.rs` (new), `tests/extensions_datasources.rs` (new); additive: `src/api/mod.rs` (route registration), `src/models/extension.rs` (a `webhook_token` accessor only; new migration `migrations/0002_extension_webhook_token.sql` adds `extension.webhook_token TEXT UNIQUE`).
Brief: (1) `from_ical` mapping `text/calendar` to `{"ical":[{DTSTART,DTEND,SUMMARY,DESCRIPTION,LOCATION,UID}]}` (use `icalendar`/`ical` crate or a 100-line parser handling line folding; dates to RFC3339); register for Content-Type. (2) Multi-URL: extension with several exchanges already coalesces `source_N`; add the larapaper-style `IDX_n`/`data` view if absent (verify `exchange::coalesce`). (3) Liquid in URL/header/body templates using `fields` values + `trmnl` context (`{{calendar}}` in the holidays URL); check `exchange::refresh` renders request templates; add POST body + content-type inference. (4) Public webhook: `GET|POST /api/webhooks/{token}` implementing `merge_variables`, `merge_strategy` (`deep_merge`, `stream` with `stream_limit`, default replace), GET returns `{merge_variables}`, 400 missing key, 413 beyond `MAX_PAYLOAD_BYTES` (config, default 2048 bytes? - copy limit from `lp:app/Models/Plugin.php::maxDataPayloadBytesForWire`); on success write `extension.data` and enqueue screen regeneration (`jobs::kind` used for extension updates). (5) Missing Liquid filters (verify list in §4.4). (6) `TRMNL_SKIP_DISPLAY` detection in rendered HTML/payload: skip screen upsert and log. Out of scope: transform. Acceptance: unit tests per parser/merge strategy, an integration test posting a webhook then asserting `extension.data`.

### WP-D: Mashups, layout sizes, text/scale levels
Files owned: `src/render/mashup.rs` (new), `migrations/0003_mashup.sql` (new: `extension.template_half_horizontal/half_vertical/quadrant/shared TEXT`, `playlist_item.mashup TEXT JSON NULL`, `playlist_item.text_scale_level TEXT`, `device.scale_level TEXT`), `src/web/playlists_mashup.rs` (new, mounted from `src/web/playlists.rs` by one line), `tests/render_mashup.rs`. Additive: `src/models/{extension,playlist_item,device}.rs` (new fields, separate `impl` blocks), `src/extensions/generate.rs` (size-aware template pick).
Brief: Implement the 8 layouts and slot-size table from §3.3. `render::mashup::build(layout, [html; n]) -> String` wraps per-slot sized content in the TRMNL framework mashup DOM (verify classes from the fetched `plugins.css`: `.mashup.mashup--1Lx1R`, `.view.view--half_vertical`, ... ). For an extension, pick `template_<size>` falling back to `template` (full) and prepend `shared`. A mashup playlist item references up to 4 extension ids; its screen name `mashup-<item_id>`; re-render when any member's data updates (hook into the extension refresh job in `src/jobs/handlers.rs` by enqueueing `extension_render` for the mashup, additive). Add `text_scale_level`/`scale_level` as CSS class/CSS variable on the wrapper (`text--small`... verify names in `plugins.css`). Web UI: playlist item form with layout radio group + slot selects (copy semantic from `lp:resources/views/components/mashup-layout-fields.blade.php`). Acceptance: snapshot tests of the produced HTML for each layout, render test via Chromium behind `#[ignore]` as in `tests/render_pipeline.rs`.

### WP-E: Native image plugin types + current_screen + display alias + extra device behaviours
Files owned: `src/api/plugins_native.rs` (new), `src/render/screenshot.rs` (new), `tests/api_native_plugins.rs` (new); additive: `src/api/mod.rs` routes, `src/render/mod.rs` (`Source::Url` variant, one arm), `src/render/chromium.rs` (url navigation), `src/models/extension.rs` (accept kind `screenshot`: needs migration `0004_extension_kind_screenshot.sql` to rebuild CHECK).
Brief: (1) Kind `screenshot`: config `url` required; render by navigating Chromium to the URL (no wrapper); default 60 min. (2) Image-upload webhook for kind `image` (PNG/BMP only; multipart `image`, raw body, or base64 JSON - mimic `lp:app/Actions/Api/ProcessPluginImageUpload.php`), `POST /api/webhooks/{token}/image`, store via `render::storage`, 400 with `{error}` on unsupported format, return `{message:'Image uploaded successfully', image_url}`. (3) `GET /api/display/{token}/alias?device-model=og_png` public cached image (403 when alias disabled, 404 unknown model; `bmp`/`png` by model mime), column `extension.alias BOOL`. (4) `GET /api/current_screen` (verify header contract in `lp:.../CurrentScreenController.php`). Depends on WP-C only for the shared `webhook_token` column (coordinate: WP-C creates it, WP-E reads it; if WP-E runs first, WP-E adds migration `0004` instead and WP-C reuses it).

### WP-F: Auth/ops parity (API tokens, OIDC, MCP, battery notifications, cloud proxy)  - lowest priority, split into independent sub-tasks
Files owned: `src/api/tokens.rs`, `src/mcp/{mod.rs,tools.rs}` (new top-level module, mounted by one line in `src/lib.rs` router), `src/auth_oidc.rs`, `src/jobs/notify.rs`, `src/jobs/cloud_proxy.rs`, `migrations/0005_tokens_oidc.sql`, `tests/mcp.rs`, `tests/oidc.rs`; additive config in `src/config.rs`.
Brief: sub-tasks, each landing separately: (1) personal API tokens (hashed, name, abilities incl. `update-screen`, `mcp`), accepted as `Authorization: Bearer` alongside JWT, plus `POST /api/display/update` (markup push). (2) MCP server (`POST /mcp`, JSON-RPC: `initialize`, `tools/list`, `tools/call`) exposing the 6 tools of §7 against extensions, gated by `MCP_ENABLED` and `mcp` token ability. (3) OIDC login (`OIDC_*` env; discovery doc, auth-code flow with state/nonce, ID token verify with `jsonwebtoken` + JWKS, link by `oidc_sub` then email). (4) Battery-low notification job (daily 10:00 cron, threshold env, webhook POST to `WEBHOOK_NOTIFICATION_URL` with `{topic}`; SMTP optional/skip). (5) Cloud proxy per-device (`proxy_cloud`, `proxy_cloud_api_key`, job calling `{TRMNL_PROXY_BASE_URL}/api/display` every N minutes, fallback to proxied image when playlist empty). Not planned: passkeys, 2FA, transform runner, trmnlp/Companion APIs, i18n, lab flags (record as won't-do unless requested).

### Order of execution
A and C in parallel -> B and D (D needs A/C schema only for template columns; B needs nothing but the importer) -> E -> F. WP-A depends on WP-C only for the iCal recipe; all other recipes are unblocked.

### Fast refresh hint (larapaper#283)

`device.fast_refresh` (default off, device form checkbox "Fast refresh hint (custom firmware only)") makes `/api/display` emit `"special_function": "fast_refresh"`. Stock TRMNL firmware (v1.8.16, `lib/trmnl/src/special_function.cpp` `parseSpecialFunction`) has no such value: it parses to `SF_NONE` and ignores it, so this only affects custom firmware or forks that parse it. Stock partial refresh is decided on-device (`src/display.cpp`) from image colours/bit depth, periodic full-refresh rules, compatibility mode and refresh interval; per the larapaper maintainer, select the TRMNL OG (1-bit) model to get it. `special_function` is a single optional string: when another configured special function is advertised (branch `fix/351-special-function`), that wins and `fast_refresh` is emitted only when none is advertised. The flag is writable through the management API but deliberately not returned in the device object, whose key order/tail (`width`, `height`) follows the Terminus serializer spec (`docs/spec/api.md`) and is pinned by `devices_crud`.

## 13. Explicit non-goals / differences to keep

* Blade templates and `<x-trmnl::*>` components (PHP): not ported; Liquid only.
* ImageMagick pipeline: keep the pure-Rust `image` pipeline.
* Livewire/Flux UI: keep Terminus-style server-rendered HTML (`src/web/*`).
* Redis/queue: keep SQLite jobs.
* Manual refresh (larapaper #281): a button wake re-renders the selected extension screen before answering (detached render, one shared render per extension/device for concurrent wakes, wait capped by `MANUAL_REFRESH_TIMEOUT`, default 8 s) and serves the reloaded screen. On timeout or error it serves the cached screen (the render still completes in the background). Non-extension screens are served as stored.

## Underscore request headers (`special_function`)

Firmware sends the button double-click as `special_function` (`true` = the device's configured command, otherwise a command name). nginx drops headers containing underscores by default: set `underscores_in_headers on;` in the proxy server block or the header never arrives.

## Catalog recipe update (larapaper #296, rs-only)

Catalog installs record `extension.catalog_id` + `catalog_version` (content hash; the catalog has no versions). `POST /extensions/{id}/catalog_update` (Update button on installed catalog cards) re-downloads the recipe, snapshots the extension to `extension_backup`, and replaces `template`, `fields`, `static_body`, `description`; entered values are kept, new field defaults added. If field keynames were added/removed, a confirm step lists them first.

Limits: no restore UI (snapshots are JSON rows); exchanges, per-size mashup templates, name/label/kind, and extensions installed before migration 0012 or via gallery are not updated; "required" is approximated by keyname set changes.

## Custom firmware catalogue (larapaper #355/#356)

Opt-in via `TRMNL_FIRMWARE_CATALOGUE_URL` (JSON catalogue, see maxexcloo/trmnl-builds). Devices opt in per device with `firmware_target`; others keep the official flow. Implemented in `src/web/firmware_catalogue.rs`, UI at `/firmware/catalogue`.

Trust model: the SHA-256 digests come from the same catalogue as the binary URLs, so verification detects corruption and tampering in transit only, not a malicious or compromised catalogue publisher. Only point the URL at a publisher you trust. Binary URLs must be https and, by default, on the catalogue's own host; add more hosts with `TRMNL_FIRMWARE_CATALOGUE_HOST_ALLOWLIST` (comma-separated). Hosts resolving to loopback/private/link-local/unique-local/unspecified addresses are refused at connect time and on every redirect hop. Downloads are size-capped (catalogue 5 MiB, binary 16 MiB), time-limited, and one install runs at a time.

Redirects for binary downloads must also land on an allowed host, so list redirect targets (e.g. GitHub release asset hosts such as `objects.githubusercontent.com`) explicitly in the allowlist. The address filter also blocks CGNAT/Tailscale (100.64/10), 192.0.0.0/24, 198.18/15 and NAT64. The HTTP client ignores `HTTP(S)_PROXY` because a proxy would resolve names itself and bypass the filter.

Target switches at an unchanged version cannot be confirmed (the device reports the same version, and no header identifies the build). The update is therefore offered again on each `/api/display` until 3 offers or 24 h since the first (`device.firmware_served_id/_count/_at`), then dropped; `/api/current_screen` reports the pending state but never counts an offer. If the OTA keeps failing, set the device to another target (or none) and back to restart the window.
