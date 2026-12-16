/**
 * 页面绑定匹配纯函数。
 *
 * 三条判据故意分开，混成一条会互相掩盖：
 * **严格 apply 匹配**（示例编辑器）：want 给了 page_token 就必须相等；
 * 实体 id 逐字段「两侧同为 null 才算都没给，一侧有值另一侧为 null 一律拒绝」；
 * 全部 id 都为空时只认 page_token（新建/未保存页面没有 id 可比）。
 * **数据银行 apply 匹配**（Ruling 12）：只比 operation_id（编辑）/
 * project_id（新建）；page_token 只由 bridge 在多实例间消歧，
 * datasource_id 完全不参与。
 * **变量草稿匹配**：只比 project/datasource/operation，token 不要求相等，
 * 仅由 bridge 在多实例间消歧；草稿是「预览 + 追加未保存行」，不是写回。
 * **服务端 apply 按钮**：表单模式 C8 卡（apply_target='bank_op'）不签 grant，
 * 恒不显示；其余（经典 C8、模板 apply_target 的退化）保留原确认路径。
 *
 * 相对路径带显式 .ts：scripts/ 下守卫用 node --experimental-strip-types 直接
 * import 真实源文件，值导入缺扩展名会 ERR_MODULE_NOT_FOUND。
 *
 * cd frontend && node --experimental-strip-types scripts/assistant-page-match.test.mts
 * cd frontend && npm test
 * ===========================================================================
 */
import {
  planCaptureMerge,
  type CaptureMergeRow,
} from './bankOpFormApply.ts'

export type PageKind = 'example_editor' | 'bank_op'

/**
 * 卡片 / apply 载荷携带的实体标识。
 *
 * 所有字段可空：新建未保存的页面只有 page_token；后端表单模式卡把
 * operation_id / datasource_id 为 null 的情况也照常下发。
 */
export interface PageIdentity {
  project_id?: string | null
  api_id?: string | null
  example_id?: string | null
  operation_id?: string | null
  datasource_id?: string | null
  page_token?: string | null
}

/** undefined 与 null 同义：判「有没有给值」而不是判 truthy（0 也是值）。 */
function norm(v: number | string | null | undefined): number | string | null {
  return v === undefined ? null : v
}

/** token 是否「显式给出」：null/undefined 视为没给，空串视为给了但不匹配任何 UUID。 */
function tokenProvided(v: string | null | undefined): boolean {
  return v !== undefined && v !== null
}

/**
 * 严格 apply 判据。
 *
 * 逐字段比较时「一侧有值另一侧为 null」直接拒绝 —— 这是「实体 id 完整且一致」
 * 的那条硬约束：卡片来自另一个编辑页面时，宁可禁用写回也不能按名字回落。
 */
function strictMatch(
  state: PageIdentity | null | undefined,
  want: PageIdentity | null | undefined,
  fields: readonly ('api_id' | 'example_id' | 'datasource_id' | 'operation_id')[],
): boolean {
  if (!state || !want) return false
  // want 提供 token 时必须与 provider 相等（不给 token 时按实体 id 判）。
  if (tokenProvided(want.page_token) && want.page_token !== state.page_token) return false
  // F1：显式给出的 project_id 必与 provider 当前项目相等。
  // 旧形态（简写 want 不带 project_id）保持兼容：这时仍按 token + 实体 id 判。
  // 不等一律失败关闭，绝不把 A 项目的卡片写回 B 项目的同 id 页面。
  const wantProject = norm(want.project_id)
  if (wantProject !== null && wantProject !== norm(state.project_id)) return false

  let allEmpty = true
  for (const field of fields) {
    const a = norm(state[field])
    const b = norm(want[field])
    if (a !== null || b !== null) allEmpty = false
    if (a === null || b === null) {
      if (a !== b) return false
      continue
    }
    if (a !== b) return false
  }

  if (allEmpty) {
    // 新建/未保存：没有实体 id 可比，只要求非空 token 相等。
    const token = want.page_token
    return typeof token === 'string' && token.length > 0 && token === state.page_token
  }
  return true
}

/** 示例编辑器：比 api_id / example_id。 */
export function matchExampleEditor(
  state: PageIdentity | null | undefined,
  want: PageIdentity | null | undefined,
): boolean {
  return strictMatch(state, want, ['api_id', 'example_id'])
}

/**
 * 数据银行操作匹配（Ruling 12）。
 *
 * 只认资源身份，不看 datasource_id：
 *   - 编辑（want/state 的 operation_id 均非空）：必须同 id；project_id 仅当
 *     两侧都有值时才要求相等（简写 want 不带 project_id 保持兼容）。
 *   - 新建（双方 operation_id 均为 null）：project 两侧都有值时按 project 判；
 *     任一侧缺 project_id 时只认 want 的非空 token 与 state.page_token 相等。
 *   - 编辑↔新建（一侧有 id 一侧为 null）互拒。
 *
 * page_token 在编辑分支不是硬门槛：同一操作可能同时打开多个弹窗，纯函数层
 * 判不出该写哪个，token 消歧上移到 bridge（命中则收敛，未命中回落实体匹配）。
 */
