use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use serde::Serialize;
use simmock_runner::BankConnectorManager;
use simmock_template::{
    parse_outbound_entry, parse_outbound_rules, OutboundBlockedError, OutboundContext,
    OutboundPolicy, OutboundRuleEntry, ServerOutboundRules, ServerStrictPolicy,
};
use sqlx::PgPool;
use tokio::sync::Notify;
use url::Url;

use crate::config::ServerConfig;
use crate::error::ServerError;

/// Internal encrypted S3 access key setting key (never exposed via `GET /api/system/settings`).
pub const S3_ACCESS_KEY_SETTING: &str = "storage.s3.access_key";
/// Internal encrypted S3 secret key setting key (never exposed via `GET /api/system/settings`).
pub const S3_SECRET_KEY_SETTING: &str = "storage.s3.secret_key";

/// Returns `true` for internal encrypted credential keys managed via `/api/admin/storage-credentials`.
#[must_use]
pub fn is_internal_secret_setting(key: &str) -> bool {
    matches!(key, S3_ACCESS_KEY_SETTING | S3_SECRET_KEY_SETTING)
}

/// Supported setting value types rendered by the admin UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SettingKind {
    Bool,
    Int,
    Str,
    Backend,
}

/// Supported storage backend choices (`db` | `local` | `s3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum StorageBackendKind {
    Db,
    Local,
    S3,
}

impl StorageBackendKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Db => "db",
            Self::Local => "local",
            Self::S3 => "s3",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "db" => Some(Self::Db),
            "local" => Some(Self::Local),
            "s3" => Some(Self::S3),
            _ => None,
        }
    }
}

/// Static metadata definition for a registered platform system setting.
#[derive(Debug, Clone, Copy)]
pub struct SettingDef {
    pub key: &'static str,
    pub kind: SettingKind,
    pub default: &'static str,
    pub min: Option<i64>,
    pub max: Option<i64>,
    pub label: &'static str,
    pub label_en: &'static str,
    pub description: &'static str,
    pub description_en: &'static str,
    pub group: &'static str,
    pub group_en: &'static str,
    pub placeholder: &'static str,
    pub placeholder_en: &'static str,
    pub env_var: Option<&'static str>,
}

