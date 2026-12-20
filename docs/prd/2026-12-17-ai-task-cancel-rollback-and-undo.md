# AI 任务取消回滚与单步倒序撤回 产品需求文档（PRD）

> **功能标识**：`ai-task-cancel-rollback-and-undo`  
> **创建日期**：`2026-12-17`  
> **状态**：`已锁版`  
> **涉及仓库**：`simmock-server`  
> **关联架构章节**：[simmock-architecture.md](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/docs/architecture/simmock-architecture.md)

---

## 1. 背景与问题定义

- **要解决的真实痛点**：
  1. 当前用户在 AI 工作流任务卡点击「取消任务」时，仅把任务状态标记为 `cancelled`，已批准并执行完成的步骤（新建项目、目录、接口、响应示例、数据银行操作、变量或资源记录等）仍保留在数据库中，用户不得不逐一手动删除或恢复原值；
  2. 后端虽已提供严格的 LIFO（后进先出）副作用撤回接口 `POST /api/ai/workflows/tasks/{task_id}/effects/{effect_id}/undo`，但前端尚未展示单步撤回入口，且任务载荷缺少每步是否满足栈顶 LIFO 撤回条件的判定；
  3. 同一任务内若先后执行「创建/修改」同一资源（如 `create_api` 后再 `update_api`），旧版 `update_*` 撤回实现会将 `updated_at` 写为 `NOW()` 而非快照中的原始 `updated_at`，导致紧接着倒序撤回前一步 `create_*` 时触发时间戳乐观锁 409 冲突；
  4. 用户删除 AI 会话时，误以为会同步撤回该会话下 AI 已创建的接口或项目，需要在确认弹窗中给出清晰无歧义的边界说明。
- **目标用户与使用场景**：`simmock-server` 团队协作台中使用 AI 助手进行接口、Mock 示例、数据银行或项目级联编排的开发者与测试工程师（在半途纠偏、回退错步或放弃多步任务时触发）。
- **核心价值与成功指标**：
  - 取消带有已执行写入步骤的任务时，100% 提供二选一决策（「仅取消任务」与「取消并回滚已执行步骤」），无已执行写入步骤时不弹多余确认框；
  - 事务级整任务倒序回滚保证全量原子性，并发外部改动或非 LIFO 冲突时零半截数据残留；
  - 单步撤回与整任务回滚后，已打开的工作台目录树、接口详情、示例编辑器、数据银行、项目变量与资源库视图自动刷新且不覆盖本地未保存草稿。

---

## 2. 目标与非目标（Scope & Non-Goals）

### 2.1 本期目标（Goals）
1. **取消任务二选一决策**：前端任务卡点「取消任务」且当前任务存在可回滚步骤（或存在阻塞自动回滚的已执行步骤）时，弹出居中模态确认框，展示待倒序撤回的步骤清单，让用户选择「仅取消任务（保留已执行改动）」或「取消并回滚已执行步骤」；若无已执行变更步骤，则直接取消，保持零多余打扰。
2. **后端整任务事务级 LIFO 倒序回滚**：扩展 `POST /api/ai/workflows/tasks/{task_id}/cancel` 接收可选 JSON 请求体 `{ "rollback": boolean }`（缺省或空请求体视为 `false`，完全向后兼容），在单一数据库事务内按 `scope_epoch DESC, finished_at DESC NULLS LAST, created_at DESC` 倒序撤回所有已成功副作用，标记任务为 `cancelled`、相关步骤为 `undone`，并返回结构化 `rollback` 摘要。
3. **前端单步 LIFO 撤回（「撤回此步」）**：任务载荷为每个步骤下发 `latest_effect_id` 与 `can_undo`；前端仅在任务允许撤回且该步骤为对应作用域 LIFO 栈顶时渲染「撤回此步」按钮，调用单步撤回接口使该步及任务回到 `awaiting_approval` 状态。
4. **修复连环更新回滚的时间戳冲突**：修复 `undo_workflow_effect_tx` 中 `update_project`、`update_directory`、`update_api`、`update_example` 分支，撤回时精确还原 `snapshot_before.updated_at`，打通同任务内「创建 + 修改」连环倒序回滚。
5. **页面自动同步与草稿保护**：基于步骤状态从 `completed` 回退（如转为 `awaiting_approval` 或 `undone`）触发增量刷新事件，自动同步工作台树、接口详情、示例编辑器、数据银行、变量、资源库与项目列表。
6. **会话删除边界澄清**：更新删除会话确认弹窗文案与用户手册，明确「删除会话仅删除聊天记录，不会撤回或删除已创建的项目与接口」。

