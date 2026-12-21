<!--
  JsonTreeView：SimMock 响应视图风格的可折叠结构树（深色底）。
  日志详情请求/响应 Body 与接口编辑器实时预览共用，深色语法配色：
  key 浅蓝 / 字符串橘 / 数字浅绿 / 布尔蓝；XML 标签蓝 / 属性浅蓝 / 属性值橘 / 注释绿。

  版式（平铺行）：
  - 左列行号独占（CSS counter，折叠自动重排）+ 独立折叠箭头列（∨ / ›）
  - 代码区按深度缩进，每层级一条贯穿参考线（祖先链恒未闭合，逐行渲染即连续）
  - 收起行内联 `{...}` / `[...]` / `<tag>...</tag>`，JSON 逗号保留
  - format="auto" 按内容嗅探；非法结构退化高亮 <pre>，不抛错
-->
<template>
  <div class="jtree">
    <div v-if="toolbar && treeKind !== 'text'" class="jtree-bar">
      <button type="button" class="jtree-btn" @click="setAll(true)">{{ t('jsonTree.expandAll') }}</button>
      <button type="button" class="jtree-btn" @click="setAll(false)">{{ t('jsonTree.collapseAll') }}</button>
    </div>
    <div v-if="note" class="jtree-note">{{ note }}</div>
    <div v-if="treeKind !== 'text' && lines" class="jtree-body">
      <div v-for="line in lines" :key="line.key" class="jt-line">
        <span class="jt-gutter"><span class="jt-no" /></span>
        <span class="jt-fold">
          <button
            v-if="line.caret"
            type="button"
            class="jt-caret"
            :class="{ 'is-open': line.open }"
            :title="line.open ? t('jsonTree.collapse') : t('jsonTree.expand')"
            :aria-label="line.open ? t('jsonTree.collapse') : t('jsonTree.expand')"
            :aria-expanded="line.open ? 'true' : 'false'"
            @click="toggle(line.caret, line.depth)"
          />
        </span>
        <span class="jt-code">
          <span
            v-if="line.depth > 0"
            class="jt-gs"
            :style="{ width: (line.depth * 16) + 'px' }"
          />
          <component :is="line.content" />
        </span>
      </div>
    </div>
    <!-- 纯文本也走行号版式：行号列与树同宽对齐，着色沿用整块 highlightBody 的结果。
         行内不用 .jt-code（它是 display:flex，v-html 里的文本节点会变成 flex item
         而不按行内流排）；单独一个块级 span 承接，行内换行行为不变。 -->
    <div v-else-if="textLines.kind === 'lines'" class="jtree-body">
      <div v-for="(line, i) in textLines.lines" :key="i" class="jt-line">
        <span class="jt-gutter"><span class="jt-no" /></span>
        <span class="jt-fold" />
        <span class="jt-text-line" v-html="line" />
      </div>
    </div>
    <pre v-else class="jtree-fallback" v-html="fallbackHtml"></pre>
  </div>
</template>

<script setup lang="ts">
import { computed, h, ref, watch, type VNode } from 'vue'
import { useI18n } from 'vue-i18n'

import { highlightBody, sliceForPreview, textLinesForPreview } from '@/utils/highlight'
import { toJsonPath, type JsonPathSeg, type PickDetail, type PickRangeDetail } from '@/utils/pickRule'

const { t } = useI18n()

const props = withDefaults(
  defineProps<{
    /** 原始文本 */
    text: string
    /** 是否显示 全部展开/收起 工具条 */
    toolbar?: boolean
    /** 强制按指定格式解析，不传则自动嗅探（html 按标签树解析） */
    format?: 'auto' | 'json' | 'xml' | 'html' | 'text'
    /** 节点数超阈值时默认只展开前 initialDepth 层 */
    collapseThreshold?: number
    initialDepth?: number
    /**
     * 拾取 opt-in：开启后叶子 span 落 data-jpath（值自己的 JSONPath），
     * 供 PickableBodyBox 判断点击/拖选落在哪个值上。
     * 默认 false 时**一字不变**：不落任何 data-* 属性、不挂任何额外监听，
     * 行号/折叠/配色/DOM 结构与加这个 prop 之前完全一致。
     * 本组件不实现拾取交互（点击/拖选/正则推导在 PickableBodyBox）。
     */
    pickable?: boolean
  }>(),
  { toolbar: false, format: 'auto', collapseThreshold: 1500, initialDepth: 2, pickable: false },
)

