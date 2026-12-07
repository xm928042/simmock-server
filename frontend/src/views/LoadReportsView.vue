<template>
  <div class="tc-page">
    <header class="tc-head">
      <div class="tc-head-text">
        <h1 class="tc-title">{{ t('teamConsole.reports.pageTitle') }}</h1>
        <p class="tc-subtitle">{{ t('teamConsole.reports.pageSubtitle') }}</p>
      </div>
      <div class="tc-head-actions">
        <el-button :loading="loading" @click="reloadAll">
          <el-icon><Refresh /></el-icon>
          <span>{{ t('common.action.refresh') }}</span>
        </el-button>
      </div>
    </header>

    <form class="tc-toolbar" @submit.prevent="onApplyFilters">
      <el-select
        v-model="filters.planId"
        clearable
        :aria-label="t('teamConsole.reports.filterPlan')"
        :placeholder="t('teamConsole.reports.filterPlanAll')"
        class="tc-filter-select"
        @change="onApplyFilters"
      >
        <el-option
          v-for="p in plans"
          :key="p.id"
          :label="`${p.name} (${p.plan_key})`"
          :value="p.id"
        />
      </el-select>

      <el-select
        v-model="filters.source"
        clearable
        :aria-label="t('teamConsole.reports.filterSource')"
        :placeholder="t('teamConsole.reports.filterSourceAll')"
        class="tc-filter-select"
        @change="onApplyFilters"
      >
        <el-option value="desktop" label="desktop" />
        <el-option value="cli" label="cli" />
        <el-option value="server" label="server" />
        <el-option value="worker" label="worker" />
      </el-select>

      <el-select
        v-model="filters.slaPassed"
        clearable
        :aria-label="t('teamConsole.reports.filterSla')"
        :placeholder="t('teamConsole.reports.filterSlaAll')"
        class="tc-filter-select"
        @change="onApplyFilters"
      >
        <el-option value="true" :label="t('teamConsole.reports.slaPassed')" />
        <el-option value="false" :label="t('teamConsole.reports.slaFailed')" />
      </el-select>

      <el-button type="primary" native-type="submit" :loading="loading">
        <el-icon><Search /></el-icon>
        <span>{{ t('common.action.search') }}</span>
      </el-button>
    </form>

    <div v-loading="trendsLoading" class="tc-summary-grid">
      <div class="tc-stat-card">
        <div class="tc-stat-label">{{ t('teamConsole.reports.cardTotalReports') }}</div>
        <div class="tc-stat-value">{{ trendsSummary?.total_reports ?? 0 }}</div>
        <div class="tc-stat-sub">{{ t('teamConsole.reports.hdrMergedNote') }}</div>
      </div>
      <div class="tc-stat-card">
        <div class="tc-stat-label">{{ t('teamConsole.reports.cardPassRate') }}</div>
        <div class="tc-stat-value">{{ formatPercent(trendsSummary?.pass_rate ?? 0) }}</div>
        <div class="tc-stat-sub">
          {{ t('teamConsole.reports.cardPassedSub', { passed: trendsSummary?.passed_reports ?? 0, total: trendsSummary?.total_reports ?? 0 }) }}
        </div>
      </div>
      <div class="tc-stat-card">
        <div class="tc-stat-label">{{ t('teamConsole.reports.cardMergedP50') }}</div>
        <div class="tc-stat-value">{{ mergedLatency ? formatLatencyMs(mergedLatency.p50) : '—' }}</div>
        <div class="tc-stat-sub">{{ mergedLatency ? t('teamConsole.reports.hdrMergedNote') : t('teamConsole.reports.hdrUnavailable') }}</div>
      </div>
      <div class="tc-stat-card">
        <div class="tc-stat-label">{{ t('teamConsole.reports.cardMergedP95') }}</div>
        <div class="tc-stat-value">{{ mergedLatency ? formatLatencyMs(mergedLatency.p95) : '—' }}</div>
        <div class="tc-stat-sub">{{ mergedLatency ? t('teamConsole.reports.hdrMergedNote') : t('teamConsole.reports.hdrUnavailable') }}</div>
      </div>
      <div class="tc-stat-card">
        <div class="tc-stat-label">{{ t('teamConsole.reports.cardMergedP99') }}</div>
        <div class="tc-stat-value">{{ mergedLatency ? formatLatencyMs(mergedLatency.p99) : '—' }}</div>
        <div class="tc-stat-sub">{{ mergedLatency ? t('teamConsole.reports.hdrMergedNote') : t('teamConsole.reports.hdrUnavailable') }}</div>
      </div>
      <div class="tc-stat-card">
        <div class="tc-stat-label">{{ t('teamConsole.reports.cardMergedP999') }}</div>
        <div class="tc-stat-value">{{ mergedLatency ? formatLatencyMs(mergedLatency.p999) : '—' }}</div>
        <div class="tc-stat-sub">{{ mergedLatency ? t('teamConsole.reports.hdrMergedNote') : t('teamConsole.reports.hdrUnavailable') }}</div>
      </div>
    </div>

    <p class="tc-summary-note">{{ t('teamConsole.reports.summaryFilterNote') }}</p>

    <section class="tc-section">
      <div class="tc-section-head">
        <h2>{{ t('teamConsole.reports.trendSectionTitle') }}</h2>
      </div>
      <div v-if="trendPoints.length > 0" class="tc-charts-grid">
        <div class="tc-chart-card">
          <div class="tc-chart-head">
            <span>{{ t('teamConsole.reports.trendRpsLabel') }}</span>
            <code class="tc-mono">
              {{ t('teamConsole.reports.trendLatestValue', { val: (trendPoints[trendPoints.length - 1]?.avg_rps ?? 0).toFixed(1) }) }}
            </code>
          </div>
          <svg
            class="tc-trend-svg"
            viewBox="0 0 480 120"
            preserveAspectRatio="none"
            role="img"
            :aria-label="t('teamConsole.reports.trendRpsLabel')"
          >
            <line x1="10" y1="60" x2="470" y2="60" class="tc-grid-line" />
            <polyline
              v-if="rpsPolyline"
              fill="none"
              class="tc-line-rps"
              stroke-width="2.5"
              stroke-linecap="round"
              stroke-linejoin="round"
              :points="rpsPolyline"
            />
            <circle
              v-for="(pt, idx) in rpsChartPoints"
              :key="`rps-${idx}`"
              :cx="pt.x"
              :cy="pt.y"
              r="3.2"
              class="tc-dot-rps"
            >
              <title>{{ pt.value.toFixed(1) }}</title>
            </circle>
          </svg>
        </div>

        <div class="tc-chart-card">
          <div class="tc-chart-head">
            <span>{{ t('teamConsole.reports.trendP99Label') }}</span>
            <code class="tc-mono">
              {{ t('teamConsole.reports.trendLatestValue', { val: formatLatencyMs(trendPoints[trendPoints.length - 1]?.latency_ms?.p99 ?? 0) }) }}
            </code>
          </div>
          <svg
            class="tc-trend-svg"
            viewBox="0 0 480 120"
            preserveAspectRatio="none"
            role="img"
            :aria-label="t('teamConsole.reports.trendP99Label')"
          >
            <line x1="10" y1="60" x2="470" y2="60" class="tc-grid-line" />
            <polyline
              v-if="p99Polyline"
              fill="none"
              class="tc-line-p99"
              stroke-width="2.5"
              stroke-linecap="round"
              stroke-linejoin="round"
              :points="p99Polyline"
            />
            <circle
              v-for="(pt, idx) in p99ChartPoints"
              :key="`p99-${idx}`"
              :cx="pt.x"
              :cy="pt.y"
              r="3.2"
              class="tc-dot-p99"
            >
              <title>{{ formatLatencyMs(pt.value) }}</title>
            </circle>
          </svg>
        </div>
      </div>
      <el-empty v-else :description="t('teamConsole.reports.trendEmpty')" :image-size="48" />
    </section>

    <div v-loading="loading" class="tc-table-wrap">
      <el-table :data="reports" size="small" stripe row-key="id">
        <el-table-column prop="report_key" :label="t('teamConsole.reports.colReportKey')" min-width="170" show-overflow-tooltip>
          <template #default="{ row }">
            <code class="tc-mono">{{ row.report_key }}</code>
          </template>
        </el-table-column>
        <el-table-column :label="t('teamConsole.reports.colPlan')" min-width="130">
          <template #default="{ row }">
            <code v-if="row.plan_key" class="tc-mono">{{ row.plan_key }}</code>
            <span v-else class="tc-muted">—</span>
          </template>
        </el-table-column>
        <el-table-column prop="source" :label="t('teamConsole.reports.colSource')" width="100">
          <template #default="{ row }">
            <el-tag size="small" type="info">{{ row.source }}</el-tag>
          </template>
        </el-table-column>
        <el-table-column :label="t('teamConsole.reports.colRequests')" width="110" align="right">
          <template #default="{ row }">{{ (row.summary?.total_requests ?? 0).toLocaleString() }}</template>
        </el-table-column>
        <el-table-column :label="t('teamConsole.reports.colAvgRps')" width="110" align="right">
          <template #default="{ row }">{{ (row.summary?.avg_rps ?? 0).toFixed(1) }}</template>
        </el-table-column>
        <el-table-column :label="t('teamConsole.reports.colP99')" width="110" align="right">
          <template #default="{ row }">{{ formatLatencyMs(row.summary?.latency_ms?.p99 ?? 0) }}</template>
        </el-table-column>
        <el-table-column :label="t('teamConsole.reports.colSla')" width="96" align="center">
          <template #default="{ row }">
            <el-tag size="small" :type="row.sla_passed ? 'success' : 'danger'">
              {{ row.sla_passed ? t('teamConsole.reports.slaPassed') : t('teamConsole.reports.slaFailed') }}
            </el-tag>
          </template>
        </el-table-column>
        <el-table-column :label="t('teamConsole.reports.colStartedAt')" width="170">
          <template #default="{ row }">
            <span :title="utcTitle(row.started_at)">{{ formatTime(row.started_at) }}</span>
          </template>
        </el-table-column>
        <el-table-column :label="t('teamConsole.reports.colActions')" width="120" align="center">
          <template #default="{ row }">
            <div class="tc-ops">
              <el-tooltip :content="t('teamConsole.reports.viewDetail')" placement="top">
                <button
                  type="button"
                  class="tc-op"
                  :aria-label="t('teamConsole.reports.viewDetail')"
                  @click="openDetailDrawer(row)"
                >
                  <el-icon :size="16"><Document /></el-icon>
                </button>
              </el-tooltip>
              <el-tooltip
                :content="canManageAdmin ? t('common.action.delete') : t('teamConsole.reports.adminOnlyDelete')"
                placement="top"
              >
                <span>
                  <button
                    type="button"
                    class="tc-op mp-icon-danger"
                    :disabled="!canManageAdmin"
                    :aria-label="t('common.action.delete')"
                    @click="onDeleteReport(row)"
                  >
                    <el-icon :size="16"><Delete /></el-icon>
                  </button>
                </span>
              </el-tooltip>
            </div>
          </template>
        </el-table-column>
      </el-table>
    </div>

    <div class="tc-pager">
      <el-pagination
        layout="prev, pager, next, total"
        :total="total"
        :page-size="20"
        :current-page="page"
        @current-change="loadReportsList"
      />
    </div>
  </div>

  <el-drawer
    v-model="drawerVisible"
    :title="t('teamConsole.reports.drawerTitle')"
    size="640px"
  >
    <div v-loading="detailLoading" class="tc-drawer-body">
      <template v-if="selectedReport">
        <section class="tc-drawer-sec">
          <h2>{{ t('teamConsole.reports.detailMeta') }}</h2>
          <el-descriptions :column="2" size="small" border>
            <el-descriptions-item :label="t('teamConsole.reports.colReportKey')">
              <code class="tc-mono">{{ selectedReport.report_key }}</code>
            </el-descriptions-item>
            <el-descriptions-item :label="t('teamConsole.reports.colSource')">
              {{ selectedReport.source }}
            </el-descriptions-item>
            <el-descriptions-item :label="t('teamConsole.reports.colPlan')">
              {{ selectedReport.plan_key || '—' }}
            </el-descriptions-item>
            <el-descriptions-item :label="t('teamConsole.reports.detailHdr')">
              <el-tag size="small" :type="selectedReport.has_hdr_histogram ? 'success' : 'info'">
                {{ selectedReport.has_hdr_histogram ? t('teamConsole.reports.hdrPresent') : t('teamConsole.reports.hdrAbsent') }}
              </el-tag>
            </el-descriptions-item>
            <el-descriptions-item :label="t('teamConsole.reports.colRequests')">
              {{ (selectedReport.summary?.total_requests ?? 0).toLocaleString() }}
            </el-descriptions-item>
            <el-descriptions-item :label="t('teamConsole.reports.colAvgRps')">
              {{ (selectedReport.summary?.avg_rps ?? 0).toFixed(2) }}
            </el-descriptions-item>
          </el-descriptions>
        </section>

        <section class="tc-drawer-sec">
          <h2>{{ t('teamConsole.reports.detailSlaResults') }}</h2>
          <el-table :data="selectedReport.sla_results ?? []" size="small" border>
            <el-table-column prop="metric" :label="t('teamConsole.reports.detailMetric')" min-width="120" />
            <el-table-column :label="t('teamConsole.reports.detailRule')" width="120">
              <template #default="{ row }">
                <code class="tc-mono">{{ row.operator }} {{ row.threshold }}</code>
              </template>
            </el-table-column>
            <el-table-column prop="actual" :label="t('teamConsole.reports.detailActual')" width="100" />
            <el-table-column :label="t('teamConsole.reports.detailStatus')" width="96" align="center">
              <template #default="{ row }">
                <el-tag size="small" :type="row.passed ? 'success' : 'danger'">
                  {{ row.passed ? t('teamConsole.reports.slaPassed') : t('teamConsole.reports.slaFailed') }}
                </el-tag>
              </template>
            </el-table-column>
          </el-table>
        </section>

        <section class="tc-drawer-sec">
          <h2>{{ t('teamConsole.reports.detailTimeseries', { n: (selectedReport.timeseries_1s ?? []).length }) }}</h2>
          <el-table :data="selectedReport.timeseries_1s ?? []" size="small" max-height="260" border>
            <el-table-column prop="second" :label="t('teamConsole.reports.tsSecond')" width="70" />
            <el-table-column prop="rps" :label="t('teamConsole.reports.tsRps')" width="90" />
            <el-table-column prop="active_vus" :label="t('teamConsole.reports.tsActiveVus')" width="90" />
            <el-table-column prop="errors" :label="t('teamConsole.reports.tsErrors')" width="90" />
            <el-table-column prop="p99_ms" :label="t('teamConsole.reports.tsP99')" min-width="100" />
          </el-table>
        </section>
      </template>
    </div>
  </el-drawer>
