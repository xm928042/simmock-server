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
    <div class="manual-wrap">
      <aside class="manual-nav">
        <div class="nav-header">{{ t('workbench.manual.toc') }}</div>
        <el-input v-model="navFilter" :placeholder="t('workbench.manual.filterPlaceholder')" clearable size="small" style="margin-bottom:8px" />
        <div v-if="navFilter.trim()" class="search-results">
          <ul v-if="searchResults.length" class="nav-list">
            <li
              v-for="item in searchResults"
              :key="item.id"
              class="nav-item search-item"
              @click="scrollToAnchor(resolveAnchor(item.id))"
            >
              <div class="search-title" v-html="item.titleHtml"></div>
              <div v-if="item.snippetHtml" class="search-snippet" v-html="item.snippetHtml"></div>
            </li>
          </ul>
          <el-empty v-else :description="t('workbench.manual.noMatch')" :image-size="60" />
        </div>
        <ul v-else class="nav-list">
          <li
            v-for="item in shownToc"
            :key="item.id"
            :class="[
              'nav-item',
              `nav-level-${item.level}`,
              { 'is-active': activeId === item.id },
            ]"
            @click="scrollToAnchor(item.id)"
          >
            {{ item.text }}
          </li>
        </ul>
      </aside>
      <div class="manual-body" ref="bodyRef" v-loading="loading">
        <div v-if="content" class="markdown-body" v-html="rendered" />
        <el-empty v-else :description="t('workbench.manual.loadFailed')" />
      </div>
    </div>
  </el-drawer>
</template>

<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { Marked } from 'marked'
import { specificErrorText } from '@/utils/errorText'
import { escapeHtmlFull } from '@/utils/highlight'
import { slugify, stripSlugMarker } from '@/utils/manualSlug'

import { getManual } from '@/api/template'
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
const shownToc = computed(() => {
  const kw = navFilter.value.trim().toLowerCase()
  if (!kw) return toc.value
  return toc.value.filter((t) => t.text.toLowerCase().includes(kw))
})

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
    const idx = s.body.toLowerCase().indexOf(kw)
    if (idx !== -1) {
      const start = Math.max(0, idx - 20)
      const end = Math.min(s.body.length, idx + kw.length + 20)
      const raw = s.body.slice(start, end).replace(/\s+/g, ' ')
      const snippet = (start > 0 ? '…' : '') + raw + (end < s.body.length ? '…' : '')
      hits.push({ id: s.id, titleHtml: escapeHtmlFull(s.title), snippetHtml: highlightHtml(snippet, q), titleHit: false })
    }
  }
  const titled = hits.filter((h) => h.titleHit)
  const bodied = hits.filter((h) => !h.titleHit)
  return [...titled, ...bodied]
})

const manualMarked = new Marked({
  hooks: {
    preprocess(md: string) {
      toc.value = []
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
  },
})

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
  if (!content.value) return ''
  // `async: false` 让 marked 同步返回 string（默认签名是 `string | Promise<string>`）
  const html = manualMarked.parse(content.value, { async: false }) as string
  return html
    .replaceAll('<table>', '<div class="table-scroll"><table>')
    .replaceAll('</table>', '</table></div>')
})



function getScrollContainer(): HTMLElement | null {
  // 实际滚动容器就是 manual-body（el-drawer__body 虽然 overflow:auto 但不可写）
  return bodyRef.value
}

async function scrollToAnchor(anchor?: string) {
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
    target.scrollIntoView({ behavior, block: 'start' })
  }
}

watch(locale, () => {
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
      return
    }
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
      const nav = document.querySelector('.manual-nav')
      const item = nav?.querySelector<HTMLElement>('.nav-item.is-active')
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
  grid-template-columns: 160px minmax(0, 1fr);
  gap: 12px;
  height: 100%;
  min-height: 0;
  min-width: 0;
  overflow: hidden;
}
.manual-nav {
  border-right: 1px solid var(--mp-color-border-light);
  padding: 0 8px 12px 0;
  overflow-y: auto;
  overflow-x: hidden;
  min-width: 0;
  min-height: 0;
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
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  min-width: 0;
  transition: background .15s, color .15s;
}
.nav-item.nav-level-3 {
  padding-left: 20px;
  font-size: 12.5px;
  color: var(--mp-color-text-regular);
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
  padding: 0 12px 24px 0;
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
/* 折叠块（手册里 1 处：254 个 Faker 方法全表）当控件对待，不能看着像普通粗体行。 */
.markdown-body :deep(summary) {
  cursor: pointer;
  font-weight: 600;
  padding: 4px 0;
  color: var(--el-color-primary);
}
.markdown-body :deep(summary:hover) { text-decoration: underline; }
.markdown-body :deep(details[open] > summary) { margin-bottom: 8px; }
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
