# Spec: background jobs, rendering pipeline, extensions, sync, storage

Source: `terminus-ruby` (Hanami 3, Sidekiq 8 + sidekiq-scheduler, Ferrum/Chromium, ImageMagick via MiniMagick, Shrine, Superfluid/Liquid, `trmnl-api` gem).
Scope: everything that is not HTTP CRUD. File refs are relative to `terminus-ruby/`.
Target: Rust, axum + SQLite, **no Redis, no Sidekiq**.

---

## 0. External requirements (Ruby) and Rust replacement

| Ruby dependency | Used for | Rust plan |
|---|---|---|
| Chromium (Ferrum, CDP) / optional remote `CHROME_URL` (browserless) | HTML -> PNG screenshot | **Still required** (HTML uses trmnl.com CSS/JS framework; no pure-Rust renderer can do it). `chromiumoxide` (tokio) or `headless_chrome`. Keep `CHROME_URL` remote mode as option. Docker installs `chromium` + `fonts-noto-cjk`. |
| ImageMagick (MiniMagick CLI `convert`) | rotate/resize/crop/dither/quantize/encode PNG & BMP3 | Pure Rust (`image`, `png`, hand-written dither + BMP3 writer); see §3. Fallback: shell out to `magick` behind a cargo feature for byte-parity. |
| Redis/Valkey (`KEYVALUE_URL`) | Sidekiq queues + scheduler state | Removed. SQLite job table + in-process scheduler (§1). |
| Shrine FileSystem (`public/uploads`) | image/firmware storage | Plain files on disk; same layout (§6). |
| `trmnl-api` gem (https://trmnl.com/api) | models, palettes, firmware catalogue | `reqwest` client (§5). |
| Superfluid (Liquid) | templates | `liquid` crate + custom filters/tag (§4.1). |
| Sanitize gem | HTML allow-list | `ammonia` + CSS property filter (§3.2). |
| Fonts from trmnl.com | local font cache | download task (§5.3). |
| Postgres | DB | SQLite (other docs). |

Worker process in Ruby is a separate process (`Procfile: worker: bundle exec sidekiq -r ./config/sidekiq.rb`). In Rust run workers as tokio tasks in the same binary (or `serve`/`worker` subcommands sharing the same SQLite file).

Env/settings that matter here (`config/settings.rb`): `API_URI` (used in setup image URL), `FERRUM_DEFAULT_TIMEOUT`=60, `FERRUM_PROCESS_TIMEOUT`=60, `FONTS_ROOT`=`public/fonts`, `FIRMWARE_SYNCHRONIZER`=true, `FONT_SYNCHRONIZER`=true, `MODEL_SYNCHRONIZER`=true, `HTTP_TIMEOUT_CONNECT`=2, `HTTP_TIMEOUT_READ`=10, `HTTP_TIMEOUT_WRITE`=10 (seconds, >0), `SENSORS_PATH`=`public/sensors.json`, `CHROME_URL`, `HANAMI_MAX_THREADS`=5 (HTTP pool size and Sidekiq scheduler work threads).

---

## 1. Background jobs (Sidekiq) -> SQLite queue

### 1.1 Ruby behaviour

Queues (`config/sidekiq.yml`): `within_1_minute`, `within_1_hour`, `within_1_day`, each weight 1. `Jobs::Base` defaults to `within_1_hour`, but **every concrete job overrides to `within_1_minute`**, so there is effectively one queue. Sidekiq default concurrency (5) and **default retry policy (25 retries, exp backoff `15 + n^4 + rand(10*(n+1))` s)** apply; no job overrides `retry`. No uniqueness/dedupe: duplicates run.

Jobs (`app/jobs/**`), args are JSON:

| Job | Args | Does |
|---|---|---|
| `Synchronizers::Model` | - | if `MODEL_SYNCHRONIZER`: run palette sync, **then (only on success)** model sync (§5.1). Else log warn. |
| `Synchronizers::Firmware` | - | if `FIRMWARE_SYNCHRONIZER`: firmware sync (§5.2). Else warn. |
| `Synchronizers::Font` | - | if `FONT_SYNCHRONIZER`: font sync (§5.3). Else warn. |
| `Synchronizers::Sensor` | - | sensors.json -> `device_sensor` rows (§5.4). |
| `Batches::Extension` | `[extension_id]` | load extension; if missing log error. If extension has **devices** -> enqueue `Extensions::Screen[ext_id, nil, device_id]` per device; **else** per associated model -> `Screen[ext_id, model_id]`. (Devices take precedence over models.) |
| `Extensions::Screen` | `[ext_id, model_id=nil, device_id=nil]` | `ScreenUpserter(extension, model_id, device_id)` (§4.4). Missing ext -> log error, no retry. |
| `Extensions::ExchangeRefresh` | `[exchange_id]` | load exchange; `Refresher.call` (§4.3). Enqueued on exchange create and update. |
| `Screens::Upsert` | `[model_id, attrs_hash]` | `Screens::Upserter(model_id:, **attrs)`; logs only (Failure is logged, not raised -> no retry). |
| `Attachments::StoreDelete` | `[file_id]` | delete file `public/uploads/<id>`. Scheduled `perform_in 60` s after image replace. |
| `Attachments::CacheDelete` | `[file_id]` | delete `public/uploads/cache/<id>` (enqueued immediately after promote). |

Failures: Ruby `Result` Failures are logged and swallowed (no retry). Only raised exceptions (e.g. HTTP/DB/Chrome errors escaping) trigger Sidekiq retry.

Recurring schedule (`config/sidekiq_scheduler.yml`, rufus cron, server-local TZ):

| Name | Cron | Job |
|---|---|---|
| `synchronizer-model` | `0 0 */1 * *` (daily 00:00) | Synchronizers::Model |
| `synchronizer-firmware` | `0 */6 * * *` | Synchronizers::Firmware |
| `synchronizer-font` | `0 0 */1 * *` | Synchronizers::Font |
| `synchronizer-sensor` | `0/1 * * * *` (every minute) | Synchronizers::Sensor |
| `extension-<name>` (dynamic) | from `Croner` (§4.5) | Batches::Extension[ext_id] |

**Boot** (`config/sidekiq.rb` -> `Aspects::Jobs::Booter`): for each entry in the YAML, in order index i: enqueue the job once `perform_in(i*5 s)` (so model sync at +0, firmware +5, font +10, sensor +15), then upsert the schedule. Then for every extension in DB upsert its schedule (`extension.to_schedule`). `Schedule.upsert(name, cfg, old_name:)`: no-op if identical to stored; if cfg empty -> delete; if renamed, delete old name; else set. Extension create/update/clone upsert; delete removes by `extension-<name>`; unit `"none"` => empty config => schedule removed. Schedule is stored in Redis (dynamic) in Ruby; in Rust it lives in a table.

### 1.2 Rust design

Tables (SQLite):

```sql
CREATE TABLE job (
  id INTEGER PRIMARY KEY,
  kind TEXT NOT NULL,               -- 'sync_model' | 'sync_firmware' | 'sync_font' | 'sync_sensor'
                                    -- | 'batch_extension' | 'extension_screen' | 'exchange_refresh'
                                    -- | 'screen_upsert' | 'store_delete' | 'cache_delete'
  args TEXT NOT NULL DEFAULT '[]',  -- JSON
  run_at INTEGER NOT NULL,          -- unix s; enqueue_in(60) => now+60
  attempts INTEGER NOT NULL DEFAULT 0,
  max_attempts INTEGER NOT NULL DEFAULT 25,
  state TEXT NOT NULL DEFAULT 'ready',  -- ready | running | dead
  locked_at INTEGER, last_error TEXT,
  created_at INTEGER NOT NULL
);
CREATE INDEX job_ready ON job(state, run_at);
CREATE TABLE schedule (
  name TEXT PRIMARY KEY, cron TEXT NOT NULL, kind TEXT NOT NULL,
  args TEXT NOT NULL DEFAULT '[]', description TEXT
);
```

- Worker loop (tokio, N=5 workers via `Semaphore`/spawned tasks): `UPDATE job SET state='running', locked_at=now, attempts=attempts+1 WHERE id=(SELECT id FROM job WHERE state='ready' AND run_at<=now ORDER BY run_at,id LIMIT 1) RETURNING *` (single statement = atomic claim; use a single writer connection or `BEGIN IMMEDIATE`). Idle: wait on a `tokio::sync::Notify` fired by `enqueue()` with a 1 s poll fallback for delayed jobs.
- Success: delete the row. Error (`Err`/panic caught via `catch_unwind` / `JoinHandle`): `attempts < max` -> `state='ready', run_at = now + 15 + attempts^4 + rand(0..10*(attempts+1))`; else `state='dead'` (keep for inspection).
- Crash recovery: at boot, `UPDATE job SET state='ready' WHERE state='running'` (jobs are idempotent upserts).
- Scheduler task: at boot replicate Booter (enqueue each built-in job with `run_at = now + i*5`, upsert `schedule` rows incl. all extensions). Loop every 1 s (aligned to minute edge for minute crons): load schedules, parse with `croner` crate (supports 5-field, `L`, `*/n`, `0/1`), for each whose next occurrence fell in `(last_tick, now]` enqueue a job. Keep schedules in memory with a `Notify`/reload when API mutates (extension create/update/delete/clone call `schedule::upsert`/`delete`). Don't back-fill missed ticks after downtime (Sidekiq-scheduler doesn't either).
- Time zone: Ruby uses server-local TZ. Use UTC unless `TZ`/setting configured; document it.
- Optional improvement (not in Ruby): dedupe `extension_screen`/`exchange_refresh` pending rows by (kind,args).
- Recommended crates: `tokio`, `croner` (v2/3), `serde_json`, DB crate of the project (`sqlx` or `rusqlite`+`tokio::task::spawn_blocking`), `rand`, `tracing`.

