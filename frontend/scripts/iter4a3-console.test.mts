/**
 * Iteration 4A3 Team Console unit & integration guard test.
 *
 * Verifies:
 *   1) Pure trend/masking/env-summary helpers in src/utils/loadTrends.ts;
 *   2) Versionless /api/projects/... endpoints & exported functions in all 4 new API clients;
 *   3) Router, WorkbenchView (FULL_WIDTH_ROUTES + canManageAdmin), AppShell nav, and assistantPageContext wiring;
 *   4) Bilingual locale parity (teamConsole + shell.nav) and zero unused teamConsole keys.
 *
 * Run: cd frontend && node --experimental-strip-types scripts/iter4a3-console.test.mts
 */
import assert from 'node:assert/strict'
import { readFileSync, readdirSync, statSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { join } from 'node:path'

import {
  buildTrendChartPoints,
  buildTrendPolylinePoints,
  computeEnvScopeSummary,
  formatLatencyMs,
  formatPercent,
  maskSecretVariableValue,
} from '../src/utils/loadTrends.ts'
import { specificErrorText, userFacingErrorText } from '../src/utils/errorText.ts'
import { i18n } from '../src/locales/index.ts'
import zhTeamConsole from '../src/locales/zh-CN/teamConsole.ts'
import enTeamConsole from '../src/locales/en/teamConsole.ts'
import zhShell from '../src/locales/zh-CN/shell.ts'
import enShell from '../src/locales/en/shell.ts'
import { PAGE_LABEL_KEYS } from '../src/utils/assistantPageContext.ts'

const root = fileURLToPath(new URL('..', import.meta.url))
const read = (rel: string) => readFileSync(join(root, rel), 'utf8')

let pass = 0
let fails = 0
function check(label: string, fn: () => void) {
  try {
    fn()
    pass += 1
    console.log(`✓ ${label}`)
  } catch (err) {
    fails += 1
    console.error(`✗ ${label}: ${(err as Error).message}`)
  }
}

// 1) Pure helpers in loadTrends.ts
check('1.1 buildTrendPolylinePoints handles empty and invalid dims', () => {
  assert.equal(buildTrendPolylinePoints([], 480, 120), '')
  assert.equal(buildTrendPolylinePoints([10, 20], 0, 120), '')
  assert.equal(buildTrendPolylinePoints([10, 20], 480, -10), '')
})

check('1.2 buildTrendPolylinePoints handles single & constant values cleanly', () => {
  assert.equal(buildTrendPolylinePoints([42], 480, 120, 10), '240,60')
  assert.deepEqual(buildTrendChartPoints([42], 480, 120, 10), [{ x: 240, y: 60, value: 42 }])
  assert.equal(buildTrendPolylinePoints([5, 5, 5], 120, 100, 10), '10,50 60,50 110,50')
})

check('1.3 buildTrendPolylinePoints maps increasing series top-to-bottom, sanitizes NaN, and handles huge spans', () => {
  const pts = buildTrendPolylinePoints([0, 50, 100], 120, 100, 10)
  assert.equal(pts, '10,90 60,50 110,10')
  const sanitized = buildTrendPolylinePoints([Number.NaN, 10], 120, 100, 10)
  assert.equal(sanitized, '10,90 110,10')
  const huge = buildTrendPolylinePoints([-1e308, 0, 1e308], 120, 100, 10)
  assert.equal(huge.includes('NaN'), false)
  assert.equal(huge, '10,90 60,50 110,10')
})

check('1.8 specificErrorText & userFacingErrorText parse Rust ApiErrorBody { error: { code, message_zh, message_en } }', () => {
  const prev = i18n.global.locale.value
  try {
    const axiosErr = {
      response: {
        data: {
          error: {
            code: 'server.conflict',
            message_zh: '同项目下已存在相同 slug 的环境',
            message_en: 'An environment with this slug already exists',
            request_id: 'req-123',
          },
        },
      },
    }
    i18n.global.locale.value = 'zh-CN'
    assert.equal(specificErrorText(axiosErr), '同项目下已存在相同 slug 的环境')
    assert.equal(userFacingErrorText(axiosErr), '同项目下已存在相同 slug 的环境')

    i18n.global.locale.value = 'en'
    assert.equal(specificErrorText(axiosErr), 'An environment with this slug already exists')
    assert.equal(userFacingErrorText(axiosErr), 'An environment with this slug already exists')
  } finally {
    i18n.global.locale.value = prev
  }
})

check('1.4 formatPercent formats ratios and guards non-finite inputs', () => {
  assert.equal(formatPercent(0.955), '95.5%')
  assert.equal(formatPercent(1), '100.0%')
  assert.equal(formatPercent(0), '0.0%')
  assert.equal(formatPercent(Number.NaN), '0.0%')
})

check('1.5 formatLatencyMs formats ms, seconds, and invalid values', () => {
  assert.equal(formatLatencyMs(4.25), '4.25 ms')
  assert.equal(formatLatencyMs(42.5), '42.5 ms')
  assert.equal(formatLatencyMs(1250), '1.25 s')
  assert.equal(formatLatencyMs(-1), '—')
  assert.equal(formatLatencyMs(Number.POSITIVE_INFINITY), '—')
})

check('1.6 maskSecretVariableValue never exposes secret defaults', () => {
  assert.equal(maskSecretVariableValue(true, 'super-secret-value'), '••••••••')
  assert.equal(maskSecretVariableValue(true, null), '••••••••')
  assert.equal(maskSecretVariableValue(false, 'https://api.example.com'), 'https://api.example.com')
  assert.equal(maskSecretVariableValue(false, null), '')
})

check('1.7 computeEnvScopeSummary counts local vs server environments', () => {
  assert.deepEqual(
    computeEnvScopeSummary([
      { scope: 'local' },
      { scope: 'server' },
      { scope: 'local' },
    ]),
    { total: 3, local: 2, server: 1 },
  )
})

// 2) Versionless API clients & exported functions
const apiChecks: Array<{ file: string; exports: string[] }> = [
  {
    file: 'src/api/environments.ts',
    exports: ['listEnvironments', 'createEnvironment', 'getEnvironment', 'patchEnvironment', 'deleteEnvironment'],
  },
  {
    file: 'src/api/sync.ts',
    exports: ['pullProjectSync', 'pushProjectSync', 'headAssetBlob', 'putAssetBlob', 'getAssetBlobUrl'],
  },
  {
    file: 'src/api/scenarios.ts',
    exports: [
      'listScenarios', 'createScenario', 'getScenario', 'patchScenario', 'deleteScenario',
      'listLoadPlans', 'createLoadPlan', 'getLoadPlan', 'patchLoadPlan', 'deleteLoadPlan',
    ],
  },
  {
    file: 'src/api/loadReports.ts',
    exports: ['listLoadReports', 'getLoadReportTrends', 'getLoadReport', 'deleteLoadReport', 'pushLoadReport'],
  },
]

for (const spec of apiChecks) {
  check(`2.x ${spec.file} uses versionless /api/projects/... and exports expected symbols`, () => {
    const src = read(spec.file)
    assert.ok(src.includes("from './client'"), 'must import ./client')
    assert.ok(src.includes('AxiosRequestConfig'), 'must accept AxiosRequestConfig for { silent: true }')
    assert.ok(src.includes('/api/projects/${encodeURIComponent('), 'must use encodeURIComponent(projectRef)')
    assert.ok(!/\/api\/v\d+/i.test(src), 'must NEVER contain /api/vN versioned routes')
    for (const fn of spec.exports) {
      assert.ok(src.includes(`export function ${fn}`), `missing export function ${fn}`)
    }
  })
}

check('2.5 sync.ts putAssetBlob slices Uint8Array views, forwards mime_type, and types object_id', () => {
  const syncSrc = read('src/api/sync.ts')
  assert.ok(syncSrc.includes('body.buffer.slice(body.byteOffset, body.byteOffset + body.byteLength)'))
  assert.ok(syncSrc.includes('mime_type: contentType'))
  assert.ok(syncSrc.includes('object_id?: string | null'))
})

// 3) Router, WorkbenchView, AppShell & assistantPageContext wiring
check('3.1 router.ts registers the 3 workbench child routes', () => {
  const routerSrc = read('src/router.ts')
  for (const name of ['workbench-environments', 'workbench-scenarios', 'workbench-load-reports']) {
    assert.ok(routerSrc.includes(`name: '${name}'`), `missing route ${name}`)
  }
  assert.ok(routerSrc.includes('ProjectEnvironmentsView.vue'))
  assert.ok(routerSrc.includes('ProjectScenariosView.vue'))
  assert.ok(routerSrc.includes('LoadReportsView.vue'))
})

check('3.2 WorkbenchView.vue handles is_super_admin, { items } members, FULL_WIDTH_ROUTES, and workbenchProjectRef', () => {
  const wbSrc = read('src/views/WorkbenchView.vue')
  const fullWidthBlock = wbSrc.match(/const FULL_WIDTH_ROUTES = new Set\(\[([\s\S]*?)\]\)/)?.[1] ?? ''
  for (const name of ['workbench-environments', 'workbench-scenarios', 'workbench-load-reports']) {
    assert.ok(fullWidthBlock.includes(`'${name}'`), `FULL_WIDTH_ROUTES missing ${name}`)
  }
  assert.ok(wbSrc.includes("provide('canManageAdmin', canManageAdmin)"))
  assert.ok(wbSrc.includes("provide('workbenchProjectRef', effectiveProjectRef)"))
  assert.ok(wbSrc.includes('is_super_admin'))
  assert.ok(wbSrc.includes('.items'))
})

check('3.3 AppShell.vue includes sidebar nav items with navProjectRef, !isProjectGuest, and allowed icons', () => {
  const shellSrc = read('src/components/AppShell.vue')
  assert.ok(shellSrc.includes('navProjectRef'))
  for (const [routeName, navKey, iconName] of [
    ['workbench-environments', 'shell.nav.environments', 'Connection'],
    ['workbench-scenarios', 'shell.nav.scenarios', 'Collection'],
    ['workbench-load-reports', 'shell.nav.loadReports', 'DataLine'],
  ]) {
    assert.ok(shellSrc.includes(`name: '${routeName}'`), `AppShell missing nav route ${routeName}`)
    assert.ok(shellSrc.includes(navKey), `AppShell missing i18n key ${navKey}`)
    assert.ok(shellSrc.includes(`<${iconName} />`), `AppShell missing icon <${iconName} />`)
  }
})

check('3.4 ProjectScenariosView.vue preserves profile.stages and decouples scenarioOptions', () => {
  const scSrc = read('src/views/ProjectScenariosView.vue')
  assert.ok(scSrc.includes('stagesJson'))
  assert.ok(scSrc.includes('teamConsole.scenarios.fieldStagesJson'))
  assert.ok(scSrc.includes('scenarioOptions'))
})

check('3.4 assistantPageContext.ts maps all 3 route names to shell.nav.* keys', () => {
  assert.equal(PAGE_LABEL_KEYS['workbench-environments'], 'shell.nav.environments')
  assert.equal(PAGE_LABEL_KEYS['workbench-scenarios'], 'shell.nav.scenarios')
  assert.equal(PAGE_LABEL_KEYS['workbench-load-reports'], 'shell.nav.loadReports')
})

// 4) Locale parity & zero unused teamConsole keys
function flattenKeys(obj: Record<string, unknown>, prefix = '', out: string[] = []): string[] {
  for (const [k, v] of Object.entries(obj)) {
    const key = prefix ? `${prefix}.${k}` : k
    if (v && typeof v === 'object' && !Array.isArray(v)) {
      flattenKeys(v as Record<string, unknown>, key, out)
    } else {
      out.push(key)
    }
  }
  return out
}

check('4.1 shell.nav and teamConsole zh-CN/en keys have 100% parity', () => {
  for (const k of ['environments', 'scenarios', 'loadReports'] as const) {
    assert.ok(typeof zhShell.nav[k] === 'string' && zhShell.nav[k].length > 0, `zh shell.nav.${k}`)
    assert.ok(typeof enShell.nav[k] === 'string' && enShell.nav[k].length > 0, `en shell.nav.${k}`)
  }
  const zhKeys = flattenKeys(zhTeamConsole as unknown as Record<string, unknown>, 'teamConsole').sort()
  const enKeys = flattenKeys(enTeamConsole as unknown as Record<string, unknown>, 'teamConsole').sort()
  assert.deepEqual(zhKeys, enKeys)
  assert.ok(zhKeys.length >= 90, `expected >= 90 teamConsole keys, got ${zhKeys.length}`)
})

check('4.2 Every teamConsole key is referenced in src/ views', () => {
  const srcFiles: string[] = []
  const walk = (dir: string) => {
    for (const entry of readdirSync(dir)) {
      const full = join(dir, entry)
      if (statSync(full).isDirectory()) {
        if (entry !== 'locales') walk(full)
      } else if (/\.(ts|vue)$/.test(entry)) {
        srcFiles.push(readFileSync(full, 'utf8'))
      }
    }
  }
  walk(join(root, 'src'))
  const corpus = srcFiles.join('\n')
  const keys = flattenKeys(zhTeamConsole as unknown as Record<string, unknown>, 'teamConsole')
  const unused = keys.filter((k) => !corpus.includes(`'${k}'`) && !corpus.includes(`"${k}"`))
  assert.deepEqual(unused, [], `Unused teamConsole keys: ${unused.join(', ')}`)
})

console.log(`\niter4a3-console: ${pass} passed, ${fails} failed`)
if (fails > 0) process.exit(1)
