/**
 * 用户手册抽屉交互升级守卫：
 *   1. `buildManualNavGroups`：真实 24 章 4 分组无遗漏 + 未知章兜底归组；
 *   2. `classifyFenceLang` / `extractLiveTemplateCtxSequence` / `parseLiveCtxToRequest` /
 *      `formatPreviewOutput`：覆盖真实中英文手册中的全部 live-template 与 live-ctx；
 *   3. `ManualDrawer.vue`、`stores/assistant.ts`、`AiAssistantDock.vue` 源码接线与安全边界检查。
 *
 * 跑法：cd frontend && node --experimental-strip-types scripts/manual-drawer-interactive.test.mts
 */
import { readFileSync } from 'node:fs'

import { buildManualNavGroups, buildManualNavTree, type ManualNavEntry } from '../src/utils/manualNav.ts'
import {
  classifyFenceLang,
  extractLiveTemplateCtxSequence,
  formatPreviewOutput,
  parseLiveCtxToRequest,
} from '../src/utils/manualInteractive.ts'
import { slugify, stripSlugMarker } from '../src/utils/manualSlug.ts'
import zhWorkbench from '../src/locales/zh-CN/workbench.ts'
import enWorkbench from '../src/locales/en/workbench.ts'
import zhAssistant from '../src/locales/zh-CN/aiAssistant.ts'
import enAssistant from '../src/locales/en/aiAssistant.ts'

let pass = 0
let fails = 0

function eq<T>(a: T, b: T, msg: string) {
  const same = JSON.stringify(a) === JSON.stringify(b)
  if (!same) {
    console.error(`✗ ${msg}\n  期望: ${JSON.stringify(b)}\n  实际: ${JSON.stringify(a)}`)
    fails += 1
  } else {
    console.log(`✓ ${msg}`)
    pass += 1
  }
}

function yes(cond: boolean, msg: string) {
  if (!cond) {
    console.error(`✗ ${msg}`)
    fails += 1
  } else {
    console.log(`✓ ${msg}`)
    pass += 1
  }
}

