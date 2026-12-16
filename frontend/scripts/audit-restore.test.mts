/**
 * Audit snapshot & restore frontend contract guard:
 * verifies action normalization, resource label extraction, restore eligibility
 * (including environment & project.update, truncation & AI markers), and view wiring.
 */
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import {
  canRestoreAuditEntry,
  extractAuditResourceName,
  normalizeActionKind,
  RESTORABLE_AUDIT_TYPES,
} from '../src/utils/auditHelpers.ts'
import zhAudit from '../src/locales/zh-CN/audit.ts'
import enAudit from '../src/locales/en/audit.ts'
import zhProjects from '../src/locales/zh-CN/projects.ts'
import enProjects from '../src/locales/en/projects.ts'

let pass = 0
let fails = 0
function yes(cond: boolean, label: string) {
  if (cond) {
    pass++
    console.log(`✓ ${label}`)
  } else {
    fails++
    console.error(`✗ ${label}`)
  }
}

console.log('== 1) normalizeActionKind ==')
yes(normalizeActionKind('api.update') === 'update', 'api.update -> update')
yes(normalizeActionKind('environment.delete') === 'delete', 'environment.delete -> delete')
yes(normalizeActionKind('example.rollback') === 'rollback', 'example.rollback -> rollback')
yes(normalizeActionKind('project.restore') === 'restore', 'project.restore -> restore')
yes(normalizeActionKind('create') === 'create', 'create -> create')

console.log('\n== 2) extractAuditResourceName ==')
yes(
  extractAuditResourceName({
    target_type: 'api',
    detail: { method: 'GET', path: '/users', name: 'List Users' },
  }) === 'GET /users',
  'api prefers METHOD /path',
)
yes(
  extractAuditResourceName({
    target_type: 'environment',
    detail: { name: 'Staging', slug: 'staging' },
  }) === 'Staging (staging)',
  'environment formats name (slug)',
)

console.log('\n== 3) canRestoreAuditEntry ==')
yes(RESTORABLE_AUDIT_TYPES.has('environment'), 'environment is in RESTORABLE_AUDIT_TYPES')
yes(
  canRestoreAuditEntry({
    action: 'api.update',
    resource_type: 'api',
    snapshot_before: { name: 'Old' },
    snapshot_after: { name: 'New' },
    can_restore: true,
  }),
  'api.update with snapshot_before is restorable',
)
yes(
  canRestoreAuditEntry({
    action: 'environment.update',
    resource_type: 'environment',
    snapshot_before: { slug: 'prod', name: 'Prod', variables: [] },
    snapshot_after: { slug: 'prod', name: 'Prod2', variables: [] },
    can_restore: true,
  }),
  'environment.update with snapshot_before is restorable',
)
yes(
  canRestoreAuditEntry({
    action: 'environment.delete',
    resource_type: 'environment',
    snapshot_before: { slug: 'prod', name: 'Prod', variables: [] },
    snapshot_after: null,
    can_restore: true,
  }),
  'environment.delete with snapshot_before is restorable',
)
yes(
  canRestoreAuditEntry({
    action: 'project.update',
    resource_type: 'project',
    snapshot_before: { code: 'p1', name: 'Old' },
    snapshot_after: { code: 'p1', name: 'New' },
    can_restore: true,
  }),
  'project.update is restorable',
)
yes(
  !canRestoreAuditEntry({
    action: 'api.create',
    resource_type: 'api',
    snapshot_before: null,
    snapshot_after: { name: 'New' },
  }),
  'api.create is NOT restorable',
)
yes(
  !canRestoreAuditEntry({
    action: 'example.update',
    resource_type: 'example',
    snapshot_before: {
      name: 'Big',
      response_body: { __truncated__: true, original_bytes: 300000 },
      __truncated_fields__: ['response_body'],
    },
    snapshot_after: { name: 'Small' },
  }),
  'truncated snapshot is NOT restorable',
)
yes(
  !canRestoreAuditEntry({
    action: 'api.delete',
    resource_type: 'api',
    snapshot_before: {
      name: 'Huge API',
      examples: [{ name: 'Ex1', response_body: { __truncated__: true, original_bytes: 300000 } }],
    },
    snapshot_after: null,
  }),
  'nested truncated snapshot (api.delete examples) is NOT restorable',
)
yes(
  !canRestoreAuditEntry({
    action: 'api.update',
    resource_type: 'api',
    snapshot_before: { name: 'Old' },
    snapshot_after: { name: 'New' },
    can_restore: false,
  }),
  'backend can_restore=false overrides eligibility',
)

console.log('\n== 4) i18n keys & view wiring ==')
yes(Boolean(zhAudit.resourceEnvironment && enAudit.resourceEnvironment), 'audit.resourceEnvironment present in zh/en')
yes(Boolean(zhAudit.opRestore && enAudit.opRestore), 'audit.opRestore present in zh/en')
yes(Boolean(zhAudit.opRollback && enAudit.opRollback), 'audit.opRollback present in zh/en')
yes(Boolean(zhProjects.audit.environment && enProjects.audit.environment), 'projects.audit.environment present in zh/en')
yes(Boolean(zhProjects.audit.restoreOp && enProjects.audit.restoreOp), 'projects.audit.restoreOp present in zh/en')
yes(Boolean(zhProjects.audit.rollback && enProjects.audit.rollback), 'projects.audit.rollback present in zh/en')

const root = fileURLToPath(new URL('..', import.meta.url))
const apiTs = readFileSync(`${root}src/api/audit.ts`, 'utf8')
yes(!apiTs.includes("throw new Error('Audit restore is not supported')"), 'restoreAuditLog stub removed')
yes(apiTs.includes('/restore'), 'restoreAuditLog calls /restore endpoint')
yes(!apiTs.includes('snapshot_before: null,'), 'normalizeAuditLog no longer hardcodes snapshot_before: null')

console.log(`\nSummary: ${pass} passed, ${fails} failed`)
if (fails > 0) process.exit(1)