/// Complete registry of all 30 platform settings across the 4 admin tabs.
pub const SETTING_DEFS: &[SettingDef] = &[
    // ---- 分组 1：出站安全 (Outbound security, 6) ----
    SettingDef {
        key: "outbound_allow_private",
        kind: SettingKind::Bool,
        default: "false",
        min: None,
        max: None,
        label: "允许出站访问内网",
        label_en: "Allow outbound access to internal addresses",
        description: "开启后允许 AI（系统级与个人级）、HTTP 回调、数据源（DB/Redis）、回退代理与 S3 存储访问内网/环回地址；仍需命中统一允许名单且未被禁止名单命中。关闭时所有内网出站一律拒绝（SSRF 防护）。",
        description_en: "When on, AI (system and personal), HTTP callbacks, data sources (DB/Redis), fallback proxy, and S3 storage may reach internal/loopback addresses if matched in the allowlist and not matched by the denylist. When off, all internal outbound targets are blocked (SSRF protection).",
        group: "出站安全",
        group_en: "Outbound security",
        placeholder: "",
        placeholder_en: "",
        env_var: None,
    },
    SettingDef {
        key: "outbound_allowlist",
        kind: SettingKind::Str,
        default: "",
        min: None,
        max: None,
        label: "出站允许名单",
        label_en: "Outbound allowlist",
        description: "全局统一内网允许名单（覆盖 AI、HTTP、数据源、回退代理、S3）。支持 IP、CIDR 或域名，均可附带 :端口（IPv6 用 [::1]:8080）。为空时不放行任何内网地址；拒绝 /0 等全网段通配。",
        description_en: "Unified internal allowlist shared by AI, HTTP, data sources, fallback proxy, and S3. Accepts IP, CIDR, or hostname with optional :port (use [::1]:8080 for IPv6). Empty means allow none; /0 wildcards are rejected.",
        group: "出站安全",
        group_en: "Outbound security",
        placeholder: "如 127.0.0.1:11434, 192.168.1.0/24, ollama.internal（逗号分隔）",
        placeholder_en: "e.g. 127.0.0.1:11434, 192.168.1.0/24, ollama.internal (comma-separated)",
        env_var: None,
    },
    SettingDef {
        key: "outbound_denylist",
        kind: SettingKind::Str,
        default: "",
        min: None,
        max: None,
        label: "出站禁止名单",
        label_en: "Outbound denylist",
        description: "最高优先级黑名单，同时对公网与内网地址生效（命中即拒绝，优先于允许名单与公网默认放行）。支持 IP、CIDR 或域名，均可附带 :端口。",
        description_en: "Highest-priority denylist applied to both public and internal targets (rejects immediately, overriding allowlist and default public allow). Accepts IP, CIDR, or hostname with optional :port.",
        group: "出站安全",
        group_en: "Outbound security",
        placeholder: "如 169.254.169.254, 10.0.0.0/8, metadata.internal:80（逗号分隔）",
        placeholder_en: "e.g. 169.254.169.254, 10.0.0.0/8, metadata.internal:80 (comma-separated)",
        env_var: None,
    },
    SettingDef {
        key: "ai_default_proxy",
        kind: SettingKind::Str,
        default: "",
        min: None,
        max: None,
        label: "AI 全局默认出口代理",
        label_en: "Default outbound proxy for AI",
        description: "无单配置代理时使用此代理；代理地址同样受统一出站策略（SSRF）校验。留空不走代理。",
        description_en: "Used when an individual AI configuration has no proxy of its own; proxy URLs are also checked by the outbound SSRF policy. Leave empty to use no proxy.",
        group: "出站安全",
        group_en: "Outbound security",
        placeholder: "如 http://127.0.0.1:7890（选填）",
        placeholder_en: "e.g. http://127.0.0.1:7890 (optional)",
        env_var: None,
    },
    SettingDef {
        key: "sqlite_data_dir",
        kind: SettingKind::Str,
        default: "",
        min: None,
        max: None,
        label: "sqlite 数据目录",
        label_en: "SQLite data directory",
        description: "留空默认禁用服务端文件型 SQLite（仅放行 :memory:）；填写已存在的绝对目录后，SQLite 数据源的 database_name 必须落在该目录内，否则拒绝执行。",
        description_en: "Empty disables file-backed SQLite on the server by default (only :memory: is allowed). When set to an existing absolute directory, SQLite database_name must resolve inside it.",
        group: "出站安全",
        group_en: "Outbound security",
        placeholder: "留空=禁用文件 SQLite；如 /var/lib/simmock/sqlite",
        placeholder_en: "Empty = file SQLite disabled; e.g. /var/lib/simmock/sqlite",
        env_var: None,
    },
    SettingDef {
        key: "mock_allow_write_steps",
        kind: SettingKind::Bool,
        default: "false",
        min: None,
        max: None,
        label: "允许 Mock 步骤执行数据库写入",
        label_en: "Allow mock steps to execute database writes",
        description: "开启后，Mock 端点才允许执行带「允许写入」的数据银行前后置步骤；同时要求调用方在 X-Mock-Token 或 Authorization 请求头携带具备 write 权限的项目 API Token 或项目写成员登录凭据。默认关闭。",
        description_en: "When on, mock endpoints may execute data-bank pre/post steps marked as write operations, provided the caller supplies a project API Token with write scope or a project writer JWT via X-Mock-Token or Authorization. Disabled by default.",
        group: "出站安全",
        group_en: "Outbound security",
        placeholder: "",
        placeholder_en: "",
        env_var: None,
    },
    // ---- 分组 2：登录安全 (Login security, 3) ----
    SettingDef {
        key: "login_rate_limit",
        kind: SettingKind::Str,
        default: "10/minute",
        min: None,
        max: None,
        label: "登录限流",
        label_en: "Login rate limit",
        description: "同一 IP 登录频率上限，超限返回 429。保存后立即生效。",
        description_en: "Per-IP ceiling on login attempts; exceeding it returns 429. Takes effect immediately after saving.",
        group: "登录安全",
        group_en: "Login security",
        placeholder: "如 10/minute、5/second、100/hour",
        placeholder_en: "e.g. 10/minute, 5/second, 100/hour",
        env_var: None,
    },
    SettingDef {
        key: "jwt_expires_min",
        kind: SettingKind::Int,
        default: "720",
        min: Some(5),
        max: Some(43200),
        label: "登录有效期（分钟）",
        label_en: "Session lifetime (minutes)",
        description: "下次登录起生效，已签发 Token 不变。默认 720 分钟（若设置了环境变量 SIMMOCK_JWT_TTL_SECS 则以环境变量为准）。",
        description_en: "Applies from the next login; tokens already issued are unchanged. Defaults to 720 minutes (overridden if SIMMOCK_JWT_TTL_SECS is set).",
        group: "登录安全",
        group_en: "Login security",
        placeholder: "",
        placeholder_en: "",
        env_var: Some("SIMMOCK_JWT_TTL_SECS"),
    },
    SettingDef {
        key: "single_session",
        kind: SettingKind::Bool,
        default: "false",
        min: None,
        max: None,
        label: "单点登录",
        label_en: "Single session",
        description: "开启后同一账号只能在一处登录：新登录会把原登录挤下线。关闭后多处登录互不影响。改动不影响已登录会话，下次登录起生效。",
        description_en: "When on, an account can be signed in from one place only: a new login kicks the previous one out. When off, multiple sign-ins do not affect each other. Applies from the next login.",
        group: "登录安全",
        group_en: "Login security",
        placeholder: "",
        placeholder_en: "",
        env_var: None,
    },
    // ---- 分组 3：日志清理 (Log cleanup, 3) ----
    SettingDef {
        key: "log_cleanup_enabled",
        kind: SettingKind::Bool,
        default: "true",
        min: None,
        max: None,
        label: "启用日志保留自动清理",
        label_en: "Enable automatic log retention cleanup",
        description: "开启后按各项目的日志保留期定期自动清理过期日志。关闭后仅通过项目内手动清理触发。",
        description_en: "When on, expired logs are cleaned periodically according to each project's retention period. When off, cleanup only runs manually.",
        group: "日志清理",
        group_en: "Log cleanup",
        placeholder: "",
        placeholder_en: "",
        env_var: None,
    },
    SettingDef {
        key: "log_cleanup_interval_h",
        kind: SettingKind::Int,
        default: "24",
        min: Some(1),
        max: Some(168),
        label: "清理周期（小时）",
        label_en: "Cleanup interval (hours)",
        description: "两次自动清理之间的间隔，默认 24 小时。",
        description_en: "Time between two automatic cleanups. Defaults to 24 hours.",
        group: "日志清理",
        group_en: "Log cleanup",
        placeholder: "",
        placeholder_en: "",
        env_var: None,
    },
    SettingDef {
        key: "log_cleanup_batch",
        kind: SettingKind::Int,
        default: "5000",
        min: Some(100),
        max: Some(50000),
        label: "每批删除条数",
        label_en: "Rows deleted per batch",
        description: "分批 DELETE 的单批上限；越大越快但单次持锁越久。千万级日志建议保持 5000 左右。",
        description_en: "Upper bound on a single batched DELETE. Larger is faster but holds locks longer; keep around 5000 for large logs.",
        group: "日志清理",
        group_en: "Log cleanup",
        placeholder: "",
        placeholder_en: "",
        env_var: None,
    },
    SettingDef {
        key: "audit_log_retention_days",
        kind: SettingKind::Int,
        default: "90",
        min: Some(0),
        max: Some(3650),
        label: "审计日志保留天数",
        label_en: "Audit log retention (days)",
        description: "超过该天数的非 delete 类审计日志将被自动清理；0 表示永不自动清理审计日志。",
        description_en: "Non-delete audit log entries older than this many days are automatically purged; 0 disables automatic audit log purging.",
        group: "日志清理",
        group_en: "Log cleanup",
        placeholder: "",
        placeholder_en: "",
        env_var: None,
    },
    // ---- 分组 4：存储 (Storage, 18) ----
    SettingDef {
        key: "avatar_storage_backend",
        kind: SettingKind::Backend,
        default: "db",
        min: None,
        max: None,
        label: "头像存储后端",
        label_en: "Avatar storage backend",
        description: "个人头像的存放位置：db=数据库（默认）、local=服务器本地磁盘、s3=S3 兼容对象存储（OSS/MinIO）。切换只影响新上传。",
        description_en: "Where user avatars are stored: db (default), local disk, or S3-compatible object storage (OSS/MinIO). Switching affects new uploads only.",
        group: "存储",
        group_en: "Storage",
        placeholder: "",
        placeholder_en: "",
        env_var: None,
    },
    SettingDef {
        key: "asset_storage_backend",
        kind: SettingKind::Backend,
        default: "db",
        min: None,
        max: None,
        label: "资源库存储后端",
        label_en: "Asset storage backend",
        description: "资源库新上传的存放位置：db=数据库（默认）、local=服务器本地磁盘、s3=S3 兼容对象存储（OSS/MinIO）。切换只影响新上传，已有资源按各自来源照常读写。",
        description_en: "Where newly uploaded assets are stored: db (default), local disk, or S3-compatible object storage (OSS/MinIO). Switching affects new uploads only; existing assets keep reading from their own source.",
        group: "存储",
        group_en: "Storage",
        placeholder: "",
        placeholder_en: "",
        env_var: None,
    },
    SettingDef {
        key: "ai_image_enabled",
        kind: SettingKind::Bool,
        default: "true",
        min: None,
        max: None,
        label: "启用 AI 图片",
        label_en: "Enable AI images",
        description: "总开关。关闭后前端隐藏图片入口，后端拒绝上传；已上传的图片仍可正常读取。",
        description_en: "Master switch. When off, the frontend hides image entry points and the backend rejects uploads; already-uploaded images remain readable.",
        group: "存储",
        group_en: "Storage",
        placeholder: "",
        placeholder_en: "",
        env_var: None,
    },
    SettingDef {
        key: "ai_image_storage_backend",
        kind: SettingKind::Backend,
        default: "db",
        min: None,
        max: None,
        label: "AI 图片存储后端",
        label_en: "AI image storage backend",
        description: "AI 助手图片的存放位置：db=数据库（默认，容器重建不丢）、local=服务器本地磁盘、s3=S3 兼容对象存储（OSS/MinIO）。切换只影响新图片。",
        description_en: "Where AI assistant images are stored: database (default, survives container rebuilds), local disk, or S3-compatible object storage (OSS/MinIO). Switching affects new images only.",
        group: "存储",
        group_en: "Storage",
        placeholder: "",
        placeholder_en: "",
        env_var: None,
    },
    SettingDef {
        key: "ai_image_retention_days",
        kind: SettingKind::Int,
        default: "7",
        min: Some(1),
        max: Some(365),
        label: "图片保留天数",
        label_en: "Image retention (days)",
        description: "图片上传后保留的天数，到期由定时清理删除；历史消息中显示「图片已过期清理」。",
        description_en: "How many days an uploaded image is kept; scheduled cleanup deletes it after expiry.",
        group: "存储",
        group_en: "Storage",
        placeholder: "",
        placeholder_en: "",
        env_var: None,
    },
    SettingDef {
        key: "ai_image_cleanup_interval_h",
        kind: SettingKind::Int,
        default: "24",
        min: Some(1),
        max: Some(720),
        label: "清理执行间隔（小时）",
        label_en: "Cleanup interval (hours)",
        description: "后台过期清理循环的执行间隔，改后下一轮生效。",
        description_en: "How often the background expiry cleanup runs; changes take effect on the next cycle.",
        group: "存储",
        group_en: "Storage",
        placeholder: "",
        placeholder_en: "",
        env_var: None,
    },
    SettingDef {
        key: "ai_image_cleanup_batch",
        kind: SettingKind::Int,
        default: "200",
        min: Some(1),
        max: Some(5000),
        label: "每批清理条数",
        label_en: "Cleanup batch size",
        description: "每次清理最多处理的图片行数；越大越快但单次持锁越久，单条失败只记日志并在下轮重试。",
        description_en: "Maximum number of image rows handled per cleanup pass.",
        group: "存储",
        group_en: "Storage",
        placeholder: "",
        placeholder_en: "",
        env_var: None,
    },
    SettingDef {
        key: "ai_image_per_message_max",
        kind: SettingKind::Int,
        default: "4",
        min: Some(1),
        max: Some(10),
        label: "单条消息图片数上限",
        label_en: "Images per message",
        description: "单条消息最多包含几张图片；上传与发送绑定时都会校验，超过直接拒绝。",
        description_en: "Maximum images in one message; enforced on upload and when binding to a message.",
        group: "存储",
        group_en: "Storage",
        placeholder: "",
        placeholder_en: "",
        env_var: None,
    },
    SettingDef {
        key: "ai_image_per_request_max",
        kind: SettingKind::Int,
        default: "8",
        min: Some(1),
        max: Some(32),
        label: "每次请求附图上限",
        label_en: "Images per request",
        description: "一次模型调用最多附带几张图片（当前消息 + 历史回填）；超出时优先保留当前消息，更早的历史图片不再附上。",
        description_en: "Maximum images attached to one model call (current message plus history backfill).",
        group: "存储",
        group_en: "Storage",
        placeholder: "",
        placeholder_en: "",
        env_var: None,
    },
    SettingDef {
        key: "ai_image_session_quota_mb",
        kind: SettingKind::Int,
        default: "100",
        min: Some(1),
        max: Some(10240),
        label: "单会话图片配额（MB）",
        label_en: "Per-conversation image quota (MB)",
        description: "发送消息绑定图片时的单会话配额；超限拒绝发送，未绑定的图片仍可重试。",
        description_en: "Per-conversation quota enforced when images are bound to a message.",
        group: "存储",
        group_en: "Storage",
        placeholder: "",
        placeholder_en: "",
        env_var: None,
    },
    SettingDef {
        key: "ai_image_user_quota_mb",
        kind: SettingKind::Int,
        default: "500",
        min: Some(1),
        max: Some(51200),
        label: "单用户图片配额（MB）",
        label_en: "Per-user image quota (MB)",
        description: "单个用户全部未清理图片的存储上限，上传即校验；超限请先清理旧图片。",
        description_en: "Storage ceiling for all of one user's unexpired images, checked at upload time.",
        group: "存储",
        group_en: "Storage",
        placeholder: "",
        placeholder_en: "",
        env_var: None,
    },
    SettingDef {
        key: "storage_s3_endpoint",
        kind: SettingKind::Str,
        default: "",
        min: None,
        max: None,
        label: "S3 服务地址（endpoint）",
        label_en: "S3 endpoint",
        description: "S3 兼容服务地址（阿里云 OSS / MinIO / Cloudflare R2 等），须以 http(s):// 开头，请填纯服务根地址勿附带桶名路径。仅当某个存储后端选了 s3 时使用。",
        description_en: "Address of the S3-compatible service (Alibaba Cloud OSS, MinIO, Cloudflare R2, ...); must start with http(s):// and omit bucket path segments. Used only when a storage backend is set to s3.",
        group: "存储",
        group_en: "Storage",
        placeholder: "如 https://oss-cn-hangzhou.aliyuncs.com 或 https://<account>.r2.cloudflarestorage.com",
        placeholder_en: "e.g. https://oss-cn-hangzhou.aliyuncs.com or https://<account>.r2.cloudflarestorage.com",
        env_var: None,
    },
    SettingDef {
        key: "storage_s3_bucket",
        kind: SettingKind::Str,
        default: "",
        min: None,
        max: None,
        label: "S3 存储桶（bucket）",
        label_en: "S3 bucket",
        description: "对象存储桶名（3-63 字符，小写字母/数字/连字符/点）。",
        description_en: "Bucket name (3-63 characters; lowercase letters, digits, hyphens, dots).",
        group: "存储",
        group_en: "Storage",
        placeholder: "如 simmock",
        placeholder_en: "e.g. simmock",
        env_var: None,
    },
    SettingDef {
        key: "storage_s3_region",
        kind: SettingKind::Str,
        default: "",
        min: None,
        max: None,
        label: "S3 区域（region）",
        label_en: "S3 region",
        description: "签名用区域标识（留空默认 us-east-1）；Cloudflare R2 填 auto（勿填 ENAM 等位置提示），OSS 填如 cn-hangzhou，MinIO 通常填 us-east-1。",
        description_en: "Region used for SigV4 signing (defaults to us-east-1 when empty); use auto for Cloudflare R2 (not location hints like ENAM), e.g. cn-hangzhou for OSS, usually us-east-1 for MinIO.",
        group: "存储",
        group_en: "Storage",
        placeholder: "如 auto / cn-hangzhou / us-east-1（留空=us-east-1）",
        placeholder_en: "e.g. auto / cn-hangzhou / us-east-1 (empty = us-east-1)",
        env_var: None,
    },
    SettingDef {
        key: "storage_s3_path_prefix",
        kind: SettingKind::Str,
        default: "",
        min: None,
        max: None,
        label: "S3 路径前缀",
        label_en: "S3 path prefix",
        description: "对象键的公共前缀（多级目录），留空直接放桶根。",
        description_en: "Common prefix for object keys (nested folders allowed); leave empty to use the bucket root.",
        group: "存储",
        group_en: "Storage",
        placeholder: "如 simmock/prod（留空=桶根）",
        placeholder_en: "e.g. simmock/prod (empty = bucket root)",
        env_var: None,
    },
    SettingDef {
        key: "asset_quota_mb",
        kind: SettingKind::Int,
        default: "200",
        min: Some(1),
        max: Some(10240),
        label: "项目资源配额（MB）",
        label_en: "Project asset quota (MB)",
        description: "单个项目可占用的资源总量，按原始字节计。调小后不自动删已有资源，也不阻断已有资源返回，只拦新上传。",
        description_en: "Total assets a single project may occupy, counted in raw bytes. Lowering it does not delete existing assets or block reads; it only blocks new uploads.",
        group: "存储",
        group_en: "Storage",
        placeholder: "",
        placeholder_en: "",
        env_var: None,
    },
    SettingDef {
        key: "asset_max_file_mb",
        kind: SettingKind::Int,
        default: "10",
        min: Some(1),
        max: Some(32),
        label: "单文件大小上限（MB）",
        label_en: "Per-file size limit (MB)",
        description: "上传单个文件的上限（最高 32MB，匹配 PostgreSQL 二进制对象与接口载荷上限）。",
        description_en: "Ceiling for a single uploaded file (up to 32 MB, aligned with PostgreSQL binary storage and upload body limits).",
        group: "存储",
        group_en: "Storage",
        placeholder: "",
        placeholder_en: "",
        env_var: None,
    },
];

