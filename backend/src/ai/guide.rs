use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde_json::Value;
use simmock_faker::{method_catalog, EMBEDDED_LOCALES};
use simmock_template::builtin_function_catalog;

/// Compiled-in canonical template syntax and empty-preview fallback guide.
pub const TEMPLATE_SYNTAX_GUIDE: &str =
    include_str!("../../../docs/ai-guide/template-syntax.md");

const EMBEDDED_PROTOCOL_GRAPHQL: &str =
    include_str!("../../../docs/ai-guide/protocol-graphql.md");
const EMBEDDED_PROTOCOL_SSE: &str = include_str!("../../../docs/ai-guide/protocol-sse.md");
const EMBEDDED_PROTOCOL_WS: &str = include_str!("../../../docs/ai-guide/protocol-ws.md");
const EMBEDDED_PROTOCOL_GRPC: &str = include_str!("../../../docs/ai-guide/protocol-grpc.md");
const EMBEDDED_WORKFLOW_ORCHESTRATION: &str =
    include_str!("../../../docs/ai-guide/workflow-orchestration.md");
const EMBEDDED_LOG_DIAGNOSIS: &str = include_str!("../../../docs/ai-guide/log-diagnosis.md");
const EMBEDDED_DATA_BANK_AND_STEPS: &str =
    include_str!("../../../docs/ai-guide/data-bank-and-steps.md");

/// Non-HTTP protocols backed by dedicated AI guide cards.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ProtocolKind {
    Graphql,
    Sse,
    WebSocket,
    Grpc,
}

impl ProtocolKind {
    /// Canonical protocol identifier.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Graphql => "graphql",
            Self::Sse => "sse",
            Self::WebSocket => "websocket",
            Self::Grpc => "grpc",
        }
    }

    /// Public guide card filename inside `docs/ai-guide/`.
    #[must_use]
    pub const fn filename(self) -> &'static str {
        match self {
            Self::Graphql => "protocol-graphql.md",
            Self::Sse => "protocol-sse.md",
            Self::WebSocket => "protocol-ws.md",
            Self::Grpc => "protocol-grpc.md",
        }
    }
}

/// Signals controlling which modular AI guide cards are assembled for a prompt.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct GuideIntent {
    pub include_template_syntax: bool,
    pub include_orchestration: bool,
    pub include_log_diagnosis: bool,
    pub include_data_bank: bool,
    pub protocols: BTreeSet<ProtocolKind>,
}

#[derive(Debug)]
struct GuideCorpus {
    template_syntax: String,
    protocol_graphql: String,
    protocol_sse: String,
    protocol_ws: String,
    protocol_grpc: String,
    workflow_orchestration: String,
    log_diagnosis: String,
    data_bank_and_steps: String,
}

fn guide_candidates(filename: &str) -> [PathBuf; 4] {
    [
        Path::new("/app/docs/ai-guide").join(filename),
        Path::new("docs/ai-guide").join(filename),
        Path::new("../docs/ai-guide").join(filename),
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../docs/ai-guide")
            .join(filename),
    ]
}

fn load_guide_file(filename: &str, embedded: &str) -> String {
    guide_candidates(filename)
        .iter()
        .find_map(|path| std::fs::read_to_string(path).ok())
        .filter(|content| !content.trim().is_empty())
        .unwrap_or_else(|| embedded.to_string())
}

fn corpus() -> &'static GuideCorpus {
    static CORPUS: OnceLock<GuideCorpus> = OnceLock::new();
    CORPUS.get_or_init(|| GuideCorpus {
        template_syntax: load_guide_file("template-syntax.md", TEMPLATE_SYNTAX_GUIDE),
        protocol_graphql: load_guide_file("protocol-graphql.md", EMBEDDED_PROTOCOL_GRAPHQL),
        protocol_sse: load_guide_file("protocol-sse.md", EMBEDDED_PROTOCOL_SSE),
        protocol_ws: load_guide_file("protocol-ws.md", EMBEDDED_PROTOCOL_WS),
        protocol_grpc: load_guide_file("protocol-grpc.md", EMBEDDED_PROTOCOL_GRPC),
        workflow_orchestration: load_guide_file(
            "workflow-orchestration.md",
            EMBEDDED_WORKFLOW_ORCHESTRATION,
        ),
        log_diagnosis: load_guide_file("log-diagnosis.md", EMBEDDED_LOG_DIAGNOSIS),
        data_bank_and_steps: load_guide_file(
            "data-bank-and-steps.md",
            EMBEDDED_DATA_BANK_AND_STEPS,
        ),
    })
}

