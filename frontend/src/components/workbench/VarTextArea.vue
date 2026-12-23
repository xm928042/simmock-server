<!-- frontend/src/components/workbench/VarTextArea.vue -->
<template>
  <div class="var-textarea" :class="{ 'is-var-error': invalid }" @mousemove="onMouseMove" @mouseleave="hideHover">
    <el-input
      ref="inputRef"
      type="textarea"
      :model-value="modelValue"
      :rows="rows ?? 3"
      :placeholder="placeholder"
      :readonly="readonly"
      resize="vertical"
      class="var-textarea-input"
      @input="onInput"
      @keydown="onKeydown"
      @click="closeSuggest"
      @blur="closeSuggest"
    />
    <!-- 字段级变量错误只标红框：文案由「试一试」的聚合提示统一渲染一次，
         不在每个字段里再抄一遍（同一条消息出现三次的根因）。 -->
    <!-- 候选固定在 textarea 下方，不跟随光标：textarea 没有稳定的光标像素坐标，
         跟随光标的实现会在折行/滚动时错位。
         Teleport 到 body：wrapper 及其祖先（op-code-input 的 overflow-x:auto、
         .trc-body-editor 的 overflow:auto、el-dialog body）都会裁掉绝对定位浮层，
         逐容器改 overflow 是打地鼠；fixed + body 挂载一次性免疫所有祖先裁剪。 -->
    <Teleport to="body">
      <div
        v-if="suggestions.length"
        ref="suggestEl"
        class="var-suggest"
        :style="{ left: suggestPos.left + 'px', top: suggestPos.top + 'px', width: suggestPos.width + 'px' }"
      >
        <button
          v-for="(s, i) in suggestions"
          :key="s"
          type="button"
          class="var-suggest-item"
          :class="{ active: i === activeIndex }"
          @mouseenter="activeIndex = i"
          @mousedown.prevent="pick(i)"
        >{{ s }}</button>
      </div>
    </Teleport>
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
import type { InputInstance } from 'element-plus'
import { listFunctions } from '@/api/template'
import type { RequestCtx } from '@/api/template'
import { previewEntry } from '@/api/varPreview'
import { autoCloseTemplateBrace, buildVarSuggestions, insertSuggestion, typedTemplateFragment } from '@/utils/varSuggest'
import { charOffsetAt, placeHoverCard, spanAtOffset } from '@/utils/varHover'
import { getCachedBankVarNames, getCachedBankVars, loadBankVarNames, onBankVarsInvalidated } from '@/utils/bankVarNames'

const props = defineProps<{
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
}>()
const emit = defineEmits<{ (e: 'update:modelValue', v: string): void }>()

const inputRef = ref<InputInstance | null>(null)
const textareaEl = computed<HTMLTextAreaElement | null>(() => inputRef.value?.textarea ?? null)

/* ---------------- 联想 ---------------- */
const suggestions = ref<string[]>([])
const activeIndex = ref(0)
const suggestEl = ref<HTMLElement | null>(null)
const suggestPos = ref({ left: 0, top: 0, width: 0 })
let functionNames: string[] = []
// 受控组件：props.modelValue 可能晚一拍，输入/选中都以本地最新文本为准。
let lastText = props.modelValue || ''
let caret = lastText.length
let selEnd = caret

/*
 * 变量名册 ----------------
 * 原先只读 props.globalNames/interfaceNames；调用方（BankOpDialog 的 SQL/Headers/Body、
 * TryRequestCard 的 Headers/raw Body）都不传这两个 prop，于是 `${` 候选里只有函数名，
 * `vars.global.*` / `vars.interface.*` 永远不出现。预载缓存也不会被读——缓存只有
 * VarInput/tplCompletionProvider 在消费。这里补自加载，一次覆盖两个调用方的同族问题。
 */
const cachedGlobalNames = ref<string[]>([])
const cachedInterfaceNames = ref<string[]>([])
const globalNameList = computed(() => [...new Set([
  ...(props.globalNames || []),
  ...cachedGlobalNames.value,
])])
const interfaceNameList = computed(() => [...new Set([
  ...(props.interfaceNames || []),
  ...cachedInterfaceNames.value,
])])

/** 同步读缓存。返回「本次 apiId 的名册是否已完整命中」（false 时补拉一次）。 */
function applyCachedRoster(): boolean {
  const pid = props.projectId
  if (!pid) return false
  const exact = getCachedBankVarNames(pid, props.apiId)
  // 既有语义：同步首屏只看 global 名单（getCachedBankVars）。
  const cachedGlobals = getCachedBankVars(pid) ?? exact?.global ?? null
  if (cachedGlobals) cachedGlobalNames.value = cachedGlobals.map((v) => v.name)
  if (exact) cachedInterfaceNames.value = exact.interface.map((v) => v.name)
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
    cachedGlobalNames.value = [...new Set([...cachedGlobalNames.value, ...set.global.map((v) => v.name)])]
    if (props.apiId !== api) return
    cachedInterfaceNames.value = [...new Set([...cachedInterfaceNames.value, ...set.interface.map((v) => v.name)])]
    // 名册晚到时候选可能已经展开过一轮：聚焦在本框时补刷一次。
    if (textareaEl.value && document.activeElement === textareaEl.value) refreshSuggestions()
  } catch {
    /* 名册拉取失败不影响输入；不写「已加载」标记，下次挂载重试 */
  }
}
ensureRoster()
watch([() => props.projectId, () => props.apiId], ([pid, api], [oldPid, oldApi]) => {
  // 与 VarInput 的清理口径逐条对齐：切上下文时旧名册必须作废，否则候选里
  // 混进上一项目/接口的变量，选中必「变量未定义」。
  // 全局名册跨接口不变 → 只有项目变了才清两份；仅接口变了只清 interface。
  if (pid !== oldPid) {
    cachedGlobalNames.value = []
    cachedInterfaceNames.value = []
  } else if (api !== oldApi) {
    cachedInterfaceNames.value = []
  }
  void ensureRoster()
})

