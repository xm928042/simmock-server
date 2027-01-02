use std::fmt;
use std::path::PathBuf;

use simmock_template::IpCidr;
use url::Url;

use crate::error::ServerError;

/// Default HTTP listen address when `SIMMOCK_BIND_ADDR` is not configured.
pub const DEFAULT_BIND_ADDR: &str = "0.0.0.0:8000";

/// Default JWT lifetime in seconds (24 hours).
pub const DEFAULT_JWT_TTL_SECS: u64 = 86_400;

/// Default PostgreSQL connection pool size.
pub const DEFAULT_MAX_DB_CONNECTIONS: u32 = 20;

/// Controls exposure of the built-in Web AI assistant UI and LLM endpoints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WebAiAssistantMode {
    /// Full built-in Web AI assistant (shares in-process `McpCapabilityEngine`).
    #[default]
    Full,
    /// Offline non-LLM diagnostics and template validation only (zero provider keys needed).
    Lite,
    /// Built-in Web AI assistant disabled; users connect local coding agents via `/mcp`.
    Disabled,
}

impl WebAiAssistantMode {
    /// Canonical lowercase identifier exposed to the frontend and config APIs.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Lite => "lite",
            Self::Disabled => "disabled",
        }
    }

    /// Parses `SIMMOCK_WEB_AI_ASSISTANT_MODE` strictly.
    pub fn parse(raw: &str) -> Result<Self, ServerError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "full" => Ok(Self::Full),
            "lite" => Ok(Self::Lite),
            "disabled" | "off" => Ok(Self::Disabled),
            other => Err(ServerError::config_invalid(
                format!("SIMMOCK_WEB_AI_ASSISTANT_MODE 取值无效：`{other}`（支持 full / lite / disabled）"),
                format!("Invalid SIMMOCK_WEB_AI_ASSISTANT_MODE `{other}` (expected full, lite, or disabled)"),
            )),
        }
    }
}

/// Validated runtime configuration for SimMock Server.
#[derive(Clone)]
pub struct ServerConfig {
    pub database_url: String,
    pub bind_addr: String,
    pub jwt_secret: String,
    pub master_key: String,
    pub jwt_ttl_secs: u64,
    pub jwt_ttl_from_env: bool,
    pub max_db_connections: u32,
    pub static_dir: Option<PathBuf>,
    pub storage_dir: PathBuf,
    pub trusted_proxies: Vec<IpCidr>,
    pub public_llms_txt: bool,
    pub mcp_enabled: bool,
    pub mcp_default_profile: String,
    pub mcp_allow_destructive_writes: bool,
    pub mcp_enable_bank_execute: bool,
    pub web_ai_assistant_mode: WebAiAssistantMode,
}

impl fmt::Debug for ServerConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServerConfig")
            .field("database_url", &redact_database_url(&self.database_url))
            .field("bind_addr", &self.bind_addr)
            .field("jwt_secret", &"[REDACTED]")
            .field("master_key", &"[REDACTED]")
            .field("jwt_ttl_secs", &self.jwt_ttl_secs)
            .field("jwt_ttl_from_env", &self.jwt_ttl_from_env)
            .field("max_db_connections", &self.max_db_connections)
            .field("static_dir", &self.static_dir)
            .field("storage_dir", &self.storage_dir)
            .field("trusted_proxies_count", &self.trusted_proxies.len())
            .field("public_llms_txt", &self.public_llms_txt)
            .field("mcp_enabled", &self.mcp_enabled)
            .field("mcp_default_profile", &self.mcp_default_profile)
            .field("mcp_allow_destructive_writes", &self.mcp_allow_destructive_writes)
            .field("mcp_enable_bank_execute", &self.mcp_enable_bank_execute)
            .field("web_ai_assistant_mode", &self.web_ai_assistant_mode.as_str())
            .finish()
    }
}

fn redact_database_url(raw: &str) -> String {
    match Url::parse(raw) {
        Ok(mut url) => {
            if url.password().is_some() {
                let _ = url.set_password(Some("***"));
            }
            url.to_string()
        }
        Err(_) => "<invalid-url>".to_string(),
    }
}

