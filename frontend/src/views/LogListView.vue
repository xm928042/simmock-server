<!--
  调用日志列表 + 详情抽屉 + 手动清理。

  设计要点：
  - 过滤条件下沉到 LogFilter；列表分页；点击行打开详情抽屉
  - "清理"按钮二次确认；会带上当前筛选条件，仅清理可见集合
-->
<template>
  <!--
    ★ 统一列表页骨架 .mp-*（theme.css，五页共用）：页头 → 查询栏 → 操作栏
    → 表格 → 分页，整页一个外框，块间 1px 分隔线。
    本页是这套骨架的**参照物**（.lg-title 的 14px/600 当年就是被对齐的那一端），
    现在反过来了：它自己接入骨架，标题类从 .lg-title 换成 .mp-title。
    ⚠️ 页面描述已移除。
  -->
  <div class="mp-page" ref="pageRef">
    <div class="mp-sec mp-head">
      <h1 class="mp-title">{{ t('logs.title') }}</h1>
      <!--
        折叠开关放在页头右侧：它是**整个筛选区**
        的显隐开关，不是哪个筛选字段的动作，放在字段栅格里语义不对，
        而且占掉一个格子。
      -->
      <div class="mp-head-r">
        <!-- 展开/收起筛选项。图标与样式按用户给的参照图：☰ 三横线 + 文字，
             普通按钮（不是 link 纯文字）—— 一个可点的开关要看起来能点。 -->
        <el-button class="lg-filter-toggle" @click="filterExpanded = !filterExpanded">
          <el-icon><Menu /></el-icon><span>{{ filterExpanded ? t('common.filter.collapse') : t('common.filter.expand') }}</span>
        </el-button>
      </div>
    </div>

    <!--
      查询栏（统一骨架）：默认三条（命中状态 / 接口名称 / 路径）刚好在常见窗口下
      占满一行，定位日志最常用；其余（状态码、方法、接口 ID、模板 ID）收进
      「展开」，展开区用一条虚线与主筛选区分隔。

      ⚠️ Enter 统一由 <form @submit.prevent> 兜住（原来逐个 el-form-item 靠
         el-form 的 submit 行为）—— 与其余四页同一种写法。
    -->
    <div class="mp-sec mp-query">
      <form class="mp-query-body" @submit.prevent="onSearch">
        <div class="mp-grid mp-grid-fixed mp-grid--4">
          <div class="mp-fld">
            <span class="mp-fld-l">{{ t('logs.hitStatus') }}</span>
            <el-select v-model="hitStatus" :placeholder="t('common.all')" clearable class="page-filter-input">
              <el-option :label="t('logs.matched')" value="matched" />
              <el-option :label="t('logs.unmatched')" value="unmatched" />
            </el-select>
          </div>
          <div class="mp-fld">
            <span class="mp-fld-l">{{ t('logs.apiName') }}</span>
            <el-input v-model="filter.api_name" :placeholder="t('logs.apiNamePlaceholder')" class="page-filter-input" />
          </div>
          <div class="mp-fld">
            <span class="mp-fld-l">{{ t('logs.path') }}</span>
            <el-input v-model="filter.path" :placeholder="t('logs.pathPlaceholder')" class="page-filter-input" />
          </div>
          <!-- 宽档（容器 ≥1200，5 列档）自动显示本项：3 个常驻 + 本项 +
               按钮 = 5 格满行。其余 3 个收起项仍只在展开后出现，所以本页
               开关不挂 mp-filter-toggle--all-fit，保持可用。 -->
          <div class="mp-fld lg-fld-extra" v-show="filterExpanded">
            <span class="mp-fld-l">{{ t('logs.status') }}</span>
            <el-input-number v-model="filter.status" :min="100" :max="599" :controls="false" class="page-filter-input" :placeholder="t('logs.statusPlaceholder')" />
          </div>
          <!--
            展开才出现的四项：状态 / 方法 / 接口 ID / 模板 ID。
            常驻的只有 3 项（命中状态 / 接口名称 / 路径），
            与页头注释「默认三条」终于对上了。配合栅格的 --4（4 列上限）：
            收起 = 3 项 + 按钮 = 4 格一行满；展开 = 7 项 + 按钮 = 8 格两行满。
            修：这里原来是**两个独立栅格** —— 主栅格放 5 项、
            展开区（.lg-filter-more）再起一个 .mp-grid-fixed。4 列档下主栅格
            「方法孤零零一行，下面才是接口 ID」。合并成一个栅格后 7 项 + 按钮
            自然是 4 + (3+按钮) 两行（见 .mp-acts--tail 的注释）。
          -->
          <div class="mp-fld" v-show="filterExpanded">
            <span class="mp-fld-l">{{ t('logs.method') }}</span>
            <el-select v-model="filter.method" :placeholder="t('common.all')" clearable class="page-filter-input">
              <el-option v-for="m in METHODS" :key="m" :label="m" :value="m" />
            </el-select>
          </div>
          <div class="mp-fld" v-show="filterExpanded">
            <span class="mp-fld-l">{{ t('protocol.protocol') }}</span>
            <el-select v-model="filter.protocol" :placeholder="t('protocol.allProtocols')" clearable class="page-filter-input">
              <el-option v-for="p in PROTOCOL_OPTIONS" :key="p" :label="protocolOptionLabel(p)" :value="p" />
            </el-select>
          </div>
          <div class="mp-fld" v-show="filterExpanded">
            <span class="mp-fld-l">{{ t('logs.apiId') }}</span>
            <el-input v-model="filter.api_id" clearable class="page-filter-input" :placeholder="t('logs.uuidPrefixPlaceholder')" />
          </div>
          <div class="mp-fld" v-show="filterExpanded">
            <span class="mp-fld-l">{{ t('logs.templateId') }}</span>
            <el-input v-model="filter.example_id" clearable class="page-filter-input" :placeholder="t('logs.uuidPrefixPlaceholder')" />
          </div>
          <!--
            ⚠️ 按钮是栅格的**最后一项**，不是 flex 行内的独立项 —— 只有这样才和
            输入框真正并排（同一行、同一列基准）。之前 .mp-acts 单独占一行，
            展开态也不再换到第二份按钮（原来主栅格/展开区各放一份按状态二选一），
            两份 DOM 会让「展开后按钮归属哪个栅格」变成隐式约定 —— 合并后只有一份。
            ⚠️ 按钮组用默认列位（-2 / -1 = 最后一列的 1 格），不要另加类：
            1 / -1 看着像"最后一列"，实际是 start==end 的空跨度，浏览器会
            把按钮推到**显式网格之外的隐式列**，每档凭空多出一列（实测
            3 列档显示成 4 列、1 列档显示成 2 列）。
          -->
          <div class="mp-acts">
            <el-button type="primary" :loading="loading" @click="onSearch">
              <el-icon><search /></el-icon><span>{{ t('common.action.search') }}</span>
            </el-button>
            <el-button @click="onReset">
              <el-icon><refresh-left /></el-icon><span>{{ t('common.action.reset') }}</span>
            </el-button>
          </div>
        </div>
      </form>
    </div>

    <!--
      列表操作栏（统一骨架 .mp-bar）：只放**批量操作**与选中计数。
      查询 / 重置已归查询栏；导出按图 3 的决定也归查询栏一侧 —— 但本页导出是
      带下拉（CSV / JSON）的复合按钮，和「删除选中」「清理」同属「对一批数据
      做什么」，放操作栏更贴近语义，故留在这里。
    -->
    <div ref="barRef" class="mp-sec mp-bar">
      <div class="mp-bar-l">
        <!--
          ⚠️ 「共 N 条」必须在最前：其余四页都是这个顺序，调用日志原来把它放在
          操作栏末尾，五页扫过去起点不齐（用户反馈）。
        -->
        <i18n-t keypath="common.list.totalItems" tag="span" class="mp-sel">
          <template #n><b>{{ total }}</b></template>
        </i18n-t>
        <i18n-t keypath="logs.selectedItems" tag="span" class="mp-sel">
          <template #n>
            <el-button
              link
              type="primary"
              :icon="CircleCheck"
              :disabled="selectedCount === 0"
              @click="selectedVisible = true"
            >{{ selectedCount }}</el-button>
          </template>
        </i18n-t>
        <el-button
          v-if="selectedCount > 0"
          link
          type="primary"
          @click="clearSelection"
        ><el-icon><close /></el-icon><span>{{ t('logs.clear') }}</span></el-button>
        <el-button
          :disabled="clearing || selectedCount === 0"
          @click="onDeleteSelected"
        >
          <el-icon><delete /></el-icon><span>{{ t('logs.deleteSelected') }}</span>
        </el-button>
        <el-dropdown trigger="click" :disabled="clearing" @command="onClearCommand">
          <el-button :loading="clearing" :disabled="clearing">
            <el-icon><delete /></el-icon><span>{{ t('logs.clean') }}</span><el-icon class="lg-cd-arrow"><ArrowDown /></el-icon>
          </el-button>
          <template #dropdown>
            <el-dropdown-menu>
              <el-dropdown-item command="expired">{{ t('logs.cleanExpired') }}</el-dropdown-item>
              <el-dropdown-item command="filtered">{{ t('logs.cleanFiltered') }}</el-dropdown-item>
              <el-dropdown-item command="all" divided>{{ t('logs.cleanAll') }}</el-dropdown-item>
            </el-dropdown-menu>
          </template>
        </el-dropdown>
        <el-dropdown trigger="click" @command="onExportCommand">
          <el-button plain :loading="exporting">
            <el-icon><download /></el-icon><span>{{ t('logs.export') }}</span><el-icon class="lg-cd-arrow"><ArrowDown /></el-icon>
          </el-button>
          <template #dropdown>
            <el-dropdown-menu>
              <el-dropdown-item command="csv">{{ t('logs.exportCsv') }}</el-dropdown-item>
              <el-dropdown-item command="json">{{ t('logs.exportJson') }}</el-dropdown-item>
            </el-dropdown-menu>
          </template>
        </el-dropdown>
      </div>
      <!-- 总数只在这里报：分页器 layout 里的 total 与它重复（实测同一个 69），
           重复一遍只会挤占按钮行。故分页器 layout 去掉 total。
           ⚠️ 位置与其余四页一致放在 .mp-bar-l 左侧（用 .mp-sel 而不是 .mp-total：
           后者在 XS 档会被 display:none 藏掉，而窄屏才更需要知道总数）。 -->
    </div>

    <!-- 表格外包 .mp-tbl-scroll：11 列在窄屏下横向滚，不被 .app-main 裁掉 -->
    <div v-loading="loading" class="mp-sec mp-tbl-scroll">
    <el-table
      ref="tableRef"
      :data="rows"
      stripe
      row-key="id"
      size="small"
      @row-click="onRowClick"
      @selection-change="onSelectionChange"
      >
      <el-table-column type="selection" width="44" :selectable="() => true" :reserve-selection="true" :resizable="false" />
      <!-- 行号列：用 makeRowIndex 让服务端分页下的行号跨页连续（否则每页从 1 重来）。
           列宽 96px 理由见 UserManagementView 主表 # 列注释。 -->
      <el-table-column type="index" label="#" min-width="64" :index="rowIndex" :resizable="false" />
      <el-table-column prop="request_method" :label="t('logs.method')" width="84" resizable>
        <template #default="{ row }">
          <protocol-badge :protocol="row.protocol" :method="row.request_method" :path="row.request_path" size="sm" />
        </template>
      </el-table-column>
      <el-table-column prop="request_path" :label="t('logs.path')" min-width="150" show-overflow-tooltip resizable>
        <template #default="{ row }">
          <span>{{ row.request_path }}</span>
        </template>
      </el-table-column>
      <el-table-column prop="api_name" :label="t('logs.apiName')" min-width="110" show-overflow-tooltip resizable>
        <template #default="{ row }">
          <span v-if="row.api_name" class="lg-api-name">{{ row.api_name }}</span>
          <span v-else class="lg-stub-empty">-</span>
        </template>
      </el-table-column>
      <el-table-column prop="response_status" :label="t('logs.status')" width="72" resizable>
        <template #default="{ row }">
          <el-tag :type="row.response_status >= 500 ? 'danger' : row.response_status >= 400 ? 'warning' : 'success'" size="small">
            {{ row.response_status }}
          </el-tag>
        </template>
      </el-table-column>
      <el-table-column :label="t('logs.colHit')" min-width="96" resizable>
        <template #default="{ row }">
          <el-tag
            v-if="row.matched_rule === 'stub_miss' || (row.api_id && !row.example_id && row.response_status === 406)"
            size="small"
            type="warning"
            effect="plain"
          >{{ t('logs.ruleStubMiss') }}</el-tag>
          <el-tag v-else-if="row.api_id" size="small" type="success" effect="plain">{{ t('logs.matched') }}</el-tag>
          <el-tag v-else size="small" type="warning" effect="plain">{{ t('logs.unmatched') }}</el-tag>
        </template>
      </el-table-column>
      <el-table-column :label="t('logs.colTemplate')" min-width="150" show-overflow-tooltip resizable>
        <template #default="{ row }">
          <span v-if="row.example_id && row.api_id" class="lg-stub">
            <span
              class="lg-stub-id"
              :title="t('common.copy.clickToCopyId', { id: row.example_id })"
              @click.stop="onCopyId(row.example_id)"
            >#{{ shortId(row.example_id) }}</span>
            <span v-if="row.example_name" class="lg-stub-name">{{ row.example_name }}</span>
            <el-tooltip :content="t('logs.viewTemplate')" placement="top">
              <el-button
                link
                type="primary"
                size="small"
                class="lg-stub-go"
                @click.stop="goExample(row)"
              ><el-icon><TopRight /></el-icon></el-button>
            </el-tooltip>
          </span>
          <span v-else-if="row.example_id" class="lg-stub">
            <span
              class="lg-stub-id"
              :title="t('common.copy.clickToCopyId', { id: row.example_id })"
              @click.stop="onCopyId(row.example_id)"
            >#{{ shortId(row.example_id) }}</span>
            <span v-if="row.example_name" class="lg-stub-name">{{ row.example_name }}</span>
          </span>
          <span v-else class="lg-stub-empty">—</span>
        </template>
      </el-table-column>
        <el-table-column :label="t('logs.colLatency')" width="96" resizable>
          <template #default="{ row }">
            <el-tooltip
              :content="t('logs.latencyTip', { render: row.latency_ms ?? '-', delay: row.delay_ms ?? 0 })"
              placement="top"
            >
              <span>{{ row.total_ms ?? row.latency_ms }}</span>
            </el-tooltip>
          </template>
        </el-table-column>
      <el-table-column prop="client_ip" :label="t('logs.colClient')" width="152" resizable>
        <template #default="{ row }">
          <el-tooltip
            v-if="row.ai_step_id != null"
            :content="row.ai_actor ? t('logs.aiSourceTip', { actor: row.ai_actor }) : t('logs.aiSourceTipAnon')"
            placement="top"
          >
            <span class="lg-ai-client">
              <el-tag size="small" type="primary" effect="plain">{{ t('logs.aiSourceTag') }}</el-tag>
              <span v-if="row.ai_actor" class="lg-ai-actor">{{ row.ai_actor }}</span>
            </span>
          </el-tooltip>
          <span v-else>{{ row.client_ip }}</span>
        </template>
      </el-table-column>
      <el-table-column prop="created_at" :label="t('logs.colTime')" width="160" resizable>
        <template #default="{ row }">
          <span class="lg-time" :title="utcTitle(row.created_at)">{{ formatTime(row.created_at) }}</span>
        </template>
      </el-table-column>
    </el-table>
    </div>

    <!-- 分页走全局 .mp-pager。layout 去掉 total：操作栏已经有「共 N 条」，
         两处显示同一个数是冗余（原注释即此理由）。 -->
    <div class="mp-sec mp-pager">
      <el-pagination
        :current-page="filter.page"
        :page-size="filter.page_size"
        :total="total"
        layout="prev, pager, next, sizes"
        :page-sizes="[20, 50, 100, 200]"
        @current-change="onPage"
        @size-change="onSize"
      />
    </div>
  </div>

  <!-- ⚠️ 抽屉与弹窗放在 .mp-page **外面**：.mp-page 有 overflow:hidden（圆角裁切用），
       留在里面会被它裁掉一角。 -->
  <log-detail-drawer
    v-model:visible="detailOpen"
    :detail="detail"
    :project-id="projectId"
    :project-code="workbenchProject?.code || ''"
  />

    <!-- 已选清单：点“已选 N 条”查看，可逐个取消勾选 -->
    <el-dialog v-model="selectedVisible" :title="t('logs.selectedTitle')" width="920px">
      <el-table :data="selectedList" :empty-text="t('logs.emptySelected')" max-height="360">
        <!-- 行号列：本表不分页，页内下标即全局行号，无需 :index。
             列宽 96px 理由见本文件上方主表。 -->
        <el-table-column type="index" label="#" width="96" />
        <el-table-column prop="request_method" :label="t('logs.method')" width="84">
          <template #default="{ row }">
            <protocol-badge :protocol="row.protocol" :method="row.request_method" :path="row.request_path" size="sm" />
          </template>
        </el-table-column>
        <el-table-column prop="api_name" :label="t('logs.apiName')" min-width="110" show-overflow-tooltip>
          <template #default="{ row }">
            {{ row.api_name || '—' }}
          </template>
        </el-table-column>
        <el-table-column prop="request_path" :label="t('logs.path')" min-width="150" show-overflow-tooltip />
        <el-table-column prop="example_name" :label="t('logs.colName')" min-width="120" show-overflow-tooltip>
          <template #default="{ row }">
            {{ row.example_name || '—' }}
          </template>
        </el-table-column>
        <el-table-column prop="response_status" :label="t('logs.status')" width="72" />
        <el-table-column prop="created_at" :label="t('logs.colTime')" width="160">
          <template #default="{ row }">
            <span class="lg-time" :title="utcTitle(row.created_at)">{{ formatTime(row.created_at) }}</span>
          </template>
        </el-table-column>
        <el-table-column :label="t('common.actions')" width="80" align="right">
          <template #default="{ row }">
            <el-button class="mp-icon-danger" link size="small" @click="unselectLog(row.id)" :icon="Delete">{{ t('common.action.remove') }}</el-button>
          </template>
        </el-table-column>
      </el-table>
      <template #footer>
        <el-button @click="clearSelection" :icon="Close">{{ t('logs.clear') }}</el-button>
        <el-button type="primary" @click="selectedVisible = false" :icon="Close">{{ t('common.action.close') }}</el-button>
      </template>
    </el-dialog>
