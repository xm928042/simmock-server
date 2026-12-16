<!--
  全局搜索：项目 / 接口 path / 模板名 / 日志 ID，全站 ≤3s 定位。
  放左侧 rail 品牌下方；收起态隐藏（tooltip 模式下无处展示结果）。
-->
<template>
  <div v-if="!collapsed" ref="wrapRef" class="global-search">
    <!-- ⚠️ EP 2.x 的 el-input **没有 `#input` 插槽**：input 是组件里硬编码的
         createElementVNode("input", …)，插槽写法会被静默丢弃（实测过，
         连 aria-* 都一个不剩）。可用的两条正规通道：
          · role      → prop `container-role`（内部字段 containerRole，
                        在 mergeProps 的 attrs **之后**合并，会覆盖同名 attr，
                        所以写在 attr 上会被它吃掉 —— 必须走 prop）；
          · aria-*    → attrs 透传（mergeProps 第三个参数就是 unref(attrs)）。
         aria-expanded 必须是 'true'/'false' 字符串：写成 `showResults && searched`
         会被当字面量渲染成 "showResults && searched"（实测过一次）。 -->
    <el-input
      v-model="keyword"
      size="small"
      :placeholder="t('shell.search.placeholder')"
      clearable
      container-role="combobox"
      aria-autocomplete="list"
      aria-controls="gs-listbox"
      :aria-expanded="showResults && searched ? 'true' : 'false'"
      :aria-activedescendant="activeId || undefined"
      @input="onInput"
      @keyup.enter="onEnter"
      @keydown.down.prevent="move(1)"
      @keydown.up.prevent="move(-1)"
      @keydown.esc="closePanel"
      @blur="hideLater"
      @focus="onFocus"
    >
      <template #prefix>
        <el-icon><search /></el-icon>
      </template>
    </el-input>
    <Teleport to="body">
      <div
        v-if="showResults && searched"
        id="gs-listbox"
        class="gs-panel"
        role="listbox"
        :style="panelStyle"
        :aria-label="t('shell.search.ariaResults', { n: flat.length })"
      >
        <div v-if="!hasAny" class="gs-empty">{{ t('shell.search.empty') }}</div>
        <template v-if="result">
          <div v-if="result.projects.length" class="gs-group">{{ t('shell.search.groupProjects') }}</div>
          <div
            v-for="(p, i) in result.projects"
            :id="itemId(offsetOf('projects', i))"
            :key="'p' + p.id"
            class="gs-item"
            role="option"
            :aria-selected="activeIdx === offsetOf('projects', i)"
            :class="{ 'is-active': activeIdx === offsetOf('projects', i) }"
            @mousedown.prevent="goProject(p.id)"
            @mouseenter="activeIdx = offsetOf('projects', i)"
          >
            <div class="gs-item-top">
              <span class="gs-name" :title="p.name">{{ p.name }}</span>
              <span class="gs-id" :title="p.id">#{{ shortId(p.id) }}</span>
            </div>
            <span class="gs-sub" :title="p.code">{{ p.code }}</span>
          </div>
          <div v-if="result.apis.length" class="gs-group">{{ t('shell.search.groupApis') }}</div>
          <div
            v-for="(a, i) in result.apis"
            :id="itemId(offsetOf('apis', i))"
            :key="'a' + a.id"
            class="gs-item"
            role="option"
            :aria-selected="activeIdx === offsetOf('apis', i)"
            :class="{ 'is-active': activeIdx === offsetOf('apis', i) }"
            @mousedown.prevent="goApi(a)"
            @mouseenter="activeIdx = offsetOf('apis', i)"
          >
            <div class="gs-item-top">
              <span class="gs-method">{{ a.method }}</span>
              <span class="gs-name" :title="a.name || a.path">{{ a.name || a.path }}</span>
              <span class="gs-id" :title="a.id">#{{ shortId(a.id) }}</span>
            </div>
            <span :title="apiSub(a)" class="gs-sub">{{ apiSub(a) }}</span>
          </div>
          <div v-if="result.examples.length" class="gs-group">{{ t('shell.search.groupExamples') }}</div>
          <div
            v-for="(e, i) in result.examples"
            :id="itemId(offsetOf('examples', i))"
            :key="'e' + e.id"
            class="gs-item"
            role="option"
            :aria-selected="activeIdx === offsetOf('examples', i)"
            :class="{ 'is-active': activeIdx === offsetOf('examples', i) }"
            @mousedown.prevent="goExample(e)"
            @mouseenter="activeIdx = offsetOf('examples', i)"
          >
            <div class="gs-item-top">
              <span class="gs-name" :title="e.name">{{ e.name }}</span>
              <span class="gs-id" :title="e.id">#{{ shortId(e.id) }}</span>
            </div>
            <span class="gs-sub" :title="projName(e.project_id) || e.id">{{ projName(e.project_id) || t('shell.search.templateFallback', { id: shortId(e.id) }) }}</span>
          </div>
          <div v-if="result.logs.length" class="gs-group">{{ t('shell.search.groupLogs') }}</div>
          <div
            v-for="(l, i) in result.logs"
            :id="itemId(offsetOf('logs', i))"
            :key="'l' + l.id"
            class="gs-item"
            role="option"
            :aria-selected="activeIdx === offsetOf('logs', i)"
            :class="{ 'is-active': activeIdx === offsetOf('logs', i) }"
            @mousedown.prevent="goLog(l)"
            @mouseenter="activeIdx = offsetOf('logs', i)"
          >
            <div class="gs-item-top">
              <span class="gs-name" :title="l.id">#{{ shortId(l.id) }}</span>
            </div>
            <span class="gs-sub" :title="apiLogSub(l)">{{ apiLogSub(l) }}</span>
          </div>
        </template>
      </div>
    </Teleport>
  </div>
