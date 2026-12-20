<!--
  日志聚合视图 — 顶部「」菜单
  显示当前用户能访问的所有项目的变更记录（owner / member / public）。
-->
<template>
  <app-shell>
    <!--
      ★ 统一列表页骨架 .mp-*（theme.css，五页共用）。
      本页原来是「页头 + .surface 卡片包着 .toolbar + 表格」—— 一页两个框，
      且 .toolbar 是 flex 定宽硬凑（项目 200 / 类型 140 / 操作 120 / 时间 340），
      窄屏只能横向溢出。现改为查询栏栅格 + 整页一个外框。
      ⚠️ 页面描述已移除。
    -->
    <div class="mp-page" ref="pageRef">
      <div class="mp-sec mp-head">
        <h1 class="mp-title">{{ t('audit.title') }}</h1>
        <!--
          恢复「展开筛选」开关，与调用日志同一套。
          主区默认 3 个（项目/操作/关键字）——定位范围、核心动作、
          搜索，这三个最常用；「资源类型」收进展开区。
          曾删掉这个开关（当时把 5 个条件全平铺），本次是
          用户明确要求缩回 3 个，所以开关回来了，样式仍走 theme.css 的
          .au-filter-toggle（已与调用日志统一，本页不再自带副本）。
          宽容器（≥1200，5 列档）改为「4 个条件全显 + 隐藏
          开关」—— 5 列正好容下 4 条件 + 按钮，此时收起态会空出第 5 列，
          开关也无事可做。规则在
          theme.css 的 @container mp-page (min-width: 1200px) 里。
        -->
        <div class="mp-head-r">
          <el-button class="au-filter-toggle mp-filter-toggle--all-fit" @click="filterExpanded = !filterExpanded">
            <el-icon><Menu /></el-icon><span>{{ filterExpanded ? t('common.filter.collapse') : t('common.filter.expand') }}</span>
          </el-button>
        </div>
      </div>

      <!--
        查询栏：默认 3 个条件（项目/操作/关键字），第 4 个「资源类型」收在展开态。
        时间区间（since/until）不在这里 —— 本页从来只有 4 个可见条件。
        ⚠️ Enter 统一由 <form @submit.prevent> 兜住（原来只有 keyword 那个框挂了
           @keyup.enter，日期选择器里回车不会查 —— 现在任何一个条件都能回车）。
        ⚠️ 原 .toolbar 的定宽 style 全部去掉，宽度交给 .mp-grid 的固定列栅格。
      -->
      <div class="mp-sec mp-query">
        <form class="mp-query-body" @submit.prevent="onQuery">
          <!-- ⚠️ 固定列（mp-grid-fixed）：auto-fit 会让「收起 3 项 / 展开 4 项」
               排出不同列宽（收起时每列更宽），一展开就整行重排、框宽跳变。
               固定列后收起/展开的框宽一致，只有末尾按钮的跨列数变。 -->
          <div class="mp-grid mp-grid-fixed mp-grid--4">
            <div class="mp-fld">
              <span class="mp-fld-l">{{ t('audit.colProject') }}</span>
              <el-select
                v-model="filters.project_id"
                :placeholder="t('common.all')"
                clearable
                filterable
                class="page-filter-input"
              >
                <el-option
                  v-for="p in projects"
                  :key="p.id"
                  :label="`${p.name} (${p.code})`"
                  :value="p.id"
                />
              </el-select>
            </div>
            <!--
              资源类型：窄容器收起时隐藏（v-show），展开后主区正好 4 个。
              这样「带按钮时一排 3 个、展开后一排 4 个」才对得上
              与调用日志第 5 个筛选项（方法）同一套做法。
              ⚠️ 用 v-show 不用 v-if：它的值可能来自 URL，条件保留着、
              只是暂时看不见，收起来再展开不能丢。
              容器 ≥1200（5 列档）时 theme.css 会强制显示
              本项并隐藏开关（4 条件 + 按钮 = 5 格满行），所以此时
              filterExpanded 的值不再影响视觉；窄档行为完全不变。
              锚点类 au-fld-extra 给那条 @container 规则用；开关上的
              mp-filter-toggle--all-fit 表示「收起项已全部放下」，宽档才能隐藏
              调用日志也有宽档展开项，但它还有 3 项收起，开关必须保留。
            -->
            <div class="mp-fld au-fld-extra" v-show="filterExpanded">
              <span class="mp-fld-l">{{ t('audit.resourceType') }}</span>
              <el-select
                v-model="filters.resource_type"
                :placeholder="t('common.all')"
                clearable
                class="page-filter-input"
              >
                <el-option :label="t('audit.resourceProject')" value="project" />
                <el-option :label="t('audit.resourceApi')" value="api" />
                <el-option :label="t('audit.resourceExample')" value="example" />
                <el-option :label="t('audit.resourceDirectory')" value="directory" />
                <el-option :label="t('audit.resourceEnvironment')" value="environment" />
                <el-option :label="t('audit.resourceMember')" value="member" />
              </el-select>
            </div>
            <div class="mp-fld">
              <span class="mp-fld-l">{{ t('common.actions') }}</span>
              <el-select
                v-model="filters.action"
                :placeholder="t('common.all')"
                clearable
                class="page-filter-input"
              >
                <el-option :label="t('audit.opCreate')" value="create" />
                <el-option :label="t('audit.opUpdate')" value="update" />
                <el-option :label="t('audit.opDelete')" value="delete" />
                <el-option :label="t('audit.opRestore')" value="restore" />
                <el-option :label="t('audit.opRollback')" value="rollback" />
                <el-option :label="t('audit.opTakeover')" value="takeover" />
              </el-select>
            </div>
            <!-- 关键字：常驻（收起时占第 3 列）。⚠️ 必须排在「资源类型」之后、
                 按钮之前 —— 收起态的顺序因此是 项目/操作/关键字，
                 资源类型收起时只是不占位，不影响后两项的次序。 -->
            <div class="mp-fld">
              <span class="mp-fld-l">{{ t('audit.keyword') }}</span>
              <el-input
                v-model="filters.keyword"
                :placeholder="t('audit.keywordPlaceholder')"
                clearable
                class="page-filter-input"
              />
            </div>
            <!-- ⚠️ 按钮是栅格**最后一项**，不是 form 里的独立 flex 项 —— 只有这样才和
                 输入框真正并排（同一行、同一列基准）。实测放在 form 末尾时，主栅格
                 flex:1 占满整行，按钮被挤到下一行，与输入框对不齐。
                 本页只有一条栅格，按钮始终在这一条里（span 随展开态变），
                 不像调用日志那样要「两份按钮二选一」。 -->
            <!-- ⚠️ 查询栏只留「查询/重置」：导出与清理过期已移到列表操作栏（与调用日志
                 一致 —— 那两个是对一批数据的操作，不是查询条件）。 -->
            <!--
              收回 3 个条件。
              主区只留 项目/操作/关键字；「资源类型」用 v-show 收起来。
              按钮组**按状态切 span**：
              收起：3 筛选项占 1-3 列，按钮 --wide 跨 4-5 列 = 5 列满行；
              展开：4 筛选项占 1-4 列，按钮退回普通 span = 第 5 列，仍满行。
              ⚠️ 不能固定用 --wide：展开时 4 + 2 = 6 > 5，按钮会被挤到第二行，
              和调用日志展开后「按钮跟着走」的观感不一致。
            -->
            <!--
              统一查询栏栅格：
              栅格收到 --4 之后收起态 3 项 + 按钮 = 4 格正好一行，按钮**不能再是
              wide（span2）** —— 3 + 2 = 5 格会把它顶到第二行。
              ⚠️ 展开态也不加 --solo（跨满整行）：用户在 3 列档实测反馈
              「查询按钮没有和查询条件保持在同一栏」，而 --solo 会强制按钮
              起新行。用默认 `-2 / -1`（钉在最后一列）时，4 项 + 按钮 = 5 格
              在 3 列档自然落成「关键字 + 按钮」同一行，和调用日志页一致。
            -->
            <div class="mp-acts">
              <el-button type="primary" :loading="loading" @click="onQuery"><el-icon><search /></el-icon><span>{{ t('common.action.search') }}</span></el-button>
              <el-button @click="onReset"><el-icon><refresh-left /></el-icon><span>{{ t('common.action.reset') }}</span></el-button>
            </div>
          </div>
          <!--
            定稿：主区 3 个条件（项目/操作/关键字）常驻，「资源类型」
            用 v-show 收在同一条栅格里（不是另起展开区）—— 收起/展开都是 5 列满行，
            行高与宽度都不跳。本页没有第二个要收的条件，所以不建 .au-filter-more
            （那个类只服务于「展开区真的另有内容」的调用日志）。
          -->
        </form>
      </div>

      <!-- 列表操作栏：计数（本页无多选，故没有批量操作） -->
      <!-- 列表操作栏：导出 / 清理过期 从查询栏移到这里（与调用日志一致）。 -->
      <div ref="barRef" class="mp-sec mp-bar">
        <div class="mp-bar-l">
          <i18n-t keypath="common.list.totalItems" tag="span" class="mp-sel">
            <template #n><b>{{ total }}</b></template>
          </i18n-t>
          <el-button :loading="exporting" @click="onExport"><el-icon><download /></el-icon><span>{{ t('audit.export') }}</span></el-button>
          <el-button :loading="cleaning" @click="onCleanExpired"><el-icon><delete /></el-icon><span>{{ t('audit.cleanExpired') }}</span></el-button>
        </div>
        <div class="mp-bar-r" />
      </div>

      <!-- 表格外包 .mp-tbl-scroll：列宽保持自然宽度，窄屏横向滚而不被裁 -->
      <div v-loading="loading" class="mp-sec mp-tbl-scroll">
      <el-table
        ref="tableRef"
        :data="logs"
        row-key="id"
        stripe
        :empty-text="t('audit.empty')"
        size="small"
        class="audit-table"
        @expand-change="onExpandAudit"
      >
        <el-table-column type="expand" width="44" :resizable="false">
          <template #default="{ row }">
            <div class="audit-expand">
              <div v-if="expandingIds[row.id]" v-loading="true" style="min-height: 48px" />
              <audit-diff v-else :before="row.snapshot_before" :after="row.snapshot_after" />
            </div>
          </template>
        </el-table-column>
        <!-- 行号列：用 makeRowIndex 让服务端分页下的行号跨页连续（否则每页从 1 重来）。
             列宽 96px 理由见 UserManagementView 主表 # 列注释。 -->
        <el-table-column type="index" label="#" width="96" :index="rowIndex" :resizable="false" />
        <el-table-column :label="t('audit.colActor')" width="164" resizable>
          <template #default="{ row }">
            <span class="audit-actor-cell">
              <span class="audit-user">{{ row.display_name || row.username }}</span>
              <el-tooltip v-if="row.ai_step_id != null" :content="t('audit.aiBadgeTip')" placement="top">
                <el-tag size="small" type="primary" effect="plain" class="audit-ai-tag">{{ t('audit.aiBadge') }}</el-tag>
              </el-tooltip>
            </span>
          </template>
        </el-table-column>
        <el-table-column :label="t('audit.colProject')" min-width="120" resizable>
          <template #default="{ row }">
            <span class="audit-project">
              {{ projectNameOf(row.project_id) || '—' }}
            </span>
          </template>
        </el-table-column>
        <!--
          ⚠️ 列名是「操作类型」不是「操作」：行内按钮列（下方）才叫「操作」。
          修— 原先两列同名，表头出现两个「操作」，
          用户分不清哪列是操作类型、哪列是按钮。
        -->
        <el-table-column :label="t('audit.colAction')" width="120" resizable>
          <template #default="{ row }">
            <el-tag
              :type="actionTagType(row.action)"
              size="small"
              effect="light"
            >
              {{ actionLabel(row.action) }}
            </el-tag>
          </template>
        </el-table-column>
        <el-table-column :label="t('audit.colResource')" min-width="240" resizable>
          <template #default="{ row }">
            <div class="audit-resource-cell">
              <span class="audit-resource">
                <span class="audit-resource-type">{{ resourceTypeLabel(row.resource_type) }}</span>
                <button
                  v-if="auditJumpCandidate(row)"
                  type="button"
                  class="audit-resource-name audit-resource-link"
                  :title="t('audit.openResource')"
                  @click.stop="openAuditTarget(row)"
                >{{ isUuid(row.resource_name) ? formatHashId(row.resource_name) : (row.resource_name || '—') }}</button>
                <span
                  v-else
                  class="audit-resource-name"
                  :title="row.resource_name || undefined"
                >{{ isUuid(row.resource_name) ? formatHashId(row.resource_name) : (row.resource_name || '—') }}</span>
              </span>
              <span v-if="changeSummary(row)" class="audit-change-summary">
                {{ changeSummary(row) }}
              </span>
            </div>
          </template>
        </el-table-column>
        <el-table-column :label="t('audit.colTime')" width="190" resizable>
          <template #default="{ row }">
            <span class="audit-time" :title="utcTitle(row.created_at)">{{ formatTime(row.created_at) }}</span>
          </template>
        </el-table-column>
          <!--
            操作列：图标按钮。还原 = RefreshLeft；请求在途时换成旋转的
            Loading —— 原生 button 没有 :loading，靠图标类做反馈。
            不可还原的行仍保留破折号占位：这列的语义是「每条记录能否还原」，
            整列空着会让人以为列坏了。
          -->
          <el-table-column :label="t('common.actions')" width="96" align="center" resizable>
            <template #default="{ row }">
              <div v-if="canRestore(row)" class="mp-ops">
                <el-tooltip :content="t('audit.restore')" placement="top">
                  <button
                    type="button"
                    class="mp-op"
                    :aria-label="t('audit.restore')"
                    :class="{ 'is-disabled': restoringId === row.id }"
                    @click="restoringId === row.id || onRestoreAsk(row)"
                  >
                    <el-icon :size="18" :class="{ 'is-loading': restoringId === row.id }">
                      <Loading v-if="restoringId === row.id" />
                      <RefreshLeft v-else />
                    </el-icon>
                  </button>
                </el-tooltip>
              </div>
              <span v-else style="color: var(--mp-color-text-placeholder)">—</span>
            </template>
          </el-table-column>
      </el-table>
      </div>

      <!-- 分页走全局 .mp-pager；layout 去掉 total（操作栏已有「共 N 条」） -->
      <div class="mp-sec mp-pager">
        <el-pagination
          v-model:current-page="page"
          v-model:page-size="pageSize"
          :page-sizes="[20, 50, 100, 200]"
          :total="total"
          layout="prev, pager, next, sizes"
          @current-change="load"
          @size-change="onSizeChange"
        />
      </div>
    </div>
  </app-shell>
