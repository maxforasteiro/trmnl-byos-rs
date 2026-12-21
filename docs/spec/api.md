# JSON / HTTP API Spec (from terminus-ruby)

Source: `config/routes.rb`, `app/actions/api/**`, `app/schemas`, `app/contracts`, `app/serializers`, `app/aspects/{devices,firmware,screens}`, `app/structs`, `app/providers/rack_attack.rb`, `doc/api.adoc`. Values below are exact unless marked **(unverified)**.

## 0. Conventions

- All API routes are under `/api`. Responses are JSON (`Content-Type: application/json; charset=utf-8`). Problem responses use `application/problem+json`.
- Request bodies are JSON (`Content-Type: application/json`); params are string-coerced Dry::Schema `Params` (so form/query strings like `"1"`, `"true"` also coerce: ints, floats, bool `true/false/1/0/"on"/"off"/"t"/"f"/"yes"/"no"` **(unverified exact set)**).
- Key order in JSON output matters for byte-compat; orders are given below.
- Timestamps in server API serializers: `YYYY-MM-DDTHH:MM:SS±HH:MM` (strftime `%Y-%m-%dT%H:%M:%S%:z`, **local-time offset of the server**, no fractional secs). TIME columns (`sleep_start_at`, `sleep_stop_at`) serialize as `"HH:MM:SS"`. `null` stays `null`.
- CSRF is disabled for all API actions.

### 0.1 Problem Details (error format)
RFC-7807 payload (`rfc-api-problem` 0.2.0). Serialization = ordered hash `{type, title, status, detail, instance, ...extensions}` with **nil values omitted**.
- `type` default `"about:blank"`; `title` default = standard reason phrase of status (e.g. 404 "Not Found", 422 "Unprocessable Content", 409 "Conflict"); `status` integer.
- HTTP status = `status`; header `Content-Type: application/problem+json`.
- Generic not-found (`problem[status: :not_found]`): `{"type":"about:blank","title":"Not Found","status":404}` (no detail/instance).
- Validation failures: `{"type":"/problem_details#<x>_payload","title":"Unprocessable Content","status":422,"detail":"Validation failed.","instance":"/api/<collection>","errors":{...}}` — `errors` is the Dry validation error hash (keys nested by param path, values arrays of messages e.g. `"is missing"`, `"must be filled"`, `"must be an integer"`).
- Global DB-error handlers (any API action):
  | Cause | status | type | detail |
  |---|---|---|---|
  | unique violation | 409 | `/problem_details#duplicate_value` | `"<Key> must be unique. Please use a value other than \"<value>\"."` (key capitalized) |
  | enum/type schema error | 422 | `/problem_details#invalid_enum` | `Invalid value for <key>: "<v>". Use: <a>, or <b>.` |
  | foreign key violation | 422 | `/problem_details#invalid_foreign_key` | ``Invalid `<key>` value: <v>. Does not exist.`` |
  | numeric out of range | 422 | `/problem_details#invalid_numeric` | `<Pg message capitalized>. Use a smaller value.` |
  `instance` = request path. In Rust: map SQLite UNIQUE/FK/range errors to these with equivalent messages.
- `GET /problem_details` (UI HTML page, not JSON) documents the types.

### 0.2 Auth classes
1. **Device endpoints** (`/api/setup`, `/api/display`, `/api/log`): no session auth. Identified by HTTP headers (`ID` = MAC, `Access-Token` = api_key). No CSRF.
2. **Server (management) endpoints** (`/api/devices|extensions|firmware|models|playlists|screens` …): Rodauth JWT. Header `Authorization: <access_token>` (doc shows raw token; Rodauth JWT also accepts `Bearer <token>` **(unverified)**). Missing/invalid → Rodauth json response: HTTP 401 `{"error":"Please login to continue"}` **(unverified exact)**. Tokens:
   - `POST /login` JSON `{"login":"<email>","password":"<pw>"}` → 200 `{"access_token":"…","refresh_token":"<id>_<acct>_<key>","success":"You have been logged in."}` (access token also in `Authorization` response header). HS256 JWT signed with `APP_SECRET`; expiry = `API_ACCESS_TOKEN_PERIOD` (default 1800 s) if session expiration enabled, else 100 years (3155760000 s). Account must be verified (status VERIFIED) else logout + redirect to /login.
   - `POST /api/jwt` header `Authorization: <access_token>`, body `{"refresh_token":"…"}` → `{"refresh_token":"…","access_token":"…"}`. Refresh token valid 14 days. Table `user_jwt_refresh_key`.
   - Rust: any equivalent (HS256 JWT + refresh tokens) is acceptable if the above request/response shapes match.
