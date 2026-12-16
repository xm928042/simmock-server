<!--
  调用统计：把日志表里已有的 status/latency/api_id/example_id 聚合成
  可行动的指标——QPS、错误率、P95、404 Top、慢接口、僵尸 Stub。
  刻意不引入图表库：用 CSS 柱状条，首屏体积和依赖都更小。
-->
<template>
  <div class="mp-page">
    <div class="mp-sec mp-head">
      <h1 class="mp-title">{{ t('logs.statsTitle') }}</h1>
      <div class="mp-head-r">
        <!--
          固定四档下拉 → 日期时间范围选择器。四档保留为快捷项
          （shortcuts），点一下仍是原来那四个范围，但要查任意区间
          （比如「昨天下班到今早上班」）现在也能选。
          ⚠️ :clearable="false" 是必须的：清空后 v-model 变 null，
          load() 就没有区间可用；统计页没有「全部时间」这个语义
          （数据量随项目生命周期增长，不给上界会扫全表）。
          ⚠️ 时区：date-picker 给的是本地 Date，toISOString() 转 UTC，
          与改动前 `new Date().toISOString()` 的口径一致。
        -->
        <el-date-picker
          v-model="range"
          type="datetimerange"
          :shortcuts="RANGE_SHORTCUTS"
          :range-separator="t('logs.rangeSeparator')"
          :start-placeholder="t('logs.startTime')"
          :end-placeholder="t('logs.endTime')"
          :clearable="false"
          class="stats-range"
          @change="onRangeChange"
        />
        <el-button :loading="loading" @click="load">
          <el-icon><Refresh /></el-icon><span>{{ t('common.action.refresh') }}</span>
        </el-button>
      </div>
    </div>

    <!-- ⚠️ stats-scroll 是必须的：.mp-page 锁了 max-height + overflow:hidden
         （见 theme.css .mp-page 注释「卡片最高一屏，超出由表格内部滚」）。
         统计页内容天然比日志页高（5 卡片 + 趋势图 + 两张并排表 + 一张全宽表），
         1440×900 下实测超出 873px。不给它本地滚动的话，那 873px 是被 hidden
         **直接切掉**的 —— 趋势图下半、状态码分布、未命中路径、最慢接口表
         全部不可达，且页面自身不出现任何滚动条（documentElement.scrollHeight
         被祖先的 hidden 掩盖，读数是 900，看不出问题）。 -->
    <div class="mp-sec stats-body stats-scroll" v-loading="loading">
      <el-alert
        v-if="error"
        :title="error"
        type="error"
        :closable="false"
        show-icon
        class="stats-alert"
      />

      <template v-else-if="stats">
        <div class="stats-grid">
          <div class="stat-card">
            <div class="stat-label">{{ t('logs.totalRequests') }}</div>
            <div class="stat-num">{{ stats.summary.total.toLocaleString() }}</div>
            <div class="stat-sub">{{ t('logs.hitSummary', { hit: stats.summary.matched.toLocaleString(), miss: stats.summary.unmatched.toLocaleString() }) }}</div>
          </div>
          <div class="stat-card">
            <div class="stat-label">{{ t('logs.avgQps') }}</div>
            <div class="stat-num">{{ stats.summary.qps.toFixed(2) }}</div>
            <div class="stat-sub">{{ t('logs.qpsHint') }}</div>
          </div>
          <div class="stat-card">
            <div class="stat-label">{{ t('logs.errRate') }}</div>
            <div class="stat-num" :class="{ 'stat-bad': stats.summary.error_rate > 0.01 }">
              {{ (stats.summary.error_rate * 100).toFixed(2) }}%
            </div>
            <div class="stat-sub">{{ t('logs.errCount', { n: stats.summary.errors.toLocaleString() }) }}</div>
          </div>
          <div class="stat-card">
            <div class="stat-label">{{ t('logs.p95') }}</div>
            <div class="stat-num">{{ formatMs(stats.summary.p95_ms) }}</div>
            <div class="stat-sub">P50 {{ formatMs(stats.summary.p50_ms) }} · P99 {{ formatMs(stats.summary.p99_ms) }}</div>
          </div>
          <div class="stat-card">
            <div class="stat-label">{{ t('logs.unmatched') }}</div>
            <div class="stat-num" :class="{ 'stat-warn': stats.summary.unmatched > 0 }">
              {{ stats.summary.unmatched.toLocaleString() }}
            </div>
            <div class="stat-sub">{{ t('logs.unmatchedHint') }}</div>
          </div>
        </div>

        <section class="stats-sec">
          <div class="stats-sec-head">
            <h2>{{ t('logs.trend') }}</h2>
            <span class="stats-hint">{{ t('logs.trendHint') }}</span>
          </div>
          <div v-if="stats.timeline.length" class="timeline">
            <div
              v-for="(p, i) in stats.timeline"
              :key="p.bucket"
              class="tl-col"
              role="img"
              :aria-label="pointLabel(p)"
              :title="pointLabel(p)"
            >
              <div class="tl-track">
                <div class="tl-bar" :style="{ height: barHeight(p.total) }"></div>
                <div class="tl-err" :style="{ height: barHeight(p.errors) }"></div>
              </div>
              <div class="tl-label"><span class="tl-label-text">{{ labelAt(i) }}</span></div>
            </div>
          </div>
          <el-empty v-else :description="t('logs.emptyRange')" :image-size="60" />
        </section>

        <div class="stats-two">
          <section class="stats-sec">
            <div class="stats-sec-head"><h2>{{ t('logs.statusDist') }}</h2></div>
            <el-table :data="stats.status_codes" size="small" :empty-text="t('logs.noData')">
              <el-table-column prop="status" :label="t('logs.statusCode')" width="100">
                <template #default="{ row }">
                  <el-tag :type="statusType(row.status)" size="small">{{ row.status }}</el-tag>
                </template>
              </el-table-column>
              <el-table-column prop="count" :label="t('logs.count')" />
              <el-table-column :label="t('logs.share')" width="100">
                <template #default="{ row }">{{ percent(row.count, stats.summary.total) }}</template>
              </el-table-column>
            </el-table>
          </section>

          <section class="stats-sec">
            <div class="stats-sec-head">
              <h2>{{ t('logs.topUnmatched') }}</h2>
              <span class="stats-hint">{{ t('logs.topUnmatchedHint') }}</span>
            </div>
            <el-table :data="stats.top_unmatched" size="small" :empty-text="t('logs.noUnmatched')">
              <el-table-column prop="path" :label="t('logs.path')" min-width="180" show-overflow-tooltip />
              <el-table-column prop="count" :label="t('logs.count')" width="90" />
            </el-table>
          </section>
        </div>

        <!--
          删掉「最慢接口 Top 10」与「僵尸 Stub」两张表。
          它们都是**接口维度的明细列表** —— 那是调用日志页的职责（那边有完整
          筛选、分页、请求详情）。统计页只留聚合：指标卡 / 趋势 / 状态码分布 /
          未命中路径（后者是「该补哪些 Mock」的行动项，不是接口清单）。
        -->
      </template>
    </div>
  </div>
