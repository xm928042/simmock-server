/**
 * matchOps.ts 纯函数边界测试（已入库；仓库无前端测试运行器）
 * 跑法（也抄在 src/utils/matchOps.ts 的文件头注释里，改代码时一定会看到）：
 *   cd frontend && node --experimental-strip-types scripts/match-ops.test.mts
 *   或整组一起跑（CI 跑的就是这条）：cd frontend && npm test
 *   预期末行「全部通过」，退出码 0。
 *
 * 被测源文件默认按本文件位置推算出 src/utils/matchOps.ts，因此 `npm test` 不必
 * 再往命令行塞环境变量；只有做变异验证（改坏源码、确认这里变红）时才需要
 * MATCHOPS_SRC 指向仓库外的副本。
 *
 * 断言清单见 frontend/src/utils/matchOps.ts 文件头注释。
 */
import { join, dirname } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'
import zhCN from '../src/locales/zh-CN.ts'

// scripts/ 的上一级 = frontend/
const FE_ROOT = join(dirname(fileURLToPath(import.meta.url)), '..')
if (!process.env.MATCHOPS_SRC) {
  console.log('（未设 MATCHOPS_SRC，按脚本位置推算被测源文件）')
}
const src = process.env.MATCHOPS_SRC
  || pathToFileURL(join(FE_ROOT, 'src', 'utils', 'matchOps.ts')).href

type Opt = { label: string; value: string }
/** 选项表存的是目录键（i18n 迁移后），译文由 localizedOperatorOptions() 在调用时取 */
type OptSrc = { labelKey: string; value: string }
type Mod = {
  MATCH_OPERATOR_OPTIONS: OptSrc[]
  localizedOperatorOptions: () => Opt[]
  resolveOperatorOptions: (options: Opt[], current: string) => Opt[]
  matchValuePlaceholder: (op: string) => string
  showsCaseToggle: (op: string) => boolean
  showsRegexTest: (op: string) => boolean
  showsValueInput: (op: string) => boolean
}

const mod: Mod = await import(src)

let pass = 0
let fail = 0
const failures: string[] = []

function ok(name: string, cond: boolean, detail = '') {
  if (cond) {
    pass++
    console.log(`  ok   ${name}`)
  } else {
    fail++
    failures.push(name)
    console.log(`  FAIL ${name}${detail ? ': ' + detail : ''}`)
  }
}

/** 深比较（值相等即通过，不比较引用） */
const eq = (name: string, got: unknown, want: unknown) =>
  ok(
    name,
    JSON.stringify(got) === JSON.stringify(want),
    `got ${JSON.stringify(got)} want ${JSON.stringify(want)}`,
  )

/**
 * 后端 mock_router._check_condition 认的算子全集（真源：backend/app/services/mock_router.py
 * 的 if operator == ... 分支 + 末尾 `return actual_str == expected_str` 兜底）。
 * 前后端算子集必须完全一致：多一个前端算子 = 后端静默按 equalTo 算（匹配结果与用户预期不符），
 * 少一个 = 用户想用的算子在下拉里根本选不到。此处按后端分支顺序，与 UI 展示顺序无关。
 */
const BACKEND_OPS = [
  'equalTo',
  'notEqual',
  'contains',
  'notContains',
  'matches',
  'absent',
  'exists',
]

/**
 * UI 展示顺序的真源是手册 §算子一览（docs/user-manual.md 的算子表）：
 * 等于/不等于/包含/不包含/正则/存在/不存在。四组下拉的顺序由这里决定，改了要同步手册。
 */
const MANUAL_OP_ORDER = [
  'equalTo',
  'notEqual',
  'contains',
  'notContains',
  'matches',
  'exists',
  'absent',
]

/** 后端在比较前统一转小写的算子：除 absent/exists 外的全部（见 _check_condition 里
 *  `if case_insensitive: actual_str = actual_str.lower()` 位于算子分支之前） */
