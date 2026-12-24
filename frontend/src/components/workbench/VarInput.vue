<!-- frontend/src/components/workbench/VarInput.vue -->
<template>
  <div v-if="monacoOk && !plain" ref="hostRef" class="var-input" :class="{ 'is-var-error': invalid }"></div>
  <!--
    在 `${` 或裸 `$` 之后给出变量命名空间、vars.interface.* / vars.global.*、上下文与函数候选，
    选中后补全成 `${…}`。浅色面板不使用 Monaco 单例，改用 el-input + 共享 VarSuggestPopup。
  -->
  <div v-else class="var-input-plain-wrap" :class="{ 'has-var-trigger': templateSuggest && !readonly }">
    <el-input
      ref="inputRef"
      :model-value="modelValue"
      :placeholder="placeholder"
      :disabled="readonly"
      size="small"
      class="var-input-plain"
      :class="{ 'is-var-error': invalid }"
      autocomplete="off"
      spellcheck="false"
      @input="onPlainInput"
      @focus="handlePlainFocus"
      @blur="handlePlainBlur"
      @click="handlePlainClick"
      @keyup="handlePlainKeyup"
      @keydown="handlePlainKeydown"
      @mousemove="onPlainMouseMove"
      @mouseleave="hidePlainHover"
    />
    <button
      v-if="templateSuggest && !readonly"
      type="button"
      class="var-insert-btn"
      :style="triggerOffsetRight ? { right: `${triggerOffsetRight}px` } : undefined"
      :title="t('varInput.insertVarTrigger')"
      :aria-label="t('varInput.insertVarTrigger')"
      tabindex="-1"
      @mousedown.prevent="handlePlainInsertVarTrigger"
    >{x}</button>
    <VarSuggestPopup
      ref="suggestPopupRef"
      :items="plainSuggestions"
      :active-index="plainActiveIndex"
      :pos="plainSuggestPos"
      :tone="tone"
      @update:active-index="plainActiveIndex = $event"
      @pick="pickPlainSuggestion"
    />
  </div>
  <!-- 字段级变量错误只标红框：具体文案统一由「试一试」的聚合提示渲染一次
       （行内再抄一遍就是同一条消息出现两次）。 -->
  <!--
    plain 悬浮预览：position: fixed，锚在鼠标位置而不是输入框，
    这样被表格单元格/滚动容器裁切也不影响。
  -->
  <div
    v-if="hoverText"
    class="var-hover-card"
    :style="{ left: hoverPos.left + 'px', top: hoverPos.top + 'px' }"
  >{{ hoverText }}</div>
</template>
<script lang="ts">
// 模块级单例（script setup 顶层是实例级的）：hover 复制 key→文本仓库 + 命令注册守卫，
// 多 VarInput 实例共享，否则后注册的命令闭包读不到先挂实例 stash 的 key。
const hoverCopyStore = new Map<string, string>()
const HOVER_COPY_MAX = 200 // 与 api/varPreview.ts 的缓存上限无关：这只是复制 key 的存活窗口
let hoverCopySeq = 0
let hoverCopyCmdRegistered = false
</script>
<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { fnDescriptionOf, fnNameOf, fnSignatureOf } from '@/utils/fnText'
import type * as MonacoType from 'monaco-editor/esm/vs/editor/editor.api'
import type { InputInstance } from 'element-plus'
import { scanVarSpans, classifyInner } from '@/utils/varTokens'
import type { FunctionMeta, RequestCtx } from '@/api/template'
import { previewEntry } from '@/api/varPreview'
import { charOffsetAt, placeHoverCard, spanAtOffset } from '@/utils/varHover'
import { getCachedBankVarNames, getCachedBankVars, loadBankVarNames, onBankVarsInvalidated } from '@/utils/bankVarNames'
import { copyToClipboard } from '@/utils/clipboard'
import {
  autoCloseTemplateBrace,
  buildVarSuggestionItems,
  insertSuggestion,
  resolveStaticSuggestions,
  typedTemplateFragment,
  type VarSuggestBankEntry,
  type VarSuggestScene,
  type VarSuggestionItem,
} from '@/utils/varSuggest'
import type { BankVarMeta } from '@/utils/tplCompletion'
import { loadTemplateFunctions } from '@/utils/templateFunctions'
import { SOURCE_AUTO } from '@/utils/varSource'
import { useCodeThemeStore } from '@/stores/codeTheme'
import { applyMonacoTheme, registerMockapiMonacoThemes } from '@/utils/monacoThemes'
import VarSuggestPopup from './VarSuggestPopup.vue'

const { t, locale } = useI18n()
const codeThemeStore = useCodeThemeStore()

