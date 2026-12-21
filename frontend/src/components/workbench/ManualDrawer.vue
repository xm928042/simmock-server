<!--
  用户手册抽屉。

  - 左侧目录（h2 / h3 两级），点击滚动到对应小节
  - 右侧渲染 markdown（marked v18），支持 anchor prop 定位
-->
<template>
  <el-drawer
    v-model="open"
    :title="t('shell.nav.manual')"
    direction="rtl"
    :size="drawerSize"
    :destroy-on-close="true"
    class="manual-drawer"
    :append-to-body="true"
  >
    <div
      ref="wrapEl"
      class="manual-wrap"
      :class="{ 'is-resizing': resizing }"
      :style="{ '--manual-nav-width': `${displayNavWidth}px` }"
    >
      <aside ref="navEl" class="manual-nav" @scroll.passive="hidePreview">
        <div class="nav-header">{{ t('workbench.manual.toc') }}</div>
        <el-input v-model="navFilter" :placeholder="t('workbench.manual.filterPlaceholder')" clearable size="small" style="margin-bottom:8px" />
        <div v-if="navFilter.trim()" class="search-results">
          <ul v-if="searchResults.length" class="nav-list">
            <li
              v-for="item in searchResults"
              :key="item.id"
              class="nav-item search-item"
              @click="scrollToAnchor(resolveAnchor(item.id), navFilter)"
            >
              <div class="search-title" v-html="item.titleHtml"></div>
              <div v-if="item.snippetHtml" class="search-snippet" v-html="item.snippetHtml"></div>
            </li>
          </ul>
          <el-empty v-else :description="t('workbench.manual.noMatch')" :image-size="60" />
        </div>
        <div v-else class="nav-groups">
          <div v-for="group in tocGroups" :key="group.key" class="nav-group">
            <div class="nav-group-label">{{ t(`workbench.manual.group.${group.key}`) }}</div>
            <ul class="nav-list">
              <li v-for="chapter in group.chapters" :key="chapter.id" class="nav-chapter">
                <div
                  :class="[
                    'nav-item',
                    'nav-row',
                    'nav-level-2',
                    {
                      'is-active': activeId === chapter.id,
                      'is-active-parent': activeId !== chapter.id && isChapterActive(chapter),
                    },
                  ]"
                  @click="onChapterClick(chapter)"
                  @mouseenter="schedulePreview(chapter, $event)"
                  @mouseleave="hidePreview"
                >
                  <button
                    v-if="chapter.children.length"
                    type="button"
                    class="nav-toggle"
                    :aria-expanded="isChapterExpanded(chapter.id)"
                    :aria-label="isChapterExpanded(chapter.id) ? t('workbench.manual.collapseChapter') : t('workbench.manual.expandChapter')"
                    @click.stop="toggleChapter(chapter.id)"
                  >
                    <svg
                      class="nav-chevron"
                      :class="{ 'is-open': isChapterExpanded(chapter.id) }"
                      viewBox="0 0 16 16"
                      width="12"
                      height="12"
                      aria-hidden="true"
                    >
                      <path d="M6 3.5 10.5 8 6 12.5" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" />
                    </svg>
                  </button>
                  <span v-else class="nav-toggle nav-toggle--ghost" aria-hidden="true"></span>
                  <span class="nav-text">{{ chapter.text }}</span>
                </div>
                <ul v-if="chapter.children.length && isChapterExpanded(chapter.id)" class="nav-list nav-sublist">
                  <li
                    v-for="child in chapter.children"
                    :key="child.id"
                    :class="['nav-item', 'nav-row', 'nav-level-3', { 'is-active': activeId === child.id }]"
                    @click="scrollToAnchor(child.id)"
                    @mouseenter="schedulePreview(child, $event)"
                    @mouseleave="hidePreview"
                  >
                    <span class="nav-text">{{ child.text }}</span>
                  </li>
                </ul>
              </li>
            </ul>
          </div>
        </div>
      </aside>
      <div
        ref="resizerEl"
        class="manual-resizer"
        :class="{ 'is-dragging': resizing }"
        role="separator"
        aria-orientation="vertical"
        :aria-label="t('workbench.manual.resizeNav')"
        :aria-valuenow="displayNavWidth"
        :aria-valuemin="MANUAL_NAV_MIN_WIDTH"
        :aria-valuemax="maxNavWidth"
        tabindex="0"
        @pointerdown="onResizerPointerDown"
        @keydown="onResizerKeyDown"
        @dblclick="resetNavWidth"
      ></div>
      <div class="manual-body" ref="bodyRef" v-loading="loading" @scroll.passive="hidePreview">
        <div
          v-if="content"
          class="markdown-body"
          v-html="rendered"
          @click="onMarkdownClick"
          @change="onMarkdownChange"
        />
        <el-empty v-else :description="t('workbench.manual.loadFailed')" />
      </div>
    </div>
  </el-drawer>
  <Teleport to="body">
    <div
      v-if="preview.visible"
      ref="previewEl"
      class="manual-nav-preview"
      :style="previewStyle"
      role="tooltip"
    >
      <div class="mnp-title">{{ preview.title }}</div>
      <div v-if="preview.text" class="mnp-text">{{ preview.text }}</div>
    </div>
  </Teleport>
</template>

<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { Marked } from 'marked'
import { ElMessage } from 'element-plus'
import { copyToClipboard } from '@/utils/clipboard'
import { isCanceledError, specificErrorText, templateErrorText } from '@/utils/errorText'
import { escapeHtmlFull } from '@/utils/highlight'
import { slugify, stripSlugMarker } from '@/utils/manualSlug'
import {
  MANUAL_NAV_DEFAULT_WIDTH,
  MANUAL_NAV_MAX_WIDTH,
  MANUAL_NAV_MIN_WIDTH,
  buildManualNavGroups,
  buildManualNavTree,
  clampManualNavWidth,
  markdownPreview,
  parentChapterIdOf,
  parseManualNavWidth,
  type ManualNavChapter,
} from '@/utils/manualNav'
import {
  EMBEDDED_FAKER_LOCALE_FALLBACKS,
  buildLiveRequestCurl,
  buildPreviewHeaderRows,
  classifyFenceLang,
  describeLiveRequest,
  detectLiveFakerLocaleMode,
  extractLiveTemplateCtxSequence,
  formatPreviewHeadersText,
  formatPreviewOutput,
  parseLiveCtxToRequest,
  type AiPromptBlock,
  type LiveTemplateBlock,
} from '@/utils/manualInteractive'

import { defaultFakerLocale } from '@/api/projects'
import { getManual, listFakerLocales, previewTemplate, type FakerLocale } from '@/api/template'
import { fakerLocaleLabel, fakerLocaleLabelOf } from '@/utils/fakerLocale'
import { useAssistantStore } from '@/stores/assistant'
import { useI18n } from 'vue-i18n'
import { useDrawerSize } from '@/composables/useDrawerSize'
import { useAssistantOverlay } from '@/composables/useAssistantOverlay'

/* 抽屉的 chrome（标题 / 目录 / 过滤框 / 两个空态）全走目录键。
 *
 * ⚠️ 两条加载失败分支是**直接喂给 marked 的 markdown 正文**（不是 el-empty），
 *    所以标题与正文分开建键、在这里拼：`#` 标题用同一个 `loadFailed`，
 *    保证「空态文案」与「错误页标题」不会一处改了另一处没改。 */
const { t, locale } = useI18n()
function errorDoc(body: string): string {
  return `# ${escapeHtmlFull(t('workbench.manual.loadFailed'))}\n\n${escapeHtmlFull(body)}`
}

const props = defineProps<{
  visible: boolean
  /** 打开后要滚动到的锚点 id（heading slug），传空字符串表示滚到顶部。 */
  anchor?: string
}>()

useAssistantOverlay(() => props.visible, 'manual')

/** 旧锚点 → 新 slug 别名（手册改标题时只改这里，不改调用方）。 */
const ANCHOR_ALIASES: Record<string, string> = {
  'ai-assist': 'ai-assist',
  'quickstart': 'quickstart',
  'workbench': 'workbench',
  'grants': 'auth',
}
function resolveAnchor(a?: string): string {
  if (!a) return ''
  return ANCHOR_ALIASES[a] ?? a
}
const emit = defineEmits<{ (e: 'update:visible', v: boolean): void }>()

const open = computed({
  get: () => props.visible,
  set: (v) => emit('update:visible', v),
})

const content = ref<string>('')
const loading = ref(false)
const bodyRef = ref<HTMLElement | null>(null)
const wrapEl = ref<HTMLElement | null>(null)
const navEl = ref<HTMLElement | null>(null)
const resizerEl = ref<HTMLElement | null>(null)
const activeId = ref<string>('')

/**
 * 宽度自适应：太窄容易把代码块横向撑爆，太宽又占屏。
 * 500 px 以下屏走 95%，其它情况给 62%。
 *
 * 改为走 useDrawerSize 唯一真源。这里原来自己写了一个
 * `computed(() => window.innerWidth < 900 ? '95%' : '62%')` —— 它**不挂
 * resize 监听**，用户拖动窗口后宽度不更新（TryRunner 的注释里记着同一个坑）。
 */
const drawerSize = useDrawerSize('62%', '95%')

/*
 * slug 实现走唯一真源 `src/utils/manualSlug.ts`：
 * 每个 heading 都强制在括号里带英文 slug，避免中文标题生成 slug 时冲突。
 * 该标记只用于锚点 id；显示时由 `stripSlugMarker` 去掉。
 */

/** 递归提取 heading 内的纯文本（用于生成 slug + toc 显示） */
function tokensToText(tokens: any[]): string {
  if (!tokens) return ''
  return tokens
    .map((t) => {
      if (t.tokens) return tokensToText(t.tokens)
      if (typeof t.text === 'string') return t.text
      if (typeof t.raw === 'string') return t.raw
      return ''
    })
    .join('')
}

