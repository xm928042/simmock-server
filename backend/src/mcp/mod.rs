//! SimMock Server MCP capability engine, session management, audit hooks, and Streamable HTTP `/mcp`.

pub mod audit_hook;
pub mod domains;
pub mod engine;
pub mod prompts;
pub mod resources;
pub mod session;
pub mod transport;

pub use engine::McpCapabilityEngine;
pub use session::McpSessionStore;
pub use transport::handle_mcp_http_request;