</template>

<script setup lang="ts">
// 同 ProjectVarsView / AssetLibraryView：声明只为吃掉 WorkbenchView 经 router-view
// 透传的 @api-basic-saved，避免 fragment 根节点下的 extraneous non-emits listener 告警。
// 本页不会 emit 该事件。
defineEmits<{ (e: 'api-basic-saved'): void }>()
import { specificErrorText } from '@/utils/errorText'
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import { useRoute } from 'vue-router'
import { useI18n } from 'vue-i18n'
import { Refresh } from '@/components/icons'
import { getLogStats, type LogStatsResponse } from '@/api/logs'
import { onAssistantApplied, shouldReloadRequestLogs } from '@/utils/assistantApplied'

const { t } = useI18n()
const route = useRoute()
const projectId = String(route.params.id ?? '').trim()
const HOUR = 3600_000
/** 选中的时间区间。默认最近 24 小时（与改动前的默认档一致）。 */
const range = ref<[Date, Date]>([new Date(Date.now() - 24 * HOUR), new Date()])
/** 追踪「贴着当前时刻」的滑动窗口长度（毫秒）；手动钉住历史区间时为 null。 */
const trailingWindowMs = ref<number | null>(24 * HOUR)
const loading = ref(false)
const error = ref('')
const stats = ref<LogStatsResponse | null>(null)