3. Rate limiting / blocklist (Rack::Attack; cache = Redis `KEYVALUE_URL`; in Rust use in-memory/SQLite counters), applies to ALL routes:
   - Safelist (skips all rules): client IP in `10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`, `127.0.0.1`, `::1`, plus comma-separated `RACK_ATTACK_ALLOWED_SUBNETS`.
   - Blocklist: blank/missing `User-Agent` → blocked (Rack::Attack default 403 `Forbidden\n`).
   - Throttle `ip`: 300 req / 300 s per IP.
   - Throttle `login`: 5 / 60 s per lowercased whitespace-stripped `login` param for `POST /login`.
   - Throttle `api_setup`: 10 / 180 s per IP for path `/api/setup`.
   - Throttled response: **503**, no headers, body `Server Error`.
4. Middleware order: Rack::Attack → design preview middleware (`/preview/:id`) → Rack::Static (`/.well-known/security.txt`, `/fonts`, `/robots.txt`, `/uploads` from `public/`) → Rack::Deflater (gzip) → Rodauth.

## 1. Device-facing endpoints

### 1.1 `GET /api/setup`
Auto-provision a device.
- Headers parsed via **Firmware header schema** (§1.5). `ID` (MAC) and `Model`, `FW-Version` used. On header validation failure → **422** problem: `type:"/problem_details#device_setup"`, `detail:"Invalid headers."`, `instance:"/api/setup"`, `errors:{<HTTP_HEADER_NAME>:[msg]}` (keys are Rack env names like `HTTP_ID`).
- Model name mapping: `Model` header → DB model name via map `og→og_plus, og_gen2→og_plus, og_4clr→og_bwry, paper_s3→m5_paper_s3, reterminal_e1001→seeed_e1001, reterminal_e1002→seeed_e1002, reterminal_e1003→seeed_e1003, seeed_esp32c3→seeed_e1001, seeed_esp32s3→seeed_e1002, x→v2, xiao_epaper_display→og_plus, xteink_x4→xteink_x4`; unknown/missing → `byod_custom`. `model_id` = id of DB model with that name (nil if absent).
- Logic (`Devices::Creator`):
  1. Find device by `mac_address` (header `ID`; if absent, a random MAC is generated: locally-administered `02:xx:xx:xx:xx:xx` style **(MACAddressBuilder, unverified)**).
  2. If found: if `firmware_reset` true → set it false and return device with real api_key; else return device with `api_key` redacted to `""`.
  3. If not found: create with defaults `api_key`=30 random alphanumeric, `firmware_update:true`, `image_timeout:0`, `label:"Device <5 alnum>"`, `refresh_rate:900`, `screen_duration:0`, `command:"screen_forward"`, `setup_at:now`, `mac_address`, `model_id`, `firmware_version` (from header). NOT NULL / FK errors → Failure string → **404** problem (`type:"/problem_details#device_setup"`, `detail:<error>`, `instance:"/api/setup"`). Then render the "welcome" interrupt screen (creator, one per device+model+kind), then create playlist `{name:"device_<id>", label:<device label>}` with one item (that screen) and set `device.playlist_id`.
- 200 response (key order): `{"api_key":"<30 chars or \"\">","image_url":"<API_URI>/assets/setup.bmp","message":"Welcome to Terminus!","status":200}`.
  (Class default for an unregistered device is `message:"Device not registered.", status:404` but is never emitted by this action.)
- Throttle: 10/180 s per IP (see 0.2).