</template>

<script setup lang="ts">
// 同 ProjectVarsView / AssetLibraryView：声明只为吃掉 WorkbenchView 经 router-view
// 透传的 @api-basic-saved，避免 fragment 根节点下的 extraneous non-emits listener 告警。
// 本页不会 emit 该事件。
defineEmits<{ (e: 'api-basic-saved'): void }>()
import { computed, inject, nextTick, onBeforeUnmount, onMounted, reactive, ref, shallowRef, watch, type Ref } from 'vue'
import { useTableColumnResize } from '@/utils/useContainerNarrow'
import { useScrollHint } from '@/composables/useScrollHint'
import { useRoute, useRouter } from 'vue-router'
import { ArrowDown, CircleCheck, Close, Delete, Download, Menu, RefreshLeft, Search, TopRight } from '@/components/icons'
import { ElMessage, ElMessageBox } from 'element-plus'
import { useI18n } from 'vue-i18n'

import {
    clearLogs,
    cleanExpiredLogs,
    exportLogs,
    getLogDetail,
  listLogs,
  type LogBrief,
  type LogDetail,
  type LogFilter,
} from '@/api/logs'
import LogDetailDrawer from '@/components/workbench/LogDetailDrawer.vue'
import ProtocolBadge from '@/components/workbench/ProtocolBadge.vue'
import type { ApiProtocol } from '@/api/apis'
import { PROTOCOL_OPTIONS, normalizeProtocol } from '@/utils/protocolMeta'
import { formatTime, utcTitle } from '@/utils/datetime'
import { copyToClipboard } from '@/utils/clipboard'
import { isCanceledError } from '@/utils/errorText'
import { makeRowIndex } from '@/utils/rowIndex'
import { shortId } from '@/utils/shortId'
import { onAssistantApplied, shouldReloadRequestLogs } from '@/utils/assistantApplied'

