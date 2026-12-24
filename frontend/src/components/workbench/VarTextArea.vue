<!-- frontend/src/components/workbench/VarTextArea.vue -->
<template>
  <div
    class="var-textarea"
    :class="{
      'is-var-error': invalid,
      'is-tone-dark': tone === 'dark',
      'has-var-trigger': templateSuggest && !readonly,
    }"
    @mousemove="onMouseMove"
    @mouseleave="hideHover"
  >
    <el-input
      ref="inputRef"
      type="textarea"
      :model-value="modelValue"
      :rows="rows ?? 3"
      :placeholder="placeholder"
      :readonly="readonly"
      resize="vertical"
      class="var-textarea-input"
      autocomplete="off"
      spellcheck="false"
      @input="onInput"
      @focus="onFocus"
      @keyup="onKeyup"
      @keydown="onKeydown"
      @click="onClick"
      @blur="onBlur"
    />
    <button
      v-if="templateSuggest && !readonly"
      type="button"
      class="var-textarea-insert-btn"
      :title="t('varInput.insertVarTrigger')"
      :aria-label="t('varInput.insertVarTrigger')"
      tabindex="-1"
      @mousedown.prevent="handleInsertVarTrigger"
    >{x}</button>
    <!-- 字段级变量错误只标红框：文案由「试一试」的聚合提示统一渲染一次，
         不在每个字段里再抄一遍（同一条消息出现三次的根因）。 -->
    <VarSuggestPopup
      ref="suggestPopupRef"
      :items="suggestions"
      :active-index="activeIndex"
      :pos="suggestPos"
      :tone="tone"
      @update:active-index="activeIndex = $event"
      @pick="pick"
    />
    <div
      v-if="hoverText"
      class="var-hover-card"
      :style="{ left: hoverPos.left + 'px', top: hoverPos.top + 'px' }"
    >{{ hoverText }}</div>
  </div>
</template>

<script setup lang="ts">
/**
 * 多行 `${…}` 输入框：联想 + 悬浮预览。
 *
 * 。与 `VarInput` 的 plain 分支共用：
 * `utils/varSuggest.ts`：片段识别 / 候选顺序 / 插入（没有第二份词法或排序）；
 * `utils/varHover.ts`：字符坐标与 span 命中（没有第二份坐标测量）；
 * `api/varPreview.ts`：`${…}` 取值与缓存（没有第二份预览请求）。
 *
 * 联想只在 textarea 下方展开（不跟随光标），Enter/Tab 选中，Esc/失焦关闭；
 * 悬浮 250ms 去抖，固定定位浮层，移出/滚动/卸载隐藏。
 */
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import type { InputInstance } from 'element-plus'
import type { FunctionMeta, RequestCtx } from '@/api/template'
import { previewEntry } from '@/api/varPreview'
import {
  autoCloseTemplateBrace,
  buildVarSuggestionItems,
  insertSuggestion,
  typedTemplateFragment,
  type VarSuggestBankEntry,
  type VarSuggestScene,
  type VarSuggestionItem,
} from '@/utils/varSuggest'
import { charOffsetAt, placeHoverCard, spanAtOffset } from '@/utils/varHover'
import { getCachedBankVarNames, getCachedBankVars, loadBankVarNames, onBankVarsInvalidated } from '@/utils/bankVarNames'
import type { BankVarMeta } from '@/utils/tplCompletion'
import { loadTemplateFunctions } from '@/utils/templateFunctions'
import { SOURCE_AUTO } from '@/utils/varSource'
import VarSuggestPopup from './VarSuggestPopup.vue'

const { t, locale } = useI18n()

const props = withDefaults(defineProps<{
  modelValue: string
  placeholder?: string
  readonly?: boolean
  rows?: number
  /** 项目级变量名（`${vars.global.*}` 候选）。 */
  globalNames?: string[]
  /** 接口级变量名（`${vars.interface.*}` 候选）。 */
  interfaceNames?: string[]
  projectId?: string | null
  apiId?: string | null
  requestCtx?: RequestCtx | Record<string, any>
  /** 字段级变量错误（如「变量 vars.global.nope 未定义」）：只标红框。
   *  文案不在这里渲染——「试一试」用一条聚合提示统一说明原因，避免同一句
   *  话在字段、字段提示条、抽屉底部各出现一次。 */
  invalid?: boolean
  /** 是否启用 `${...}` 模板变量联想（默认 true）。 */
  templateSuggest?: boolean
  /** 联想弹窗深浅色调。 */
  tone?: 'auto' | 'dark' | 'light'
  /** 联想能力场景收口（决定是否联想 `request.*` / `http_*` / 随机函数 / `faker.*` 等）。 */
  scene?: VarSuggestScene
}>(), {
  templateSuggest: true,
  tone: 'auto',
})
const emit = defineEmits<{ (e: 'update:modelValue', v: string): void }>()

