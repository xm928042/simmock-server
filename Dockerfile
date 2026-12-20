# SimMock Server 多阶段生产镜像（纯 Rust 后端 + Vue 3 SPA + PostgreSQL 16 运行底座）

# ---------- 阶段 1：前端构建 ----------
FROM node:22-alpine AS frontend-builder
WORKDIR /fe
COPY frontend/package.json frontend/package-lock.json* ./
RUN npm ci
COPY frontend/ ./
RUN npm run build

# ---------- 阶段 2：Rust 后端构建 ----------
FROM rust:1-bookworm AS backend-builder
WORKDIR /build/backend
RUN apt-get update && \
    apt-get install -y --no-install-recommends ca-certificates git pkg-config && \
    rm -rf /var/lib/apt/lists/*
ENV CARGO_NET_GIT_FETCH_WITH_CLI=true
COPY docs/ai-guide /build/docs/ai-guide
COPY backend/Cargo.toml backend/Cargo.lock ./
COPY backend/migrations ./migrations
COPY backend/src ./src
RUN cargo build --release --locked --bin simmock-server

# ---------- 阶段 3：最小运行时 ----------
FROM debian:bookworm-slim
WORKDIR /app
RUN apt-get update && \
    apt-get install -y --no-install-recommends ca-certificates curl && \
    rm -rf /var/lib/apt/lists/* && \
    groupadd --gid 10001 simmock && \
    useradd --uid 10001 --gid 10001 --create-home --shell /usr/sbin/nologin simmock

COPY --from=backend-builder /build/backend/target/release/simmock-server /usr/local/bin/simmock-server
COPY --from=frontend-builder /fe/dist /app/static
COPY docs/user-manual.md docs/user-manual.en.md /app/docs/
COPY docs/ai-guide /app/docs/ai-guide

RUN chown -R simmock:simmock /app

USER simmock

ENV SIMMOCK_BIND_ADDR=0.0.0.0:8000 \
    SIMMOCK_STATIC_DIR=/app/static \
    SIMMOCK_SERVE_STATIC=true \
    RUST_LOG=info

EXPOSE 8000

HEALTHCHECK --interval=15s --timeout=5s --retries=3 --start-period=30s \
  CMD curl -fsS "http://127.0.0.1:8000/api/health/ready" || exit 1

ENTRYPOINT ["/usr/local/bin/simmock-server"]
