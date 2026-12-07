/**
 * Iteration 4B AI Workflow Engine unit & contract guard test.
 *
 * Run: cd frontend && node --experimental-strip-types scripts/iter4b-ai-workflow.test.mts
 */
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'

import {
  canApproveStep,
  canGrantStep,
  canPauseTask,
  canReconcileTask,
  canRejectStep,
  canResumeTask,
  canRunTask,
  formatUsdCost,
  inferDirectActionGrantSpec,
  isLatestUndoableEffect,
  maskApiKeyHint,
  parseSseEventChunk,
  parseUuidCsvList,
  statusTagType,
  validateWorkflowDagDraft,
} from '../src/utils/aiWorkflowState.ts'
import zhAiWorkflow from '../src/locales/zh-CN/aiWorkflow.ts'
import enAiWorkflow from '../src/locales/en/aiWorkflow.ts'

const root = resolve(import.meta.dirname, '..')

function collectKeys(obj: Record<string, unknown>, prefix = ''): string[] {
  const keys: string[] = []
  for (const [k, v] of Object.entries(obj)) {
    const full = prefix ? `${prefix}.${k}` : k
    if (v && typeof v === 'object' && !Array.isArray(v)) {
      keys.push(...collectKeys(v as Record<string, unknown>, full))
    } else {
      keys.push(full)
    }
  }
  return keys.sort()
}

// 1. LIFO effect scope undo predicate
{
  const scopes = [
    { effect_scope_key: 'project:p1', active_effect_id: null, epoch: 3 },
    { effect_scope_key: 'locked:p2', active_effect_id: 'e-active', epoch: 1 },
  ]
  assert.equal(
    isLatestUndoableEffect(
      { state: 'succeeded', effect_scope_key: 'project:p1', scope_epoch: 3 },
      scopes,
    ),
    true,
  )
  assert.equal(
    isLatestUndoableEffect(
      { state: 'succeeded', effect_scope_key: 'project:p1', scope_epoch: 2 },
      scopes,
    ),
    false,
  )
  assert.equal(
    isLatestUndoableEffect(
      { state: 'succeeded', effect_scope_key: 'locked:p2', scope_epoch: 1 },
      scopes,
    ),
    false,
  )
  assert.equal(
    isLatestUndoableEffect(
      { state: 'undone', effect_scope_key: 'project:p1', scope_epoch: 3 },
      scopes,
    ),
    false,
  )
}

// 2. Workflow state machine action & grant predicates
{
  assert.equal(canApproveStep({ status: 'awaiting_approval' }, { status: 'awaiting_approval' }), true)
  assert.equal(canApproveStep({ status: 'awaiting_clarification' }, { status: 'awaiting_approval' }), false)
  assert.equal(canApproveStep({ status: 'awaiting_approval' }, { status: 'succeeded' }), false)
  assert.equal(canRejectStep({ status: 'awaiting_approval' }, { status: 'awaiting_approval' }), true)
  assert.equal(canRejectStep({ status: 'awaiting_reconcile' }, { status: 'ambiguous' }), false)
  assert.equal(canGrantStep({ grant_mode: 'session_grantable' }), true)
  assert.equal(canGrantStep({ grant_mode: 'per_action' }), false)
  assert.equal(canRunTask({ status: 'awaiting_approval', pause_requested: false }), true)
  assert.equal(canRunTask({ status: 'awaiting_approval', pause_requested: true }), false)
  assert.equal(canPauseTask({ status: 'running' }), true)
  assert.equal(canPauseTask({ status: 'awaiting_outline' }), false)
  assert.equal(canResumeTask({ status: 'paused' }), true)
  assert.equal(canResumeTask({ status: 'awaiting_approval' }), false)
  assert.equal(canReconcileTask({ status: 'awaiting_reconcile' }), true)
  assert.equal(statusTagType('completed'), 'success')
  assert.equal(statusTagType('ambiguous'), 'warning')
  assert.equal(statusTagType('failed'), 'danger')
  assert.deepEqual(inferDirectActionGrantSpec('template', false), {
    capability: 'template_edit',
    action: 'update',
  })
  assert.deepEqual(inferDirectActionGrantSpec('sql', false), {
    capability: 'sql_operation',
    action: 'create',
  })
  assert.equal(inferDirectActionGrantSpec('delete', false), null)
  assert.deepEqual(parseUuidCsvList('a, b\nc'), ['a', 'b', 'c'])
}

