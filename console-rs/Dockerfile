# Build from the repository root with -f console-rs/Dockerfile.
ARG NODE_IMAGE=node:24-bookworm-slim
ARG RUST_IMAGE=rust:1-bookworm
ARG RUNTIME_IMAGE=debian:bookworm-slim

FROM ${NODE_IMAGE} AS ui
WORKDIR /ui
COPY console-rs/ui/package.json console-rs/ui/package-lock.json ./
ARG NPM_REGISTRY=https://registry.npmjs.org
RUN npm ci --no-audit --no-fund --registry="$NPM_REGISTRY"
COPY console-rs/ui/tsconfig.json console-rs/ui/vite.config.ts console-rs/ui/index.html ./
COPY console-rs/ui/src ./src
COPY console-rs/ui/public ./public
ARG VITE_WECHAT_URL=
RUN npm run build

FROM ${RUST_IMAGE} AS server
WORKDIR /server
COPY console-rs/Cargo.toml console-rs/Cargo.lock ./
COPY console-rs/src ./src
ARG CARGO_REGISTRY=
RUN set -eu; \
    if [ -n "$CARGO_REGISTRY" ]; then \
      mkdir -p .cargo; \
      printf '[source.crates-io]\nreplace-with = "mirror"\n[source.mirror]\nregistry = "%s"\n' "$CARGO_REGISTRY" > .cargo/config.toml; \
    fi; \
    cargo build --release --locked

FROM ${RUNTIME_IMAGE} AS runtime
WORKDIR /app
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates fonts-noto-cjk tesseract-ocr tesseract-ocr-chi-sim \
    && mkdir -p /app/fonts && ln -s /usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc /app/fonts/NotoSansCJK-Regular.ttc \
    && rm -rf /var/lib/apt/lists/*
COPY --from=server /server/target/release/wechat-console ./wechat-console
COPY --from=ui /ui/build ./public
ENV BIND=0.0.0.0:8079 PUBLIC_DIR=/app/public WORKSPACE_DATA=/data RUNTIME_DIR=/runtime
EXPOSE 8079
ENTRYPOINT ["/app/wechat-console"]
