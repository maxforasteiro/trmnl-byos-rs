# trmnl-byos-rs

Rust port of [Terminus](https://github.com/usetrmnl/terminus) (TRMNL BYOS server): axum + SQLite, no Redis.
Specs: `docs/spec/{api,data,web,jobs}.md`. Module ownership and conventions: `docs/ARCHITECTURE.md`.

## Run

```sh
cargo run                      # serves on 0.0.0.0:2300, DB ./terminus.db (created + migrated + seeded)
curl localhost:2300/up         # => OK
cargo test && cargo clippy --all-targets
```

On boot: migrate (`migrations/`), seed the embedded trmnl.com palettes/models snapshot (`data/*.json`, skipped when
`MODEL_SYNCHRONIZER=false`), start the job workers and the cron scheduler.

## Configuration (env)

Infra: `DATABASE_URL` (default `sqlite://terminus.db?mode=rwc`), `PORT` (2300) or `BIND`, `PUBLIC_ROOT` (`public`), `CHROME_URL`, `CHROME_SHARES_FS` (default false; keeps local `file://` asset links on instead of remote trmnl.com URLs with a remote `CHROME_URL`; only valid with the bundled `renderer` binary (or any renderer that opens the html as a `file://` page and mounts `PUBLIC_ROOT/vendor` and the fonts dir read-only at the same absolute paths); NOT with stock browserless, which renders posted html on about:blank where Chromium blocks `file://` subresources). `trmnl-byos healthcheck` GETs `/up` on the server's own address (`BIND`, else `PORT`, default 2300; wildcard hosts probe loopback; redirects count as failure) and exits 0/1 (for distroless images).
Terminus settings (same names/defaults as Ruby, see `docs/spec/data.md` §4): `ALLOWED_URIS`, `API_ACCESS_TOKEN_PERIOD`,
`APP_SECRET` (>= 64 chars; random per boot if unset, so sessions/JWTs die on restart), `API_URI`, `FERRUM_DEFAULT_TIMEOUT`,
`FERRUM_PROCESS_TIMEOUT`, `FONTS_ROOT`, `GIT_LATEST_SHA`, `GIT_TAG`, `FIRMWARE_SYNCHRONIZER`, `FONT_SYNCHRONIZER`,
`MODEL_SYNCHRONIZER`, `SEED_EXAMPLE_RECIPES` (built-in recipes at boot; `trmnl-byos seed-recipes`), `HTTP_TIMEOUT_{CONNECT,READ,WRITE}`, `RACK_ATTACK_ALLOWED_SUBNETS`, `SENSORS_PATH`,
`SESSION_INACTIVITY_LIMIT`, `SESSION_LIFETIME_LIMIT`, `SESSION_EXPIRATION_ENABLED`. `KEYVALUE_URL` is intentionally unused.

Logging: `RUST_LOG` (default `info,sqlx=warn`).
`CHROME_BIN` selects the local Chromium; `ASSETS_ROOT` the `static/` dir; `VENDOR_ROOT` the cache of trmnl.com `plugins.css/js`
(default `<PUBLIC_ROOT>/vendor`, auto-downloaded on first boot, pre-seeded by `tools/fetch_vendor.sh`).

## Docker

```sh
APP_SECRET=$(openssl rand -hex 40) docker compose up --build   # http://localhost:2300
```

Two images (see "Docker: split app + renderer" below). Font/model/firmware sync jobs and gallery import need internet.

## Docker: split app + renderer

- `Dockerfile` (app): distroless `cc-debian12`, no Chromium/shell/curl; ~115 MB on disk (arm64). Runs as uid 10001 (same as the old image, so
  existing volumes need no chown). `HEALTHCHECK` is `trmnl-byos healthcheck`. Use `init: true` (compose does) for zombie reaping.
- `Dockerfile.renderer`: Debian Chromium + the `renderer` binary on distroless `base-debian12`, shared libs copied from a build stage; ~666 MB on disk
  (arm64; the old single image was 839 MB). Runs as uid 65532, no shell. Env: `CHROME_BIN`, `RENDERER_PORT` (3000), `FERRUM_DEFAULT_TIMEOUT`,
  `RENDERER_CONCURRENCY`, `RENDERER_BLOCK_PRIVATE_HOSTS`. Chromium comes from Debian, not `chromedp/headless-shell`: its 148 build hung on the
  CLI `--screenshot` mode this server uses.
- The app talks to the renderer via `CHROME_URL=http://renderer:3000` with `CHROME_SHARES_FS=true`. HTML is opened as `file://`, so the renderer
  mounts the `vendor` and `fonts` named volumes read-only at the same paths (`/app/public/vendor`, `/app/public/fonts`). Both volumes are filled from
  the app image on first create (vendor) and by the app's font sync at runtime (fonts); the renderer can start before fonts exist (text falls back to
  system fonts until the first sync). To refresh the cached css/js after an image upgrade: `docker compose rm -sf terminus renderer && docker volume rm <project>_vendor && docker compose up -d` (both containers reference the volume; `data`/`uploads` are untouched).

### Renderer hardening (it is the security control; Chromium runs with `--no-sandbox`)

Compose puts the renderer alone on its own `render` network (shared only with the app), publishes no ports, drops all caps, sets
`no-new-privileges`, read-only root fs with a 256 MB `/tmp` tmpfs, `pids_limit`, `mem_limit: 1g`, `init: true`.
**Never give the renderer secrets or sensitive mounts**: no `APP_SECRET`, no `.env`, no `data`/`uploads` volumes. Compose alone cannot block LAN or
cloud-metadata egress: set `RENDERER_BLOCK_PRIVATE_HOSTS=true` (opt-in, best-effort) and, ideally, add a host firewall rule dropping traffic from the
renderer network's subnet to RFC1918, link-local (169.254.0.0/16) and other internal ranges (e.g. `DOCKER-USER` iptables chain).

