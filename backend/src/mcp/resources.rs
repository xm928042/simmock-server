//! Read-only MCP knowledge resources exposing SimMock guides, catalogs, and lazy operation schemas.

use simmock_protocol::mcp::{
    McpErrorPayload, McpResourceContent, McpResourceDefinition, ReadResourceResult,
};
use crate::ai::guide::{self, ProtocolKind};

/// Lists all MCP Resources exposed by `simmock-server`.
#[must_use]
pub fn list_resources() -> Vec<McpResourceDefinition> {
    vec![
        McpResourceDefinition {
            uri: "simmock://guides/llms".to_owned(),
            name: "SimMock LLMs Summary".to_owned(),
            description: Some("Compact overview of SimMock templates, Faker, and protocols.".to_owned()),
            mime_type: Some("text/markdown".to_owned()),
        },
        McpResourceDefinition {
            uri: "simmock://guides/llms-full".to_owned(),
            name: "SimMock Full Guide".to_owned(),
            description: Some("Complete reference for templates, Faker, functions, and all 5 protocols.".to_owned()),
            mime_type: Some("text/markdown".to_owned()),
        },
        McpResourceDefinition {
            uri: "simmock://guides/protocol/http".to_owned(),
            name: "HTTP Protocol Guide".to_owned(),
            description: Some("HTTP stub matching and template conventions.".to_owned()),
            mime_type: Some("text/markdown".to_owned()),
        },
        McpResourceDefinition {
            uri: "simmock://guides/protocol/graphql".to_owned(),
            name: "GraphQL Protocol Guide".to_owned(),
            description: Some("GraphQL operation matching and response templates.".to_owned()),
            mime_type: Some("text/markdown".to_owned()),
        },
        McpResourceDefinition {
            uri: "simmock://guides/protocol/sse".to_owned(),
            name: "SSE Protocol Guide".to_owned(),
            description: Some("Server-Sent Events streaming & Last-Event-ID resume guide.".to_owned()),
            mime_type: Some("text/markdown".to_owned()),
        },
        McpResourceDefinition {
            uri: "simmock://guides/protocol/ws".to_owned(),
            name: "WebSocket Protocol Guide".to_owned(),
            description: Some("WebSocket handshake and message rule guide.".to_owned()),
            mime_type: Some("text/markdown".to_owned()),
        },
        McpResourceDefinition {
            uri: "simmock://guides/protocol/grpc".to_owned(),
            name: "gRPC Protocol Guide".to_owned(),
            description: Some("gRPC proto registration, x-simmock-project routing, and matching guide.".to_owned()),
            mime_type: Some("text/markdown".to_owned()),
        },
        McpResourceDefinition {
            uri: "simmock://catalog/template-functions".to_owned(),
            name: "Template Builtin Function Catalog".to_owned(),
            description: Some("Structured catalog of native minijinja builtin functions.".to_owned()),
            mime_type: Some("application/json".to_owned()),
        },
        McpResourceDefinition {
            uri: "simmock://catalog/faker-methods".to_owned(),
            name: "Faker Method Catalog".to_owned(),
            description: Some("Structured catalog of Faker generators and supported locales.".to_owned()),
            mime_type: Some("application/json".to_owned()),
        },
        McpResourceDefinition {
            uri: "simmock://schema/operations/all".to_owned(),
            name: "MCP OperationSpec Schema".to_owned(),
            description: Some("Lazy-loaded JSON Schema for unified change_plan operations.".to_owned()),
            mime_type: Some("application/json".to_owned()),
        },
    ]
}

/// Resolves a single read-only MCP Resource URI.
pub fn read_resource(uri: &str) -> Result<ReadResourceResult, Box<McpErrorPayload>> {
    let trimmed = uri.trim();
    let (mime_type, text) = match trimmed {
        "simmock://guides/llms" => ("text/markdown", guide::render_llms_txt()),
        "simmock://guides/llms-full" => ("text/markdown", guide::render_llms_full_txt()),
        "simmock://guides/protocol/http" => (
            "text/markdown",
            guide::TEMPLATE_SYNTAX_GUIDE.to_owned(),
        ),
        "simmock://guides/protocol/graphql" => (
            "text/markdown",
            guide::protocol_guide(ProtocolKind::Graphql).to_owned(),
        ),
        "simmock://guides/protocol/sse" => (
            "text/markdown",
            guide::protocol_guide(ProtocolKind::Sse).to_owned(),
        ),
        "simmock://guides/protocol/ws" => (
            "text/markdown",
            guide::protocol_guide(ProtocolKind::WebSocket).to_owned(),
        ),
        "simmock://guides/protocol/grpc" => (
            "text/markdown",
            guide::protocol_guide(ProtocolKind::Grpc).to_owned(),
        ),
        "simmock://catalog/template-functions" => {
            let catalog = simmock_template::builtin_function_catalog();
            let json = serde_json::to_string_pretty(catalog).unwrap_or_else(|_| "[]".to_owned());
            ("application/json", json)
        }
        "simmock://catalog/faker-methods" => {
            let catalog = simmock_faker::method_catalog();
            let json = serde_json::to_string_pretty(catalog).unwrap_or_else(|_| "[]".to_owned());
            ("application/json", json)
        }
        _ if trimmed.starts_with("simmock://schema/operations/") => {
            let schema_bundle = simmock_protocol::render_mcp_tools_schema_json();
            let parsed: serde_json::Value = serde_json::from_str(&schema_bundle)
                .unwrap_or_else(|_| serde_json::json!({}));
            let op_schema = parsed
                .get("schemas")
                .and_then(|s| s.get("OperationSpec"))
                .cloned()
                .unwrap_or_else(|| serde_json::json!({}));
            let json =
                serde_json::to_string_pretty(&op_schema).unwrap_or_else(|_| "{}".to_owned());
            ("application/json", json)
        }
        other => {
            return Err(Box::new(McpErrorPayload::new(
                "mcp.resource_not_found",
                format!("未知的资源 URI：{other}"),
                format!("Unknown resource URI: {other}"),
                false,
            )));
        }
    };

    Ok(ReadResourceResult {
        contents: vec![McpResourceContent {
            uri: trimmed.to_owned(),
            mime_type: Some(mime_type.to_owned()),
            text: Some(text),
        }],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_and_reads_core_guides_and_operation_schema() {
        let items = list_resources();
        assert!(items.len() >= 10);
        assert!(read_resource("simmock://guides/llms").is_ok());
        assert!(read_resource("simmock://guides/protocol/grpc").is_ok());
        let schema = read_resource("simmock://schema/operations/change").expect("op schema");
        let text = schema.contents[0].text.as_deref().unwrap_or("");
        assert!(!text.contains("\"delete_project\""));
        assert!(read_resource("simmock://unknown").is_err());
    }
}