/// Returns the canonical template syntax guide card.
#[must_use]
pub fn template_syntax_guide() -> &'static str {
    &corpus().template_syntax
}

/// Returns the dedicated protocol guide card for the given protocol.
#[must_use]
pub fn protocol_guide(kind: ProtocolKind) -> &'static str {
    let c = corpus();
    match kind {
        ProtocolKind::Graphql => &c.protocol_graphql,
        ProtocolKind::Sse => &c.protocol_sse,
        ProtocolKind::WebSocket => &c.protocol_ws,
        ProtocolKind::Grpc => &c.protocol_grpc,
    }
}

/// Returns the server-internal workflow orchestration guide card.
#[must_use]
pub fn workflow_orchestration_guide() -> &'static str {
    &corpus().workflow_orchestration
}

/// Returns the server-internal call-log diagnosis guide card.
#[must_use]
pub fn log_diagnosis_guide() -> &'static str {
    &corpus().log_diagnosis
}

/// Returns the server-internal Data Bank and scenario-steps guide card.
#[must_use]
pub fn data_bank_and_steps_guide() -> &'static str {
    &corpus().data_bank_and_steps
}

/// Parses a protocol string (`graphql`/`gql`, `sse`, `ws`/`websocket`, `grpc`).
#[must_use]
pub fn parse_protocol_name(raw: &str) -> Option<ProtocolKind> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "graphql" | "gql" => Some(ProtocolKind::Graphql),
        "sse" => Some(ProtocolKind::Sse),
        "ws" | "websocket" => Some(ProtocolKind::WebSocket),
        "grpc" => Some(ProtocolKind::Grpc),
        _ => None,
    }
}

fn contains_ascii_word(haystack_lower: &str, needle_lower: &str) -> bool {
    if needle_lower.is_empty() {
        return false;
    }
    let bytes = haystack_lower.as_bytes();
    let needle_bytes = needle_lower.as_bytes();
    let mut start = 0usize;
    while let Some(pos) = haystack_lower[start..].find(needle_lower) {
        let abs = start + pos;
        let left_ok = abs == 0 || !bytes[abs - 1].is_ascii_alphanumeric();
        let right = abs + needle_bytes.len();
        let right_ok = right >= bytes.len() || !bytes[right].is_ascii_alphanumeric();
        if left_ok && right_ok {
            return true;
        }
        start = abs + 1;
    }
    false
}

/// Signal 1: Detects non-HTTP protocol intent from bilingual user/prompt text.
#[must_use]
pub fn detect_protocols_from_text(text: &str) -> BTreeSet<ProtocolKind> {
    let mut out = BTreeSet::new();
    let lower = text.to_ascii_lowercase();
    if lower.contains("graphql")
        || contains_ascii_word(&lower, "gql")
        || contains_ascii_word(&lower, "mutation")
    {
        out.insert(ProtocolKind::Graphql);
    }
    if contains_ascii_word(&lower, "sse")
        || lower.contains("server-sent")
        || lower.contains("event-stream")
        || lower.contains("sse_events")
        || text.contains("事件流")
        || text.contains("流式")
        || (text.contains("推送") && !text.contains("聊天推送"))
    {
        out.insert(ProtocolKind::Sse);
    }
    if lower.contains("websocket")
        || contains_ascii_word(&lower, "ws")
        || lower.contains("ws_rules")
        || text.contains("双向")
        || text.contains("长连接")
        || text.contains("聊天推送")
    {
        out.insert(ProtocolKind::WebSocket);
    }
    if contains_ascii_word(&lower, "grpc")
        || lower.contains("protobuf")
        || lower.contains(".proto")
        || lower.contains("grpcurl")
        || lower.contains("grpc_spec")
    {
        out.insert(ProtocolKind::Grpc);
    }
    out
}

