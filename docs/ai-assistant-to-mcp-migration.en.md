# Migrating from the Built-in Web AI Assistant to Unified MCP

[简体中文](./ai-assistant-to-mcp-migration.md)

SimMock Server's built-in Web AI assistant and the external `/mcp` Streamable HTTP endpoint share the exact same in-process `McpCapabilityEngine` (zero HTTP loopback). Using `SIMMOCK_WEB_AI_ASSISTANT_MODE`, teams can transition smoothly and with zero downtime to local coding agents (Cursor, Claude Code, Codex, Antigravity).

## Mode Comparison

| Mode (`SIMMOCK_WEB_AI_ASSISTANT_MODE`) | Built-in LLM Chat & Workflow Planning | Offline Validation & Diagnostics | External `/mcp` Endpoint | Recommended Stage |
| :--- | :--- | :--- | :--- | :--- |
| `full` (default) | Enabled | Enabled | Enabled (when `SIMMOCK_MCP_ENABLED=true`) | Dual-run transition |
| `lite` | Disabled (`403 server.web_ai_assistant_lite_mode`, drawer composer disabled) | Available via offline diagnostic APIs or `/mcp` (zero LLM keys required) | Enabled | After retiring server-hosted LLM keys |
| `disabled` | Disabled (`403 server.web_ai_assistant_disabled`) | Use local agent via `/mcp` | Enabled | Full local coding-agent adoption |

> Note: Both `GET /api/health` and `GET /api/ai/assistant/config` expose `web_ai_assistant_mode` and `mcp_enabled` so the frontend automatically adapts into a Lite banner or MCP onboarding card.

## Zero-Downtime Migration Steps

1. **Stay on `full` and issue tokens**
   - Personal development: create an `smu_` user token in Preferences (follows your explicit project RBAC; MCP writes never permit super-admin override and require explicit `member` / `admin` / `owner` membership).
   - Project automation / CI: create a single-project `smp_` token in Project Settings (`read` exposes 18 read/compute tools; `write` enables `change_*`, `debug_send`, and `bank_execute`, while always forbidding `create_project` and `delete_project`).
2. **Connect your local coding agent**
   - Open the **MCP Config** dialog next to your token, choose Cursor / Claude Code / Codex / Antigravity, and replace `<YOUR_TOKEN>` with your issued token.
   - **Security note**: Never commit plaintext tokens inside MCP config files to Git.
   - Start with the `assistant-core` profile; use `readonly` when inspecting logs or validating templates only.
3. **Verify write & execution safeguards**
   - Server defaults enforce `SIMMOCK_MCP_ALLOW_DESTRUCTIVE_WRITES=false` and `SIMMOCK_MCP_ENABLE_BANK_EXECUTE=false`.
   - On the server, `confirm_token` is an HMAC-bound, single-use TOCTOU/optimistic-lock ticket — **not** human approval against prompt injection. Only enable destructive writes or `bank_execute` on least-privilege projects with audit monitoring.
   - Every `change_apply` and `change_undo` persists encrypted before/after snapshots to `simmock_audit_logs` inside the exact same PostgreSQL transaction.
4. **Switch the server mode**
   - Set `SIMMOCK_WEB_AI_ASSISTANT_MODE=lite` (stops server-side LLM usage while keeping offline diagnostics) or `SIMMOCK_WEB_AI_ASSISTANT_MODE=disabled` (turns the drawer into an MCP onboarding card) and restart the server.

## Rollback to `full`

To restore the built-in Web AI assistant at any time, set `SIMMOCK_WEB_AI_ASSISTANT_MODE=full` and restart. Existing conversations, provider configs, and `/mcp` clients remain intact.
