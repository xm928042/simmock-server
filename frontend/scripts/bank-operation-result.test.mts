/**
 * Behavioral unit tests using literal backend response fixtures for:
 * - `normalizeOperationResult` (HTTP/DB/Redis/two-hop write preview)
 * - `buildNormalizedHttpConfig` + `urlencoded` round-trip
 * - `isRedisWriteCommand` & `isNonIdempotentHttpMethod`
 * - `normalizeApiSteps` / `resolveStepBankOp` / `assignBankOpToStep` / `createBankOpStep`
 * - `safePostLoginRedirect`
 *
 * Run: cd frontend && node --experimental-strip-types scripts/bank-operation-result.test.mts
 */
import {
  buildNormalizedHttpConfig,
  isNonIdempotentHttpMethod,
  isRedisWriteCommand,
  normalizeOperationResult,
  urlencodedFromBackend,
} from '../src/utils/bankOperationResult.ts'
import {
  assignBankOpToStep,
  createBankOpStep,
  formatBankOpStepLabel,
  normalizeApiSteps,
  resolveStepBankOp,
} from '../src/utils/apiSteps.ts'
import { safePostLoginRedirect } from '../src/utils/desktopAuth.ts'

let pass = 0
let fail = 0

function eq(actual: unknown, expected: unknown, label: string) {
  const a = JSON.stringify(actual)
  const b = JSON.stringify(expected)
  if (a === b) {
    pass += 1
    console.log(`PASS ${label}`)
  } else {
    fail += 1
    console.error(`FAIL ${label}\n  got:  ${a}\n  want: ${b}`)
  }
}

// 1) Real backend `execute_http_bank_call` payload with `captured_vars`
const rawHttpExec = {
  operation_key: 'fetch_token',
  op_type: 'http_request',
  status_code: 201,
  final_url: 'https://api.example.com/oauth/token',
  headers: { 'content-type': 'application/json' },
  body: { access_token: 'tok_abc', expires_in: 3600 },
  captured_vars: { token: 'tok_abc' },
  duration_ms: 42,
}
const normHttp = normalizeOperationResult(rawHttpExec)
eq(normHttp.op_type, 'http_call', 'normalizes http_request to http_call')
eq(normHttp.status_code, 201, 'preserves top-level HTTP status_code')
eq(normHttp.result, {
  status_code: 201,
  final_url: 'https://api.example.com/oauth/token',
  headers: { 'content-type': 'application/json' },
  body: { access_token: 'tok_abc', expires_in: 3600 },
}, 'assembles HTTP result object when backend omits result/result_json')
eq(normHttp.capture, { token: 'tok_abc' }, 'maps captured_vars into capture')
eq(normHttp.need_confirm, false, 'non-preview payload has need_confirm=false')

// 2) Real backend two-hop write confirmation payload from `execute_bank_operation`
const rawWritePreview = {
  preview_only: true,
  needs_confirmation: true,
  confirm_token: 'ctok_live_987',
  confirm_expires_at: '2026-12-28T10:05:00Z',
  operation_key: 'update_status',
  op_type: 'db_query',
  duration_ms: 0,
  status_code: null,
  result: null,
  result_json: null,
  capture: {},
  captured_vars: {},
  captured_mutations: [],
  write_preview: {
    needs_confirmation: true,
    confirm_token: 'ctok_live_987',
    confirm_expires_at: '2026-12-28T10:05:00Z',
    preview_sql: 'UPDATE orders SET status = 2 WHERE id = 10',
    estimated_rows: null,
  },
}
const normPreview = normalizeOperationResult(rawWritePreview)
eq(normPreview.preview_only, true, 'preserves preview_only flag')
eq(normPreview.need_confirm, true, 'maps write_preview.needs_confirmation to need_confirm')
eq(normPreview.confirm_token, 'ctok_live_987', 'maps confirm_token from write_preview')
eq(normPreview.confirm_expires_at, '2026-12-28T10:05:00Z', 'maps confirm_expires_at')
eq(normPreview.preview_sql, 'UPDATE orders SET status = 2 WHERE id = 10', 'maps preview_sql')
eq(normPreview.estimated_rows, null, 'keeps null estimated_rows (never fabricates 0)')
eq(normPreview.count_unavailable, true, 'marks count_unavailable when write preview lacks estimate')

// 3) Legacy db_query shape with `result_json` & `captured_vars`
const rawDbLegacy = {
  op_type: 'db_query',
  result_json: { rows: [{ id: 7 }], row_count: 1 },
  captured_vars: { user_id: 7 },
  written_vars: { user_id: '7' },
}
const normDb = normalizeOperationResult(rawDbLegacy)
eq(normDb.result, { rows: [{ id: 7 }], row_count: 1 }, 'falls back result to result_json')
eq(normDb.capture, { user_id: 7 }, 'falls back capture to captured_vars')
eq(normDb.status_code, 200, 'defaults status_code to 200 when absent')
eq(normDb.written_vars, { user_id: '7' }, 'preserves written_vars map')

