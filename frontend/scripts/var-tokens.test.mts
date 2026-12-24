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
const ctx = (interfaceVars: string[] = [], functions: string[] = ['json_parse']): ClassifyCtx => ({
  functions: new Set(functions),
  interfaceVars: new Set(interfaceVars),
})
const closed = (inner: string): VarSpan => ({ open: 0, end: 0, inner, closed: true })

// ---- 1) vars.interface：名单命中判 interface，缺席判 interface-missing ----
// 这一组钉的是「着色按名单判存在」这条契约：用户报的 bug（补全/着色/hover 名单
// 混进 global 规则）在着色侧的落点就是这里 —— 名单里塞了不该有的名字，
// `${vars.interface.` 就会**多着一批色**，而后端渲染时它们是未定义。
eq(classifyInner('vars.interface.tok', ctx(['tok'])), 'interface', '名单命中 → interface')
eq(classifyInner('vars.interface.nope', ctx(['tok'])), 'interface-missing', '名单缺席 → interface-missing')
eq(classifyInner('vars.interface.tok', ctx([])), 'interface-missing', '空名单（接口还没产出）→ interface-missing，不是 unknown')
// 全名匹配，不是前缀匹配
eq(classifyInner('vars.interface.tok2', ctx(['tok'])), 'interface-missing', '同名前缀不算命中（全名比较）')
// 两侧空白容忍（inner 会被 trim）
eq(classifyInner('  vars.interface.tok  ', ctx(['tok'])), 'interface', '首尾空白容忍')

// ---- 2) shouldRender：interface 在列、interface-missing 不在列 ----
// interface-missing 不入列是**故意的**：名字不在名单里时后端按未定义处理，
// 前端也不该渲染 —— 否则用户看到"能渲染的绿色"却拿到空值。
eq(shouldRender(closed('vars.interface.tok'), ctx(['tok'])), true, 'interface → 可渲染')
eq(shouldRender(closed('vars.interface.nope'), ctx(['tok'])), false, 'interface-missing → 不可渲染')
eq(shouldRender(closed('vars.global.a'), ctx()), true, 'global → 可渲染（项目级不带名单）')
eq(shouldRender(closed('json_parse(b)'), ctx()), true, '已知函数 → 可渲染')
eq(shouldRender(closed('json_parse'), ctx()), false, '裸函数名（无括号）→ 不可渲染（后端同口径）')
eq(shouldRender(closed('vars.whatever'), ctx()), false, '未知命名空间 → 不可渲染')
// 2026-10-16 全局审计：`path_params` 与 `path` 等价（手册 §7.2），后端已收录，
// 前端必须同口径；`faker_ar.name()` 这类"命名空间 + 方法"也属已知项。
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

// ---- 3) 硬切：vars.bank / vars.project 一律 unknown ----
// 后端 `_HEADER_KNOWN_NS` 现在只有 vars.interface. / vars.global.，旧名走后端
// 「命名空间不存在」那支。前端若还认它，就制造了**反向**的三方不一致：
// 「前端着色成可渲染、后端报命名空间不存在」—— 比不着色更难排查。
{
  const legacy = ctx(['tok'])
  eq(classifyInner('vars.bank.tok', legacy), 'unknown', 'vars.bank（旧名）→ unknown，不再着成可渲染')
  eq(classifyInner('vars.project.tok', legacy), 'unknown', 'vars.project（旧名）→ unknown')
  eq(shouldRender(closed('vars.bank.tok'), legacy), false, 'vars.bank 不可渲染')
}

// ---- 4) 未闭合：无论名字多对都不可渲染 ----
{
  const spans = scanVarSpans('${vars.interface.tok')
  eq(spans.length, 1, '未闭合占位符仍产出 span（用于标红）')
  eq(spans[0].closed, false, 'span.closed = false')
  eq(shouldRender(spans[0], ctx(['tok'])), false, '未闭合 → 不可渲染（名字对也不行）')
}

console.log(`\n${pass + fails} 条断言：${pass} 通过, ${fails} 失败`)
if (fails > 0) process.exit(1)