</template>

<script setup lang="ts">
import { onMounted, reactive, ref } from 'vue'
import { useScrollHint } from '@/composables/useScrollHint'
import { useTableColumnResize } from '@/utils/useContainerNarrow'
import { useRoute, useRouter } from 'vue-router'
import { useI18n } from 'vue-i18n'
import { ElMessage } from 'element-plus'
import { localNaiveToUtcIso } from '@/utils/datetime'
import {
  Delete,
  Download,
  Loading,
  Menu,
  RefreshLeft,
  Search,
} from '@/components/icons'
import AppShell from '@/components/AppShell.vue'
import AuditDiff from '@/components/AuditDiff.vue'
import { confirmAction } from '@/utils/confirm'
import { fetchAllAuditLogs, getGlobalAuditLogDetail, exportAuditLogs, cleanExpiredAudits, restoreAuditLog, type AuditLogEntry } from '@/api/audit'
import { listProjects, type Project } from '@/api/projects'
import { snapshotPayloadEqual, summarizeAuditDiff } from '@/utils/auditDiff'
import {
  auditActionLabelKey,
  auditResourceTypeLabelKey,
  canRestoreAuditEntry,
  normalizeActionKind,
  resolveAuditJumpCandidate,
  resolveAuditJumpTarget,
  type AuditJumpTarget,
} from '@/utils/auditHelpers'
import { globalSearch } from '@/api/search'
import { formatTime, utcTitle } from '@/utils/datetime'
import { makeRowIndex } from '@/utils/rowIndex'
import { formatHashId, isUuid } from '@/utils/shortId'

