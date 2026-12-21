<!--
  项目列表页 - 当前用户可见的所有项目，支持新建/进入设置/删除。

  视觉：顶部 page-header（标题 + 描述 + 主操作）+ filter bar + 卡片表格。
  注意：所有视觉 token 走 styles/theme.css；这里只放页面专属的间距。
-->
<template>
  <app-shell>
    <!-- 统一列表页骨架 .mp-* -->
    <div class="mp-page" ref="pageRef">
      <div class="mp-sec mp-head">
        <h1 class="mp-title">{{ t('projects.title') }}</h1>
        <div class="mp-head-r" />
      </div>

      <!-- 查询栏：范围（互斥筛选）+ 关键字 + 查询/重置；.mp-acts 默认置于栅格末列 -->
      <div class="mp-sec mp-query">
        <form class="mp-query-body" @submit.prevent="onQuery">
          <div class="mp-grid mp-grid-fixed mp-grid--4">
            <div class="mp-fld">
              <span class="mp-fld-l">{{ t('projects.query.keyword') }}</span>
              <el-input
                v-model="keyword"
                :placeholder="t('projects.query.keywordPlaceholder')"
                clearable
                class="page-filter-input"
                :prefix-icon="Search"
              />
            </div>
            <div class="mp-fld">
              <span class="mp-fld-l">{{ t('projects.query.scope') }}</span>
              <el-select
                v-model="scope"
                class="page-filter-input"
              >
                <el-option
                  v-for="opt in scopeOptions"
                  :key="opt.value"
                  :label="opt.label"
                  :value="opt.value"
                />
              </el-select>
            </div>
            <!--
              ⚠️ 不挂 --wide：`--4` 下 2 项各 span1 共占 2 格，挂 --wide 只会
              让按钮组占 2 列、把空洞再拉大一列。「新建项目」
              移到列表操作栏。
            -->
            <div class="mp-acts">
              <el-button type="primary" native-type="submit" :loading="loading">
                <el-icon><search /></el-icon><span>{{ t('common.action.search') }}</span>
              </el-button>
              <el-button @click="onResetFilters">
                <el-icon><refresh-left /></el-icon><span>{{ t('common.action.reset') }}</span>
              </el-button>
            </div>
          </div>
        </form>
      </div>

      <div ref="barRef" class="mp-sec mp-bar">
        <!--
          新增类按钮归操作行**左侧**，
          与计数 / 批量操作同组；右侧（.mp-bar-r）不再单挂一个主按钮
          那会让它在窄屏压到批量按钮上（用户截图：新建用户盖住批量禁用）。
          ⚠️ 顺序放在批量操作之后：批量按钮作用于「已选中的行」，新增作用于
          整张表，视觉上从"对选中做什么"收尾到"造一条新的"。
        -->
        <div class="mp-bar-l">
          <!-- 计数始终渲染（不再 v-if="!loading"）：一进入加载就摘掉这个 span，
               右边的「新建项目」会向左跳 50+px，接口回来再弹回去。加载期间
               total 保留上一次的值，稳定换数交给下面的 min-width + 等宽数字。 -->
          <i18n-t keypath="common.count.total" tag="span" class="mp-sel"><template #n><b>{{ total }}</b></template></i18n-t>
          <el-button type="primary" plain @click="openCreateDialog">
            <el-icon><plus /></el-icon><span>{{ t('projects.bar.create') }}</span>
          </el-button>
        </div>
      </div>

      <div v-loading="loading" class="mp-sec mp-tbl-scroll">
      <el-table
        ref="tableRef"
        :data="projects"
        :show-overflow-tooltip="false"
        class="project-table"
      >
        <!--
          ★ （/impeccable polish）：空态原来只有一句写死的
          「暂无项目」，把四种完全不同的处境说成同一句话。最糟的是第一种：
          会以为是自己没建过项目，而不是"加载失败，可以重试"。
          四种：加载失败 / 搜索无结果 / 我加入的为空 / 我创建的为空 /
          无公开项目 / 兜底。
          ⚠️ 用 #empty 插槽而不是 :empty-text —— 只有插槽能放副行说明和
          重试按钮（:empty-text 只吃一个字符串）。
          ⚠️ 文案要"指出下一步"，不只描述现状：「暂无项目」+「点上方
          『新建项目』创建第一个」才是一条完整的话。
        -->
        <template #empty>
          <div class="pl-empty">
            <template v-if="error">
              <p class="pl-empty-t">{{ t('projects.empty.loadFailed') }}</p>
              <p class="pl-empty-d">{{ error }}</p>
              <el-button size="small" :loading="loading" @click="loadProjects" :icon="RefreshLeft">{{ t('common.action.retry') }}</el-button>
            </template>
            <template v-else-if="appliedKeyword">
              <p class="pl-empty-t">{{ t('projects.empty.noMatch', { keyword: appliedKeyword }) }}</p>
              <p class="pl-empty-d">{{ t('projects.empty.noMatchHint') }}</p>
            </template>
            <template v-else-if="appliedScope === 'joined'">
              <p class="pl-empty-t">{{ t('projects.empty.joined') }}</p>
              <p class="pl-empty-d">{{ t('projects.empty.joinedHint') }}</p>
            </template>
            <template v-else-if="appliedScope === 'mine'">
              <p class="pl-empty-t">{{ t('projects.empty.mine') }}</p>
              <p class="pl-empty-d">{{ t('projects.empty.mineHint') }}</p>
            </template>
            <template v-else-if="appliedScope === 'public'">
              <p class="pl-empty-t">{{ t('projects.empty.public') }}</p>
              <p class="pl-empty-d">{{ t('projects.empty.publicHint') }}</p>
            </template>
            <template v-else>
              <p class="pl-empty-t">{{ t('projects.empty.fallback') }}</p>
              <p class="pl-empty-d">{{ t('projects.empty.fallbackHint') }}</p>
            </template>
          </div>
        </template>
        <el-table-column type="index" label="#" min-width="64" :index="rowIndex" :resizable="false" />
        <el-table-column prop="code" :label="t('projects.columns.code')" min-width="110" show-overflow-tooltip resizable>
          <template #default="{ row }">
            <span class="mono">{{ row.code }}</span>
          </template>
        </el-table-column>
        <!-- ⚠️ 名称列里原先挂了一个「已禁用」tag，状态独立成列后已删除 ——
             同一信息在一行里显示两遍是本仓反复在治的问题（参照「展示」列的教训）。 -->
        <el-table-column prop="name" :label="t('projects.columns.name')" min-width="160" show-overflow-tooltip resizable>
          <template #default="{ row }">
            <span class="cell-strong">{{ row.name }}</span>
          </template>
        </el-table-column>
        <el-table-column :label="t('projects.columns.visibility')" width="100" resizable>
          <template #default="{ row }">
            <el-tag
              :type="row.is_public ? 'success' : 'info'"
              size="small"
              effect="light"
            >
              {{ row.is_public ? t('projects.visibility.public') : t('projects.visibility.private') }}
            </el-tag>
          </template>
        </el-table-column>
        <!--
          状态列：回显禁用 / 正常。
          口径与后端 is_disabled 一致 —— 禁用后 Mock 引擎返回 503，管理端照常可用。
        -->
        <el-table-column :label="t('projects.columns.status')" width="100" resizable>
          <template #default="{ row }">
            <el-tag
              :type="row.is_disabled ? 'danger' : 'success'"
              size="small"
              effect="light"
            >
              {{ row.is_disabled ? t('projects.status.disabled') : t('projects.status.normal') }}
            </el-tag>
          </template>
        </el-table-column>
        <el-table-column prop="description" :label="t('projects.columns.description')" min-width="160" show-overflow-tooltip resizable />
        <!--
          操作列：图标按钮。规格走全局 .mp-ops/.mp-op
          （theme.css），与全局变量页那套 30×30 一致。
          列宽从 220 收到 96：文字按钮「工作台」自带约 70px 宽，两个按钮
          加间距要 200+；换成 30×30 图标后 2 枚 = 64，96 已含 .cell 的 24px
          内距与右侧拖拽把手热区。让出的 124px 直接缓解整表溢出。
        -->
        <el-table-column :label="t('projects.columns.actions')" width="96" align="center" resizable>
          <template #default="{ row }">
            <div class="mp-ops">
              <el-tooltip :content="t('projects.ops.workbench')" placement="top">
                <button type="button" class="mp-op" :aria-label="t('projects.ops.workbench')" @click="openWorkbench(row)">
                  <el-icon :size="18"><Monitor /></el-icon>
                </button>
              </el-tooltip>
              <el-tooltip v-if="canManage(row)" :content="t('projects.ops.settings')" placement="top">
                <button type="button" class="mp-op" :aria-label="t('projects.ops.settings')" @click="openSettings(row)">
                  <el-icon :size="18"><Setting /></el-icon>
                </button>
              </el-tooltip>
            </div>
          </template>
        </el-table-column>
      </el-table>
      </div>

      <!-- 分页走全局 .mp-pager；layout 去掉 total（操作栏已有「共 N 个」） -->
      <div class="mp-sec mp-pager">
        <el-pagination
          v-model:current-page="page"
          v-model:page-size="pageSize"
          :page-sizes="[20, 50, 100, 200]"
          :total="total"
          layout="prev, pager, next, sizes"
          @current-change="loadProjects"
          @size-change="onSizeChange"
        />
      </div>
    </div>

    <!-- 新建项目对话框 -->
    <el-dialog v-model="createDialogVisible" :title="t('projects.create.title')" width="520px">
      <el-form ref="createFormRef" :model="createForm" :rules="createRules" label-width="110px">
        <el-form-item :label="t('projects.columns.code')" prop="code">
          <el-input v-model="createForm.code" :placeholder="t('projects.create.codePlaceholder')" />
        </el-form-item>
        <el-form-item :label="t('projects.columns.name')" prop="name">
          <el-input v-model="createForm.name" :placeholder="t('projects.create.namePlaceholder')" />
        </el-form-item>
        <el-form-item :label="t('projects.columns.description')">
          <el-input
            v-model="createForm.description"
            type="textarea"
            :rows="3"
          />
        </el-form-item>
        <el-form-item :label="t('projects.settings.fakerLabel')">
          <el-select
            v-model="createForm.faker_locale"
            :disabled="localesLoading"
            filterable
            :filter-method="onLocaleFilter"
            :loading="localesLoading"
            :placeholder="t('projects.settings.fakerSearchPlaceholder')"
            style="width: 100%"
            @visible-change="onLocaleDropdownToggle"
            @change="localeQuery = ''"
            @clear="localeQuery = ''"
          >
            <template #prefix><el-icon><search /></el-icon></template>
            <template #label="{ value }">
              <span v-if="selectedLocaleLabel(value)" class="lo-selected">{{ selectedLocaleLabel(value) }}</span>
              <span v-if="value" class="lo-selected-code">{{ value }}</span>
            </template>
            <el-option
              v-for="it in filteredLocales"
              :key="it.code"
              :label="fakerLocaleLabel(it)"
              :value="it.code"
            >
              <div class="lo-row">
                <span class="lo-label">
                  <span v-if="fakerLocaleDeprecated(it)" class="lo-dep" :title="fakerLocaleDeprecated(it)">⚠</span>
                  <span v-html="highlightMatch(fakerLocaleLabel(it), localeQuery)" />
                </span>
                <span class="lo-code">{{ it.code }}</span>
              </div>
              <div v-if="localeQuery && matchFakerLocale(it, localeQuery) === 'native'" class="lo-native">
                {{ t('projects.settings.nativeLabel', { native: it.native }) }}
              </div>
              <div v-if="fakerLocaleDeprecated(it)" class="lo-dep-tip">{{ fakerLocaleDeprecated(it) }}</div>
            </el-option>
            <template #empty>
              <div class="lo-empty">
                {{ t('projects.settings.noLocaleMatch', { query: localeQuery }) }}
                <div class="lo-empty-tip">
                  <i18n-t keypath="projects.settings.localeHint" tag="span">
                    <template #code1><code>de</code></template>
                    <template #code2><code>Deutsch</code></template>
                  </i18n-t>
                </div>
              </div>
            </template>
          </el-select>
          <div class="create-faker-tip">{{ t('projects.create.fakerHint') }}</div>
        </el-form-item>
        <el-form-item :label="t('projects.columns.visibility')">
          <el-switch v-model="createForm.is_public" :active-text="t('projects.create.publicText')" :inactive-text="t('projects.create.privateText')" />
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="createDialogVisible = false" :icon="Close">{{ t('common.action.cancel') }}</el-button>
        <el-button type="primary" :loading="creating" @click="onCreate" :icon="Plus">
          {{ t('common.action.create') }}
        </el-button>
      </template>
    </el-dialog>
  </app-shell>