const CASE_INSENSITIVE_OPS = BACKEND_OPS.filter(o => o !== 'absent' && o !== 'exists')

/** 不比对值、只判存在性的算子：值输入框与「忽略大小写」都对它们无意义 */
const EXISTENCE_OPS = ['absent', 'exists']

const OPTS = mod.MATCH_OPERATOR_OPTIONS
const VALUES = OPTS.map(o => o.value)
const pick = (op: string) => OPTS.find(o => o.value === op)!

// ---------------------------------------------------------------- 1. 算子选项集
console.log('\n[1] 算子选项集')
eq('选项数量=7', OPTS.length, 7)
eq('value 唯一', new Set(VALUES).size, 7)
eq('labelKey 唯一（下拉里两项同名会分不清）', new Set(OPTS.map(o => o.labelKey)).size, 7)
eq('labelKey 去空白后非空', OPTS.filter(o => o.labelKey.trim().length === 0).map(o => o.value), [])
eq('value 去空白后非空', OPTS.filter(o => o.value.trim().length === 0).length, 0)
eq('每项只含 labelKey/value 两键（选项表只存目录键，不存译文）',
  [...new Set(OPTS.map(o => Object.keys(o).sort().join(',')))], ['labelKey,value'])
// 与后端算子集双向对齐（防「改了前端集合忘了后端」/反之）
eq('前端算子集 ⊆ 后端算子集', VALUES.filter(v => !BACKEND_OPS.includes(v)), [])
eq('后端算子集 ⊆ 前端算子集', BACKEND_OPS.filter(v => !VALUES.includes(v)), [])
// value 无前后空白：下拉按 value 回填 item.operator，带空白会静默失配
eq('value 无前后空白', OPTS.filter(o => o.value !== o.value.trim()).map(o => o.value), [])
// 声明顺序 = 手册 §算子一览 的顺序，用户在四组下拉里看到的顺序应一致
eq('选项顺序=手册顺序', VALUES, MANUAL_OP_ORDER)

console.log('\n[2] 标签逐项钉死（改了文案四组界面一起变，须同步手册/设计稿）')
/** 按目录键取 zh-CN 文案（选项表存键，不存译文） */
const zhOf = (key: string): unknown =>
  key.split('.').reduce<any>((o, k) => o?.[k], zhCN)
eq(
  '标签键映射',
  Object.fromEntries(OPTS.map(o => [o.value, o.labelKey])),
  {
    equalTo: 'matchOps.opEqualTo',
    notEqual: 'matchOps.opNotEqual',
    contains: 'matchOps.opContains',
    notContains: 'matchOps.opNotContains',
    matches: 'matchOps.opMatches',
    exists: 'matchOps.opExists',
    absent: 'matchOps.opAbsent',
  },
)
eq(
  '标签文案（zh-CN）',
  Object.fromEntries(OPTS.map(o => [o.value, zhOf(o.labelKey)])),
  {
    equalTo: '等于',
    notEqual: '不等于',
    contains: '包含',
    notContains: '不包含',
    matches: '正则',
    exists: '存在',
    absent: '不存在',
  },
)
eq('localizedOperatorOptions 按当前语言给标签（zh 下与目录一致）',
  mod.localizedOperatorOptions().map(o => o.label),
  OPTS.map(o => zhOf(o.labelKey) as string))

// ---------------------------------------------------------------- 3. resolveOperatorOptions
console.log('\n[3] resolveOperatorOptions 未知算子自愈')
const CUSTOM: Opt[] = [{ label: 'A', value: 'a' }, { label: 'B', value: 'b' }]
eq('已知算子不追加', mod.resolveOperatorOptions(OPTS, 'matches').map(o => o.value), VALUES)
eq('空算子回退全集', mod.resolveOperatorOptions(OPTS, '').map(o => o.value), VALUES)
eq('undefined 算子回退全集（item.operator 缺省时）', mod.resolveOperatorOptions(OPTS, undefined as any).map(o => o.value), VALUES)