### 1.2 `GET /api/display`
Heart of the device loop. Headers (all optional; schema §1.5) – each request also updates the device.
1. Parse/validate headers (§1.5). On validation failure or unknown `Access-Token` → **404** problem `{type:"/problem_details#api_key", title:"Not Found", status:404, detail:"Invalid API key.", instance:"/api/display"}`.
2. **Sync** (`Devices::Synchronizer`): `UPDATE device SET <device_attributes>, synced_at=now WHERE api_key = <Access-Token>` where device_attributes = non-nil of: `battery_charge` (from `Percent-Charged`), `battery_voltage`, `charging` (`USB-Connected`), `firmware_profile` (`Temperature-Profile`), `firmware_version` (string), `height`, `image_cached`, `panel_revision`, `wake_duration` (`Wake-Time`), `wake_reason` (`Update-Source`), `width`, `wifi_band`, `wifi_signal` (`RSSI`). (Other headers — battery_capacity/count/current/health, gauge_*, sensors, refresh_rate, model, special function — are parsed but NOT persisted by this path; sensors are parsed into records but unused here.) No match → the 404 above.
3. `event = Special-Function header || Update-Source header` (may be nil).
4. **Interrupter** (`Screens::Interrupter.call(device, event:)`) decides screen:
   - `buttons = ["button","EXT0"]`: if event in buttons → run `device.command` as command (below).
   - elsif event ∈ command keys {guest, identify, pause, screen_backward, screen_first, screen_forward, screen_last, screen_refresh, screen_wipe, sleep} ∪ functions {restart_playlist, rewind, send_to_me, guest_mode} → run event as command.
   - else `sleep_pause_or_forward`.
   - Command execution first `UPDATE device SET commanded_at=now`, reload, then:
     - `guest`: if `screen_duration_until(now) > 0` render guest screen (upsert screen kind `guest`, set `device.screen_id`) else advance forward.
     - `identify`: create identify screen (find-or-create per device/model/kind).
     - `pause`: if `paused?` (command=="pause" && paused_at set) → `paused_at=nil`, advance forward; else `paused_at=now`, position `:none` (current screen).
     - `screen_first`/`restart_playlist`: first item; `screen_forward`: next; `screen_backward`/`rewind`: previous; `screen_last`: last.
     - `screen_refresh`: step playlist backward, enqueue extension screen re-render job if current screen belongs to an extension, upsert "refresh" screen.
     - `screen_wipe`: set `device.command="screen_forward"`, return fake screen `screen_wiper.png`.
     - `sleep`: same as sleep_pause_or_forward.
     - unknown (e.g. `send_to_me`, `guest_mode`): Failure → error screen with message `Invalid command: <command>.` **(unverified i18n text)**.
   - `sleep_pause_or_forward`: if `asleep?` → render sleep screen; elsif `guested?` or `paused?` → position `:none` (keep current); else advance forward.
   - Device predicates: `sleepable? = command=="sleep" && screen_duration_until(now)>0`; `sleeping? =` sleep_start_at & sleep_stop_at both set and time-of-day now within window (if stop<start the window wraps midnight: `now>=start || now<=stop`); `asleep? = sleepable? || sleeping?`; `guested? = command=="guest" && screen_duration_until>0`; `screen_duration_until(at) = max(0, commanded_at.to_i + screen_duration.to_i − at.to_i)`.
   - **Positioner** (playlist advancing): device's `playlist_id` → playlist; if missing → Failure. direction `:none` → `device.screen` or Failure "missing screen". If playlist `mode=="manual"` → returns `playlist.current_item` (no advance). Else (automatic) next/previous item by `position` relative to `playlist.current_item_position` (default 1 when no current item), wrapping **(unverified: repository `subsequent/previous/first/last` wrap-around)**; writes `playlist.current_item_id`, sets `device.screen_id = item.screen.id`. Empty playlist → Failure "empty playlist" message.