// 3. DAG validation (whitespace step_key, cycles, missing deps)
{
  assert.deepEqual(validateWorkflowDagDraft([]), { code: 'empty_steps' })
  assert.deepEqual(
    validateWorkflowDagDraft([{ step_key: ' s1 ', depends_on: [] }]),
    { code: 'whitespace_step_key', stepKey: ' s1 ' },
  )
  assert.deepEqual(
    validateWorkflowDagDraft([
      { step_key: 's1', depends_on: ['s2'] },
      { step_key: 's2', depends_on: ['s1'] },
    ]),
    { code: 'cycle_detected', stepKey: 's1' },
  )
  assert.equal(
    validateWorkflowDagDraft([
      { step_key: 's1', depends_on: [] },
      { step_key: 's2', depends_on: ['s1'] },
    ]),
    null,
  )
}

// 4. Formatting & SSE event parser
{
  assert.equal(formatUsdCost(0.123456), '$0.1235')
  assert.equal(formatUsdCost(null), '$0.0000')
  assert.equal(maskApiKeyHint(true), 'sk-••••••••')
  assert.equal(maskApiKeyHint(false), '')
  assert.deepEqual(
    parseSseEventChunk('event: open\ndata: {"conversation_id":"1"}\n\nevent: delta\ndata: {"delta":"hi"}\n\n'),
    [
      { event: 'open', data: '{"conversation_id":"1"}' },
      { event: 'delta', data: '{"delta":"hi"}' },
    ],
  )
}

// 5. Static contract guards: zero /api/vN, correct provider/replan endpoints, zero v-html, zero hardcoded CJK
{
  const apiSrc = readFileSync(resolve(root, 'src/api/aiWorkflow.ts'), 'utf8')
  assert.equal(/\/api\/v\d+/i.test(apiSrc), false, 'aiWorkflow.ts must never use /api/vN')
  assert.ok(apiSrc.includes("'/api/ai/providers'"), 'must use /api/ai/providers')
  assert.ok(apiSrc.includes("'/api/users/me/ai-config'"), 'must use /api/users/me/ai-config')
  assert.ok(apiSrc.includes('/api/ai/usage${qs}') && apiSrc.includes('project_ref='))
  assert.ok(apiSrc.includes('/api/ai/workflows/tasks${qs}') && apiSrc.includes('project_ref='))
  assert.ok(apiSrc.includes('encodeURIComponent('), 'aiWorkflow.ts must URL-encode path params')

  for (const rel of ['src/views/AiWorkflowView.vue', 'src/components/AiWorkflowPanel.vue']) {
    const viewSrc = readFileSync(resolve(root, rel), 'utf8')
    assert.equal(/\bv-html\b/.test(viewSrc), false, `${rel} must never use v-html`)
    assert.equal(/<component\b/i.test(viewSrc), false, `${rel} must not use dynamic <component>`)
    assert.equal(/\bstyle="/i.test(viewSrc), false, `${rel} must not use inline style=`)
    const templatePart = viewSrc.split('<script setup')[0] ?? viewSrc
    const templateNoComments = templatePart.replace(/<!--[\s\S]*?-->/g, '')
    assert.equal(
      /[\u4e00-\u9fff]/.test(templateNoComments),
      false,
      `${rel} template must not contain hardcoded CJK text`,
    )
  }

  const routerSrc = readFileSync(resolve(root, 'src/router.ts'), 'utf8')
  assert.ok(routerSrc.includes("name: 'ai-workflow'"))
  assert.ok(routerSrc.includes("name: 'workbench-ai-workflow'"))

  assert.deepEqual(
    collectKeys(zhAiWorkflow as unknown as Record<string, unknown>),
    collectKeys(enAiWorkflow as unknown as Record<string, unknown>),
    'zh-CN/aiWorkflow.ts and en/aiWorkflow.ts must have identical key structure',
  )
}

console.log('iter4b-ai-workflow.test.mts: ALL PASSED')
