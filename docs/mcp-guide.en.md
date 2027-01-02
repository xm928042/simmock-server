# SimMock Server MCP Integration Guide

`simmock-server` exposes an unversioned Streamable HTTP MCP endpoint at **`POST /mcp`** (with `DELETE /mcp` for session teardown), enabling local coding agents such as Cursor, Claude Code, Codex, and Antigravity to inspect projects, validate templates, explain route/stub matching, and diagnose redacted gateway logs.

> **Security boundary**: The built-in Web AI assistant invokes `McpCapabilityEngine` directly in-process (zero HTTP self-loopback). `POST /mcp` is strictly for external agents and requires token authentication.

---

## 1. Endpoint & Protocol

| Item | Specification |
| :--- | :--- |
| Endpoint path | `/mcp` (unversioned; paths like `/v1/mcp` always return `404` even when static hosting is enabled) |
| HTTP methods | `POST` (JSON-RPC 2.0 requests/notifications), `DELETE` (close `MCP-Session-Id` session); `GET /mcp` returns `405` with `Allow: POST, DELETE` |
| Protocol versions | `2025-03-26`, `2025-06-18` (via `MCP-Protocol-Version` header or `initialize` negotiation) |
| Payload limits | `1 MiB` max body (`413` when exceeded), max JSON nesting depth `64` |
| Authentication | `Authorization: Bearer <token>` accepting **`smu_` (user token)** or **`smp_` (project token)** only; Web JWTs and anonymous calls receive `401` |
| Domain filtering | Optional `X-SimMock-MCP-Domains` header (`readonly`, `assistant-core`, `full`, or comma-separated domains); defaults to `SIMMOCK_MCP_DEFAULT_PROFILE` (`assistant-core`) |

---

## 2. Token Selection & Least Privilege

| Token Kind | Typical Use | Scope & Boundary |
| :--- | :--- | :--- |
| `smu_` User Token | Developer agents (Preferences → Desktop & tokens) | Inherits user project RBAC (`Viewer+` read access); never grants admin, member, secret, or AI provider access |
| `smp_` Project Token | CI / single-project agents (Project Settings → API Tokens) | Strictly bound to a single project; cross-project requests return `mcp.forbidden_scope` and persist a security audit log |

> Existing token rows never reveal plaintext secrets again. The UI **MCP Config** dialog always inserts `<YOUR_TOKEN>` for existing tokens; never commit real tokens to Git.

---

## 3. Environment Variables

| Variable | Default | Description |
| :--- | :--- | :--- |
| `SIMMOCK_MCP_ENABLED` | `true` | Enable or disable `/mcp` (`404` when disabled) |
| `SIMMOCK_MCP_DEFAULT_PROFILE` | `assistant-core` | Default profile when `X-SimMock-MCP-Domains` is omitted |
| `SIMMOCK_MCP_ALLOW_DESTRUCTIVE_WRITES` | `false` | Gate for destructive operations when write tools are enabled |
| `SIMMOCK_WEB_AI_ASSISTANT_MODE` | `full` | Reserved built-in Web AI assistant mode: `full`, `lite`, or `disabled` (currently parsed and echoed in `simmock_capabilities`; UI/route enforcement lands in the next phase) |

---

## 4. Client Snippets

### Cursor (`.cursor/mcp.json`)

```json
{
  "mcpServers": {
    "simmock-server": {
      "url": "https://your-simmock-server.example.com/mcp",
      "headers": {
        "Authorization": "Bearer <YOUR_TOKEN>",
        "X-SimMock-MCP-Domains": "assistant-core"
      }
    }
  }
}
```

### Claude Code

```bash
claude mcp add --transport http simmock-server "https://your-simmock-server.example.com/mcp" \
  --header "Authorization: Bearer <YOUR_TOKEN>" \
  --header "X-SimMock-MCP-Domains: assistant-core"
```

### Antigravity

```json
{
  "mcpServers": {
    "simmock-server": {
      "serverUrl": "https://your-simmock-server.example.com/mcp",
      "headers": {
        "Authorization": "Bearer <YOUR_TOKEN>",
        "X-SimMock-MCP-Domains": "assistant-core"
      }
    }
  }
}
```

---

## 5. Active Capabilities (Read-only, Diagnostics & Resources)

> The default `assistant-core` profile exposes **15** tools. Pass `X-SimMock-MCP-Domains: readonly` (or `full`) to include `api_import_preview`, `api_export`, and `template_schema_diff` (**18** total read-only/compute tools).

- **Meta**: `simmock_capabilities`
- **Project**: `project_list`, `project_overview`, `project_search`, `project_assets_list`
- **API**: `api_get`, `api_versions_list`, `api_import_preview` (`readonly`/`full`), `api_export` (`readonly`/`full`, redacted cURL / JSON)
- **Template & Matcher**: `template_validate`, `template_preview`, `template_explain_match`, `template_templatize`, `template_schema_diff` (`readonly`/`full`)
- **Data Bank**: `bank_inspect` (metadata only; zero passwords or connection strings)
- **Logs**: `logs_query`, `logs_inspect_request` (redacted and wrapped in `untrusted_content`)
- **Manual**: `manual_search`
- **Resources**: `simmock://guides/llms`, `simmock://guides/llms-full`, `simmock://guides/protocol/{http,graphql,sse,ws,grpc}`, `simmock://catalog/{template-functions,faker-methods}`, `simmock://schema/operations/all`
- **Prompts**: `diagnose-mock-miss`, `create-mock-from-spec-or-capture`, `design-protocol-api`, `audit-load-regression`

---

## 6. Permanently Excluded Capabilities

`/mcp` never exposes:

- Accounts, member roles, token lifecycle, or permission grants;
- System settings, plaintext datasource credentials, or AI provider API keys;
- Project deletion (`delete_project`);
- Arbitrary code execution or JS sandboxes (`pm.*`).