const METHODS = ['GET', 'POST', 'PUT', 'DELETE', 'PATCH', 'HEAD', 'OPTIONS']

const { t } = useI18n()

function protocolOptionLabel(p: ApiProtocol): string {
  switch (normalizeProtocol(p)) {
    case 'graphql': return t('protocol.nameGraphql')
    case 'sse': return t('protocol.nameSse')
    case 'websocket': return t('protocol.nameWebsocket')
    case 'grpc': return t('protocol.nameGrpc')
    default: return t('protocol.nameHttp')
  }
}

const hitStatus = ref<'matched' | 'unmatched' | ''>('')

const route = useRoute()
const router = useRouter()
// 项目 id 跟着路由参数走，切项目时 watch 会重新触发 load。
// 之前直接 ``Number(route.params.id)`` 一次取值，路由变化时 projectId 不变，
// 会出现进了 B 项目还在拉 A 项目日志的诡异问题。
const projectId = computed(() => String(route.params.id || ''))
const workbenchProject = inject<Ref<{ code?: string } | null>>('workbenchProject', ref(null))

const filter = reactive<LogFilter>({
  method: undefined,
  protocol: undefined,
  status: undefined,
  path: undefined,
  api_name: undefined,
  api_id: undefined,
  example_id: undefined,
  page: 1,
  // ⚠️ 默认 20，与其余四页一致。
  // 此前这里是 50，是五页里唯一的例外 —— 用户反馈「默认选中了展示 50 条」。
  page_size: 20,
})