const inputRef = ref<InputInstance | null>(null)
const textareaEl = computed<HTMLTextAreaElement | null>(() => inputRef.value?.textarea ?? null)

/* ---------------- 联想 ---------------- */
const suggestions = ref<VarSuggestionItem[]>([])
const activeIndex = ref(0)
const suggestPopupRef = ref<InstanceType<typeof VarSuggestPopup> | null>(null)
const suggestPos = ref({ left: 0, top: 0, width: 280 })
let fnMetas: FunctionMeta[] = []
let blurTimer: ReturnType<typeof setTimeout> | null = null
// 受控组件：props.modelValue 可能晚一拍，输入/选中都以本地最新文本为准。
let lastText = props.modelValue || ''
let caret = lastText.length
let selEnd = caret

/*
 * 变量名册 ----------------
 * 自加载项目级与接口级变量元数据（含 description / source / isSecret，绝不含 value）。
 */
const cachedGlobalVars = ref<BankVarMeta[]>([])
const cachedInterfaceVars = ref<BankVarMeta[]>([])

const globalVarEntries = computed<VarSuggestBankEntry[]>(() => {
  const byName = new Map<string, VarSuggestBankEntry>()
  for (const name of props.globalNames || []) {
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
  for (const name of props.interfaceNames || []) {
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

function mergeBankVarMeta(current: BankVarMeta[], incoming: BankVarMeta[]): BankVarMeta[] {
  const map = new Map<string, BankVarMeta>()
  for (const item of current) map.set(item.name, item)
  for (const item of incoming) map.set(item.name, item)
  return [...map.values()]
}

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

let textareaUnmounted = false
let rosterSeq = 0
let stopBankVarsInvalidated: (() => void) | null = null

async function ensureRoster() {
  const seq = ++rosterSeq
  if (!props.projectId || textareaUnmounted) return
  const pid = props.projectId
  // apiId 也要快照：在飞时切接口（A→B），A 的响应回来时 projectId 仍相等，
  // 不比对 apiId 会把 A 的接口名册并进 B 的候选（选中必然「变量未定义」）。
  const api = props.apiId
  if (applyCachedRoster()) return
  try {
    const set = await loadBankVarNames(pid, api)
    if (textareaUnmounted || seq !== rosterSeq || props.projectId !== pid) return
    cachedGlobalVars.value = mergeBankVarMeta(cachedGlobalVars.value, set.global)
    if (props.apiId !== api) return
    cachedInterfaceVars.value = mergeBankVarMeta(cachedInterfaceVars.value, set.interface)
    // 名册晚到时候选可能已经展开过一轮：聚焦在本框时补刷一次。
    if (textareaEl.value && document.activeElement === textareaEl.value) refreshSuggestions()
  } catch {
    /* 名册拉取失败不影响输入；不写「已加载」标记，下次挂载重试 */
  }
}
ensureRoster()
watch([() => props.projectId, () => props.apiId], ([pid, api], [oldPid, oldApi]) => {
  // 与 VarInput 的清理口径逐条对齐：切上下文时旧候选与旧名册必须立刻作废，否则候选里
  // 混进上一项目/接口的变量，选中必「变量未定义」。
  // 全局名册跨接口不变 → 只有项目变了才清两份；仅接口变了只清 interface。
  closeSuggest()
  if (pid !== oldPid) {
    cachedGlobalVars.value = []
    cachedInterfaceVars.value = []
  } else if (api !== oldApi) {
    cachedInterfaceVars.value = []
  }
  void ensureRoster()
})

watch(() => props.modelValue, (v) => {
  lastText = v ?? ''
})
// 文本/上下文变了，旧悬浮值不再对应当前内容；同时作废在飞请求（M-2）。
watch([() => props.modelValue, () => props.projectId, () => props.apiId], () => hideHover())

function refreshSuggestions(text = lastText) {
  if (props.readonly || !props.templateSuggest) {
    closeSuggest()
    return
  }
  const el = textareaEl.value
  caret = el ? (el.selectionStart ?? text.length) : text.length
  selEnd = el ? (el.selectionEnd ?? caret) : caret
  const typed = typedTemplateFragment(text.slice(0, caret))
  if (typed === null) {
    closeSuggest()
    return
  }
  hideHover()
  void ensureRoster()
  if (!fnMetas.length) void ensureFunctions()
  suggestions.value = buildVarSuggestionItems(typed, {
    scene: props.scene,
    globalVars: globalVarEntries.value,
    interfaceVars: interfaceVarEntries.value,
    functions: fnMetas,
    locale: locale.value,
  })
  activeIndex.value = 0
}

function closeSuggest() {
  suggestions.value = []
  activeIndex.value = 0
}

/** 浮层已 fixed 到 body：坐标只能由 textarea 的视口矩形算，宽度跟输入框对齐；
 *  下方放不下就翻到上方，再夹进视口。候选高度以实际渲染值为准（首帧用估算）。 */
function updateSuggestPos() {
  const el = textareaEl.value
  if (!el) return
  const rect = el.getBoundingClientRect()
  const vw = window.innerWidth
  const vh = window.innerHeight
  const width = Math.max(280, Math.min(rect.width, vw - 16))
  const left = Math.max(8, Math.min(rect.left, vw - width - 8))
  const h = suggestPopupRef.value?.getHeight() || Math.min(268, suggestions.value.length * 29 + 34)
  let top = rect.bottom + 4
  if (top + h > vh - 8 && rect.top - h - 4 >= 8) top = rect.top - h - 4
  top = Math.max(8, Math.min(top, vh - h - 8))
  suggestPos.value = { left, top, width }
}

// 候选集合变化（首次展开 / 继续输入过滤 / 名册晚到）都要重定位。
watch(suggestions, () => {
  if (suggestions.value.length) nextTick(updateSuggestPos)
})

function onFocus() {
  if (blurTimer) {
    clearTimeout(blurTimer)
    blurTimer = null
  }
}

function onBlur() {
  hideHover()
  if (blurTimer) clearTimeout(blurTimer)
  blurTimer = setTimeout(() => {
    closeSuggest()
    blurTimer = null
  }, 120)
}

function onClick() {
  if (props.readonly) return
  refreshSuggestions(lastText)
}

function onKeyup(ev: Event) {
  const e = ev as KeyboardEvent
  if (e.isComposing || e.keyCode === 229) return
  if (
    e.key === 'ArrowDown' ||
    e.key === 'ArrowUp' ||
    e.key === 'Enter' ||
    e.key === 'Tab' ||
    e.key === 'Escape' ||
    e.key === 'Shift' ||
    e.key === 'Meta' ||
    e.key === 'Control' ||
    e.key === 'Alt'
  ) {
    return
  }
  refreshSuggestions(lastText)
}

function onInput(v: string) {
  const nextVal = v ?? ''
  const el = textareaEl.value
  const pos = el ? (el.selectionStart ?? nextVal.length) : nextVal.length
  const closed =
    props.templateSuggest ? autoCloseTemplateBrace(lastText, nextVal, pos) : null
  if (closed) {
    lastText = closed.text
    emit('update:modelValue', closed.text)
    void nextTick(() => {
      const target = textareaEl.value
      if (!target) return
      if (target.value !== closed.text) target.value = closed.text
      target.focus()
      target.setSelectionRange(closed.caret, closed.caret)
      refreshSuggestions(closed.text)
    })
    return
  }
  lastText = nextVal
  emit('update:modelValue', lastText)
  refreshSuggestions(lastText)
}

function onKeydown(ev: Event) {
  const e = ev as KeyboardEvent
  if (props.readonly) return
  if (e.isComposing || e.keyCode === 229) return
  if (suggestions.value.length > 0) {
    if (e.key === 'Enter' || e.key === 'Tab') {
      e.preventDefault()
      e.stopPropagation()
      pick(activeIndex.value)
      return
    }
    if (e.key === 'ArrowDown') {
      e.preventDefault()
      e.stopPropagation()
      activeIndex.value = (activeIndex.value + 1) % suggestions.value.length
      void nextTick(() => suggestPopupRef.value?.scrollActiveIntoView())
      return
    }
    if (e.key === 'ArrowUp') {
      e.preventDefault()
      e.stopPropagation()
      activeIndex.value = (activeIndex.value - 1 + suggestions.value.length) % suggestions.value.length
      void nextTick(() => suggestPopupRef.value?.scrollActiveIntoView())
      return
    }
    if (e.key === 'Escape') {
      e.preventDefault()
      e.stopPropagation()
      closeSuggest()
      return
    }
  }
  if ((e.ctrlKey || e.metaKey) && e.key === ' ') {
    e.preventDefault()
    refreshSuggestions(lastText)
  }
}

function handleInsertVarTrigger() {
  if (props.readonly || !props.templateSuggest) return
  const el = textareaEl.value
  const cur = lastText
  const start = el && document.activeElement === el ? (el.selectionStart ?? cur.length) : cur.length
  const end = el && document.activeElement === el ? (el.selectionEnd ?? start) : start
  if (typedTemplateFragment(cur.slice(0, start)) !== null) {
    if (el) {
      el.focus()
      refreshSuggestions(cur)
    }
    return
  }
  const next = cur.slice(0, start) + '${}' + cur.slice(end)
  const nextCaret = start + 2
  lastText = next
  caret = nextCaret
  selEnd = nextCaret
  emit('update:modelValue', next)
  void nextTick(() => {
    const target = textareaEl.value
    if (!target) return
    if (target.value !== next) target.value = next
    target.focus()
    target.setSelectionRange(nextCaret, nextCaret)
    refreshSuggestions(next)
  })
}

function pick(index: number) {
  if (props.readonly) return
  const item = suggestions.value[index]
  if (!item) return
  const el = textareaEl.value
  const hasDomFocus = el && document.activeElement === el
  const at = hasDomFocus ? (el.selectionStart ?? caret) : caret
  const end = hasDomFocus ? (el.selectionEnd ?? at) : selEnd
  // 候选展开后光标可能已移走：此时插入会把候选拼到无关位置（M-1）。
  if (typedTemplateFragment(lastText.slice(0, at)) === null) {
    closeSuggest()
    return
  }
  const res = insertSuggestion(lastText, at, item, end)
  lastText = res.text
  closeSuggest()
  emit('update:modelValue', res.text)
  nextTick(() => {
    const input = textareaEl.value
    if (!input) return
    if (input.value !== res.text) input.value = res.text
    input.focus()
    input.setSelectionRange(res.caret, res.selectEnd ?? res.caret)
    if (res.reopenSuggest) {
      refreshSuggestions(res.text)
    }
  })
}

async function ensureFunctions() {
  const items = await loadTemplateFunctions()
  if (textareaUnmounted || !items.length) return
  fnMetas = items
  if (textareaEl.value && document.activeElement === textareaEl.value) {
    refreshSuggestions()
  }
}
void ensureFunctions()

/* ---------------- 悬浮预览（与 VarInput plain 同一条链路） ---------------- */
const hoverText = ref('')
const hoverPos = ref({ left: 0, top: 0 })
const HOVER_DEBOUNCE_MS = 250
let hoverTimer: ReturnType<typeof setTimeout> | null = null
let hoverSeq = 0

function hideHover() {
  hoverSeq++
  if (hoverTimer) { clearTimeout(hoverTimer); hoverTimer = null }
  hoverText.value = ''
}

function onMouseMove(ev: MouseEvent) {
  hoverSeq++
  if (hoverTimer) clearTimeout(hoverTimer)
  const clientX = ev.clientX
  const clientY = ev.clientY
  hoverTimer = setTimeout(() => {
    hoverTimer = null
    void showHover(clientX, clientY)
  }, HOVER_DEBOUNCE_MS)
}

async function showHover(clientX: number, clientY: number) {
  const el = textareaEl.value
  if (!el) return hideHover()
  const offset = charOffsetAt(el, { clientX, clientY })
  if (offset === null) return hideHover()
  const span = spanAtOffset(lastText, offset)
  // 未闭合的变量后端无法求值；普通文本更不该发请求。
  if (!span || !span.closed) return hideHover()
  const seq = hoverSeq
  // 触发时快照上下文：在飞请求返回时若已切项目/接口，旧值不能盖到当前界面。
  const pid = props.projectId
  const api = props.apiId
  hoverText.value = ''
  const pv = await previewEntry(span.inner, props.requestCtx, props.interfaceNames, pid, api)
  if (seq !== hoverSeq || props.projectId !== pid || props.apiId !== api) return
  const vw = typeof window !== 'undefined' ? window.innerWidth : 0
  const vh = typeof window !== 'undefined' ? window.innerHeight : 0
  hoverPos.value = placeHoverCard(clientX, clientY, vw, vh)
  hoverText.value = pv.text
}

function onViewportChange() {
  hideHover()
  // 浮层是 fixed：祖先一滚就脱离 textarea，必须跟着重算（关闭会让候选「凭空消失」）。
  if (suggestions.value.length) updateSuggestPos()
}

onMounted(() => {
  // capture 能收到不冒泡的元素 scroll；textarea 自身滚动也走这条。
  if (typeof window !== 'undefined') {
    window.addEventListener('scroll', onViewportChange, true)
    window.addEventListener('resize', onViewportChange)
  }
  stopBankVarsInvalidated = onBankVarsInvalidated((invalidatedPid) => {
    if (textareaUnmounted) return
    if (invalidatedPid !== undefined && invalidatedPid !== props.projectId) return
    rosterSeq += 1
    closeSuggest()
    cachedGlobalVars.value = []
    cachedInterfaceVars.value = []
    void ensureRoster()
  })
})
onBeforeUnmount(() => {
  textareaUnmounted = true
  rosterSeq += 1
  if (blurTimer) {
    clearTimeout(blurTimer)
    blurTimer = null
  }
  stopBankVarsInvalidated?.()
  stopBankVarsInvalidated = null
  if (typeof window !== 'undefined') {
    window.removeEventListener('scroll', onViewportChange, true)
    window.removeEventListener('resize', onViewportChange)
  }
  hideHover()
})
</script>

<style scoped>
.var-textarea { position: relative; width: 100%; }
.var-textarea-insert-btn {
  position: absolute;
  right: 8px;
  top: 6px;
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
  opacity: 0.55;
  pointer-events: auto;
  transition:
    opacity 140ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1)),
    color 140ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1)),
    border-color 140ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1)),
    background-color 140ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1));
}
.var-textarea.is-tone-dark .var-textarea-insert-btn {
  border-color: var(--code-border, #3e3e3e);
  background: var(--code-bg-soft, #252526);
  color: var(--code-text-secondary, #94a3b8);
}
.var-textarea-insert-btn:hover {
  color: var(--mp-color-primary);
  border-color: var(--mp-color-primary);
  background: var(--mp-color-primary-soft);
}
.var-textarea:hover .var-textarea-insert-btn,
.var-textarea:focus-within .var-textarea-insert-btn {
  opacity: 1;
  pointer-events: auto;
}
.var-textarea.has-var-trigger:hover :deep(.el-textarea__inner),
.var-textarea.has-var-trigger:focus-within :deep(.el-textarea__inner) {
  padding-right: 36px;
}
@media (hover: none) {
  .var-textarea-insert-btn { opacity: 1; pointer-events: auto; }
}
/* 显式行高：charOffsetAt 用 y / line-height 还原逻辑行，`normal` 时无法可靠映射。 */
.var-textarea :deep(.el-textarea__inner) { line-height: 20px; }
/* 字段级变量错误：只标状态，文案由「试一试」的聚合提示给。
   ⚠️ `!important` 不能省：theme.css 的 `.el-textarea__inner` 用 !important
   统一了 EP 边框；不加就会被它压掉，红框在浅色主题下根本看不见（实测
   computed box-shadow 仍是 --mp-color-border）。:focus 也要同一句，
   否则点进坏字段时边框会变回主色蓝，错误态消失。 */
.var-textarea.is-var-error :deep(.el-textarea__inner),
.var-textarea.is-var-error :deep(.el-textarea__inner:focus) {
  box-shadow: 0 0 0 1px var(--mp-color-danger) inset !important;
}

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