let monaco: typeof MonacoType
const props = withDefaults(defineProps<{
  modelValue: string
  placeholder?: string
  readonly?: boolean
  /**
   * 用普通输入框而不是 Monaco。
   *
   * 为什么要这个开关：Monaco 的 theme 是**全局单例**——create 时带 theme 会把
   * 全页编辑器一起切过去。本项目的主题由 TemplateEditor 统一定为 simmock-dark
   * （响应正文是深色代码区），而 key/value 输入框（匹配条件的 value、响应头等
   * dict 字段）都在浅色面板上，继承深色就成了一个突兀的黑框。
   * 同一页面没法一半深一半浅，所以浅色场景一律走 plain：普通 el-input，
   * 与同行其它输入框同源同色。代价是这些位置没有 Monaco 的 ${变量} 彩色
   * 标注、hover 文档与自动补全（深色代码区仍由 TemplateEditor 提供）。
   */
  plain?: boolean
  /** 接口级变量名名单（`vars.interface.*` 的着色判定：在名单里才判可渲染）。
   *  ⚠️ 只含 `scope !== 'global'` 的捕获规则（global 规则写的是项目级变量）。 */
  interfaceVars?: string[]
  /** 接口级变量名→来源 op 名（hover 显示“来源：<op 名>”） */
  interfaceVarSources?: Record<string, string>
  /** 项目级变量名→来源 op 名（`vars.global.*` 的 hover 用）。
   *  ⚠️ 与 interfaceVarSources 分两张表：同一张表装两种 scope 时，同名变量会互相
   *  覆盖，hover 于是指出另一个作用域的来源。 */
  globalVarSources?: Record<string, string>
  requestCtx?: RequestCtx | Record<string, any>
  /** 项目 id：hover 回显 `${vars.global.*}` 的值要读变量表，没它就只能报未定义 */
  projectId?: string | null
  /** 接口 id：hover 回显 `${vars.interface.*}` 的持久值要读变量表；缺省 = 不读接口级。 */
  apiId?: string | null
  /** 字段级变量错误（如「变量 vars.global.nope 未定义」）：只标红框。
   *  文案由「试一试」的聚合提示统一渲染，字段内不再重复。 */
  invalid?: boolean
  /** 静态预设候选（如常见 HTTP Header 名/值）。 */
  staticSuggestions?: string[]
  /** 聚焦时自动展开静态预设列表。 */
  openStaticOnFocus?: boolean
  /** 是否启用 `${...}` 模板变量联想（默认 true）。 */
  templateSuggest?: boolean
  /** 联想弹窗深浅色调。 */
  tone?: 'auto' | 'dark' | 'light'
  /** `{x}` 快捷按钮右侧偏移 px（避让外层复制/放大按钮）。 */
  triggerOffsetRight?: number
  /** 联想能力场景收口（决定是否联想 `request.*` / `http_*` / 随机函数 / `faker.*` 等）。 */
  scene?: VarSuggestScene
}>(), {
  templateSuggest: true,
  tone: 'auto',
})
const emit = defineEmits<{ (e: 'update:modelValue', v: string): void }>()
const hostRef = ref<HTMLDivElement | null>(null)
const inputRef = ref<InputInstance | null>(null)
const suggestPopupRef = ref<InstanceType<typeof VarSuggestPopup> | null>(null)

/*
 * plain 模式的 `${…}` 联想 ----------------
 * 浅色面板里的 value 输入框走 el-input + 共享 VarSuggestPopup（0ms 响应、分组徽章、
 * 签名/说明/密钥脱敏与命名空间二级钻取）。片段识别 / 候选构造 / 插入统一走 utils/varSuggest.ts，
 * 函数目录走模块级缓存 templateFunctions.ts。
 */
const cachedGlobalVars = ref<BankVarMeta[]>([])
const cachedInterfaceVars = ref<BankVarMeta[]>([])

const globalVarEntries = computed<VarSuggestBankEntry[]>(() => {
  const byName = new Map<string, VarSuggestBankEntry>()
  for (const name of Object.keys(props.globalVarSources || {})) {
    byName.set(name, { name })
  }
  for (const v of cachedGlobalVars.value) {
    byName.set(v.name, {
      name: v.name,
      description: v.description,
      source: v.source === SOURCE_AUTO ? 'auto' : v.source,
      isSecret: v.isSecret,
    })
  }
  return [...byName.values()]
})

const interfaceVarEntries = computed<VarSuggestBankEntry[]>(() => {
  const byName = new Map<string, VarSuggestBankEntry>()
  for (const name of props.interfaceVars || []) {
    byName.set(name, { name })
  }
  for (const v of cachedInterfaceVars.value) {
    byName.set(v.name, {
      name: v.name,
      description: v.description,
      source: v.source === SOURCE_AUTO ? 'auto' : v.source,
      isSecret: v.isSecret,
    })
  }
  return [...byName.values()]
})

/** 同步读缓存。返回「本次 apiId 的名册是否已完整命中」（false 时调用方补拉一次）。 */
function applyCachedRoster(): boolean {
  const pid = props.projectId
  if (!pid) return false
  const exact = getCachedBankVarNames(pid, props.apiId)
  // 既有语义：同步首屏只看 global 名单（getCachedBankVars）。
  const cachedGlobals = getCachedBankVars(pid) ?? exact?.global ?? null
  if (cachedGlobals) cachedGlobalVars.value = cachedGlobals.slice()
  if (exact) cachedInterfaceVars.value = exact.interface.slice()
  return exact !== null
}

let plainUnmounted = false
let plainRosterSeq = 0
let stopBankVarsInvalidated: (() => void) | null = null

const plainSuggestions = ref<VarSuggestionItem[]>([])
const plainActiveIndex = ref(0)
const plainSuggestPos = ref({ left: 0, top: 0, width: 280 })
const isPlainFocused = ref(false)
let plainBlurTimer: ReturnType<typeof setTimeout> | null = null
let lastPlainText = props.modelValue || ''
let lastPlainCaret = 0
let lastPlainSelEnd = 0

function mergeBankVarMeta(current: BankVarMeta[], incoming: BankVarMeta[]): BankVarMeta[] {
  const map = new Map<string, BankVarMeta>()
  for (const item of current) map.set(item.name, item)
  for (const item of incoming) map.set(item.name, item)
  return [...map.values()]
}