/// Looks up a registered setting definition by key.
#[must_use]
pub fn find_setting_def(key: &str) -> Option<&'static SettingDef> {
    SETTING_DEFS.iter().find(|def| def.key == key)
}

/// Parses a boolean string (`true/false/1/0/yes/no/on/off`, case-insensitive).
pub fn parse_bool_str(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Some(true),
        "false" | "0" | "no" | "off" => Some(false),
        _ => None,
    }
}

/// Parsed login rate limit rule (`<count>/<second|minute|hour>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoginRateLimitRule {
    pub max_attempts: usize,
    pub window: Duration,
}

impl Default for LoginRateLimitRule {
    fn default() -> Self {
        Self {
            max_attempts: 10,
            window: Duration::from_secs(60),
        }
    }
}

/// Parses `<count>/<second|minute|hour>` into [`LoginRateLimitRule`] plus canonical text.
pub fn parse_login_rate_limit(raw: &str) -> Result<(LoginRateLimitRule, String), ServerError> {
    let trimmed = raw.trim();
    let (count_str, unit_str) = trimmed.split_once('/').ok_or_else(|| {
        ServerError::validation_failed(
            "登录限流格式无效（应为 `次数/second|minute|hour`，如 `10/minute`）",
            "Invalid login rate limit format (expected `<count>/<second|minute|hour>`, e.g. `10/minute`)",
        )
    })?;
    let count: usize = count_str.trim().parse().map_err(|_| {
        ServerError::validation_failed(
            "登录限流次数须为 1~100000 之间的正整数",
            "Login rate limit count must be a positive integer in 1..=100000",
        )
    })?;
    if !(1..=100_000).contains(&count) {
        return Err(ServerError::validation_failed(
            "登录限流次数须在 1~100000 之间",
            "Login rate limit count must be between 1 and 100000",
        ));
    }
    let unit = unit_str.trim().to_ascii_lowercase();
    let window = match unit.as_str() {
        "second" => Duration::from_secs(1),
        "minute" => Duration::from_secs(60),
        "hour" => Duration::from_secs(3600),
        _ => {
            return Err(ServerError::validation_failed(
                "登录限流时间单位仅支持 second、minute 或 hour",
                "Login rate limit unit must be one of second, minute, or hour",
            ));
        }
    };
    Ok((
        LoginRateLimitRule {
            max_attempts: count,
            window,
        },
        format!("{count}/{unit}"),
    ))
}