</template>

<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import { useRouter } from 'vue-router'
import { useI18n } from 'vue-i18n'
import { Search } from '@/components/icons'

import { globalSearch, type GlobalSearchResult } from '@/api/search'
import { shortId } from '@/utils/shortId'

defineProps<{ collapsed: boolean }>()

const router = useRouter()
/** 全站常驻控件：placeholder / 分组标题 / 空态 / 结果条数的 aria-label 都必须
 *  按当前语言取。ARIA 尤其容易漏 —— 它不进视觉回归，只有读屏用户会遇到。 */
const { t } = useI18n()
const wrapRef = ref<HTMLElement | null>(null)
const keyword = ref('')
const result = ref<GlobalSearchResult | null>(null)
const searched = ref(false)
const showResults = ref(false)
/** 键盘/鼠标高亮的下标，指向 `flat` 里的位置；-1 = 无高亮。 */
const activeIdx = ref(-1)
const panelStyle = ref<Record<string, string>>({})
let timer: ReturnType<typeof setTimeout> | null = null
let hideTimer: ReturnType<typeof setTimeout> | null = null
let searchController: AbortController | null = null
let searchSeq = 0

function updatePanelPos() {
  const el = wrapRef.value
  if (!el || typeof window === 'undefined') return
  const rect = el.getBoundingClientRect()
  const vw = window.innerWidth
  const width = Math.min(360, Math.max(rect.width - 16, 320), vw - 16)
  const left = Math.max(8, Math.min(rect.left + 8, vw - width - 8))
  const top = Math.max(8, rect.bottom + 2)
  panelStyle.value = {
    position: 'fixed',
    top: `${Math.round(top)}px`,
    left: `${Math.round(left)}px`,
    width: `${Math.round(width)}px`,
    maxHeight: `${Math.max(200, Math.min(420, window.innerHeight - top - 16))}px`,
  }
}

function onFocus() {
  if (hasAny.value) {
    updatePanelPos()
    showResults.value = true
  }
}

function onWindowReposition() {
  if (showResults.value && searched.value) {
    updatePanelPos()
  }
}

onMounted(() => {
  if (typeof window !== 'undefined') {
    window.addEventListener('resize', onWindowReposition, { passive: true })
    window.addEventListener('scroll', onWindowReposition, { passive: true, capture: true })
  }
})

const hasAny = computed(() => {
  const r = result.value
  return !!r && (r.projects.length + r.apis.length + r.examples.length + r.logs.length) > 0
})

