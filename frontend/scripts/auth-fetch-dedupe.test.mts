/**
 * GET /users/me 并发去重守卫（2026-11-17）。
 *
 * 缺陷：刷新任意页面时，main.ts（首屏并行拉用户）与路由守卫
 * （requiresAdmin 分支）会同时调 auth.fetchUser() → 网络面板里 2 个
 * GET /api/users/me。实测 /settings 首屏 8 个 API 里就有 1 个是重复的。
 *
 * 修法：store 内共享在途 Promise，请求结束立即清空 —— 显式刷新（改资料后
 * 的 fetchUser）仍会真请求，不会读到旧快照。
 *
 * 行为级证据：scripts/request-budget.runtime.mjs 会统计初始加载每个 API 的
 * 次数，出现重复即退出码 1。
 */
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'

let pass = 0
let fails = 0
function yes(cond: boolean, label: string) {
  if (cond) { pass++; console.log(`✓ ${label}`) }
  else { fails++; console.error(`✗ ${label}`) }
}

const root = fileURLToPath(new URL('..', import.meta.url))
const src = readFileSync(`${root}src/stores/auth.ts`, 'utf8')

console.log('\n== fetchUser 并发去重 ==')
yes(/let fetchUserInflight: Promise<void> \| null = null/.test(src),
  '有模块级在途 Promise 槽')
yes(/if \(fetchUserInflight\) return fetchUserInflight/.test(src),
  '并发调用复用同一个 Promise（不再各发一个 GET /users/me）')
yes(/fetchUserInflight = \(async \(\) => \{/.test(src),
  '请求体写入在途槽')
yes(/finally \{\s*fetchUserInflight = null\s*\}/.test(src),
  '结束后清空（显式刷新仍会真请求）')

console.log(`\n${pass + fails} 条断言：${pass} 通过 / ${fails} 失败`)
if (fails) process.exit(1)
console.log('全部通过')
