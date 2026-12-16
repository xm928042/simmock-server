/**
 * 请求级样例变量。
 *
 * 只按 listVariables 的真契约分页读取，收名单白名单内、本命名空间、且接口级
 * 还须属于当前 api_id 的变量。值只作为请求级 page_state 交给当前生成链路
 * 做本地试运行校验，不写入 AIMessage.context / meta / 日志 / 会话历史；权限不足
 * 或请求失败时降级为已收集值。前端先按合计 50 项裁剪，后端 page_state.py 仍兜底。
 */
import { listVariables, type BankVariable } from '@/api/bank.ts'

const PAGE_SIZE = 200
const MAX_PAGES = 20
const MAX_ITEMS = 50
const MAX_VALUE_LENGTH = 500

type SampleScope = 'global' | 'interface'

/** 只收名单内本作用域的变量；接口级变量身份是 (api_id, name)，跨接口同名不许混入。 */
function accepted(
  item: BankVariable,
  names: Set<string>,
  scope: SampleScope,
  apiId: string | undefined,
): boolean {
  if (!names.has(item.name) || item.value == null) return false
  if (item.scope !== scope) return false
  if (scope === 'interface' && item.api_id !== apiId) return false
  return true
}

export async function loadSampleVarValues(
  projectId: string,
  names: string[],
  scope: SampleScope,
  apiId?: string,
): Promise<Record<string, string>> {
  const allow = new Set(names)
  const result: Record<string, string> = {}
  if (!projectId || allow.size === 0) return result
  if (scope === 'interface' && !apiId) return result

  for (let page = 1; page <= MAX_PAGES; page++) {
    let items: BankVariable[] = []
    let total = 0
    try {
      const { data } = await listVariables(projectId, {
        page,
        pageSize: PAGE_SIZE,
        scope,
        apiId: scope === 'interface' ? apiId : undefined,
        silent: true,
      })
      items = Array.isArray(data?.items) ? data.items : []
      total = Number(data?.total) || 0
    } catch {
      // 权限不足 / 网络异常：保留此前页已收集的值，不让 currentState/注册抛异常。
      break
    }
    for (const item of items) {
      if (Object.keys(result).length >= MAX_ITEMS) break
      if (!accepted(item, allow, scope, apiId)) continue
      if (item.name in result) continue
      result[item.name] = String(item.value).slice(0, MAX_VALUE_LENGTH)
    }
    if (items.length < PAGE_SIZE || page * PAGE_SIZE >= total || items.length === 0) break
    // 收满 50 项后提前停止：请求级载荷不扩大，异常服务端也不会被继续翻页。
    if (Object.keys(result).length >= MAX_ITEMS) break
  }
  return result
}

/** 两个命名空间合计至多 50 项；顺序与后端 page_state.py 一致，interface 优先。 */
export function limitSampleVars(
  interfaceValues: Record<string, string>,
  globalValues: Record<string, string>,
): Record<string, Record<string, string>> {
  const take = (values: Record<string, string>, quota: number) =>
    Object.fromEntries(Object.entries(values).slice(0, Math.max(0, quota)))
  const interfaceCapped = take(interfaceValues, MAX_ITEMS)
  const globalQuota = MAX_ITEMS - Object.keys(interfaceCapped).length
  return { interface: interfaceCapped, global: take(globalValues, globalQuota) }
}