/// Validates and normalizes a raw input value for a registered setting definition.
pub fn validate_and_normalize_registered_value(
    def: &SettingDef,
    raw: &str,
) -> Result<String, ServerError> {
    match def.kind {
        SettingKind::Bool => {
            let b = parse_bool_str(raw).ok_or_else(|| {
                ServerError::validation_failed(
                    format!("「{}」应为布尔值（true/false）", def.label),
                    format!("`{}` must be a boolean (true/false)", def.label_en),
                )
            })?;
            Ok(if b { "true" } else { "false" }.to_string())
        }
        SettingKind::Int => {
            let parsed: i64 = raw.trim().parse().map_err(|_| {
                ServerError::validation_failed(
                    format!("「{}」应为整数", def.label),
                    format!("`{}` must be an integer", def.label_en),
                )
            })?;
            if let Some(min) = def.min {
                if parsed < min {
                    return Err(ServerError::validation_failed(
                        format!("「{}」不能小于 {}", def.label, min),
                        format!("`{}` must be at least {}", def.label_en, min),
                    ));
                }
            }
            if let Some(max) = def.max {
                if parsed > max {
                    return Err(ServerError::validation_failed(
                        format!("「{}」不能大于 {}", def.label, max),
                        format!("`{}` must be at most {}", def.label_en, max),
                    ));
                }
            }
            Ok(parsed.to_string())
        }
        SettingKind::Backend => {
            let backend = StorageBackendKind::parse(raw).ok_or_else(|| {
                ServerError::validation_failed(
                    format!("「{}」仅支持 db、local 或 s3", def.label),
                    format!("`{}` must be one of db, local, or s3", def.label_en),
                )
            })?;
            Ok(backend.as_str().to_string())
        }
        SettingKind::Str => validate_registered_str_setting(def, raw),
    }
}