</template>

<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, reactive, ref } from 'vue'
import { specificErrorText } from '@/utils/errorText'
import { makeRowIndex } from '@/utils/rowIndex'
import { useScrollHint } from '@/composables/useScrollHint'
import { useTableColumnResize } from '@/utils/useContainerNarrow'
import { useRouter } from 'vue-router'
import { useI18n } from 'vue-i18n'
import { ElMessage, type FormInstance, type FormRules } from 'element-plus'
import { Close, Monitor, Plus, RefreshLeft, Search, Setting } from '@/components/icons'

import AppShell from '@/components/AppShell.vue'
import {
  createProject,
  defaultFakerLocale,
  listProjects,
  type Project,
} from '@/api/projects'
import { listFakerLocales, type FakerLocale } from '@/api/template'
import { escapeHtmlFull } from '@/utils/highlight'
import {
  fakerLocaleDeprecated,
  fakerLocaleLabel,
  fakerLocaleLabelOf,
  filterFakerLocales,
  matchFakerLocale,
} from '@/utils/fakerLocale'
import { EMBEDDED_FAKER_LOCALE_FALLBACKS } from '@/utils/manualInteractive'
import { useAuthStore } from '@/stores/auth'
import { useAssistantOverlay } from '@/composables/useAssistantOverlay'
import { onAssistantApplied, shouldReloadProjectList } from '@/utils/assistantApplied'

