/**
 * 短 ID 工具（`src/utils/shortId.ts`）单测与全站组件回归守卫。
 *
 * 跑法：cd frontend && node --experimental-strip-types scripts/short-id.test.mts
 */
import { readFileSync } from 'node:fs'
import {
  formatHashId,
  isUuid,
  isUuidPrefix,
  matchesIdPrefix,
  normalizeIdQuery,
  shortId,
} from '../src/utils/shortId.ts'

let pass = 0
let fails = 0

function eq(actual: unknown, expected: unknown, label: string) {
  const a = JSON.stringify(actual)
  const e = JSON.stringify(expected)
  if (a === e) {
    pass += 1
    console.log(`✓ ${label}`)
  } else {
    fails += 1
    console.error(`✗ ${label}\n    期望 ${e}\n    实得 ${a}`)
  }
}

function yes(cond: boolean, label: string) {
  if (cond) {
    pass += 1
    console.log(`✓ ${label}`)
  } else {
    fails += 1
    console.error(`✗ ${label}`)
  }
}

const SAMPLE_UUID = '9a3495ad-b80f-4b5a-b21e-84d5569fb407'
const SAMPLE_UPPER = '9A3495AD-B80F-4B5A-B21E-84D5569FB407'

console.log('\n== 1) shortId / isUuid / formatHashId ==')
eq(isUuid(SAMPLE_UUID), true, '识别标准小写 UUID')
eq(isUuid(SAMPLE_UPPER), true, '识别标准大写 UUID')
eq(isUuid('9a3495ad'), false, '短前缀不是完整 UUID')
eq(isUuid(null), false, 'null 不是 UUID')
eq(shortId(SAMPLE_UUID), '9a3495ad', 'UUID 默认截断为前 8 位')
eq(shortId(SAMPLE_UPPER, 12), '9A3495AD-B80', '支持自定义长度')
eq(shortId('legacy-key-12'), 'legacy-key-12', '非 UUID 标识原样保留')
eq(shortId(42), '42', '数字原样转为字符串')
eq(shortId(''), '', '空串返回空串')
eq(shortId(null), '', 'null 返回空串')
eq(formatHashId(SAMPLE_UUID), '#9a3495ad', 'formatHashId 附带 # 前缀')
eq(formatHashId(undefined), '', 'formatHashId 空值返回空串')

console.log('\n== 2) normalizeIdQuery / isUuidPrefix / matchesIdPrefix ==')
eq(normalizeIdQuery('  #9A3495AD  '), '9a3495ad', '剥离 # 并转小写')
eq(normalizeIdQuery('  asset:9A3495AD '), '9a3495ad', '剥离 asset: 并转小写')
eq(isUuidPrefix('9a34'), true, '4 位十六进制是合法前缀')
eq(isUuidPrefix('#9a3495ad-b8'), true, '带 # 和单连字符是合法前缀')
eq(isUuidPrefix('9a3'), false, '不足 4 位十六进制被拒')
eq(isUuidPrefix('-9a34'), false, '连字符开头被拒')
eq(isUuidPrefix('9a--34'), false, '连续连字符被拒')
eq(isUuidPrefix('----'), false, '纯连字符被拒')
eq(isUuidPrefix('xyz1'), false, '非十六进制字符被拒')
eq(matchesIdPrefix(SAMPLE_UUID, '9a3495ad'), true, '8 位前缀匹配完整 UUID')
eq(matchesIdPrefix(SAMPLE_UUID, '#9A34'), true, '带 # 的大写 4 位前缀匹配 UUID')
eq(matchesIdPrefix(SAMPLE_UUID, SAMPLE_UPPER), true, '完整 UUID 忽略大小写精确匹配')
eq(matchesIdPrefix(SAMPLE_UUID, 'deadbeef'), false, '不匹配的前缀返回 false')
eq(matchesIdPrefix(SAMPLE_UUID, '9a3'), false, '短于 minLen 的前缀不误命中')

console.log('\n== 3) 全站高频 UUID 展示位均已接入 shortId / ShortId ==')
const read = (rel: string) =>
  readFileSync(new URL(`../${rel}`, import.meta.url), 'utf8')

for (const file of [
  'src/components/workbench/DirectoryTree.vue',
  'src/views/ApiDetailView.vue',
  'src/components/GlobalSearch.vue',
  'src/views/LogListView.vue',
  'src/components/workbench/AssetRefCell.vue',
  'src/components/workbench/ApiStepsPane.vue',
]) {
  const src = read(file)
  yes(/shortId\(/.test(src), `${file} 使用 shortId(...) 展示短 UUID`)
}
{
  const um = read('src/views/UserManagementView.vue')
  yes(/<ShortId\s+:id="row\.id"/.test(um), 'UserManagementView 使用 <ShortId :id="row.id" />')
}

console.log(`\n${pass + fails} 条断言：${pass} 通过 / ${fails} 失败`)
if (fails > 0) {
  console.log('有断言失败')
  process.exit(1)
}
console.log('全部通过')