fn validate_registered_str_setting(def: &SettingDef, raw: &str) -> Result<String, ServerError> {
    let trimmed = raw.trim();
    match def.key {
        "outbound_allowlist" | "outbound_denylist" => {
            let entries = parse_outbound_rules(trimmed)
                .map_err(|err| ServerError::validation_failed(err.zh, err.en))?;
            Ok(entries
                .into_iter()
                .map(|e| e.raw)
                .collect::<Vec<_>>()
                .join(", "))
        }
        "ai_default_proxy" => {
            if trimmed.is_empty() {
                return Ok(String::new());
            }
            let parsed = Url::parse(trimmed).map_err(|_| {
                ServerError::validation_failed(
                    "AI 全局默认出口代理必须为合法的 http:// 或 https:// URL",
                    "Default AI proxy must be a valid http:// or https:// URL",
                )
            })?;
            if !matches!(parsed.scheme(), "http" | "https")
                || parsed.host_str().is_none_or(|h| h.trim().is_empty())
            {
                return Err(ServerError::validation_failed(
                    "AI 全局默认出口代理须以 http:// 或 https:// 开头并包含有效主机名",
                    "Default AI proxy must use http:// or https:// and include a valid host",
                ));
            }
            Ok(trimmed.to_string())
        }
        "sqlite_data_dir" => {
            if trimmed.is_empty() {
                return Ok(String::new());
            }
            let p = Path::new(trimmed);
            if !p.is_absolute() {
                return Err(ServerError::validation_failed(
                    "SQLite 数据目录必须为绝对路径",
                    "SQLite data directory must be an absolute path",
                ));
            }
            let meta = std::fs::metadata(p).map_err(|_| {
                ServerError::validation_failed(
                    format!("SQLite 数据目录 `{trimmed}` 不存在或不可访问"),
                    format!("SQLite data directory `{trimmed}` does not exist or is inaccessible"),
                )
            })?;
            if !meta.is_dir() {
                return Err(ServerError::validation_failed(
                    format!("SQLite 数据目录 `{trimmed}` 不是文件夹"),
                    format!("SQLite data directory `{trimmed}` is not a directory"),
                ));
            }
            let canonical = std::fs::canonicalize(p).map_err(|_| {
                ServerError::validation_failed(
                    format!("SQLite 数据目录 `{trimmed}` 路径规范化失败"),
                    format!("Failed to canonicalize SQLite data directory `{trimmed}`"),
                )
            })?;
            let canonical_str = canonical.to_str().ok_or_else(|| {
                ServerError::validation_failed(
                    "SQLite 数据目录路径包含非 UTF-8 字符",
                    "SQLite data directory path must be valid UTF-8",
                )
            })?;
            Ok(canonical_str.to_string())
        }
        "login_rate_limit" => {
            let (_rule, canonical) = parse_login_rate_limit(trimmed)?;
            Ok(canonical)
        }
        "storage_s3_endpoint" => {
            if trimmed.is_empty() {
                return Ok(String::new());
            }
            let parsed = Url::parse(trimmed).map_err(|_| {
                ServerError::validation_failed(
                    "S3 服务地址必须为合法的 http:// 或 https:// URL",
                    "S3 endpoint must be a valid http:// or https:// URL",
                )
            })?;
            if !matches!(parsed.scheme(), "http" | "https")
                || parsed.host_str().is_none_or(|h| h.trim().is_empty())
            {
                return Err(ServerError::validation_failed(
                    "S3 服务地址须以 http:// 或 https:// 开头并包含有效主机名",
                    "S3 endpoint must use http:// or https:// and include a valid host",
                ));
            }
            Ok(trimmed.trim_end_matches('/').to_string())
        }
        "storage_s3_bucket" => {
            if trimmed.is_empty() {
                return Ok(String::new());
            }
            let valid = (3..=63).contains(&trimmed.len())
                && trimmed.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'.'))
                && trimmed.bytes().next().is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
                && trimmed.bytes().last().is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
            if !valid {
                return Err(ServerError::validation_failed(
                    "S3 存储桶名称须为 3-63 位小写字母、数字、连字符或点，且首尾为字母或数字",
                    "S3 bucket name must be 3-63 lowercase letters, digits, hyphens, or dots starting and ending with alphanumeric",
                ));
            }
            Ok(trimmed.to_string())
        }
        "storage_s3_region" => {
            if trimmed.len() > 64 || trimmed.chars().any(char::is_control) || trimmed.contains(char::is_whitespace) {
                return Err(ServerError::validation_failed(
                    "S3 区域标识格式无效",
                    "Invalid S3 region identifier",
                ));
            }
            Ok(trimmed.to_string())
        }
        "storage_s3_path_prefix" => {
            let cleaned = trimmed.trim_matches('/');
            if cleaned.contains('\\')
                || cleaned.split('/').any(|seg| seg == ".." || seg == ".")
            {
                return Err(ServerError::validation_failed(
                    "S3 路径前缀不能包含 `..`、`.` 或反斜杠",
                    "S3 path prefix must not contain `..`, `.`, or backslashes",
                ));
            }
            Ok(cleaned.to_string())
        }
        _ => Ok(trimmed.to_string()),
    }
}

/// Typed runtime snapshot of all 30 platform settings.
#[derive(Debug, Clone)]
pub struct RuntimeSettingsSnapshot {
    pub outbound_allow_private: bool,
    pub outbound_allowlist_raw: String,
    pub outbound_denylist_raw: String,
    pub ai_default_proxy: Option<String>,
    pub sqlite_data_dir: Option<String>,
    pub mock_allow_write_steps: bool,
    pub login_rate_limit: LoginRateLimitRule,
    pub jwt_expires_min: u64,
    pub single_session: bool,
    pub log_cleanup_enabled: bool,
    pub log_cleanup_interval_h: u64,
    pub log_cleanup_batch: i64,
    pub audit_log_retention_days: i64,
    pub avatar_storage_backend: StorageBackendKind,
    pub asset_storage_backend: StorageBackendKind,
    pub ai_image_enabled: bool,
    pub ai_image_storage_backend: StorageBackendKind,
    pub ai_image_retention_days: i64,
    pub ai_image_cleanup_interval_h: u64,
    pub ai_image_cleanup_batch: i64,
    pub ai_image_per_message_max: usize,
    pub ai_image_per_request_max: usize,
    pub ai_image_session_quota_mb: i64,
    pub ai_image_user_quota_mb: i64,
    pub storage_s3_endpoint: String,
    pub storage_s3_bucket: String,
    pub storage_s3_region: String,
    pub storage_s3_path_prefix: String,
    pub asset_quota_mb: i64,
    pub asset_max_file_mb: i64,
}

