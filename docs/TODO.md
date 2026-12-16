# TODO (foundation leftovers)

- Seed firmware: needs downloaded `.bin` files; implement in the `sync_firmware` job using `db::FIRMWARE` (embedded snapshot) as an offline fallback list.
- Rate limiting / UA blocklist layers (docs/spec/api.md §0.2.3).
- `Extension::to_cron`: verify against Ruby `Croner` output (`terminus-ruby/app/aspects/...`) for week intervals and `last_day_of_month`.
- Optional: expression index on `screen(json_extract(image_data,'$.id'))`.
- Eager-loading helpers (`with_associations`) are per-model methods only; add as handlers need them.