</template>

<script setup lang="ts">
defineEmits<{ (e: 'api-basic-saved'): void }>()

import { computed, inject, reactive, ref, watch, type Ref } from 'vue'
import { useRoute } from 'vue-router'
import { useI18n } from 'vue-i18n'
import { ElMessage } from 'element-plus'
import { Delete, Document, Refresh, Search } from '@/components/icons'
import type { Project } from '@/api/projects'
import { listLoadPlans, type LoadPlanRecord } from '@/api/scenarios'
import {
  deleteLoadReport,
  getLoadReport,
  getLoadReportTrends,
  listLoadReports,
  type LoadReportDetailDto,
  type LoadReportSource,
  type LoadReportSummaryDto,
  type LoadReportTrendPoint,
  type LoadReportTrendsSummary,
} from '@/api/loadReports'
import { confirmAction } from '@/utils/confirm'
import { formatTime, utcTitle } from '@/utils/datetime'
import { userFacingErrorText } from '@/utils/errorText'
import {
  buildTrendChartPoints,
  formatLatencyMs,
  formatPercent,
} from '@/utils/loadTrends'

const { t } = useI18n()
const route = useRoute()

const workbenchProject = inject<Ref<Project | null>>('workbenchProject', ref(null))
const workbenchProjectRef = inject<Ref<string>>('workbenchProjectRef', ref(''))
const canManageAdmin = inject<Ref<boolean>>('canManageAdmin', ref(false))