watch(() => props.modelValue, (v) => {
  lastText = v ?? ''
})
// 文本/上下文变了，旧悬浮值不再对应当前内容；同时作废在飞请求（M-2）。
watch([() => props.modelValue, () => props.projectId, () => props.apiId], () => hideHover())

function refreshSuggestions(text = lastText) {
  const el = textareaEl.value
  caret = el ? (el.selectionStart ?? text.length) : text.length
  selEnd = el ? (el.selectionEnd ?? caret) : caret
  const typed = typedTemplateFragment(text.slice(0, caret))
  if (typed === null) {
    suggestions.value = []
    return
  }
  suggestions.value = buildVarSuggestions(typed, {
    globalNames: globalNameList.value,
    interfaceNames: interfaceNameList.value,
    functionNames,
  })
  activeIndex.value = 0
}

function closeSuggest() {
  suggestions.value = []
}

/** 浮层已 fixed 到 body：坐标只能由 textarea 的视口矩形算，宽度跟输入框对齐；
 *  下方放不下就翻到上方，再夹进视口。候选高度以实际渲染值为准（首帧用估算）。 */
function updateSuggestPos() {
  const el = textareaEl.value
  if (!el) return
  const rect = el.getBoundingClientRect()
  const vw = window.innerWidth
  const vh = window.innerHeight
  const width = Math.max(120, Math.min(rect.width, vw - 16))
  const left = Math.max(8, Math.min(rect.left, vw - width - 8))
  const h = suggestEl.value?.offsetHeight || Math.min(220, suggestions.value.length * 28 + 8)
  let top = rect.bottom + 4
  if (top + h > vh - 8 && rect.top - h - 4 >= 8) top = rect.top - h - 4
  top = Math.max(8, Math.min(top, vh - h - 8))
  suggestPos.value = { left, top, width }
}

// 候选集合变化（首次展开 / 继续输入过滤 / 名册晚到）都要重定位。
watch(suggestions, () => {
  if (suggestions.value.length) nextTick(updateSuggestPos)
})

function onInput(v: string) {
  const nextVal = v ?? ''
  const el = textareaEl.value
  const pos = el ? (el.selectionStart ?? nextVal.length) : nextVal.length
  const closed = autoCloseTemplateBrace(lastText, nextVal, pos)
  if (closed) {
    lastText = closed.text
    emit('update:modelValue', closed.text)
    void nextTick(() => {
      const target = textareaEl.value
      if (!target) return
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
  if (!suggestions.value.length) return
  if (e.key === 'Enter' || e.key === 'Tab') {
    e.preventDefault()
    pick(activeIndex.value)
  } else if (e.key === 'ArrowDown') {
    e.preventDefault()
    activeIndex.value = (activeIndex.value + 1) % suggestions.value.length
  } else if (e.key === 'ArrowUp') {
    e.preventDefault()
    activeIndex.value = (activeIndex.value - 1 + suggestions.value.length) % suggestions.value.length
  } else if (e.key === 'Escape') {
    e.preventDefault()
    closeSuggest()
  } else if (e.key === 'ArrowLeft' || e.key === 'ArrowRight' || e.key === 'Home' || e.key === 'End') {
    // 光标移出候选片段后，Enter/Tab 再选中会插到错误位置（M-1）——直接收起。
    closeSuggest()
  }
}

function pick(index: number) {
  if (props.readonly) return
  const value = suggestions.value[index]
  if (!value) return
  const el = textareaEl.value
  const at = el ? (el.selectionStart ?? caret) : caret
  const end = el ? (el.selectionEnd ?? at) : selEnd
  // 候选展开后光标可能已移走：此时插入会把候选拼到无关位置（M-1）。
  if (typedTemplateFragment(lastText.slice(0, at)) === null) {
    closeSuggest()
    return
  }
  const res = insertSuggestion(lastText, at, value, end)
  lastText = res.text
  suggestions.value = []
  emit('update:modelValue', res.text)
  nextTick(() => {
    const input = textareaEl.value
    if (!input) return
    input.focus()
    input.setSelectionRange(res.caret, res.caret)
  })
}

// 函数清单是联想的一部分；晚到（首屏请求未回）时补刷新一次，但只在用户已聚焦本框时
// 展开 —— 否则带着 `${` 的历史文本会在页面加载时凭空弹一层候选。
listFunctions().then((r) => {
  functionNames = (r.data.functions || []).map((f) => f.name)
  if (textareaEl.value && document.activeElement === textareaEl.value) refreshSuggestions()
}).catch(() => {})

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
    cachedGlobalNames.value = []
    cachedInterfaceNames.value = []
    void ensureRoster()
  })
})
onBeforeUnmount(() => {
  textareaUnmounted = true
  rosterSeq += 1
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

.var-suggest {
  position: fixed;
  top: 0;
  left: 0;
  z-index: 2500;
  max-height: 220px;
  overflow: auto;
  padding: 4px;
  border: 1px solid var(--el-border-color-light);
  border-radius: 8px;
  background: var(--el-bg-color-overlay);
  box-shadow: var(--el-box-shadow-light);
}
.var-suggest-item {
  display: block;
  width: 100%;
  padding: 4px 8px;
  border: 0;
  border-radius: 6px;
  background: transparent;
  color: var(--el-text-color-regular);
  font-family: var(--el-font-family);
  font-size: 12px;
  text-align: left;
  cursor: pointer;
}
.var-suggest-item.active { background: var(--el-color-primary-light-9); color: var(--el-color-primary); }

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