const router = useRouter()
const { t } = useI18n()
/* 当前控件在 390px 下实测不溢出（scroll == client），但接入成本一行：
   一旦以后加筛选条件，按钮就会静默藏到右侧。守卫按"有几个 .mp-bar 使用者"
   穷举，新增页面不接会被 scroll-hint.test.mts 拦下。 */
const barRef = ref<HTMLElement | null>(null)
const syncBarHint = useScrollHint(barRef)
const auth = useAuthStore()

const projects = ref<Project[]>([])
const loading = ref(false)
/** 页面内错误说明。响应拦截器只弹 toast（几秒就消失），不落到页面上 ——
 *  于是"加载失败"在页面上与"确实没有数据"完全同形。见 #empty 插槽。 */
const error = ref('')
type ProjectScope = 'all' | 'mine' | 'joined' | 'public'
const scope = ref<ProjectScope>('all')
const appliedScope = ref<ProjectScope>('all')
/** 范围筛选项：label 走 i18n、value 与后端 view 参数同名（沿用原 tab name）。 */
const scopeOptions = computed(() => [
  { value: 'all' as const, label: t('projects.scope.all') },
  { value: 'mine' as const, label: t('projects.scope.mine') },
  { value: 'joined' as const, label: t('projects.scope.joined') },
  { value: 'public' as const, label: t('projects.scope.public') },
])
const keyword = ref('')
const appliedKeyword = ref('')
const page = ref(1)
const pageSize = ref(20)
/** # 列行号：把 el-table 的页内下标换算成跨页连续的全局行号 */
const rowIndex = makeRowIndex(
  () => page.value,
  () => pageSize.value,
)
/** 容器窄于 975 时藏「描述」列 —— 断点 = 藏掉它之后剩余列最小宽之和 + 5px 余量 */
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