// 用 marked hooks 一次性搞定：heading 加 id、目录（toc）在 walkTokens 中收集
interface TocItem {
  id: string
  text: string
  level: number
}
const toc = ref<TocItem[]>([])
const navFilter = ref('')
const tocTree = computed(() => buildManualNavTree(toc.value))
const tocGroups = computed(() => buildManualNavGroups(tocTree.value))
const assistantStore = useAssistantStore()

/* —— 章节折叠：默认全部折叠（只显示 h2 章标题），点击展开显示该章 h3 小节 —— */
const expandedChapters = ref<Record<string, boolean>>({})
function isChapterExpanded(id: string): boolean {
  return expandedChapters.value[id] === true
}
function toggleChapter(id: string) {
  hidePreview()
  expandedChapters.value = {
    ...expandedChapters.value,
    [id]: !expandedChapters.value[id],
  }
}
function isChapterActive(chapter: ManualNavChapter): boolean {
  return activeId.value === chapter.id || chapter.children.some((c) => c.id === activeId.value)
}
function onChapterClick(chapter: ManualNavChapter) {
  hidePreview()
  if (chapter.children.length && !isChapterExpanded(chapter.id)) {
    expandedChapters.value = { ...expandedChapters.value, [chapter.id]: true }
  }
  scrollToAnchor(chapter.id)
}