// 4) `buildNormalizedHttpConfig` aligned with Core/backend fields + urlencoded round-trip
const cfg = buildNormalizedHttpConfig({
  http_method: 'POST',
  http_url: 'https://api.example.com/submit',
  http_query: { env: 'staging' },
  http_headers: { 'X-App': 'simmock' },
  http_body_format: 'urlencoded',
  http_urlencoded: [
    { key: 'grant_type', value: 'client_credentials', enabled: true, type: 'text', asset_id: null },
    { key: 'disabled_key', value: 'skip', enabled: false, type: 'text', asset_id: null },
  ],
  http_form_data: [
    { key: 'note', value: 'hello', enabled: true, type: 'text', asset_id: null },
  ],
  http_follow_redirects: false,
  timeout_ms: 8500,
})
eq(cfg?.query, { env: 'staging' }, 'includes explicit query map')
eq(cfg?.body_format, 'urlencoded', 'preserves body_format')
eq(cfg?.urlencoded, { grant_type: 'client_credentials' }, 'serializes enabled urlencoded rows into object map')
eq(cfg?.timeout_ms, 8500, 'includes timeout_ms in http_config')
eq(cfg?.follow_redirects, false, 'preserves follow_redirects=false')
eq(
  urlencodedFromBackend(cfg?.urlencoded),
  [{ key: 'grant_type', value: 'client_credentials', enabled: true, type: 'text', asset_id: null }],
  'round-trips urlencoded object map back to wire rows',
)

// 5) Redis write detection & non-idempotent HTTP methods
eq(isRedisWriteCommand('SET'), true, 'detects Redis SET as write')
eq(isRedisWriteCommand('hdel key field'), true, 'detects Redis HDEL as write')
eq(isRedisWriteCommand('GET'), false, 'keeps Redis GET read-only')
eq(isRedisWriteCommand('HGETALL'), false, 'keeps Redis HGETALL read-only')
eq(isNonIdempotentHttpMethod('POST'), true, 'POST is non-idempotent')
eq(isNonIdempotentHttpMethod('DELETE'), true, 'DELETE is non-idempotent')
eq(isNonIdempotentHttpMethod('GET'), false, 'GET is idempotent')
eq(isNonIdempotentHttpMethod('HEAD'), false, 'HEAD is idempotent')

// 6) `ScenarioStepSpec` normalization & round-trip (must NOT drop steps without `op_id`)
const rawSteps = [
  {
    id: 's_bank',
    kind: 'bank_op',
    operation_key: 'fetch_token',
    operation_set_slug: 'auth',
    target_set_slug: 'session',
    extract: [{ var: 'tok', path: '$.body.access_token' }],
    assertions: [],
    timeout_ms: 5000,
  },
  { id: 's_var', kind: 'set_var', var_name: 'tenant', value: 'acme', target_set_slug: 'global' },
  { id: 's_delay', kind: 'delay', delay_ms: 250 },
  { op_id: 'legacy-uuid-1', required: false, fallback: { tok: 'fallback' } },
  { id: 's_empty_bad', kind: 'bank_op' },
]
const normalizedSteps = normalizeApiSteps(rawSteps)
eq(normalizedSteps.length, 4, 'keeps canonical bank_op/set_var/delay and legacy op_id; drops incomplete bank_op')
eq(normalizedSteps[0].operation_key, 'fetch_token', 'preserves operation_key')
eq(normalizedSteps[0].operation_set_slug, 'auth', 'preserves operation_set_slug')
eq(normalizedSteps[0].target_set_slug, 'session', 'preserves target_set_slug')
eq(normalizedSteps[0].extract, [{ var: 'tok', path: '$.body.access_token' }], 'preserves extract rules')
eq(normalizedSteps[1].kind, 'set_var', 'preserves set_var step without op_id')
eq(normalizedSteps[2].delay_ms, 250, 'preserves delay step without op_id')
eq(normalizedSteps[3].kind, 'bank_op', 'normalizes legacy op_id step to kind=bank_op')

const opsCatalog = [
  { id: 'op-1', key: 'fetch_token', set_slug: 'auth', name: 'Fetch Token' },
  { id: 'op-2', key: 'fetch_token', set_slug: 'billing', name: 'Fetch Billing Token' },
]
eq(resolveStepBankOp(normalizedSteps[0], opsCatalog)?.id, 'op-1', 'resolves bank op by (set_slug, key)')
eq(formatBankOpStepLabel(opsCatalog[1]), 'billing / Fetch Billing Token', 'formats <set_slug> / <op_name> label')

const createdStep = createBankOpStep(opsCatalog[1], 0, 10_000)
eq(createdStep.kind, 'bank_op', 'created step has kind=bank_op')
eq(createdStep.operation_key, 'fetch_token', 'created step sets operation_key')
eq(createdStep.operation_set_slug, 'billing', 'created step sets operation_set_slug')
eq(createdStep.op_id, undefined, 'created step omits legacy op_id when op.key exists')
assignBankOpToStep(normalizedSteps[3], opsCatalog[0])
eq(normalizedSteps[3].operation_key, 'fetch_token', 'assignBankOpToStep migrates legacy step to operation_key')
eq(normalizedSteps[3].operation_set_slug, 'auth', 'assignBankOpToStep sets operation_set_slug')
eq(normalizedSteps[3].op_id, undefined, 'assignBankOpToStep clears legacy op_id')

// 7) 401 redirect target safety
eq(safePostLoginRedirect('/projects/demo/workbench?tab=bank#vars'), '/projects/demo/workbench?tab=bank#vars', 'keeps relative path + query + hash')
eq(safePostLoginRedirect('https://attacker.example/login'), '/projects', 'blocks absolute external redirect')

console.log(`\nbank-operation-result: ${pass} passed, ${fail} failed`)
if (fail > 0) process.exit(1)
