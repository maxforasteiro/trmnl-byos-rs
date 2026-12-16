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

Infra: `DATABASE_URL` (default `sqlite://terminus.db?mode=rwc`), `PORT` (2300) or `BIND`, `PUBLIC_ROOT` (`public`), `CHROME_URL`.
Terminus settings (same names/defaults as Ruby, see `docs/spec/data.md` §4): `ALLOWED_URIS`, `API_ACCESS_TOKEN_PERIOD`,
`APP_SECRET` (>= 64 chars; random per boot if unset, so sessions/JWTs die on restart), `API_URI`, `FERRUM_DEFAULT_TIMEOUT`,
`FERRUM_PROCESS_TIMEOUT`, `FONTS_ROOT`, `GIT_LATEST_SHA`, `GIT_TAG`, `FIRMWARE_SYNCHRONIZER`, `FONT_SYNCHRONIZER`,
`MODEL_SYNCHRONIZER`, `HTTP_TIMEOUT_{CONNECT,READ,WRITE}`, `RACK_ATTACK_ALLOWED_SUBNETS`, `SENSORS_PATH`,
`SESSION_INACTIVITY_LIMIT`, `SESSION_LIFETIME_LIMIT`, `SESSION_EXPIRATION_ENABLED`. `KEYVALUE_URL` is intentionally unused.

Logging: `RUST_LOG` (default `info,sqlx=warn`).