/**
 * 拾取事件只在 PickableBodyBox 那一层真正 emit，本组件仅声明契约。
 * 声明（而非留空）是有意的：不声明的话 `@pick` 会退化成 attrs 落到根 div 上，
 * 在 DOM 上凭空多一个 pick 监听。payload 形状由 `utils/pickRule.ts` 定
 * （任务 11 落地后回填，原先的 `unknown` 已收窄）。
 */
defineEmits<{
  pick: [detail: PickDetail]
  'pick-range': [detail: PickRangeDetail]
}>()

// ---------------------------------------------------------------------------
// 安全上限（对抗 XML 炸弹 / 深递归 / 宽包）：超限不抛错，显式提示 + 退化
// ---------------------------------------------------------------------------
/** 文本超 1MB：跳过建树，直接原文展示（树 HTML 放大可达原文数十倍） */
const MAX_TEXT_LEN = 1_000_000
/** 嵌套超 100 层：不再向下展开，行内截断（正常接口 Body 深度 < 20） */
const MAX_DEPTH = 100
/** 节点超 5000：初始全收起 + 横幅提示，可逐层手动展开 */
const MAX_NODES = 5000
const tooLarge = computed(() => props.text.length > MAX_TEXT_LEN)

// ---------------------------------------------------------------------------
// JSON
// ---------------------------------------------------------------------------
const jsonValue = computed<unknown>(() => {
  if (tooLarge.value) return undefined
  const t = props.text.trim()
  if (props.format === 'xml' || props.format === 'html') return undefined
  if (props.format === 'text') return undefined
  // auto 嗅探：< 开头走标签树；其余一律试 JSON.parse（根标量 "s"/123/true 照样建树），
  // 失败即非 JSON，走文本分支
  if (props.format === 'auto' && t.startsWith('<')) return undefined
  try {
    return JSON.parse(props.text)
  } catch {
    return undefined
  }
})
const isJson = computed(() => jsonValue.value !== undefined)

// ---------------------------------------------------------------------------
// XML / HTML：轻量标签树（无依赖，容错：标签未闭合自动补齐，错位闭合退化 pre）
// ---------------------------------------------------------------------------
interface XmlAttr { name: string; value: string | null }
interface XmlNode {
  type: 'el' | 'text' | 'comment' | 'pi'
  name?: string
  attrs?: XmlAttr[]
  children?: XmlNode[]
  text?: string
  selfClosing?: boolean
}
/** HTML 空元素：无闭合标签也视为自闭合 */
const VOID_TAGS = new Set([
  'area', 'base', 'br', 'col', 'embed', 'hr', 'img', 'input',
  'link', 'meta', 'param', 'source', 'track', 'wbr',
])