/**
 * 窄屏收列（两档）。断点由**容器宽度**决定（`.mp-page` 卡片自身），不是视口 ——
 * 左侧栏收起会改变内容宽度 169px 却不触发 window.resize，用视口会判错，
 * 见 utils/useContainerNarrow.ts。
 *
 * 两档的理由：一档收 4 列后 6 列合计约 690px，768px 视口（容器 599px）仍超；
 * 所以第二档再收 2 列，只剩 4 列约 516px，768 及以下都放得下。
 */
const pageRef = ref<HTMLElement>()
/** 主表 ref：容器宽度变化时让 EP 重算列宽（它的 observer 挂在表格自己身上，
    而表格被 min-width:max-content 钉住，容器单独变宽时不触发） */
const tableRef = ref<any>(null)
/*
 * 列集合不再随宽度藏起来了。这里只保留容器观察：
 * 宽度一变就补挂新列把手、重算 min-width、让 EP 重新算列宽。
 */
useTableColumnResize(pageRef, tableRef)
const rows = shallowRef<LogBrief[]>([])
const total = ref(0)
const loading = ref(false)
const detail = ref<LogDetail | null>(null)
const detailOpen = ref(false)
const filterExpanded = ref(false)
const clearing = ref(false)

/** # 列行号：把 el-table 的页内下标换算成跨页连续的全局行号（本表分页状态在 filter 上） */
const rowIndex = makeRowIndex(
  () => filter.page,
  () => filter.page_size,
)