impl Default for RuntimeSettingsSnapshot {
    fn default() -> Self {
        Self {
            outbound_allow_private: false,
            outbound_allowlist_raw: String::new(),
            outbound_denylist_raw: String::new(),
            ai_default_proxy: None,
            sqlite_data_dir: None,
            mock_allow_write_steps: false,
            login_rate_limit: LoginRateLimitRule::default(),
            jwt_expires_min: 720,
            single_session: false,
            log_cleanup_enabled: true,
            log_cleanup_interval_h: 24,
            log_cleanup_batch: 5000,
            audit_log_retention_days: 90,
            avatar_storage_backend: StorageBackendKind::Db,
            asset_storage_backend: StorageBackendKind::Db,
            ai_image_enabled: true,
            ai_image_storage_backend: StorageBackendKind::Db,
            ai_image_retention_days: 7,
            ai_image_cleanup_interval_h: 24,
            ai_image_cleanup_batch: 200,
            ai_image_per_message_max: 4,
            ai_image_per_request_max: 8,
            ai_image_session_quota_mb: 100,
            ai_image_user_quota_mb: 500,
            storage_s3_endpoint: String::new(),
            storage_s3_bucket: String::new(),
            storage_s3_region: String::new(),
            storage_s3_path_prefix: String::new(),
            asset_quota_mb: 200,
            asset_max_file_mb: 10,
        }
    }
}

impl RuntimeSettingsSnapshot {
    /// Builds a validated runtime snapshot from database rows and environment overrides.
    #[must_use]
    pub fn from_db_rows(rows: &HashMap<String, String>, config: &ServerConfig) -> Self {
        let mut snap = Self::default();

        let get_str = |key: &str| -> Option<&str> {
            rows.get(key)
                .map(String::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        };
        let get_bool = |key: &str, default: bool| -> bool {
            get_str(key).and_then(parse_bool_str).unwrap_or(default)
        };
        let get_i64 = |key: &str, default: i64, min: i64, max: i64| -> i64 {
            get_str(key)
                .and_then(|s| s.parse::<i64>().ok())
                .map(|v| v.clamp(min, max))
                .unwrap_or(default)
        };

        snap.outbound_allow_private = get_bool("outbound_allow_private", false);
        snap.outbound_allowlist_raw = get_str("outbound_allowlist").unwrap_or("").to_string();
        snap.outbound_denylist_raw = get_str("outbound_denylist").unwrap_or("").to_string();
        snap.ai_default_proxy = get_str("ai_default_proxy")
            .filter(|s| Url::parse(s).is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some()))
            .map(str::to_string);
        snap.sqlite_data_dir = get_str("sqlite_data_dir").map(str::to_string);
        snap.mock_allow_write_steps = get_bool("mock_allow_write_steps", false);

        if let Some(raw_limit) = get_str("login_rate_limit") {
            if let Ok((rule, _)) = parse_login_rate_limit(raw_limit) {
                snap.login_rate_limit = rule;
            }
        }
        if config.jwt_ttl_from_env {
            snap.jwt_expires_min = (config.jwt_ttl_secs / 60).max(1);
        } else {
            let mins = get_i64("jwt_expires_min", 720, 5, 43200);
            snap.jwt_expires_min = u64::try_from(mins).unwrap_or(720);
        }
        snap.single_session = get_bool("single_session", false);

        snap.log_cleanup_enabled = get_bool("log_cleanup_enabled", true);
        snap.log_cleanup_interval_h =
            u64::try_from(get_i64("log_cleanup_interval_h", 24, 1, 168)).unwrap_or(24);
        snap.log_cleanup_batch = get_i64("log_cleanup_batch", 5000, 100, 50000);
        snap.audit_log_retention_days = get_i64("audit_log_retention_days", 90, 0, 3650);

        snap.avatar_storage_backend = get_str("avatar_storage_backend")
            .and_then(StorageBackendKind::parse)
            .unwrap_or(StorageBackendKind::Db);
        snap.asset_storage_backend = get_str("asset_storage_backend")
            .and_then(StorageBackendKind::parse)
            .unwrap_or(StorageBackendKind::Db);
        snap.ai_image_enabled = get_bool("ai_image_enabled", true);
        snap.ai_image_storage_backend = get_str("ai_image_storage_backend")
            .and_then(StorageBackendKind::parse)
            .unwrap_or(StorageBackendKind::Db);
        snap.ai_image_retention_days = get_i64("ai_image_retention_days", 7, 1, 365);
        snap.ai_image_cleanup_interval_h =
            u64::try_from(get_i64("ai_image_cleanup_interval_h", 24, 1, 720)).unwrap_or(24);
        snap.ai_image_cleanup_batch = get_i64("ai_image_cleanup_batch", 200, 1, 5000);
        snap.ai_image_per_message_max =
            usize::try_from(get_i64("ai_image_per_message_max", 4, 1, 10)).unwrap_or(4);
        snap.ai_image_per_request_max =
            usize::try_from(get_i64("ai_image_per_request_max", 8, 1, 32)).unwrap_or(8);
        snap.ai_image_session_quota_mb =
            get_i64("ai_image_session_quota_mb", 100, 1, 10240);
        snap.ai_image_user_quota_mb = get_i64("ai_image_user_quota_mb", 500, 1, 51200);

        snap.storage_s3_endpoint = get_str("storage_s3_endpoint")
            .unwrap_or("")
            .trim_end_matches('/')
            .to_string();
        snap.storage_s3_bucket = get_str("storage_s3_bucket").unwrap_or("").to_string();
        snap.storage_s3_region = get_str("storage_s3_region").unwrap_or("").to_string();
        snap.storage_s3_path_prefix = get_str("storage_s3_path_prefix")
            .unwrap_or("")
            .trim_matches('/')
            .to_string();

        snap.asset_quota_mb = get_i64("asset_quota_mb", 200, 1, 10240);
        snap.asset_max_file_mb = get_i64("asset_max_file_mb", 10, 1, 32);

        snap
    }

    /// Parses outbound rules into [`ServerOutboundRules`]. Invalid entries are skipped individually.
    #[must_use]
    pub fn to_outbound_rules(&self) -> ServerOutboundRules {
        let allowlist = parse_outbound_rules_resilient(&self.outbound_allowlist_raw, "outbound_allowlist");
        let denylist = parse_outbound_rules_resilient(&self.outbound_denylist_raw, "outbound_denylist");
        ServerOutboundRules {
            allow_private: self.outbound_allow_private,
            allowlist,
            denylist,
        }
    }
}