/// Validates that `database_url` strictly uses the PostgreSQL dialect (`postgres://` or `postgresql://`).
pub fn validate_postgres_url(database_url: &str) -> Result<Url, ServerError> {
    let trimmed = database_url.trim();
    if trimmed.is_empty() {
        return Err(ServerError::invalid_database_dialect("empty"));
    }

    let raw_scheme = trimmed
        .split(':')
        .next()
        .unwrap_or("unknown")
        .trim()
        .to_ascii_lowercase();

    if raw_scheme != "postgres" && raw_scheme != "postgresql" {
        return Err(ServerError::invalid_database_dialect(&raw_scheme));
    }

    let parsed = Url::parse(trimmed).map_err(|_| {
        ServerError::config_invalid(
            "PostgreSQL 数据库连接串格式无效",
            "Invalid PostgreSQL database connection URL format",
        )
    })?;

    let scheme = parsed.scheme().to_ascii_lowercase();
    if scheme != "postgres" && scheme != "postgresql" {
        return Err(ServerError::invalid_database_dialect(&scheme));
    }

    if parsed.host_str().is_none_or(|h| h.trim().is_empty()) {
        return Err(ServerError::config_invalid(
            "PostgreSQL 数据库连接串缺少主机地址",
            "PostgreSQL connection URL is missing host",
        ));
    }

    Ok(parsed)
}

impl ServerConfig {
    /// Constructs and validates a [`ServerConfig`] from explicit parameters.
    pub fn new(
        database_url: impl Into<String>,
        bind_addr: impl Into<String>,
        jwt_secret: impl Into<String>,
        master_key: impl Into<String>,
        jwt_ttl_secs: u64,
        max_db_connections: u32,
    ) -> Result<Self, ServerError> {
        let database_url = database_url.into().trim().to_string();
        validate_postgres_url(&database_url)?;

        let bind_addr = bind_addr.into().trim().to_string();
        if bind_addr.is_empty() {
            return Err(ServerError::config_invalid(
                "服务监听地址 bind_addr 不能为空",
                "Server bind_addr must not be empty",
            ));
        }

        let jwt_secret = jwt_secret.into();
        if jwt_secret.trim().is_empty() {
            return Err(ServerError::config_invalid(
                "JWT 签名密钥 jwt_secret 不能为空",
                "JWT signing secret jwt_secret must not be empty",
            ));
        }

        let master_key = master_key.into();
        if master_key.trim().is_empty() {
            return Err(ServerError::config_invalid(
                "主加密密钥 master_key 不能为空",
                "Master encryption key master_key must not be empty",
            ));
        }

        if jwt_ttl_secs == 0 {
            return Err(ServerError::config_invalid(
                "JWT 有效期 jwt_ttl_secs 必须大于 0",
                "JWT TTL jwt_ttl_secs must be greater than 0",
            ));
        }

        if max_db_connections == 0 {
            return Err(ServerError::config_invalid(
                "数据库连接池大小 max_db_connections 必须大于 0",
                "Database max_db_connections must be greater than 0",
            ));
        }

        Ok(Self {
            database_url,
            bind_addr,
            jwt_secret,
            master_key,
            jwt_ttl_secs,
            jwt_ttl_from_env: false,
            max_db_connections,
            static_dir: None,
            storage_dir: PathBuf::from("./.simmock-storage"),
            trusted_proxies: Vec::new(),
            public_llms_txt: true,
            mcp_enabled: true,
            mcp_default_profile: "assistant-core".to_string(),
            mcp_allow_destructive_writes: false,
            mcp_enable_bank_execute: false,
            web_ai_assistant_mode: WebAiAssistantMode::Full,
        })
    }

    /// Enables or disables the `/mcp` Streamable HTTP endpoint.
    #[must_use]
    pub const fn with_mcp_enabled(mut self, enabled: bool) -> Self {
        self.mcp_enabled = enabled;
        self
    }