/**
 * 四组结果摊平成一条序列，键盘上下移的就是它。
 * `kind` 决定回车时走哪个跳转；`data` 是原始条目。
 * ⚠️ 顺序必须与模板里的分组顺序一致（项目 → 接口 → 模板 → 日志），
 *    否则 aria-activedescendant 指的天上和眼睛看到的地上不是同一行。
 */
const flat = computed(() => {
  const r = result.value
  if (!r) return []
  return [
    ...r.projects.map((data) => ({ kind: 'project' as const, data })),
    ...r.apis.map((data) => ({ kind: 'api' as const, data })),
    ...r.examples.map((data) => ({ kind: 'example' as const, data })),
    ...r.logs.map((data) => ({ kind: 'log' as const, data })),
  ]
})

const activeId = computed(() => {
  const cur = flat.value[activeIdx.value]
  return cur ? itemId(activeIdx.value) : ''
})

/** 项目 id → 展示名。优先用后端随结果返回的 `project_names`（覆盖四类命中的全部项目）；
 *  查不到才退回 `projects` 里的名字，最后退回 `#id`。
 *  ⚠️ 不能只查 `projects`：它只含**名字本身命中**关键词的项目，
 *  搜 `/order` 命中 10 个接口时 projects 是空数组 —— 那样每行都只剩裸 id，
 *  用户仍然不知道这条属于哪个项目（P0 #1 就白修了）。 */
const projName = (id: string | null | undefined): string => {
  if (id == null) return ''
  const r = result.value
  if (!r) return ''
  return r.project_names?.[String(id)] ?? r.projects.find((p) => p.id === id)?.name ?? `#${shortId(id)}`
}

const apiSub = (a: { project_id: string | null; path: string }): string => {
  const p = projName(a.project_id)
  return p ? `${p} · ${a.path}` : a.path
}

const apiLogSub = (l: { project_id: string | null; path: string; status: number }): string => {
  const p = projName(l.project_id)
  return `${p ? p + ' · ' : ''}${l.path} · ${l.status}`
}

/** 第 group 组第 i 项在 flat 里的绝对下标。 */
function offsetOf(group: 'projects' | 'apis' | 'examples' | 'logs', i: number): number {
  const r = result.value
  if (!r) return 0
  if (group === 'projects') return i
  if (group === 'apis') return r.projects.length + i
  if (group === 'examples') return r.projects.length + r.apis.length + i
  return r.projects.length + r.apis.length + r.examples.length + i
}

const itemId = (idx: number) => `gs-opt-${idx}`

function onInput() {
  searched.value = false
  activeIdx.value = -1
  if (timer) {
    clearTimeout(timer)
    timer = null
  }
  const q = keyword.value.trim()
  if (!q) {
    searchSeq += 1
    searchController?.abort()
    searchController = null
    result.value = null
    return
  }
  timer = setTimeout(doSearch, 350)
}

async function doSearch() {
  const q = keyword.value.trim()
  if (!q) return
  searchController?.abort()
  const ac = new AbortController()
  searchController = ac
  const seq = ++searchSeq
  try {
    const { data } = await globalSearch(q, { signal: ac.signal })
    if (seq !== searchSeq || ac.signal.aborted) return
    result.value = data
    searched.value = true
    updatePanelPos()
    showResults.value = true
    activeIdx.value = -1
  } catch {
    /* 拦截器已提示 / CanceledError 已静默 */
  } finally {
    if (searchController === ac) searchController = null
  }
}

function hideLater() {
  if (hideTimer) clearTimeout(hideTimer)
  hideTimer = setTimeout(() => { showResults.value = false }, 150)
}

onBeforeUnmount(() => {
  searchSeq += 1
  if (timer) clearTimeout(timer)
  if (hideTimer) clearTimeout(hideTimer)
  searchController?.abort()
  searchController = null
  if (typeof window !== 'undefined') {
    window.removeEventListener('resize', onWindowReposition)
    window.removeEventListener('scroll', onWindowReposition, { capture: true })
  }
})

function closePanel() {
  showResults.value = false
  activeIdx.value = -1
}