interface ManualSection { id: string; title: string; body: string }
const sections = computed<ManualSection[]>(() => {
  const parts = content.value.split(/^(?=#{2,3} )/m)
  return parts
    .map((p) => {
      const m = p.match(/^#{2,3} (.+?)(?:\n|$)/)
      const title = (m ? m[1] : '').trim()
      const id = slugify(title)
      const body = p.slice(m ? m[0].length : 0)
      return { id, title: stripSlugMarker(title), body }
    })
    .filter((s) => s.id)
})
const sectionById = computed(() => {
  const map = new Map<string, ManualSection>()
  for (const s of sections.value) map.set(s.id, s)
  return map
})
interface SearchHit { id: string; titleHtml: string; snippetHtml: string; titleHit: boolean }
/** 先转义再标亮：摘要是 markdown 原文，可能含 <kbd> 之类的尖括号。 */
function highlightHtml(text: string, kw: string): string {
  const raw = kw.trim()
  if (!raw) return escapeHtmlFull(text)
  const pat = escapeHtmlFull(raw).replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
  return escapeHtmlFull(text).replace(new RegExp(pat, 'gi'), (m) => `<mark>${m}</mark>`)
}
const searchResults = computed<SearchHit[]>(() => {
  const q = navFilter.value.trim()
  const kw = q.toLowerCase()
  if (!kw) return []
  const hits: SearchHit[] = []
  for (const s of sections.value) {
    if (s.title.toLowerCase().includes(kw)) {
      hits.push({ id: s.id, titleHtml: highlightHtml(s.title, q), snippetHtml: '', titleHit: true })
      continue
    }
    const searchableBody = s.body
      .replace(/<!--[\s\S]*?-->/g, ' ')
      .replace(/<\/?(?:details|summary)\b[^>]*>/gi, ' ')
    const idx = searchableBody.toLowerCase().indexOf(kw)
    if (idx !== -1) {
      const start = Math.max(0, idx - 20)
      const end = Math.min(searchableBody.length, idx + kw.length + 20)
      const raw = searchableBody.slice(start, end).replace(/\s+/g, ' ')
      const snippet = (start > 0 ? '…' : '') + raw + (end < searchableBody.length ? '…' : '')
      hits.push({ id: s.id, titleHtml: escapeHtmlFull(s.title), snippetHtml: highlightHtml(snippet, q), titleHit: false })
    }
  }
  const titled = hits.filter((h) => h.titleHit)
  const bodied = hits.filter((h) => !h.titleHit)
  return [...titled, ...bodied]
})

/* —— 目录悬停预览：完整标题 + 该节正文纯文本摘要（标题被截断、章节折叠时也能看清） —— */
interface NavPreview {
  visible: boolean
  title: string
  text: string
  top: number
  left: number
  width: number
}
const PREVIEW_DELAY_MS = 180
const preview = ref<NavPreview>({ visible: false, title: '', text: '', top: 0, left: 0, width: 320 })
const previewEl = ref<HTMLElement | null>(null)
const previewStyle = computed(() => ({
  top: `${preview.value.top}px`,
  left: `${preview.value.left}px`,
  width: `${preview.value.width}px`,
}))
let previewTimer: ReturnType<typeof setTimeout> | null = null
let previewSeq = 0

function previewTextFor(id: string): string {
  const own = sectionById.value.get(id)
  let text = own ? markdownPreview(own.body) : ''
  if (!text) {
    const chapter = tocTree.value.find((c) => c.id === id)
    const firstChild = chapter?.children[0]
    const childSection = firstChild ? sectionById.value.get(firstChild.id) : undefined
    if (childSection) text = markdownPreview(childSection.body)
  }
  return text
}

function cancelPreviewTimer() {
  if (previewTimer !== null) {
    clearTimeout(previewTimer)
    previewTimer = null
  }
}

function hidePreview() {
  cancelPreviewTimer()
  previewSeq++
  if (preview.value.visible) preview.value = { ...preview.value, visible: false }
}

function showPreview(item: { id: string; text: string }, el: HTMLElement) {
  const rect = el.getBoundingClientRect()
  const navRect = navEl.value?.getBoundingClientRect()
  const margin = 12
  const width = Math.min(320, Math.max(220, window.innerWidth - margin * 2))
  let left = (navRect ? navRect.right : rect.right) + 8
  if (left + width > window.innerWidth - margin) {
    left = Math.max(margin, window.innerWidth - width - margin)
  }
  preview.value = {
    visible: true,
    title: item.text,
    text: previewTextFor(item.id),
    top: Math.max(margin, rect.top - 4),
    left,
    width,
  }
  const seq = previewSeq
  nextTick(() => {
    if (seq !== previewSeq || !preview.value.visible) return
    const card = previewEl.value
    if (!card) return
    const maxTop = Math.max(margin, window.innerHeight - card.offsetHeight - margin)
    if (preview.value.top > maxTop) preview.value = { ...preview.value, top: maxTop }
  })
}

function schedulePreview(item: { id: string; text: string }, e: MouseEvent) {
  cancelPreviewTimer()
  previewSeq++
  if (preview.value.visible) preview.value = { ...preview.value, visible: false }
  const el = e.currentTarget as HTMLElement | null
  if (!el) return
  previewTimer = setTimeout(() => {
    previewTimer = null
    showPreview(item, el)
  }, PREVIEW_DELAY_MS)
}

/* —— 目录宽度拖拽 / 键盘调整 + 持久化 —— */
const NAV_WIDTH_STORAGE_KEY = 'simmock:manual-nav-width'
const navWidth = ref(readStoredNavWidth())
const resizing = ref(false)
let resizeStartX = 0
let resizeStartWidth = 0

function readStoredNavWidth(): number {
  try {
    return parseManualNavWidth(window.localStorage.getItem(NAV_WIDTH_STORAGE_KEY))
  } catch {
    return MANUAL_NAV_DEFAULT_WIDTH
  }
}

function persistNavWidth() {
  try {
    window.localStorage.setItem(NAV_WIDTH_STORAGE_KEY, String(navWidth.value))
  } catch {
    /* 隐私模式写不进去：本次会话仍然生效 */
  }
}

/** 容器实际宽度（ResizeObserver 跟踪）：窄屏打开时把过宽的历史偏好压回可用范围。 */
const wrapWidth = ref(0)
let wrapObserver: ResizeObserver | null = null

watch(wrapEl, (el) => {
  wrapObserver?.disconnect()
  wrapObserver = null
  if (!el) {
    wrapWidth.value = 0
    return
  }
  wrapWidth.value = el.clientWidth
  if (typeof ResizeObserver !== 'undefined') {
    wrapObserver = new ResizeObserver(() => {
      wrapWidth.value = el.clientWidth
    })
    wrapObserver.observe(el)
  }
})

/** 当前抽屉内允许的最大目录宽度：保证正文至少留下 240px。 */
const maxNavWidth = computed(() => {
  if (wrapWidth.value <= 0) return MANUAL_NAV_MAX_WIDTH
  return clampManualNavWidth(wrapWidth.value - 12 - 240)
})

/** 实际渲染宽度：持久化偏好可能来自更宽的屏幕，这里按当前容器再钳一次。 */
const displayNavWidth = computed(() => clampManualNavWidth(navWidth.value, maxNavWidth.value))

function onResizerPointerMove(e: PointerEvent) {
  if (!resizing.value) return
  navWidth.value = clampManualNavWidth(resizeStartWidth + (e.clientX - resizeStartX), maxNavWidth.value)
}

function stopNavResize() {
  if (!resizing.value) return
  resizing.value = false
  window.removeEventListener('pointermove', onResizerPointerMove)
  window.removeEventListener('pointerup', stopNavResize)
  window.removeEventListener('pointercancel', stopNavResize)
  persistNavWidth()
}

function onResizerPointerDown(e: PointerEvent) {
  if (e.pointerType === 'mouse' && e.button !== 0) return
  e.preventDefault()
  hidePreview()
  resizing.value = true
  resizeStartX = e.clientX
  resizeStartWidth = displayNavWidth.value
  try {
    resizerEl.value?.setPointerCapture(e.pointerId)
  } catch {
    /* 旧内核不支持 pointer capture：退回 window 监听，行为一致 */
  }
  window.addEventListener('pointermove', onResizerPointerMove)
  window.addEventListener('pointerup', stopNavResize)
  window.addEventListener('pointercancel', stopNavResize)
}

function onResizerKeyDown(e: KeyboardEvent) {
  const step = e.shiftKey ? 32 : 16
  let next: number
  if (e.key === 'ArrowLeft') next = displayNavWidth.value - step
  else if (e.key === 'ArrowRight') next = displayNavWidth.value + step
  else if (e.key === 'Home') next = MANUAL_NAV_MIN_WIDTH
  else if (e.key === 'End') next = maxNavWidth.value
  else return
  e.preventDefault()
  navWidth.value = clampManualNavWidth(next, maxNavWidth.value)
  persistNavWidth()
}

function resetNavWidth() {
  navWidth.value = MANUAL_NAV_DEFAULT_WIDTH
  persistNavWidth()
}

/* —— 交互式代码块（live-template / ai-prompt）状态与控制器 —— */
interface LivePreviewMeta {
  mode: string
  contentType: string | null
  responseHeaders: Record<string, string> | null
  fakerLocale: string
  localeUnapplied: boolean
}

const fakerLocales = ref<FakerLocale[]>([...EMBEDDED_FAKER_LOCALE_FALLBACKS])
let fakerLocalesLoaded = false

async function ensureFakerLocalesLoaded() {
  if (fakerLocalesLoaded) return
  fakerLocalesLoaded = true
  try {
    const res = await listFakerLocales()
    const list = res.data?.locales
    if (Array.isArray(list) && list.length > 0) {
      fakerLocales.value = list
      syncLiveLocaleSelectLabels()
    }
  } catch {
    fakerLocalesLoaded = false
    /* 网络异常保留 12 语种内置兜底表，不阻断手册浏览与试跑 */
  }
}

function activeLocaleForBlock(blockId: string): string {
  const block = liveBlocks.get(blockId)
  if (block?.fakerLocaleMode === 'zh_CN_only') return 'zh_CN'
  return liveBlockLocales.get(blockId) || defaultFakerLocale()
}

function displayLocaleText(code: string): string {
  const label = fakerLocaleLabelOf(fakerLocales.value, code)
  return label ? `${label} · ${code}` : code
}

function syncLiveLocaleSelectLabels() {
  const root = bodyRef.value
  if (!root) return
  root.querySelectorAll<HTMLSelectElement>('select[data-manual-action="change-live-locale"]').forEach((sel) => {
    for (const opt of Array.from(sel.options)) {
      opt.textContent = displayLocaleText(opt.value)
    }
  })
}

const liveBlocks = new Map<string, LiveTemplateBlock>()
const promptBlocks = new Map<string, AiPromptBlock>()
const liveOutputs = new Map<string, string>()
const livePreviewMeta = new Map<string, LivePreviewMeta>()
const livePreviewTab = new Map<string, 'body' | 'headers'>()
const liveBlockLocales = new Map<string, string>()
const liveCtxOpen = new Map<string, boolean>()
const liveCtxTab = new Map<string, 'params' | 'curl'>()
const liveControllers = new Map<string, AbortController>()
const liveRunSeq = new Map<string, number>()
let parsedLiveCtxSeq: Array<string | null> = []
let parsedLiveIdx = 0
let parsedPromptIdx = 0

function cancelAllLivePreviews() {
  for (const controller of liveControllers.values()) {
    controller.abort()
  }
  liveControllers.clear()
  liveRunSeq.clear()
  liveOutputs.clear()
  livePreviewMeta.clear()
  livePreviewTab.clear()
  liveBlockLocales.clear()
  liveCtxOpen.clear()
  liveCtxTab.clear()
}

const manualMarked = new Marked({
  hooks: {
    preprocess(md: string) {
      toc.value = []
      liveBlocks.clear()
      promptBlocks.clear()
      liveOutputs.clear()
      parsedLiveCtxSeq = extractLiveTemplateCtxSequence(md)
      parsedLiveIdx = 0
      parsedPromptIdx = 0
      return md
    },
  },
  walkTokens(token: any) {
    if (token.type === 'heading' && (token.depth === 2 || token.depth === 3)) {
      const text = tokensToText(token.tokens || [])
      const id = slugify(text)
      toc.value.push({ id, text: stripSlugMarker(text), level: token.depth })
    }
  },
  renderer: {
    heading(this: any, { tokens, depth }: any) {
      const inner = this.parser.parseInline(tokens)
      const id = slugify(tokensToText(tokens))
      return `<h${depth} id="${id}">${stripSlugMarker(inner)}</h${depth}>`
    },
    code({ text, lang }: { text: string; lang?: string }) {
      const kind = classifyFenceLang(lang)
      const escapedCode = escapeHtmlFull(text)
      if (kind === 'live-template') {
        const id = `live-${parsedLiveIdx}`
        const ctxJson = parsedLiveCtxSeq[parsedLiveIdx] ?? null
        parsedLiveIdx += 1
        const { request, error } = parseLiveCtxToRequest(ctxJson)
        const fakerLocaleMode = detectLiveFakerLocaleMode(text)
        liveBlocks.set(id, {
          id,
          code: text,
          lang: (lang ?? 'json').trim(),
          ctxJson,
          requestCtx: request,
          ctxError: error,
          fakerLocaleMode,
        })
        const ctxBtnLabel = ctxJson
          ? t('workbench.manual.inspectRequest')
          : t('workbench.manual.inspectDefaultRequest')
        const ctxToggleBtn = [
          `<button type="button" class="manual-card-ctx-btn" data-manual-action="toggle-live-ctx" data-block-id="${id}" aria-expanded="false">`,
          `${escapeHtmlFull(ctxBtnLabel)} ▾`,
          '</button>',
        ].join('')
        let localeControl = ''
        if (fakerLocaleMode === 'multi') {
          const activeLoc = defaultFakerLocale()
          const optionsHtml = fakerLocales.value
            .map((it) => {
              const label = fakerLocaleLabel(it)
              const optText = label ? `${label} · ${it.code}` : it.code
              const selected = it.code === activeLoc ? ' selected' : ''
              return `<option value="${escapeHtmlFull(it.code)}"${selected}>${escapeHtmlFull(optText)}</option>`
            })
            .join('')
          localeControl = [
            `<select class="manual-locale-select" data-manual-action="change-live-locale" data-block-id="${id}" aria-label="${escapeHtmlFull(t('workbench.manual.localeSelectLabel'))}">`,
            optionsHtml,
            '</select>',
          ].join('')
        } else if (fakerLocaleMode === 'zh_CN_only') {
          localeControl = `<span class="manual-locale-pill manual-locale-pill--locked" title="${escapeHtmlFull(t('workbench.manual.localeZhCnOnlyTitle'))}">${escapeHtmlFull(t('workbench.manual.localeZhCnOnly'))}</span>`
        }
        return [
          `<div class="manual-card manual-card--live" data-block-id="${id}">`,
          '<div class="manual-card-head">',
          `<div class="manual-card-meta"><span class="manual-card-badge manual-card-badge--live">${escapeHtmlFull(t('workbench.manual.liveBadge'))}</span>${ctxToggleBtn}${localeControl}</div>`,
          '<div class="manual-card-actions">',
          `<button type="button" class="manual-card-btn" data-manual-action="copy-live" data-block-id="${id}">${escapeHtmlFull(t('workbench.manual.copyCode'))}</button>`,
          `<button type="button" class="manual-card-btn manual-card-btn--primary" data-manual-action="run-live" data-block-id="${id}">${escapeHtmlFull(t('workbench.manual.runPreview'))}</button>`,
          '</div>',
          '</div>',
          `<div class="manual-ctx-panel" data-ctx-panel="${id}" hidden></div>`,
          `<pre class="manual-card-code"><code class="language-json">${escapedCode}</code></pre>`,
          `<div class="manual-live-slot" data-live-slot="${id}" hidden></div>`,
          '</div>',
        ].join('')
      }
      if (kind === 'ai-prompt') {
        const id = `prompt-${parsedPromptIdx}`
        parsedPromptIdx += 1
        promptBlocks.set(id, { id, prompt: text.trim() })
        return [
          `<div class="manual-card manual-card--prompt" data-block-id="${id}">`,
          '<div class="manual-card-head">',
          `<div class="manual-card-meta"><span class="manual-card-badge manual-card-badge--prompt">${escapeHtmlFull(t('workbench.manual.promptBadge'))}</span></div>`,
          '<div class="manual-card-actions">',
          `<button type="button" class="manual-card-btn" data-manual-action="copy-prompt" data-block-id="${id}">${escapeHtmlFull(t('workbench.manual.copyPrompt'))}</button>`,
          `<button type="button" class="manual-card-btn manual-card-btn--primary" data-manual-action="send-prompt" data-block-id="${id}">${escapeHtmlFull(t('workbench.manual.sendToAi'))}</button>`,
          '</div>',
          '</div>',
          `<pre class="manual-card-code manual-card-code--prompt"><code>${escapedCode}</code></pre>`,
          '</div>',
        ].join('')
      }
      const primaryLang = (lang ?? '').trim().split(/\s+/)[0] ?? ''
      const langAttr = primaryLang ? ` class="language-${escapeHtmlFull(primaryLang)}"` : ''
      return `<pre><code${langAttr}>${escapedCode}</code></pre>\n`
    },
  },
})

function findLiveSlot(blockId: string): HTMLElement | null {
  return bodyRef.value?.querySelector<HTMLElement>(
    `.manual-live-slot[data-live-slot="${CSS.escape(blockId)}"]`,
  ) ?? null
}

function findCtxPanel(blockId: string): HTMLElement | null {
  return bodyRef.value?.querySelector<HTMLElement>(
    `.manual-ctx-panel[data-ctx-panel="${CSS.escape(blockId)}"]`,
  ) ?? null
}

function findCtxToggleBtn(blockId: string): HTMLButtonElement | null {
  return bodyRef.value?.querySelector<HTMLButtonElement>(
    `button[data-manual-action="toggle-live-ctx"][data-block-id="${CSS.escape(blockId)}"]`,
  ) ?? null
}

function findRunButton(blockId: string): HTMLButtonElement | null {
  return bodyRef.value?.querySelector<HTMLButtonElement>(
    `button[data-manual-action="run-live"][data-block-id="${CSS.escape(blockId)}"]`,
  ) ?? null
}

function makeActionButton(label: string, action: string, blockId: string, extra?: Record<string, string>): HTMLButtonElement {
  const btn = document.createElement('button')
  btn.type = 'button'
  btn.className = 'manual-card-btn'
  btn.dataset.manualAction = action
  btn.dataset.blockId = blockId
  if (extra) {
    for (const [k, v] of Object.entries(extra)) {
      btn.dataset[k] = v
    }
  }
  btn.textContent = label
  return btn
}

function makeTabButton(label: string, active: boolean, action: string, blockId: string, tab: string): HTMLButtonElement {
  const btn = document.createElement('button')
  btn.type = 'button'
  btn.className = active ? 'manual-seg-btn is-active' : 'manual-seg-btn'
  btn.dataset.manualAction = action
  btn.dataset.blockId = blockId
  btn.dataset.tab = tab
  btn.setAttribute('aria-pressed', active ? 'true' : 'false')
  btn.textContent = label
  return btn
}

function appendKvRow(table: HTMLElement, key: string, value: string, isMonoValue = true) {
  const row = document.createElement('div')
  row.className = 'manual-kv-row'
  const kEl = document.createElement('span')
  kEl.className = 'manual-kv-key'
  kEl.textContent = key
  const vEl = document.createElement('span')
  vEl.className = isMonoValue ? 'manual-kv-val is-mono' : 'manual-kv-val'
  vEl.textContent = value
  row.append(kEl, vEl)
  table.append(row)
}

function syncCtxToggleButton(blockId: string) {
  const block = liveBlocks.get(blockId)
  const btn = findCtxToggleBtn(blockId)
  if (!block || !btn) return
  const opened = liveCtxOpen.get(blockId) === true
  btn.setAttribute('aria-expanded', opened ? 'true' : 'false')
  if (opened) {
    btn.textContent = `${t('workbench.manual.hideRequest')} ▴`
  } else {
    const label = block.ctxJson
      ? t('workbench.manual.inspectRequest')
      : t('workbench.manual.inspectDefaultRequest')
    btn.textContent = `${label} ▾`
  }
}

function renderLiveCtxPanel(blockId: string) {
  const block = liveBlocks.get(blockId)
  const panel = findCtxPanel(blockId)
  if (!block || !panel) return
  syncCtxToggleButton(blockId)
  if (liveCtxOpen.get(blockId) !== true) {
    panel.replaceChildren()
    panel.hidden = true
    return
  }

  panel.replaceChildren()
  if (block.ctxError) {
    const errEl = document.createElement('div')
    errEl.className = 'manual-ctx-note is-error'
    errEl.textContent = t('workbench.manual.invalidLiveCtx')
    panel.append(errEl)
    panel.hidden = false
    return
  }

  const activeTab = liveCtxTab.get(blockId) ?? 'params'
  const bar = document.createElement('div')
  bar.className = 'manual-live-bar'
  const tabs = document.createElement('div')
  tabs.className = 'manual-seg-tabs'
  tabs.append(
    makeTabButton(t('workbench.manual.ctxTabParams'), activeTab === 'params', 'switch-ctx-tab', blockId, 'params'),
    makeTabButton(t('workbench.manual.ctxTabCurl'), activeTab === 'curl', 'switch-ctx-tab', blockId, 'curl'),
  )
  const actions = document.createElement('div')
  actions.className = 'manual-card-actions'
  if (activeTab === 'curl') {
    actions.append(makeActionButton(t('workbench.manual.copyCurl'), 'copy-live-curl', blockId))
  }
  bar.append(tabs, actions)
  panel.append(bar)

  if (activeTab === 'curl') {
    const pre = document.createElement('pre')
    pre.className = 'manual-ctx-pre'
    const code = document.createElement('code')
    code.textContent = buildLiveRequestCurl(block.requestCtx, window.location.origin)
    pre.append(code)
    const hint = document.createElement('div')
    hint.className = 'manual-ctx-note'
    hint.textContent = t('workbench.manual.ctxCurlHint')
    panel.append(pre, hint)
    panel.hidden = false
    return
  }

  const desc = describeLiveRequest(block.requestCtx)
  const table = document.createElement('div')
  table.className = 'manual-kv-table'
  appendKvRow(table, t('workbench.manual.ctxMethodPath'), `${desc.method} ${desc.path}`)
  if (desc.protocol) {
    appendKvRow(table, t('workbench.manual.ctxProtocol'), desc.protocol)
  }
  if (block.fakerLocaleMode !== 'none') {
    appendKvRow(table, t('workbench.manual.ctxLocale'), displayLocaleText(activeLocaleForBlock(blockId)), false)
  }
  if (Object.keys(desc.query).length > 0) {
    appendKvRow(table, t('workbench.manual.ctxQuery'), JSON.stringify(desc.query))
  }
  if (Object.keys(desc.headers).length > 0) {
    appendKvRow(table, t('workbench.manual.ctxHeaders'), JSON.stringify(desc.headers))
  }
  if (Object.keys(desc.pathParams).length > 0) {
    appendKvRow(table, t('workbench.manual.ctxPathParams'), JSON.stringify(desc.pathParams))
  }
  panel.append(table)

  if (desc.bodyPretty) {
    const bodyLabel = document.createElement('div')
    bodyLabel.className = 'manual-ctx-subtitle'
    bodyLabel.textContent = t('workbench.manual.ctxBody')
    const pre = document.createElement('pre')
    pre.className = 'manual-ctx-pre'
    const code = document.createElement('code')
    code.textContent = desc.bodyPretty
    pre.append(code)
    panel.append(bodyLabel, pre)
  } else if (!desc.hasCustomInput) {
    const emptyNote = document.createElement('div')
    emptyNote.className = 'manual-ctx-note'
    emptyNote.textContent = t('workbench.manual.ctxEmptyBody')
    panel.append(emptyNote)
  }
  panel.hidden = false
}

function renderLiveOutputIntoSlot(slot: HTMLElement, blockId: string, outputText: string) {
  slot.replaceChildren()
  const block = liveBlocks.get(blockId)
  const usesDynamicFaker = block?.fakerLocaleMode !== 'none'
  const meta = livePreviewMeta.get(blockId)
  const activeTab = livePreviewTab.get(blockId) ?? 'body'
  const bar = document.createElement('div')
  bar.className = 'manual-live-bar'

  const left = document.createElement('div')
  left.className = 'manual-live-left'

  const tabs = document.createElement('div')
  tabs.className = 'manual-seg-tabs'
  tabs.append(
    makeTabButton(t('workbench.manual.previewTabBody'), activeTab === 'body', 'switch-live-tab', blockId, 'body'),
    makeTabButton(t('workbench.manual.previewTabHeaders'), activeTab === 'headers', 'switch-live-tab', blockId, 'headers'),
  )
  left.append(tabs)

  if (usesDynamicFaker && meta?.fakerLocale) {
    const pill = document.createElement('span')
    pill.className = 'manual-locale-pill'
    pill.textContent = displayLocaleText(meta.fakerLocale)
    left.append(pill)
  }

  const actions = document.createElement('div')
  actions.className = 'manual-card-actions'
  actions.append(
    makeActionButton(t('workbench.manual.copyOutput'), 'copy-live-output', blockId),
    makeActionButton(t('workbench.manual.collapsePreview'), 'collapse-live', blockId),
  )

  bar.append(left, actions)
  slot.append(bar)

  if (usesDynamicFaker && meta?.localeUnapplied) {
    const warn = document.createElement('div')
    warn.className = 'manual-ctx-note is-warn'
    warn.textContent = t('workbench.manual.previewLocaleUnapplied')
    slot.append(warn)
  }

  if (activeTab === 'headers') {
    const summary = buildPreviewHeaderRows({
      mode: meta?.mode,
      contentType: meta?.contentType,
      responseHeaders: meta?.responseHeaders,
      fakerLocale: usesDynamicFaker ? meta?.fakerLocale : null,
      fakerLocaleLabel: (usesDynamicFaker && meta?.fakerLocale)
        ? fakerLocaleLabelOf(fakerLocales.value, meta.fakerLocale)
        : null,
    })
    const table = document.createElement('div')
    table.className = 'manual-kv-table manual-kv-table--headers'
    for (const h of summary.headers) {
      appendKvRow(table, h.name, h.value)
    }
    for (const row of summary.metaRows) {
      const label = row.key === 'locale'
        ? t('workbench.manual.previewMetaLocale')
        : t('workbench.manual.previewMetaMode')
      appendKvRow(table, label, row.value, row.key === 'mode')
    }
    const note = document.createElement('div')
    note.className = 'manual-ctx-note'
    note.textContent = t('workbench.manual.previewHeadersNote')
    slot.append(table, note)
    slot.hidden = false
    return
  }

  const pre = document.createElement('pre')
  pre.className = 'manual-live-output'
  const codeEl = document.createElement('code')
  codeEl.textContent = outputText
  pre.append(codeEl)

  slot.append(pre)
  slot.hidden = false
}

function renderLiveErrorIntoSlot(slot: HTMLElement, blockId: string, message: string, localeCode?: string) {
  slot.replaceChildren()
  const box = document.createElement('div')
  box.className = 'manual-live-error'

  const msgWrap = document.createElement('div')
  msgWrap.className = 'manual-live-error-wrap'
  const msgSpan = document.createElement('span')
  msgSpan.className = 'manual-live-error-text'
  msgSpan.textContent = message
  msgWrap.append(msgSpan)
  if (localeCode) {
    const pill = document.createElement('span')
    pill.className = 'manual-locale-pill'
    pill.textContent = displayLocaleText(localeCode)
    msgWrap.append(pill)
  }

  const actions = document.createElement('div')
  actions.className = 'manual-card-actions'
  actions.append(
    makeActionButton(t('workbench.manual.retryPreview'), 'run-live', blockId),
    makeActionButton(t('workbench.manual.collapsePreview'), 'collapse-live', blockId),
  )

  box.append(msgWrap, actions)
  slot.append(box)
  slot.hidden = false
}

async function handleCopyText(text: string) {
  try {
    await copyToClipboard(text)
    ElMessage.success(t('workbench.manual.copied'))
  } catch {
    ElMessage.error(t('workbench.manual.copyFailed'))
  }
}

async function runLiveBlockPreview(blockId: string) {
  const block = liveBlocks.get(blockId)
  const slot = findLiveSlot(blockId)
  if (!block || !slot) return

  if (block.ctxError) {
    renderLiveErrorIntoSlot(slot, blockId, t('workbench.manual.invalidLiveCtx'))
    return
  }

  liveControllers.get(blockId)?.abort()
  const controller = new AbortController()
  liveControllers.set(blockId, controller)
  const seq = (liveRunSeq.get(blockId) ?? 0) + 1
  liveRunSeq.set(blockId, seq)

  const runBtn = findRunButton(blockId)
  const hadPrevious = liveOutputs.has(blockId)
  if (runBtn) {
    runBtn.disabled = true
    runBtn.textContent = t('workbench.manual.runningPreview')
  }

  const activeLocale = activeLocaleForBlock(blockId)
  let succeeded = false
  try {
    // 只读试跑：绝不传入 project_id / api_id，避免暴露真实环境/持久敏感变量
    const res = await previewTemplate(
      {
        template: block.code,
        mode: 'auto',
        request: block.requestCtx,
        faker_locale: activeLocale,
      },
      { signal: controller.signal },
    )
    if (liveRunSeq.get(blockId) !== seq) return
    const data = res.data
    const reportedLocale = typeof data.faker_locale === 'string' && data.faker_locale.trim()
      ? data.faker_locale.trim()
      : null
    const effectiveLocale = reportedLocale || 'zh_CN'
    if (data.ok) {
      const formatted = formatPreviewOutput(data.output ?? '', data.mode)
      liveOutputs.set(blockId, formatted)
      livePreviewMeta.set(blockId, {
        mode: data.mode || 'json',
        contentType: data.content_type ?? null,
        responseHeaders: data.response_headers ?? null,
        fakerLocale: effectiveLocale,
        localeUnapplied: block.fakerLocaleMode !== 'none' && !reportedLocale && activeLocale !== 'zh_CN',
      })
      if (!livePreviewTab.has(blockId)) {
        livePreviewTab.set(blockId, 'body')
      }
      renderLiveOutputIntoSlot(slot, blockId, formatted)
      succeeded = true
    } else {
      const detail = templateErrorText(data.error) || t('workbench.manual.previewFailed')
      renderLiveErrorIntoSlot(
        slot,
        blockId,
        detail,
        block.fakerLocaleMode === 'none' ? undefined : (reportedLocale || activeLocale),
      )
    }
  } catch (err) {
    if (liveRunSeq.get(blockId) !== seq || isCanceledError(err)) return
    const detail = specificErrorText(err) || t('workbench.manual.unknownError')
    renderLiveErrorIntoSlot(
      slot,
      blockId,
      `${t('workbench.manual.previewFailed')}: ${detail}`,
      block.fakerLocaleMode === 'none' ? undefined : activeLocale,
    )
  } finally {
    if (liveControllers.get(blockId) === controller) {
      liveControllers.delete(blockId)
    }
    if (runBtn && liveRunSeq.get(blockId) === seq) {
      runBtn.disabled = false
      runBtn.textContent = (succeeded || hadPrevious)
        ? t('workbench.manual.randomizeAgain')
        : t('workbench.manual.runPreview')
    }
  }
}

function onMarkdownChange(e: Event) {
  const target = e.target as HTMLSelectElement | null
  if (!target || target.dataset.manualAction !== 'change-live-locale') return
  const blockId = target.dataset.blockId ?? ''
  if (!blockId) return
  liveBlockLocales.set(blockId, target.value)
  if (liveCtxOpen.get(blockId) === true) {
    renderLiveCtxPanel(blockId)
  }
  const slot = findLiveSlot(blockId)
  if (slot && !slot.hidden) {
    void runLiveBlockPreview(blockId)
  }
}

function onMarkdownClick(e: MouseEvent) {
  const target = e.target as HTMLElement | null
  const btn = target?.closest<HTMLButtonElement>('button[data-manual-action]')
  if (!btn) return
  const action = btn.dataset.manualAction
  const blockId = btn.dataset.blockId ?? ''
  if (!action || !blockId) return

  if (action === 'toggle-live-ctx') {
    liveCtxOpen.set(blockId, liveCtxOpen.get(blockId) !== true)
    renderLiveCtxPanel(blockId)
    return
  }
  if (action === 'switch-ctx-tab') {
    const tab = btn.dataset.tab === 'curl' ? 'curl' : 'params'
    liveCtxTab.set(blockId, tab)
    renderLiveCtxPanel(blockId)
    return
  }
  if (action === 'copy-live-curl') {
    const block = liveBlocks.get(blockId)
    if (block) void handleCopyText(buildLiveRequestCurl(block.requestCtx, window.location.origin))
    return
  }
  if (action === 'switch-live-tab') {
    const tab = btn.dataset.tab === 'headers' ? 'headers' : 'body'
    livePreviewTab.set(blockId, tab)
    const slot = findLiveSlot(blockId)
    const out = liveOutputs.get(blockId)
    if (slot && out != null) {
      renderLiveOutputIntoSlot(slot, blockId, out)
    }
    return
  }
  if (action === 'copy-live') {
    const block = liveBlocks.get(blockId)
    if (block) void handleCopyText(block.code)
    return
  }
  if (action === 'copy-live-output') {
    if (livePreviewTab.get(blockId) === 'headers') {
      const block = liveBlocks.get(blockId)
      const usesDynamicFaker = block?.fakerLocaleMode !== 'none'
      const meta = livePreviewMeta.get(blockId)
      void handleCopyText(formatPreviewHeadersText({
        mode: meta?.mode,
        contentType: meta?.contentType,
        responseHeaders: meta?.responseHeaders,
        fakerLocale: usesDynamicFaker ? meta?.fakerLocale : null,
        fakerLocaleLabel: (usesDynamicFaker && meta?.fakerLocale)
          ? fakerLocaleLabelOf(fakerLocales.value, meta.fakerLocale)
          : null,
      }))
      return
    }
    const out = liveOutputs.get(blockId)
    if (out != null) void handleCopyText(out)
    return
  }
  if (action === 'collapse-live') {
    liveControllers.get(blockId)?.abort()
    liveControllers.delete(blockId)
    const slot = findLiveSlot(blockId)
    if (slot) {
      slot.replaceChildren()
      slot.hidden = true
    }
    return
  }
  if (action === 'run-live') {
    void runLiveBlockPreview(blockId)
    return
  }
  if (action === 'copy-prompt') {
    const block = promptBlocks.get(blockId)
    if (block) void handleCopyText(block.prompt)
    return
  }
  if (action === 'send-prompt') {
    const block = promptBlocks.get(blockId)
    if (block) void assistantStore.openAssistantWithDraft(block.prompt)
  }
}

/**
 * ⚠️ 表格包一层横向滚动容器。
 *
 * 英文手册的 Faker 表宽 640px，而 `.manual-body` 在 1024/768 只有 411/506px，
 * 父级又是 `overflow-x: hidden` —— 右侧几列被**直接裁掉**、且无法滚动。
 * 中文表窄，之前的四档实测全为 0 溢出，所以一直没暴露。
 *
 * 用字符串包裹而不是改 marked renderer：`table` 的默认渲染要递归调用 parser，
 * 自己写一份等于把 marked 的表格实现抄下来。marked 输出的 `<table>` 是字面量
 * 标签，代码块里的同名文本会被转义成 `&lt;table&gt;`，不会误伤。
 */
const rendered = computed(() => {
  void locale.value
  if (!content.value) return ''
  // `async: false` 让 marked 同步返回 string（默认签名是 `string | Promise<string>`）
  const html = manualMarked.parse(content.value, { async: false }) as string
  return html
    .replaceAll('<table>', '<div class="table-scroll"><table>')
    .replaceAll('</table>', '</table></div>')
})

function expandAncestorDetails(el: Element | null) {
  let cur: Element | null = el?.parentElement ?? null
  while (cur) {
    if (cur.tagName === 'DETAILS') {
      ;(cur as HTMLDetailsElement).open = true
    }
    cur = cur.parentElement
  }
}

function openMatchingDetailsInSection(heading: HTMLElement, keyword?: string): HTMLDetailsElement | null {
  expandAncestorDetails(heading)
  const kw = (keyword ?? '').trim().toLowerCase()
  if (!kw) return null

  const candidates: HTMLDetailsElement[] = []
  let el: Element | null = heading.nextElementSibling
  while (el && el.tagName !== 'H2' && el.tagName !== 'H3') {
    if (el.tagName === 'DETAILS') candidates.push(el as HTMLDetailsElement)
    el.querySelectorAll('details').forEach((d) => candidates.push(d as HTMLDetailsElement))
    el = el.nextElementSibling
  }

  let firstMatched: HTMLDetailsElement | null = null
  for (const details of candidates) {
    if (details.textContent?.toLowerCase().includes(kw)) {
      details.open = true
      if (!firstMatched) firstMatched = details
    }
  }
  return firstMatched
}

function getScrollContainer(): HTMLElement | null {
  // 实际滚动容器就是 manual-body（el-drawer__body 虽然 overflow:auto 但不可写）
  return bodyRef.value
}

async function scrollToAnchor(anchor?: string, highlightKeyword?: string) {
  hidePreview()
  // 目标在折叠章节内时先展开，否则滚到了子节但目录里只看得到折叠的章
  const parentId = anchor ? parentChapterIdOf(tocTree.value, anchor) : ''
  if (parentId && !isChapterExpanded(parentId)) {
    expandedChapters.value = { ...expandedChapters.value, [parentId]: true }
  }
  // 先设 activeId，让左侧目录立刻高亮
  activeId.value = anchor || ''
  await nextTick()
  await new Promise(r => setTimeout(r, 150))
  // 老内核不支持 behavior:'smooth'（Chrome 61- 才支持 options 形式）：
  // 探测失败则退化为瞬时滚动，功能不受影响。
  const smooth = CSS.supports('scroll-behavior', 'smooth')
  const behavior = smooth ? 'smooth' : 'auto'
  const container = getScrollContainer()
  if (!anchor) {
    container?.scrollTo({ top: 0, behavior })
    return
  }
  const target = container?.querySelector<HTMLElement>('#' + CSS.escape(anchor))
  if (target) {
    const matchedDetails = openMatchingDetailsInSection(target, highlightKeyword)
    await nextTick()
    if (matchedDetails) {
      matchedDetails.classList.add('is-search-focus')
      setTimeout(() => matchedDetails.classList.remove('is-search-focus'), 1600)
      matchedDetails.scrollIntoView({ behavior, block: 'center' })
    } else {
      target.scrollIntoView({ behavior, block: 'start' })
    }
  }
}

watch(locale, () => {
  hidePreview()
  cancelAllLivePreviews()
  expandedChapters.value = {}
  content.value = ''
})

watch(
  () => props.visible,
  async (v) => {
    if (!v) {
      activeId.value = ''
      if (_bindScrollTimer) {
        clearTimeout(_bindScrollTimer)
        _bindScrollTimer = null
      }
      if (_boundScrollEl) {
        _boundScrollEl.removeEventListener('scroll', onScroll)
        _boundScrollEl = null
      }
      hidePreview()
      stopNavResize()
      expandedChapters.value = {}
      cancelAllLivePreviews()
      return
    }
    void ensureFakerLocalesLoaded()
    if (!content.value) {
      loading.value = true
      try {
        const lang = locale.value.toLowerCase().startsWith('en') ? 'en' : 'zh'
        const res = await getManual(lang)
        const raw = res.data
        if (raw && raw.content) {
          content.value = raw.content
        } else {
          content.value = errorDoc(t('workbench.manual.emptyBody'))
        }
      } catch (e: any) {
        const status = e?.response?.status
        // ⚠️ `e.message` 是 axios 引擎原文（英文），不能直接拼进错误页（P2-6）
        const msg = specificErrorText(e) || t('workbench.manual.unknownError')
        content.value = errorDoc(
          t('workbench.manual.requestFailed', { detail: (status ? String(status) + ' ' : '') + msg }),
        )
      } finally {
        loading.value = false
      }
    }
    await nextTick()
    await scrollToAnchor(resolveAnchor(props.anchor))
    // 内容渲染完后绑定 scroll 监听（延迟确保 el-drawer__body 就绪）
    if (_bindScrollTimer) clearTimeout(_bindScrollTimer)
    _bindScrollTimer = setTimeout(() => {
      _bindScrollTimer = null
      bindScrollEvent()
    }, 600)
  },
  { immediate: true },
)

watch(
  () => props.anchor,
  async (a) => {
    if (props.visible && content.value) await scrollToAnchor(resolveAnchor(a))
  },
)


// —— 滚动时自动同步左侧目录高亮 ——
let _bindScrollTimer: ReturnType<typeof setTimeout> | null = null
let _scrollTimer: ReturnType<typeof setTimeout> | null = null
let _boundScrollEl: HTMLElement | null = null

function onScroll() {
  if (_scrollTimer) return
  _scrollTimer = setTimeout(() => {
    _scrollTimer = null
    const container = _boundScrollEl
    if (!container || toc.value.length === 0) return
    const containerRect = container.getBoundingClientRect()
    // 用容器顶部 + 60px 偏移作为"当前可见区域顶部"
    const threshold = containerRect.top + 60
    let active = ''
    // 正序遍历，找最后一个 top <= threshold 的 heading（即当前可见区域顶部的那个）
    for (let i = 0; i < toc.value.length; i++) {
      const el = container.querySelector<HTMLElement>('#' + CSS.escape(toc.value[i].id))
      if (el) {
        const rect = el.getBoundingClientRect()
        if (rect.top <= threshold) {
          active = toc.value[i].id
        } else {
          break
        }
      }
    }
    activeId.value = active
    // 如果高亮的目录项不在视野内，左侧自动滚过去
    if (active) {
      const nav = navEl.value
      const item = nav?.querySelector<HTMLElement>('.nav-item.is-active, .nav-item.is-active-parent')
      if (nav && item) {
        const navRect = nav.getBoundingClientRect()
        const itemRect = item.getBoundingClientRect()
        if (itemRect.top < navRect.top || itemRect.bottom > navRect.bottom) {
          const behavior = CSS.supports('scroll-behavior', 'smooth') ? 'smooth' : 'auto'
          item.scrollIntoView({ behavior, block: 'nearest' })
        }
      }
    }
  }, 80)
}

function bindScrollEvent() {
  if (_boundScrollEl) return
  const container = getScrollContainer()
  if (!container) return
  _boundScrollEl = container
  container.addEventListener('scroll', onScroll, { passive: true })
}

onMounted(() => {})

onBeforeUnmount(() => {
  wrapObserver?.disconnect()
  wrapObserver = null
  cancelPreviewTimer()
  cancelAllLivePreviews()
  previewSeq++
  stopNavResize()
  window.removeEventListener('pointermove', onResizerPointerMove)
  window.removeEventListener('pointerup', stopNavResize)
  window.removeEventListener('pointercancel', stopNavResize)
  if (_bindScrollTimer) {
    clearTimeout(_bindScrollTimer)
    _bindScrollTimer = null
  }
  if (_scrollTimer) {
    clearTimeout(_scrollTimer)
    _scrollTimer = null
  }
  if (_boundScrollEl) {
    _boundScrollEl.removeEventListener('scroll', onScroll)
    _boundScrollEl = null
  }
})
</script>

<style scoped>
.manual-wrap {
  display: grid;
  grid-template-columns: var(--manual-nav-width, 160px) 12px minmax(0, 1fr);
  gap: 0;
  height: 100%;
  min-height: 0;
  min-width: 0;
  overflow: hidden;
}
.manual-wrap.is-resizing {
  cursor: col-resize;
  user-select: none;
}
.manual-nav {
  padding: 0 8px 12px 0;
  overflow-y: auto;
  overflow-x: hidden;
  min-width: 0;
  min-height: 0;
}
.manual-resizer {
  position: relative;
  min-height: 0;
  cursor: col-resize;
  touch-action: none;
  border-radius: 3px;
  outline: none;
}
.manual-resizer::before {
  content: '';
  position: absolute;
  top: 0;
  bottom: 0;
  left: 50%;
  width: 1px;
  transform: translateX(-50%);
  background: var(--mp-color-border-light);
  transition: background .15s, width .15s;
}
.manual-resizer:hover::before,
.manual-resizer:focus-visible::before,
.manual-resizer.is-dragging::before {
  width: 2px;
  background: var(--el-color-primary, #409eff);
}
.manual-resizer:focus-visible {
  background: var(--mp-color-bg-soft);
}
.manual-nav :deep(.el-input) {
  max-width: 100%;
  min-width: 0;
}
.nav-header {
  font-size: 12px;
  color: var(--mp-color-text-secondary);
  padding: 4px 6px 6px;
  letter-spacing: 0.05em;
}
.nav-groups {
  display: flex;
  flex-direction: column;
  gap: 10px;
}
.nav-group-label {
  padding: 2px 6px 4px;
  font-size: 11px;
  font-weight: 600;
  color: var(--mp-color-text-secondary);
  letter-spacing: 0.03em;
}
.nav-list {
  list-style: none;
  padding: 0;
  margin: 0;
}
.nav-item {
  cursor: pointer;
  padding: 4px 8px;
  border-radius: 4px;
  color: var(--mp-color-text-primary);
  font-size: 13px;
  line-height: 1.5;
  min-width: 0;
  transition: background .15s, color .15s;
}
.nav-row {
  display: flex;
  align-items: flex-start;
  gap: 2px;
}
.nav-text {
  flex: 1 1 auto;
  min-width: 0;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.nav-toggle {
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 16px;
  height: 19.5px;
  margin-left: -4px;
  padding: 0;
  border: none;
  border-radius: 3px;
  background: transparent;
  color: var(--mp-color-text-secondary);
  cursor: pointer;
}
.nav-toggle:hover {
  color: var(--el-color-primary);
  background: var(--mp-color-bg-soft);
}
.nav-toggle:focus-visible {
  outline: 2px solid var(--el-color-primary, #409eff);
  outline-offset: 0;
}
.nav-toggle--ghost {
  visibility: hidden;
  pointer-events: none;
}
.nav-chevron {
  transition: transform .15s;
}
.nav-chevron.is-open {
  transform: rotate(90deg);
}
.nav-item.nav-level-3 {
  padding-left: 20px;
  font-size: 12.5px;
  color: var(--mp-color-text-regular);
}
.nav-sublist {
  margin: 1px 0 2px;
}
.nav-item.is-active-parent {
  color: var(--el-color-primary);
  font-weight: 600;
}
.nav-item:hover {
  background: var(--mp-color-bg-soft);
  color: var(--el-color-primary);
}
.nav-item.is-active {
  background: var(--mp-color-primary-soft);
  background: color-mix(in srgb, var(--el-color-primary) 10%, transparent);
  color: var(--el-color-primary);
  font-weight: 600;
}
.search-item .search-title {
  font-size: 13px;
  color: var(--mp-color-text-primary);
  line-height: 1.5;
}
.search-item .search-snippet {
  font-size: 12px;
  color: var(--mp-color-text-secondary);
  line-height: 1.5;
  margin-top: 2px;
  word-break: break-all;
}
.search-item mark {
  background: #ffe58f;
  color: inherit;
  border-radius: 2px;
  padding: 0 1px;
}
.manual-body {
  padding: 0 12px 24px 6px;
  font-size: 14px;
  /* 1.75：中文长文的常用行距（1.7 在 47 字/行的旧行宽下更显密）。
     改这里要连带看 .markdown-body 的 font-size —— 两者共同决定每行字数。 */
  line-height: 1.75;
  color: var(--mp-color-text-primary);
  overflow-y: auto;
  overflow-x: hidden;
  min-width: 0;
  min-height: 0;
  max-width: 100%;
}

.markdown-body {
  margin: 0;
  padding: 0;
  min-width: 0;
  overflow-wrap: break-word;
  /*
   * ⚠️ 行长闸门：抽屉宽 62vw，1920 屏正文会到 966px
   * ≈ 69 个汉字/行，眼睛回行时找不到下一行开头。42em ≈ 42 汉字 ≈ 75ch，
   * 落在中文长文的舒适区间内；用 em 而不是 px，字号变了闸门跟着走。
   * 表格/代码块一并受闸（它们同样吃行长），不单独放行。
   * 两个单位并列：汉字视作 1em（42em = 42 字），西文按 `ch`（70ch ≈ 舒适上限）。
   * 手册有中英两份（user-manual[.en].md），只有 em 时英文会长到 80ch。
   */
  max-width: min(42em, 70ch);
}
.markdown-body :deep(> :first-child) { margin-top: 0; }
.markdown-body :deep(blockquote) {
  margin: 10px 0;
  padding: 8px 12px;
  /* 引用块 = 手册里的「提示/约定」（32 处）。原来是 #fafafa 灰底 + 极浅左边框，
     截图里看着像三个被禁用的输入框；改成带主色倾向的提示条，边框要看得见。 */
  border-left: 3px solid var(--el-color-primary-light-5, #87a7c0);
  border-left: 3px solid color-mix(in srgb, var(--el-color-primary) 35%, transparent);
  border-radius: 0 4px 4px 0;
  color: var(--mp-color-text-regular);
  background: var(--mp-color-bg-soft);
  background: color-mix(in srgb, var(--el-color-primary) 4%, transparent);
}
.markdown-body :deep(blockquote p) { margin: 4px 0; }
/* 列表：手册有 568 个条目（含 58 行嵌套）。原来的 6px/2px 让相邻条目与
   相邻段落糊成一片；条目间距要小于段距，但必须肉眼可分。 */
.markdown-body :deep(ul), .markdown-body :deep(ol) { margin: 10px 0; padding-left: 22px; }
.markdown-body :deep(li) { margin: 4px 0; }
.markdown-body :deep(li > p) { margin: 2px 0; }
.markdown-body :deep(li > ul), .markdown-body :deep(li > ol) { margin: 4px 0; }
.markdown-body :deep(li::marker) { color: var(--mp-color-text-secondary); }
.markdown-body :deep(hr) {
  margin: 28px 0;
  border: none;
  border-top: 1px solid var(--mp-color-border-light);
}

/* 标题：层级靠「字号 + 上方留白」两级信号，不靠换色。
   改前 h3 15.5px 与正文 14px 只差 1.5px、段距 6px，22 个 h2 章节之间没有分隔感；
   h4 根本没写规则，吃的是浏览器默认 14px/700 + 18.62px 双向外边距（10 处）。
   留白比例：段距 10 → h3 前 26 → h2 前 32，越大的标题离上文越远（近上远下）。 */
.markdown-body :deep(h1) {
  font-size: 24px;
  line-height: 1.35;
  margin: 0 0 14px;
  scroll-margin-top: 12px;
  text-wrap: balance;
}
.markdown-body :deep(h2) {
  font-size: 18px;
  line-height: 1.4;
  margin: 32px 0 11px;
  /* border-light(#f1f5f9) 在白底上不可见，层级分隔全靠留白 —— 换 border
     (#e2e8f0) 让 23 个章节的分隔线真的出现，但仍弱于表格边框。 */
  border-bottom: 1px solid var(--mp-color-border);
  padding-bottom: 6px;
  scroll-margin-top: 12px;
  text-wrap: balance;
}
.markdown-body :deep(h3) {
  font-size: 16px;
  line-height: 1.45;
  margin: 26px 0 8px;
  scroll-margin-top: 12px;
  text-wrap: balance;
}
.markdown-body :deep(h4) {
  font-size: 14.5px;
  line-height: 1.5;
  font-weight: 600;
  margin: 20px 0 6px;
  scroll-margin-top: 12px;
  text-wrap: balance;
}
/* 段距 10px ≈ 0.7 行：段落之间要能「闭合成一块」，但又要和条目间距（4px）区分。
   text-wrap: pretty 专治中文末行孤字 —— 实测 284 段里 74 段末行 ≤3 字、61 段 ≤1.5 字。 */
.markdown-body :deep(p)  { margin: 10px 0; text-wrap: pretty; }
.markdown-body :deep(li) { text-wrap: pretty; }
/* 表格横向滚动容器（见 rendered 的注释）：父级 overflow-x:hidden，
   只有这里能滚，窄屏下不丢列。 */
.markdown-body :deep(.table-scroll) {
  max-width: 100%;
  overflow-x: auto;
  overscroll-behavior-x: contain;
}

.markdown-body :deep(table) {
  border-collapse: collapse;
  margin: 12px 0;
  width: 100%;
  max-width: 100%;
  table-layout: auto;
}
.markdown-body :deep(th), .markdown-body :deep(td) {
  border: 1px solid var(--mp-color-border-light);
  padding: 7px 12px;
  font-size: 13px;
  /* ⚠️ 原为 `word-break: keep-all`：它按规范**禁止 CJK 换行**，把整句中文当成
     一个不可断的"词" → 该列的 min-content 被撑到 233px。768 宽下 2 张表比列宽
     多出 54–66px，整块正文横向溢出（实测 .manual-body scrollWidth 572 > client 518）。
     只改 `normal`，`overflow-wrap: break-word` 保持原样：`anywhere` 参与 min-content
     计算，会让自动列宽把 `Directory` 这类单词拆成 `Directo/ry`（768 实测）；
     `break-word` 只在整词放不下时才断，不改变列宽分配。改后 768 溢出归零。 */
  word-break: normal;
  overflow-wrap: break-word;
  line-break: auto;
  vertical-align: top;
}
/* 表头默认 text-align:center，正文左对齐 —— 44 张表里第一列标题都跟单元格错位。
   表头灰底也要比 #fafafa 再深一档，否则和斑马线一样的淡。 */
.markdown-body :deep(th) {
  background: var(--mp-color-bg-soft);
  font-weight: 600;
  text-align: left;
  white-space: normal;
}
/*
 * 斑马纹：668 行表格此前只靠 1px 边框做行跟踪，语言表
 * 10 列跨行读容易串行。偶数行给 bg-soft（与 th 同一 token，主题换色一起动）；
 * 悬停提亮一档让「这一行」在宽表里可追。
 */
.markdown-body :deep(tbody tr:nth-child(even)) {
  background: var(--mp-color-bg-soft);
  background: color-mix(in srgb, var(--mp-color-bg-soft) 55%, transparent);
}
.markdown-body :deep(tbody tr:hover) {
  background: var(--mp-color-primary-soft);
  background: color-mix(in srgb, var(--mp-color-primary-soft) 60%, transparent);
}
.markdown-body :deep(td code), .markdown-body :deep(th code) { word-break: break-all; overflow-wrap: anywhere; white-space: normal; }
.markdown-body :deep(code) {
  background: var(--mp-color-bg-soft);
  padding: 2px 4px;
  border-radius: 3px;
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12.5px;
}
.markdown-body :deep(pre) {
  background: var(--code-bg);
  color: var(--code-text);
  padding: 12px 14px;
  border-radius: 6px;
  /* pre 自身原为 14px（吃 .manual-body），里面 code 是 12.5px —— 盒子按大的算，
     行高与内边距全跟着错。统一到行内 code 的字号，与 DESIGN.md 的代码 role 一致。 */
  font-size: 12.5px;
  line-height: 1.7;
  margin: 12px 0;
  overflow: auto;
  max-width: 100%;
}
.markdown-body :deep(img) { max-width: 100%; }
.markdown-body :deep(kbd) {
  display: inline-block;
  background: var(--mp-color-bg-soft);
  border: 1px solid var(--mp-color-border);
  border-radius: 3px;
  padding: 0 0.4em;
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 0.85em;
  line-height: 1.5;
  vertical-align: baseline;
  white-space: nowrap;
}
.markdown-body :deep(pre code) {
  background: transparent;
  color: inherit;
  padding: 0;
  font-size: inherit;
  line-height: inherit;
}
/* 折叠块（高阶参数 / 异常排查细节 / 兼容性说明）按交互卡片对待。 */
.markdown-body :deep(details) {
  margin: 10px 0;
  padding: 8px 12px;
  border: 1px solid var(--mp-color-border-light);
  border-radius: 6px;
  background: var(--mp-color-bg-soft);
  background: color-mix(in srgb, var(--mp-color-bg-soft) 55%, transparent);
  transition: border-color .2s, box-shadow .2s;
}
.markdown-body :deep(details.is-search-focus) {
  border-color: var(--el-color-primary);
  box-shadow: 0 0 0 2px var(--mp-color-primary-soft);
  box-shadow: 0 0 0 2px color-mix(in srgb, var(--el-color-primary) 18%, transparent);
}
.markdown-body :deep(summary) {
  cursor: pointer;
  font-weight: 600;
  padding: 2px 0;
  color: var(--el-color-primary);
  user-select: none;
}
.markdown-body :deep(summary:hover) { text-decoration: underline; }
.markdown-body :deep(details[open] > summary) { margin-bottom: 8px; }

/* 交互式活示例 & AI 提示词卡片 */
.markdown-body :deep(.manual-card) {
  margin: 12px 0;
  border: 1px solid var(--mp-color-border-light);
  border-radius: 8px;
  overflow: hidden;
  background: var(--mp-color-bg-card);
}
.markdown-body :deep(.manual-card--prompt) {
  border-color: var(--el-color-primary);
  border-color: color-mix(in srgb, var(--el-color-primary) 32%, var(--mp-color-border-light));
}
.markdown-body :deep(.manual-card-head) {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 7px 12px;
  background: var(--mp-color-bg-soft);
  border-bottom: 1px solid var(--mp-color-border-light);
}
.markdown-body :deep(.manual-card-meta) {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
}
.markdown-body :deep(.manual-card-badge) {
  display: inline-flex;
  align-items: center;
  padding: 1px 7px;
  border-radius: 999px;
  font-size: 11px;
  font-weight: 600;
  line-height: 1.5;
}
.markdown-body :deep(.manual-card-badge--live) {
  background: var(--el-color-success-light-9, var(--mp-color-bg-soft));
  background: color-mix(in srgb, var(--el-color-success, #67c23a) 15%, transparent);
  color: var(--el-color-success, #529b2e);
}
.markdown-body :deep(.manual-card-badge--prompt) {
  background: var(--mp-color-primary-soft);
  background: color-mix(in srgb, var(--el-color-primary) 14%, transparent);
  color: var(--el-color-primary);
}
.markdown-body :deep(.manual-card-ctx) {
  font-size: 11px;
  color: var(--mp-color-text-secondary);
}
.markdown-body :deep(.manual-card-ctx-btn) {
  padding: 2px 7px;
  border: 1px solid var(--mp-color-border-light);
  border-radius: 5px;
  background: transparent;
  color: var(--mp-color-text-secondary);
  font-size: 11.5px;
  line-height: 1.4;
  cursor: pointer;
  transition: border-color .15s, color .15s, background .15s;
}
.markdown-body :deep(.manual-card-ctx-btn:hover),
.markdown-body :deep(.manual-card-ctx-btn[aria-expanded="true"]) {
  border-color: var(--el-color-primary);
  color: var(--el-color-primary);
  background: var(--mp-color-bg-card);
}
.markdown-body :deep(.manual-locale-select) {
  max-width: 170px;
  padding: 2px 6px;
  border: 1px solid var(--mp-color-border);
  border-radius: 5px;
  background: var(--mp-color-bg-card);
  color: var(--mp-color-text-primary);
  font-size: 11.5px;
  line-height: 1.4;
  cursor: pointer;
}
.markdown-body :deep(.manual-locale-select:focus-visible) {
  outline: 2px solid var(--el-color-primary);
  outline-offset: 1px;
}
.markdown-body :deep(.manual-ctx-panel) {
  border-bottom: 1px solid var(--mp-color-border-light);
  padding: 8px 12px 10px;
  background: var(--mp-color-bg-card);
}
.markdown-body :deep(.manual-seg-tabs) {
  display: inline-flex;
  align-items: center;
  padding: 2px;
  border-radius: 6px;
  background: var(--mp-color-border-light);
  gap: 2px;
}
.markdown-body :deep(.manual-seg-btn) {
  padding: 2px 8px;
  border: none;
  border-radius: 4px;
  background: transparent;
  color: var(--mp-color-text-secondary);
  font-size: 11.5px;
  line-height: 1.4;
  cursor: pointer;
  transition: background .15s, color .15s;
}
.markdown-body :deep(.manual-seg-btn:hover) {
  color: var(--mp-color-text-primary);
}
.markdown-body :deep(.manual-seg-btn.is-active) {
  background: var(--mp-color-bg-card);
  color: var(--el-color-primary);
  font-weight: 600;
}
.markdown-body :deep(.manual-live-left) {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
}
.markdown-body :deep(.manual-locale-pill) {
  display: inline-flex;
  align-items: center;
  padding: 1px 7px;
  border-radius: 999px;
  border: 1px solid var(--mp-color-border);
  background: var(--mp-color-bg-card);
  color: var(--mp-color-text-secondary);
  font-size: 11px;
  line-height: 1.5;
  white-space: nowrap;
}
.markdown-body :deep(.manual-locale-pill--locked) {
  border-style: dashed;
  cursor: help;
}
.markdown-body :deep(.manual-kv-table) {
  display: flex;
  flex-direction: column;
  gap: 4px;
  padding: 6px 8px;
  border-radius: 6px;
  border: 1px solid var(--mp-color-border-light);
  background: var(--mp-color-bg-soft);
}
.markdown-body :deep(.manual-kv-table--headers) {
  background: var(--mp-color-bg-card);
}
.markdown-body :deep(.manual-kv-row) {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  font-size: 12px;
  line-height: 1.5;
}
.markdown-body :deep(.manual-kv-key) {
  flex: 0 0 112px;
  color: var(--mp-color-text-secondary);
  font-weight: 600;
  overflow-wrap: anywhere;
}
.markdown-body :deep(.manual-kv-val) {
  flex: 1 1 160px;
  min-width: 0;
  color: var(--mp-color-text-primary);
  overflow-wrap: anywhere;
}
.markdown-body :deep(.manual-kv-val.is-mono) {
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 11.5px;
}
.markdown-body :deep(.manual-ctx-subtitle) {
  margin: 8px 0 4px;
  font-size: 11.5px;
  font-weight: 600;
  color: var(--mp-color-text-secondary);
}
.markdown-body :deep(.manual-ctx-pre) {
  margin: 4px 0 0;
  padding: 8px 10px;
  border-radius: 6px;
  max-height: 200px;
  overflow: auto;
  font-size: 12px;
  line-height: 1.55;
}
.markdown-body :deep(.manual-ctx-note) {
  margin-top: 6px;
  font-size: 11.5px;
  line-height: 1.5;
  color: var(--mp-color-text-secondary);
}
.markdown-body :deep(.manual-ctx-note.is-error) {
  margin-top: 0;
  color: var(--el-color-danger, #d93025);
}
.markdown-body :deep(.manual-ctx-note.is-warn) {
  margin: 0 0 6px;
  padding: 5px 8px;
  border-radius: 5px;
  border: 1px solid var(--el-color-warning, #e6a23c);
  border: 1px solid color-mix(in srgb, var(--el-color-warning, #e6a23c) 45%, transparent);
  background: var(--el-color-warning-light-9, var(--mp-color-bg-soft));
  background: color-mix(in srgb, var(--el-color-warning, #e6a23c) 10%, transparent);
  color: var(--el-color-warning-dark-2, #b88230);
}
.markdown-body :deep(.manual-live-error-wrap) {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
  flex: 1 1 200px;
  min-width: 0;
}
.markdown-body :deep(.manual-card-actions) {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
}
.markdown-body :deep(.manual-card-btn) {
  padding: 3px 10px;
  border: 1px solid var(--mp-color-border);
  border-radius: 5px;
  background: var(--mp-color-bg-card);
  color: var(--mp-color-text-primary);
  font-size: 12px;
  line-height: 1.4;
  cursor: pointer;
  transition: border-color .15s, color .15s, background .15s;
}
.markdown-body :deep(.manual-card-btn:hover) {
  border-color: var(--el-color-primary);
  color: var(--el-color-primary);
}
.markdown-body :deep(.manual-card-btn:disabled) {
  opacity: 0.6;
  cursor: not-allowed;
  pointer-events: none;
}
.markdown-body :deep(.manual-card-btn--primary) {
  border-color: var(--el-color-primary);
  background: var(--el-color-primary);
  color: var(--mp-color-on-primary, var(--el-color-white));
}
.markdown-body :deep(.manual-card-btn--primary:hover) {
  filter: brightness(0.94);
  color: var(--mp-color-on-primary, var(--el-color-white));
}
.markdown-body :deep(.manual-card-code) {
  margin: 0;
  border-radius: 0;
}
.markdown-body :deep(.manual-card-code--prompt) {
  white-space: pre-wrap;
  word-break: break-word;
}
.markdown-body :deep(.manual-live-slot) {
  border-top: 1px solid var(--mp-color-border-light);
  padding: 8px 12px 10px;
  background: var(--mp-color-bg-soft);
}
.markdown-body :deep(.manual-live-bar) {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  margin-bottom: 6px;
}
.markdown-body :deep(.manual-live-title) {
  font-size: 12px;
  font-weight: 600;
  color: var(--mp-color-text-secondary);
}
.markdown-body :deep(.manual-live-output) {
  margin: 0;
  padding: 10px 12px;
  border-radius: 6px;
  max-height: 260px;
  overflow: auto;
}
.markdown-body :deep(.manual-live-error) {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 8px 10px;
  border-radius: 6px;
  border: 1px solid var(--el-color-danger, #f56c6c);
  border: 1px solid color-mix(in srgb, var(--el-color-danger, #f56c6c) 40%, transparent);
  background: var(--el-color-danger-light-9, var(--mp-color-bg-soft));
  background: color-mix(in srgb, var(--el-color-danger, #f56c6c) 8%, transparent);
  color: var(--el-color-danger, #d93025);
  font-size: 12.5px;
  line-height: 1.5;
}
.markdown-body :deep(.manual-live-error-text) {
  flex: 1 1 200px;
  min-width: 0;
  overflow-wrap: anywhere;
}

/* 目录悬停预览卡：Teleport 到 body，z-index 高于手册抽屉（EP 默认 2000+）。 */
.manual-nav-preview {
  position: fixed;
  z-index: 4000;
  box-sizing: border-box;
  max-height: 60vh;
  overflow: hidden;
  padding: 10px 12px;
  border: 1px solid var(--mp-color-border-light);
  border-radius: 6px;
  background: var(--mp-color-bg-card);
  box-shadow: var(--mp-shadow-md);
  color: var(--mp-color-text-primary);
  pointer-events: none;
}
.mnp-title {
  font-size: 13px;
  font-weight: 600;
  line-height: 1.45;
  overflow-wrap: anywhere;
}
.mnp-text {
  margin-top: 6px;
  font-size: 12px;
  line-height: 1.6;
  color: var(--mp-color-text-secondary);
  display: -webkit-box;
  -webkit-line-clamp: 5;
  -webkit-box-orient: vertical;
  overflow: hidden;
  overflow-wrap: anywhere;
}
</style>

<!--
  el-drawer 由 EP Teleport 到 body，scoped 选择器匹配不到抽屉根节点；
  宽度上限必须放全局块（class 由模板上的 class="manual-drawer" 传入）。
-->
<style>
/*
 * 手册抽屉宽度上限对齐正文行长，避免大屏右侧出现大块空白：
 * 42em@14px = 588（.markdown-body 行长闸门）
 * + 160（目录）+ 12（列距）+ 12（正文右内距）+ 40（drawer body 左右内距）
 * ≈ 812，再留 28px 给滚动条/呼吸 → 840。
 * 不加上限时 62vw 在大屏上远超正文宽度：1920 屏抽屉 1190px，右侧空 390px
 * ；窄屏 95% 本身就小于 840，不受影响。
 */
.manual-drawer { max-width: 840px; }
</style>