/* 从 URL 恢复筛选（分享链接可复现） */
function restoreFromQuery() {
  const q = route.query as Record<string, string>
  if (q.method) filter.method = q.method
  if (q.protocol) filter.protocol = q.protocol
  if (q.status) filter.status = Number(q.status) || undefined
  if (q.path) filter.path = q.path
  if (q.api_name) filter.api_name = q.api_name
  if (q.api_id) filter.api_id = String(q.api_id).trim() || undefined
  if (q.example_id) filter.example_id = String(q.example_id).trim() || undefined
  if (q.matched_rule) filter.matched_rule = q.matched_rule
  if (q.hit === 'matched' || q.hit === 'unmatched') {
    hitStatus.value = q.hit
  } else if (q.unmatched_only === 'true') {
    hitStatus.value = 'unmatched'
  } else if (q.matched_only === 'true') {
    hitStatus.value = 'matched'
  }
}

/** 收在「展开」里的筛选字段：默认不可见 */
const COLLAPSED_KEYS = ['status', 'method', 'protocol', 'api_id', 'example_id'] as const

/**
 * 折叠区带值时自动撑开「展开」。
 * 状态码这类条件已挪进折叠区，若带着 ?status=404 打开页面却看不到条件，
 * 用户会以为列表莫名变空——所以从 URL 恢复后只要折叠区有值就自动展开。
 */
function autoExpandIfHiddenFilter() {
  const has = COLLAPSED_KEYS.some((k) => {
    const v = filter[k]
    return v !== undefined && v !== null && v !== ('' as unknown)
  })
  if (has) filterExpanded.value = true
}

let logsEpoch = 0
let logsReloadQueued = false
let logsLoadSeq = 0
let logsLoadController: AbortController | null = null
let stopAssistantApplied: (() => void) | null = null

