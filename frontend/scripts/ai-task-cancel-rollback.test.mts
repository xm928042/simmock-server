/**
 * AI 任务取消回滚与单步撤回守卫测试。
 *
 * 跑法：cd frontend && node --experimental-strip-types scripts/ai-task-cancel-rollback.test.mts
 */
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { diffTaskProgress, shouldNotifyTaskProgress } from '../src/utils/assistantTaskProgress.ts'
import {
  isApiDeletedEvent,
  isProjectDeletedEvent,
  revertedDetailsForSteps,
  shouldReloadAssets,
  shouldReloadBankOps,
  shouldReloadBankVariables,
  shouldReloadProjectList,
  shouldReloadWorkbenchTree,
} from '../src/utils/assistantApplied.ts'
import { statusVisual } from '../src/components/assistant/taskStatus.ts'

const root = fileURLToPath(new URL('..', import.meta.url))
const read = (rel: string) => readFileSync(`${root}${rel}`, 'utf8')

let pass = 0
function test(label: string, fn: () => void) {
  fn()
  pass++
  console.log(`✓ ${label}`)
}

test('diffTaskProgress 在无撤回时不附带 revertedStepKeys 字段', () => {
  const diff = diffTaskProgress(
    { status: 'awaiting_approval', steps: [{ step_key: 's1', status: 'awaiting_approval' }] },
    { status: 'completed', steps: [{ step_key: 's1', status: 'completed' }] },
  )
  assert.deepEqual(diff, {
    newlyCompletedStepKeys: ['s1'],
    enteredCompleted: true,
    enteredFailed: false,
  })
  assert.equal('revertedStepKeys' in diff, false)
})

test('diffTaskProgress 检出 completed -> awaiting_approval 与 completed -> undone 并触发刷新', () => {
  const d1 = diffTaskProgress(
    { status: 'completed', steps: [{ step_key: 's1', status: 'completed' }, { step_key: 's2', status: 'completed' }] },
    { status: 'awaiting_approval', steps: [{ step_key: 's1', status: 'completed' }, { step_key: 's2', status: 'awaiting_approval' }] },
  )
  assert.deepEqual(d1.revertedStepKeys, ['s2'])
  assert.equal(d1.enteredCompleted, false)
  assert.equal(shouldNotifyTaskProgress(d1, [{ step_key: 's1', status: 'completed' }, { step_key: 's2', status: 'awaiting_approval' }]), true)

  const d2 = diffTaskProgress(
    { status: 'awaiting_approval', steps: [{ step_key: 's1', status: 'completed' }, { step_key: 's2', status: 'awaiting_approval' }] },
    { status: 'cancelled', steps: [{ step_key: 's1', status: 'undone' }, { step_key: 's2', status: 'awaiting_approval' }] },
  )
  assert.deepEqual(d2.revertedStepKeys, ['s1'])
  assert.equal(shouldNotifyTaskProgress(d2, [{ step_key: 's1', status: 'undone' }]), true)
})

test('revertedDetailsForSteps 为各类已撤回工具生成反向同步事件', () => {
  const details = revertedDetailsForSteps(
    [
      { step_key: 's1', tool_name: 'create_api', output: { project_id: 'p1', api_id: 'a1' } },
      { step_key: 's2', tool_name: 'create_bank_operation', output: { project_id: 'p1', operation_id: 'op1' } },
      { step_key: 's3', tool_name: 'upsert_project_variable', output: { project_id: 'p1', variable_id: 'v1' } },
      { step_key: 's4', tool_name: 'register_asset_url', output: { project_id: 'p1', asset_id: 'as1' } },
      { step_key: 's5', tool_name: 'create_project', output: { project_id: 'p2' } },
    ],
    ['s1', 's2', 's3', 's4', 's5'],
    'p1',
  )
  assert.equal(details.length, 5)
  assert.equal(isApiDeletedEvent(details[0], 'a1'), true)
  assert.equal(shouldReloadWorkbenchTree(details[0]), true)
  assert.equal(shouldReloadBankOps(details[1], 'p1'), true)
  assert.equal(details[1].action, 'delete')
  assert.equal(shouldReloadBankVariables(details[2], 'p1'), true)
  assert.equal(shouldReloadAssets(details[3], 'p1'), true)
  assert.equal(shouldReloadProjectList(details[4]), true)
  assert.equal(isProjectDeletedEvent(details[4], 'p2'), true)
})

test('statusVisual 为 undone 返回 warning + close', () => {
  assert.deepEqual(statusVisual('undone'), { tone: 'warning', icon: 'close' })
})

test('TaskStepCard 与 API 封装接线取消回滚弹窗（z-index 3200）及单步撤回', () => {
  const apiSrc = read('src/api/aiAssistantV2.ts')
  assert.match(apiSrc, /export async function cancelV2Task\(\s*id: string,\s*options\?: \{ rollback\?: boolean \}/)
  assert.match(apiSrc, /export async function undoV2Effect\(taskId: string, effectId: string\)/)

  const cardSrc = read('src/components/assistant/TaskStepCard.vue')
  assert.match(cardSrc, /:z-index="3200"/)
  assert.match(cardSrc, /append-to-body/)
  assert.match(cardSrc, /cancelV2Task\(targetTaskId,\s*rollback \? \{ rollback: true \} : undefined\)/)
  assert.match(cardSrc, /undoV2Effect\(targetTaskId,\s*step\.latest_effect_id\)/)
  assert.match(cardSrc, /canUndoStep\(step\)/)
  assert.match(cardSrc, /revertedDetailsForSteps\(previousTask\?\.steps,\s*diff\.revertedStepKeys/)
})

test('zh-CN 与 en 的 aiAssistant 文案键集合与 v2Status.undone 保持一致', () => {
  const zhSrc = read('src/locales/zh-CN/aiAssistant.ts')
  const enSrc = read('src/locales/en/aiAssistant.ts')
  const requiredKeys = [
    'v2UndoStep',
    'v2StepUndone',
    'v2CancelDialogTitle',
    'v2CancelDialogDesc',
    'v2CancelDialogRollbackList',
    'v2CancelDialogSkippedHint',
    'v2CancelDialogBlockedScope',
    'v2CancelDialogBlockedSnapshot',
    'v2CancelDialogBlockedActive',
    'v2CancelKeepChanges',
    'v2CancelAndRollback',
    'v2CancelBack',
    'v2CancelledKept',
    'v2CancelledRolledBack',
    'v2CancelledRolledBackWithSkipped',
  ]
  for (const key of requiredKeys) {
    assert.match(zhSrc, new RegExp(`\\b${key}:`), `zh-CN missing ${key}`)
    assert.match(enSrc, new RegExp(`\\b${key}:`), `en missing ${key}`)
  }
  assert.match(zhSrc, /undone:\s*'已回滚'/)
  assert.match(enSrc, /undone:\s*'Rolled back'/)
  // 禁止术语检查
  const enValues = [...enSrc.matchAll(/:\s*'((?:[^'\\]|\\.)*)'/g)].map((m) => m[1]).join('\n')
  assert.equal(/\b(Folder|Match Rule|Public Viewer|datasource)\b/.test(enValues), false)
})

console.log(`\n共通过 ${pass} 项取消回滚与单步撤回守卫测试`)
