FROM rust:1-bookworm AS build
WORKDIR /src
COPY . .
RUN cargo build --release && cp target/release/trmnl-byos /trmnl-byos
# Cache the TRMNL framework css/js so renders need no network (fonts are synced at runtime into /app/public/fonts).
RUN mkdir -p /vendor && sh tools/fetch_vendor.sh /vendor /app/public/fonts

FROM debian:bookworm-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends chromium ca-certificates curl fonts-liberation tini \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --create-home --uid 10001 app
WORKDIR /app
COPY --from=build /trmnl-byos /usr/local/bin/trmnl-byos
COPY --chown=app static ./static
COPY --from=build --chown=app /vendor ./public/vendor
RUN mkdir -p data public/uploads public/fonts && chown -R app data public
ENV ASSETS_ROOT=/app/static \
    PUBLIC_ROOT=/app/public \
    DATABASE_URL="sqlite:///app/data/terminus.db?mode=rwc" \
    CHROME_BIN=/usr/bin/chromium \
    PORT=2300
USER app
VOLUME ["/app/data", "/app/public/uploads"]
EXPOSE 2300
HEALTHCHECK --interval=30s --timeout=5s CMD ["sh", "-c", "curl -fsS http://127.0.0.1:${PORT}/up >/dev/null || exit 1"]
ENTRYPOINT ["tini", "--"]
CMD ["trmnl-byos"]