const logs = ref<AuditLogEntry[]>([])
/* 当前控件在 390px 下实测不溢出（scroll == client），但接入成本一行：
   一旦以后加筛选条件，按钮就会静默藏到右侧。守卫按"有几个 .mp-bar 使用者"
   穷举，新增页面不接会被 scroll-hint.test.mts 拦下。 */
const barRef = ref<HTMLElement | null>(null)
const syncBarHint = useScrollHint(barRef)
const projects = ref<Project[]>([])
const loading = ref(false)
/** 「展开筛选」开关：收起时主区只显示 3 个条件（项目/操作/关键字），
 *  「资源类型」用 v-show 藏在同一栅格里（与调用日志同一套，见 LogListView）。 */
const filterExpanded = ref(false)
/** 容器窄于 995 时藏「项目」列 —— 断点 = 藏掉它之后剩余列最小宽之和 + 5px 余量 */
/** `.mp-page` 卡片自身的 ref —— 容器宽度变化的观察目标（见 useContainerNarrow.ts） */
const pageRef = ref<HTMLElement>()
/** 主表 ref：容器宽度变化后让 EP 重算列宽（它的 observer 挂在表格自己身上，
    而表格被 min-width 钉住，容器单独变宽时不触发） */
const tableRef = ref<any>(null)
/*
 * 列集合不再随宽度藏起来了。这里只保留容器观察：
 * 宽度一变就补挂新列把手、重算 min-width、让 EP 重新算列宽。
 */