async function ensurePlainRoster() {
  const seq = ++plainRosterSeq
  if (!props.projectId || plainUnmounted) return
  const pid = props.projectId
  // apiId 也要快照：请求在飞时切接口（A→B），A 的响应回来时 projectId 仍相等，
  // 不比对 apiId 就会把 A 的接口名册并进 B 的候选里（选中必然「变量未定义」）。
  const api = props.apiId
  if (applyCachedRoster()) return
  try {
    const set = await loadBankVarNames(pid, api)
    if (plainUnmounted || seq !== plainRosterSeq || props.projectId !== pid) return
    // 项目没变时 global 名册与 apiId 无关（后端 items 是项目级），晚到的 global
    // 名可以安全并入；interface 名册只在发起时的 apiId 仍是当前 apiId 时才并。
    cachedGlobalVars.value = mergeBankVarMeta(cachedGlobalVars.value, set.global)
    if (props.apiId === api) {
      cachedInterfaceVars.value = mergeBankVarMeta(cachedInterfaceVars.value, set.interface)
    }
    const el = plainInputEl()
    if (isPlainFocused.value && el && document.activeElement === el) {
      refreshPlainSuggestions(lastPlainText)
    }
  } catch {
    /* 名册拉取失败不影响输入；不写任何「已加载」标记，下次挂载重试 */
  }
}

function updatePlainSuggestPos(): void {
  const el = plainInputEl()
  if (!el || typeof window === 'undefined') return
  const rect = el.getBoundingClientRect()
  const vw = window.innerWidth
  const vh = window.innerHeight
  const width = Math.max(280, Math.min(Math.max(rect.width, 320), vw - 16))
  const left = Math.max(8, Math.min(rect.left, vw - width - 8))
  const estHeight = Math.min(268, plainSuggestions.value.length * 29 + 34)
  const h = suggestPopupRef.value?.getHeight() || estHeight
  let top = rect.bottom + 4
  if (top + h > vh - 8 && rect.top - h - 4 >= 8) {
    top = rect.top - h - 4
  }
  top = Math.max(8, Math.min(top, vh - h - 8))
  plainSuggestPos.value = { left, top, width }
}

function closePlainSuggest(): void {
  plainSuggestions.value = []
  plainActiveIndex.value = 0
}

function refreshPlainSuggestions(text = lastPlainText, allowStaticOnFocus = false): void {
  if (props.readonly) {
    closePlainSuggest()
    return
  }
  const tplEnabled = props.templateSuggest
  const el = plainInputEl()
  const caret = el ? (el.selectionStart ?? text.length) : text.length
  const selEnd = el ? (el.selectionEnd ?? caret) : caret
  lastPlainCaret = caret
  lastPlainSelEnd = selEnd
  const fragment = tplEnabled ? typedTemplateFragment(text.slice(0, caret)) : null
  if (fragment !== null) {
    hidePlainHover()
    void ensurePlainRoster()
    if (!fnMetas.value.length) void ensureTemplateFunctions()
    const items = buildVarSuggestionItems(fragment, {
      scene: props.scene,
      globalVars: globalVarEntries.value,
      interfaceVars: interfaceVarEntries.value,
      functions: fnMetas.value,
      locale: locale.value,
    })
    plainSuggestions.value = items
    plainActiveIndex.value = 0
    if (items.length > 0) {
      void nextTick(updatePlainSuggestPos)
    }
    return
  }
  const staticList = props.staticSuggestions ?? []
  if (
    (allowStaticOnFocus || isPlainFocused.value) &&
    staticList.length > 0 &&
    (!tplEnabled || !text.includes('${'))
  ) {
    hidePlainHover()
    const items = resolveStaticSuggestions(text, staticList)
    plainSuggestions.value = items
    plainActiveIndex.value = 0
    if (items.length > 0) {
      void nextTick(updatePlainSuggestPos)
    }
    return
  }
  closePlainSuggest()
}

function onPlainInput(val: string) {
  const nextVal = val ?? ''
  const tplEnabled = props.templateSuggest
  const el = plainInputEl()
  const caret = el ? (el.selectionStart ?? nextVal.length) : nextVal.length
  const closed =
    tplEnabled && nextVal !== lastPlainText
      ? autoCloseTemplateBrace(lastPlainText, nextVal, caret)
      : null
  if (closed) {
    lastPlainText = closed.text
    hidePlainHover()
    emit('update:modelValue', closed.text)
    void nextTick(() => {
      const target = plainInputEl()
      if (!target) return
      if (target.value !== closed.text) target.value = closed.text
      target.focus()
      target.setSelectionRange(closed.caret, closed.caret)
      refreshPlainSuggestions(closed.text)
    })
    return
  }
  lastPlainText = nextVal
  hidePlainHover()
  emit('update:modelValue', nextVal)
  refreshPlainSuggestions(nextVal)
}

function handlePlainFocus(): void {
  if (plainBlurTimer) {
    clearTimeout(plainBlurTimer)
    plainBlurTimer = null
  }
  isPlainFocused.value = true
  const tplEnabled = props.templateSuggest
  const el = plainInputEl()
  const caret = el ? (el.selectionStart ?? lastPlainText.length) : lastPlainText.length
  if (tplEnabled && typedTemplateFragment(lastPlainText.slice(0, caret)) !== null) {
    refreshPlainSuggestions(lastPlainText)
  } else if (props.openStaticOnFocus && (props.staticSuggestions?.length ?? 0) > 0) {
    refreshPlainSuggestions(lastPlainText, true)
  }
}

function handlePlainBlur(): void {
  isPlainFocused.value = false
  hidePlainHover()
  if (plainBlurTimer) clearTimeout(plainBlurTimer)
  plainBlurTimer = setTimeout(() => {
    closePlainSuggest()
    plainBlurTimer = null
  }, 120)
}

function handlePlainClick(): void {
  if (props.readonly) return
  const tplEnabled = props.templateSuggest
  const el = plainInputEl()
  const caret = el ? (el.selectionStart ?? lastPlainText.length) : lastPlainText.length
  if (tplEnabled && typedTemplateFragment(lastPlainText.slice(0, caret)) !== null) {
    refreshPlainSuggestions(lastPlainText)
  } else if (props.openStaticOnFocus && (props.staticSuggestions?.length ?? 0) > 0) {
    refreshPlainSuggestions(lastPlainText, true)
  } else {
    closePlainSuggest()
  }
}