/** 上下键移动高亮；到头不回环（列表短，回环反而容易迷失）。 */
function move(delta: number) {
  const n = flat.value.length
  if (!n) return
  if (!showResults.value) {
    updatePanelPos()
    showResults.value = true
  }
  const next = activeIdx.value + delta
  activeIdx.value = Math.max(0, Math.min(n - 1, next))
  const el = document.getElementById(itemId(activeIdx.value))
  el?.scrollIntoView({ block: 'nearest' })
}

/** 回车走当前高亮项；没有高亮时按旧语义只负责触发搜索。 */
function onEnter() {
  const cur = flat.value[activeIdx.value]
  if (!cur) return
  if (cur.kind === 'project') goProject((cur.data as { id: string }).id)
  else if (cur.kind === 'api') goApi(cur.data as { id: string; project_id: string })
  else if (cur.kind === 'example') goExample(cur.data as { id: string; api_id: string; project_id: string | null })
  else goLog(cur.data as { id: string; project_id: string | null })
}

function goProject(id: string) {
  showResults.value = false
  router.push({ name: 'project-settings', params: { id } })
}

async function goApi(a: { id: string; project_id: string | null }) {
  showResults.value = false
  if (!a.project_id) return
  router.push({ name: 'workbench-api', params: { id: a.project_id, apiId: a.id } })
}

async function goExample(e: { id: string; api_id: string; project_id: string | null }) {
  showResults.value = false
  if (!e.project_id) return
  router.push({
    name: 'workbench-api',
    params: { id: e.project_id, apiId: e.api_id },
    query: { exampleId: String(e.id) },
  })
}

function goLog(l: { id: string; project_id: string | null }) {
  showResults.value = false
  if (!l.project_id) return
  router.push({ name: 'workbench-logs', params: { id: l.project_id } })
}
</script>

<style scoped>
.global-search {
  position: relative;
  padding: 8px 12px 4px;
}
.gs-panel {
  position: fixed;
  z-index: 2050;
  max-height: 420px;
  overflow-y: auto;
  overflow-x: hidden;
  background: var(--mp-color-bg-card);
  border: 1px solid var(--mp-color-border);
  border-radius: 8px;
  box-shadow: 0 8px 24px rgba(15, 23, 42, 0.14);
  padding: 6px;
}
.gs-empty {
  padding: 12px;
  font-size: 12px;
  color: var(--mp-color-text-secondary);
  text-align: center;
}
.gs-group {
  font-size: 11px;
  font-weight: 600;
  color: var(--mp-color-text-secondary);
  padding: 6px 8px 2px;
}
.gs-item {
  display: flex;
  flex-direction: column;
  align-items: stretch;
  gap: 2px;
  padding: 6px 8px;
  border-radius: 6px;
  cursor: pointer;
  font-size: 13px;
  min-width: 0;
}
.gs-item-top {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
}
.gs-item:hover {
  background: var(--mp-color-bg-soft);
}
/* 键盘高亮与鼠标 hover 同一张底 —— 两条路径必须看起来是同一种状态，
   否则鼠标用户和键盘用户会以为自己选到了不同的东西。 */
.gs-item.is-active {
  background: var(--mp-color-bg-soft);
  outline: 1px solid var(--mp-color-primary);
  outline-offset: -1px;
}
/* 11px 是功能性文字的下限（再小在内网笔记本屏上就读不出来了）。
   原为 10px，检测器 undersized-ui-text 报的就是这一处。 */
.gs-method {
  font-size: 11px;
  font-weight: 700;
  color: #047857;
  flex-shrink: 0;
}
.gs-name {
  flex: 1 1 auto;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--mp-color-text-primary);
}
.gs-id {
  flex-shrink: 0;
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 11px;
  font-variant-numeric: tabular-nums;
  color: var(--mp-color-text-secondary);
  background: var(--mp-color-bg-soft);
  padding: 0 5px;
  border-radius: 3px;
  line-height: 16px;
}
.gs-sub {
  display: block;
  width: 100%;
  font-size: 11px;
  color: var(--mp-color-text-secondary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
</style>