function onRangeChange(): void {
  const pair = range.value
  if (pair?.[0] instanceof Date && pair?.[1] instanceof Date) {
    const endDiff = Math.abs(Date.now() - pair[1].getTime())
    trailingWindowMs.value = endDiff <= 5000
      ? Math.max(1000, pair[1].getTime() - pair[0].getTime())
      : null
  } else {
    trailingWindowMs.value = null
  }
  void load()
}

/** 快捷项：保留改动前那四档，点一下即得同一区间（省掉手选两次的力气）。 */
const RANGE_SHORTCUTS = computed(() => [
  { text: t('logs.range1h'), value: () => [new Date(Date.now() - HOUR), new Date()] },
  { text: t('logs.range24h'), value: () => [new Date(Date.now() - 24 * HOUR), new Date()] },
  { text: t('logs.range7d'), value: () => [new Date(Date.now() - 168 * HOUR), new Date()] },
  { text: t('logs.range30d'), value: () => [new Date(Date.now() - 720 * HOUR), new Date()] },
])

let statsLoadSeq = 0
async function load() {
  const seq = ++statsLoadSeq
  loading.value = true
  error.value = ''
  try {
    // clearable=false + shortcuts 保证 range 始终是 [Date, Date]；
    // 万一被外部置空（比如将来的路由回填），退回最近 24 小时而不是崩掉。
    const [since, until] = range.value ?? [new Date(Date.now() - 24 * HOUR), new Date()]
    const { data } = await getLogStats(projectId, {
      since: since.toISOString(),
      until: until.toISOString(),
    })
    if (seq !== statsLoadSeq) return
    stats.value = data
  } catch (e: any) {
    if (seq !== statsLoadSeq) return
    error.value = specificErrorText(e) || t('logs.loadFailed')
  } finally {
    if (seq === statsLoadSeq) loading.value = false
  }
}

function barHeight(v: number): string {
  const max = Math.max(1, ...(stats.value?.timeline.map((p) => p.total) || [1]))
  return `${Math.max(v > 0 ? 3 : 0, Math.round((v / max) * 100))}%`
}

/**
 * 横轴标签抽稀：默认 24h = 25 根柱，每根都写「11-06 14:00」会在 1440 下叠成
 * 一片（10px 字约 60px 宽，柱子只有 30px）。从最右（最新）往左每 step 根标一次，
 * 最多 8 个标签；其余柱子仍可用 hover 的 title 看精确时间。
 * ⚠️ 必须从右往左数：从左侧数时区间末尾（最新时刻）经常没有标签。
 */
const labelStep = computed(() =>
  Math.max(1, Math.ceil((stats.value?.timeline.length ?? 0) / 8)))

function labelAt(i: number): string {
  const points = stats.value?.timeline ?? []
  const point = points[i]
  if (!point) return ''
  return (points.length - 1 - i) % labelStep.value === 0 ? formatBucket(point.bucket) : ''
}

/**
 * 单点摘要：title 与 aria-label 共用同一份文案，避免两处漂移。
 * 趋势图只靠蓝/红两色区分总请求与 5xx，读屏用户拿不到任何数值，
 * 所以每个点必须有一个可读的名字。
 */