---

## 2. Playlist / rotation logic

Entities: `playlist(id,name,label,mode in {automatic,manual},current_item_id)`, `playlist_item(id,playlist_id,screen_id,position(1..n),+repeat_interval,repeat_type,repeat_days,last_day_of_month,start_at,stop_at,hidden_at)`. Device has `playlist_id`, `screen_id` (last served screen), `command`, `commanded_at`, `paused_at`, `screen_duration`, `sleep_start_at/stop_at` (time-of-day), `refresh_rate`.

**The per-item scheduling columns (repeat/start/stop/hidden) are stored and cloned but NOT consulted by rotation code** (`Positioner`, `Fetcher`, relation `previous/subsequent`). Rotation is purely by `position`.

### 2.1 Item selection (`Screens::Positioner.call(device_id, direction)`)
1. `direction == :none` -> return `device.screen` (Failure "missing screen" if `device.screen_id` NULL).
2. Load playlist by `device.playlist_id` (Failure if missing).
3. If `playlist.manual?` -> result item = `playlist.current_item` (no advance). Else compute:
   - `forward`: item with smallest `position` > `current_item_position` in this playlist; **wrap** to first (lowest position) if none.
   - `backward`: largest `position` < current; wrap to last (highest position).
   - `first` / `last`: lowest / highest position.
   - `current_item_position` = current item's position, default **1** if no current item.
   - persist `playlist.current_item_id = item.id` (only if item found).
4. No item (empty playlist) -> Failure "empty playlist". Else `device.screen_id = item.screen.id`; return the screen.