fn scan_protocols_recursive(value: &Value, depth: usize, out: &mut BTreeSet<ProtocolKind>) {
    if depth > 6 {
        return;
    }
    match value {
        Value::Object(map) => {
            if let Some(proto) = map.get("protocol").and_then(Value::as_str) {
                if let Some(kind) = parse_protocol_name(proto) {
                    out.insert(kind);
                }
            }
            if matches!(map.get("sse_events"), Some(Value::Array(arr)) if !arr.is_empty()) {
                out.insert(ProtocolKind::Sse);
            }
            if matches!(map.get("ws_rules"), Some(Value::Object(obj)) if !obj.is_empty()) {
                out.insert(ProtocolKind::WebSocket);
            }
            if matches!(map.get("grpc_spec"), Some(Value::Object(obj)) if !obj.is_empty()) {
                out.insert(ProtocolKind::Grpc);
            }
            if matches!(map.get("graphql"), Some(Value::Object(obj)) if !obj.is_empty()) {
                out.insert(ProtocolKind::Graphql);
            }
            if map
                .get("proto_asset_key")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty())
            {
                out.insert(ProtocolKind::Grpc);
            }
            for key in ["filename", "asset_key", "url"] {
                if map
                    .get(key)
                    .and_then(Value::as_str)
                    .is_some_and(|s| s.trim().to_ascii_lowercase().ends_with(".proto"))
                {
                    out.insert(ProtocolKind::Grpc);
                }
            }
            for child in map.values() {
                scan_protocols_recursive(child, depth + 1, out);
            }
        }
        Value::Array(arr) => {
            for item in arr {
                scan_protocols_recursive(item, depth + 1, out);
            }
        }
        _ => {}
    }
}

/// Signal 2: Detects non-HTTP protocol intent from structured JSON context/probe payloads.
#[must_use]
pub fn detect_protocols_from_value(value: &Value) -> BTreeSet<ProtocolKind> {
    let mut out = BTreeSet::new();
    scan_protocols_recursive(value, 0, &mut out);
    out
}

fn scan_data_bank_recursive(value: &Value, depth: usize) -> bool {
    if depth > 6 {
        return false;
    }
    match value {
        Value::Object(map) => {
            if matches!(map.get("pre_steps"), Some(Value::Array(arr)) if !arr.is_empty())
                || matches!(map.get("post_steps"), Some(Value::Array(arr)) if !arr.is_empty())
            {
                return true;
            }
            if map
                .get("sql_text")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty())
                || map
                    .get("datasource_id")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty())
            {
                return true;
            }
            if matches!(map.get("capture_rules"), Some(Value::Array(arr)) if !arr.is_empty()) {
                return true;
            }
            if map
                .get("kind")
                .and_then(Value::as_str)
                .is_some_and(|s| s.eq_ignore_ascii_case("bank_op"))
            {
                return true;
            }
            map.values().any(|child| scan_data_bank_recursive(child, depth + 1))
        }
        Value::Array(arr) => arr.iter().any(|item| scan_data_bank_recursive(item, depth + 1)),
        _ => false,
    }
}

/// Detects whether Data Bank SQL / pre-post steps guidance should be injected.
#[must_use]
pub fn detect_data_bank_intent(text: &str, value: Option<&Value>) -> bool {
    let lower = text.to_ascii_lowercase();
    let text_hit = contains_ascii_word(&lower, "sql")
        || text.contains("数据银行")
        || text.contains("数据源")
        || contains_ascii_word(&lower, "datasource")
        || lower.contains("bank_op")
        || lower.contains("create_bank_operation")
        || text.contains("前置步骤")
        || text.contains("后置步骤")
        || lower.contains("pre_steps")
        || lower.contains("post_steps")
        || text.contains("数据库")
        || contains_ascii_word(&lower, "mysql")
        || contains_ascii_word(&lower, "postgres")
        || contains_ascii_word(&lower, "postgresql")
        || contains_ascii_word(&lower, "sqlite")
        || contains_ascii_word(&lower, "redis");
    text_hit || value.is_some_and(|v| scan_data_bank_recursive(v, 0))
}

/// Assembles only the requested AI guide cards into a compact prompt section.
#[must_use]
pub fn assemble_ai_guides(intent: &GuideIntent) -> String {
    let mut parts: Vec<&str> = Vec::new();
    if intent.include_template_syntax {
        parts.push(template_syntax_guide().trim());
    }
    if intent.include_orchestration {
        parts.push(workflow_orchestration_guide().trim());
    }
    for kind in &intent.protocols {
        parts.push(protocol_guide(*kind).trim());
    }
    if intent.include_data_bank {
        parts.push(data_bank_and_steps_guide().trim());
    }
    if intent.include_log_diagnosis {
        parts.push(log_diagnosis_guide().trim());
    }
    parts.join("\n\n")
}