function pointLabel(p: { bucket: string; total: number; errors: number; unmatched: number }): string {
  return t('logs.trendPoint', {
    time: formatBucket(p.bucket),
    total: p.total,
    errors: p.errors,
    unmatched: p.unmatched,
  })
}

function formatMs(v?: number | null): string {
  if (v === null || v === undefined) return '—'
  return v >= 1000 ? `${(v / 1000).toFixed(2)}s` : `${Math.round(v)}ms`
}

function formatBucket(iso: string): string {
  const d = new Date(iso)
  if (Number.isNaN(d.getTime())) return iso
  const mm = String(d.getMonth() + 1).padStart(2, '0')
  const dd = String(d.getDate()).padStart(2, '0')
  if (stats.value?.bucket === 'day') return `${mm}-${dd}`
  return `${mm}-${dd} ${String(d.getHours()).padStart(2, '0')}:00`
}

function percent(n: number, total: number): string {
  return total ? `${((n / total) * 100).toFixed(1)}%` : '0%'
}

function statusType(status: number): 'success' | 'warning' | 'danger' | 'info' {
  if (status >= 500) return 'danger'
  if (status >= 400) return 'warning'
  if (status >= 300) return 'info'
  return 'success'
}

let statsUnmounted = false
let statsReloadQueued = false
let stopAssistantApplied: (() => void) | null = null

onMounted(() => {
  void load()
  stopAssistantApplied = onAssistantApplied((detail) => {
    if (!shouldReloadRequestLogs(detail, projectId)) return
    if (statsReloadQueued || statsUnmounted) return
    statsReloadQueued = true
    queueMicrotask(() => {
      statsReloadQueued = false
      if (statsUnmounted) return
      if (trailingWindowMs.value != null) {
        const now = Date.now()
        range.value = [new Date(now - trailingWindowMs.value), new Date(now)]
      }
      void load()
    })
  })
})
onBeforeUnmount(() => {
  statsUnmounted = true
  statsLoadSeq += 1
  statsReloadQueued = false
  stopAssistantApplied?.()
  stopAssistantApplied = null
})
</script>

<style scoped>
/*
 * ⚠️ stats-scroll 与 .mp-tbl-scroll 同一套口径（flex:1 1 auto + min-height:0
 * + overflow:auto），不是新发明：.mp-page 已锁 max-height + overflow:hidden，
 * 统计页必须自己成为那个滚动区，否则超出部分被 hidden 直接切掉、不可达。
 * 实测：不加这条，1440×900 下 .stats-body 高 1633px、.mp-page
 * scrollHeight 1721 vs 高 848 —— 873px 内容用户没有任何办法看到，
 * 而 documentElement.scrollHeight 仍是 900（被祖先 hidden 掩盖），看不出异常。
 * shrink 必须是 1 而不是 0：0 表示"内容再高也不压缩"，会把整张卡片顶出视口。
 */
.stats-body.stats-scroll {
  flex: 1 1 auto;
  min-height: 0;
  overflow-y: auto;
  overscroll-behavior-x: contain;
}
.stats-body { padding: 16px; }
/* 日期范围选择器：360px 是 EP 双日期框的舒适宽（两个 YYYY-MM-DD HH:mm:ss
   各约 140px + 分隔符 + 图标）。窄屏用 min() 收，避免把页头的「刷新」挤下去。 */