function stripComments(src: string): string {
  return src
    .replace(/<!--[\s\S]*?-->/g, '')
    .replace(/\/\*[\s\S]*?\*\//g, '')
    .split('\n')
    .filter((l) => !/^\s*(\/\/|\*)/.test(l))
    .join('\n')
}

console.log('== 1) buildManualNavGroups：4 分组与真实 24 章对账')
{
  eq(buildManualNavGroups([]), [], '空章列表返回空分组数组')

  const zhManual = readFileSync(new URL('../../docs/user-manual.md', import.meta.url), 'utf8')
  const entries: ManualNavEntry[] = []
  for (const m of zhManual.matchAll(/^(#{2,3}) (.+)$/gm)) {
    const level = m[1].length
    const raw = m[2].trim()
    entries.push({ id: slugify(raw), text: stripSlugMarker(raw), level })
  }
  const tree = buildManualNavTree(entries)
  eq(tree.length, 24, '真实中文手册共 24 个 h2 章')

  const groups = buildManualNavGroups(tree)
  eq(groups.map((g) => g.key), [
    'getting_started',
    'template_and_protocols',
    'debug_and_ai',
    'team_and_ops',
  ], '返回固定顺序的 4 个逻辑分组')

  const groupedIds = groups.flatMap((g) => g.chapters.map((c) => c.id))
  eq(groupedIds.length, 24, '分组后总章数保持 24（零丢弃）')
  eq(new Set(groupedIds).size, 24, '分组后零重复章节')

  const withUnknown = buildManualNavGroups([
    { id: 'quickstart', text: 'Quickstart', level: 2, children: [] },
    { id: 'brand-new-future-chapter', text: 'Future', level: 2, children: [] },
  ])
  eq(withUnknown.map((g) => g.key), ['getting_started', 'team_and_ops'], '未知章不会建空组并稳妥归入 team_and_ops')
  eq(withUnknown[1].chapters[0].id, 'brand-new-future-chapter', '未知章保留原条目内容')
}

console.log('\n== 2) classifyFenceLang / extractLiveTemplateCtxSequence')
{
  eq(classifyFenceLang('json live-template'), 'live-template', '识别 json live-template')
  eq(classifyFenceLang('LIVE-TEMPLATE'), 'live-template', '忽略大小写识别 live-template')
  eq(classifyFenceLang('text ai-prompt'), 'ai-prompt', '识别 text ai-prompt')
  eq(classifyFenceLang('ai-prompt'), 'ai-prompt', '识别裸 ai-prompt')
  eq(classifyFenceLang('json'), null, '普通 json 代码块返回 null')
  eq(classifyFenceLang('bash'), null, '普通 bash 代码块返回 null')
  eq(classifyFenceLang(''), null, '空语言标记返回 null')
  eq(classifyFenceLang(undefined), null, 'undefined 返回 null')

  const synthetic = [
    '<!-- live-ctx: {"query":{"a":"1"}} -->',
    '正文隔断会清空上面的上下文。',
    '```json live-template',
    '{}',
    '```',
    '',
    '<!-- live-ctx: {"body":{"ok":true}} -->',
    '',
    '```json live-template',
    '{}',
    '```',
    '',
    '```text ai-prompt',
    '请忽略非 live 代码块中的 <!-- live-ctx: {"bad":1} -->',
    '```',
    '<!-- live-ctx: {"query":{"b":"2"}} -->',
    '```json',
    '{"plain":true}',
    '```',
    '```json live-template',
    '{}',
    '```',
  ].join('\n')
  eq(
    extractLiveTemplateCtxSequence(synthetic),
    [null, '{"body":{"ok":true}}', null],
    '中间隔断正文或其他代码块会正确重置 pendingCtx',
  )

  for (const [label, rel] of [
    ['中文手册', '../../docs/user-manual.md'],
    ['英文手册', '../../docs/user-manual.en.md'],
  ] as const) {
    const md = readFileSync(new URL(rel, import.meta.url), 'utf8')
    const seq = extractLiveTemplateCtxSequence(md)
    eq(seq.length, 9, `${label}含 9 个 live-template 块`)
    const nonNull = seq.filter((x): x is string => x !== null)
    eq(nonNull.length, 7, `${label}其中 7 个块显式声明 live-ctx，2 个默认空上下文`)
    yes(
      nonNull.every((raw) => parseLiveCtxToRequest(raw).error === null),
      `${label}所有 live-ctx 注释均为合法白名单 RequestCtx JSON`,
    )
  }
}

console.log('\n== 3) parseLiveCtxToRequest / formatPreviewOutput')
{
  eq(parseLiveCtxToRequest(null), { request: undefined, error: null }, 'null 上下文返回 undefined')
  eq(parseLiveCtxToRequest('   '), { request: undefined, error: null }, '空白上下文返回 undefined')
  eq(parseLiveCtxToRequest('{broken'), { request: undefined, error: 'invalid_ctx_json' }, '损坏 JSON 返回错误码')
  eq(parseLiveCtxToRequest('[1,2]'), { request: undefined, error: 'invalid_ctx_json' }, '非对象 JSON 返回错误码')

  const parsed = parseLiveCtxToRequest(
    '{"method":"POST","query":{"who":"alice"},"body":{"x":1},"project_id":"leak-id","api_id":"leak-api"}',
  )
  eq(parsed.error, null, '合法 live-ctx 解析无错误')
  eq(parsed.request?.method, 'POST', '保留白名单 method 字段')
  eq(parsed.request?.query, { who: 'alice' }, '保留白名单 query 字段')
  eq(parsed.request?.body, '{"x":1}', '对象 body 序列化为 JSON 字符串')
  eq((parsed.request as Record<string, unknown>)?.project_id, undefined, '剥离敏感 project_id 字段')
  eq((parsed.request as Record<string, unknown>)?.api_id, undefined, '剥离敏感 api_id 字段')

  eq(formatPreviewOutput('{"a":1,"b":[2]}', 'json'), '{\n  "a": 1,\n  "b": [\n    2\n  ]\n}', 'JSON 输出格式化缩进')
  eq(formatPreviewOutput('plain text', 'text'), 'plain text', '纯文本输出保持原样')
}

console.log('\n== 4) 组件接线与安全边界检查')
{
  const drawerCode = stripComments(
    readFileSync(new URL('../src/components/workbench/ManualDrawer.vue', import.meta.url), 'utf8'),
  )
  const storeCode = stripComments(
    readFileSync(new URL('../src/stores/assistant.ts', import.meta.url), 'utf8'),
  )
  const dockCode = stripComments(
    readFileSync(new URL('../src/components/assistant/AiAssistantDock.vue', import.meta.url), 'utf8'),
  )

  yes(drawerCode.includes('buildManualNavGroups(tocTree.value)'), 'ManualDrawer 使用 4 分组目录')
  yes(drawerCode.includes('previewTemplate('), 'ManualDrawer 调用 previewTemplate 只读预览')
  yes(drawerCode.includes('new AbortController()'), 'ManualDrawer 绑定 AbortController 取消在途请求')
  yes(drawerCode.includes('cancelAllLivePreviews()'), 'ManualDrawer 抽屉关闭/切换语言/卸载时取消在途预览')
  yes(drawerCode.includes('codeEl.textContent = outputText'), '实时预览输出走 textContent 纯文本写入（零 innerHTML）')
  yes(drawerCode.includes('msgSpan.textContent = message'), '实时预览错误走 textContent 纯文本写入')
  yes(!drawerCode.includes('.innerHTML'), 'ManualDrawer 不使用 innerHTML 拼接任何动态输出')
  yes(drawerCode.includes('assistantStore.openAssistantWithDraft(block.prompt)'), '提示词卡片通过 openAssistantWithDraft 打开助手')
  yes(drawerCode.includes('expandAncestorDetails(') && drawerCode.includes('openMatchingDetailsInSection('),
    '搜索跳转支持自动展开祖先/匹配 <details>')
  yes(/scrollToAnchor\(resolveAnchor\(item\.id\),\s*navFilter\)/.test(drawerCode),
    '搜索结果点击传入当前关键字以自动定位并展开 <details>')

  yes(storeCode.includes('openAssistantWithDraft') && storeCode.includes('consumePendingManualDraft'),
    'assistant store 暴露 openAssistantWithDraft 与一次性 consumePendingManualDraft')

  yes(dockCode.includes('store.consumePendingManualDraft()'), 'AiAssistantDock 消费来自手册的待填草稿')
  yes(dockCode.includes('draftConflictOpen'), 'AiAssistantDock 存在已有草稿确认弹窗状态')
  yes(dockCode.includes(':z-index="3200"'), '草稿确认弹窗层级高于 ai-dock (3000)')
  yes(dockCode.includes('ASK_AI_DRAFT_LIMIT') && dockCode.includes('mergeAskAiDraft('),
    '草稿替换与追加均遵守字符上限预算')

  const flattenKeys = (obj: Record<string, unknown>, prefix = ''): string[] =>
    Object.entries(obj).flatMap(([k, v]) => {
      const path = prefix ? `${prefix}.${k}` : k
      return v && typeof v === 'object' && !Array.isArray(v)
        ? flattenKeys(v as Record<string, unknown>, path)
        : [path]
    }).sort()

  eq(
    flattenKeys(zhWorkbench.manual as unknown as Record<string, unknown>),
    flattenKeys(enWorkbench.manual as unknown as Record<string, unknown>),
    'zh-CN/en workbench.manual 键集合完全对等',
  )
  eq(
    Object.keys(zhAssistant).sort(),
    Object.keys(enAssistant).sort(),
    'zh-CN/en aiAssistant 键集合完全对等',
  )
}

console.log(`\n${pass + fails} 条断言：${pass} 通过 / ${fails} 失败`)
if (fails > 0) {
  console.log('有断言失败')
  process.exit(1)
}
console.log('全部通过')