useTableColumnResize(pageRef, tableRef)
const total = ref(0)
const page = ref(1)
const pageSize = ref(20)

/** # 列行号：把 el-table 的页内下标换算成跨页连续的全局行号 */
const rowIndex = makeRowIndex(
  () => page.value,
  () => pageSize.value,
)
const filters = reactive<{
  resource_type: string | undefined
  action: string | undefined
  project_id: string | undefined
  since: string | undefined
  until: string | undefined
  keyword: string | undefined
}>({
  resource_type: undefined,
  action: undefined,
  project_id: undefined,
  since: undefined,
  until: undefined,
  keyword: undefined,
})
/** 时间区间（绑定 date-picker，查询时拆成 since/until） */
const timeRange = ref<[string, string] | null>(null)

const projectIdToName = new Map<string, string>()

function projectNameOf(id: string) {
  return projectIdToName.get(id)
}

async function loadProjects() {
  try {
    const res = await listProjects()
    projects.value = res.data.items
    projectIdToName.clear()
    res.data.items.forEach((p) => projectIdToName.set(p.id, p.name))
  } catch {
    /* 拦截器已提示 */
  }
}

let loadSeq = 0
async function load() {
  const seq = ++loadSeq
  loading.value = true
  try {
    // every(Boolean)：URL 回填可能给出半截区间（?since= 有、until 缺），
    // 那种残缺值不当筛选条件发出去，否则等于拿一个空 until 去查全程。
    if (timeRange.value?.length === 2 && timeRange.value.every(Boolean)) {
      // picker 给的是本地时间但无时区标记，后端按 UTC 与 created_at 比 ——
      // 直发会让整段筛选平移 8 小时（选 13:00–14:00 实际查 UTC 13–14 点）。
      filters.since = localNaiveToUtcIso(timeRange.value[0])
      filters.until = localNaiveToUtcIso(timeRange.value[1])
    } else {
      filters.since = undefined
      filters.until = undefined
    }
    const res = await fetchAllAuditLogs({
      page: page.value,
      page_size: pageSize.value,
      ...(filters.resource_type && { resource_type: filters.resource_type }),
      ...(filters.action && { action: filters.action }),
      ...(filters.project_id && { project_id: filters.project_id }),
      ...(filters.since && { since: filters.since }),
      ...(filters.until && { until: filters.until }),
      ...(filters.keyword?.trim() && { keyword: filters.keyword.trim() }),
    })
    if (seq !== loadSeq) return
    logs.value = res.data.items
    total.value = res.data.total
  } catch {
    /* 拦截器已提示 */
  } finally {
    if (seq === loadSeq) loading.value = false
  }
}