function handlePlainKeyup(ev: KeyboardEvent): void {
  if (ev.isComposing || ev.keyCode === 229) return
  if (
    ev.key === 'ArrowDown' ||
    ev.key === 'ArrowUp' ||
    ev.key === 'Enter' ||
    ev.key === 'Tab' ||
    ev.key === 'Escape' ||
    ev.key === 'Shift' ||
    ev.key === 'Meta' ||
    ev.key === 'Control' ||
    ev.key === 'Alt'
  ) {
    return
  }
  refreshPlainSuggestions(lastPlainText)
}

function handlePlainKeydown(ev: Event): void {
  const e = ev as KeyboardEvent
  if (props.readonly) return
  if (e.isComposing || e.keyCode === 229) return

  if (e.key === 'Escape' && plainSuggestions.value.length > 0) {
    e.preventDefault()
    e.stopPropagation()
    closePlainSuggest()
    return
  }

  if (plainSuggestions.value.length > 0) {
    if (e.key === 'ArrowDown') {
      e.preventDefault()
      e.stopPropagation()
      plainActiveIndex.value = (plainActiveIndex.value + 1) % plainSuggestions.value.length
      void nextTick(() => suggestPopupRef.value?.scrollActiveIntoView())
      return
    }
    if (e.key === 'ArrowUp') {
      e.preventDefault()
      e.stopPropagation()
      plainActiveIndex.value =
        (plainActiveIndex.value - 1 + plainSuggestions.value.length) % plainSuggestions.value.length
      void nextTick(() => suggestPopupRef.value?.scrollActiveIntoView())
      return
    }
    if (e.key === 'Enter' || e.key === 'Tab') {
      e.preventDefault()
      e.stopPropagation()
      pickPlainSuggestion(plainActiveIndex.value)
      return
    }
  }

  if ((e.ctrlKey || e.metaKey) && e.key === ' ') {
    e.preventDefault()
    refreshPlainSuggestions(lastPlainText, true)
  }
}

function handlePlainInsertVarTrigger() {
  if (props.readonly || !props.templateSuggest) return
  const el = plainInputEl()
  const cur = lastPlainText
  const start = el && document.activeElement === el ? (el.selectionStart ?? cur.length) : cur.length
  const end = el && document.activeElement === el ? (el.selectionEnd ?? start) : start
  if (typedTemplateFragment(cur.slice(0, start)) !== null) {
    if (el) {
      el.focus()
      refreshPlainSuggestions(cur)
    }
    return
  }
  const next = cur.slice(0, start) + '${}' + cur.slice(end)
  const caret = start + 2
  lastPlainText = next
  lastPlainCaret = caret
  lastPlainSelEnd = caret
  emit('update:modelValue', next)
  void nextTick(() => {
    const target = plainInputEl()
    if (!target) return
    if (target.value !== next) target.value = next
    target.focus()
    target.setSelectionRange(caret, caret)
    refreshPlainSuggestions(next)
  })
}

function pickPlainSuggestion(index: number) {
  const item = plainSuggestions.value[index]
  if (!item || props.readonly) return
  if (item.isPreset) {
    lastPlainText = item.insertText
    closePlainSuggest()
    emit('update:modelValue', lastPlainText)
    void nextTick(() => {
      const target = plainInputEl()
      if (!target) return
      if (target.value !== lastPlainText) target.value = lastPlainText
      target.focus()
      target.setSelectionRange(lastPlainText.length, lastPlainText.length)
    })
    return
  }
  const v = lastPlainText
  const el = plainInputEl()
  const hasDomFocus = el && document.activeElement === el
  const start = hasDomFocus ? (el.selectionStart ?? lastPlainCaret) : lastPlainCaret
  const end = hasDomFocus ? (el.selectionEnd ?? lastPlainSelEnd) : lastPlainSelEnd
  const res = insertSuggestion(v, start, item, end)
  lastPlainText = res.text
  emit('update:modelValue', res.text)
  closePlainSuggest()
  void nextTick(() => {
    const target = plainInputEl()
    if (!target) return
    if (target.value !== res.text) target.value = res.text
    target.focus()
    target.setSelectionRange(res.caret, res.selectEnd ?? res.caret)
    if (res.reopenSuggest) {
      refreshPlainSuggestions(res.text)
    }
  })
}

/*
 * plain 分支的悬浮预览 ----------------
 * 鼠标停在 `${…}` 上 250ms 后，用共享 previewEntry 取值，固定定位浮层显示。
 * 每次移动都作废上一轮异步结果（hoverSeq），否则先悬停的变量后到会盖住当前值。
 * 移出输入框 / 任意滚动 / 卸载都隐藏；未闭合与普通文本不发请求。
 */
const hoverText = ref('')
const hoverPos = ref({ left: 0, top: 0 })
const HOVER_DEBOUNCE_MS = 250
let hoverTimer: ReturnType<typeof setTimeout> | null = null
let hoverSeq = 0

function plainInputEl(): HTMLInputElement | null {
  return inputRef.value?.input ?? null
}

function onPlainViewportChange() {
  hidePlainHover()
  if (plainSuggestions.value.length > 0) {
    updatePlainSuggestPos()
  }
}

function hidePlainHover() {
  hoverSeq++
  if (hoverTimer) { clearTimeout(hoverTimer); hoverTimer = null }
  hoverText.value = ''
}

function onPlainMouseMove(ev: MouseEvent) {
  hoverSeq++
  if (hoverTimer) clearTimeout(hoverTimer)
  const clientX = ev.clientX
  const clientY = ev.clientY
  hoverTimer = setTimeout(() => {
    hoverTimer = null
    void showPlainHover(clientX, clientY)
  }, HOVER_DEBOUNCE_MS)
}

