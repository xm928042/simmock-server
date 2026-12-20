# SimMock Server 部署指南

[English](DEPLOY.en.md) | 简体中文

本文档适用于 **SimMock Server**（纯 Rust 服务端 + Vue 3 SPA + PostgreSQL 16）的生产容器化部署与二进制部署。全库 42 张规范化表结构设计、索引与月度声明式分区说明详见 [数据库文档](docs/database.md)。

---

## 前置条件

- 一台服务器（Linux `x86_64` 或 `arm64`），已安装 Docker Engine（24+）与 Docker Compose v2
- 或外部独立托管的 **PostgreSQL 16+** 实例（`simmock-server` 持久化严格仅支持 PostgreSQL 方言，`postgres://` / `postgresql://`）
- 启用 `pg_trgm` 扩展所需权限（默认随 `sqlx::migrate!` 自动启用；若使用受限云数据库，请先执行 `CREATE EXTENSION IF NOT EXISTS pg_trgm;`）

---

## 方式一：Docker Compose 一键部署（推荐）

仓库根目录已提供多阶段纯 Rust + Vue 3 [Dockerfile](Dockerfile)、[docker-compose.yml](docker-compose.yml) 与环境变量模板 [.env.example](.env.example)。单容器同时托管前端静态资源（`/app/static`）、管理 API（`/api/...`）及全协议 Mock 网关（`/mock/...` 与 HTTP/2 gRPC），同源零跨域。

### 1. 生成运行秘钥配置 `.env`

```bash
cp .env.example .env
```

使用 `openssl rand -hex 32` 生成高熵随机密钥并写入 `.env`（**严禁使用占位示例值，且需持久化妥善备份 `SIMMOCK_MASTER_KEY`，丢失后已加密的数据源凭据与 AI Key 无法解密**）：

```env
SIMMOCK_PORT=8000
SIMMOCK_PG_USER=simmock
SIMMOCK_PG_DB=simmock
SIMMOCK_PG_PASSWORD=<强随机密码>
SIMMOCK_JWT_SECRET=<openssl rand -hex 32>
SIMMOCK_MASTER_KEY=<openssl rand -hex 32>
RUST_LOG=info
```

### 2. 构建并启动服务

```bash
docker compose up -d --build
```

服务启动行为：
1. `postgres:16-alpine` 完成初始化并通过 `pg_isready` 健康检查；
2. `simmock-server` 自动运行嵌入式 `sqlx::migrate!` 事务迁移，创建全部 **42 张表**、部分唯一索引、触发器/函数（如 `simmock_ensure_monthly_partition`）与初始月度分区表；
3. 容器内置 `HEALTHCHECK` 每 15 秒探测 `GET http://127.0.0.1:8000/api/health/ready`（校验 PostgreSQL 连通性与 `simmock_users` 核心表就绪）。

> 若需离线查看或预审计全量 SQL，可参阅仓库根目录同步维护的 [simmock_schema.sql](simmock_schema.sql)。

### 3. 首次初始化超级管理员

平台不设硬编码默认密码。首次部署后（仅限用户表为空时），调用无版本号初始化接口创建 `super_admin` 账号（具备并发防重与首次竞争保护）：

```bash
curl -f http://127.0.0.1:8000/api/health/ready

curl -sSf -X POST http://127.0.0.1:8000/api/auth/setup \
  -H 'Content-Type: application/json' \
  -d '{"username":"admin","password":"YourStrongPassword!2026"}'
```

随后通过浏览器访问 `http://<server-ip>:8000/` 登录控制台即可开始使用。

---

## 方式二：连接外部 PostgreSQL 16 单容器或二进制运行

若生产环境使用外部托管 PostgreSQL 16（RDS / Cloud SQL / 自建主从）：

```bash
docker build -t simmock-server:latest .

docker run -d \
  --name simmock-server \
  --restart unless-stopped \
  -p 8000:8000 \
  -e DATABASE_URL="postgres://simmock:${SIMMOCK_PG_PASSWORD}@pg-host:5432/simmock?sslmode=require" \
  -e SIMMOCK_JWT_SECRET="${SIMMOCK_JWT_SECRET}" \
  -e SIMMOCK_MASTER_KEY="${SIMMOCK_MASTER_KEY}" \
  -e SIMMOCK_STATIC_DIR="/app/static" \
  -e SIMMOCK_SERVE_STATIC="true" \
  simmock-server:latest
```

---

## 核心环境变量说明