onMounted(() => {
  restoreFromQuery()
  autoExpandIfHiddenFilter()
  load()
  stopAssistantApplied = onAssistantApplied((detail) => {
    if (!shouldReloadRequestLogs(detail, projectId.value)) return
    if (logsReloadQueued) return
    logsReloadQueued = true
    const epoch = logsEpoch
    const pid = projectId.value
    queueMicrotask(() => {
      logsReloadQueued = false
      if (epoch !== logsEpoch || projectId.value !== pid) return
      void load()
    })
  })
})
onBeforeUnmount(() => {
  logsEpoch += 1
  logsReloadQueued = false
  logsLoadSeq += 1
  detailSeq += 1
  logsLoadController?.abort()
  logsLoadController = null
  stopAssistantApplied?.()
  stopAssistantApplied = null
})
// immediate:false 是为了不和 onMounted 重复拉一次
watch(() => route.params.id, () => {
  logsEpoch += 1
  logsReloadQueued = false
  logsLoadSeq += 1
  detailSeq += 1
  logsLoadController?.abort()
  logsLoadController = null
  loading.value = false
  void load()
}, { immediate: false })

async function load() {
  // 兜底：路由参数尚未就绪时直接返回，避免 NaN 进入查询且同步复位 loading
  if (!projectId.value || Number.isNaN(projectId.value)) {
    loading.value = false
    return
  }
  logsLoadController?.abort()
  const ac = new AbortController()
  logsLoadController = ac
  const seq = ++logsLoadSeq
  loading.value = true
  try {
    const params = buildParams()
    const { data } = await listLogs(projectId.value, params, { signal: ac.signal })
    if (seq !== logsLoadSeq || ac.signal.aborted) return
    rows.value = data.items
    total.value = data.total
    // 用本页新鲜数据刷新缓存里的同 id 记录
    for (const r of rows.value) {
      if (selectedMap.value.has(r.id)) selectedMap.value.set(r.id, r)
    }
    // 按缓存回显本页勾选（双向同步）
    await nextTick()
    if (seq !== logsLoadSeq || ac.signal.aborted) return
    if (tableRef.value?.toggleRowSelection) {
      for (const r of rows.value) {
        tableRef.value.toggleRowSelection(r, selectedMap.value.has(r.id))
      }
    }
  } catch (e: any) {
    if (isCanceledError(e) || ac.signal.aborted || seq !== logsLoadSeq) return
    throw e
  } finally {
    if (logsLoadController === ac) logsLoadController = null
    if (seq === logsLoadSeq) loading.value = false
  }
}

function buildParams(): LogFilter {
  const out: LogFilter = { ...filter }
  delete out.unmatched_only
  delete out.matched_only
  if (hitStatus.value === 'unmatched') {
    out.unmatched_only = true
  } else if (hitStatus.value === 'matched') {
    out.matched_only = true
  }
  // 去掉空值字段
  const clean: any = {}
  Object.entries(out).forEach(([k, v]) => {
    if (v === '' || v === null || v === undefined) return
    clean[k] = v
  })
  return clean
}

function buildFilterOnlyParams(): LogFilter {
  const { page: _page, page_size: _pageSize, ...filtersOnly } = buildParams()
  return filtersOnly
}

function onSearch() {
  filter.page = 1
  // 筛选进 URL，分享可复现
  const q: Record<string, string> = {}
  const params = buildParams() as Record<string, unknown>
  for (const [k, v] of Object.entries(params)) {
    if (k === 'page' || k === 'page_size' || k === 'matched_only' || k === 'unmatched_only') continue
    if (v !== undefined && v !== null && v !== '') q[k] = String(v)
  }
  if (hitStatus.value) q.hit = hitStatus.value
  router.replace({ query: q }).catch(() => {})
  load()
}

function onReset() {
  Object.assign(filter, {
    method: undefined,
    protocol: undefined,
    status: undefined,
    path: undefined,
    api_name: undefined,
    api_id: undefined,
    example_id: undefined,
    matched_rule: undefined,
    unmatched_only: undefined,
    matched_only: undefined,
    since: undefined,
    until: undefined,
    page: 1,
  })
  hitStatus.value = ''
  router.replace({ query: {} }).catch(() => {})
  load()
}

function onPage(p: number) {
  filter.page = p
  load()
}
function onSize(s: number) {
  filter.page_size = s
  filter.page = 1
  load()
}

let detailSeq = 0
async function onRowClick(row: LogBrief) {
  if (!projectId.value) return
  const seq = ++detailSeq
  try {
    const { data } = await getLogDetail(projectId.value, row.id)
    if (seq !== detailSeq) return
    detail.value = data
    detailOpen.value = true
  } catch {
    /* 拦截器已提示；阻断 unhandled rejection */
  }
}

/** 跳到命中模板：打开对应接口详情并选中该模板（止冒泡，避免同时打开详情抽屉） */
function goExample(row: LogBrief) {
  if (!row.api_id || !row.example_id || !projectId.value) return
  router.push({
    name: 'workbench-api',
    params: { id: projectId.value, apiId: row.api_id },
    query: { exampleId: String(row.example_id) },
  })
}

async function onCopyId(id: string) {
  if (!id) return
  try {
    await copyToClipboard(id)
    ElMessage.success(t('common.copy.idCopied', { id }))
  } catch {
    ElMessage.error(t('common.copy.failed'))
  }
}

