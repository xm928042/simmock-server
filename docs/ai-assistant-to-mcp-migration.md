# 从内置 Web AI 助手平滑迁移至统一 MCP 平台

[English](./ai-assistant-to-mcp-migration.en.md)

SimMock Server 的内置 Web AI 助手与外部 `/mcp` 端点共享同一个进程内 `McpCapabilityEngine`（零 HTTP 回环）。通过环境变量 `SIMMOCK_WEB_AI_ASSISTANT_MODE`，团队可以零停机地从内置对话助手切换到本地编程 Agent（Cursor、Claude Code、Codex、Antigravity）。

## 运行模式对比

| 模式（`SIMMOCK_WEB_AI_ASSISTANT_MODE`） | 内置 LLM 对话与工作流生成 | 离线校验与诊断（模板/匹配/日志复演） | 外部 `/mcp` 端点 | 典型适用阶段 |
| :--- | :--- | :--- | :--- | :--- |
| `full`（默认） | 启用 | 启用 | 启用（若 `SIMMOCK_MCP_ENABLED=true`） | 新老并存过渡期 |
| `lite` | 禁用（返回 `403 server.web_ai_assistant_lite_mode`，抽屉禁用发送） | 通过离线校验/日志 API 或 `/mcp` 使用（无需 LLM API Key） | 启用 | 停止服务端采购/托管 LLM Key 后 |
| `disabled` | 禁用（返回 `403 server.web_ai_assistant_disabled`） | 请改用本地 Agent 调 `/mcp` | 启用 | 完全由本地编程 Agent 承接 AI 操作 |

> 提示：`GET /api/health` 与 `GET /api/ai/assistant/config` 始终返回当前 `web_ai_assistant_mode` 和 `mcp_enabled` 字段，前端界面据此自动切换为精简提示条或 MCP 接入引导卡片。

## 零停机迁移步骤

1. **保持 `full` 并签发访问令牌**
   - 个人开发：在「个人中心 → 令牌管理」创建 `smu_` 个人访问令牌（遵循你在各项目的 RBAC 权限；MCP 写入禁止超级管理员越权，必须具备显式 `member` / `admin` / `owner` 成员身份）。
   - 项目自动化 / CI：在「项目设置 → 服务令牌」创建绑定单项目的 `smp_` 令牌（`read` 仅暴露 18 个只读/计算工具；`write` 开放 `change_*`、`debug_send`、`bank_execute`，且始终禁止 `create_project` 与 `delete_project`）。
2. **接入本地编程 Agent**
   - 在令牌弹窗点击「MCP 配置」，选择 Cursor / Claude Code / Codex / Antigravity 对应片段，将 `<YOUR_TOKEN>` 替换为刚签发的令牌。
   - **安全警告**：切勿将包含明文令牌的 MCP 配置文件提交至 Git 仓库。
   - 推荐默认 Profile 使用 `assistant-core`；仅需排查线上日志或校验模板时选用 `readonly`。
3. **验证写入与回滚安全边界**
   - 服务端默认设置 `SIMMOCK_MCP_ALLOW_DESTRUCTIVE_WRITES=false` 与 `SIMMOCK_MCP_ENABLE_BANK_EXECUTE=false`。
   - MCP 的 `confirm_token` 是用于防并发覆盖（TOCTOU）与重放保护的一次性乐观锁票据，**不是**防范 Prompt Injection 的人工审批屏障；如需放开删除、批量导入覆盖或数据银行执行，请结合专用最小权限项目与审计日志显式开启。
   - 所有 `change_apply` 与 `change_undo` 均在同一 PostgreSQL 事务中写入加密前后快照至 `simmock_audit_logs`。
4. **切换服务端模式**
   - 将环境变量切换为 `SIMMOCK_WEB_AI_ASSISTANT_MODE=lite`（停用服务端 LLM 费用，保留离线诊断）或 `SIMMOCK_WEB_AI_ASSISTANT_MODE=disabled`（前端助手抽屉切换为 MCP 接入引导页），重启服务即可生效。

## 回滚至 `full` 模式

若团队需要临时恢复内置 Web AI 助手，只需将 `SIMMOCK_WEB_AI_ASSISTANT_MODE=full` 并重启服务即可；原有会话历史、模型配置与 `/mcp` 接入完全不受影响。
