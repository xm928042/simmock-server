/**
 * Audit snapshot & restore frontend contract guard:
 * verifies action normalization, resource label extraction, restore eligibility
 * (including environment & project.update, truncation & AI markers), and view wiring.
 */
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import {
  AUDIT_ACTION_LABEL_KEYS,
  AUDIT_RESOURCE_TYPE_LABEL_KEYS,
  auditActionLabelKey,
  auditResourceTypeLabelKey,
  canRestoreAuditEntry,
  resolveAuditJumpCandidate,
  resolveAuditJumpTarget,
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

console.log('\n== 5) 审计动作 / 资源类型 i18n 映射 ==')
{
  const auditLogs = readFileSync(`${root}src/views/AuditLogsView.vue`, 'utf8')
  const projView = readFileSync(`${root}src/views/ProjectSettingsView.vue`, 'utf8')
  const hasKey = (catalog: Record<string, any>, fullKey: string): boolean => {
    let cur: any = catalog
    for (const seg of fullKey.replace(/^audit\./, '').split('.')) {
      if (!cur || typeof cur !== 'object' || !(seg in cur)) return false
      cur = cur[seg]
    }
    return typeof cur === 'string' && cur.length > 0
  }

  // 截图里的 bank_operation.execute / ai_workflow.tool_execute 不得回落原始 action
  yes(auditActionLabelKey('bank_operation.execute') === 'audit.opExecute',
    'bank_operation.execute → audit.opExecute（不再回落原始 action 串）')
  yes(auditActionLabelKey('bank_operation.preview') === 'audit.opPreview',
    'bank_operation.preview → audit.opPreview')
  yes(auditActionLabelKey('ai_workflow.tool_execute') === 'audit.opToolExecute',
    'ai_workflow.tool_execute → audit.opToolExecute')
  yes(auditActionLabelKey('ai_action.apply') === 'audit.opApply', 'ai_action.apply → audit.opApply')
  yes(auditActionLabelKey('member.update_role') === 'audit.opUpdateRole', 'member.update_role → audit.opUpdateRole')
  yes(auditActionLabelKey('settings.storage_credentials_update') === 'audit.opStorageCredentialsUpdate',
    'settings.storage_credentials_update → audit.opStorageCredentialsUpdate')
  yes(auditActionLabelKey('unknown.something') === null, '未知动作返回 null（调用方回落原文）')

  // 后端全部 action 后缀都应有译文
  const BACKEND_ACTION_VERBS = [
    'create', 'update', 'delete', 'restore', 'rollback',
    'add', 'remove', 'update_role', 'execute', 'preview', 'apply', 'undo',
    'tool_execute', 'undo_effect', 'grant', 'revoke', 'grant_users', 'revoke_users',
    'sync_push', 'import_openapi', 'change_password', 'update_profile', 'logout',
    'blob_upload', 'to_example', 'clear', 'cleanup', 'upsert', 'storage_credentials_update',
  ]
  const missingVerbs = BACKEND_ACTION_VERBS.filter((v) => auditActionLabelKey(`x.${v}`) === null)
  yes(missingVerbs.length === 0,
    `后端 ${BACKEND_ACTION_VERBS.length} 个 action 后缀全部有映射（漏：${missingVerbs.join(', ') || '无'}）`)

  const missingActionLocale: string[] = []
  for (const [verb, key] of Object.entries(AUDIT_ACTION_LABEL_KEYS)) {
    if (!hasKey(zhAudit as Record<string, any>, key) || !hasKey(enAudit as Record<string, any>, key)) {
      missingActionLocale.push(`${verb}→${key}`)
    }
  }
  yes(missingActionLocale.length === 0,
    `动作文案 key 中英齐全（漏：${missingActionLocale.join(', ') || '无'}）`)

  // 截图里的 bank_operation 资源类型标签必须翻译
  yes(auditResourceTypeLabelKey('bank_operation') === 'audit.resourceBankOperation',
    'bank_operation → audit.resourceBankOperation（不再显示原始下划线值）')
  yes(auditResourceTypeLabelKey('project_member') === 'audit.resourceMember',
    'project_member → audit.resourceMember')
  yes(auditResourceTypeLabelKey('ai_config') === 'audit.resourceAiConfig', 'ai_config → audit.resourceAiConfig')
  yes(auditResourceTypeLabelKey('datasource_preset_grant') === 'audit.resourceDatasourcePresetGrant',
    'datasource_preset_grant → audit.resourceDatasourcePresetGrant')
  yes(auditResourceTypeLabelKey('unknown_type') === null, '未知资源类型返回 null（调用方回落原文）')

  const BACKEND_TARGET_TYPES = [
    'project', 'api', 'example', 'directory', 'environment', 'project_member',
    'user', 'comment', 'asset', 'asset_blob', 'bank_variable', 'bank_operation',
    'data_source', 'datasource_preset', 'datasource_preset_grant', 'datasource_user_grant',
    'ai_config', 'ai_workflow_effect', 'request_log', 'system_setting', 'project_token',
    'member', 'ai_user_grant', 'ds_grant',
  ]
  const missingTypes = BACKEND_TARGET_TYPES.filter((t) => auditResourceTypeLabelKey(t) === null)
  yes(missingTypes.length === 0,
    `后端全部 target_type（含历史旧值）都有映射（漏：${missingTypes.join(', ') || '无'}）`)

  const missingResourceLocale: string[] = []
  for (const [type, key] of Object.entries(AUDIT_RESOURCE_TYPE_LABEL_KEYS)) {
    if (!hasKey(zhAudit as Record<string, any>, key) || !hasKey(enAudit as Record<string, any>, key)) {
      missingResourceLocale.push(`${type}→${key}`)
    }
  }
  yes(missingResourceLocale.length === 0,
    `资源类型文案 key 中英齐全（漏：${missingResourceLocale.join(', ') || '无'}）`)

  // 两个审计表视图都走共享映射，而不是各自维护残缺 if 链 / 小 map
  for (const [label, src] of [['AuditLogsView', auditLogs], ['ProjectSettingsView', projView]] as const) {
    yes(src.includes('auditActionLabelKey(action)') && src.includes('auditResourceTypeLabelKey(type)'),
      `${label} 使用共享的 action / resource 映射`)
    yes(!/if \(kind === 'create'\) return t\(/.test(src),
      `${label} 不再维护残缺的 action if 链`)
  }

  // 中文界面资源类型 API → 接口；筛选下拉也不能再写死 label="API"
  yes((zhAudit as Record<string, any>).resourceApi === '接口', '中文 audit.resourceApi = 接口')
  yes((enAudit as Record<string, any>).resourceApi === 'API', '英文 audit.resourceApi = API')
  yes(auditLogs.includes(":label=\"t('audit.resourceApi')\"") && !auditLogs.includes('label="API"'),
    'AuditLogsView 筛选器 API 选项走 i18n')
  yes(projView.includes(":label=\"t('audit.resourceApi')\"") && !projView.includes('label="API"'),
    'ProjectSettingsView 筛选器 API 选项走 i18n')

  // 多行展开：审计表必须带 row-key="id"（否则详情回填触发 deep watch 的 setData，
  // updateExpandRows 在无 rowKey 时直接把 expandRows 清空，已展开行被收起）
  yes(/<el-table[\s\S]*?row-key="id"[\s\S]*?@expand-change="onExpandAudit"/.test(auditLogs),
    'AuditLogsView 审计表设置 row-key="id"（多行展开不被详情回填清空）')
  yes(/<el-table[\s\S]*?row-key="id"[\s\S]*?@expand-change="onAuditExpand"/.test(projView),
    'ProjectSettingsView 审计表设置 row-key="id"')

  // 展开区只保留字段级 diff，不再并列「查看完整 JSON」+「无快照数据」两套
  const diffSrc = readFileSync(`${root}src/components/AuditDiff.vue`, 'utf8')
  yes(diffSrc.includes('hasSnapshot') && diffSrc.includes("t('audit.noSnapshot')"),
    '无快照时只显示单行「无快照数据」')
  yes(!diffSrc.includes('showRaw') && !diffSrc.includes('hideRaw') && !diffSrc.includes('ad-raw'),
    'AuditDiff 已移除与字段 diff 重复的「完整 JSON」视图')
  yes(diffSrc.includes("t('audit.noFieldDiff')"), '有快照但无字段变化时保留「无字段级变更」')
}

console.log('\n== 6) 审计资源 → 工作台接口 / 响应模板跳转 ==')
{
  const eqTarget = (actual: unknown, expected: unknown, label: string): void => {
    yes(JSON.stringify(actual) === JSON.stringify(expected), label)
  }
  const rowBase = {
    project_id: 'p-1',
    resource_type: 'example',
    target_id: 'ex-1',
    action: 'example.update',
    detail: { api_id: 'api-1', name: 'vip-order' },
    snapshot_before: null,
    snapshot_after: null,
  }
  eqTarget(
    resolveAuditJumpTarget(rowBase),
    { projectId: 'p-1', apiId: 'api-1', exampleId: 'ex-1' },
    '响应模板审计行 → 对应接口 + 响应模板（detail.api_id）',
  )
  eqTarget(
    resolveAuditJumpTarget({
      ...rowBase,
      detail: null,
      snapshot_after: { id: 'ex-1', api_id: 'api-9', name: 'vip-order' },
    }),
    { projectId: 'p-1', apiId: 'api-9', exampleId: 'ex-1' },
    'detail 缺 api_id 时从快照回填 api_id',
  )
  eqTarget(
    resolveAuditJumpTarget({
      ...rowBase,
      target_id: null,
      resource_id: 'ex-2',
      detail: null,
      snapshot_before: { id: 'ex-2', api_id: 'api-8' },
    }),
    { projectId: 'p-1', apiId: 'api-8', exampleId: 'ex-2' },
    'target_id 缺失时支持 resource_id / 快照 id 兜底',
  )
  eqTarget(
    resolveAuditJumpTarget({
      ...rowBase,
      action: 'request_log.to_example',
      detail: { api_id: 'api-3', log_id: 'log-1' },
      target_id: 'ex-3',
    }),
    { projectId: 'p-1', apiId: 'api-3', exampleId: 'ex-3' },
    'request_log.to_example 生成的模板同样可跳转',
  )
  eqTarget(
    resolveAuditJumpTarget({
      ...rowBase,
      resource_type: 'api',
      target_type: 'api',
      target_id: 'api-1',
      action: 'api.update',
      detail: { method: 'GET', path: '/vip' },
    }),
    { projectId: 'p-1', apiId: 'api-1' },
    '接口审计行 → 对应接口（无 exampleId）',
  )
  eqTarget(resolveAuditJumpTarget({ ...rowBase, action: 'example.delete' }), null,
    '已删除模板不生成跳转目标（避免跳到不存在的模板）')
  eqTarget(resolveAuditJumpTarget({ ...rowBase, action: 'api.delete', resource_type: 'api' }), null,
    '已删除接口不生成跳转目标')
  eqTarget(resolveAuditJumpTarget({ ...rowBase, detail: null }), null,
    '缺少 api_id 且无快照时返回 null')
  eqTarget(resolveAuditJumpTarget({ ...rowBase, project_id: null }), null,
    '缺少 project_id 时返回 null')
  eqTarget(resolveAuditJumpTarget({ ...rowBase, resource_type: 'project' }), null,
    '非接口/模板类型返回 null')

  const auditLogs = readFileSync(`${root}src/views/AuditLogsView.vue`, 'utf8')
  const projView = readFileSync(`${root}src/views/ProjectSettingsView.vue`, 'utf8')
  for (const [label, src] of [['AuditLogsView', auditLogs], ['ProjectSettingsView', projView]] as const) {
    yes(src.includes('resolveAuditJumpTarget') && src.includes('function openAuditTarget(row: AuditLogEntry)'),
      `${label} 接入审计资源跳转`)
    yes(src.includes('@click.stop="openAuditTarget(row)"')
      && src.includes('class="audit-resource-name audit-resource-link"'),
      `${label} 资源名渲染为可点击链接（止冒泡）`)
    yes(src.includes("name: 'workbench-api'")
      && src.includes('params: { id: target.projectId, apiId: target.apiId }')
      && src.includes('target.exampleId ? { query: { exampleId: target.exampleId } }'),
      `${label} 跳转到 workbench-api 并携带 exampleId`)
    yes(/(?:resolveAuditJumpCandidate|auditJumpCandidate)\(/.test(src)
      && src.includes('resolveJumpTargetBySearch(row)')
      && src.includes('globalSearch(queryId, { silent: true })'),
      `${label} 对工作流/AI 审计行按传入 id 反查所属接口（globalSearch 静默）`)
    yes(src.includes("ElMessage.warning(t('audit.openResourceMissing'))"),
      `${label} 资源已删除/反查不到时给单条提示`)
  }

  // AI 工作流 tool_execute 审计行：detail 无 api_id，但候选存在，点击时按模板 id 反查
  const workflowExampleRow = {
    project_id: 'p-1',
    resource_type: 'example',
    target_id: 'ex-9',
    action: 'ai_workflow.tool_execute',
    detail: { tool_name: 'update_example', ai_step_id: 'step-1' },
    snapshot_before: null,
    snapshot_after: null,
  }
  eqTarget(
    resolveAuditJumpCandidate(workflowExampleRow),
    { kind: 'example', projectId: 'p-1', apiId: null, exampleId: 'ex-9', directoryId: null },
    '工作流 update_example 审计行：候选存在，apiId 留待反查',
  )
  eqTarget(resolveAuditJumpTarget(workflowExampleRow), null,
    '缺 api_id 时纯函数仍返回 null（由视图异步反查补全）')
  eqTarget(
    resolveAuditJumpCandidate({
      ...workflowExampleRow,
      detail: { tool_name: 'delete_example' },
    }),
    null,
    '工作流 delete_example 审计行不生成跳转候选（模板已删除）',
  )
  eqTarget(
    resolveAuditJumpCandidate({
      ...workflowExampleRow,
      resource_type: 'api',
      detail: { tool_name: 'delete_api' },
    }),
    null,
    '工作流 delete_api 审计行不生成跳转候选（接口已删除）',
  )
  eqTarget(
    resolveAuditJumpCandidate({
      ...workflowExampleRow,
      action: 'ai_action.apply',
      detail: { action: 'delete' },
    }),
    null,
    'AI 动作 detail.action=delete 不生成跳转候选',
  )
  eqTarget(
    resolveAuditJumpCandidate({
      ...workflowExampleRow,
      action: 'ai_action.undo',
    }),
    null,
    'ai_action.undo 的 target_id 是 action id，不生成跳转候选',
  )
  eqTarget(
    resolveAuditJumpCandidate({
      ...workflowExampleRow,
      resource_type: 'api',
      target_id: 'api-9',
      detail: { tool_name: 'create_api' },
    }),
    { kind: 'api', projectId: 'p-1', apiId: 'api-9', exampleId: null, directoryId: null },
    '工作流 create_api 审计行可直接跳转接口',
  )
  eqTarget(
    resolveAuditJumpTarget({
      project_id: 'p-1',
      resource_type: 'directory',
      target_id: 'dir-9',
      action: 'directory.update',
      detail: { name: 'orders' },
    }),
    { projectId: 'p-1', directoryId: 'dir-9' },
    '目录审计行 → 工作台并携带 dirId',
  )
  eqTarget(
    resolveAuditJumpTarget({
      project_id: 'p-1',
      resource_type: 'directory',
      target_id: 'dir-9',
      action: 'ai_workflow.tool_execute',
      detail: { tool_name: 'delete_directory' },
    }),
    null,
    '工作流 delete_directory 审计行不跳转已删除目录',
  )
  const workbenchSrc = readFileSync(`${root}src/views/WorkbenchView.vue`, 'utf8')
  const treeSrc = readFileSync(`${root}src/components/workbench/DirectoryTree.vue`, 'utf8')
  yes(auditLogs.includes("name: 'workbench-home'") && auditLogs.includes('query: { dirId: target.directoryId }'),
    'AuditLogsView 目录跳转到 workbench-home?dirId=')
  yes(workbenchSrc.includes(':focus-dir-id="focusDirId"') && workbenchSrc.includes("route.query.dirId"),
    'WorkbenchView 从 route.query.dirId 传 focus-dir-id')
  yes(treeSrc.includes('focusDirId?: string | null') && treeSrc.includes('async function focusDirectory()')
    && treeSrc.includes("const key = `dir-${id}`") && treeSrc.includes('setCurrentKey(key)'),
    'DirectoryTree 按 focusDirId 展开父链并定位目录节点')

  // 重复 toast：API 不存在时 example-hits 必须静默（只保留 apiGone 一条提示）
  const detailView = readFileSync(`${root}src/views/ApiDetailView.vue`, 'utf8')
  yes(/getExampleHits\([^)]*\{[^}]*\bsilent:\s*true\b/.test(detailView),
    '★loadExampleHits 传 silent:true（API 不存在时不再叠红色「接口不存在」双 toast）')
}

console.log(`\nSummary: ${pass} passed, ${fails} failed`)
if (fails > 0) process.exit(1)