/** 跨页勾选缓存（翻页/重查不丢），存整行以便已选清单展示 */
const selectedMap = ref(new Map<string, LogBrief>())
const selectedCount = computed(() => selectedMap.value.size)

/**
 * 窄屏滚动提示：工具条在 390px 下能横向滚
 * （实测 scrollWidth 482 vs clientWidth 261），但没有任何"右边还有东西"的线索。
 * 由 useScrollHint 在溢出时加 .mp-bar--scrollable，theme.css 用 mask 做右端渐隐。
 */
const barRef = ref<HTMLElement | null>(null)
const syncBarHint = useScrollHint(barRef)
const selectedList = computed(() => [...selectedMap.value.values()])
/* ⚠️ 勾选/取消勾选会增删「删除选中」按钮，而按钮显隐**不改变容器尺寸**，
   ResizeObserver 捕不到 —— 必须在选中数变化后手动同步一次。
   用 nextTick：Vue 的 DOM 更新在 watch 回调之后，此刻 scrollWidth 还是旧值
   （第一版没加 nextTick，实测提示晚一轮才出现）。 */
watch(selectedCount, () => nextTick(syncBarHint))
const selectedVisible = ref(false)

/** 合并本页勾选变化进缓存：本页出现但未选中的剔除，选中的并入 */
function onSelectionChange(pageRows: LogBrief[]) {
  const pageIds = new Set(rows.value.map((r) => r.id))
  const checked = new Set(pageRows.map((r) => r.id))
  for (const r of rows.value) {
    if (checked.has(r.id)) selectedMap.value.set(r.id, r)
    else selectedMap.value.delete(r.id)
  }
  for (const r of pageRows) {
    if (!pageIds.has(r.id)) selectedMap.value.set(r.id, r)
  }
}
function clearSelection() {
  selectedMap.value.clear()
  tableRef.value?.clearSelection?.()
}
/** 已选清单里逐个取消勾选 */
function unselectLog(id: string) {
  selectedMap.value.delete(id)
  const row = rows.value.find((r) => r.id === id)
  if (row) tableRef.value?.toggleRowSelection(row, false)
}

/**
 * 删除勾选的日志。
 * 直接调后端 DELETE /projects/{id}/logs?ids=... 走"按 id 删除"分支，
 * 忽略当前筛选条件，防止勾选的行不在筛选范围内被误漏。
 */
async function onDeleteSelected() {
  if (clearing.value || selectedMap.value.size === 0) return
  try {
    await ElMessageBox.confirm(
      t('logs.deleteSelectedConfirm', { n: selectedMap.value.size }),
      t('logs.deleteSelectedTitle'),
      { type: 'warning', confirmButtonText: t('common.action.delete'), cancelButtonText: t('common.action.cancel') },
    )
  } catch {
    return
  }
  clearing.value = true
  try {
    const { data } = await clearLogs(projectId.value, undefined, [...selectedMap.value.keys()])
    ElMessage.success(t('logs.deleted', { n: data.deleted }))
    clearSelection()
    await load()
  } catch {
    /* 拦截器已提示 */
  } finally {
    clearing.value = false
  }
}

/**
 * 下拉「导出」：按当前筛选导出 CSV/JSON（后端上限 2 万条），浏览器直接下载。
 */
const exporting = ref(false)
async function onExportCommand(cmd: 'csv' | 'json') {
  exporting.value = true
  try {
    const res = await exportLogs(projectId.value, buildParams(), cmd)
    const blob = new Blob([res.data], {
      type: cmd === 'csv' ? 'text/csv;charset=utf-8' : 'application/json',
    })
    const url = URL.createObjectURL(blob)
    const a = document.createElement('a')
    a.href = url
    a.download = `logs-${projectId.value}.${cmd}`
    a.click()
    URL.revokeObjectURL(url)
    ElMessage.success(t('logs.exportStarted'))
  } catch {
    /* 拦截器已提示 */
  } finally {
    exporting.value = false
  }
}

/**
 * 下拉「清理」两个动作：
 * - filtered：按当前筛选条件删（含 method/status/path/rule/since/until）
 * - all：删除本项目全部日志（更严格的二次确认）
 */
async function onClearCommand(cmd: 'filtered' | 'all' | 'expired') {
  if (clearing.value) return
  if (cmd === 'expired') {
    clearing.value = true
    try {
      const { data } = await cleanExpiredLogs(projectId.value)
      ElMessage.success(t('logs.cleanedExpired', { n: data.deleted }))
      await load()
    } catch {
      /* 未设保留期 400 由拦截器提示 */
    } finally {
      clearing.value = false
    }
    return
  }
  if (cmd === 'filtered') {
    const filterParams = buildFilterOnlyParams()
    try {
      await ElMessageBox.confirm(
        t('logs.cleanFilteredConfirm'),
        t('logs.cleanFilteredTitle'),
        { type: 'warning', confirmButtonText: t('logs.clean'), cancelButtonText: t('common.action.cancel') },
      )
    } catch {
      return
    }
    clearing.value = true
    try {
      const { data } = await clearLogs(projectId.value, filterParams)
      ElMessage.success(t('logs.cleaned', { n: data.deleted }))
      clearSelection()
      await load()
    } catch {
      /* 拦截器已提示 */
    } finally {
      clearing.value = false
    }
    return
  }
  // 全部清空：不带任何筛选也不带 ids
  try {
    await ElMessageBox.confirm(
      t('logs.cleanAllConfirm'),
      t('logs.cleanAllTitle'),
      {
        type: 'error',
        confirmButtonText: t('logs.cleanAllButton'),
        cancelButtonText: t('common.action.cancel'),
        confirmButtonClass: 'el-button--danger',
      },
    )
  } catch {
    return
  }
  clearing.value = true
  try {
    const { data } = await clearLogs(projectId.value, undefined)
    ElMessage.success(t('logs.cleanedAll', { n: data.deleted }))
    clearSelection()
    await load()
  } catch {
    /* 拦截器已提示 */
  } finally {
    clearing.value = false
  }
}