const createDialogVisible = ref(false)
const creating = ref(false)
const createFormRef = ref<FormInstance>()
const createForm = reactive({
  code: '',
  name: '',
  description: '',
  faker_locale: defaultFakerLocale(),
  is_public: false,
})

const localeOptions = ref<FakerLocale[]>([...EMBEDDED_FAKER_LOCALE_FALLBACKS])
const localesLoading = ref(false)
const localeQuery = ref('')

async function loadFakerLocales() {
  localesLoading.value = true
  try {
    const { data } = await listFakerLocales()
    if (Array.isArray(data.locales) && data.locales.length > 0) {
      localeOptions.value = data.locales
    }
  } catch {
    if (localeOptions.value.length === 0) {
      localeOptions.value = [...EMBEDDED_FAKER_LOCALE_FALLBACKS]
    }
    ElMessage.warning(t('projects.settings.fakerLoadFailed'))
  } finally {
    localesLoading.value = false
  }
}

function selectedLocaleLabel(code: string): string {
  return fakerLocaleLabelOf(localeOptions.value, code)
}

const filteredLocales = computed(() => filterFakerLocales(localeOptions.value, localeQuery.value))

function onLocaleFilter(query: string): void {
  localeQuery.value = query ?? ''
}

function highlightMatch(label: string, query: string): string {
  const safe = escapeHtmlFull(label)
  const q = query.trim()
  if (!q) return safe
  const escapedQ = escapeHtmlFull(q)
  const idx = safe.toLowerCase().indexOf(escapedQ.toLowerCase())
  if (idx < 0) return safe
  return (
    safe.slice(0, idx)
    + '<mark>' + safe.slice(idx, idx + escapedQ.length) + '</mark>'
    + safe.slice(idx + escapedQ.length)
  )
}