const projectRef = computed(() => {
  const injected = workbenchProjectRef.value?.trim()
  if (injected) return injected
  const raw = String(route.params.id ?? '').trim()
  if (workbenchProject.value?.code) return workbenchProject.value.code
  if (raw && !/^\d+$/.test(raw)) return raw
  return ''
})

const plans = ref<LoadPlanRecord[]>([])
const filters = reactive<{
  planId: string
  source: '' | LoadReportSource
  slaPassed: '' | 'true' | 'false'
}>({
  planId: '',
  source: '',
  slaPassed: '',
})

const reports = ref<LoadReportSummaryDto[]>([])
const total = ref(0)
const page = ref(1)
const loading = ref(false)

const trendPoints = ref<LoadReportTrendPoint[]>([])
const trendsSummary = ref<LoadReportTrendsSummary | null>(null)
const trendsLoading = ref(false)

const mergedLatency = computed(() => trendsSummary.value?.merged_latency_ms ?? null)
const rpsChartPoints = computed(() =>
  buildTrendChartPoints(
    trendPoints.value.map((p) => p.avg_rps),
    480,
    120,
    10,
  ),
)
const p99ChartPoints = computed(() =>
  buildTrendChartPoints(
    trendPoints.value.map((p) => p.latency_ms?.p99 ?? 0),
    480,
    120,
    10,
  ),
)
const rpsPolyline = computed(() =>
  rpsChartPoints.value.map((pt) => `${pt.x},${pt.y}`).join(' '),
)
const p99Polyline = computed(() =>
  p99ChartPoints.value.map((pt) => `${pt.x},${pt.y}`).join(' '),
)