/* 清理超期（建议先导出取证；delete 动作永久保留） */
const cleaning = ref(false)
async function onCleanExpired() {
  const ok = await confirmAction(
    t('audit.cleanConfirm'),
    t('audit.cleanTitle'),
  )
  if (!ok) return
  cleaning.value = true
  try {
    const { data } = await cleanExpiredAudits(180)
    ElMessage.success(t('audit.cleaned', { n: data.deleted }))
    await load()
  } finally {
    cleaning.value = false
  }
}
/* 按当前筛选导出 CSV 取证包 */
const exporting = ref(false)
async function onExport() {
  exporting.value = true
  try {
    const res = await exportAuditLogs({
      ...(filters.resource_type && { resource_type: filters.resource_type }),
      ...(filters.action && { action: filters.action }),
      ...(filters.project_id && { project_id: filters.project_id }),
      ...(filters.since && { since: filters.since }),
      ...(filters.until && { until: filters.until }),
      ...(filters.keyword?.trim() && { keyword: filters.keyword.trim() }),
    })
    const blob = new Blob([res.data], { type: 'text/csv;charset=utf-8' })
    const url = URL.createObjectURL(blob)
    const a = document.createElement('a')
    a.href = url
    a.download = 'audit-logs.csv'
    a.click()
    URL.revokeObjectURL(url)
    ElMessage.success(t('audit.exportStarted'))
  } catch {
    /* 拦截器已提示 */
  } finally {
    exporting.value = false
  }
}