function onLocaleDropdownToggle(visible: boolean) {
  if (visible && localeOptions.value.length === 0) void loadFakerLocales()
}

const createRules = computed<FormRules>(() => ({
  code: [
    { required: true, message: t('projects.create.codeRequired'), trigger: 'blur' },
    {
      pattern: /^[a-zA-Z0-9_-]{3,50}$/,
      message: t('projects.create.codeInvalid'),
      trigger: 'blur',
    },
  ],
  name: [{ required: true, message: t('projects.create.nameRequired'), trigger: 'blur' }],
}))

let projectListUnmounted = false
let projectListReloadScheduled = false
let projectsLoadSeq = 0
let stopAssistantApplied: (() => void) | null = null

async function loadProjects() {
  const seq = ++projectsLoadSeq
  loading.value = true
  error.value = ''
  try {
    // 后端返回 PaginatedResponse：{items, total, page, page_size}
    // 之前误把整个分页对象当成 Project[] 赋给 el-table，会让表格
    // 一直显示空 / 加载中，dialog 也连带渲染异常。这里取 items 即可。
    // 注意：后端 query 名是 view，不是 scope；已提交的 appliedScope / appliedKeyword
    // 只在点击「查询」（或回车）和「重置」时更新，翻页、切每页条数、重试、新建后刷新、
    // 助手事件刷新均沿用已生效条件，不误带未点查询的草稿输入。
    const q = appliedKeyword.value
    const currentScope = appliedScope.value
    const fetchCurrentPage = () => listProjects({
      ...(currentScope === 'all' ? {} : { view: currentScope }),
      ...(q ? { search: q } : {}),
      page: page.value,
      page_size: pageSize.value,
    })
    let res = await fetchCurrentPage()
    if (projectListUnmounted || seq !== projectsLoadSeq) return
    // 当前页因删除变空时自动退一页（第一页除外，只退一页防请求放大）
    if (res.data.items.length === 0 && page.value > 1) {
      page.value -= 1
      res = await fetchCurrentPage()
      if (projectListUnmounted || seq !== projectsLoadSeq) return
    }
    projects.value = res.data.items
    total.value = res.data.total
  } catch (e: any) {
    if (projectListUnmounted || seq !== projectsLoadSeq) return
    // 拦截器的 toast 保留（用户在页面任何滚动位置都能看到）；这里再落一份到
    // 页面上，让"失败"与"空"在视觉上分得开，并给出重试入口。
    error.value = specificErrorText(e) || t('projects.create.networkError')
    // ⚠️ 必须清空列表与计数：留着上一次成功的数据，页面会显示"共 N 个"+旧行，
    //    失败被伪装成"有数据"。（当前只有翻页会走到这里，第 1 页失败时本就没有数据，
    //    但「手动刷新按钮 + 将来加轮询」都可能触发这种脏状态。）
    projects.value = []
    total.value = 0
  } finally {
    if (seq === projectsLoadSeq) loading.value = false
  }
}