const withUnknown = mod.resolveOperatorOptions(OPTS, 'zzz')
eq('未知算子补一项', withUnknown.length, 8)
eq('未知算子补在末尾', withUnknown[7].value, 'zzz')
eq('未知算子保留原值', withUnknown.some(o => o.value === 'zzz'), true)
eq('未知算子 label 标注未知', /未知/.test(withUnknown[7].label), true)
eq('未知算子 label 含原值（用户能认出这条在算什么）', withUnknown[7].label.includes('zzz'), true)
eq('未知算子只补一次（对自身结果再解析幂等）', mod.resolveOperatorOptions(withUnknown, 'zzz').length, 8)
eq('入参未被就地 mutate', OPTS.length, 7)
// 组件允许父级传自定义 options（prop operatorOptions），判定不能写死常量
eq('自定义 options + 已知值不追加', mod.resolveOperatorOptions(CUSTOM, 'b').map(o => o.value), ['a', 'b'])
eq('自定义 options + 未知值追加', mod.resolveOperatorOptions(CUSTOM, 'c').map(o => o.value), ['a', 'b', 'c'])
eq('未知算子可区分大小写', mod.resolveOperatorOptions(OPTS, 'zzz').length !== mod.resolveOperatorOptions(OPTS, 'ZZZ').length, false)

// ---------------------------------------------------------------- 4. 占位符
console.log('\n[4] matchValuePlaceholder')
const REGEX_HINT = '输入正则表达式，如 ^\\d+$'
// 2026-11-12 Task 9：通用占位符改为提示变量语法（中英目录同步改）。
const VAR_HINT = '值（支持 ${env.*} / ${vars.<set_slug>.*}）'
eq('matches 给正则示例', mod.matchValuePlaceholder('matches'), REGEX_HINT)
eq('matches 占位符与通用占位符不同（否则正则提示丢失）', mod.matchValuePlaceholder('matches') !== mod.matchValuePlaceholder('equalTo'), true)
eq(
  '非 matches 一律通用占位符',
  Object.fromEntries(BACKEND_OPS.filter(o => o !== 'matches').map(o => [o, mod.matchValuePlaceholder(o)])),
  Object.fromEntries(BACKEND_OPS.filter(o => o !== 'matches').map(o => [o, VAR_HINT])),
)
eq('空算子不误导成正则', mod.matchValuePlaceholder(''), VAR_HINT)
eq('未知算子不误导成正则', mod.matchValuePlaceholder('zzz'), VAR_HINT)
eq('七个算子占位符都非空', OPTS.filter(o => mod.matchValuePlaceholder(o.value).trim().length === 0).map(o => o.value), [])

// ---------------------------------------------------------------- 5. 三组显隐判定
// 探针集：7 个合法算子 + 空 + 3 个脏值（后端对这些脏值走 equalTo 兜底，UI 须同样按「比较类」对待）
const PROBES = [...BACKEND_OPS, '', 'zzz', 'EQUALTO', 'ABSENT']

console.log('\n[5] showsValueInput（不比对值的算子不渲染值框）')
eq('absent 无值输入', mod.showsValueInput('absent'), false)
eq('exists 无值输入', mod.showsValueInput('exists'), false)
eq('equalTo 有值输入', mod.showsValueInput('equalTo'), true)
eq('matches 有值输入', mod.showsValueInput('matches'), true)
eq('恰好 5 个算子显示值输入框', OPTS.filter(o => mod.showsValueInput(o.value)).length, 5)
eq('脏值按比较类对待（显示值框，后端兜底 equalTo 也比值）', PROBES.filter(p => !EXISTENCE_OPS.includes(p)).filter(p => mod.showsValueInput(p) !== true).map(p => p), [])
eq('存在性算子在探针集里都不显示值框', PROBES.filter(p => EXISTENCE_OPS.includes(p)).filter(p => mod.showsValueInput(p) !== false).map(p => p), [])