| 变量名 | 是否必填 | 默认值 | 说明 |
| :--- | :--- | :--- | :--- |
| `DATABASE_URL` / `SIMMOCK_DATABASE_URL` | 必填 | 无 | PostgreSQL 连接串（严格校验 `postgres://` 或 `postgresql://`） |
| `SIMMOCK_JWT_SECRET` | 必填 | 无 | HS256 JWT 签名密钥（非空高熵） |
| `SIMMOCK_MASTER_KEY` | 必填 | 无 | HKDF-SHA256 + AES-256-GCM 主加密密钥（勿随意更换） |
| `SIMMOCK_BIND_ADDR` | 可选 | `0.0.0.0:8000` | HTTP / HTTP/2 监听地址 |
| `SIMMOCK_STORAGE_DIR` | 可选 | `./.simmock-storage`（Compose 为 `/app/.simmock-storage`） | 本地存储目录（挂载卷 `simmock_storage_data` 持久化） |
| `SIMMOCK_TRUSTED_PROXIES` | 可选 | 空 | 逗号分隔可信反代 IP/CIDR（仅来自可信代理才读取 `Forwarded`/`X-Forwarded-For`） |
| `SIMMOCK_STATIC_DIR` | 可选 | 未设置（镜像内置 `/app/static`） | Vue 3 构建产物 `dist/` 只读托管目录 |
| `SIMMOCK_SERVE_STATIC` | 可选 | `true` | 是否托管前端静态 SPA（设为 `false`/`0` 关闭；开启时严格放行 `/api/*` 与 `/mock/*` 并拦截路径穿越） |
| `SIMMOCK_PUBLIC_LLMS_TXT` | 可选 | `true` | 是否公开 `/llms.txt`、`/llms-full.txt` 与 `/llms/guides/*` 外部 LLM 规范端点（设为 `false`/`0` 关闭并返回 404） |
| `SIMMOCK_JWT_TTL_SECS` | 可选 | `86400` | 登录会话 JWT 有效期（秒） |
| `SIMMOCK_MAX_DB_CONNECTIONS` | 可选 | `20` | PostgreSQL 连接池最大连接数 |
| `RUST_LOG` | 可选 | `info` | `tracing` 日志级别过滤 |

---

## 反向代理（Nginx / Caddy）注意事项

若在 `simmock-server` 前置 Nginx 或云负载均衡器提供 HTTPS：
1. 必须透传 `Upgrade` / `Connection` 头以支持 WebSocket（`/mock/...`）；
2. 对 SSE 流式接口（`/api/ai/assistant/stream`、`/api/ai/workflows/*/stream` 与 `/mock/...` SSE）关闭代理缓冲：`proxy_buffering off;`；
3. 若通过同端口对外暴露 HTTP/2 gRPC Mock（`<project_code>.grpc.<domain>` 或 `x-simmock-project` Metadata），请启用下游 HTTP/2（`grpc_pass` 或 L4/ALPN h2 透传）；
4. 资产库单文件 Blob 上传与 AI 图片上传上限分别为 32 MiB 与 10 MiB，建议同步放宽反代 `client_max_body_size 40m;`。

**gRPC Mock 反代示例**：Docker Compose 默认把单容器的 `:8000` 直接映射到宿主机（`SIMMOCK_PORT`），Postman / grpcurl 直连 `host:8000` 并关闭 TLS 即可走明文 h2c，无需反代。若前置 Nginx 提供 HTTPS，`grpc_pass` 不能与普通 `proxy_pass` 混用在同一 location，请为 gRPC 单独开一个 HTTP/2 server（例如 `8443`）：

```nginx
server {
    listen 8443 ssl;
    http2 on;                       # Nginx < 1.25 使用 listen 8443 ssl http2;
    server_name simmock.example.com;
    ssl_certificate     /etc/nginx/certs/fullchain.pem;
    ssl_certificate_key /etc/nginx/certs/privkey.pem;
    location / {
        grpc_pass grpc://127.0.0.1:8000;
        grpc_read_timeout 3600s;
        grpc_send_timeout 3600s;
        grpc_socket_keepalive on;
    }
}
```

页面 / API 仍由原有 `proxy_pass http://127.0.0.1:8000` 的 server 提供；gRPC 客户端连接 `simmock.example.com:8443`（TLS 打开）并在 Metadata 带 `x-simmock-project: <project_code>`。Caddy 为上游启用 h2c：`reverse_proxy 127.0.0.1:8000 { transport http { versions h2c 2 } }`；支持 L4 TLS 透传的负载均衡器也可直接把 TCP 透传到 `:8000`。

---

## 升级、备份与日常运维

- **数据库备份**：定期使用 `pg_dump -Fc` 备份 PostgreSQL 实例，**同时单独离线冷备 `SIMMOCK_MASTER_KEY`**；
- **升级镜像**：执行 `git pull && docker compose up -d --build`，`simmock-server` 响应 `SIGTERM` 优雅排空连接后，新容器自动安全幂等执行增量 `sqlx::migrate!`；
- **健康排查**：
  - Liveness：`GET /api/health` -> `200 {"status":"ok"}`
  - Readiness：`GET /api/health/ready` -> `200 {"status":"ready","dialect":"postgresql"}`（数据库断连或迁移未完成返回 `503`）。