async function showPlainHover(clientX: number, clientY: number) {
  const el = plainInputEl()
  if (!el) return hidePlainHover()
  const offset = charOffsetAt(el, { clientX, clientY })
  if (offset === null) return hidePlainHover()
  const span = spanAtOffset(props.modelValue || '', offset)
  if (!span || !span.closed) return hidePlainHover()
  const seq = hoverSeq
  // 触发时的上下文快照：previewEntry 的缓存键虽含 projectId/apiId，但在飞请求返回时
  // 若已切项目/接口，旧上下文的值仍会盖到当前界面（缓存键只防命中，不防晚到）。
  const pid = props.projectId
  const api = props.apiId
  hoverText.value = ''
  const pv = await previewEntry(span.inner, props.requestCtx, props.interfaceVars, pid, api)
  if (seq !== hoverSeq || props.projectId !== pid || props.apiId !== api) return
  const vw = typeof window !== 'undefined' ? window.innerWidth : 0
  const vh = typeof window !== 'undefined' ? window.innerHeight : 0
  hoverPos.value = placeHoverCard(clientX, clientY, vw, vh)
  hoverText.value = pv.text
}
let editor: MonacoType.editor.IStandaloneCodeEditor | null = null
let decoIds: string[] = []
// 编程式设值时跳过 emit，避免回环（照搬 TemplateEditor 的 isSettingProgrammatically 模式）
let isSettingProgrammatically = false
// 异步 unmount 守卫：await import / listFunctions 回调后再检查
let cancelled = false
const monacoOk = ref(true)

const LANG_ID = 'simmock-template'

// 幂等自注册：语言已存在则 register 与 setMonarchTokensProvider 都跳过
// （先挂载者赢；TemplateEditor 富 provider 已完全覆盖本组件 placeholder 需求）。
// 主题不在这里定义：light/dark 两套 ID 的唯一真源是 utils/monacoThemes.ts，
// 各写一份会互相覆盖（详见该文件头注释与 §4.2.2）。
function registerLanguage() {
  if (!monaco.languages.getLanguages().some((l) => l.id === LANG_ID)) {
    monaco.languages.register({ id: LANG_ID })
    monaco.languages.setMonarchTokensProvider(LANG_ID, {
      defaultToken: '',
      tokenPostfix: '.mpt',
      tokenizer: {
        root: [
          [/\$\{/, { token: 'placeholder.bracket', next: '@placeholder' }],
          [/[^$]+/, ''],
          [/\$/, ''],
        ],
        placeholder: [
          [/\}/, { token: 'placeholder.bracket', next: '@pop' }],
          // 函数：标识符紧跟 (
          [/[a-zA-Z_][a-zA-Z0-9_]*(?=\()/, 'support.function'],
          [/[a-zA-Z_\u4e00-\u9fff\u3400-\u4dbf\uf900-\ufaff][a-zA-Z0-9_\u4e00-\u9fff\u3400-\u4dbf\uf900-\ufaff]*/, 'variable'],
          [/'([^'\\]|\\.)*'/, 'string'],
          [/"([^"\\]|\\.)*"/, 'string'],
          [/-?\d+(\.\d+)?/, 'number'],
          [/[+\-*/%=!<>|&?:.,()[\]]/, 'operator'],
        ],
      },
    })
  }
}

const fnNames = ref<Set<string>>(new Set())
const fnMetas = ref<FunctionMeta[]>([])
async function ensureTemplateFunctions(): Promise<void> {
  const items = await loadTemplateFunctions()
  if (cancelled || !items.length) return
  fnMetas.value = items
  fnNames.value = new Set(items.map((f) => f.name))
  refreshDeco()
  const el = plainInputEl()
  if (props.plain && isPlainFocused.value && el && document.activeElement === el) {
    refreshPlainSuggestions(lastPlainText)
  }
}
void ensureTemplateFunctions()

// 任务 5 / 悬浮预览的取值与缓存已搬到 api/varPreview.ts（Monaco、plain、
// VarTextArea 三处共用同一份实现；缓存键含 projectId + apiId + 表达式）。
// 本文件只保留「展示」相关的东西：Monaco 的 copy command 与 plain 的浮层。
// hover 卡复制按钮：monaco hover 内容为 markdown，复制入口以 command 链接注入
// （`command:${COPY_HOVER_CMD}?<key>`，isTrusted），点击由注册命令捕获并调
// copyToClipboard；复制内容为预览值字符串。key→文本走模块级 hoverCopyStore（上限复用 200）。
/**
 * monaco 命令 id。**刻意**带 `simmock.` 前缀，且只此一处定义：不带前缀时
 * `varInput.copyHoverPreview` 会被 i18n 键守卫（scripts/i18n-key-usage.test.mts）
 * 当成翻译键而报"缺键"；注册处与 markdown 链接各写一份则可能悄悄漂移，
 * 那时点复制毫无反应、也不报错。 */
const COPY_HOVER_CMD = 'simmock.varInput.copyHoverPreview'
function stashHoverCopy(text: string): string {
  const key = 'vc' + (++hoverCopySeq) + '_' + Date.now().toString(36)
  if (hoverCopyStore.size >= HOVER_COPY_MAX) {
    const oldest = hoverCopyStore.keys().next()
    if (!oldest.done) hoverCopyStore.delete(oldest.value)
  }
  hoverCopyStore.set(key, text)
  return key
}
async function ensureHoverCopyCommand() {
  if (hoverCopyCmdRegistered) return
  hoverCopyCmdRegistered = true
  try {
    // @ts-ignore — monaco ESM 仅 root 有 monaco.d.ts，子路径无声明文件
    const { CommandsRegistry } = await import('monaco-editor/esm/vs/platform/commands/common/commands.js')
    CommandsRegistry.registerCommand(COPY_HOVER_CMD, (_accessor: unknown, key: unknown) => {
      const text = hoverCopyStore.get(String(key))
      if (text !== undefined) copyToClipboard(text).catch(() => {})
    })
  } catch {
    /* 复制命令注册失败时 hover 照常显示，仅复制入口失效 */
  }
}