### 2.2 明确非目标（Non-Goals）
- **删除会话不自动回滚项目资产**：`DELETE /api/ai/assistant/conversations/{id}` 仅删除会话消息与关联上下文记录，不触发自动资产回滚（避免误删早已投产或团队协作中的接口）。
- **已完全结束（`completed`）或已取消（`cancelled`）的任务不支持「取消并回滚」**：已完成任务应通过任务卡内各步骤的「撤回此步」按 LIFO 倒序回退；已取消任务不可再次回滚。
- **外部不可逆副作用不伪造撤回**：`try_send` 产生的调用日志、`workflow.manual_checkpoint` 人工确认与 `bank_operation_prefill` 未落库代填在整任务回滚中透明跳过并扣减作用域 epoch，记录在 `rollback.skipped` 中，不删除历史调用日志。
- **不跨仓改动**：不涉及 `simmock-core` 或 `simmock-desktop`，不修改 PostgreSQL 表结构 DDL。

---

## 3. 核心用户故事与端到端流程

### 3.1 用户故事
- 作为项目成员，当我让 AI 创建了 3 个接口及示例、刚执行完第 2 步发现需求有误而点击「取消任务」时，我希望弹窗让我选择「取消并回滚已执行步骤」，以便一键把前 2 步创建的资源干净撤回，不用自己去目录树里一个个删。
- 作为项目成员，当我仅想保留前 2 步结果、放弃第 3 步时，我希望在弹窗中选择「仅取消任务（保留已执行改动）」，只中止后续步骤。
- 作为项目成员，当第 2 步刚批准执行完发现参数填错时，我希望直接在第 2 步看到「撤回此步」按钮，点一下把它撤回成待审批状态并重新修改参数，而不需要重跑第 1 步。

### 3.2 端到端业务流程与状态机

```mermaid
flowchart TD
    A["点击任务卡「取消任务」"] --> B{"存在可回滚步骤或阻塞说明?"}
    B -->|"否（0 个已执行变更步骤）"| C["POST /cancel（无回滚）-> 任务进入 cancelled"]
    B -->|"是"| D["弹出取消确认框（z-index: 3200）"]
    D -->|"返回"| E["关闭弹窗，任务保持原状"]
    D -->|"仅取消任务"| C
    D -->|"取消并回滚已执行步骤"| F["POST /cancel { rollback: true }"]
    F --> G["按规范锁序开启事务并倒序逐个执行 undo_workflow_effect_tx"]
    G -->|"某一步冲突（外部已改/缺快照/非栈顶）"| H["整事务回滚 -> 返回 409 双语错误（任务状态不变）"]
    G -->|"全部成功（try_send 等非写库项记入 skipped）"| I["任务置 cancelled、步骤置 undone、清缓存 -> 前端刷新工作台"]
```

---

## 4. 详细功能需求规格（Functional Requirements）