const { t, locale } = useI18n()
const route = useRoute()
const router = useRouter()

/** 显式查询：改完筛选条件点按钮才查（与调用日志页一致）；条件同步进 URL */
function onQuery() {
  page.value = 1
  const q: Record<string, string> = {}
  if (filters.project_id) q.project_id = String(filters.project_id)
  if (filters.resource_type) q.resource_type = filters.resource_type
  if (filters.action) q.action = filters.action
  if (filters.since) q.since = filters.since
  if (filters.until) q.until = filters.until
  if (filters.keyword?.trim()) q.keyword = filters.keyword.trim()
  router.replace({ query: q }).catch(() => {})
  load()
}

/**
 * 重置：清空全部五个条件 + 回第 1 页 + 查。
 *
 * ⚠️ 这页原先**没有**「重置」按钮（.toolbar 里只有 查询/导出/清理过期）。
 *   统一骨架要求五页的查询栏都是「查询 + 重置」（资源库/全局变量/调用日志
 *   三页早有），否则用户改了一串条件下线后只能一个个手动清。
 *   timeRange 必须一起清 —— 它绑 date-picker，只清 filters.since/until 的话
 *   选择器上还留着那段日期，下次点查询又会把它带出去（看着像「重置没生效」）。
 */
function onReset() {
  filters.resource_type = undefined
  filters.action = undefined
  filters.project_id = undefined
  filters.since = undefined
  filters.until = undefined
  filters.keyword = undefined
  timeRange.value = null
  page.value = 1
  router.replace({ query: {} }).catch(() => {})
  load()
}

/** 切换每页条数后从第一页查 */
function onSizeChange() {
  page.value = 1
  load()
}

function actionTagType(action: string) {
  const kind = normalizeActionKind(action)
  if (kind === 'create') return 'success'
  if (kind === 'update') return 'primary'
  if (kind === 'delete') return 'danger'
  if (kind === 'restore' || kind === 'rollback' || kind === 'takeover') return 'warning'
  return 'info'
}

function actionLabel(action: string) {
  const key = auditActionLabelKey(action)
  return key ? t(key) : action
}

