// `vars.` 着色判定的纯逻辑守卫（classifyInner / shouldRender）。
//
// 为什么补这一条（2026-10-14，Task 6）：这个文件是**着色**（VarInput.refreshDeco）
// 与**hover 文案**共用的判据，而它此前连一个守卫都没有 —— 后果是它的 `VarKind`
// 联合里少两个成员（`:48` 返回 `'bank'`、`:70` 比较 `'bank'`）红了很久没人知道，
// 一直是 `npx vue-tsc --noEmit` 里那 3 条 error。判据全是纯字符串运算（无 monaco、
// 无 DOM），所以能在 node 里直接 import 守住。
//
// 跑法：cd frontend && node --experimental-strip-types scripts/var-tokens.test.mts
// 预期末行「N 条断言全部通过」，退出码 0。整组跑：cd frontend && npm test
import {
  classifyInner,
  shouldRender,
  scanVarSpans,
  type ClassifyCtx,
  type VarSpan,
} from '../src/utils/varTokens.ts'

let fails = 0
let pass = 0
function eq(actual: unknown, expected: unknown, label: string) {
  const a = JSON.stringify(actual), e = JSON.stringify(expected)
  if (a !== e) {
    console.error(`✗ ${label}\n    实际 ${a}\n    期望 ${e}`)
    fails++
  } else {
    pass++
    console.log(`✓ ${label}`)
  }
}
/** 默认名单里只有 json_parse 一个函数；接口级名单按需给，函数名单也可按需替换。 */
const ctx = (varSetSlugs: string[] = [], functions: string[] = ['json_parse']): ClassifyCtx => ({
  functions: new Set(functions),
  varSetSlugs: new Set(varSetSlugs),
})
const closed = (inner: string): VarSpan => ({ open: 0, end: 0, inner, closed: true })

// ---- 1) vars.<set_slug>.<var_name> 与 env.* ----
eq(classifyInner('env.BASE_URL', ctx()), 'env', 'env.BASE_URL → env')
eq(shouldRender(closed('env.BASE_URL'), ctx()), true, 'env.BASE_URL → 可渲染')
eq(classifyInner('vars.global.a', ctx()), 'global', 'vars.global.a → global')
eq(classifyInner('vars.checkout.tok', ctx(['global', 'checkout'])), 'var_set', '已知变量集 → var_set')
eq(classifyInner('vars.unknown_set.tok', ctx(['global', 'checkout'])), 'unknown', '未知变量集（名单外）→ unknown')
eq(classifyInner('vars.checkout.tok', ctx([])), 'var_set', '空名单时合法自定义 slug → var_set')
eq(classifyInner('  vars.checkout.tok  ', ctx(['global', 'checkout'])), 'var_set', '首尾空白容忍')

// ---- 2) shouldRender：var_set / global / env 在列，保留命名空间不可渲染 ----
eq(shouldRender(closed('vars.checkout.tok'), ctx(['global', 'checkout'])), true, 'var_set → 可渲染')
eq(shouldRender(closed('vars.unknown_set.tok'), ctx(['global', 'checkout'])), false, '名单外 var_set → 不可渲染')
eq(shouldRender(closed('vars.global.a'), ctx()), true, 'global → 可渲染')
eq(shouldRender(closed('json_parse(b)'), ctx()), true, '已知函数 → 可渲染')
eq(shouldRender(closed('json_parse'), ctx()), false, '裸函数名（无括号）→ 不可渲染（后端同口径）')
eq(shouldRender(closed('vars.whatever'), ctx()), false, '缺变量名 → 不可渲染')
eq(classifyInner('path_params.id', ctx()), 'path_params', 'path_params → 可渲染（与 path 等价）')
eq(shouldRender(closed('path_params.id'), ctx()), true, 'path_params → 可渲染')
eq(shouldRender(closed('faker_ar.name()'), ctx([], ['faker_ar'])), true, '命名空间 + 方法 → 可渲染')
eq(shouldRender(closed('faker("en_US").ein()'), ctx()), true, 'faker(...) 调用形态 → 可渲染')
eq(classifyInner('faker_ja.name()', ctx()), 'faker', 'faker_ja. → faker')
eq(shouldRender(closed('faker_ja.name()'), ctx()), true, 'faker_ja.name() → 可渲染')
eq(classifyInner('faker_en_us.email()', ctx()), 'faker', 'faker_en_us. → faker')
eq(shouldRender(closed('faker_en_us.email()'), ctx()), true, 'faker_en_us.email() → 可渲染')
eq(classifyInner('faker_zh_cn.mobile()', ctx()), 'faker', 'faker_zh_cn. → faker')
eq(shouldRender(closed('faker_zh_cn.mobile()'), ctx()), true, 'faker_zh_cn.mobile() → 可渲染')
eq(classifyInner('faker_xx.name()', ctx()), 'unknown', '非法语种 faker_xx. → unknown')
eq(shouldRender(closed('faker_xx.name()'), ctx()), false, '非法语种 faker_xx. → 不可渲染')
eq(shouldRender(closed(''), ctx()), false, '空 → 不可渲染')

// ---- 3) 保留命名空间（含旧 interface / env / api / request 等）一律 unknown ----
{
  const legacy = ctx([])
  eq(classifyInner('vars.interface.tok', legacy), 'unknown', 'vars.interface（保留字）→ unknown')
  eq(classifyInner('vars.env.tok', legacy), 'unknown', 'vars.env（保留字）→ unknown')
  eq(classifyInner('vars.api.tok', legacy), 'unknown', 'vars.api（保留字）→ unknown')
  eq(shouldRender(closed('vars.interface.tok'), legacy), false, 'vars.interface 不可渲染')
  eq(classifyInner('vars.bank.tok', ctx(['global', 'checkout'])), 'unknown', 'vars.bank（不在项目集合内）→ unknown')
  eq(classifyInner('vars.project.tok', ctx(['global', 'checkout'])), 'unknown', 'vars.project（不在项目集合内）→ unknown')
  eq(shouldRender(closed('vars.bank.tok'), ctx(['global', 'checkout'])), false, 'vars.bank 不可渲染')
}

// ---- 4) 未闭合：无论名字多对都不可渲染 ----
{
  const spans = scanVarSpans('${vars.checkout.tok')
  eq(spans.length, 1, '未闭合占位符仍产出 span（用于标红）')
  eq(spans[0].closed, false, 'span.closed = false')
  eq(shouldRender(spans[0], ctx(['global', 'checkout'])), false, '未闭合 → 不可渲染（名字对也不行）')
}

console.log(`\n${pass + fails} 条断言：${pass} 通过, ${fails} 失败`)
if (fails > 0) process.exit(1)