| 编号 | 需求模块 | 详细规则（前置条件、输入、处理逻辑、输出与默认行为） |
| :--- | :--- | :--- |
| `FR-01` | 取消任务预览字段 (`rollback_preview`) | `assemble_task_payload` 在任务 JSON 顶层下发 `rollback_preview`: `{ can_rollback, undoable_step_keys, non_undoable_step_keys, blocked_reason }`。对本任务所有 `state = 'succeeded'` 的 effect 按 `scope_epoch DESC, finished_at DESC, created_at DESC` 模拟倒序步进校验 scope 活跃状态、epoch 连续性与 `action_id` 快照完整性。非写库步骤（`try_send`、`workflow.manual_checkpoint`、含 `prefill` 输出的步骤）归入 `non_undoable_step_keys`，其余归入 `undoable_step_keys`。若任务已处于 `completed` / `cancelled` / `cancelled_with_effect` / `awaiting_reconciliation` / `awaiting_reconcile`，`can_rollback` 恒为 `false`。 |
| `FR-02` | 单步撤回判定 (`can_undo`, `latest_effect_id`) | `assemble_task_payload` 在每个步骤对象下发 `latest_effect_id` 与 `can_undo`。仅当任务不在禁用态（`cancelled`、`cancelled_with_effect`、`awaiting_reconciliation`、`awaiting_reconcile`、`running`、`queued`、`cancelling`），步骤 `status == "completed"`、非非写库步骤、存在 `action_id`、且其最新 `succeeded` effect 的 `scope_epoch` 与对应 scope 当前 `epoch > 0` 相等且 `active_effect_id IS NULL` 时，`can_undo` 为 `true`。`compute_allowed_actions` 仅在允许任务态下才下发 `"undo_effect"`。 |
| `FR-03` | 取消任务支持可选 `rollback` 参数 | `POST /api/ai/workflows/tasks/{task_id}/cancel` 接收可选 JSON `{ "rollback": bool }`；空请求体默认 `rollback = false`。当 `rollback == true` 时：① 若任务为 `awaiting_reconciliation` / `awaiting_reconcile` / `completed` / `cancelled` / `cancelled_with_effect` 返回 `409 Conflict`；② 校验任务本人及所有涉事项目（含任务内新建项目）`Member` 权限；③ 按 `projects -> tasks -> steps -> effects -> scopes` 规范序加锁；④ 倒序撤回全部 `succeeded` effect，全成功才提交事务（任一步冲突整体回滚不留半截）；⑤ 任务更新为 `cancelled`（`cancel_requested = TRUE, completed_at = NULL`），步骤更新为 `undone`；⑥ 写入审计日志 `ai_workflow.cancel_rollback`，失效相关项目网关缓存，返回完整任务载荷与 `rollback` 摘要。 |
| `FR-04` | 更新步骤撤回还原 `updated_at` | `undo_workflow_effect_tx` 中的 `update_project`、`update_directory`、`update_api`、`update_example` 分支撤回恢复字段时同步还原 `snapshot_before.updated_at`，保障同任务「先创建后更新」连续倒序撤回通过乐观锁校验。 |
| `FR-05` | 单步撤回缓存失效 | `POST /api/ai/workflows/tasks/{task_id}/effects/{effect_id}/undo` 在提交后对 `task.project_id` 与 `simmock_ai_actions.project_id` 去重失效网关缓存（覆盖单步 `create_project` 场景）。 |
| `FR-06` | 前端取消回滚确认弹窗 | `TaskStepCard.vue` 点「取消任务」时，若 `rollback_preview` 显示有待回滚步骤或 `blocked_reason`，弹出 `el-dialog`（`append-to-body`、`:z-index="3200"`，高于停靠栏 `3000`）：列出将倒序回滚的步骤名称，提示不可撤回的非写库步骤（如有），在 `blocked_reason` 存在时给出可读原因并禁用「取消并回滚」，提供「返回」「仅取消任务」「取消并回滚已执行步骤」三按钮。 |
| `FR-07` | 前端单步「撤回此步」按钮 | `TaskStepCard.vue` 在步骤动作行向满足 `canUndoStep(step)` 的焦点步骤渲染「撤回此步」按钮，调用 `undoV2Effect`，成功后提示并同步刷新任务状态。 |
| `FR-08` | 撤回事件广播与页面联动 | `diffTaskProgress` 检出步骤从 `completed` 变为非 `completed` 时产出 `revertedStepKeys`，触发 `shouldNotifyTaskProgress`（不弹出任务完成误提示），通过 `revertedDetailsForSteps` 将 `create/delete` 反向映射为 `delete/create` 后从 `TaskStepCard.vue` 唯一广播入口发出，自动刷新树/详情/数据银行/变量/资源库/项目列表。 |
| `FR-09` | 文档与删除会话提示同步 | 更新 `deleteConversationConfirm` 中英文文案与用户手册 `§23.2`，澄清删除会话仅删聊天记录、不回滚资产，并说明取消回滚与单步撤回用法。 |