    /// Configures the default MCP domain profile (`assistant-core` by default).
    #[must_use]
    pub fn with_mcp_default_profile(mut self, profile: impl Into<String>) -> Self {
        let trimmed = profile.into().trim().to_string();
        self.mcp_default_profile = if trimmed.is_empty() {
            "assistant-core".to_string()
        } else {
            trimmed
        };
        self
    }

    /// Controls whether destructive MCP writes are permitted (`false` by default).
    #[must_use]
    pub const fn with_mcp_allow_destructive_writes(mut self, allow: bool) -> Self {
        self.mcp_allow_destructive_writes = allow;
        self
    }

    /// Controls whether `bank_execute` is permitted on `/mcp` (`false` by default).
    #[must_use]
    pub const fn with_mcp_enable_bank_execute(mut self, allow: bool) -> Self {
        self.mcp_enable_bank_execute = allow;
        self
    }

    /// Configures the built-in Web AI assistant mode.
    #[must_use]
    pub const fn with_web_ai_assistant_mode(mut self, mode: WebAiAssistantMode) -> Self {
        self.web_ai_assistant_mode = mode;
        self
    }

    /// Configures an optional static directory for hosting built Vue SPA assets.
    #[must_use]
    pub fn with_static_dir(mut self, static_dir: impl Into<Option<PathBuf>>) -> Self {
        self.static_dir = static_dir.into();
        self
    }

    /// Marks whether `jwt_ttl_secs` was explicitly pinned via process environment variables.
    #[must_use]
    pub const fn with_jwt_ttl_from_env(mut self, from_env: bool) -> Self {
        self.jwt_ttl_from_env = from_env;
        self
    }

    /// Configures the local disk root directory used by `local` storage backends.
    #[must_use]
    pub fn with_storage_dir(mut self, storage_dir: impl Into<PathBuf>) -> Self {
        self.storage_dir = storage_dir.into();
        self
    }

    /// Configures trusted reverse-proxy IPs/CIDRs permitted to supply `X-Forwarded-For` / `Forwarded`.
    #[must_use]
    pub fn with_trusted_proxies(mut self, trusted_proxies: Vec<IpCidr>) -> Self {
        self.trusted_proxies = trusted_proxies;
        self
    }

    /// Enables or disables public read-only `/llms.txt` documentation endpoints.
    #[must_use]
    pub const fn with_public_llms_txt(mut self, enabled: bool) -> Self {
        self.public_llms_txt = enabled;
        self
    }

    /// Loads configuration from process environment variables.
    pub fn from_env() -> Result<Self, ServerError> {
        let database_url = std::env::var("DATABASE_URL")
            .or_else(|_| std::env::var("SIMMOCK_DATABASE_URL"))
            .map_err(|_| {
                ServerError::config_invalid(
                    "缺少环境变量 DATABASE_URL（仅支持 PostgreSQL）",
                    "Missing DATABASE_URL environment variable (PostgreSQL only)",
                )
            })?;

        let bind_addr = std::env::var("SIMMOCK_BIND_ADDR")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_BIND_ADDR.to_string());

        let jwt_secret = std::env::var("SIMMOCK_JWT_SECRET").map_err(|_| {
            ServerError::config_invalid(
                "缺少环境变量 SIMMOCK_JWT_SECRET",
                "Missing SIMMOCK_JWT_SECRET environment variable",
            )
        })?;

        let master_key = std::env::var("SIMMOCK_MASTER_KEY").map_err(|_| {
            ServerError::config_invalid(
                "缺少环境变量 SIMMOCK_MASTER_KEY",
                "Missing SIMMOCK_MASTER_KEY environment variable",
            )
        })?;

        let (jwt_ttl_secs, jwt_ttl_from_env) = match std::env::var("SIMMOCK_JWT_TTL_SECS") {
            Ok(raw) if !raw.trim().is_empty() => {
                let parsed = raw.trim().parse::<u64>().map_err(|_| {
                    ServerError::config_invalid(
                        "SIMMOCK_JWT_TTL_SECS 必须为正整数",
                        "SIMMOCK_JWT_TTL_SECS must be a positive integer",
                    )
                })?;
                (parsed, true)
            }
            _ => (DEFAULT_JWT_TTL_SECS, false),
        };

