/**
 * 响应头计数守卫（2026-11-18）。
 *
 * 用户实测：响应区 Headers 徽标显示 1，取消勾选（该响应头不下发、但仍保存）
 * 后仍显示 1。KvEditor 存两种形态：字符串值，或 { value, enabled }。
 * 计数口径 = 会随响应下发的条目（enabled !== false），与 Params 的行计数同口径。
 * 跑法：cd frontend && node --experimental-strip-types scripts/header-count-enabled.test.mts
 */
import { readFileSync } from 'node:fs'
import { countEnabledHeaders, headerEntryEnabled } from '../src/utils/httpBodyFormat.ts'
import { resolveEffectiveIsJson } from '../src/utils/previewMarkers.ts'

let pass = 0, fails = 0
function eq(actual: unknown, expected: unknown, label: string) {
  if (Object.is(actual, expected)) { pass++; console.log(`✓ ${label}`) }
  else { console.error(`✗ ${label}（期望 ${expected}，实际 ${actual}）`); fails++ }
}

// 1) 条目级判据
eq(headerEntryEnabled('application/json'), true, '字符串值 = 生效')
eq(headerEntryEnabled({ value: 'x' }), true, '对象无 enabled = 生效（缺省）')
eq(headerEntryEnabled({ value: 'x', enabled: true }), true, '显式 enabled:true = 生效')
eq(headerEntryEnabled({ value: 'x', enabled: false }), false, 'enabled:false = 不下发（用户实测缺陷）')
eq(headerEntryEnabled(null), true, 'null 值不是停用对象形态')

// 2) 计数
eq(countEnabledHeaders({}), 0, '空 = 0')
eq(countEnabledHeaders(null), 0, 'null = 0')
eq(countEnabledHeaders({ A: '1', B: '2' }), 2, '两个字符串头')
eq(countEnabledHeaders({ A: '1', B: { value: '2', enabled: false } }), 1, '取消勾选后不计（用户实测缺陷）')
eq(countEnabledHeaders({ A: { value: '1', enabled: false }, B: { value: '2', enabled: false } }), 0, '全部停用 = 0')

// 3) ExampleEditor 复用 resolveEffectiveIsJson，后者复用 headerEntryEnabled（不再写第二套）
const editor = readFileSync(new URL('../src/components/workbench/ExampleEditor.vue', import.meta.url), 'utf8')
const markers = readFileSync(new URL('../src/utils/previewMarkers.ts', import.meta.url), 'utf8')
eq(/countEnabledHeaders\(/.test(editor), true, 'ExampleEditor 的响应头计数走 countEnabledHeaders')
eq(/resolveEffectiveIsJson\(/.test(editor), true, 'effectiveIsJson 复用 resolveEffectiveIsJson 判据')
eq(/headerEntryEnabled\(/.test(markers), true, 'resolveEffectiveIsJson 复用 headerEntryEnabled 判据')
eq(
  resolveEffectiveIsJson('json', { 'Content-Type': { value: 'text/plain', enabled: false } }),
  true,
  'json 格式下停用的 Content-Type: text/plain 不影响有效格式判定（仍为 true）',
)
const watchEffectiveIdx = editor.indexOf('watch(effectiveIsJson')
const respFmtDeclIdx = editor.indexOf('const responseFormat = ref(')
const firstSyncIdx = editor.indexOf('syncFormatFromHeaders()')
eq(watchEffectiveIdx > 0 && respFmtDeclIdx > 0 && firstSyncIdx > 0, true, '前置：找到 watch(effectiveIsJson)、responseFormat 与 syncFormatFromHeaders()')
eq(watchEffectiveIdx > respFmtDeclIdx && watchEffectiveIdx > firstSyncIdx, true, 'watch(effectiveIsJson) 必须声明在 responseFormat 与首次 syncFormatFromHeaders() 之后（防 TDZ 崩溃）')

if (fails > 0) {
  console.error(`\n${fails} 条断言失败`)
  process.exitCode = 1
} else {
  console.log(`\n${pass} 条断言全部通过`)
}