/// Assembles all 4 non-HTTP protocol guides (used when comparing full vs selective injection).
#[must_use]
pub fn assemble_all_protocol_guides() -> String {
    [
        ProtocolKind::Graphql,
        ProtocolKind::Sse,
        ProtocolKind::WebSocket,
        ProtocolKind::Grpc,
    ]
    .into_iter()
    .map(|kind| protocol_guide(kind).trim())
    .collect::<Vec<_>>()
    .join("\n\n")
}

/// Dynamically derives the canonical built-in functions, 12 embedded locales, and faker methods from `simmock-core`.
#[must_use]
pub fn render_core_catalog_markdown() -> String {
    let mut out = String::from("# SimMock 内核动态能力目录（从 simmock-core 实时派生）\n\n");
    out.push_str("## 内置模板函数（`builtin_function_catalog`）\n\n");
    out.push_str("| 分类 | 签名 | 默认可运行参数 | 说明 |\n| :--- | :--- | :--- | :--- |\n");
    for doc in builtin_function_catalog() {
        let default_args = doc.default_args.unwrap_or("—");
        let _ = writeln!(
            out,
            "| `{}` | `{}` | `{}` | {} |",
            doc.category, doc.signature, default_args, doc.description_zh
        );
    }

    out.push_str("\n## 内嵌假数据语种（12 语种 `EMBEDDED_LOCALES`）\n\n");
    out.push_str("| 代码 | 简写前缀 | 说明 |\n| :--- | :--- | :--- |\n");
    for loc in &EMBEDDED_LOCALES {
        let default_tag = if loc.is_default { "（默认）" } else { "" };
        let _ = writeln!(
            out,
            "| `{}` | `faker_{}.*` | {}{} |",
            loc.code, loc.short_code, loc.display_name_zh, default_tag
        );
    }

    out.push_str("\n## 官方 Faker 方法（`method_catalog`）\n\n");
    out.push_str("| 分类 | 调用签名 | 仅 `zh_CN` | 说明 |\n| :--- | :--- | :--- | :--- |\n");
    for doc in method_catalog() {
        let cn_flag = if doc.cn_only { "是" } else { "否" };
        let _ = writeln!(
            out,
            "| `{}` | `faker.{}` | {} | {} |",
            doc.category, doc.signature, cn_flag, doc.description_zh
        );
    }
    out
}

/// Renders the compact `/llms.txt` index adhering to the `llmstxt.org` convention.
#[must_use]
pub fn render_llms_txt() -> String {
    static LLMS_TXT: OnceLock<String> = OnceLock::new();
    LLMS_TXT
        .get_or_init(|| {
            let locales: Vec<String> = EMBEDDED_LOCALES
                .iter()
                .map(|loc| format!("`{}` (`faker_{}.*`)", loc.code, loc.short_code))
                .collect();
            format!(
                "# SimMock\n\n\
> SimMock 是一个多协议 API Mock、数据银行与团队协作平台（支持 HTTP / GraphQL / SSE / WebSocket / gRPC）。本文档面向外部 LLM 与 Coding Agent，提供零冗余的官方模板语法与多协议契约。\n\n\
## 核心模板铁律（Quick Rules）\n\n\
- 统一使用 `request.*` 读取请求上下文（`request.body` / `request.query` / `request.path_params` / `request.headers` / `request.form` / `request.client_ip` 等 9 项），严禁写 `req.*` 或裸 `query.*`/`body.*`。\n\
- 空请求/实时预览时 `request.body` 为 `null`，取请求体字段必须使用 `${{default(request.body, {{}}).get('k', '默认值')}}`，禁止裸写 `${{request.body.k}}`。\n\
- 逻辑表达遵循原生 Jinja 风格语法（`and` / `or` / `not` / `x if cond else y`），禁止写 `&&`、`||`、`!`、`? :` 或 JS 函数。\n\
- 全部 7 个 JSON AST 指令为 `$set` / `$if` / `$then` / `$else` / `$switch`（配 `cases` 对象）/ `$default` / `$raw`；对象键支持 `\"${{...}}\"` 动态渲染，字面量转义为 `\"$${{...}}\"`；变量值最多递归展开 3 层（环引用报 `template.var_cycle_detected`）。\n\
- `random_int(min, max)` / `random_float(min, max)` 为顶层内置函数（严禁 `faker.random_int()`）且必填参数不可省；`faker.*()` 必须带尾随括号，严禁写不存在的 `faker_cn.*`/`faker_jp.*`/`faker_us.*`，仅使用 12 语种官方前缀：{locales_joined}。\n\
- 匹配条件支持 `${{vars.*}}`、`${{request.*}}`（跨字段签名比对如 `${{md5(request.body.id + vars.global.secret)}}`）与确定性内置函数，不支持随机函数/`faker.*`/`http_*`；主动请求/试一试与独立数据银行无 `request.*` 上下文；前后置步骤、独立数据银行与压测主循环不支持 `http_*`。\n\
- `pre_steps` / `post_steps` 仅支持标准 `ScenarioStepSpec`（`set_var` / `bank_op` / `delay`），严禁输出 `{{\"type\": \"script\"}}`。\n\n\
## 完整规范与专题卡片（Guides）\n\n\
- [完整 AI 指导手册（含实时派生全量函数与 Faker 清单）](/llms-full.txt): 外部 Agent 一次加载即可覆盖全部模板函数、12 语种与 5 种协议规范\n\
- [模板语法与空预览兜底规范](/llms/guides/template-syntax.md): `${{...}}` 表达式、JSON AST 指令与 `ScenarioStepSpec` 规范\n\
- [GraphQL 协议规范](/llms/guides/protocol-graphql.md): `graphql` 上下文引用与标准 `data`/`errors` 响应形状\n\
- [SSE 流式事件规范](/llms/guides/protocol-sse.md): `sse_events` 事件帧字段与 `delay_ms` 约束\n\
- [WebSocket 双向规则规范](/llms/guides/protocol-ws.md): `ws_rules` 三段式推送与 `interval_ms`/`base64:` 约束\n\
- [gRPC 协议规范](/llms/guides/protocol-grpc.md): `grpc_spec` 契约字段、流式模式与 `.proto` 资产绑定\n",
                locales_joined = locales.join("、")
            )
        })
        .clone()
}