const drawerVisible = ref(false)
const detailLoading = ref(false)
const selectedReport = ref<LoadReportDetailDto | null>(null)

async function loadPlansForFilter() {
  if (!projectRef.value) return
  try {
    const { data } = await listLoadPlans(
      projectRef.value,
      { page: 1, page_size: 100 },
      { silent: true },
    )
    plans.value = data.items
  } catch {
    // 筛选下拉选项辅助加载，失败时保留空列表
  }
}

async function loadReportsList(targetPage = 1) {
  if (!projectRef.value) return
  loading.value = true
  page.value = targetPage
  try {
    const { data } = await listLoadReports(
      projectRef.value,
      {
        page: targetPage,
        page_size: 20,
        plan_id: filters.planId || undefined,
        source: filters.source || undefined,
        sla_passed: filters.slaPassed === '' ? undefined : filters.slaPassed === 'true',
      },
      { silent: true },
    )
    reports.value = data.items
    total.value = data.total
  } catch (e) {
    ElMessage.error(userFacingErrorText(e))
  } finally {
    loading.value = false
  }
}

async function loadTrends() {
  if (!projectRef.value) return
  trendsLoading.value = true
  try {
    const { data } = await getLoadReportTrends(
      projectRef.value,
      {
        plan_id: filters.planId || undefined,
        source: filters.source || undefined,
        limit: 20,
      },
      { silent: true },
    )
    trendPoints.value = data.points
    trendsSummary.value = data.summary
  } catch (e) {
    ElMessage.error(userFacingErrorText(e))
  } finally {
    trendsLoading.value = false
  }
}