</script>

<style scoped>

/* el-input-number 默认居中（is-center），与 el-input / el-select 的左对齐不一致，
   统一为左。本规则与 EP 的 `.el-input.is-center .el-input__inner` 特异度相同
   (0,3,0)，只能靠样式表先后顺序取胜 —— dev 与 prod 打包顺序不保证一致，
   故加 !important 断掉这个隐患。
   选择器从 .lg-filter-input 改为 .mp-query（控件已不用 .lg-filter-input 包着，
   但左对齐这件事与包它的类无关）。 */
.mp-query :deep(.el-input__inner) { text-align: left !important; }

/* 折叠开关（仍在模板里用，只是从标题行搬到了 .mp-head-r） */
/*
 * .lg-filter-toggle 的样式整块删除，统一走 theme.css。
 * 原先这里是 `font-size:12px !important; padding:0 !important; height:auto`
 * （配 link 型按钮的旧写法）—— 带 !important，把 theme.css 里两页统一的
 * 「☰ 图标 + 文字 + 普通按钮」规格全压掉了。结果调用日志的开关是纯文字
 * link 样式，日志是普通按钮样式，两页不一致（用户实测发现）。
 * scoped 样式的 !important 会跨作用域赢过全局样式，这是它能压住的根本原因。
 */



/* 时间单行显示，不在日期空格处折行 */
.lg-time {
  white-space: nowrap;
  font-size: 12.5px;
  color: var(--el-text-color-regular);
  font-variant-numeric: tabular-nums;
}


/* 方法 tag 配色取 theme.css 的 --mp-chip-*：白字压 EP 默认饱和色只有 2.2~3.1:1，
   这里全部 ≥4.5:1（唯一真源在 theme.css，勿再手写色值）。 */
.m-tag {
  font-size: 11px;
  font-weight: 700;
  padding: 1px 5px;
  border-radius: 3px;
  color: #fff;
}
.m-get { background: var(--mp-chip-get-solid); }
.m-post { background: var(--mp-chip-post-solid); }
.m-put { background: var(--mp-chip-put-solid); }
.m-delete { background: var(--mp-chip-delete-solid); }
.m-patch { background: var(--mp-chip-patch-solid); }
.m-head, .m-options { background: var(--mp-chip-head-solid); }

/* 规则字段 label 旁的问号图标 + tooltip 文案 */
.lg-stub {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 12px;
  max-width: 100%;
  min-width: 0;
  overflow: hidden;
}
/* 模板列查看按钮：紧凑，不撑行高 */
.lg-stub-go {
  padding: 0;
  min-height: 0;
  flex-shrink: 0;
}
.lg-stub-id {
  flex-shrink: 0;
  padding: 0 6px;
  border-radius: 4px;
  background: var(--mp-color-primary-soft);
  color: var(--mp-color-primary);
  font-family: var(--el-font-family-mono, monospace);
  font-weight: 600;
  font-variant-numeric: tabular-nums;
  cursor: pointer;
}
.lg-stub-name {
  color: var(--mp-color-text-primary);
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
/* 「无模板名/无接口名」的占位破折号。
   原来是 var(--mp-color-text-secondary)（EP 旧文字色，chip-contrast 的 BANNED 表成员），白底 1.75:1 ——
   低到连"这里有个占位符"都看不出来。改用 --mp-color-text-secondary
   （#64748b，4.76:1）：仍是辅助色不会抢注意力，但看得见。 */
.lg-stub-empty {
  color: var(--mp-color-text-secondary);
}
.lg-api-name {
  font-size: 12px;
  color: var(--mp-color-text-primary);
}
.lg-ai-client {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  max-width: 100%;
}
.lg-ai-actor {
  font-size: 12px;
  color: var(--mp-color-text-regular);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
/*
 * ⚠️ .lg-back-row / .lg-title 已随 .mp-* 骨架删除：
 * 标题改用全局 .mp-title，标题行那层 flex 容器由 .mp-head 承担。
 * .lg-title 曾是「与全局 .page-title 对齐」的那个参照物（14px/600/token 色），
 * 现在五页共用同一个 .mp-title，不存在「两个地方要对齐」这件事了。
 */
.lg-cd-arrow {
  margin-left: 4px;
  font-size: 12px;
}
</style>
