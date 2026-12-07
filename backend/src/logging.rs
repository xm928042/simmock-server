use std::collections::HashMap;
use std::fmt;
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, Once};

use chrono::{SecondsFormat, Utc};
use serde_json::{Map, Value};
use tracing::field::{Field, Visit};
use tracing::level_filters::LevelFilter;
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Metadata, Subscriber};

use crate::crypto;

static INIT_ONCE: Once = Once::new();

#[derive(Debug, Clone)]
struct TargetRule {
    target: String,
    level: LevelFilter,
}

#[derive(Debug, Clone)]
struct FilterConfig {
    default_level: LevelFilter,
    rules: Vec<TargetRule>,
}

impl FilterConfig {
    fn from_env() -> Self {
        let raw = std::env::var("RUST_LOG").unwrap_or_else(|_| "info".to_string());
        Self::parse(&raw)
    }

    fn parse(raw: &str) -> Self {
        let mut default_level = LevelFilter::INFO;
        let mut rules = Vec::new();

        for directive in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            if let Some((target, level_str)) = directive.split_once('=') {
                let target_trimmed = target.trim();
                if let Some(level) = parse_level_filter(level_str.trim()) {
                    if !target_trimmed.is_empty() {
                        rules.push(TargetRule {
                            target: target_trimmed.to_string(),
                            level,
                        });
                    }
                }
            } else if let Some(level) = parse_level_filter(directive) {
                default_level = level;
            }
        }

        // Most specific (longest) target prefix first.
        rules.sort_by_key(|a| std::cmp::Reverse(a.target.len()));
        Self {
            default_level,
            rules,
        }
    }

    fn max_level_hint(&self) -> LevelFilter {
        let mut max_level = self.default_level;
        for rule in &self.rules {
            if rule.level > max_level {
                max_level = rule.level;
            }
        }
        max_level
    }

    fn effective_level(&self, target: &str) -> LevelFilter {
        for rule in &self.rules {
            if target == rule.target
                || target
                    .strip_prefix(&rule.target)
                    .is_some_and(|rest| rest.starts_with("::"))
            {
                return rule.level;
            }
        }
        self.default_level
    }

    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        let max_allowed = self.effective_level(metadata.target());
        LevelFilter::from_level(*metadata.level()) <= max_allowed
    }
}

fn parse_level_filter(raw: &str) -> Option<LevelFilter> {
    match raw.to_ascii_lowercase().as_str() {
        "off" => Some(LevelFilter::OFF),
        "error" => Some(LevelFilter::ERROR),
        "warn" | "warning" => Some(LevelFilter::WARN),
        "info" => Some(LevelFilter::INFO),
        "debug" => Some(LevelFilter::DEBUG),
        "trace" => Some(LevelFilter::TRACE),
        _ => None,
    }
}

fn is_sensitive_log_field(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "token_prefix" | "token_id" | "token_version" | "token_type" | "request_id"
    ) {
        return false;
    }
    lower.contains("authorization")
        || lower.contains("password")
        || lower.contains("passwd")
        || lower.contains("secret")
        || lower.contains("master_key")
        || lower.contains("jwt_secret")
        || lower.contains("api_key")
        || lower.contains("ciphertext")
        || lower == "token"
        || lower.ends_with("_token")
        || lower == "bearer"
        || lower == "credential"
}

struct JsonFieldVisitor {
    message: Option<String>,
    fields: Map<String, Value>,
}

impl JsonFieldVisitor {
    fn new() -> Self {
        Self {
            message: None,
            fields: Map::new(),
        }
    }

    fn record_string_value(&mut self, field_name: &str, raw: &str) {
        let sanitized = if is_sensitive_log_field(field_name) {
            "[REDACTED]".to_string()
        } else {
            crypto::scrub_secrets(raw)
        };
        if field_name == "message" {
            self.message = Some(sanitized);
        } else {
            self.fields
                .insert(field_name.to_string(), Value::String(sanitized));
        }
    }
}

