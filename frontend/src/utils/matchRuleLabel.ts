/**
 * 匹配结论 → 当前语言文案（单一真源）。
 *
 * 取值来自后端的内部码：匹配方式（exact / template / contains / regex）与
 * 失败原因（not_matched / not_found_api / …），两处来源不同但落点是同一列
 * `matched_rule` ——「试一试」的 `X-Mock-Matched-Rule` 头与调用日志详情。
 *
 * 为什么单独成文件：
 * 「试一试」曾把 `X-Mock-Matched-Rule` 原样插进 `try.hitBy`，中文界面显示
 * **经 exact 命中**；调用日志抽屉另有一份手写映射。两份实现必然漂移
 * 这里收成一份，两个消费方都调 `matchRuleLabel()`。
 *
 * 约定：**值永远不翻译**（它是后端契约），翻译只发生在展示层；未知值原样
 */
import { i18n } from '../locales/index.ts'

/** 调用时取译文：模块级常量在 import 时求值，会把语言冻住。 */
const tr = (key: string): string => i18n.global.t(key) as string

/**
 * 已知 matched_rule → 目录键。后端新增取值时在这里补一行；
 * 漏补的后果是显示内部码（可接受），而不是显示键名（不可接受）。
 */
export const MATCH_RULE_KEYS: Record<string, string> = {
  // 匹配方式（成功响应的 X-Mock-Matched-Rule）
  exact: 'logs.ruleExact',
  template: 'logs.ruleTemplate',
  contains: 'logs.ruleContains',
  regex: 'logs.ruleRegex',
  // 失败原因（调用日志 matched_rule）
  not_matched: 'logs.ruleNotMatched',
  stub_miss: 'logs.ruleStubMiss',
  not_found_api: 'logs.ruleNoApi',
  render_failed: 'logs.ruleRenderFailed',
  pre_steps_failed: 'logs.rulePreFailed',
  post_steps_failed: 'logs.rulePostFailed',
  project_disabled: 'logs.ruleProjectDisabled',
  fallback_error: 'logs.ruleFallbackError',
  fallback_upstream: 'logs.ruleFallbackUpstream',
  invalid_asset_body: 'logs.ruleInvalidAssetBody',
  route_reject: 'logs.ruleRouteReject',
}

/**
 * @param empty 空值时的显示文本。调用方语境不同：日志详情用 '—'；
 *   「试一试」的胶囊只在非空时渲染，但仍给同一个默认值以免调用方各写一份判空。
 */
export function matchRuleLabel(rule: string | null | undefined, empty = '—'): string {
  if (!rule) return empty
  /* 必须判自有属性：`MATCH_RULE_KEYS['constructor']` / `['toString']` 会命中原型
     上的函数，交给 i18n 会把函数当键去翻译。值虽由后端写入，但边界不能靠
     「这个字段不会被污染」来保证。 */
  const key = Object.prototype.hasOwnProperty.call(MATCH_RULE_KEYS, rule)
    ? MATCH_RULE_KEYS[rule]
    : undefined
  return key ? tr(key) : rule
}
