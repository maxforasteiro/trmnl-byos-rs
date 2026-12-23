FROM rust:1-bookworm AS build
WORKDIR /src
COPY . .
RUN cargo build --release --bin trmnl-byos && cp target/release/trmnl-byos /trmnl-byos
# Cache the TRMNL framework css/js so renders need no network (fonts are synced at runtime into /app/public/fonts).
RUN mkdir -p /skel/vendor && sh tools/fetch_vendor.sh /skel/vendor /app/public/fonts \
 && mkdir -p /skel/data /skel/uploads /skel/fonts

# Distroless has no mkdir/chown: dirs are made here and copied with ownership. uid 10001 matches the old image,
# so existing named volumes keep working without chown.
FROM gcr.io/distroless/cc-debian12:nonroot
WORKDIR /app
COPY --from=build /trmnl-byos /usr/local/bin/trmnl-byos
COPY --chown=10001:10001 static ./static
COPY --from=build --chown=10001:10001 /skel/vendor ./public/vendor
COPY --from=build --chown=10001:10001 /skel/fonts ./public/fonts
COPY --from=build --chown=10001:10001 /skel/uploads ./public/uploads
COPY --from=build --chown=10001:10001 /skel/data ./data
ENV ASSETS_ROOT=/app/static \
    PUBLIC_ROOT=/app/public \
    DATABASE_URL="sqlite:///app/data/terminus.db?mode=rwc" \
    PORT=2300
USER 10001:10001
VOLUME ["/app/data", "/app/public/uploads"]
EXPOSE 2300
HEALTHCHECK --interval=30s --timeout=5s CMD ["/usr/local/bin/trmnl-byos","healthcheck"]
ENTRYPOINT ["/usr/local/bin/trmnl-byos"]