fn parse_outbound_rules_resilient(raw: &str, field_name: &str) -> Vec<OutboundRuleEntry> {
    let mut out = Vec::new();
    for token in raw.split(|c: char| matches!(c, ',' | ';' | '\n' | '\r') || c.is_whitespace()) {
        let trimmed = token.trim();
        if trimmed.is_empty() {
            continue;
        }
        match parse_outbound_entry(trimmed) {
            Ok(entry) => out.push(entry),
            Err(err) => {
                tracing::warn!(
                    setting = field_name,
                    token = trimmed,
                    error = %err.en,
                    "Skipping invalid outbound rule entry instead of dropping entire rule list"
                );
            }
        }
    }
    out
}

/// Hot-reloadable wrapper around [`ServerStrictPolicy`] for `simmock-server`.
#[derive(Debug, Clone)]
pub struct DynamicServerOutboundPolicy {
    inner: Arc<RwLock<Arc<ServerStrictPolicy>>>,
}

impl Default for DynamicServerOutboundPolicy {
    fn default() -> Self {
        Self::new()
    }
}

impl DynamicServerOutboundPolicy {
    /// Creates a policy initially enforcing strict default [`ServerStrictPolicy`].
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Arc::new(RwLock::new(Arc::new(ServerStrictPolicy::new()))),
        }
    }

    /// Atomically replaces the active [`ServerStrictPolicy`] with `rules`.
    pub fn reload(&self, rules: ServerOutboundRules) {
        let updated = Arc::new(ServerStrictPolicy::new().with_rules(rules));
        if let Ok(mut guard) = self.inner.write() {
            *guard = updated;
        }
    }

    fn current(&self) -> Arc<ServerStrictPolicy> {
        self.inner
            .read()
            .map(|g| Arc::clone(&g))
            .unwrap_or_else(|e| Arc::clone(&e.into_inner()))
    }
}

#[async_trait::async_trait]
impl OutboundPolicy for DynamicServerOutboundPolicy {
    async fn check_url(
        &self,
        url: &Url,
        ctx: &OutboundContext,
    ) -> Result<(), OutboundBlockedError> {
        let policy = self.current();
        policy.check_url(url, ctx).await
    }

    async fn resolve_and_check_url(
        &self,
        url: &Url,
        ctx: &OutboundContext,
    ) -> Result<Option<Vec<std::net::SocketAddr>>, OutboundBlockedError> {
        let policy = self.current();
        policy.resolve_and_check_url(url, ctx).await
    }
}

/// In-memory per-IP sliding-window rate limiter for `POST /api/auth/login`.
#[derive(Debug, Default)]
pub struct LoginRateLimiter {
    buckets: Mutex<HashMap<String, VecDeque<Instant>>>,
}

impl LoginRateLimiter {
    const MAX_TRACKED_KEYS: usize = 10_000;

    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Checks and records an attempt for `key` under `rule`. Returns `Err(retry_after_secs)` if exceeded.
    pub fn check_and_record(&self, key: &str, rule: LoginRateLimitRule) -> Result<(), u64> {
        let now = Instant::now();
        let mut map = self.buckets.lock().unwrap_or_else(|e| e.into_inner());

        if map.len() >= Self::MAX_TRACKED_KEYS && !map.contains_key(key) {
            map.retain(|_, q| {
                while let Some(&front) = q.front() {
                    if now.saturating_duration_since(front) >= rule.window {
                        q.pop_front();
                    } else {
                        break;
                    }
                }
                !q.is_empty()
            });
            if map.len() >= Self::MAX_TRACKED_KEYS {
                if let Some(evict_key) = map.keys().next().cloned() {
                    map.remove(&evict_key);
                }
            }
        }

        let queue = map.entry(key.to_string()).or_default();
        while let Some(&front) = queue.front() {
            if now.saturating_duration_since(front) >= rule.window {
                queue.pop_front();
            } else {
                break;
            }
        }

        if queue.len() >= rule.max_attempts {
            let wait_secs = queue
                .front()
                .map(|&oldest| {
                    let elapsed = now.saturating_duration_since(oldest);
                    rule.window.saturating_sub(elapsed).as_secs().max(1)
                })
                .unwrap_or(1);
            return Err(wait_secs);
        }

        queue.push_back(now);
        Ok(())
    }
}

/// Shared runtime controller holding cached settings, outbound policy reload handle, rate limiter, and scheduler notify.
#[derive(Debug)]
pub struct SettingsRuntime {
    snapshot: RwLock<RuntimeSettingsSnapshot>,
    dynamic_outbound: Option<Arc<DynamicServerOutboundPolicy>>,
    login_limiter: LoginRateLimiter,
    scheduler_notify: Arc<Notify>,
    disabled_sqlite_root: PathBuf,
}

impl SettingsRuntime {
    /// Creates a new [`SettingsRuntime`] bound to an optional hot-reloadable outbound policy.
    #[must_use]
    pub fn new(
        dynamic_outbound: Option<Arc<DynamicServerOutboundPolicy>>,
        disabled_sqlite_root: PathBuf,
    ) -> Self {
        Self {
            snapshot: RwLock::new(RuntimeSettingsSnapshot::default()),
            dynamic_outbound,
            login_limiter: LoginRateLimiter::new(),
            scheduler_notify: Arc::new(Notify::new()),
            disabled_sqlite_root,
        }
    }

    /// Returns a cloned copy of the active [`RuntimeSettingsSnapshot`].
    #[must_use]
    pub fn snapshot(&self) -> RuntimeSettingsSnapshot {
        self.snapshot
            .read()
            .map(|g| g.clone())
            .unwrap_or_else(|e| e.into_inner().clone())
    }

    /// Returns the background scheduler wakeup handle.
    #[must_use]
    pub fn scheduler_notify(&self) -> Arc<Notify> {
        Arc::clone(&self.scheduler_notify)
    }

    /// Checks and records a login attempt for `client_ip`.
    pub fn check_login_rate_limit(&self, client_ip: Option<&str>) -> Result<(), u64> {
        let key = client_ip
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("unknown");
        let rule = self.snapshot().login_rate_limit;
        self.login_limiter.check_and_record(key, rule)
    }

    /// Checks and records a desktop PKCE exchange attempt (30/min per IP, reusing `login_limiter`).
    pub fn check_desktop_exchange_rate_limit(&self, client_ip: Option<&str>) -> Result<(), u64> {
        let ip = client_ip
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("unknown");
        let key = format!("desktop_exchange:{ip}");
        let rule = LoginRateLimitRule {
            max_attempts: 30,
            window: Duration::from_secs(60),
        };
        self.login_limiter.check_and_record(&key, rule)
    }