console.log('\n[6] showsRegexTest（仅正则算子有「测」）')
eq('matches 可测', mod.showsRegexTest('matches'), true)
eq('equalTo 不可测', mod.showsRegexTest('equalTo'), false)
eq('仅 matches 一个算子可测', OPTS.filter(o => mod.showsRegexTest(o.value)).map(o => o.value), ['matches'])
eq('探针集里只有 matches 可测', PROBES.filter(p => mod.showsRegexTest(p) !== (p === 'matches')).map(p => p), [])

console.log('\n[7] showsCaseToggle（后端 honor 忽略大小写的算子必须都能开 Aa）')
// 后端 _check_condition 在算子分支之前统一转小写：caseInsensitive 对除 absent/exists 外的
// 全部算子（含 matches 与未知兜底）都生效。UI 若不给出入口 = 用户永远无法设置一个后端已支持的语义，
// 且存量/导入数据里的 caseInsensitive:true 会在界面上完全不可见（隐藏状态）。
eq('后端 honor ci 的算子集', CASE_INSENSITIVE_OPS, ['equalTo', 'notEqual', 'contains', 'notContains', 'matches'])
eq(
  '后端 honor ci 的算子前端都能开 Aa（逐个点名，防改集合时漏改）',
  CASE_INSENSITIVE_OPS.filter(op => mod.showsCaseToggle(op) !== true).map(op => op),
  [],
)
eq('absent 不可开 Aa', mod.showsCaseToggle('absent'), false)
eq('exists 不可开 Aa', mod.showsCaseToggle('exists'), false)
eq('matches 可开 Aa（手册 §算子一览 + 匹配条件示例1 注：含正则）', mod.showsCaseToggle('matches'), true)
eq('恰好 5 个算子显示 Aa', OPTS.filter(o => mod.showsCaseToggle(o.value)).length, 5)
eq(
  'Aa 与值输入框同生共死（无值可比时 Aa 无意义；能比值时后端就 honor ci）',
  PROBES.filter(p => mod.showsCaseToggle(p) !== mod.showsValueInput(p)).map(p => p),
  [],
)
eq(
  '探针集里只有存在性算子关掉 Aa',
  PROBES.filter(p => mod.showsCaseToggle(p) !== !EXISTENCE_OPS.includes(p)).map(p => p),
  [],
)
// 组件模板的撑位逻辑：两个辅助控件都关时才补 gap（MatchCondRow.vue 的 mcr-act-gap）
eq(
  '存在性算子两个辅助控件全关（可补撑位 span）',
  BACKEND_OPS.filter(op => !mod.showsCaseToggle(op) && !mod.showsRegexTest(op)),
  ['absent', 'exists'],
)

console.log('\n[8] 探针矩阵快照（回归基线，逐格可失败）')
eq(
  'showsValueInput 矩阵',
  Object.fromEntries(PROBES.map(p => [p, mod.showsValueInput(p)])),
  { equalTo: true, notEqual: true, contains: true, notContains: true, matches: true, absent: false, exists: false, '': true, zzz: true, EQUALTO: true, ABSENT: true },
)
eq(
  'showsCaseToggle 矩阵',
  Object.fromEntries(PROBES.map(p => [p, mod.showsCaseToggle(p)])),
  { equalTo: true, notEqual: true, contains: true, notContains: true, matches: true, absent: false, exists: false, '': true, zzz: true, EQUALTO: true, ABSENT: true },
)
eq(
  'showsRegexTest 矩阵',
  Object.fromEntries(PROBES.map(p => [p, mod.showsRegexTest(p)])),
  { equalTo: false, notEqual: false, contains: false, notContains: false, matches: true, absent: false, exists: false, '': false, zzz: false, EQUALTO: false, ABSENT: false },
)

console.log(`\n断言 ${pass + fail} 条：${pass} 通过 / ${fail} 失败`)
if (fail) {
  console.log('失败项：' + failures.join('、'))
  process.exit(1)
}
console.log('全部通过')
