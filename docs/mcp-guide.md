# SimMock Server MCP 接入指南

`simmock-server` 提供统一的无版本后缀 Streamable HTTP MCP 端点 **`POST /mcp`**（会话销毁使用 `DELETE /mcp`），允许 Cursor、Claude Code、Codex、Antigravity 等本地开发者 Agent 直接访问项目管理、模板校验、匹配解释与脱敏网关日志诊断能力。

> **安全边界**：内置 Web AI 助手通过进程内 `McpCapabilityEngine` 直接调用能力（零 HTTP 自回环），`POST /mcp` 仅面向外部 Agent 且强制令牌鉴权。

---

## 1. 端点与协议约定

| 项目 | 说明 |
| :--- | :--- |
| 端点路径 | `/mcp`（无版本后缀；`/v1/mcp` 等路径即使开启静态托管也固定返回 `404`） |
| 支持方法 | `POST`（JSON-RPC 2.0 请求/通知）、`DELETE`（销毁 `MCP-Session-Id` 会话）；`GET /mcp` 返回 `405` 并携带 `Allow: POST, DELETE` |
| 协议版本 | 支持 `2025-03-26`、`2025-06-18`（通过 `MCP-Protocol-Version` 请求头或 `initialize` 协商） |
| 请求体上限 | `1 MiB`（超限返回 `413`），JSON 嵌套深度上限 `64` |
| 鉴权方式 | `Authorization: Bearer <token>`，仅接受 **`smu_`（个人访问令牌）** 或 **`smp_`（项目服务令牌）**；Web JWT 与匿名请求均返回 `401` |
| 能力域裁剪 | 请求头 `X-SimMock-MCP-Domains`（可选 `readonly` / `assistant-core` / `full` 或逗号分隔域名）；默认取 `SIMMOCK_MCP_DEFAULT_PROFILE`（默认 `assistant-core`） |

---

## 2. 令牌选择与最小权限

| 令牌类型 | 适用场景 | 权限与边界 |
| :--- | :--- | :--- |
| `smu_` 个人访问令牌 | 本地开发者日常使用（个人偏好 → 桌面端与令牌） | 继承用户当前项目 RBAC（`Viewer+` 只读）；严禁访问平台管理、成员管理、密钥或 AI 提供商配置 |
| `smp_` 项目服务令牌 | CI / 单项目自动化（项目设置 → API 令牌） | 强绑定单个项目，跨项目访问立即返回 `mcp.forbidden_scope` 并写入安全审计日志 |

> 已有令牌列表不会再次回显明文；界面「MCP 配置」弹窗对存量令牌一律使用 `<YOUR_TOKEN>` 占位符。请勿将真实令牌提交到 Git 仓库。

---

## 3. 环境变量配置

| 变量名 | 默认值 | 说明 |
| :--- | :--- | :--- |
| `SIMMOCK_MCP_ENABLED` | `true` | 是否开启 `/mcp` 端点；关闭后返回 `404` |
| `SIMMOCK_MCP_DEFAULT_PROFILE` | `assistant-core` | 未传 `X-SimMock-MCP-Domains` 时的默认能力域 |
| `SIMMOCK_MCP_ALLOW_DESTRUCTIVE_WRITES` | `false` | 是否允许破坏性写操作（后续写通道启用时生效） |
| `SIMMOCK_WEB_AI_ASSISTANT_MODE` | `full` | 预留控制内置 Web AI 助手模式：`full` / `lite` / `disabled`（当前仅解析并在 `simmock_capabilities` 中回显，UI/路由裁剪随后续阶段启用） |

---

## 4. 客户端配置示例

### Cursor（`.cursor/mcp.json`）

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

## 5. 当前已开放能力（只读、诊断与知识资源）

> 默认 Profile `assistant-core` 暴露 **15** 个工具；如需 `api_import_preview`、`api_export`、`template_schema_diff`，请显式传入请求头 `X-SimMock-MCP-Domains: readonly`（或 `full`）以启用全部 **18** 个只读/计算工具。

- **元数据**：`simmock_capabilities`
- **项目域**：`project_list`、`project_overview`、`project_search`、`project_assets_list`
- **接口域**：`api_get`、`api_versions_list`、`api_import_preview`（需 `readonly`/`full`）、`api_export`（需 `readonly`/`full`，脱敏 cURL / JSON）
- **模板与匹配域**：`template_validate`、`template_preview`、`template_explain_match`、`template_templatize`、`template_schema_diff`（需 `readonly`/`full`）
- **数据银行域**：`bank_inspect`（仅元数据，永不返回密码/连接串）
- **日志诊断域**：`logs_query`、`logs_inspect_request`（自动脱敏并包裹 `untrusted_content` 防提示词注入）
- **手册检索域**：`manual_search`
- **只读 Resources**：`simmock://guides/llms`、`simmock://guides/llms-full`、`simmock://guides/protocol/{http,graphql,sse,ws,grpc}`、`simmock://catalog/{template-functions,faker-methods}`、`simmock://schema/operations/all`
- **Prompts**：`diagnose-mock-miss`、`create-mock-from-spec-or-capture`、`design-protocol-api`、`audit-load-regression`

---

## 6. 永久禁止能力

为保障多租户安全，`/mcp` 永久拒绝暴露以下操作：

- 用户账号、成员角色、令牌签发/吊销、权限授权变更；
- 系统设置、数据源明文密码/连接串、AI 提供商 API Key；
- 删除项目（`delete_project`）；
- 任何任意代码执行或 JS 沙箱（`pm.*`）。