### 2.2 Interrupter (`Screens::Interrupter.call(device, event:)`) — what screen to show on `/display`
`buttons = [button, EXT0]`, `functions = [restart_playlist, rewind, send_to_me, guest_mode]`, `commands` = i18n keys of `devices.shared._fields.commands` + functions.
- `event in buttons` -> `interrupt(device, device.command)`; `event in commands` -> `interrupt(device, event)`; else `sleep_pause_or_forward(device)`.
- `interrupt`: first `device.commanded_at = now` (persisted, device reloaded), then by command:
  - `guest`: if `screen_duration_until(now) > 0` render/guest interrupt screen (`Interrupts::Guest`, sets `device.screen_id`) else forward.
  - `identify` -> `Interrupts::Identify` (cached per (device, model, kind) via Creator).
  - `pause`: if `device.paused?` clear `paused_at` and forward; else set `paused_at=now` and `:none`.
  - `screen_first`/`restart_playlist` -> `first`; `screen_forward` -> `forward`; `screen_backward`/`rewind` -> `backward`; `screen_last` -> `last`.
  - `screen_refresh` -> `Interrupts::Refresh`: reposition `backward` (so the "refresh" screen doesn't consume a slot), if the (now current) screen has `extension_id` enqueue `Extensions::Screen[ext_id, nil, device.id]`, then upsert the refresh interstitial screen (`kind=refresh`).
  - `screen_wipe` -> `Interrupts::Wipe`: set `device.command="screen_forward"`, return faux screen `screen_wiper.png` (static asset 800x480, not a DB row).
  - `sleep` -> `sleep_pause_or_forward`.
  - unknown -> `Interrupts::Error` screen with message "invalid command".
- `sleep_pause_or_forward`: `asleep?` -> sleep screen (`Interrupts::Sleep`, Creator-cached `kind=sleep`); `guested? or paused?` -> `:none` (stay); else `forward`.

`Screens::Fetcher` (used by `/api/current_screen`-style readers): asleep -> sleep screen; else current playlist item's screen.

### 2.3 Device helper math (needed by rotation/refresh; `app/structs/device.rb`)
- `screen_duration_until(at) = max(0, commanded_at.to_i + screen_duration.to_i - at.to_i)`.
- `sleepable?(at)` = `command=="sleep" && screen_duration_until(at)>0`. `sleeping?(at)`: needs both `sleep_start_at`,`sleep_stop_at` (time of day); if stop < start (wraps midnight) then `now>=start || now<=stop` else `start<=now<=stop`. `asleep? = sleepable? || sleeping?`. `guested? = command=="guest" && until>0`. `paused? = command=="pause" && paused_at set`.
- `refresh_rate_until_wake(at)`: if sleeping: `max( (sleep_stop_at - now_time_of_day).round mod 86400, 1)`; elif sleepable: `screen_duration_until`; elif `refreshable?` (command==`screen_refresh` and `0 <= at-commanded_at < 20`): **20** (`FAST_REFRESH`); else `refresh_rate`.
- `wifi_percentage` (rssi): `0`->0; `<=-91`->10; `-90..-81`->20; `-80..-71`->30; `-70..-67`->40; `-66..-62`->50; `-61..-57`->60; `-56..-52`->70; `-51..-47`->80; `-46..-40`->90; else 100.
- `battery_percentage`: `battery_charge` if >0 else from voltage: `raw=round((v-3)/0.012,2)`; `>=88`->100; `>=85`->95; `>=83`->90; `>=10`->raw (2 dp); `<=0`->0; else 1.
- `Devices::Updater`: on update clears `paused_at` unless both current and new command are `pause`.
- Defaults for new device (`Devices::Defaulter`): `api_key` = 30 alphanumeric chars (SecureRandom.alphanumeric), `firmware_update=true`, `image_timeout=0`, `label="Device " + 5 alnum`, `mac_address` random locally-administered (`bytes[0] = (b & 0xFC) | 0x02`, uppercase hex `AA:BB:..`), `refresh_rate=900`, `screen_duration=0`, `command="screen_forward"`, `setup_at=now`. `Devices::Creator`: if device with MAC exists -> return it; if `firmware_reset` flag true clear it (key kept visible) else blank `api_key` in response; new device: create, render **welcome** screen (Creator, kind=welcome), create playlist `{label: device.label, name: "device_<id>"}` with single item (position 1) unless `playlist_id` provided; set `device.playlist_id`. `Devices::Deleter`: delete device's `error` and `welcome` screens (rows + images), then device.
- `Playlists::Cloner`: new `{label+" Clone", name+"_clone"}`, items copied with positions renumbered 1..n, current item mapped by `screen_id`. `CurrentItemAdvancer`: automatic -> unchanged playlist; manual -> set `current_item_id` to item whose `screen_id` matches. `SlideWindow`: ring of playlist screens returning `(before,current,after)` for the UI.

Rust: pure functions over structs; transaction around position+update (Ruby doesn't lock; use `BEGIN IMMEDIATE` to avoid two requests racing).

---

## 3. Screen rendering pipeline (HTML -> device image)

Entry point `Screens::Upserter.call(**attrs)` dispatch:
- has `label,name,content` -> HTML path.
- has `label,name,uri,preprocessed: true` -> **Preprocessed** path.
- has `label,name,uri` -> **Unprocessed** path.
- else Failure "Invalid attributes for screen upsert".
All first run `MoldBuilder`.

### 3.1 Mold (the render job description; `Screens::Mold`)
Fields: `model_id, device_id, extension_id, template_id, name, label, kind(default "general"), mode, content, mime_type, bit_depth, palette_name, colors, color_codes, grays, rotation, offset_x, offset_y, width, height, input_path, output_path`.
`MoldBuilder(model_id:, device_id:, **attrs)`: `Models::Finder` (by model_id, else device's model) -> Failure "Unable to find model...". Palette = `palette.find(model.default_palette_id)`; attributes `{palette_name: name, grays, color_codes: colors}` else fallback `{grays: 0, color_codes: []}`. Mold = model attributes (`id->model_id`, `name,label,mime_type,colors,bit_depth,rotation,offset_x,offset_y,width,height`; `kind` excluded) + palette attrs + caller attrs (only keys that are mold members; caller `name/label/mode/content/kind/extension_id/template_id/device_id` win).
Derived: `dither? = mode=="dither"`; `color? = dither? && color_codes non-empty`; `file_name = "<name>.<mime subtype>"` (png|bmp); `file_type = subtype, but "bmp" -> "bmp3"`; `dimensions = "WxH"`; `crop = "WxH+offx+offy"`; `cropable? = offx!=0||offy!=0`; `rotatable? = rotation!=0`; `lossless? = palette_name =~ /12bit|24bit/`; **`viewport = rotation.abs==90 ? {width: height, height: width} : {width, height}`** (browser renders in the *pre-rotation* orientation).

### 3.2 HTML path (`Upserters::HTML` -> `Builder`)
1. tmp dir. `output_path = tmp/<file_name>`.
2. **Shoter**: `content = Sanitizer(content)`; Chromium page: `page.content = sanitized html`; `set_viewport(width,height)` (device scale factor 1); wait for network idle (`network.wait_idle`, Ferrum default: 0 in-flight for 50 ms, bounded by page timeout 60 s — the stray `interval: 5` option is effectively ignored); `page.screenshot(path: tmp/input.png)` (PNG, viewport only, **no full_page**).
3. **Converter** (§3.4/3.5) `input.png -> output_path`.
4. `Repositories::Screen.upsert_with_image(output, mold)` (§6).
Chromium wrapper (`lib/terminus/chromium/*`): one long-lived browser; per render `create_page` (new tab, closed after) under a read lock; **restart after 500 renders** (write lock); on `DeadBrowserError` restart and retry **once** (`maximums.recoveries=1`) else Failure; Failures: BrowserError / NoSuchTarget / Timeout -> Failure(message), never raise. Default viewport 1920x1080 / window_size; flags: `--blink-settings=preferredColorScheme=1` (**dark color scheme**), `--disable-dev-shm-usage --disable-gpu --hide-scrollbars --no-sandbox`. If `CHROME_URL` set: connect to `<CHROME_URL>?launch=<urlencoded JSON {"defaultViewport":{width:1920,height:1080},"args":[flags]}>` (browserless protocol).
Rust: `chromiumoxide` — `Browser::launch` with same args, `browser.new_page("about:blank")`, `page.set_content(html)`, `Emulation.setDeviceMetricsOverride{width,height,deviceScaleFactor:1,mobile:false}`, wait network idle (`Page.lifecycleEvent` `networkIdle`, 60 s timeout; chromiumoxide `wait_for_navigation` is insufficient), `page.screenshot(CaptureScreenshotParams png)`, close page. Serialize behind a `tokio::sync::RwLock<Browser>` + render counter. Add concurrency cap (semaphore, e.g. 2-3) — Ruby effectively bounds by 5 workers.

**Sanitizer** (`Aspects::Sanitizer`, `config/sanitize.yml`): Ruby `Sanitize.document` with `Sanitize::Config::RELAXED` deep-merged with yml:
- CSS properties: RELAXED defaults + `--screen-w --screen-h --pixel-ratio --dither-pixel-ratio --ui-scale --gap-scale`.
- Elements: RELAXED + `canvas circle defs ellipse g html line link path polygon polyline rect script source style svg text tspan` (note `script`, `style`, `link` allowed; this is why trmnl `plugins.js`/`plugins.css` survive).
- Attributes (`:all` : `:data` (all `data-*`), class dir hidden id lang style tabindex title translate) + per element lists (e.g. `canvas: id width height`; `link: href rel`; `script: src`; `source: type src srcset sizes media height width`; `svg: height width x y version viewbox shape-rendering`; shapes: geometry attrs + `stroke*`, `fill*`, `shape-rendering`, `transform`; `text/tspan: x y dx dy rotate stroke* fill*` (+`transform` on text)). Port `config/sanitize.yml` verbatim as a data file (195 lines) loaded at startup; treat it as the source of truth.
- `Sanitize.document` keeps `<html>`, doctype (RELAXED `allow_doctype: true`), and parses as a full doc. RELAXED also restricts URL protocols (`http, https, mailto, relative` for href/src; `cite`, etc.) and inline `style` is filtered to the CSS property allow-list.
Rust: `ammonia::Builder` (set tags, `generic_attributes`, `tag_attributes`, `url_schemes`, `link_rel(None)`, keep `script/style` via `rm_clean_content_tags`) + post-filter `style="..."`/`<style>` declarations with `lightningcss`/`cssparser` against the RELAXED property list. Document known divergence (ammonia drops `html`/doctype wrappers; re-wrap with the layout, §4.4). Sanitizer runs **twice** in the extension flow (after Liquid render, and again in Shoter) — idempotent; once is acceptable.

### 3.3 Preprocessed and Unprocessed paths (image sources, e.g. gallery / API image upload / `Screens::Importer`)
- **Preprocessed**: `mold.content` is a path/URI of an already-final image. `MiniMagick::Image.open(content).write(tmp/input.png)` then `repository.upsert_with_image(tmp/input.png, mold)` — **no conversion** (note: written as `input.png` regardless of mime; stored metadata filename = `mold.file_name`).
- **Unprocessed**: open the source image, write `tmp/input.png`, run Converter (§3.4/3.5) into `tmp/<file_name>`, save. Source may be local path or URL (MiniMagick opens both).
- `Screens::Importer(root)`: Metapath scan of a directory of images with sidecar metadata; finds-or-creates playlist by `record["playlist"]` (insert-or-ignore by name), deletes all its items, per record resolves model by `record["model"]["name"]` (Failure "Unknown model"), upserts screen with `uri=path`, `mode=record.screen.mode default "text"`, appends playlist item at `record.position`, then sets playlist `current_item` to the first item.
- `Screens::Creator` (interrupt screens: welcome/sleep/identify): `find_by(device_id, model_id, kind)`; if exists return it (**cached forever**; no re-render), else render HTML path and `create_with_image` (always inserts). `error`, `guest`, `refresh` use `Upserter` (re-render every time; **upsert keys on `(name, model_id)`**, names are `"<kind>_<device_id>"`).

### 3.4 Converter dispatch
`mold.color? ? Color : Monochrome`. Both run `convert` with: input PNG, `-rotate <rotation>` (if rotation != 0), `-resize WxH!` (exact, ignore aspect; IM default filter), `-crop WxH+ox+oy` (if offset != 0; **no `+repage`, result is `(W-ox)x(H-oy)` — preserve or fix deliberately; real models use offset 0**), then mode-specific ops, output `"<file_type>:<path>"`. Errors (MiniMagick::Error) -> Failure(message).

### 3.5 Monochrome ops (`bit_depth`, `mode`)
After the shared ops, all but one do: `-alpha off -depth <bit_depth> -strip` before writing.

| bit_depth | mode | ImageMagick ops | Meaning |
|---|---|---|---|
| 1 | dither | `-dither FloydSteinberg -remap pattern:gray50` | FS-dither to {black,white} (gray50 pattern map is a 2-color palette) |
| 2..4 | dither | `-colorspace Gray -dither FloydSteinberg -posterize <grays>` | FS-dither to `grays` levels |
| 8 | dither | `-type Grayscale` | 8-bit grayscale, no quantize |
| 1 | other | `-monochrome -colors <colors>` | IM `-monochrome` = gray + FS dither + 2 colors, then `-colors` |
| 2..8 | other | `-colorspace Gray -dither None -posterize <grays>` | threshold-quantize to `grays` levels, no diffusion |
| else | | Failure "Unsupported monochrome bit depth: N" | |

(`grays` come from the model's default palette, 0 if none; e.g. TRMNL OG palettes: 2/4/16 grays, 1/2/4-bit.)
Output encoding: `png` -> PNG at `-depth N` (grayscale, palette-less depth reduced); `bmp` -> `BMP3` (Windows v3, uncompressed, bottom-up, 40-byte BITMAPINFOHEADER, color table; IM picks 1/4/8 bpp from colors count <=2 / <=16 / <=256, or 24 bpp). `-alpha off` drops the alpha channel.

### 3.6 Color ops (`mode=="dither"` && palette has `colors`)
```
convert in.png [-rotate] -resize WxH! [-crop]
  -colorspace HSV -channel B -sigmoidal-contrast 5,50% +channel      # boost value channel contrast (sigmoid, k=5, midpoint 50%)
  ( -size 1x1 xc:<c1> xc:<c2> ... +channel +append +write mpr:palette +delete )   # palette image from model palette hex codes
  -dither FloydSteinberg -remap mpr:palette -colorspace sRGB
  [png:  -type Palette -define png:compression-level=9]
  [webp+lossless palette name (/12bit|24bit/): -define webp:lossless=true]
  <file_type>:<output>
```
(Note: ops run in HSV colorspace until `-colorspace sRGB`; the `-remap` therefore compares colors in HSV-converted pixel data against the palette image — IM treats the palette image as plain pixel values; keep behavior in mind when porting, see below.) `color_codes` are palette `colors` (hex strings like `#000000`).

### 3.7 Rust implementation plan
- `image` crate: decode PNG screenshot, `imageops::rotate90/270/180`, `resize_exact(W,H, FilterType::Lanczos3)` (IM default for downscale; Mitchell for upscale/alpha — acceptable), crop (`crop_imm`).
- Grayscale: luma conversion (IM Gray uses Rec709 luma on linear? **IM `-colorspace Gray` uses Rec601 luma on gamma-encoded values**: `0.299R+0.587G+0.114B`); use that to match.
- Floyd-Steinberg: implement standard FS (7/16, 3/16, 5/16, 1/16, left-to-right? IM uses serpentine? **IM FS is raster-order left-to-right**) over f32 luma; quantize to N evenly spaced levels (`posterize L` levels: `round(v*(L-1))/(L-1)`). 1-bit remap to pattern:gray50 == black/white nearest. Without exact IM bit-parity: accept small pixel differences; provide golden-image tests with tolerance (e.g. >=99% pixel match) rather than byte equality.
- Color: implement HSV value sigmoidal contrast `f(x) = (sigmoid(k*(x-m)) - sigmoid(-k*m)) / (sigmoid(k*(1-m)) - sigmoid(-k*m))` with `k=5, m=0.5`, then FS dither in RGB against the palette using nearest Euclidean (IM uses squared RGB distance) — document that Ruby's HSV step is an IM quirk; simplest faithful port: apply contrast to V channel (HSV->RGB), FS-remap in RGB.
- PNG out: `png` crate, `ColorType::Grayscale`/`Indexed`, `BitDepth::{One,Two,Four,Eight}`, `Compression::Best`; indexed palette for color mode.
- BMP out: write `BMP3` by hand (~60 lines): `BM` header (14B) + `BITMAPINFOHEADER` (40B: size=40,w,h positive=bottom-up,planes=1,bpp,compression=0,imageSize,xppm/yppm 0 (IM writes 2835? not required by the device),clrUsed=ncolors) + palette (BGRA) + rows bottom-up padded to 4 bytes; bpp = 1 (<=2 colors), 4 (<=16), 8 (<=256), 24 otherwise. The ESP32 firmware decodes this: verify against sample BMPs generated by the Ruby app (store as test fixtures).
- Optional escape hatch: cargo feature `imagemagick` that shells to `magick` with the exact argument lists above (identical output).
- Validation of stored images (Shrine `Uploaders::Image`): mime must be `image/bmp` or `image/png` (sniffed by content, Marcel) and extension `bmp|png`; metadata recorded: `filename, size, mime_type, width, height, bit_depth` (from IM `identify` depth), `checksum` md5 hex. Use `infer`/magic bytes + `image` header read; compute md5 via `md-5`.

---

## 4. Extensions (plugin-like recurring screens)

### 4.1 Template engine
`Superfluid` = Liquid wrapper. `superfluid.default` (used for request URLs/headers/bodies) = Liquid with custom filters + tag `{% template %}`(`Superfluid::Tags::Template`, i.e. partials/`render`-like include by name). `superfluid.sanitize` = default render, then Sanitizer (§3.2).
Custom filters (`lib/terminus/superfluid/filters/*`), register all in the `liquid` crate:

| Filter | Semantics |
|---|---|
| `append_random(value, delim="")` | `"#{value}#{delim}#{hex(2 bytes)}"` (4 hex chars) |
| `days_ago(value, zone="Etc/UTC")` | `today in zone - value.to_i days` (date) |
| `find_by(collection, key, value)` | first element `e[key]==value` |
| `group_by(collection, key)` | hash key->array |
| `l_date(value, format, locale="en")` | blank -> value; `"now"/"today"` -> now; all digits -> unix seconds; else parse time; `format` w/o `%` is an i18n named format (`date.formats`/`time.formats` key), else strftime-like via i18n `localize` |
| `l_word(key, locale="en")` | i18n lookup of `key` |
| `map_to_i(collection)` | each `.to_i` |
| `markdown_to_html(text)` | Redcarpet default HTML (no extensions) -> `pulldown-cmark` |
| `number_to_currency(n, unit="$", delim=",", sep=".", precision=2)` | uses number_with_delimiter; precision<=0 -> `unit+int part`; else decimals truncated (not rounded) and right-padded with zeros to `precision` |
| `number_with_delimiter(v, group=",", sep=".")` | only if matches `^-?\d+(\.\d+)?$` else returns string unchanged; groups integer part by 3 |
| `ordinalize(value, pattern)` | replace `<<ordinal_day>>` with `Nth` (11-13 -> th; 1 st; 2 nd; 3 rd; else th), then strftime; value `"now"/"today"`/digits epoch/parsable |
| `qr_code(content, size=11, level="", view="responsive")` | SVG; ECC level `l/m/q/h` else `h`; black on white, `crispEdges`, `module_size=size`, single `<path>`, `viewBox` only when `view=="responsive"`, svg `class="qr-code"` -> `qrcode` crate `render::svg` |
| `random_number(_, min=nil, max=nil)` | no min: 0..100; only min: 0..min; both: inclusive min..max (swapped if reversed) |
| `sample(collection)` | random element |

Liquid dialect = Shopify Liquid (Ruby) + trmnl extras above; Rust `liquid` crate + `liquid-lib` stdlib covers the base. Parse failures: Ruby raises -> job error -> retry; Rust: return `Err`.

### 4.2 Extension model (`extension` table; `Structs::Extension`)
Fields used: `name, label, description, mode(light|dither...), kind(poll|static|image|webhook), tags, template (Liquid), static_body, fields (array of {keyname, default,...}), data (hash), interval(int, default 1), unit(none|minute|hour|day|week|month), days (week day names), last_day_of_month(bool), start_at (timestamp)`. Defaults (`Extensions::DEFAULTS`): `mode light, kind poll, verb get, interval 1, days [], tags [], start_at = today 00:00:00`, template = trmnl skeleton `<div class="{{ extension.css_classes }}"><div class="view view--full"><div class="layout layout--col"></div></div></div>`.
M:N: `extension_model(extension_id, model_id)` and `extension_device(extension_id, device_id)` (unique pairs); `extension_exchange(id, extension_id, headers jsonb, verb, template text(URL list), body jsonb, data jsonb, errors jsonb, refreshed_at)`.
`liquid_attributes`: `{"label","fields","values","data"}` where `values[keyname] = data["values"][keyname] || field.default` (empty hash unless `fields` is an array of hashes).
Screen attributes: `{extension_id, label: "Extension <label>", name: "extension-<name>", mode}`.

### 4.3 Exchanges (HTTP polling) — `Exchanges::Refresher`
1. Find extension (Failure if missing). `RequestBuilder`: context = Contextualizer(extension) (no model/device); `headers` and `body` hashes rendered recursively (every String leaf through Liquid default; arrays/hashes walked; non-strings untouched); `exchange.template` rendered then **split on whitespace -> one request per URI**.
2. For each request index i (1-based) key=`source_i`: `Fetcher::Client.call`:
   - `HTTP` client: `.headers(req.headers).follow` (follow redirects, http.rb default max 5) `.<verb>(uri, json: body if body non-empty)`; timeouts connect 2 s / read 10 s / write 10 s; `auto_inflate`; `User-Agent: http.rb/<ver> (terminus)`. Rust: `reqwest` (rustls), `.connect_timeout(2s)`, `.read_timeout(10s)`/total timeout, redirect `Policy::limited(5)`, gzip/brotli/deflate on, UA configurable.
   - Non-2xx -> Failure with `{uri, code, type(mime), body}`. Errors: RequestError -> "Unable to make request", ConnectionError -> "Unable to connect", TimeoutError -> "Connection timed out", SSL -> "Unable to secure connection" (each `{uri, code:nil, type:nil, body: msg}`).
   - Parse type = value of request header `accept` (case-insensitive key) if present, else response mime (`Content-Type` without params). Parse:
     - regex `application/([[:alnum:]][\w!#&\-^$]*\+)?json` (unanchored `match`) -> JSON (empty body -> `[]`; parse error -> Failure `"<MSG>."`, up-cased first letter).
     - `image/.+` -> raw bytes (body passed through as `data`).
     - `text/calendar` -> iCalendar -> list of event hashes (`Refines::Icalendar::*`, `to_h`; timezone/alarm/event refinements).
     - `text/csv` -> array of row hashes (first row headers).
     - `text/plain` -> `body.split` (whitespace tokens).
     - `text/xml`,`application/xml`,`application/rss+xml`,`application/atom+xml` -> Nori (`parser: :rexml`) hash (attributes under `@attr`, text `#text`, repeated elements -> arrays; empty -> `[]`).
     - else Failure "Unknown MIME Type: <type>."
3. Merge: start from a **copy of the existing `exchange.data`**; success sets `data["source_i"] = parsed` (stale keys for failed sources are retained); failure sets `errors["source_i"] = {uri,code,type,body}`; `errors` is rebuilt fresh each refresh (`{}` start). Persist `data, errors, refreshed_at=now`.
4. Triggers: exchange create/update API -> enqueue `ExchangeRefresh[id]`; `Generators::Poll` (below) refreshes **all** exchanges of the extension synchronously before every render.

`Coalescer(exchanges)`: renumber across exchanges: iterate exchanges in order, for each `(key,value)` in `exchange.data`: `out[key.sub(/\d+/, index)] = value; index += 1` starting at 1. So ex1 `{source_1,source_2}` + ex2 `{source_1}` -> `source_1,source_2,source_3`.

`Curler` (UI helper): renders a `curl` command for an exchange: `curl <uri>` for GET else `curl --request VERB uri`; headers `--header 'lower-key: value'`; body `--data $'<pretty JSON>'` (JSON pretty: 2-space indent, `": "` spacing, `\n` after `{`,`[`, `,`); lines joined with ` \\\n` and 5-space indent on continuation. `JSONFormatter`: nil/[]/{} -> "", Array/Hash -> pretty JSON, else TypeError.

### 4.4 Generation: `Extensions::ScreenUpserter(extension, model_id:, device_id:)`
1. `screen_variables` = `model.css_variables.join("\n")` (from Contextualizer; `nil` if no model).
2. `Generator` by `extension.kind` after building context (Contextualizer):
   ```
   context = {
     "extension" => {label, fields, values, data,
                     "css_classes" => model.css_classes.join(" "),   # nil without model
                     "device" => {id, battery_percentage, wifi_percentage}  # {} if device missing
                    },
     "screen_variables" => model.css_variables.join("\n"),
     "sensors" => [ {device_id, make, model, kind, value, unit, source, created_at} ... ]  # sensors of device_id
   }
   ```
   - `poll`: refresh exchanges, `data = Coalescer(exchanges)`, `render(template, context.merge(data))` -> sanitized.
   - `static`: `render(template, context.merge("source_1" => extension.static_body))`.
   - `image`: for each exchange i: `"source_i" => {"url" => exchange.template}`; render.
   - `webhook`: `render(template, context)` (data pushed externally into `extension.data`).
   - else Failure "Unsupported extension kind: K."
3. Wrap with view `extensions.dynamic` + layout `extension.html.erb`:
   ```html
   <!DOCTYPE html><html lang="en"><head>
     <meta name="viewport" content="width=device-width,initial-scale=1,shrink-to-fit=no">
     <title></title><meta charset="utf-8"><meta name="description" content="A TRMNL server."><meta name="author" content="TRMNL">
     <link title="TRMNL: Stylesheet" rel="stylesheet" href="https://trmnl.com/css/latest/plugins.css">
     <style>
       :where(body){align-items:center;display:flex;flex-direction:column;justify-content:center;}
       .screen { <screen_variables> }
     </style>
     <script src="https://trmnl.com/js/latest/plugins.js"></script></head>
   <body class="trmnl"> <rendered content (unescaped)> </body></html>
   ```
   (CSS/JS fetched live from trmnl.com at render time => **render requires internet**; cache or vendor `plugins.css/js` as an enhancement.)
4. `Screens::Upserter(model_id:, device_id:, content:, extension_id,label,name,mode)` -> HTML path.
Quirk: screens are keyed `(name="extension-<name>", model_id)`; a device-targeted run (device_id set, model_id nil -> mold's `model_id` is the device's model) overwrites the same row for all devices of that model.

### 4.5 Schedules: `Aspects::Croner` and `Extension#to_schedule`
`to_schedule` -> `[ "extension-<name>", { cron, class: Batches::Extension, args: [id], description: "The <label> extension update schedule." } ]`; `unit=="none"` -> `[name, {}]` (delete). `to_cron` (5-field cron; `time=start_at` supplies minute/hour):
- `unit=week`: days (names, `sunday=0..saturday=6`) -> `"M H * * d1,d2"` (a single Integer -> `"M H * * d"`; default `"M H * * 0"`).
- `unit=month` and `last_day_of_month` -> croner called with `"<interval>L"`: `"M H L */<interval> *"` (L = last day).
- else `Croner.call(interval, unit, time: start_at)`:
  - `minute`: interval ? `*/I * * * *` : `* * * * *`
  - `hour`: Integer -> `M */I * * *` else `M * * * *`
  - `day`: Integer -> `M H */I * *` else `M H * * *`
  - `week`: see above.
  - `month`: Integer -> `M H * */I *` ; String like `"15th"`... -> `M H <directive> */<part> *` (part digits, directive remainder e.g. `L`); Array of days -> `M 0 d1,d2 * *` (hour forced 0); else `M H 1 * *`.
  - `none` -> `""` (no schedule). Unknown unit -> ArgumentError.
  - `M`,`H` = `start_at.minute/hour`.
Note `*/I` semantics are standard cron (resets each hour/day/month — not "every I units since start_at"). Reproduce as-is. Rust: `croner` crate (`Cron::new(&expr).with_seconds_optional()` ; supports `L`).

### 4.6 Import / export / clone of extensions, models, designs
- **Export zips** (`Zipper`): `rubyzip` in-memory; extension -> `configuration.yml` (`version: <git tag>`, `name,label,description,mode,kind,tags,static_body,fields,data,interval,unit,days,last_day_of_month,start_at(rfc3339), exchanges:[{headers,verb,body,template}]`) + `template.html.liquid`; model -> `configuration.yml` (`label,name,description,kind,mime_type,colors,bit_depth,rotation,offset_x,offset_y,scale_factor,width,height,css, default_palette_name`); design (screen_template) -> `configuration.yml` (`name,label,mode`) + `index.html.liquid`. YAML with **string keys** (`stringify_names: true`).
- **Import** (`Unzipper`): zip read from memory; limits `max_files=10`, `max_file_size=1 MiB` per entry (checked against `entry.size` header — enforce by bounded read in Rust), directories rejected ("no directories"), returns `{name => bytes}`; then `configuration.yml` parsed with YAML, merged into attrs, validated by schema (`Schemas::Models::Import`, `Designs::Import`, local extension import), unique violation -> problem+detail. Remote extension importer (`extensions/importers/remote/*`): transforms a TRMNL recipe (zip from `trmnl_api_recipes`, base `https://trmnl.com`) into local extension: extractor (zip), transformers `data`, `poll`, `template`, `default`, `keys`, `template_keys`, `kind`. (Recipe API detail belongs to the HTTP spec; keep a `RecipeTransformer` trait.)
- **Cloner**s: extension -> `label+" Clone"`, `name+"_clone"` + copies models/devices/exchanges and upserts schedule; model -> `kind="terminus"`; design -> creates template then renders its screen (`template.screen_attributes`); playlist (§2.3). UniqueConstraint -> `{key: ["must be unique"]}`.
- **Designs live preview** (`Designs::Middleware`/`EventSource`): Rack middleware for an SSE path pattern: headers `Cache-Control: no-cache`, `Content-Type: text/event-stream`, `X-Accel-Buffering: no`; loop writing `event: preview\n\n` every **0.5 s** until client disconnects (EPIPE/ECONNRESET/IOError swallowed). In axum: `Sse` stream with `tokio::time::interval(500ms)` emitting event `preview` (no data).

---

## 5. Synchronizers (remote catalogues)

HTTP base for `trmnl-api`: `https://trmnl.com/api/` (`requester.get(path)`), JSON `{ "data": ... }`, schema-validated (dry-schema), parse errors -> Failure. Sensible Rust: `reqwest` + `serde` structs; on schema/parse error log + Failure.

### 5.1 Palettes then Models (`Jobs::Synchronizers::Model`)
- **Palettes** `GET /api/palettes` -> list `{name, label?, description?, grays(int|null), colors(array|null of hex), framework_class(str)}` (fields = `Palette` struct; stored in `palette`). Kind constant `"trmnl"`.
  1. delete local palettes with `kind=trmnl` whose `name` not in remote names;
  2. upsert each by `name` (`find_by name` -> update else create) with `kind="trmnl"`.
- **Models** `GET /api/models` -> list of `{name,label,description,kind,colors,bit_depth,scale_factor,rotation,mime_type,width,height,offset_x,offset_y,palette_ids->palette_names (renamed),default_palette_id->default_palette_name (renamed),css:{classes:{...},variables:{...}}}`; numeric nils default 0, `palette_names` default `[]`.
  1. delete local models with `kind in [byod, kindle, tidbyt, trmnl]` whose `name` not in remote names (**user-created `terminus` kind preserved**);
  2. upsert by `name`; then ensure join rows `model_palette(model_id,palette_id)` for each remote palette name found locally (add missing only, never remove); set `default_palette_id` only if currently NULL and a palette with `default_palette_name` exists.
  Palette sync failure aborts model sync (`bind`).

### 5.2 Firmware (`Firmware::Synchronizer`)
`GET /api/firmware` -> list `{label, model(->model_name), chip_family, latest(->version), url(->uri), versions[...]}`. For each: find local model by `name == model_name` (skip creation if absent -> `download` still happens? In Ruby: `model` nil => `firmware` nil => `download(record, model=nil)` -> **would NoMethodError on `model.id`**; port should skip unknown models). If firmware `(name: model.name, version)` exists -> keep. Else download `uri` with `Downloader`:
- Allowed: scheme **https only**; host must **exactly equal** `trmnl.com` or `trmnl-fw.s3.us-east-2.amazonaws.com` (empty allow-list = all). Else Failure "Invalid scheme (use HTTPS)" / "Blocked domain". Redirects not specified (`http.get`, no `.follow`; do not follow). Non-2xx -> Failure(response body logged).
- Store as `<version>.bin`; validations: mime `application/octet-stream`, ext `bin` (Shrine; content-sniff). Create `firmware(version, attachment_data)` + `firmware_model(firmware_id, model_id)`.
- Errors accumulate; all logged; job doesn't raise. Cron every 6 h; flag `FIRMWARE_SYNCHRONIZER`.
`Firmware::Finder(version=nil, model_id:)`: first firmware matching `{model_id, version}` (nil dropped) else Failure i18n "missing". `Firmware::Creator/Updater`: create/update firmware row, set model join set, `replace_attachment(firmware, version, io)` (destroy old file, upload new as `<version>.bin`).
`Firmware::LogTransformer`: device log payload `logs[]` items: rename `id->external_id`, `special_function->command`, `created_at` unix seconds -> time.
`Firmware::Models::Setup` (`/api/setup` response): `{api_key, image_url: "<API_URI>/assets/setup.bmp", message: "Welcome to Terminus!", status: 200}`; default (unknown device) `message "Device not registered.", status 404`.
`Firmware::Headers::Model` header mapping (HTTP_* -> attr), used by `Devices::Synchronizer` (updates device by `api_key` = `Access-Token`, setting `synced_at`; unknown key -> Failure "invalid api key"): `ACCESS_TOKEN->api_key, BATTERY_VOLTAGE->battery_voltage, FW_VERSION->firmware_version, HEIGHT, WIDTH, ID->mac_address, IMAGE_CACHED, MODEL->model_name, PANEL_REV->panel_revision, PERCENT_CHARGED->battery_charge, REFRESH_RATE, RSSI->wifi_signal, SENSORS, SPECIAL_FUNCTION->action, TEMPERATURE_PROFILE->firmware_profile, UPDATE_SOURCE->wake_reason, USB_CONNECTED->charging, WAKE_TIME->wake_duration, WIFI_BAND`, plus BATTERY_CAPACITY/CHARGING/COUNT/CURRENT/HEALTH/TEMP, GAUGE_CAPACITY/HEALTH/SOC. `device_attributes` persists: `battery_charge, battery_voltage, charging, firmware_profile, firmware_version(to_s), height, image_cached, panel_revision, wake_duration, wake_reason, width, wifi_band, wifi_signal` (nil-compressed, only non-null overwritten). Transformers: `model_name` and `sensors` (parse the `Sensors` header into sensor rows; see HTTP/device spec).

### 5.3 Fonts (`Fonts::Synchronizer`)
Root `FONTS_ROOT` (default `public/fonts`, mkdir -p). Names list from `config/fonts.yml` (23 files): `BlockKie.ttf, Inter-Italic.ttf, Inter.ttf, NicoClean-Regular.ttf, NicoPups-Regular.ttf, TRMNL12-{Bold,Regular}.{ttf,woff,woff2}, TRMNL16-...(same 6), TRMNL21-...(same 6)`. Algorithm: delete files in root **not** in list; for each name not present download `https://trmnl.com/fonts/<name>` (Downloader rules above) and write bytes. Existing files never refreshed. Docker mounts the same dir at `/usr/share/fonts/terminus` so Chromium sees the fonts (Rust: write to `FONTS_ROOT`, symlink/copy to a dir on Chromium's fontconfig path e.g. `~/.fonts/terminus`, run `fc-cache` once).

### 5.4 Sensors (`Devices::Sensors::Synchronizer`, every minute)
Input: JSON file `SENSORS_PATH` (default `public/sensors.json`), shape `{ "data": [ {make, model, kind, value(float), unit, created_at(unix int)} ] }`; absent file -> debug log, no-op. For **every device** x every entry: validate (all required, non-empty); invalid -> log "Unable to validate sensor: ..."; else skip if a `device_sensor` row exists with same `device_id, make, model, kind, created_at, source="device"`; otherwise insert `device_sensor(device_id, make, model, kind, value, unit, source="server", created_at)` (note: the dedupe query filters `source=device`, so server rows are **re-inserted each minute** in Ruby; in Rust dedupe on `source in (device,server)` or add a unique index to fix. `kind` is a DB enum `device_sensor_kind`.)

---

## 6. File/attachment storage layout (Shrine)

- Storages: `store` = FileSystem root `public`, prefix `uploads` -> files at `public/uploads/<id>`; `cache` = prefix `uploads/cache` -> `public/uploads/cache/<id>`. In tests: memory. (Docker volume `web-uploads:/app/public/uploads`.)
- Shrine `id` = `SecureRandom.hex(16)` + original extension (e.g. `3f2a...e1.png`, firmware `...bin`). Stored in DB as JSONB:
  `screen.image_data = {"id": "<id>", "storage": "store", "metadata": {"filename","size","mime_type","width","height","bit_depth","checksum"}}`; `firmware.attachment_data = {id, storage, metadata:{filename,size,mime_type}}` (only these Shrine metadata plus those listed). Use a `TEXT` JSON column or normalize into columns; keep the JSON shape if DB-compat/migration of existing data is desired.
- Public URL = `/uploads/<id>` (static route serving `public/`). `Structs::Screen#image_name_with_timestamp` = filename with ext replaced by `-<updated_at epoch>` (cache busting for devices: URL `<id>` + name).
- Replace image flow (`Screen#replace`): upload new file to cache -> validate -> promote to store (new id) -> enqueue `CacheDelete(cache_id)` now and `StoreDelete(old_id)` in **60 s** (so a device already fetching the old URL still succeeds). Screen delete: delete file immediately (`image_destroy`) then row. `create_with_image`: upload directly to store.
- Rust: `storage` module `put(bytes, ext) -> id`, `open(id)`, `delete(id)`, ensure dirs; atomic write (`tmp` + `rename`); path-traversal guard on `id` (hex+ext only). Serve with `tower_http::services::ServeDir` on `public/`. Validation on upload as §3.7.

---

## 7. Gallery / misc behaviours to carry over

- `Aspects::Errors::{Problem,Finesse,Detailer}`: translate validation/unique-constraint failures to RFC 9457 `application/problem+json` shapes (`rfc-api-problem`); HTTP spec doc covers shape.
- `Devices::Importer` (CSV bulk): headers map `Label->label, Model Name->model_name, Playlist Name->playlist_name, MAC Address->mac_address, API Key->api_key, Refresh Rate->refresh_rate, Image Timeout->image_timeout, Firmware Update->firmware_update, Display Compatibility->device_compatibility, Display Profile->display_profile, Command->command, Touch Bar->touch_bar, Sleep Start At->sleep_start_at, Sleep Stop At->sleep_stop_at`; rows compacted (blank cells dropped); validated by bulk contract; per row: resolve model by name (error "Unable to find model by name: ..."), playlist by name optional, `Devices::Creator`; result `{devices:[...], errors:[...]}` -> Failure when any error. Rust: `csv` crate.
- Password encryption (`password_encryptor.rb`, bcrypt) and users aspects belong to the auth spec.

---

## 8. Recommended crates (summary)

`tokio`, `axum`, `reqwest` (rustls, gzip/brotli), `chromiumoxide` (or `headless_chrome`), `liquid` + `liquid-lib`, `ammonia` (+ `lightningcss`/`cssparser` for style filtering), `image`, `png`, hand-rolled BMP3 writer, `croner`, `chrono` + `chrono-tz`, `serde`/`serde_json`/`serde_yaml` (or `serde_norway`), `zip` (read with size caps), `csv`, `quick-xml` (+ custom Nori-style mapper), `icalendar` or `ical`, `pulldown-cmark`, `qrcode`, `md-5`, `infer`/`mime`, `rand`, `tracing`, `url`, `tokio-util`/`tower-http` (ServeDir). DB crate per DB spec (`sqlx` sqlite or `rusqlite`).

## 9. Known quirks / decisions to make explicitly

1. Playlist item schedule fields are inert in rotation (§2). Decide whether to implement or keep inert.
2. Device-targeted extension screens collide on `(name, model_id)` (§4.4).
3. Firmware sync crashes in Ruby when the remote model is unknown locally (§5.2) — skip in Rust.
4. Server-sensor rows re-inserted every minute (§5.4) — fix with unique index.
5. `-crop` without `+repage` shrinks the image when offsets non-zero (§3.4).
6. `Model#css_classes` computes `size`/`density` but never emits them; output = `screen screen--<name> screen--<bit_depth>bit screen--landscape|portrait` (portrait if rotation != 0).
7. Rendering requires outbound access to `trmnl.com` for CSS/JS unless vendored.
8. Cron `*/N` semantics are calendar-aligned, not "since start_at".
9. Creator-rendered interrupt screens (welcome/sleep/identify) are cached by `(device, model, kind)` and never re-rendered; they are deleted only for `error`/`welcome` on device delete.
10. Byte-exact ImageMagick parity is not achievable in pure Rust; gate by visual-diff tests or the `imagemagick` feature.