        let max_db_connections = match std::env::var("SIMMOCK_MAX_DB_CONNECTIONS") {
            Ok(raw) if !raw.trim().is_empty() => raw.trim().parse::<u32>().map_err(|_| {
                ServerError::config_invalid(
                    "SIMMOCK_MAX_DB_CONNECTIONS 必须为正整数",
                    "SIMMOCK_MAX_DB_CONNECTIONS must be a positive integer",
                )
            })?,
            _ => DEFAULT_MAX_DB_CONNECTIONS,
        };

        let serve_static = std::env::var("SIMMOCK_SERVE_STATIC").ok();
        let raw_static_dir = std::env::var("SIMMOCK_STATIC_DIR").ok();
        let static_dir = parse_static_dir_setting(serve_static.as_deref(), raw_static_dir.as_deref());
        let storage_dir = std::env::var("SIMMOCK_STORAGE_DIR")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map_or_else(|| PathBuf::from("./.simmock-storage"), PathBuf::from);
        let trusted_proxies = match std::env::var("SIMMOCK_TRUSTED_PROXIES") {
            Ok(raw) if !raw.trim().is_empty() => parse_trusted_proxies(&raw)?,
            _ => Vec::new(),
        };
        let public_llms_txt = std::env::var("SIMMOCK_PUBLIC_LLMS_TXT")
            .ok()
            .is_none_or(|raw| {
                !matches!(
                    raw.trim().to_ascii_lowercase().as_str(),
                    "0" | "false" | "no" | "off"
                )
            });
        let mcp_enabled = std::env::var("SIMMOCK_MCP_ENABLED")
            .ok()
            .is_none_or(|raw| {
                !matches!(
                    raw.trim().to_ascii_lowercase().as_str(),
                    "0" | "false" | "no" | "off"
                )
            });
        let mcp_default_profile = std::env::var("SIMMOCK_MCP_DEFAULT_PROFILE")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "assistant-core".to_string());
        let mcp_allow_destructive_writes = std::env::var("SIMMOCK_MCP_ALLOW_DESTRUCTIVE_WRITES")
            .ok()
            .is_some_and(|raw| {
                matches!(
                    raw.trim().to_ascii_lowercase().as_str(),
                    "1" | "true" | "yes" | "on"
                )
            });
        let mcp_enable_bank_execute = std::env::var("SIMMOCK_MCP_ENABLE_BANK_EXECUTE")
            .ok()
            .is_some_and(|raw| {
                matches!(
                    raw.trim().to_ascii_lowercase().as_str(),
                    "1" | "true" | "yes" | "on"
                )
            });
        let web_ai_assistant_mode = match std::env::var("SIMMOCK_WEB_AI_ASSISTANT_MODE") {
            Ok(raw) => WebAiAssistantMode::parse(&raw)?,
            Err(_) => WebAiAssistantMode::Full,
        };

        Self::new(
            database_url,
            bind_addr,
            jwt_secret,
            master_key,
            jwt_ttl_secs,
            max_db_connections,
        )
        .map(|cfg| {
            cfg.with_static_dir(static_dir)
                .with_jwt_ttl_from_env(jwt_ttl_from_env)
                .with_storage_dir(storage_dir)
                .with_trusted_proxies(trusted_proxies)
                .with_public_llms_txt(public_llms_txt)
                .with_mcp_enabled(mcp_enabled)
                .with_mcp_default_profile(mcp_default_profile)
                .with_mcp_allow_destructive_writes(mcp_allow_destructive_writes)
                .with_mcp_enable_bank_execute(mcp_enable_bank_execute)
                .with_web_ai_assistant_mode(web_ai_assistant_mode)
        })
    }
}