export function matchBankOp(
  state: PageIdentity | null | undefined,
  want: PageIdentity | null | undefined,
): boolean {
  if (!state || !want) return false
  const wantOp = norm(want.operation_id)
  const stateOp = norm(state.operation_id)
  // ① 编辑↔编辑须同 id；编辑↔新建互拒（Ruling 7）。
  if (wantOp !== stateOp) return false

  const wantProject = norm(want.project_id)
  const stateProject = norm(state.project_id)

  // ② 编辑：两个 project 都有值时必须一致，否则失败关闭（不猜）。
  if (wantOp !== null) {
    if (wantProject !== null && stateProject !== null && wantProject !== stateProject) {
      return false
    }
    return true
  }

  // ③ 新建：project 两侧都有值 → 只按 project 判；否则 token 必须是唯一判据。
  if (wantProject !== null && stateProject !== null) return wantProject === stateProject
  const token = want.page_token
  return typeof token === 'string' && token.length > 0 && token === state.page_token
}

/**
 * 变量草稿匹配：project / datasource / operation 只对「调用方给了的那几项」要求相等，
 * datasource 与 operation 必须与 provider 逐字段一致（包括 null），因为草稿行要
 * 追加到**同一个操作**的未保存表单里；project_id 缺省时不作要求（卡片载荷恒带，
 * 守卫里的简写形态可以不带）。page_token 纯函数层不参与判定：它由 bridge 在
 * 同一实体多实例时做消歧，且不要求与 provider 相等。
 */
export function matchBankOpForDraft(
  state: PageIdentity | null | undefined,
  want: PageIdentity | null | undefined,
): boolean {
  if (!state || !want) return false
  if (norm(state.datasource_id) !== norm(want.datasource_id)) return false
  if (norm(state.operation_id) !== norm(want.operation_id)) return false
  const p = norm(want.project_id)
  if (p !== null && p !== norm(state.project_id)) return false
  return true
}

/**
 * 是否渲染服务端 apply（C4 预览 + C8 确认执行）按钮。
 *
 * apply_target='bank_op' 是 的表单模式 C8 卡：服务端不签 grant，
 * 唯一保存入口是操作弹窗的保存按钮，因此恒 false。其余形态恒 true —— 包括
 * apply_target='example_editor' 的模板卡在页面关闭后退化成 C4 apply 的情形。
 */
export function showsServerConfirm(
  card: { apply_target?: string | null } | null | undefined,
): boolean {
  return card?.apply_target !== 'bank_op'
}

/** 变量推荐预览：把已有变量名列表交给同一份合并判据，避免手写第二套查重。 */
export function suggestionRows(
  existing: string[],
  suggestions: unknown[] | null | undefined,
): CaptureMergeRow[] {
  return planCaptureMerge(
    (existing || []).map((v) => ({ var: v })),
    suggestions,
  ).rows
}

/** 卡片上决定写回通道的字段（ActionCardState 的子集，避免纯函数依赖 api 层）。 */
export interface CardTargetFields extends PageIdentity {
  apply_target?: string | null
}

/** 合法写回目标；未知/缺省 = 经典 C4/C5/C8 卡，不参与页面桥。 */
export function pageTargetOf(card: CardTargetFields | null | undefined): PageKind | null {
  const target = card?.apply_target
  return target === 'example_editor' || target === 'bank_op' ? target : null
}

/**
 * 卡片 → 写回/严格匹配的实体标识。
 *
 * 只取契约列出的四个字段：示例编辑器是 project/api/example/page_token，
 * 数据银行是 project/datasource/operation/page_token。把卡片上的其它字段
 * （name / after / before…）混进来会让 strictMatch 多出判据，A 页面的结果
 * 与 B 页面误配；反过来漏掉 id 会让 strictMatch 落进「全空只认 token」分支。
 */
export function cardIdentity(card: CardTargetFields): PageIdentity {
  if (card.apply_target === 'bank_op') {
    return {
      project_id: card.project_id ?? null,
      datasource_id: card.datasource_id ?? null,
      operation_id: card.operation_id ?? null,
      page_token: card.page_token ?? null,
    }
  }
  return {
    project_id: card.project_id ?? null,
    api_id: card.api_id ?? null,
    example_id: card.example_id ?? null,
    page_token: card.page_token ?? null,
  }
}

/**
 * hydrate 跳过判据。
 *
 * `bank_op` 卡**永不**跑 C8 preview：表单模式不签 grant，create 卡没有
 * bind_example_id（preview 必 400），update 卡 preview 也只会 requires_grant。
 * 页面关闭后没有退化路径，跳过与 provider 是否打开无关。
 * `example_editor` 卡在匹配 provider 仍打开时跳过 preview：写回通道是
 * 页面缓冲区，preview 会把 before 覆盖成库里的旧值；页面关闭后
 * bridge.matchesCard 为 false，ActionCard 的 retry 补做 preview，保证
 * 退化到 C4 apply 时仍有 payload_digest。
 * 经典 C4/C5/C8 卡（无 apply_target）恒不跳过。
 */
export function shouldSkipPageHydrate(
  card: CardTargetFields,
  matches: (kind: PageKind, identity: PageIdentity) => boolean,
): boolean {
  const target = pageTargetOf(card)
  if (target === null) return false
  if (target === 'bank_op') return true
  return matches(target, cardIdentity(card))
}

/**
 * 是否展示「核对中 / 核对失败可重试」banner。
 *
 * bank_op 卡没有服务端 preview 路径，永远不该出现核对失败提示；经典
 * C4/C5/C8 与 example_editor 退化路径仍按原逻辑展示。
 */
export function showsPreviewState(
  card: { kind: string; apply_target?: string | null } | null | undefined,
): boolean {
  if (!card) return false
  if (card.apply_target === 'bank_op') return false
  return card.kind === 'diff' || card.kind === 'delete' || card.kind === 'project'
}
