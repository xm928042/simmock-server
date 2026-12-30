# Changelog

All notable changes to **SimMock Server** will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [1.0.0] - 2026-12-30

### 新增功能 / Features

- **纯 Rust 后端与 PostgreSQL 16 存储底座**：基于 `hyper` / `tower` + `sqlx` 并直嵌 `simmock-core` 共享内核，采用 50 张规范化 PostgreSQL 表（`JSONB`、`GIN`、`pg_trgm`、部分唯一索引与月度声明式分区表），全部管理接口采用干净无版本号路径 `/api/...`。
- **单端口多协议 Mock 网关与透传录制**：支持 HTTP、GraphQL、SSE、WebSocket 与 HTTP/2 gRPC 多项目路由、精确 CORS 白名单、受 `ServerStrictPolicy` 保护的上游反向代理及自动录制。
- **数据银行托管与双轨三路同步**：支持 MySQL / PostgreSQL / SQLite / Redis 外部数据源连接器、`super_admin` 系统预设占位、以及对接 `mengdeck` / `simmock-cli` 的项目级与个人空间双轨三路哈希同步。
- **纯 Rust AI 助手与多步工作流引擎**：支持 OpenAI 兼容多供应商接入、Fail-Closed 权限控制、SSE 流式对话、防重放 Confirm Token 与两阶段 DAG 工作流编排/撤回。
- **团队 RBAC 与密码学安全**：4 级项目 RBAC、`smp_` 单显项目令牌、`Argon2id`、`HKDF-SHA256 + AES-256-GCM` AAD 密文加密与脱敏审计日志。
- **容器化与全自动发布流水线**：提供单容器多阶段 Docker 镜像推送至 `ghcr.io/xm928042/simmock-server`、无版本号 Linux 部署归档 `simmock-server-linux-x64.tar.gz`、`SHA256SUMS.txt` 与统一版本脚本 `scripts/release.mjs`。