/** 点「查询」或回车提交当前筛选条件，并回到第一页 */
function onQuery() {
  appliedScope.value = scope.value
  appliedKeyword.value = keyword.value.trim()
  page.value = 1
  loadProjects()
}

/**
 * 重置：清空关键字 + 范围回「全部」+ 同步重置已生效筛选条件 + 回第 1 页 + 查。
 * 接入统一骨架时新增 —— 五页查询栏都是「查询/重置」成对，
 * 少一个就不统一。scope 与 appliedScope 必须一起回默认，否则重置后筛选条件与列表状态不一致。
 */
function onResetFilters() {
  keyword.value = ''
  scope.value = 'all'
  appliedKeyword.value = ''
  appliedScope.value = 'all'
  page.value = 1
  loadProjects()
}

/** 切换每页条数后从第一页查 */
function onSizeChange() {
  page.value = 1
  loadProjects()
}

function openCreateDialog() {
  createDialogVisible.value = true
  localeQuery.value = ''
  Object.assign(createForm, {
    code: '',
    name: '',
    description: '',
    faker_locale: defaultFakerLocale(),
    is_public: false,
  })
}

async function onCreate() {
  if (!createFormRef.value) return
  const valid = await createFormRef.value.validate().catch(() => false)
  if (!valid) return

  creating.value = true
  try {
    await createProject(createForm)
    ElMessage.success(t('projects.create.success'))
    createDialogVisible.value = false
    await loadProjects()
  } catch {
    /* 拦截器已提示 */
  } finally {
    creating.value = false
  }
}

function openSettings(row: Project) {
  router.push({ name: 'project-settings', params: { id: row.id } })
}

/**
 * 是否可管理项目（设置 / 删除按钮可见性）。
 * 对齐后端 require_owner：owner 本人或系统管理员可见；
 * 普通成员 / 公开项目访客仅保留「工作台」入口。
 */
function canManage(row: Project) {
  const u = auth.user
  if (!u) return false
  if (u.is_admin) return true
  return row.owner_id === u.id
}

/** 进入项目工作台（接口编辑 + 模板调试 + 日志）。*/
function openWorkbench(row: Project) {
  router.push({ name: 'workbench-home', params: { id: row.id } })
}

function scheduleProjectListReload(): void {
  if (projectListReloadScheduled || projectListUnmounted) return
  projectListReloadScheduled = true
  queueMicrotask(() => {
    projectListReloadScheduled = false
    if (projectListUnmounted) return
    void loadProjects()
  })
}

onMounted(async () => {
  stopAssistantApplied = onAssistantApplied((detail) => {
    if (!shouldReloadProjectList(detail)) return
    scheduleProjectListReload()
  })
  // ⚠️ loading 必须置在**任何 await 之前**。
  //    原先第一行是 `await auth.fetchUser()`，loadProjects() 里的
  //    `loading.value = true` 要等它跑完才执行 —— 首屏那段时间界面显示
  //    「暂无项目 / 共 0 个」且没有遮罩。先置 true 让遮罩立即盖上。
  loading.value = true
  if (!auth.user) {
    await auth.fetchUser()
  }
  void loadFakerLocales()
  await loadProjects()
})
onBeforeUnmount(() => {
  projectListUnmounted = true
  projectsLoadSeq += 1
  projectListReloadScheduled = false
  stopAssistantApplied?.()
  stopAssistantApplied = null
})
useAssistantOverlay(() => createDialogVisible.value, 'project-create')
</script>