---

## 5. 协议、数据契约与三仓职责分工

### 5.1 上游共享内核（`simmock-core`）
- 本期不涉及 `simmock-core` 任何修改。

### 5.2 桌面端宿主与存储（`simmock-desktop`）
- 本期不涉及 `simmock-desktop` 任何修改。

### 5.3 服务端存储与接口（`simmock-server`）
- **PostgreSQL 表结构**：零 DDL 变更；完全复用现有 `simmock_ai_workflow_tasks`、`simmock_ai_workflow_steps`（步骤回滚态写入 `'undone'`，原字段为 `VARCHAR(32)` 无收窄 CHECK 限制）、`simmock_ai_workflow_effects`（`state = 'undone'`）、`simmock_ai_workflow_effect_scopes`（`epoch` 递减、`state_version` 递增）与 `simmock_ai_actions`（`status = 'undone', action_type = 'undone', undone_at = NOW()`）。
- **HTTP API 契约（无版本后缀）**：
  - `POST /api/ai/workflows/tasks/{task_id}/cancel`
    - 请求体（可选）：`{ "rollback"?: boolean }`（缺省为 `false`）
    - 响应补充字段（仅当 `rollback == true` 时附带）：
      ```json
      "rollback": {
        "requested": true,
        "undone_count": 2,
        "undone_step_keys": ["step_2", "step_1"],
        "skipped": [
          {
            "step_key": "step_3",
            "tool_name": "try_send",
            "reason": "试一试调用记录不参与自动回滚",
            "reason_en": "Try It call logs are not rolled back automatically"
          }
        ]
      }
      ```
  - `GET /api/ai/workflows/tasks/{task_id}`（及各任务动作返回值）：
    - `steps[]` 新增：`latest_effect_id: string | null`、`can_undo: boolean`
    - 顶层新增：`rollback_preview: { can_rollback: boolean, undoable_step_keys: string[], non_undoable_step_keys: string[], blocked_reason: string | null }`
  - `POST /api/ai/workflows/tasks/{task_id}/effects/{effect_id}/undo`：保留原有契约与严苛 LIFO + epoch 守卫。

---

## 6. 边界条件、异常处理与错误文案

