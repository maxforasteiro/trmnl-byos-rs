# TODO (foundation leftovers)

- Rate limiting / UA blocklist layers (docs/spec/api.md §0.2.3).
- Optional: expression index on `screen(json_extract(image_data,'$.id'))`.
- Eager-loading helpers (`with_associations`) are per-model methods only; add as handlers need them.

# Web UI leftovers

- Gallery import uses a minimal transformer (settings.yml + `full.liquid`); Ruby's remote transformers handle more strategies/templates.
- Assets: rebuild `static/` with `assets/build.sh` (needs `npm ci` in `assets/`); `ASSETS_ROOT` overrides the static dir (default `<crate>/static`).
- `tools/gen_popovers.py` regenerates `templates/popovers/**` + `src/web/popovers_data.rs` from the Ruby ERB.