/// Renders `/llms-full.txt` by combining universal syntax/protocol cards and live `simmock-core` catalogs.
#[must_use]
pub fn render_llms_full_txt() -> String {
    static LLMS_FULL_TXT: OnceLock<String> = OnceLock::new();
    LLMS_FULL_TXT
        .get_or_init(|| {
            let mut out = String::new();
            out.push_str("# SimMock LLM 完整指导手册\n\n");
            out.push_str("> 本文件由服务端直接基于通用规范卡与 `simmock-core` 实时能力目录动态拼装。\n\n---\n\n");
            out.push_str(template_syntax_guide().trim());
            out.push_str("\n\n---\n\n");
            out.push_str(render_core_catalog_markdown().trim());
            out.push_str("\n\n---\n\n");
            out.push_str(assemble_all_protocol_guides().trim());
            out.push('\n');
            out
        })
        .clone()
}

/// Looks up one of the 5 public `/llms/guides/{filename}` markdown cards using a strict whitelist.
#[must_use]
pub fn public_llms_guide_by_filename(filename: &str) -> Option<&'static str> {
    match filename.trim() {
        "template-syntax.md" => Some(template_syntax_guide()),
        "protocol-graphql.md" => Some(protocol_guide(ProtocolKind::Graphql)),
        "protocol-sse.md" => Some(protocol_guide(ProtocolKind::Sse)),
        "protocol-ws.md" => Some(protocol_guide(ProtocolKind::WebSocket)),
        "protocol-grpc.md" => Some(protocol_guide(ProtocolKind::Grpc)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn guide_cards_stay_non_empty_within_char_budgets_and_public_cards_stay_isolated() {
        let public_cards = [
            ("template-syntax.md", template_syntax_guide(), 6_500usize),
            ("protocol-graphql.md", protocol_guide(ProtocolKind::Graphql), 3_500),
            ("protocol-sse.md", protocol_guide(ProtocolKind::Sse), 3_500),
            ("protocol-ws.md", protocol_guide(ProtocolKind::WebSocket), 3_500),
            ("protocol-grpc.md", protocol_guide(ProtocolKind::Grpc), 3_500),
        ];
        let internal_cards = [
            ("workflow-orchestration.md", workflow_orchestration_guide(), 4_500usize),
            ("log-diagnosis.md", log_diagnosis_guide(), 4_500),
            ("data-bank-and-steps.md", data_bank_and_steps_guide(), 4_500),
        ];

        for (name, body, budget) in public_cards {
            let trimmed = body.trim();
            assert!(!trimmed.is_empty(), "{name} must not be empty");
            let chars = trimmed.chars().count();
            assert!(chars <= budget, "{name} exceeded char budget: {chars} > {budget}");
        }
        for (name, body, budget) in internal_cards {
            let trimmed = body.trim();
            assert!(!trimmed.is_empty(), "{name} must not be empty");
            let chars = trimmed.chars().count();
            assert!(chars <= budget, "{name} exceeded char budget: {chars} > {budget}");
        }

        let forbidden_internal_tokens = [
            "workflow.manual_checkpoint",
            "create_project",
            "create_bank_operation",
            "simmock_call_logs",
            "log-diagnosis",
            "workflow-orchestration",
            "data-bank-and-steps",
        ];
        for (name, body, _) in public_cards {
            for token in forbidden_internal_tokens {
                assert!(
                    !body.contains(token),
                    "public guide card {name} must not leak internal token `{token}`"
                );
            }
        }
        for public_text in [render_llms_txt(), render_llms_full_txt()] {
            for token in forbidden_internal_tokens {
                assert!(
                    !public_text.contains(token),
                    "public llms output must not leak internal token `{token}`"
                );
            }
        }
    }

    #[test]
    fn selective_http_intent_excludes_non_http_protocols_and_internal_diagnosis() {
        let http_only = GuideIntent {
            include_template_syntax: true,
            include_orchestration: true,
            include_log_diagnosis: false,
            include_data_bank: false,
            protocols: BTreeSet::new(),
        };
        let assembled = assemble_ai_guides(&http_only);
        assert!(assembled.contains("request.body"));
        assert!(assembled.contains("manual_checkpoint"));
        assert!(!assembled.contains("sse_events"));
        assert!(!assembled.contains("ws_rules"));
        assert!(!assembled.contains("grpc_spec"));
        assert!(!assembled.contains("graphql.variables"));
        assert!(!assembled.contains("X-Mock-Fallback: timeout"));
    }

    #[test]
    fn dual_signal_detection_covers_bilingual_terms_and_json_protocol_fields() {
        assert!(detect_protocols_from_text("创建一个订单查询接口").is_empty());
        assert!(!detect_protocols_from_text("returns news and views").contains(&ProtocolKind::WebSocket));

        assert!(detect_protocols_from_text("帮我建一个流式事件接口").contains(&ProtocolKind::Sse));
        assert!(detect_protocols_from_text("创建一个长连接双向推送接口").contains(&ProtocolKind::WebSocket));
        assert!(detect_protocols_from_text("建一个 grpc protobuf 接口").contains(&ProtocolKind::Grpc));
        assert!(detect_protocols_from_text("创建 graphql query 接口").contains(&ProtocolKind::Graphql));

        let page_state = json!({
            "route": "api-detail",
            "protocol": "websocket",
            "sse_events": null
        });
        let detected = detect_protocols_from_value(&page_state);
        assert_eq!(detected.len(), 1);
        assert!(detected.contains(&ProtocolKind::WebSocket));

        let proto_asset = json!({ "assets": [{ "filename": "inventory.proto" }] });
        assert!(detect_protocols_from_value(&proto_asset).contains(&ProtocolKind::Grpc));

        assert!(detect_data_bank_intent("需要查一下数据银行 SQL", None));
        assert!(!detect_data_bank_intent("创建一个订单分页 HTTP 接口", Some(&json!({"protocol":"http"}))));
    }

    #[test]
    fn llms_whitelist_allows_public_cards_and_rejects_internal_or_traversal() {
        for allowed in [
            "template-syntax.md",
            "protocol-graphql.md",
            "protocol-sse.md",
            "protocol-ws.md",
            "protocol-grpc.md",
        ] {
            assert!(public_llms_guide_by_filename(allowed).is_some(), "{allowed} must be allowed");
        }
        for blocked in [
            "workflow-orchestration.md",
            "log-diagnosis.md",
            "data-bank-and-steps.md",
            "../user-manual.md",
            "unknown.md",
        ] {
            assert!(public_llms_guide_by_filename(blocked).is_none(), "{blocked} must be rejected");
        }

        let full = render_llms_full_txt();
        assert!(full.contains("now_iso"));
        assert!(full.contains("default(val, fallback)"));
        assert!(full.contains("faker.id_card_cn()"));
        for loc in &EMBEDDED_LOCALES {
            assert!(full.contains(loc.code.as_ref()), "missing locale {}", loc.code);
        }
    }
}