/// Parses comma/whitespace-separated IP or CIDR strings from `SIMMOCK_TRUSTED_PROXIES`.
pub fn parse_trusted_proxies(raw: &str) -> Result<Vec<IpCidr>, ServerError> {
    let mut out = Vec::new();
    for token in raw.split(|c: char| matches!(c, ',' | ';' | '\n' | '\r') || c.is_whitespace()) {
        let trimmed = token.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(cidr) = IpCidr::parse(trimmed) {
            out.push(cidr);
            continue;
        }
        if let Ok(ip) = trimmed.parse::<std::net::IpAddr>() {
            let prefix = match ip {
                std::net::IpAddr::V4(_) => 32,
                std::net::IpAddr::V6(_) => 128,
            };
            let cidr = IpCidr::new(ip, prefix).map_err(|err| {
                ServerError::config_invalid(err.zh, err.en)
            })?;
            out.push(cidr);
            continue;
        }
        return Err(ServerError::config_invalid(
            format!("SIMMOCK_TRUSTED_PROXIES 包含无效条目 `{trimmed}`"),
            format!("SIMMOCK_TRUSTED_PROXIES contains invalid entry `{trimmed}`"),
        ));
    }
    Ok(out)
}

fn parse_static_dir_setting(
    serve_static: Option<&str>,
    raw_static_dir: Option<&str>,
) -> Option<PathBuf> {
    let enabled = serve_static
        .map(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "false" | "0" | "no"))
        .unwrap_or(true);
    if !enabled {
        return None;
    }
    raw_static_dir
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_postgres_and_postgresql_urls() {
        let u1 = validate_postgres_url("postgres://simmock:secret@127.0.0.1:5432/simmock")
            .expect("postgres:// should be valid");
        assert_eq!(u1.scheme(), "postgres");

        let u2 = validate_postgres_url("postgresql://simmock:secret@localhost:5432/simmock")
            .expect("postgresql:// should be valid");
        assert_eq!(u2.scheme(), "postgresql");
    }

    #[test]
    fn static_dir_env_parser_respects_flag_and_blank_values() {
        assert_eq!(
            parse_static_dir_setting(None, Some("/app/static")),
            Some(PathBuf::from("/app/static"))
        );
        assert_eq!(
            parse_static_dir_setting(Some("true"), Some(" /app/static ")),
            Some(PathBuf::from("/app/static"))
        );
        assert_eq!(parse_static_dir_setting(Some("false"), Some("/app/static")), None);
        assert_eq!(parse_static_dir_setting(Some("0"), Some("/app/static")), None);
        assert_eq!(parse_static_dir_setting(Some("true"), Some("   ")), None);
    }

    #[test]
    fn trusted_proxies_parser_accepts_ips_and_cidrs_and_rejects_garbage() {
        let parsed = parse_trusted_proxies("127.0.0.1, 10.0.0.0/8\n::1 fc00::/7")
            .expect("valid trusted proxies");
        assert_eq!(parsed.len(), 4);
        assert!(parsed[0].contains("127.0.0.1".parse().unwrap()));
        assert!(parsed[1].contains("10.20.30.40".parse().unwrap()));
        assert!(parse_trusted_proxies("not-an-ip/24").is_err());
    }

    #[test]
    fn rejects_non_postgres_dialects() {
        let cases = [
            "sqlite:///tmp/test.db",
            "sqlite::memory:",
            "mysql://root:root@127.0.0.1:3306/simmock",
            "mysql+aiomysql://root:root@127.0.0.1:3306/simmock",
            "",
            "   ",
            "http://localhost:5432/simmock",
        ];

        for raw in cases {
            let err = validate_postgres_url(raw).expect_err("non-postgres URL must fail");
            assert_eq!(
                err.code, "server.invalid_database_dialect",
                "failed on {raw}"
            );
        }
    }

    #[test]
    fn server_config_debug_redacts_secrets() {
        let cfg = ServerConfig::new(
            "postgres://simmock:super_secret_pw@127.0.0.1:5432/simmock",
            "127.0.0.1:8000",
            "jwt-secret-value",
            "master-key-value",
            3600,
            10,
        )
        .expect("valid config");

        let dbg = format!("{cfg:?}");
        assert!(!dbg.contains("super_secret_pw"));
        assert!(!dbg.contains("jwt-secret-value"));
        assert!(!dbg.contains("master-key-value"));
        assert!(dbg.contains("[REDACTED]"));
    }

    #[test]
    fn server_config_rejects_invalid_fields() {
        assert_eq!(
            ServerConfig::new(
                "sqlite:///tmp/a.db",
                "127.0.0.1:8000",
                "jwt",
                "mk",
                60,
                5
            )
            .unwrap_err()
            .code,
            "server.invalid_database_dialect"
        );
        assert_eq!(
            ServerConfig::new(
                "postgres://u:p@127.0.0.1:5432/db",
                "",
                "jwt",
                "mk",
                60,
                5
            )
            .unwrap_err()
            .code,
            "server.config_invalid"
        );
        assert_eq!(
            ServerConfig::new(
                "postgres://u:p@127.0.0.1:5432/db",
                "127.0.0.1:8000",
                "",
                "mk",
                60,
                5
            )
            .unwrap_err()
            .code,
            "server.config_invalid"
        );
        assert_eq!(
            ServerConfig::new(
                "postgres://u:p@127.0.0.1:5432/db",
                "127.0.0.1:8000",
                "jwt",
                "",
                60,
                5
            )
            .unwrap_err()
            .code,
            "server.config_invalid"
        );
        assert_eq!(
            ServerConfig::new(
                "postgres://u:p@127.0.0.1:5432/db",
                "127.0.0.1:8000",
                "jwt",
                "mk",
                0,
                5
            )
            .unwrap_err()
            .code,
            "server.config_invalid"
        );
    }

    #[test]
    fn web_ai_assistant_mode_and_mcp_defaults() {
        assert_eq!(WebAiAssistantMode::parse("").unwrap(), WebAiAssistantMode::Full);
        assert_eq!(WebAiAssistantMode::parse("FULL").unwrap(), WebAiAssistantMode::Full);
        assert_eq!(WebAiAssistantMode::parse("lite").unwrap(), WebAiAssistantMode::Lite);
        assert_eq!(WebAiAssistantMode::parse("disabled").unwrap(), WebAiAssistantMode::Disabled);
        assert_eq!(WebAiAssistantMode::parse("off").unwrap(), WebAiAssistantMode::Disabled);
        assert_eq!(
            WebAiAssistantMode::parse("auto").unwrap_err().code,
            "server.config_invalid"
        );

        let cfg = ServerConfig::new(
            "postgres://u:p@127.0.0.1:5432/db",
            "127.0.0.1:8000",
            "jwt",
            "mk",
            60,
            5,
        )
        .expect("valid config");
        assert!(cfg.mcp_enabled);
        assert_eq!(cfg.mcp_default_profile, "assistant-core");
        assert!(!cfg.mcp_allow_destructive_writes);
        assert!(!cfg.mcp_enable_bank_execute);
        assert_eq!(cfg.web_ai_assistant_mode, WebAiAssistantMode::Full);

        let updated = cfg
            .with_mcp_enabled(false)
            .with_mcp_default_profile("readonly")
            .with_mcp_allow_destructive_writes(true)
            .with_mcp_enable_bank_execute(true)
            .with_web_ai_assistant_mode(WebAiAssistantMode::Lite);
        assert!(!updated.mcp_enabled);
        assert_eq!(updated.mcp_default_profile, "readonly");
        assert!(updated.mcp_allow_destructive_writes);
        assert!(updated.mcp_enable_bank_execute);
        assert_eq!(updated.web_ai_assistant_mode, WebAiAssistantMode::Lite);
        let dbg = format!("{updated:?}");
        assert!(dbg.contains("mcp_enabled: false"));
        assert!(dbg.contains("web_ai_assistant_mode: \"lite\""));
    }
}