.stats-range { width: min(360px, 46vw); }
.stats-alert { margin-bottom: 12px; }
.stats-grid {
  display: grid;
  grid-template-columns: repeat(5, minmax(0, 1fr));
  gap: 12px;
  margin-bottom: 18px;
}
.stat-card {
  border: 1px solid var(--el-border-color-lighter);
  border-radius: 8px;
  padding: 14px;
  background: var(--el-bg-color);
}
.stat-label { color: var(--el-text-color-secondary); font-size: 12px; }
.stat-num { font-size: 26px; font-weight: 600; margin: 6px 0 4px; font-variant-numeric: tabular-nums; }
.stat-num.stat-bad { color: var(--el-color-danger); }
.stat-num.stat-warn { color: var(--mp-color-warning); }
.stat-sub { color: var(--el-text-color-secondary); font-size: 12px; }
.stats-sec { margin-bottom: 18px; }
.stats-sec-head { display: flex; align-items: baseline; gap: 10px; margin-bottom: 8px; }
.stats-sec-head h2 { font-size: 14px; font-weight: 600; margin: 0; }
.stats-hint { color: var(--el-text-color-secondary); font-size: 12px; }
/* 左右留 28px：标签文字约 58px，而单根柱只有 ~20px，居中后会向两侧各溢出
   半个标签宽（~29px）。padding 给边缘标签留出物理空间，避免被滚动容器裁掉
   或撑出横向滚动。 */
.timeline { display: flex; align-items: flex-end; gap: 2px; height: 160px; overflow-x: auto; padding: 4px 28px 0; }
.tl-col { flex: 1; min-width: 10px; height: 100%; display: flex; flex-direction: column; justify-content: flex-end; }
/* 基线用 1px 发丝线；空桶不画柱（min-height:0），否则 25 个 2px 蓝块会把
   基线变成一串虚线，还会和下面的时间标签视觉连在一起。 */
.tl-track { position: relative; height: 118px; display: flex; align-items: flex-end; border-bottom: 1px solid var(--mp-color-border-light); }
.tl-bar { width: 100%; background: var(--el-color-primary-light-3); border-radius: 2px 2px 0 0; min-height: 0; }
.tl-err { position: absolute; bottom: 0; left: 0; width: 100%; background: var(--el-color-danger); border-radius: 0 0 0 0; min-height: 0; }
/* 标签必须绝对定位再 translateX(-50%) 居中：直接在 ~20px 宽的列里写
   `text-align:center` 时，超宽文本会被 Chrome 推到右边（实测文字左缘=列左缘），
   标签看起来整体左移半根柱，边缘还会溢出滚动容器。 */
.tl-label {
  position: relative;
  height: 14px;
  margin-top: 8px;
}
.tl-label-text {
  position: absolute;
  left: 50%;
  top: 0;
  transform: translateX(-50%);
  font-size: 10px;
  line-height: 14px;
  color: var(--mp-color-text-secondary);
  white-space: nowrap;
}
/* ⚠️ 必须 minmax(0,1fr)：`1fr` 的最小值是 auto，el-table 的 min-content
   会把两列各撑到 607px（1280 下实测），第二张表被 .stats-body 裁掉，
   「次数」列整列不可见。min-width:0 让表格在各自列内收缩。 */
.stats-two { display: grid; grid-template-columns: minmax(0, 1fr) minmax(0, 1fr); gap: 18px; }
.stats-two > .stats-sec { min-width: 0; }
/* 网格会把两个 section 拉到同高，但 el-table 仍是内容高度：左边有数据行、
   右边是 60px 空状态，两条底边（.el-table__inner-wrapper::before 的 1px
   线，定位在表格底部）会差出二三十像素。让表格吃掉 section 的剩余高度，
   两张表的底边才落在同一条直线上。窄屏叠成单列后每行按自身内容定高，
   flex 不会产生多余空间，规则自然失效。
   ⚠️ 不能简写成 `flex: 1`：basis 变成 0 后 el-table 会塌成 0 高（实测）。 */
.stats-two > .stats-sec { display: flex; flex-direction: column; }
.stats-two > .stats-sec > .el-table { flex: 1 1 auto; }
@media (max-width: 1100px) {
  .stats-grid { grid-template-columns: repeat(2, minmax(0, 1fr)); }
  .stats-two { grid-template-columns: 1fr; }
}
</style>