function onApplyFilters() {
  void loadReportsList(1)
  void loadTrends()
}

function reloadAll() {
  void loadReportsList(page.value)
  void loadTrends()
}

async function openDetailDrawer(row: LoadReportSummaryDto) {
  if (!projectRef.value) return
  drawerVisible.value = true
  detailLoading.value = true
  selectedReport.value = null
  try {
    const { data } = await getLoadReport(projectRef.value, row.id, { silent: true })
    selectedReport.value = data.load_report
  } catch (e) {
    ElMessage.error(userFacingErrorText(e))
  } finally {
    detailLoading.value = false
  }
}

async function onDeleteReport(row: LoadReportSummaryDto) {
  if (!projectRef.value || !canManageAdmin.value) return
  const ok = await confirmAction(
    t('teamConsole.reports.confirmDeleteReport', { key: row.report_key }),
  )
  if (!ok) return
  try {
    await deleteLoadReport(projectRef.value, row.id, { silent: true })
    ElMessage.success(t('teamConsole.reports.reportDeleted'))
    if (selectedReport.value?.id === row.id) {
      drawerVisible.value = false
      selectedReport.value = null
    }
    reloadAll()
  } catch (e) {
    ElMessage.error(userFacingErrorText(e))
  }
}

watch(
  projectRef,
  (val) => {
    if (!val) return
    void loadPlansForFilter()
    void loadReportsList(1)
    void loadTrends()
  },
  { immediate: true },
)
</script>