function parseXml(src: string): XmlNode[] | null {
  const tokens = src.match(/<!--[\s\S]*?-->|<\?[\s\S]*?\?>|<![^<>]*>|<\/?[A-Za-z_][^<>]*>|[^<>]+/g)
  if (!tokens) return null
  const root: XmlNode[] = []
  const stack: { node: XmlNode; children: XmlNode[] }[] = []
  const top = () => (stack.length ? stack[stack.length - 1].children : root)
  for (const tok of tokens) {
    if (tok.startsWith('<!--')) {
      top().push({ type: 'comment', text: tok })
      continue
    }
    if (tok.startsWith('<?') || tok.startsWith('<!')) {
      top().push({ type: 'pi', text: tok })
      continue
    }
    if (tok.startsWith('</')) {
      const name = /^<\/\s*([A-Za-z_][\w\-\.:]*)/.exec(tok)?.[1]?.toLowerCase() ?? ''
      // 栈顶同名则闭合；HTML 空元素残留自动清理；否则结构错位→退化
      while (stack.length > 0) {
        const cur = stack[stack.length - 1].node
        const curName = (cur.name ?? '').toLowerCase()
        if (curName === name) {
          stack.pop()
          break
        }
        if (VOID_TAGS.has(curName)) {
          stack.pop()
          continue
        }
        return null
      }
      continue
    }
    if (tok.startsWith('<')) {
      const m = /^<([A-Za-z_][\w\-\.:]*)([\s\S]*?)(\/?)>$/.exec(tok)
      if (!m) return null
      const name = m[1]
      const attrs: XmlAttr[] = []
      const attrRe = /([A-Za-z_:][\w\-\.:]*)(?:\s*=\s*("[^"]*"|'[^']*'|[^\s>]+))?/g
      let am: RegExpExecArray | null
      while ((am = attrRe.exec(m[2])) !== null) {
        let v: string | null = am[2] ?? null
        if (v !== null && v.length >= 2 && ((v.startsWith('"') && v.endsWith('"')) || (v.startsWith("'") && v.endsWith("'")))) {
          v = v.slice(1, -1)
        }
        attrs.push({ name: am[1], value: v })
      }
      const selfClosing = m[3] === '/' || VOID_TAGS.has(name.toLowerCase())
      const node: XmlNode = { type: 'el', name, attrs, children: [], selfClosing }
      top().push(node)
      if (!selfClosing) stack.push({ node, children: node.children! })
      continue
    }
    // 纯空白文本（格式化缩进）丢弃，保留实质文本
    if (tok.trim() !== '') top().push({ type: 'text', text: tok.trim() })
  }
  // 残留未闭合标签自动补齐（HTML 片段常见），栈清空即完整
  stack.length = 0
  return root.length ? root : null
}

const xmlNodes = computed<XmlNode[] | null>(() => {
  if (tooLarge.value) return null
  if (props.format === 'json' || props.format === 'text') return null
  const t = props.text.trim()
  if (props.format === 'auto' && !t.startsWith('<')) return null
  if (!t) return null
  return parseXml(props.text)
})
const isXml = computed(() => !isJson.value && xmlNodes.value !== null)
const treeKind = computed<'json' | 'xml' | 'text'>(() => {
  if (tooLarge.value) return 'text'
  return isJson.value ? 'json' : isXml.value ? 'xml' : 'text'
})
const fallbackSlice = computed(() => sliceForPreview(props.text))
const fallbackHtml = computed(() => highlightBody(fallbackSlice.value.text))
/** 纯文本分支的切行结果：lines 走行号版式，empty/too-many 退回单块 <pre> */
const textLines = computed(() => textLinesForPreview(fallbackHtml.value))

// ---------------------------------------------------------------------------
// 折叠状态（JSON / XML 共用一套路径集合）
// ---------------------------------------------------------------------------
function isContainer(v: unknown): v is Record<string, unknown> | unknown[] {
  return typeof v === 'object' && v !== null
}
function jsonEntries(v: Record<string, unknown> | unknown[]): [string, unknown][] {
  return Array.isArray(v)
    ? v.map((item, i) => [`${i}`, item] as [string, unknown])
    : Object.entries(v)
}
function countJson(v: unknown): number {
  if (!isContainer(v)) return 1
  let n = 1
  for (const [, item] of jsonEntries(v)) n += countJson(item)
  return n
}
function countXml(nodes: XmlNode[]): number {
  let n = 0
  for (const node of nodes) {
    n += 1
    if (node.children) n += countXml(node.children)
  }
  return n
}
const nodeCount = computed(() => {
  if (tooLarge.value) return 0
  try {
    if (isJson.value) return countJson(jsonValue.value)
    if (isXml.value) return countXml(xmlNodes.value!)
    return 0
  } catch {
    // 深递归 RangeError：记为超限，走全收起 + 兜底
    return Number.POSITIVE_INFINITY
  }
})
/** 节点过多：初始全收起，避免一次性渲染数万行冻结主线程 */
const overCap = computed(() => nodeCount.value > MAX_NODES)

const collapsed = ref(new Set<string>())
/** 单点强制展开：阈值派生收起的节点只能靠它点开（collapsed 只记关闭、forceAll 是全局的） */
const opened = ref(new Set<string>())
const forceAll = ref<boolean | null>(null)
function resetCollapse() {
  collapsed.value = new Set<string>()
  opened.value = new Set<string>()
  // 节点过多默认全收起（横幅提示），否则默认全展
  try {
    forceAll.value = overCap.value ? false : null
  } catch {
    forceAll.value = false
  }
}
watch(() => props.text, resetCollapse)
resetCollapse()

function isOpen(path: string, depth: number): boolean {
  if (collapsed.value.has(path)) return false
  if (opened.value.has(path)) return true
  if (forceAll.value !== null) return forceAll.value
  if (nodeCount.value > props.collapseThreshold) return depth <= props.initialDepth
  return true
}
function toggle(path: string, depth: number) {
  // 按当前实际开合态取反，而非简单翻集合：
  // 否则 forceAll=false（全部收起）后点展开，节点会被加进集合而保持收起、点两次才动
  const open = isOpen(path, depth)
  forceAll.value = null
  if (open) {
    collapsed.value.add(path)
    opened.value.delete(path)
  } else {
    opened.value.add(path)
    collapsed.value.delete(path)
  }
}
function setAll(open: boolean) {
  collapsed.value = new Set<string>()
  opened.value = new Set<string>()
  forceAll.value = open
}

// ---------------------------------------------------------------------------
// 平铺行：每行 = 行号 + 箭头 + 参考线×depth + 代码段
// ---------------------------------------------------------------------------
interface FlatLine {
  key: string
  depth: number
  /** 可折叠行的路径（箭头绑定），叶子行为 null */
  caret: string | null
  open: boolean
  /**
   * 结构化路径元数据，**逐段**携带「该段所属容器是否数组」。
   *
   * 不能只带一个 isArr 布尔：实测 jsonpath_ng 时
   * `$.rows[0].user_id` 命中
   * `$.rows.0.user_id` 解析成功、零命中、**无报错**
   * `$[0]` 与 `$['0']` 语义不同（数组下标 vs 数字对象键）
   * 根因是「哪一段是数组下标」在字符串里不可推断，必须逐段标记。
   * caret 用的 path 是 encodeURIComponent 拼的（`.` 不编码、数字键与下标同形、
   * 根为空串），天生不可逆，折叠与拾取两套元数据各走各的。
   * XML 不参与 JSONPath 拾取，统一传 []。
   */
  segs: JsonPathSeg[]
  content: () => VNode
}

/**
 * 叶子 vnode。`jpath` 为 null 时不落 data-jpath —— Vue 对 null/undefined 的
 * 属性值直接不渲染该属性，所以 pickable 关闭时 DOM 与加这个 prop 之前逐字节一致。
 *
 * （规格 §4.1）：可点节点从 1 类扩到 4 类。**旧注释写着「容器行一律不落
 * （点容器没有取值语义）」，那是错的**，已删 —— JSONPath 寻址的是值，点容器给的
 * 四类节点统一在下面 `jpathAttrs` 这一个入口落属性，判据只有一条：`pickable`。
 */
function primitiveVNode(v: unknown, jpath: string | null): VNode {
  if (typeof v === 'string') return h('span', { class: 'jk-str', 'data-jpath': jpath }, JSON.stringify(v))
  if (typeof v === 'number') {
    // 非有限数字（1e400 → Infinity）：显示**能解析回同一个值**的溢出字面量，
    // 不能显示 'null' —— 源里根本没有 null，拾取方按显示文本反解原值会拿到 null。
    // 保留 jk-bool 配色不动（改配色是 JsonTreeView 的禁区，任务 11 授权的只有这一行）。
    // JSON.parse 产不出 NaN（JSON 无 NaN 字面量），所以正负号判据是全的。
    if (!Number.isFinite(v)) {
      return h('span', { class: 'jk-bool', 'data-jpath': jpath }, v > 0 ? '1e400' : '-1e400')
    }
    return h('span', { class: 'jk-num', 'data-jpath': jpath }, String(v))
  }
  if (typeof v === 'boolean' || v === null) return h('span', { class: 'jk-bool', 'data-jpath': jpath }, String(v))
  return h('span', {}, String(v))
}
function commaNode(comma: boolean): VNode | null {
  return comma ? h('span', { class: 'jt-punc' }, ',') : null
}

/**
 * **唯一**的 `data-jpath` 落点（规格 §4.1/§4.2）。`path` 为 null → 返回空对象，
 * 那个属性就**根本不存在**在 vnode 上；Vue 对 null/undefined 属性值同样不渲染，
 * 所以 `pickable=false` 时的 DOM 与加这个 prop 之前逐字节一致
 * （`scripts/json-tree-pickable.test.mts` 用 vite SSR 渲染真组件做逐字节比对）。
 *
 * 判据只有 `props.pickable` 这一条，写在调用点（`jpathFor`）里。
 */
function jpathAttrs(path: string | null): { 'data-jpath'?: string } {
  return path === null ? {} : { 'data-jpath': path }
}

/** 本行要不要落 `data-jpath`：只在 `pickable` 为真时落。 */
function jpathFor(segs: JsonPathSeg[]): string | null {
  return props.pickable ? toJsonPath(segs) : null
}

/**
 * key 前缀拆分着色：`"k"` 走 key 色，冒号走标点灰。
 *
 * `jpath` 非 null 时**键名本身也可点**，产出的是**它那个值**的路径
 * （JSONPath 寻址的是值，所以点键名与点它的值给同一条路径 —— 这是正确的，
 */
function labelVNodes(label: string, jpath: string | null = null): VNode[] {
  if (!label) return []
  const m = /^("[^"]*")(:\s*)$/.exec(label)
  if (m) {
    return [
      h('span', { class: 'jk-key', ...jpathAttrs(jpath) }, m[1]),
      h('span', { class: 'jt-punc' }, m[2]),
    ]
  }
  return [h('span', { class: 'jk-key', ...jpathAttrs(jpath) }, label)]
}

function walkJson(
  value: unknown, path: string, segs: JsonPathSeg[], depth: number,
  label: string, comma: boolean, out: FlatLine[],
): void {
  const key = `j${path || '/'}`
  if (!isContainer(value)) {
    out.push({
      key, depth, caret: null, open: false, segs,
      content: () => h('span', {}, [
        // 键名与值落在同一条路径上：JSONPath 寻址的是值（规格 §4.1）
        ...labelVNodes(label, jpathFor(segs)),
        primitiveVNode(value, jpathFor(segs)),
        commaNode(comma),
      ]),
    })
    return
  }
  const entries = jsonEntries(value)
  const isArr = Array.isArray(value)
  const openBr = isArr ? '[' : '{'
  const closeBr = isArr ? ']' : '}'
  // 超深截断：不再向下展开，行内静态摘要（不可点），防栈溢出。
  // 摘要里的 `{... // 深层已截断` **不是**真值，所以这一行**一律不落** data-jpath ——
  // 落了就等于宣称「点它能取到 `$.a.b.c...`」，而那个值从来没被解析出来。
  if (depth >= MAX_DEPTH) {
    out.push({
      key, depth, caret: null, open: false, segs,
      content: () => h('span', {}, [
        ...labelVNodes(label),
        h('span', { class: 'jt-punc' }, openBr),
        h('span', { class: 'jt-summary' }, `...${closeBr} // ${t('jsonTree.truncatedDepth')}`),
        commaNode(comma),
      ]),
    })
    return
  }
  if (entries.length === 0) {
    // 空容器也是**可点的值**（`{}` / `[]` 是合法 JSON 值），落它自己的路径
    out.push({
      key, depth, caret: null, open: false, segs,
      content: () => h('span', {}, [
        ...labelVNodes(label, jpathFor(segs)),
        h('span', { class: 'jt-punc', ...jpathAttrs(jpathFor(segs)) }, openBr + closeBr),
        commaNode(comma),
      ]),
    })
    return
  }
  if (!isOpen(path, depth)) {
    // 收起行：`.jt-summary` **不落** data-jpath —— 它是展开控件（点击切换展开），
    // 不是取值目标；点它被 PickableBodyBox 的 CLICK_EXCLUDE 排除。
    // 这一行的**键名**仍然可点，产出的就是容器自己的路径。
    const summary = isArr ? '[...]' : '{...}'
    out.push({
      key, depth, caret: path, open: false, segs,
      content: () => h('span', {}, [
        ...labelVNodes(label, jpathFor(segs)),
        h('span', { class: 'jt-summary', title: t('jsonTree.expandTipItems', { n: entries.length }), onClick: () => toggle(path, depth) }, summary),
        commaNode(comma),
      ]),
    })
    return
  }
  out.push({
    key, depth, caret: path, open: true, segs,
    content: () => h('span', {}, [
      ...labelVNodes(label, jpathFor(segs)),
      h('span', { class: 'jt-punc', ...jpathAttrs(jpathFor(segs)) }, openBr),
    ]),
  })
  entries.forEach(([k, item], i) => {
    walkJson(item, `${path}/${encodeURIComponent(k)}`, [...segs, { seg: k, isArr }], depth + 1,
      isArr ? '' : `"${k}": `, i < entries.length - 1, out)
  })
  out.push({
    key: `${key}#c`, depth, caret: null, open: false, segs,
    content: () => h('span', {}, [
      h('span', { class: 'jt-punc', ...jpathAttrs(jpathFor(segs)) }, closeBr),
      commaNode(comma),
    ]),
  })
}

function attrVNodes(attrs: XmlAttr[]): VNode[] {
  const out: VNode[] = []
  for (const a of attrs) {
    out.push(h('span', { class: 'jt-sp' }, ' '))
    out.push(h('span', { class: 'xk-attr' }, a.name))
    if (a.value !== null) {
      out.push(h('span', { class: 'xk-punc' }, '='))
      out.push(h('span', { class: 'xk-val' }, `"${a.value}"`))
    }
  }
  return out
}
function openTagVNodes(node: XmlNode): VNode[] {
  return [
    h('span', { class: 'xk-punc' }, '<'),
    h('span', { class: 'xk-tag' }, node.name ?? ''),
    ...attrVNodes(node.attrs ?? []),
    h('span', { class: 'xk-punc' }, node.selfClosing ? '/>' : '>'),
  ]
}
function closeTagVNodes(name: string): VNode[] {
  return [
    h('span', { class: 'xk-punc' }, '</'),
    h('span', { class: 'xk-tag' }, name),
    h('span', { class: 'xk-punc' }, '>'),
  ]
}

function walkXmlList(nodes: XmlNode[], path: string, depth: number, out: FlatLine[]): void {
  nodes.forEach((node, i) => walkXmlNode(node, `${path}/${i}`, depth, out))
}

function walkXmlNode(node: XmlNode, path: string, depth: number, out: FlatLine[]): void {
  const key = `x${path || '/'}`
  if (node.type === 'text') {
    out.push({
      key, depth, caret: null, open: false, segs: [],
      content: () => h('span', { class: 'jt-text' }, node.text ?? ''),
    })
    return
  }
  if (node.type === 'comment') {
    out.push({
      key, depth, caret: null, open: false, segs: [],
      content: () => h('span', { class: 'xk-cmt' }, node.text ?? ''),
    })
    return
  }
  if (node.type === 'pi') {
    out.push({
      key, depth, caret: null, open: false, segs: [],
      content: () => h('span', { class: 'jt-text' }, node.text ?? ''),
    })
    return
  }
  // 元素：自闭合 / 空元素 / 纯文本叶子直接单行
  const kids = node.children ?? []
  // 超深截断：行内静态摘要（不可点），防栈溢出
  if (depth >= MAX_DEPTH && kids.length > 0 && !(kids.length === 1 && kids[0].type === 'text')) {
    out.push({
      key, depth, caret: null, open: false, segs: [],
      content: () => h('span', {}, [
        ...openTagVNodes({ ...node, selfClosing: false, children: [] }),
        h('span', { class: 'jt-summary' }, `...${'</'}${node.name}> // ${t('jsonTree.truncatedDepth')}`),
      ]),
    })
    return
  }
  if (node.selfClosing || kids.length === 0) {
    out.push({ key, depth, caret: null, open: false, segs: [], content: () => h('span', {}, openTagVNodes(node)) })
    return
  }
  if (kids.length === 1 && kids[0].type === 'text') {
    out.push({
      key, depth, caret: null, open: false, segs: [],
      content: () => h('span', {}, [
        ...openTagVNodes(node),
        h('span', { class: 'jt-text' }, kids[0].text ?? ''),
        ...closeTagVNodes(node.name ?? ''),
      ]),
    })
    return
  }
  if (!isOpen(path, depth)) {
    out.push({
      key, depth, caret: path, open: false, segs: [],
      content: () => h('span', {}, [
        ...openTagVNodes({ ...node, selfClosing: false, children: [] }),
        h('span', { class: 'jt-summary', title: t('jsonTree.expandTipChildren', { n: kids.length }), onClick: () => toggle(path, depth) }, '...'),
        ...closeTagVNodes(node.name ?? ''),
      ]),
    })
    return
  }
  out.push({
    key, depth, caret: path, open: true, segs: [],
    content: () => h('span', {}, openTagVNodes(node)),
  })
  walkXmlList(kids, path, depth + 1, out)
  out.push({
    key: `${key}#c`, depth, caret: null, open: false, segs: [],
    content: () => h('span', {}, closeTagVNodes(node.name ?? '')),
  })
}

const lines = computed<FlatLine[] | null>(() => {
  if (tooLarge.value || treeKind.value === 'text') return null
  // 依赖全部读一遍：文本/开关/统一态变化即重排
  void collapsed.value
  void forceAll.value
  try {
    const out: FlatLine[] = []
    if (isJson.value) {
      walkJson(jsonValue.value, '', [], 0, '', false, out)
    } else if (isXml.value) {
      walkXmlList(xmlNodes.value!, '', 0, out)
    }
    return out
  } catch {
    // 深递归 RangeError 等：返回 null，模板退化原文展示，绝不白屏
    return null
  }
})

/** 顶部提示条：超限/退化时显式说明 */
const note = computed<string | null>(() => {
  if (tooLarge.value) return fallbackSlice.value.truncated
    ? t('jsonTree.noteTooLargeSlice')
    : t('jsonTree.noteTooLargeRaw')
  if (treeKind.value !== 'text' && lines.value === null) return t('jsonTree.noteDegraded')
  if (textLines.value.kind === 'too-many') {
    return t('jsonTree.noteTooManyLines', { n: textLines.value.count })
  }
  if (overCap.value) {
    const n = nodeCount.value
    return Number.isFinite(n)
      ? t('jsonTree.noteTooManyNodes', { n })
      : t('jsonTree.noteTooManyNodesBare')
  }
  return null
})
</script>

<style scoped>
.jtree {
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12.5px;
  line-height: 1.7;
  color: var(--code-text);
}
.jtree-bar {
  display: flex;
  gap: 12px;
  margin-bottom: 6px;
}
/* 超限/退化提示条 */
.jtree-note {
  margin-bottom: 6px;
  font-size: 12px;
  color: var(--code-text-secondary);
}
.jtree-btn {
  border: none;
  background: transparent;
  color: var(--mp-color-primary, #2563eb);
  font-size: 12px;
  cursor: pointer;
  padding: 0;
}
.jtree-btn:hover { text-decoration: underline; }
/* 行号 counter：折叠隐藏的行不计数，重排自动正确 */
.jtree-body {
  counter-reset: jtline;
  white-space: pre-wrap;
  word-break: break-all;
}
.jt-line {
  counter-increment: jtline;
  display: flex;
  align-items: flex-start;
}
/* 左列行号：右对齐独占 */
.jt-gutter {
  flex: none;
  min-width: 34px;
  text-align: right;
  padding-right: 8px;
  user-select: none;
}
.jt-gutter .jt-no::before {
  content: counter(jtline);
  color: var(--code-text-secondary);
  font-size: 11.5px;
}
/* 箭头独占一列（∨ / ›） */
.jt-fold {
  flex: none;
  width: 20px;
  display: flex;
  justify-content: center;
  user-select: none;
}
.jt-caret {
  width: 14px;
  height: 21px;
  padding: 0;
  border: none;
  background: transparent;
  cursor: pointer;
  position: relative;
}
.jt-caret::before {
  content: '';
  position: absolute;
  left: 3px;
  top: 6px;
  width: 7px;
  height: 7px;
  border-right: 1.5px solid var(--code-text);
  border-bottom: 1.5px solid var(--code-text);
  transform: rotate(45deg);
}
.jt-caret:not(.is-open)::before {
  transform: rotate(-45deg);
}
.jt-caret:hover::before {
  border-right-color: var(--code-text);
  border-bottom-color: var(--code-text);
}
.jt-code {
  flex: 1;
  min-width: 0;
  display: flex;
  align-items: stretch;
}
/* 参考线：单元素 repeating 渐变实现同等视觉，行数再多也是 O(1) 元素量 */
.jt-gs {
  flex: none;
  align-self: stretch;
  background: repeating-linear-gradient(
    to right,
    transparent 0,
    transparent 15px,
    var(--code-border) 15px,
    var(--code-border) 16px
  );
}
.jt-code :deep(.jt-text) { color: var(--code-text); }
.jt-code :deep(.jt-sp) { white-space: pre; }
.jt-code :deep(.jt-summary) {
  color: var(--code-text-secondary);
  cursor: pointer;
}
.jt-code :deep(.jt-summary:hover) { color: var(--code-text); }
.jt-code :deep(.jt-punc) { color: var(--code-text); }
/* 深色语法配色：key 浅蓝 / 字符串橘 / 数字浅绿 / 布尔蓝（:deep 穿透 <component :is> 函数式 vnode） */
.jt-code :deep(.jk-key) { color: var(--code-tok-key); }
.jt-code :deep(.jk-str) { color: var(--code-tok-str); }
.jt-code :deep(.jk-num) { color: #b5cea8; }
.jt-code :deep(.jk-bool) { color: #569cd6; }
.jt-code :deep(.xk-tag) { color: #569cd6; }
.jt-code :deep(.xk-attr) { color: var(--code-tok-key); }
.jt-code :deep(.xk-val) { color: var(--code-tok-str); }
.jt-code :deep(.xk-cmt) { color: var(--code-line-no); font-style: italic; }
.jt-code :deep(.xk-punc) { color: #808080; }
.jtree-fallback {
  margin: 0;
  white-space: pre-wrap;
  word-break: break-all;
}
/* 纯文本行：占满剩余宽度，行内流由 .jtree-body 的 pre-wrap + break-all 决定 */
.jt-text-line { flex: 1; min-width: 0; }
.jtree-fallback :deep(.jk-key) { color: var(--code-tok-key); }
.jtree-fallback :deep(.jk-str) { color: var(--code-tok-str); }
.jtree-fallback :deep(.jk-num) { color: #b5cea8; }
.jtree-fallback :deep(.jk-bool) { color: #569cd6; }
.jtree-fallback :deep(.xk-tag) { color: #569cd6; }
.jtree-fallback :deep(.xk-attr) { color: var(--code-tok-key); }
.jtree-fallback :deep(.xk-val) { color: var(--code-tok-str); }
.jtree-fallback :deep(.xk-cmt) { color: var(--code-line-no); font-style: italic; }
.jtree-fallback :deep(.xk-punc) { color: #808080; }
</style>