function resourceTypeLabel(type: string) {
  const key = auditResourceTypeLabelKey(type)
  return key ? t(key) : type
}

function changeSummary(row: AuditLogEntry): string {
  return summarizeAuditDiff(row.snapshot_before, row.snapshot_after)
}

/** 接口 / 响应模板审计行 → 工作台对应页面；删除类与其它类型返回 null */
function auditJumpCandidate(row: AuditLogEntry) {
  return resolveAuditJumpCandidate(row)
}

/** 按资源 id 反查所属接口 / 项目（AI 工作流审计行 detail 里常缺 api_id） */
async function resolveJumpTargetBySearch(row: AuditLogEntry): Promise<AuditJumpTarget | null> {
  const candidate = auditJumpCandidate(row)
  if (!candidate || candidate.kind === 'directory') return null
  const queryId = candidate.exampleId ?? candidate.apiId
  if (!queryId) return null
  try {
    const { data } = await globalSearch(queryId, { silent: true })
    if (candidate.kind === 'example') {
      const hit = data.examples?.find((e) => e.id === candidate.exampleId)
      const projectId = candidate.projectId ?? hit?.project_id ?? null
      if (!hit?.api_id || !projectId) return null
      return { projectId, apiId: hit.api_id, exampleId: hit.id }
    }
    const hit = data.apis?.find((a) => a.id === candidate.apiId)
    const projectId = candidate.projectId ?? hit?.project_id ?? null
    if (!hit || !projectId) return null
    return { projectId, apiId: hit.id }
  } catch {
    return null
  }
}

let jumpSeq = 0
async function openAuditTarget(row: AuditLogEntry) {
  const seq = ++jumpSeq
  let target = resolveAuditJumpTarget(row) ?? await resolveJumpTargetBySearch(row)
  if (seq !== jumpSeq) return
  if (!target) {
    ElMessage.warning(t('audit.openResourceMissing'))
    return
  }
  if (target.directoryId) {
    router.push({
      name: 'workbench-home',
      params: { id: target.projectId },
      query: { dirId: target.directoryId },
    })
    return
  }
  router.push({
    name: 'workbench-api',
    params: { id: target.projectId, apiId: target.apiId },
    ...(target.exampleId ? { query: { exampleId: target.exampleId } } : {}),
  })
}

const expandingIds = ref<Record<string, boolean>>({})

async function onExpandAudit(row: AuditLogEntry, expandedRows: AuditLogEntry[]) {
  const isExpanded = expandedRows.some((r) => r.id === row.id)
  if (!isExpanded || !row.has_snapshots || row.snapshot_before !== null || row.snapshot_after !== null) {
    return
  }
  if (expandingIds.value[row.id]) return
  expandingIds.value = { ...expandingIds.value, [row.id]: true }
  try {
    const detail = await getGlobalAuditLogDetail(row.id)
    Object.assign(row, detail)
  } catch {
    /* 拦截器已提示 */
  } finally {
    const next = { ...expandingIds.value }
    delete next[row.id]
    expandingIds.value = next
  }
}

const restoringId = ref<string | null>(null)

function canRestore(row: AuditLogEntry) {
  return canRestoreAuditEntry(row, snapshotPayloadEqual)
}

async function onRestoreAsk(row: AuditLogEntry) {
  const ok = await confirmAction(t('audit.restoreConfirm', { resource: resourceTypeLabel(row.resource_type) }), t('audit.restoreTitle'))
  if (ok) await onRestore(row)
}
async function onRestore(row: AuditLogEntry) {
  restoringId.value = row.id
  try {
    const res = await restoreAuditLog(row.id)
    ElMessage.success(t('audit.restored'))
    for (const w of res.data?.warnings ?? []) {
      const text = locale.value === 'en' ? (w.message_en || w.message) : (w.message || w.message_en)
      if (text) ElMessage.warning({ message: text, duration: 6000 })
    }
    await load()
  } catch {
    /* 拦截器已提示 */
  } finally {
    restoringId.value = null
  }
}