<style scoped>
.tc-page {
  background: var(--mp-color-bg-card);
  border: 1px solid var(--mp-color-border);
  border-radius: var(--mp-radius-lg);
  padding: 20px 24px;
  display: flex;
  flex-direction: column;
  gap: 16px;
}

.tc-head {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 16px;
  flex-wrap: wrap;
}

.tc-title {
  margin: 0;
  font-size: 16px;
  font-weight: 600;
  color: var(--mp-color-text-primary);
}

.tc-subtitle {
  margin: 4px 0 0;
  font-size: 13px;
  color: var(--mp-color-text-secondary);
}

.tc-head-actions {
  display: flex;
  align-items: center;
  gap: 8px;
}

.tc-toolbar {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}

.tc-filter-select {
  width: 200px;
}

.tc-summary-grid {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(150px, 1fr));
  gap: 10px;
}

.tc-stat-card {
  border: 1px solid var(--mp-color-border);
  border-radius: var(--mp-radius-md);
  padding: 12px 14px;
  background: var(--mp-color-bg-page);
}

.tc-stat-label {
  font-size: 12px;
  color: var(--mp-color-text-secondary);
}

.tc-stat-value {
  margin-top: 4px;
  font-size: 20px;
  font-weight: 600;
  color: var(--mp-color-text-primary);
}

.tc-stat-sub {
  margin-top: 4px;
  font-size: 11px;
  color: var(--mp-color-text-secondary);
}

.tc-summary-note {
  margin: -8px 0 0;
  font-size: 12px;
  color: var(--mp-color-text-secondary);
}

.tc-section {
  border-top: 1px solid var(--mp-color-border);
  padding-top: 14px;
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.tc-section-head h2 {
  margin: 0;
  font-size: 14px;
  font-weight: 600;
  color: var(--mp-color-text-primary);
}

.tc-charts-grid {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(300px, 1fr));
  gap: 12px;
}

.tc-chart-card {
  border: 1px solid var(--mp-color-border);
  border-radius: var(--mp-radius-md);
  padding: 12px;
  background: var(--mp-color-bg-page);
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.tc-chart-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  font-size: 12px;
  font-weight: 600;
  color: var(--mp-color-text-regular);
}

.tc-trend-svg {
  width: 100%;
  height: 120px;
  display: block;
}

.tc-grid-line {
  stroke: var(--mp-color-border);
  stroke-dasharray: 4 4;
}

.tc-line-rps {
  stroke: var(--mp-color-primary);
}

.tc-line-p99 {
  stroke: var(--mp-color-warning);
}

.tc-dot-rps {
  fill: var(--mp-color-primary);
}

.tc-dot-p99 {
  fill: var(--mp-color-warning);
}

.tc-table-wrap {
  overflow-x: auto;
}

.tc-pager {
  display: flex;
  justify-content: flex-end;
}

.tc-mono {
  font-family: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
  font-size: 12px;
}

.tc-muted {
  color: var(--mp-color-text-secondary);
  font-size: 12px;
}

.tc-ops {
  display: inline-flex;
  align-items: center;
  gap: 6px;
}

.tc-op {
  background: transparent;
  border: none;
  padding: 4px;
  cursor: pointer;
  color: var(--mp-color-text-secondary);
  border-radius: var(--mp-radius-sm);
  display: inline-flex;
  align-items: center;
  justify-content: center;
}

.tc-op:hover {
  background: var(--mp-color-bg-soft);
  color: var(--mp-color-text-primary);
}

.tc-op:disabled {
  opacity: 0.4;
  cursor: not-allowed;
}

.tc-op:disabled:hover {
  background: transparent;
  color: var(--mp-color-text-secondary);
}

.tc-drawer-body {
  display: flex;
  flex-direction: column;
  gap: 16px;
}

.tc-drawer-sec h2 {
  margin: 0 0 8px;
  font-size: 13px;
  font-weight: 600;
  color: var(--mp-color-text-primary);
}
</style>