<style scoped>
/* 空态：标题一行 + 说明一行（加载失败时多一个重试按钮）。
   居中由 EP 的 .el-table__empty-block 负责（它需要容器是 flex column，
   见 theme.css .mp-tbl-scroll 的注释），这里只管纵向节奏与文字层级：
   标题用 text-regular + 600，说明用 text-secondary + 12px —— 两级就够，
   再加一级就等于没有层级。 */
.pl-empty {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 6px;
  padding: 8px 0;
}
.pl-empty-t {
  margin: 0;
  font-size: 13px;
  font-weight: 600;
  color: var(--mp-color-text-regular);
}
.pl-empty-d {
  margin: 0;
  font-size: 12px;
  color: var(--mp-color-text-secondary);
}
.pl-empty .el-button { margin-top: 4px; }

/*
 * 删除页面专属的 `.mp-query .mp-grid--4 > .mp-fld { grid-column: span 2 }`。
 * 那条规则是"只有一个关键字字段"时填空白用的；范围改成查询栏下拉后，
 * 继续让所有字段跨 2 列会把关键字输入框拉到 559px（实测 1920px 视口），
 * 而全局变量页同宽只有 240px。删掉后两页共用同一套 .mp-grid-fixed
 * + .page-filter-input 宽度口径。
 */

/*
 * .surface / .toolbar / .count 三段整块删除 —— 本页接入统一
 * 骨架 .mp-* 后，卡片外壳、查询栏、计数分别由 theme.css 的 .mp-page /
 * .mp-query / .mp-sel 承担（五页共用一份，本页不再自带）。
 * .project-table / .project-pagination 的改动见下方保留段。
 */

/*
 * 计数宽度稳定：
 * ① 加载中不再摘掉计数（见模板），
 * ② 数字用等宽数字 + 计数给最小宽度 —— 位数变化（1 → 19 → 100）同样不挤动
 * 右侧按钮。5.5em 覆盖「共 9999 个」与英文界面。
 */
.mp-bar-l .mp-sel {
  min-width: 5.5em;
}
.mp-bar-l .mp-sel b {
  font-variant-numeric: tabular-nums;
}

/* 表格嵌在 surface 内，去掉自己的 border / radius，由父容器控形状 */
.project-table {
  --el-table-border-color: var(--mp-color-border-light);
  width: 100%;
}
.cell-strong {
  font-weight: 500;
  color: var(--mp-color-text-primary);
}
.mono {
  font-family: 'JetBrains Mono', 'SFMono-Regular', Menlo, Consolas, monospace;
  font-size: 12.5px;
  color: var(--mp-color-text-regular);
}
.mono-muted {
  color: var(--mp-color-text-secondary);
}
.project-pagination {
  margin-top: 16px;
  justify-content: flex-end;
  padding: 0 16px 16px;
}
.create-faker-tip {
  margin-top: 4px;
  font-size: 12px;
  line-height: 1.5;
  color: var(--mp-color-text-secondary);
}
.lo-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  min-height: 22px;
}
.lo-label {
  display: inline-flex;
  align-items: center;
  gap: 4px;
}
.lo-label :deep(mark) {
  background: var(--el-color-warning-light-9);
  color: var(--el-color-warning-dark-2);
  border-radius: 2px;
  padding: 0 1px;
}
.lo-code {
  flex-shrink: 0;
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12px;
  color: var(--mp-color-text-secondary);
}
.lo-dep {
  color: var(--mp-color-warning);
  cursor: help;
}
.lo-native {
  font-size: 11px;
  color: var(--mp-color-text-secondary);
  padding-left: 2px;
}
.lo-dep-tip {
  font-size: 11px;
  color: var(--mp-color-warning);
  padding-left: 2px;
}
.lo-empty {
  padding: 12px 8px;
  font-size: 13px;
  color: var(--mp-color-text-secondary);
  text-align: center;
}
.lo-empty-tip {
  margin-top: 6px;
  font-size: 12px;
  color: var(--mp-color-text-secondary);
}
.lo-empty-tip code {
  background: var(--mp-color-bg-soft, #f5f7fa);
  padding: 0 4px;
  border-radius: 3px;
}
.lo-selected-code {
  margin-left: 6px;
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12px;
  color: var(--mp-color-text-secondary);
}
</style>
