/**
 * 一次性 bank_op 草稿 handoff。
 *
 * 卡片上的「打开 SQL 设置」在目标操作弹窗没打开时，先把目标 id（以及可选的
 * SQL / 建议草稿）交给本 store，再由 bridge 跳转到工作台；WorkbenchView /
 * DataBankDrawer 消费一次后立即清空，避免刷新或重复 watch 把弹窗又开一遍。
 *
 * **刻意不持久化**：这是 UI handoff，不是用户数据。写进浏览器存储会让
 * 「上次会话的卡片」在刷新后凭空打开一个操作弹窗，也违反「卡片刷新后
 * 不恢复」的 §2 约定。本 store 不读写任何持久化介质。
 *
 * cd frontend && node --experimental-strip-types scripts/assistant-handoff.test.mts
 * cd frontend && npm test
 * ===========================================================================
 */
import { ref } from 'vue'
import { defineStore } from 'pinia'

import type { CaptureSuggestion } from '../utils/bankOpFormApply.ts'

/** 后端 prefill 的完整 bank_op 字段；capture_rules 保留 regex/scope 不降级。 */
export interface BankOpPrefillFields {
  name: string
  datasource_id: string
  sql_text: string
  timeout_ms: number
  max_rows: number
  description: string | null
  capture_rules: Array<{ var: string; path?: string; regex?: string | null; scope?: 'global'; target_set_slug?: string | null }>
}

export interface BankOpHandoffPayload {
  project_id: string
  datasource_id?: string | null
  operation_id?: string | null
  sql: string
  suggestions: CaptureSuggestion[]
  /* 完整 prefill；与旧的 sql/suggestions 二选一时优先。 */
  fields?: BankOpPrefillFields
  page_token_hint?: string | null
  display?: { name?: string; datasource?: string } | null
}

export const useAssistantHandoffStore = defineStore('assistantHandoff', () => {
  const pending = ref<BankOpHandoffPayload | null>(null)

  /** 设置（覆盖）待消费草稿。只在内存中保留，不写任何存储。 */
  function setBankOpDraft(payload: BankOpHandoffPayload): void {
    pending.value = { ...payload }
  }

  /** 一次性消费：取出并立刻清空，调用方负责打开弹窗 / 报错时保留卡片。 */
  function consumeBankOpDraft(): BankOpHandoffPayload | null {
    const value = pending.value
    pending.value = null
    return value
  }

  /** 显式丢弃（例如目标项目不可访问）。 */
  function clearBankOpDraft(): void {
    pending.value = null
  }

  return { pending, setBankOpDraft, consumeBankOpDraft, clearBankOpDraft }
})