5. On Success(screen): response fields `filename = screen.image_name_with_timestamp` (original filename sans extension + `-<updated_at epoch secs>`, e.g. `welcome_3-1787592144`), `image_url = screen.image_uri(host: API_URI)` (shrine FileSystem url: `<API_URI>/uploads/<32-hex>.<ext>`), `action = event` (may be null).
6. On Failure(message): generate "error" screen (message rendered; screen per device/model kind `error`, upserted) and respond with `filename = screen.image_name` (no timestamp, e.g. `error_3.png`), `image_url`, no `action` (null).
7. Firmware block (`add_firmware`): look up firmware for `device.model_id` (first firmware row linked via firmware_model; version unspecified). If found: `firmware_url = firmware.attachment_uri(host: API_URI)` (`<API_URI>/uploads/<id>.bin`), `update_firmware = device.firmware_update && (device.firmware_version != firmware.version)`. If none: omit both (defaults null/false).
8. Device attributes (reloaded after interrupt): `image_url_timeout = image_timeout`, `maximum_compatibility = display_compatibility`, `refresh_rate = refresh_rate_until_wake`, `temperature_profile = display_profile`, `touchbar_mode = touch_bar`, `firmware_version = device.firmware_version` (overrides firmware block's), `reset_firmware = firmware_reset`.
   - `refresh_rate_until_wake(now)`: if sleeping window → `max(1, (sleep_stop_at − time_of_day_now) mod 86400 secs, rounded)`; elif sleepable → `screen_duration_until(now)`; elif `command=="screen_refresh" && 0 <= now−commanded_at < 20` → **20** (FAST_REFRESH); else `device.refresh_rate`.
9. 200 response: `TRMNL::API::Models::Display#to_json`, **exact key order and defaults**:
```json
{"filename":null,"image_url":null,"image_url_timeout":0,"refresh_rate":300,"firmware_version":null,"firmware_url":null,"update_firmware":false,"reset_firmware":false,"maximum_compatibility":false,"temperature_profile":"default","touchbar_mode":"tap","action":null,"playlist_image_names":null}
```
   (defaults shown; actual values per steps above; `playlist_image_names` always null.) The doc example's `special_function` is outdated; code emits `action`.
- Side effects summary: device row update (§2), `commanded_at`, `paused_at`, `screen_id`, playlist `current_item_id`, `command` (wipe), possible screen creation + image render.

### 1.3 `POST /api/log`
- Auth: header `Access-Token` must equal a device `api_key` (`ID` optional/ignored). Unknown → **404** problem `type:"/problem_details#device_id"`, `detail:"Invalid device ID."` **(unverified text)**, `instance:"/api/log"`.
- Body JSON `{ "logs": [ {…} ] }` — `logs` non-empty array of objects, each:
  `battery_voltage` float*, `created_at` int (epoch secs)*, `firmware_version` string*, `free_heap_size` int*, `id` int*, `level` string optional matching `/\A(debug|info|warn|error|fatal|any)\Z/`, `max_alloc_size` int*, `message` string*, `refresh_rate` int*, `retry` int optional, `sleep_duration` int*, `source_line` int*, `source_path` string*, `special_function` string*, `wake_reason` string*, `wifi_signal` int*, `wifi_status` string* (*required & non-empty).
- Invalid → **422** problem `type:"/problem_details#log_payload"`, `detail:"Invalid payload."` **(unverified text)**, `instance:"/api/log"`, `errors:{...}`. (Device lookup happens BEFORE validation.)
- Success: for each item insert a `device_log` row with `device_id`, keys renamed `id→external_id`, `special_function→command`, `created_at = Time.at(epoch)`; **204 No Content**, empty body.

### 1.4 Other device-visible paths
- `GET /assets/setup.bmp` – static asset (setup image) referenced by setup response.
- `GET /uploads/<id>.<ext>` – screen PNG/BMP and firmware `.bin` files, served from `public/uploads` (cache dir `public/uploads/cache` is also reachable). No auth. Upload id format: 32 hex chars + extension (Shrine) **(unverified)**.
- `GET /up` – health: 200 HTML (green) or 503 (red) if any exception.
- `GET /preview/:id` – design preview middleware (UI area, see UI spec).
- There is no dedicated firmware download endpoint; `firmware_url` points into `/uploads`.

### 1.5 Firmware header schema (Rack env names → fields)
All optional; coerced; invalid → validation error keyed by the env name (`HTTP_<UPPER_SNAKE>`; hyphens → underscores).
| Header | Field | Type/rule |
|---|---|---|
| Access-Token | api_key | string (nullable) |
| Battery-Capacity | battery_capacity | string |
| Battery-Charging | battery_charging | int |
| Battery-Count | battery_count | int |
| Battery-Current | battery_current | int |
| Battery-Health | battery_health | int |
| Battery-Temp | battery_temperature | float |
| Battery-Voltage | battery_voltage | float |
| FW-Version | firmware_version | `^\d+\.\d+\.\d+$` |
| Gauge-Capacity | gauge_capacity | string |
| Gauge-Health | gauge_health | int |
| Gauge-SOC | gauge_state_of_charge | int |
| Height / Width | height / width | int |
| ID | mac_address | `^[0-9A-F]{2}(:[0-9A-F]{2}){5}$` (uppercase only) |
| Image-Cached | image_cached | bool |
| Model | model_name | string (mapped §1.1) |
| Panel-Rev | panel_revision | string |
| Percent-Charged | battery_charge | float |
| Refresh-Rate | refresh_rate | int |
| RSSI | wifi_signal | int |
| Sensors | sensors | string, nullable |
| Special-Function | action | string |
| Temperature-Profile | firmware_profile | bool |
| Update-Source | wake_reason | string |
| USB-Connected | charging | bool |
| Wake-Time | wake_duration | int |
| WiFi-Band | wifi_band | float |
- `Sensors` header format: lines separated by `,`; attributes by `;`; pairs `k=v` (e.g. `make=X;model=Y;kind=temperature;value=21.5;unit=C;created_at=1742022124,…`). Only parsed when it contains `=`; each record gets `source:"device"`, `created_at` converted from epoch. Not persisted in `/api/display` or `/api/setup` (a separate background Sensors::Synchronizer reads server sensors file; out of API scope).

## 2. Device table defaults relevant to API
`display_compatibility false`, `display_profile "default"`, `firmware_profile false`, `touch_bar "tap"`, `charging false`, `image_cached false`, `wifi_band 0.0`, `battery_charge 0.0`, `firmware_reset false`, `refresh_rate 900` (creator default), `command` default `"screen_forward"` (migration 20261123093706), `sleep_start_at`/`sleep_stop_at` TIME nullable.
Battery % (UI only) = `battery_charge` if >0 else from voltage: `raw=round((v-3)/0.012,2)`; ≥88→100, ≥85→95, ≥83→90, ≥10→raw, ≤0→0, else 1. WiFi % from RSSI buckets: 0→0, ≤-91→10, -90..-81→20, -80..-71→30, -70..-67→40, -66..-62→50, -61..-57→60, -56..-52→70, -51..-47→80, -46..-40→90, else 100.

## 3. Server (management) API — all require JWT (§0.2.2)
Wrapper: success = `{"data": <object|array>}`. Not found (GET) → **200?** NO: `show` writes the problem JSON body via `response.body=` without setting status → **status 200 with problem body** `{"type":"about:blank","title":"Not Found","status":404}` (quirk of show actions for devices/extensions/exchanges/firmware/models/playlists/screens; delete/patch use `with_details` → real 404). For a Rust port keep real 404 + same body unless byte-compat with the quirk is required; **recommended: replicate real 404** (flag as deviation).
Routes (all `/api` prefix): `GET /X`, `GET /X/:id`, `POST /X`, `PATCH /X/:id`, `DELETE /X/:id` for X in `devices, extensions, firmware, models, playlists, screens`; plus `GET|POST /extensions/:extension_id/exchanges`, `GET|PATCH|DELETE /extensions/:extension_id/exchanges/:id` (exact exchange routes: `/api/extensions/:extension_id/exchanges[/:id]`). `POST` returns 200 (not 201). `DELETE` returns 200 with the deleted record in `data`. Request bodies are wrapped under a singular root key (`device`, `extension`, `firmware`+`model_ids`, `model`, `playlist`, `screen`, `exchange`).

### 3.1 Devices
Serializer keys (order): `id, model_id, playlist_id, screen_id, label, mac_address, api_key, firmware_profile, firmware_update, firmware_reset, firmware_version, wifi_band, wifi_signal, battery_charge, battery_voltage, charging, refresh_rate, image_cached, image_timeout, wake_reason, wake_duration, display_compatibility, panel_revision, display_profile, command, screen_duration, touch_bar, sleep_start_at, sleep_stop_at, commanded_at, paused_at, synced_at, setup_at, created_at, updated_at`, then appended `width, height` (from the device's **model**, not device row).
- `GET /api/devices` → `{"data":[…]}` (all, repository order).
- `POST /api/devices` body `{"device":{…}}`. Schema (`Devices::Upsert`): `model_id` int **required**; `playlist_id` int|null **required key**; optional `screen_id` int|null, `label` string, `mac_address` (MAC regex), `api_key` string, `refresh_rate` int >0, `image_cached` bool|null, `image_timeout` int ≥0, `panel_revision` string, `display_compatibility` bool, `display_profile` string, `firmware_update` bool, `firmware_reset` bool, `firmware_profile` bool, `firmware_version` `\d+.\d+.\d+`, `charging` bool|null, `battery_charge` float ≥0, `battery_voltage` float, `wifi_band` float ≥0, `wifi_signal` int, `command` string, `screen_duration` int ≥0, `touch_bar` string, `wake_duration` int|null ≥0, `wake_reason` string, `sleep_start_at` string|null, `sleep_stop_at` string|null, `synced_at` string|null. After coercion: if the device hash present, missing `charging, display_compatibility, firmware_profile, firmware_update, image_cached` default to `false`. Rules: `screen_id` non-null only if `command=="guest"` (error "must only be used with the guest command"); `sleep_start_at` given without stop → stop error "must have corresponding stop time" (on start key), start nil with stop → "must be filled"; symmetric for `sleep_stop_at` ("must have corresponding start time"). Errors nest under `device`.
  Behavior: `Devices::Creator.call(**device)` — same as setup: if MAC exists returns existing device (api_key redacted to `""` unless `firmware_reset`); else create with Defaulter defaults merged with provided attrs, welcome screen, playlist (uses provided `playlist_id` if that playlist exists, else creates `device_<id>` playlist). Success 200 `{"data":{…}}`. Failure string (NOT NULL/FK) → **404** problem `type:"/problem_details#device_payload"`, `detail:<error e.g. 'Key (model_id)=(666) is not present in table "model".'>`, `instance:"/api/devices"`. Validation → 422 `type:"/problem_details#device_payload"`, `detail:"Validation failed."`, `instance:"/api/devices"`, `errors:{"device":{...}}`; missing body root: `errors:{"device":["must be filled"]}`.
- `GET /api/devices/:id`; `PATCH /api/devices/:id` body `{"device":{subset}}` using `Devices::Patch` schema (same fields; `model_id/playlist_id/screen_id` plain filled ints; no defaults-to-false). Same sleep/guest rules. **Playlist override (larapaper #132, Rust addition):** a PATCH whose `command` is `guest` also sets `commanded_at=now`, so with `screen_duration` (seconds) and optional `screen_id` the device keeps showing that screen (`guested?`, playlist not advanced) until the duration elapses, then resumes the playlist. Updater: find device (missing → 404 problem generic), if not both current and new command are `"pause"` then set `paused_at=NULL`; update; return reloaded. Validation → 422 as above (`instance:"/api/devices"`). Missing id param int check: `id` required int.
- `DELETE /api/devices/:id`: deletes the device's screens with `kind` in `error, welcome` then the device; 200 `{"data":{device}}`; missing → 404 problem.

### 3.2 Models
Keys: `default_palette_id, id, name, label, description, kind, mime_type, colors, bit_depth, rotation, offset_x, offset_y, scale_factor, css, width, height, created_at, updated_at`.
- `POST` body `{"model":{name* string, label* string, default_palette_id int|null, description string|null, mime_type, bit_depth int, colors int, scale_factor float, rotation int, offset_x int, offset_y int, css object|null, width int, height int}}`; 422 `type:"/problem_details#model_payload"`, `instance:"/api/models"`. Create via repository (DB defaults for omitted; `kind` is DB column default **(check schema)**).
- `PATCH /:id` body `{"model":{…same, all optional}}`, `id` int required. Update; nonexistent id handled by DB layer (unverified; likely `data:null`/500 – implement as 404 problem).
- `GET`, `GET /:id`, `DELETE /:id` (200 `{"data":model}`; missing 404).

### 3.3 Screens
Keys: `id, model_id, label, name, created_at, updated_at`; plus, if the screen has an image: `filename, mime_type, bit_depth, width, height, size` (from image metadata, that order) then `uri` (= image URL **path-style** as returned by shrine `url` without host: `/uploads/<id>.png`).
- `POST` body `{"screen":{playlist_id? int, model_id* int, label* string, name* string, mode? string, content? string, uri? string, preprocessed? bool}}`. If a screen with same `(model_id,name)` exists → 422 problem `type:"/problem_details#screen_payload"`, `detail:"Screen exists with name (\"x\") and model ID (1)."`, `instance:"/api/screens"`. Upserter dispatch: has `content` → render HTML to image via headless Chromium (`mode` etc.); `uri`+`preprocessed:true` → fetch image and store as-is (converted to PNG); `uri` only → fetch image and convert to model's format; none of these → Failure `Invalid attributes for screen upsert: {...}.` (422, same type). On success if `playlist_id` given → append playlist item (`create_with_position`). 200 `{"data":screen}`.
- `PATCH /:id` body `{"screen":{model_id?, label?, name?, mode?, content?, uri?, preprocessed?}}`; merges existing `model_id,name,label` with given and re-upserts; missing id → 422 detail `Unable to find screen: <id>.`.
- `GET`, `GET /:id`, `DELETE /:id` (200 `data`, missing 404).

### 3.4 Playlists
Keys: `id, name, label, current_item_id, mode, created_at, updated_at, items:[{id,screen_id,position,created_at,updated_at}]`.
- `POST` `{"playlist":{name*, label*, mode? string, items?:[{screen_id*}]}}` → create with items (positions assigned in order from 1 **(unverified)**) → 200 `data`. 422 `type:"/problem_details#playlist_payload"`, `instance:"/api/playlists"`.
- `PATCH /:id` `{"playlist":{current_item_id? int, name*, label*, mode?, items?:[…]}}` (name & label required!) → `update_with_items`; returns playlist with items. 
- `GET` (all with items), `GET /:id`, `DELETE /:id` (200 `data` incl. items; missing 404). Modes: `automatic` | `manual`.

### 3.5 Firmware
Keys: `id, version, created_at, updated_at, file_name ("<version>.bin")`, then (if attachment) `mime_type, size, uri` (path form `/uploads/<id>.bin`), then `model_ids:[int]` (models linked).
- `POST /api/firmware` body `{"firmware":{"version":"1.2.3","uri":"https://…"},"model_ids":[1,…]}`: `version` `\d+.\d+.\d+` required, `uri` string required, `model_ids` non-empty int array. Creates row + links, downloads `uri` (HTTP GET; failure → 422 `type:"/problem_details#firmware_payload"`, `detail:"Invalid URI: <uri>."`, `instance:"/api/firmware"`), stores as `<version>.bin`, returns `data`. Validation 422 same type with `errors`.
- `PATCH /:id` body `{"firmware":{version?,uri?},"model_ids":[…]}` (model_ids required non-empty); updates version & links; if `uri` present re-download and replace attachment.
- `GET`, `GET /:id`, `DELETE /:id` (deletes row; 200 data; missing 404).

### 3.6 Extensions
Keys: `id, label, name, description, kind, mode, tags, static_body, fields, template, data, interval, unit, days, last_day_of_month, start_at, created_at, updated_at, model_ids, device_ids`.
- `POST` `{"extension":{name*, label*, description?|null, mode?, kind?, tags? [string], static_body? object|null, template? string|null, fields? [object], data? object|null, interval? int, unit? string, days? [string], last_day_of_month? bool, start_at? date-time},"model_ids":[int],"device_ids":[int]}`. Rule on `interval/unit` (cron): valid combos: no interval/unit, or interval alone, `unit=="none"`, minute 0..59, hour 0..23, day 1..31, week 0..6, month 1..12, else error `invalid schedule for <unit> <interval>.` on `extension.interval`. Creates, associates models/devices, upserts scheduled job. 422 `type:"/problem_details#extension_payload"`, `instance:"/api/extensions"`. NOTE: error `errors` structure from dry-validation `result.errors.to_h`.
- `PATCH /:id` `{"extension":{subset},"model_ids":[],"device_ids":[]}`; not found → 404 generic problem; validation 422 same type. Associations are replaced by given arrays (absent → empty!).
- `DELETE /:id` (also removes schedule). `GET`, `GET /:id`.

### 3.7 Extension exchanges (`/api/extensions/:extension_id/exchanges`)
Keys: `id, headers, verb, template, body, data, errors, refreshed_at, created_at, updated_at`.
- `POST` `{"exchange":{headers? object|null, verb? string, template* string, body? object|null}}`; creates then enqueues refresh job; 422 `type:"/problem_details#extension_exchange"`, `instance:"/api/extensions/<extension_id>/exchanges"`.
- `PATCH /:id` `{"exchange":{headers?, verb?, template?, body?}}`; not found (by extension_id+id) → 404 generic; enqueues refresh job; 422 `instance:"/api/extensions/<eid>/exchanges/<id>"`.
- `GET` list for the extension, `GET /:id` (not found → problem body), `DELETE /:id` (404 generic if missing).

## 4. Other notes
- `GET /up` health, `/sidekiq` (admin only; out of scope).
- Settings: `API_URI` (base for image/firmware/setup URLs), `API_ACCESS_TOKEN_PERIOD`, `APP_SECRET`, `RACK_ATTACK_ALLOWED_SUBNETS`, `KEYVALUE_URL`.
- Unverified/needs check by implementers: exact Rodauth 401 body; Shrine upload id format; repository wrap-around semantics of `subsequent/previous`; i18n strings for log not-found/invalid-payload/error screen messages (`config/i18n/en.yml`); MAC generator format.