// 任务 5：hover provider（每实例注册、只响应自家 model、unmount 时 dispose）。
// 不用模块级一次守卫的原因：requestCtx / interfaceVars 是实例级 prop，首挂载者闭包会给后挂实例喂过期上下文；
// 按 model 过滤 + dispose 达到同样的“不叠加、不冲突”目标（TemplateEditor 的富 provider 仍可共存，monaco 会合并展示）。
let hoverDisposable: MonacoType.IDisposable | null = null
function registerVarHover() {
  if (!monaco || !editor) return
  hoverDisposable?.dispose()
  hoverDisposable = monaco.languages.registerHoverProvider(LANG_ID, {
    async provideHover(model, position) {
      if (model !== editor?.getModel()) return null
      const offset = model.getOffsetAt(position)
      const spans = scanVarSpans(model.getValue())
      const span = spans.find((s) => offset > s.open && offset < s.end)
      if (!span) return null
      const range = monaco.Range.fromPositions(model.getPositionAt(span.open), model.getPositionAt(span.end))
      // T2：未闭合不调接口，只给修复提示（marker 见 refreshDeco）
      if (!span.closed) {
        return { range, contents: [{ value: t('varInput.unclosedHover') }] }
      }
      const inner = span.inner.trim()
      const iface = new Set(props.interfaceVars || [])
      const k = classifyInner(span.inner, { functions: fnNames.value, interfaceVars: iface })
      // T1 三态 hover 文案：可渲染（函数签名/变量说明）/ unknown；T3 变量说明
      const head: MonacoType.IMarkdownString[] = []
      if (k === 'function') {
        const fnName = /^[a-zA-Z_][a-zA-Z0-9_]*/.exec(inner)?.[0] ?? ''
        const meta = fnMetas.value.find((f) => f.name === fnName)
        if (meta) {
          head.push({ value: t('varInput.fnHeader', { name: fnNameOf(meta) }) })
          head.push({ value: '```\n' + fnSignatureOf(meta) + ' -> ' + meta.returns + '\n```' })
          head.push({ value: fnDescriptionOf(meta) })
          head.push({ value: t('varInput.examplePrefix') + meta.example + '`' })
        } else {
          head.push({ value: t('varInput.fnHeader', { name: fnName }) })
        }
      } else if (k === 'global') {
        const varName = inner.slice('vars.global.'.length)
        const src = (props.globalVarSources || {})[varName]
        head.push({ value: src
          ? t('varInput.globalWithSource', { expr: span.inner.trim(), source: src })
          : t('varInput.globalNoSource', { expr: span.inner.trim() }) })
      } else if (k === 'interface') {
        // 补的分支：此前只特判 global，接口级变量掉进最后的 unknown 支
        // 着色（refreshDeco）认它是已知变量、hover 却说「未知变量，不参与渲染」，
        // 同一串字两处口径打架。
        const varName = inner.slice('vars.interface.'.length)
        const src = (props.interfaceVarSources || {})[varName]
        head.push({ value: src
          ? t('varInput.ifaceWithSource', { expr: span.inner.trim(), source: src })
          : t('varInput.ifaceNoSource', { expr: span.inner.trim() }) })
      } else if (k === 'request' || k === 'faker' || k === 'path') {
        const ns = inner.split('.')[0]
        head.push({ value: t('varInput.ctxVar', { name: ns, kind: k }) })
      } else {
        head.push({ value: t('varInput.unknownVar', { expr: span.inner.trim() }) })
      }
      // T4：requestCtx 转正为 hover 的请求上下文来源（任务 2 留的死参，在此消费；未传则调接口时缺省）
      const pv = await previewEntry(span.inner, props.requestCtx, props.interfaceVars, props.projectId, props.apiId)
      const copyKey = stashHoverCopy(pv.copyText)
      return {
        range,
        contents: [
          ...head,
          { value: t('varInput.previewLine', { text: pv.text }) },
          { value: `[${t('varInput.copyPreview')}](command:${COPY_HOVER_CMD}?${encodeURIComponent(JSON.stringify(copyKey))})`, isTrusted: true },
        ],
      }
    },
  })
}

function refreshDeco() {
  if (!editor || !monaco) return
  const model = editor.getModel(); if (!model) return
  const text = model.getValue()
  const iface = new Set(props.interfaceVars || [])
  const decos: MonacoType.editor.IModelDeltaDecoration[] = []
  // T2：未闭合 error marker（与着色同循环收集，无未闭合时清空）
  const markers: MonacoType.editor.IMarkerData[] = []
  for (const s of scanVarSpans(text)) {
    const r = monaco.Range.fromPositions(model.getPositionAt(s.open), model.getPositionAt(s.end))
    if (!s.closed) {
      decos.push({ range: r, options: { inlineClassName: 'mpt-var-pill mpt-var-unclosed' } })
      const sp = model.getPositionAt(s.open)
      const ep = model.getPositionAt(s.end)
      markers.push({
        severity: monaco.MarkerSeverity.Error,
        message: t('varInput.unclosedMarker'),
        startLineNumber: sp.lineNumber, startColumn: sp.column,
        endLineNumber: ep.lineNumber, endColumn: Math.max(ep.column, sp.column + 1),
      })
      continue
    }
    const k = classifyInner(s.inner, { functions: fnNames.value, interfaceVars: iface })
    if (k === 'unknown') {
      decos.push({ range: r, options: { inlineClassName: 'mpt-var-pill mpt-var-unknown' } })
    } else {
      decos.push({ range: r, options: { inlineClassName: 'mpt-var-pill' } })
    }
  }
  decoIds = editor.deltaDecorations(decoIds, decos)
  monaco.editor.setModelMarkers(model, 'var-input', markers)
}

