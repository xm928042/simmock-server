import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import {
  hasMultiStepBatchToggle,
  isHighRiskDeleteStep,
  nextBatchApprovableStep,
} from '../src/utils/assistantTaskBatch.ts'

// 1. 下拉小三角仅在步骤数 > 1 时出现
assert.equal(hasMultiStepBatchToggle(null), false)
assert.equal(hasMultiStepBatchToggle({ steps: [] }), false)
assert.equal(hasMultiStepBatchToggle({ steps: [{ step_key: 's1' } as any] }), false)
assert.equal(hasMultiStepBatchToggle({ steps: [{ step_key: 's1' } as any, { step_key: 's2' } as any] }), true)

// 2. 删除等高危步骤识别（update_* 带 target impact 不得误判为删除）
assert.equal(isHighRiskDeleteStep({ tool_name: 'api.create', grant_mode: 'conversation_grant', impact: null }), false)
assert.equal(isHighRiskDeleteStep({ tool_name: 'api.try_send', grant_mode: 'conversation_grant', impact: null }), false)
assert.equal(isHighRiskDeleteStep({ tool_name: 'update_api', grant_mode: 'session_grantable', impact: { target_type: 'api', names: ['WebSocket 聊天'] } }), false)
assert.equal(isHighRiskDeleteStep({ tool_name: 'update_project', grant_mode: 'session_grantable', impact: { target_type: 'project', names: ['demo'] } }), false)
assert.equal(isHighRiskDeleteStep({ tool_name: 'api.delete', grant_mode: 'per_action', impact: null }), true)
assert.equal(isHighRiskDeleteStep({ tool_name: 'api.delete', grant_mode: 'conversation_grant', impact: null }), true)
assert.equal(isHighRiskDeleteStep({ tool_name: 'delete_api', grant_mode: 'session_grantable', impact: { counts: { api: 1 } } }), true)
assert.equal(isHighRiskDeleteStep({ tool_name: 'project_delete', grant_mode: 'session_grantable', impact: null }), true)
assert.equal(isHighRiskDeleteStep({ tool_name: 'custom.op', grant_mode: 'per_action', impact: { counts: { api: 1 } } }), true)

// 3. nextBatchApprovableStep 顺序推进，遇到删除步骤立即暂停
const stepCreate: any = {
  step_key: 's1', tool_name: 'api.create', grant_mode: 'conversation_grant',
  impact: null, status: 'awaiting_approval', approval_digest: 'd1',
}
const stepTry: any = {
  step_key: 's2', tool_name: 'api.try_send', grant_mode: 'conversation_grant',
  impact: null, status: 'awaiting_approval', approval_digest: 'd2',
}
const stepDelete: any = {
  step_key: 's3', tool_name: 'api.delete', grant_mode: 'per_action',
  impact: { counts: { api: 1 } }, status: 'awaiting_approval', approval_digest: 'd3',
}
const stepDone: any = {
  step_key: 's0', tool_name: 'project.create', grant_mode: 'conversation_grant',
  impact: null, status: 'completed', approval_digest: 'd0',
}

assert.deepEqual(
  nextBatchApprovableStep({ steps: [stepDone, stepCreate, stepDelete] }, () => false),
  { kind: 'approve', step: stepCreate },
)
assert.deepEqual(
  nextBatchApprovableStep({ steps: [stepDone, stepDelete, stepTry] }, () => false),
  { kind: 'paused_delete', step: stepDelete },
)
// 跳过前置未完成（blocked）步骤，只考虑当前就绪步骤
assert.deepEqual(
  nextBatchApprovableStep({ steps: [stepCreate, stepTry] }, (s) => s.step_key === 's1'),
  { kind: 'approve', step: stepTry },
)
assert.deepEqual(
  nextBatchApprovableStep({ steps: [stepDone] }, () => false),
  { kind: 'done' },
)

// 4. 源码接线：任务卡、审计日志、调用日志与详情抽屉均已接入对应标记与下拉切换
const card = readFileSync(resolve('src/components/assistant/TaskStepCard.vue'), 'utf8')
assert.match(card, /showBatchSwitch/)
assert.match(card, /approveAll\(step\)/)
assert.match(card, /v2RejectAll/)

const audit = readFileSync(resolve('src/views/AuditLogsView.vue'), 'utf8')
assert.match(audit, /row\.ai_step_id != null/)
assert.match(audit, /audit\.aiBadge/)

const logs = readFileSync(resolve('src/views/LogListView.vue'), 'utf8')
assert.match(logs, /row\.ai_step_id != null/)
assert.match(logs, /logs\.aiSourceTag/)

const drawer = readFileSync(resolve('src/components/workbench/LogDetailDrawer.vue'), 'utf8')
assert.match(drawer, /detail\.ai_step_id != null/)
assert.match(drawer, /logs\.kvSource/)

// F3 & F5 回归守卫：切任务复位批状态、轮询避让批处理、固定 taskId、项目设置页审计表带 AI 标记
const cardSrc = readFileSync(resolve(import.meta.dirname, '../src/components/assistant/TaskStepCard.vue'), 'utf8')
assert.ok(cardSrc.includes('if (document.hidden || batchApproving.value) return'), 'pollTick must yield while batchApproving')
assert.ok(cardSrc.includes('const pinnedTaskId = task.value.id'), 'approveAll must pin initial taskId')
assert.ok(cardSrc.includes('batchStopped = true') && cardSrc.includes("approveMode.value = 'single'"), 'switching taskId must stop batch and reset modes')

const projSettingsSrc = readFileSync(resolve(import.meta.dirname, '../src/views/ProjectSettingsView.vue'), 'utf8')
assert.ok(projSettingsSrc.includes('row.ai_step_id != null') && projSettingsSrc.includes("t('audit.aiBadge')"), 'ProjectSettingsView audit table must display AI tag')

const stepFormSrc = readFileSync(resolve(import.meta.dirname, '../src/components/assistant/StepInputForm.vue'), 'utf8')
assert.ok(stepFormSrc.includes('popper-class="ai-dock-popper"'), 'StepInputForm select must use ai-dock-popper so dropdown stays above AI dock')

const dockSrc = readFileSync(resolve(import.meta.dirname, '../src/components/assistant/AiAssistantDock.vue'), 'utf8')
assert.ok(dockSrc.includes('.tsc-batch-popper .el-dropdown-menu__item') && dockSrc.includes('white-space:nowrap') && dockSrc.includes('font-size:12px'), 'batch popper must keep single-line 12px system menu styling')
assert.ok(cardSrc.includes('tsc-batch-popper') && cardSrc.includes('.tsc-action-buttons { display:flex; align-items:center; justify-content:flex-end; flex-wrap:wrap;'), 'TaskStepCard action row must wrap cleanly and use tsc-batch-popper')

console.log('ai-task-batch: all checks passed')