### NAS migration

Volume names (`<project>_data`, `<project>_uploads`) are unchanged and uid 10001 is kept, so no chown is needed. Steps: back up the volumes, tag the
old image, ship source, `docker compose build && docker compose up -d` (new `vendor`/`fonts` volumes are created; fonts resync from the app, or copy
the old `public/fonts` contents in). Check `/up` on both services. The NAS is x86_64: the amd64 build must be verified there (only arm64 was tested).

## CLI

`trmnl-byos` serves. `trmnl-byos import <dir>` imports images with sidecar metadata (Ruby `Screens::Importer`; format in `src/render/importer.rs`).

## Feature matrix vs Ruby Terminus

| Area | Status |
|---|---|
| Device API (`/api/setup`, `/display`, `/log`, devices, screens, models, palettes, firmware, JWT login, extensions, playlists) | Ported, tested |
| Device commands (forward/backward/last/refresh/sleep/pause/wipe), sleep windows, firmware update/reset | Ported |
| Interrupt screens (welcome/sleep/identify/error/guest/refresh) | Ported (needs Chromium) |
| Web admin: devices, logs, playlists + items, screens/uploads, models, palettes, designs, firmware, users, extensions, gallery, exchanges, import/export, dashboard | Ported |
| Auth: login/register/logout, CSRF, session limits, per-login throttle | Ported |
| Render: HTML via Chromium, image convert (rotate/resize/dither/posterize, PNG/BMP3), upsert + delayed cleanup | Ported (Rust `image`, no ImageMagick) |
| Extensions: scheduled fetch, Liquid + trmnl filters (lenient), sanitizer, layout | Ported |
| Jobs: SQLite queue with retries + cron scheduler (no Redis) | Ported |
| Synchronizers: palettes, models, firmware, fonts, sensors | Ported |
| Rack::Attack: IP throttle, blank-UA block, `/api/setup` throttle | API ported (`api/guard.rs`); web parts missing |
| `Screens::Importer`, `Screens::Faux`, `screen_wiper.png` | Ported (own sidecar format) |
| Docker / compose / CI | Added |

## Known gaps / differences

- Remember-me cookie (`_remember`) is a no-op; common-password list is a small sample, not Rodauth's.
- `/up` returns plain `OK` (Ruby: green HTML page).
- Gallery import uses a minimal transformer (settings.yml + `full.liquid`); Ruby's remote transformers handle more.
- Liquid leniency is emulated by retrying on liquid-rs errors; under a `nil` parent only dotted paths (`a.b.c`) are neutralised, not `a[0].b`.
- Importer: Ruby's `metapath` format is not reproduced.
- Chromium is the headless CLI (`--screenshot`), not Ferrum; pixels can differ slightly. `plugins.css` fonts need the font sync job.
- Framework css/js (~19 MB) are fetched from trmnl.com, not committed; an offline first boot links the remote URLs.
- Dithering is not byte-identical to ImageMagick.
- Not verified: Docker image run on CI, long-running soak.

## Standalone renderer

`renderer` (second binary, `src/bin/renderer.rs`) serves the browserless-style protocol the app uses when `CHROME_URL` is set, driving a local Chrome/headless-shell. Point the app at it with `CHROME_URL=http://renderer:3000`.

- `POST /screenshot` — JSON `{"viewport":{"width","height"}, "html": "<...>" | "url": "https://..."}` (exactly one of html/url; other browserless fields are ignored). `200` + PNG, or an error status with a text body: `400 invalid request` (bad JSON, dimensions outside 1..=4096, non-http(s) or blocked url), `413` body over 5 MiB, `500 render failed`, `503 busy` (no render slot within 10s), `504 render timed out` (queue wait + render share one 55s deadline, under the app client's 60s). Error bodies are generic; details go to the server log. HTML is written to a temp dir and opened as `file://`, so vendor assets at the same absolute paths must be mounted read-only.
- `GET /up` — `ok`. `renderer healthcheck` GETs it on `127.0.0.1:$RENDERER_PORT` and exits 0/1 (no curl needed; redirects are not followed and only 2xx passes).
- Env: `CHROME_BIN` (Chrome path; probed if unset), `RENDERER_PORT` (3000), `FERRUM_DEFAULT_TIMEOUT` (60), `RENDERER_CONCURRENCY` (3), `RENDERER_BLOCK_PRIVATE_HOSTS` (false).

Security notes:
- `url` targets whose host is or resolves (all A/AAAA records, checked per request) to link-local (`169.254.0.0/16`, `fe80::/10`, i.e. cloud metadata) or unspecified addresses are always rejected. `RENDERER_BLOCK_PRIVATE_HOSTS=true` also rejects loopback, RFC1918, CGNAT (`100.64.0.0/10`) and unique-local (`fc00::/7`); the default keeps LAN targets working. Redirects and html subresources are NOT covered (Chromium resolves them itself): network-level isolation (compose networks/egress rules) is the real control.
- Chrome runs with `--no-sandbox` (containers usually lack user namespaces). Mitigate with container hardening: non-root, read-only rootfs, dropped capabilities, no-new-privileges, no published port.
- html is opened as `file://` so vendor assets work. The renderer container must never be given secrets or sensitive mounts; only the read-only vendor assets.
- On timeout or cancelled request Chrome's whole process group is killed.