onMounted(async () => {
  if (!monacoOk.value || !hostRef.value) return
  try {
    // editor.api 不含 contribution（hover/suggest），按需与 editor.api 并行动态加载，避免把 Monaco 拖进 plain 模式与工作台首屏
    const [monacoMod] = await Promise.all([
      import('monaco-editor/esm/vs/editor/editor.api'),
      import('monaco-editor/esm/vs/editor/contrib/hover/browser/hoverContribution.js').catch((e) => {
        console.warn('[VarInput] hover contribution failed to load; hover disabled', e)
      }),
    ])
    monaco = monacoMod
  }
  catch { monacoOk.value = false; return }
  if (cancelled || !hostRef.value) return
  try {
    registerLanguage()
    // 与全局 --mp-font-sans 单真源：Monaco 只吃字符串，运行时从 CSS token 读取。
    // 这里曾手写一份系统字体栈，Windows 上会绕开 webfont 回落到雅黑（字形/字重
    // 与本页其它输入框不一致）；改为读 token 后，字体策略只改 theme.css 一处。
    const uiFontStack =
      getComputedStyle(document.documentElement).getPropertyValue('--mp-font-sans').replace(/\s+/g, ' ').trim() ||
      'sans-serif'
    // 主题：只注册/应用**用户选的那一套全局主题**，不自带 light —— 否则本组件
    // 频繁重挂（KvEditor 行重建）会把全页闪成白底（实证：切格式→
    // 响应头对象替换→VarInput 重挂→全页翻白）。create 仍不传 theme（继承全局），
    // 但若本组件先于 TemplateEditor 挂载，全局主题还没人设过，这里补一次。
    editor = monaco.editor.create(hostRef.value, {
      value: props.modelValue || '', language: LANG_ID,
      automaticLayout: true,
      // 单行 24px 小框（与 el-input small 同高）：hover/widget 渲染到 body 层 fixed 容器，否则被 .var-input 的 overflow:hidden 裁掉看不见
      fixedOverflowWidgets: true,
      lineNumbers: 'off', minimap: { enabled: false }, folding: false, lineDecorationsWidth: 0,
      // 与同行 el-input small 对齐：12px 系统字（非等宽）+ 行高 22px 恰好顶满内高（24-2 边框），多 1px 就会漏出第二行
      fontSize: 12, lineHeight: 22,
      fontFamily: uiFontStack,
      scrollBeyondLastLine: false, overviewRulerLanes: 0,
      scrollbar: { vertical: 'hidden', horizontal: 'hidden', alwaysConsumeMouseWheel: false },
      wordWrap: 'off', readOnly: props.readonly === true,
      quickSuggestions: { other: true, comments: false, strings: true },
      suggestOnTriggerCharacters: true,
      wordBasedSuggestions: 'off',
      suggest: { showWords: false, showStatusBar: true, showInlineDetails: true },
      hover: { enabled: true },
    })
    // webfont 是 swap 加载：首帧按 fallback 度量，字体到位后要重测，否则光标与
    // 装饰区间沿用旧宽度会错位。remeasureFonts 是静态方法，作用于全部编辑器。
    void document.fonts?.ready.then(() => {
      try { monaco?.editor.remeasureFonts() } catch { /* 组件已卸载 */ }
    })
    registerMockapiMonacoThemes(monaco)
    applyMonacoTheme(monaco, codeThemeStore.theme)
    // F5：自有 model 标记，TemplateEditor 全局 hover provider 见此标记即让路，避免双 hover 合并
    const _m = editor.getModel()
    if (_m) (_m as any).__varInput = true
    void ensureHoverCopyCommand()
    editor.onDidChangeModelContent(() => {
      refreshDeco()
      if (isSettingProgrammatically) {
        isSettingProgrammatically = false
        return
      }
      const cur = editor?.getValue() ?? ''
      // 单行守卫：Enter/多行粘贴带入的不可见换行符替换为空格后写回，
      // 写回经 isSettingProgrammatically 旗静默，再 emit 归一化后的值（与 F2 守卫协同，无回环）
      if (/[\r\n]/.test(cur)) {
        const fixed = cur.replace(/[\r\n]+/g, ' ')
        const model = editor?.getModel()
        if (model && editor) {
          isSettingProgrammatically = true
          editor.executeEdits('var-input-single-line', [
            { range: model.getFullModelRange(), text: fixed, forceMoveMarkers: true },
          ])
          refreshDeco()
          emit('update:modelValue', editor.getValue())
        }
        return
      }
      emit('update:modelValue', cur)
    })
    refreshDeco()
    registerVarHover()
  } catch (e) {
    console.warn('[VarInput] Monaco init failed, falling back to plain input', e)
    editor?.dispose()
    editor = null
    monacoOk.value = false
  }
})
onBeforeUnmount(() => {
  plainUnmounted = true
  plainRosterSeq += 1
  if (plainBlurTimer) {
    clearTimeout(plainBlurTimer)
    plainBlurTimer = null
  }
  stopBankVarsInvalidated?.()
  stopBankVarsInvalidated = null
  if (typeof window !== 'undefined') {
    window.removeEventListener('scroll', onPlainViewportChange, true)
    window.removeEventListener('resize', onPlainViewportChange)
  }
  hidePlainHover()
  cancelled = true
  hoverDisposable?.dispose()
  hoverDisposable = null
  editor?.dispose()
  editor = null
})
watch(() => props.modelValue, (v) => {
  // 值变了，旧悬浮值就不再对应当前文本（也可能已删掉那个变量）。
  lastPlainText = v ?? ''
  if (props.plain) hidePlainHover()
  if (!editor) return
  const next = v ?? ''
  if (next !== editor.getValue()) {
    isSettingProgrammatically = true
    editor.setValue(next)
  }
})
watch(() => props.readonly, (v) => editor?.updateOptions({ readOnly: v === true }))
watch(() => props.interfaceVars, refreshDeco)