onMounted(async () => {
  // ⚠️ loading 必须置在**任何 await 之前**。
  //    原先 onMounted 第一行就是 `await loadProjects()`，而 load() 里的
  //    `loading.value = true` 要等它跑完才执行 —— 于是首屏那段时间界面显示
  //    「暂无变更记录 / 共 0 条」且没有遮罩，实测慢时达数秒，用户以为项目
  // 真的没有记录。先置 true 让遮罩立即盖上（resources 页一直是这个
  //    时序，它的 onMounted 是 `() => reload(1)`，没有前置 await）。
  loading.value = true
  await loadProjects()
  // URL 优先恢复筛选；无 URL 参数才默认首个项目
  const q = route.query as Record<string, string>
  let restored = false
  if (q.project_id) {
    filters.project_id = String(q.project_id).trim() || undefined
    restored = true
  }
  if (q.resource_type) {
    filters.resource_type = q.resource_type
    // 从 URL 带回来的条件在收起态是**看不见**的 —— 不展开的话列表被它
    // 过滤着，用户却找不到是哪个条件在生效（以为「列表莫名变少」）。
    filterExpanded.value = true
    restored = true
  }
  if (q.action) {
    filters.action = q.action
    restored = true
  }
  if (q.since || q.until) {
    timeRange.value = [(q.since || ''), (q.until || '')] as [string, string]
    restored = true
  }
  if (q.keyword) {
    filters.keyword = q.keyword
    restored = true
  }
  if (projects.value.length > 0 && filters.project_id === undefined && !restored) {
    filters.project_id = projects.value[0].id
  }
  await load()
})
</script>

<style scoped>
/*
 * ⚠️ .surface / .toolbar 已随 .mp-* 骨架删除：
 * 本页原来是「页头 + .surface 卡片包着 .toolbar + 表格」，一页两个框；
 * 查询区改走全局 .mp-query 栅格后 .toolbar（flex + 逐个定宽硬凑）不再需要，
 * .surface 的卡片角色由 .mp-page 承担（整页一个框，块间 1px 分隔线）。
 * 「共 X 条」现在在 .mp-bar 的 .mp-sel 里，与其余四页同一处。
 */
.audit-user {
  font-weight: 500;
  color: var(--mp-color-text-primary);
}
/* 时间单行显示，不在日期空格处折行（与调用日志/用户管理一致） */
.audit-time {
  white-space: nowrap;
  font-size: 12.5px;
  color: var(--el-text-color-regular);
  font-variant-numeric: tabular-nums;
}
.audit-project {
  color: var(--mp-color-text-regular);
  font-size: 13px;
}
.audit-actor-cell {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  max-width: 100%;
}
.audit-ai-tag {
  flex-shrink: 0;
}
.audit-resource-cell {
  display: flex;
  flex-direction: column;
  gap: 3px;
}
.audit-resource {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  max-width: 100%;
  min-width: 0;
}
.audit-resource-type {
  flex-shrink: 0;
  font-size: 11px;
  color: var(--mp-color-text-secondary);
  background: var(--mp-color-bg-soft);
  padding: 1px 6px;
  border-radius: 4px;
}
.audit-resource-name {
  color: var(--mp-color-text-primary);
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.audit-resource-link {
  padding: 0;
  border: 0;
  background: transparent;
  font: inherit;
  line-height: inherit;
  text-align: left;
  color: var(--mp-color-primary);
  cursor: pointer;
}
.audit-resource-link:hover {
  text-decoration: underline;
}
.audit-resource-link:focus-visible {
  outline: 2px solid var(--mp-color-primary);
  outline-offset: 2px;
  border-radius: 3px;
}
.audit-change-summary {
  font-size: 12px;
  color: var(--mp-color-text-secondary);
  font-family: 'JetBrains Mono', 'SFMono-Regular', Menlo, Consolas, monospace;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  max-width: 100%;
}
.audit-expand {
  padding: 8px 16px 16px;
}
/* ⚠️ .audit-pagination 已删：分页走全局 .mp-pager（右对齐 + 内距都在那儿）。 */
</style>