| 场景类别 | 具体边界用例 | 预期系统行为与双语提示规范（无 500 逃逸） |
| :--- | :--- | :--- |
| **空体 / 非法 JSON** | `POST /cancel` 不带请求体 vs 传非法 JSON | 空体或纯空白按 `rollback: false` 兼容；非法 JSON 返回 `400 Bad Request`（`请求体 JSON 格式或字段类型无效` / `Invalid JSON request body or field type`）。 |
| **任务状态拦截** | 对 `awaiting_reconciliation`、`completed`、`cancelled` 调用 `cancel { rollback: true }` | 返回 `409 Conflict` 并给出明确双语说明（已完成任务引导逐项「撤回此步」；待核对任务引导先完成 Reconcile）。 |
| **外部并发修改冲突** | 任务执行完某步后，用户在工作台手工修改或删除了该接口 | `undo_workflow_effect_tx` 比对 `updated_at` / 记录存在性失败，返回 `409 Conflict`，整事务回滚保持所有步骤原样；前端提示用户改用「仅取消任务」。 |
| **跨任务 / 非 LIFO 冲突** | 同一用户在另一个更新的任务里修改了同一 `effect_scope_key` | `scope.epoch != effect.scope_epoch` 被拦截，返回 `409 Conflict`；`rollback_preview.blocked_reason = "scope_conflict"` 在弹窗中提前说明并禁用回滚按钮。 |
| **人工核对完成步骤** | 通过 `reconcile(mark_succeeded)` 结束但缺少本地 `action_id` | `rollback_preview.blocked_reason = "missing_snapshot"` 提前拦截；后端调用 `rollback: true` 返回 `409 Conflict`。 |
| **非写库步骤混合** | 任务含已完成的 `create_api` + `try_send` | `try_send` 的 `undo_workflow_effect_tx` 为安全空操作，正确扣减 `scope.epoch` 并标记步骤为 `undone`，同时记入 `rollback.skipped` 让用户感知调用日志未被删。 |
| **权限降级拦截** | 用户在执行步骤后被降级为项目 `viewer` | `load_owned_writable_task` 与涉事项目 `Member` 复检直接返回 `403 Forbidden`。 |

---

## 7. 安全、权限与性能约束

- **Secret 零泄露**：响应与 `rollback` 摘要仅返回 `step_key`、`tool_name` 与面向用户的说明，绝不暴露密码、密钥或 Token。
- **权限与 RBAC 矩阵**：仅任务归属用户本人且同时具备任务关联项目及各被回滚动作所属项目 `Member` 及以上角色方可执行取消回滚或单步撤回；`Viewer` 或他人任务返回 `403`。
- **并发与死锁防护**：整任务回滚严格遵循与单步撤回完全一致的规范锁序：`projects`（按 UUID 升序）→ `tasks` → `steps` → `effects` → `scopes`（按 `effect_scope_key` 升序），避免与审批执行及并发撤回产生死锁。
- **审计追踪**：单步撤回继续写 `ai_workflow.undo_effect`；整任务取消回滚额外写入一条 `ai_workflow.cancel_rollback` 审计记录，标注 `ai_actor` 与 `undone_count` / `undone_step_keys`。

---

## 8. 验收标准与测试矩阵（Acceptance Criteria & Test Matrix）

- **风险定档**：`T2`（按 [AGENTS.md](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/AGENTS.md) 门禁执行）。
- **端到端验收清单**：
  - [ ] 后端 `cargo clippy --all-targets -- -D warnings` 与全量 `cargo test -- --test-threads=1`（含新增 `ai_workflow_cancel_with_rollback_and_undo_e2e`）全绿通过
  - [ ] 前端 `ai-task-cancel-rollback.test.mts` 及既有工作流/手册守卫、`npm run build` 全绿通过
  - [ ] `python3 scripts/audit_manual.py` 通过，且中英文手册标题与代码块数一致
  - [ ] 重启 `:8000` / `:5173` 服务并在真实浏览器中完成取消回滚弹窗与单步「撤回此步」端到端验证

---

## 9. 依赖、风险与拓扑交付计划

- **拓扑交付顺序**：仅单仓 `simmock-server` 内交付：PRD 锁版 → 后端内核与接口实现 → 前端类型/纯函数/弹窗交互/手册 → 全量验证与浏览器实测。
- **已知风险与缓解措施**：
  - 既有 `TaskStepCard.vue` 源码守卫对 `emitAssistantApplied` 的位置和次数有严格单入口约束：通过复用 `applyTask` 内唯一 `shouldNotifyTaskProgress(diff, next.steps)` 分支与 `revertedDetailsForSteps` 纯函数解决，零新增广播调用点。
  - 若任务中途混合了外部人工修改导致无法回滚：整事务回滚保证不会只撤一半，并通过前端提示引导用户改点「仅取消任务」。