// plain 名册：首挂同步读缓存，异步补一次；projectId/apiId 变化时重来。
// 页面滚动任意容器都隐藏悬浮并重算联想浮层位置（capture 能收到不冒泡的元素 scroll）。
onMounted(() => {
  if (typeof window !== 'undefined') {
    window.addEventListener('scroll', onPlainViewportChange, true)
    window.addEventListener('resize', onPlainViewportChange)
  }
  if (props.plain) void ensurePlainRoster()
  stopBankVarsInvalidated = onBankVarsInvalidated((invalidatedPid) => {
    if (!props.plain || plainUnmounted) return
    if (invalidatedPid !== undefined && invalidatedPid !== props.projectId) return
    plainRosterSeq += 1
    closePlainSuggest()
    cachedGlobalVars.value = []
    cachedInterfaceVars.value = []
    void ensurePlainRoster()
  })
})
watch([() => props.projectId, () => props.apiId], ([pid, apiId], [oldPid, oldApiId]) => {
  if (!props.plain) return
  // 先隐藏：作废在飞 hover（hoverSeq++），关闭旧上下文候选，并撤掉旧值。
  hidePlainHover()
  closePlainSuggest()
  if (pid !== oldPid) {
    cachedGlobalVars.value = []
    cachedInterfaceVars.value = []
  } else if (apiId !== oldApiId) {
    // 全局名册跨接口不变，接口名册必须作废（否则会把上一个接口的变量联想出来）。
    cachedInterfaceVars.value = []
  }
  void ensurePlainRoster()
})
defineExpose({ focus: () => { if (editor) editor.focus(); else inputRef.value?.focus() } })
</script>
<style scoped>
.var-input { height: 24px; box-sizing: border-box; border: 0; border-radius: 8px; box-shadow: 0 0 0 1px var(--el-border-color) inset; overflow: hidden; }
.var-input:focus-within { box-shadow: 0 0 0 1px var(--el-color-primary) inset; }
/* plain 分支吃满容器（路径框 / 键值行都按列宽布局） */
.var-input-plain-wrap { position: relative; display: flex; align-items: center; width: 100%; min-width: 0; }
.var-input-plain { width: 100%; }
.var-insert-btn {
  position: absolute;
  right: 4px;
  top: 50%;
  transform: translateY(-50%);
  z-index: 2;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  height: 18px;
  padding: 0 4px;
  border: 1px solid var(--mp-color-border);
  border-radius: 4px;
  background: var(--mp-color-bg-card);
  color: var(--mp-color-text-secondary);
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 11px;
  line-height: 1;
  cursor: pointer;
  opacity: 0;
  pointer-events: none;
  transition:
    opacity 140ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1)),
    color 140ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1)),
    border-color 140ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1)),
    background-color 140ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1)),
    transform 140ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1));
}
.var-insert-btn:hover {
  color: var(--mp-color-primary);
  border-color: var(--mp-color-primary);
  background: var(--mp-color-primary-soft);
}
.var-insert-btn:active {
  transform: translateY(-50%) scale(0.94);
}
.var-input-plain-wrap:hover .var-insert-btn,
.var-input-plain-wrap:focus-within .var-insert-btn {
  opacity: 1;
  pointer-events: auto;
}
.var-input-plain-wrap.has-var-trigger:hover :deep(.el-input__wrapper),
.var-input-plain-wrap.has-var-trigger:focus-within :deep(.el-input__wrapper) {
  padding-right: 32px;
}
@media (hover: none) {
  .var-insert-btn { opacity: 1; pointer-events: auto; }
  .var-input-plain-wrap.has-var-trigger :deep(.el-input__wrapper) { padding-right: 32px; }
}
/* 字段级变量错误：与 el-form 的 is-error 同一语义色，不写第二套色值。
   plain 分支（el-input 内部 .el-input__wrapper）的红框放在 theme.css：
   该组件的根是 fragment，scoped 的 data-v 属性落不到外层元素上，写在这里
   匹配不到（实测不生效）。这里只保留 Monaco 分支（.var-input 是普通 div）。 */
.var-input.is-var-error {
  box-shadow: 0 0 0 1px var(--mp-color-danger) inset;
}
:deep(.mpt-var-pill) { background: rgba(249, 115, 22, 0.16); border-radius: 4px; box-decoration-break: clone; -webkit-box-decoration-break: clone; }
:deep(.mpt-var-unclosed) { background: rgba(244, 63, 94, 0.13); border-bottom: 1px dashed #f43f5e; }
:deep(.mpt-var-unknown) { background: rgba(244,63,94,.13); border-bottom: 1px dashed #f43f5e; }
/* plain 悬浮卡：固定定位（表格单元格的 overflow 裁不到它），不接收鼠标事件。 */
.var-hover-card {
  position: fixed;
  z-index: 4100;
  max-width: min(340px, calc(100vw - 24px));
  padding: 6px 10px;
  border-radius: 8px;
  background: var(--el-bg-color-overlay);
  border: 1px solid var(--el-border-color-light);
  box-shadow: var(--el-box-shadow-light);
  color: var(--el-text-color-primary);
  font-size: 12px;
  line-height: 18px;
  white-space: pre-wrap;
  word-break: break-all;
  pointer-events: none;
}
</style>
