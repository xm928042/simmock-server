/**
 * Iteration 4A3 Team Console retirement & regression guard test.
 *
 * Verifies:
 *   1) Bilingual error parser (`specificErrorText` & `userFacingErrorText`);
 *   2) Router, WorkbenchView, AppShell nav, and assistantPageContext cleanly exclude retired scenarios, load-reports, and environments routes;
 *   3) Retired files (`ProjectScenariosView.vue`, `LoadReportsView.vue`, `api/scenarios.ts`, `api/loadReports.ts`, `utils/loadTrends.ts`, `teamConsole.ts`) are absent and `shell.nav` excludes retired keys.
 *
 * Run: cd frontend && node --experimental-strip-types scripts/iter4a3-console.test.mts
 */
import assert from 'node:assert/strict'
import { existsSync, readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { join } from 'node:path'

import { specificErrorText, userFacingErrorText } from '../src/utils/errorText.ts'
import { i18n } from '../src/locales/index.ts'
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

// 1) Error parser
check('1.1 specificErrorText & userFacingErrorText parse Rust ApiErrorBody { error: { code, message_zh, message_en } }', () => {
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

// 2) Router, WorkbenchView, AppShell & assistantPageContext retirement wiring
check('2.1 router.ts removes retired scenarios, load-reports, and environments routes', () => {
  const routerSrc = read('src/router.ts')
  for (const token of [
    'workbench-scenarios',
    'workbench-load-reports',
    'workbench-environments',
    'ProjectScenariosView.vue',
    'LoadReportsView.vue',
    'ProjectEnvironmentsView.vue',
  ]) {
    assert.equal(routerSrc.includes(token), false, `router.ts must not contain ${token}`)
  }
})

check('2.2 WorkbenchView.vue preserves canManageAdmin, workbenchProjectRef, and excludes retired FULL_WIDTH_ROUTES', () => {
  const wbSrc = read('src/views/WorkbenchView.vue')
  const fullWidthBlock = wbSrc.match(/const FULL_WIDTH_ROUTES = new Set\(\[([\s\S]*?)\]\)/)?.[1] ?? ''
  for (const retired of ['workbench-scenarios', 'workbench-load-reports', 'workbench-environments']) {
    assert.equal(fullWidthBlock.includes(retired), false, `FULL_WIDTH_ROUTES must not contain ${retired}`)
  }
  assert.ok(wbSrc.includes("provide('canManageAdmin', canManageAdmin)"))
  assert.ok(wbSrc.includes("provide('workbenchProjectRef', effectiveProjectRef)"))
  assert.ok(wbSrc.includes('is_super_admin'))
  assert.ok(wbSrc.includes('.items'))
})

check('2.3 AppShell.vue excludes retired scenarios, load-reports, and environments nav links', () => {
  const shellSrc = read('src/components/AppShell.vue')
  for (const token of [
    'workbench-scenarios',
    'workbench-load-reports',
    'workbench-environments',
    'shell.nav.scenarios',
    'shell.nav.loadReports',
    'shell.nav.environments',
  ]) {
    assert.equal(shellSrc.includes(token), false, `AppShell.vue must not reference ${token}`)
  }
})

check('2.4 assistantPageContext.ts excludes retired workbench routes', () => {
  for (const retired of ['workbench-scenarios', 'workbench-load-reports', 'workbench-environments']) {
    assert.equal(Object.prototype.hasOwnProperty.call(PAGE_LABEL_KEYS, retired), false)
  }
})

// 3) Deleted files & locale cleanup
check('3.1 Retired views, APIs, utils, and teamConsole locale files are deleted', () => {
  for (const rel of [
    'src/views/ProjectScenariosView.vue',
    'src/views/LoadReportsView.vue',
    'src/api/scenarios.ts',
    'src/api/loadReports.ts',
    'src/utils/loadTrends.ts',
    'src/locales/zh-CN/teamConsole.ts',
    'src/locales/en/teamConsole.ts',
  ]) {
    assert.equal(existsSync(join(root, rel)), false, `${rel} must be deleted`)
  }
})

check('3.2 shell.nav excludes scenarios, loadReports, and environments keys', () => {
  for (const k of ['scenarios', 'loadReports', 'environments']) {
    assert.equal(Object.prototype.hasOwnProperty.call(zhShell.nav, k), false, `zh shell.nav.${k} must be removed`)
    assert.equal(Object.prototype.hasOwnProperty.call(enShell.nav, k), false, `en shell.nav.${k} must be removed`)
  }
})

console.log(`\niter4a3-console: ${pass} passed, ${fails} failed`)
if (fails > 0) process.exit(1)