    /// Computes the effective JWT TTL in seconds (`env` override wins over `jwt_expires_min`).
    #[must_use]
    pub fn effective_jwt_ttl_secs(&self, config: &ServerConfig) -> u64 {
        if config.jwt_ttl_from_env {
            return config.jwt_ttl_secs;
        }
        self.snapshot().jwt_expires_min.saturating_mul(60).max(60)
    }

    /// Reloads all settings from PostgreSQL and propagates updates to outbound policy, SQLite root, and schedulers.
    pub async fn reload_from_db(
        &self,
        pool: &PgPool,
        config: &ServerConfig,
        bank_manager: &BankConnectorManager,
    ) -> Result<RuntimeSettingsSnapshot, ServerError> {
        let rows: Vec<(String, Option<String>)> = sqlx::query_as(
            "SELECT key, value_text FROM simmock_system_settings WHERE is_secret = FALSE",
        )
        .fetch_all(pool)
        .await?;

        let mut map = HashMap::with_capacity(rows.len());
        for (k, v_opt) in rows {
            if let Some(v) = v_opt {
                map.insert(k, v);
            }
        }

        let snap = RuntimeSettingsSnapshot::from_db_rows(&map, config);
        {
            let mut guard = self.snapshot.write().unwrap_or_else(|e| e.into_inner());
            *guard = snap.clone();
        }

        if let Some(ref dynamic) = self.dynamic_outbound {
            dynamic.reload(snap.to_outbound_rules());
        }

        let target_sqlite_root = snap
            .sqlite_data_dir
            .as_deref()
            .filter(|s| !s.is_empty())
            .map_or_else(|| self.disabled_sqlite_root.clone(), PathBuf::from);
        bank_manager.update_sqlite_root(Some(target_sqlite_root)).await;

        self.scheduler_notify.notify_waiters();
        Ok(snap)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use super::*;

    #[test]
    fn registry_contains_all_30_unique_settings_with_bilingual_labels() {
        assert_eq!(SETTING_DEFS.len(), 30);
        let mut keys = HashSet::new();
        for def in SETTING_DEFS {
            assert!(keys.insert(def.key), "duplicate setting key {}", def.key);
            assert!(!def.label.is_empty());
            assert!(!def.label_en.is_empty());
            assert!(!def.description.is_empty());
            assert!(!def.description_en.is_empty());
            assert!(!def.group.is_empty());
            assert!(!def.group_en.is_empty());
            assert_ne!(def.group, "资源限制");
            assert_ne!(def.group, "AI 图片");
        }
    }

    #[test]
    fn validators_accept_valid_inputs_and_reject_invalid_values() {
        let bool_def = find_setting_def("outbound_allow_private").unwrap();
        assert_eq!(
            validate_and_normalize_registered_value(bool_def, "YES").unwrap(),
            "true"
        );
        assert!(validate_and_normalize_registered_value(bool_def, "maybe").is_err());

        let int_def = find_setting_def("asset_max_file_mb").unwrap();
        assert_eq!(
            validate_and_normalize_registered_value(int_def, "32").unwrap(),
            "32"
        );
        assert!(validate_and_normalize_registered_value(int_def, "33").is_err());

        let allow_def = find_setting_def("outbound_allowlist").unwrap();
        assert_eq!(
            validate_and_normalize_registered_value(allow_def, "127.0.0.1:11434, [::1]:8080")
                .unwrap(),
            "127.0.0.1:11434, [::1]:8080"
        );
        assert!(validate_and_normalize_registered_value(allow_def, "0.0.0.0/0").is_err());

        let rate_def = find_setting_def("login_rate_limit").unwrap();
        assert_eq!(
            validate_and_normalize_registered_value(rate_def, "15 / MINUTE").unwrap(),
            "15/minute"
        );
        assert!(validate_and_normalize_registered_value(rate_def, "0/minute").is_err());
        assert!(validate_and_normalize_registered_value(rate_def, "5/week").is_err());

        let bucket_def = find_setting_def("storage_s3_bucket").unwrap();
        assert_eq!(
            validate_and_normalize_registered_value(bucket_def, "simmock-assets").unwrap(),
            "simmock-assets"
        );
        assert!(validate_and_normalize_registered_value(bucket_def, "BadBucket").is_err());

        let prefix_def = find_setting_def("storage_s3_path_prefix").unwrap();
        assert_eq!(
            validate_and_normalize_registered_value(prefix_def, "/simmock/prod/").unwrap(),
            "simmock/prod"
        );
        assert!(validate_and_normalize_registered_value(prefix_def, "a/../b").is_err());
    }

    #[test]
    fn login_rate_limiter_enforces_ceiling_and_isolates_ips() {
        let limiter = LoginRateLimiter::new();
        let rule = LoginRateLimitRule {
            max_attempts: 2,
            window: Duration::from_secs(60),
        };
        assert!(limiter.check_and_record("1.2.3.4", rule).is_ok());
        assert!(limiter.check_and_record("1.2.3.4", rule).is_ok());
        assert!(limiter.check_and_record("1.2.3.4", rule).is_err());
        assert!(limiter.check_and_record("5.6.7.8", rule).is_ok());
    }

    #[tokio::test]
    async fn dynamic_server_outbound_policy_reloads_rules_atomically() {
        let policy = DynamicServerOutboundPolicy::new();
        let target = Url::parse("http://127.0.0.1:11434/api/tags").unwrap();
        let ctx = OutboundContext::default();

        assert!(policy.check_url(&target, &ctx).await.is_err());

        policy.reload(ServerOutboundRules {
            allow_private: true,
            allowlist: parse_outbound_rules("127.0.0.1:11434").unwrap(),
            denylist: vec![],
        });
        assert!(policy.check_url(&target, &ctx).await.is_ok());

        policy.reload(ServerOutboundRules {
            allow_private: true,
            allowlist: parse_outbound_rules("127.0.0.1:11434").unwrap(),
            denylist: parse_outbound_rules("127.0.0.1:11434").unwrap(),
        });
        assert!(policy.check_url(&target, &ctx).await.is_err());
    }

    #[test]
    fn outbound_rules_resilient_parser_skips_single_bad_entry_without_wiping_denylist() {
        let snap = RuntimeSettingsSnapshot {
            outbound_allow_private: false,
            outbound_allowlist_raw: "bad_entry_$$$, api.example.com".to_string(),
            outbound_denylist_raw: "0.0.0.0/0, 198.51.100.10".to_string(),
            ..RuntimeSettingsSnapshot::default()
        };
        let rules = snap.to_outbound_rules();
        assert_eq!(rules.allowlist.len(), 1);
        assert_eq!(rules.allowlist[0].raw, "api.example.com");
        assert_eq!(rules.denylist.len(), 1);
        assert_eq!(rules.denylist[0].raw, "198.51.100.10");
    }
}