impl Visit for JsonFieldVisitor {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.record_string_value(field.name(), value);
    }

    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        let formatted = format!("{value:?}");
        self.record_string_value(field.name(), &formatted);
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        if is_sensitive_log_field(field.name()) {
            self.fields
                .insert(field.name().to_string(), Value::String("[REDACTED]".to_string()));
        } else {
            self.fields
                .insert(field.name().to_string(), Value::Number(value.into()));
        }
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        if is_sensitive_log_field(field.name()) {
            self.fields
                .insert(field.name().to_string(), Value::String("[REDACTED]".to_string()));
        } else {
            self.fields
                .insert(field.name().to_string(), Value::Number(value.into()));
        }
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.fields
            .insert(field.name().to_string(), Value::Bool(value));
    }

    fn record_f64(&mut self, field: &Field, value: f64) {
        if is_sensitive_log_field(field.name()) {
            self.fields
                .insert(field.name().to_string(), Value::String("[REDACTED]".to_string()));
        } else if let Some(num) = serde_json::Number::from_f64(value) {
            self.fields.insert(field.name().to_string(), Value::Number(num));
        }
    }

    fn record_error(&mut self, field: &Field, value: &(dyn std::error::Error + 'static)) {
        self.record_string_value(field.name(), &value.to_string());
    }
}

/// Lightweight structured JSON stderr subscriber with secret scrubbing and `RUST_LOG` filtering.
struct StructuredStderrSubscriber {
    filter: FilterConfig,
    next_span_id: AtomicU64,
    spans: Mutex<HashMap<u64, String>>,
}

impl StructuredStderrSubscriber {
    fn new(filter: FilterConfig) -> Self {
        Self {
            filter,
            next_span_id: AtomicU64::new(1),
            spans: Mutex::new(HashMap::new()),
        }
    }
}

impl Subscriber for StructuredStderrSubscriber {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        self.filter.enabled(metadata)
    }

    fn max_level_hint(&self) -> Option<LevelFilter> {
        Some(self.filter.max_level_hint())
    }

    fn new_span(&self, span: &Attributes<'_>) -> Id {
        let raw_id = self.next_span_id.fetch_add(1, Ordering::Relaxed);
        let id_val = if raw_id == 0 { 1 } else { raw_id };
        if let Ok(mut guard) = self.spans.lock() {
            guard.insert(id_val, span.metadata().name().to_string());
        }
        Id::from_u64(id_val)
    }

    fn record(&self, _span: &Id, _values: &Record<'_>) {}

    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let meta = event.metadata();
        if !self.enabled(meta) {
            return;
        }

        let mut visitor = JsonFieldVisitor::new();
        event.record(&mut visitor);

        let mut line = Map::new();
        line.insert(
            "ts".to_string(),
            Value::String(Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)),
        );
        line.insert("level".to_string(), Value::String(meta.level().to_string()));
        line.insert("target".to_string(), Value::String(meta.target().to_string()));
        if let Some(msg) = visitor.message {
            line.insert("message".to_string(), Value::String(msg));
        }
        if !visitor.fields.is_empty() {
            line.insert("fields".to_string(), Value::Object(visitor.fields));
        }

        if let Ok(serialized) = serde_json::to_string(&Value::Object(line)) {
            let mut stderr = std::io::stderr().lock();
            let _ = writeln!(stderr, "{serialized}");
        }
    }

    fn enter(&self, _span: &Id) {}

    fn exit(&self, _span: &Id) {}

    fn try_close(&self, id: Id) -> bool {
        if let Ok(mut guard) = self.spans.lock() {
            guard.remove(&id.into_u64());
        }
        true
    }
}

/// Initializes the global structured stderr `tracing` subscriber idempotently.
pub fn init_tracing() {
    INIT_ONCE.call_once(|| {
        let filter = FilterConfig::from_env();
        let subscriber = StructuredStderrSubscriber::new(filter);
        let _ = tracing::subscriber::set_global_default(subscriber);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_config_parses_global_and_target_directives() {
        let cfg = FilterConfig::parse("warn,simmock_server=debug,simmock_server::db=trace");
        assert_eq!(cfg.default_level, LevelFilter::WARN);
        assert_eq!(
            cfg.effective_level("simmock_server::http_app"),
            LevelFilter::DEBUG
        );
        assert_eq!(cfg.effective_level("simmock_server::db"), LevelFilter::TRACE);
        assert_eq!(cfg.effective_level("sqlx::query"), LevelFilter::WARN);
    }

    #[test]
    fn log_field_sanitizer_redacts_secrets_and_preserves_safe_metadata() {
        let mut visitor = JsonFieldVisitor::new();
        assert!(is_sensitive_log_field("authorization"));
        assert!(is_sensitive_log_field("access_token"));
        assert!(!is_sensitive_log_field("token_prefix"));
        assert!(!is_sensitive_log_field("request_id"));

        visitor.record_string_value("authorization", "Bearer smp_secret_1234567890123456");
        visitor.record_string_value("note", "token Bearer smp_secret_1234567890123456");
        assert_eq!(visitor.fields["authorization"], "[REDACTED]");
        assert_eq!(visitor.fields["note"], "token Bearer [REDACTED]");
    }
}
