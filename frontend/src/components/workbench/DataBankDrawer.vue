<!--
  Data Bank Drawer: manages operation assets (`db_query` / `http_request` / `redis_cmd`)
  and named variable sets (`global` built-in + custom sets referenced via `${vars.<set_slug>.*}`).
-->
<template>
  <el-drawer
    class="db-drawer"
    :model-value="visible"
    :title="t('dataBank.title')"
    :size="drawerSize"
    :destroy-on-close="false"
    @update:model-value="$emit('update:visible', $event)"
    @open="onOpen"
  >
    <el-tabs ref="tabsRef" v-model="activeTab">
      <!-- ============ Operations ============ -->
      <el-tab-pane :label="t('dataBank.tabOps', { n: opTotal })" name="operations">
        <div class="db-filter db-filter-ops">
          <el-input
            v-model="opKeyword"
            :placeholder="t('dataBank.opSearchPH')"
            clearable
            size="small"
            class="db-filter-kw"
            @keyup.enter="onQueryOps"
          />
          <el-select v-model="opSetFilter" :placeholder="t('dataBank.allSets')" clearable size="small" class="db-filter-type" @change="onQueryOps">
            <el-option v-for="s in bankSets" :key="s.id" :label="`${s.name} (${s.slug})`" :value="s.slug" />
          </el-select>
          <el-select v-model="opTypeFilter" :placeholder="t('dataBank.typeAll')" clearable size="small" class="db-filter-type">
            <el-option :label="t('dataBank.typeDbQuery')" value="db_query" />
            <el-option :label="t('dataBank.typeHttp')" value="http_request" />
            <el-option :label="t('dataBank.typeRedis')" value="redis_cmd" />
          </el-select>
          <div class="db-filter-acts">
            <el-button size="small" type="primary" :icon="Search" @click="onQueryOps">{{ t('dataBank.query') }}</el-button>
            <el-button v-if="!readonly" size="small" type="primary" plain :icon="Plus" @click="openOpDialog()">
              {{ t('dataBank.newOp') }}
            </el-button>
          </div>
        </div>
        <div class="db-table-scroll db-scroll-ops">
          <el-table ref="tableRef" class="db-ops-table" :data="operations" size="small" border :row-class-name="opRowClassName">
            <el-table-column prop="name" :label="t('dataBank.colName')" min-width="120" resizable />
            <el-table-column :label="t('dataBank.colSet')" width="110" resizable>
              <template #default="{ row }">
                <code class="db-slug-chip">{{ row.set_slug || 'global' }}</code>
              </template>
            </el-table-column>
            <el-table-column :label="t('dataBank.colType')" width="120" resizable>
              <template #default="{ row }">
                <el-tag size="small" :type="opTypeTagType(row.op_type)">
                  {{ opTypeLabel(row.op_type) }}
                </el-tag>
                <el-tag v-if="row.is_write" size="small" type="danger">{{ t('dataBank.writeTag') }}</el-tag>
              </template>
            </el-table-column>
            <el-table-column :label="t('dataBank.colTarget')" min-width="200" resizable>
              <template #default="{ row }">
                <span
                  v-if="opTargetText(row)"
                  class="db-cell-link"
                  :title="t('dataBank.cellClickExpand')"
                  @click="openExpandCell(row, 'target', opTargetText(row))"
                >
                  {{ opTargetText(row) }}
                </span>
                <span v-else class="db-empty">—</span>
              </template>
            </el-table-column>
            <el-table-column :label="t('dataBank.colCapture')" width="70" resizable>
              <template #default="{ row }">{{ t('dataBank.captureItems', { n: (row.capture_rules || []).length }) }}</template>
            </el-table-column>
            <el-table-column prop="description" :label="t('dataBank.colNotes')" min-width="160" resizable>
              <template #default="{ row }">
                <span
                  v-if="row.description"
                  class="db-cell-link"
                  :title="t('dataBank.cellClickExpand')"
                  @click="openExpandCell(row, 'description', row.description)"
                >{{ row.description }}</span>
                <span v-else class="db-empty">—</span>
              </template>
            </el-table-column>
            <el-table-column :label="t('dataBank.colActions')" width="150" fixed="right" align="center" resizable>
              <template #default="{ row }">
                <div class="ai-ops">
                  <el-tooltip :content="t('dataBank.run')" placement="top">
                    <button
                      type="button"
                      class="ai-op"
                      :class="{ loading: runningId === row.id }"
                      :disabled="runningId === row.id"
                      @click="onRunOp(row)"
                    >
                      <el-icon v-if="runningId !== row.id" :size="18"><video-play /></el-icon>
                    </button>
                  </el-tooltip>
                  <el-tooltip v-if="!readonly" :content="t('dataBank.edit')" placement="top">
                    <button type="button" class="ai-op" @click="openOpDialog(row)">
                      <el-icon :size="18"><edit /></el-icon>
                    </button>
                  </el-tooltip>
                  <el-tooltip v-if="!readonly" :content="t('dataBank.del')" placement="top">
                    <button type="button" class="ai-op is-danger" @click="onDeleteOp(row)">
                      <el-icon :size="18"><delete /></el-icon>
                    </button>
                  </el-tooltip>
                </div>
              </template>
            </el-table-column>
          </el-table>
        </div>

        <div class="db-pager">
          <el-pagination
            layout="prev, pager, next, sizes"
            :total="opTotal"
            :page-size="opPageSize"
            :page-sizes="[20, 50, 100, 200]"
            :current-page="opPage"
            @current-change="onOpPageChange"
            @size-change="onOpSizeChange"
          />
        </div>

        <el-dialog v-model="runResultVisible" :title="t('dataBank.runResultTitle')" width="640px" append-to-body :close-on-click-modal="false">
          <template v-if="runResult && runResultView">
            <div class="db-run-capture">
              <strong>{{ t('dataBank.capturedVars') }}</strong>
              <el-tag v-for="(v, k) in runResult.capture" :key="k" size="small" class="db-cap-tag">
                {{ k }} = {{ JSON.stringify(v) }}
              </el-tag>
              <span v-if="!Object.keys(runResult.capture || {}).length" class="db-hint">{{ t('dataBank.noCaptured') }}</span>
              <span v-if="(runResult.capture_skipped || 0) > 0" class="db-hint">
                {{ t('dataBank.captureSkipped', { n: runResult.capture_skipped }) }}
              </span>
            </div>
            <div class="db-run-head">
              <span class="db-run-op">{{ runResultView.opName }}</span>
              <span class="db-run-status is-ok">{{ t('dataBank.runOk') }}</span>
              <span class="db-run-detail">{{ runResultView.status }}</span>
              <span class="db-run-ms">{{ runResultView.ms }}ms</span>
            </div>
            <body-preview-box :text="runResultView.body" :format="runResultView.kind" />
            <p v-if="runResultView.truncated" class="db-run-truncated">{{ t('dataBank.runTruncated') }}</p>
            <p v-if="runResultView.writeNote" class="db-run-write">{{ runResultView.writeNote }}</p>
          </template>
        </el-dialog>
      </el-tab-pane>

      <!-- ============ Variable Sets & Scoped Variables ============ -->
      <el-tab-pane :label="t('dataBank.tabVars')" name="variables" lazy>
        <div class="db-sets-layout">
          <aside class="db-sets-sidebar">
            <div class="db-sets-head">
              <span class="db-sets-title">{{ t('dataBank.setsTitle') }}</span>
              <el-button v-if="!readonly" size="small" link type="primary" :icon="Plus" @click="openSetDialog()">
                {{ t('dataBank.newSet') }}
              </el-button>
            </div>
            <ul class="db-sets-list">
              <li
                v-for="s in orderedSets"
                :key="s.id"
                class="db-set-item"
                :class="{ 'is-active': s.id === activeSetId }"
                @click="selectSet(s)"
              >
                <div class="db-set-main">
                  <div class="db-set-name-row">
                    <span class="db-set-name">{{ s.name }}</span>
                    <el-tag v-if="isBuiltinSet(s)" size="small" type="info">{{ t('dataBank.builtinBadge') }}</el-tag>
                  </div>
                  <div class="db-set-meta">
                    <code class="db-slug-chip">{{ s.slug }}</code>
                    <span class="db-set-count">{{ s.variable_count }}</span>
                  </div>
                </div>
                <div v-if="!readonly && !isBuiltinSet(s)" class="db-set-acts" @click.stop>
                  <el-tooltip :content="t('dataBank.editSet')" placement="top">
                    <button type="button" class="db-set-btn" @click="openSetDialog(s)">
                      <el-icon :size="14"><edit /></el-icon>
                    </button>
                  </el-tooltip>
                  <el-tooltip :content="t('dataBank.deleteSet')" placement="top">
                    <button type="button" class="db-set-btn is-danger" @click="onDeleteSet(s)">
                      <el-icon :size="14"><delete /></el-icon>
                    </button>
                  </el-tooltip>
                </div>
              </li>
            </ul>
          </aside>

          <section class="db-sets-content">
            <div class="db-filter db-filter-vars">
              <el-input
                v-model="varKeyword"
                :placeholder="t('dataBank.varSearchPH')"
                clearable
                size="small"
                class="db-filter-kw"
                @keyup.enter="onQueryVars"
              />
              <el-select v-model="varSourceFilter" :placeholder="t('dataBank.sourceAll')" clearable size="small" class="db-filter-type">
                <el-option v-for="o in varSourceOptions" :key="o.value" :label="o.label" :value="o.value" />
              </el-select>
              <div class="db-filter-acts">
                <el-button size="small" type="primary" :icon="Search" @click="onQueryVars">{{ t('dataBank.query') }}</el-button>
                <el-button v-if="!readonly" size="small" type="primary" plain :icon="Plus" @click="openVarDialog()">
                  {{ t('dataBank.newVar') }}
                </el-button>
              </div>
            </div>
            <div class="db-hint db-var-count">
              <code class="db-slug-chip">vars.{{ activeSetSlug }}.*</code>
              · {{ (varKeyword || varSourceFilter) ? t('dataBank.countMatch', { n: varTotal }) : t('dataBank.countTotal', { n: varTotal }) }}
            </div>
            <div class="db-table-scroll db-scroll-vars">
              <el-table class="db-vars-table" :data="variables" size="small" border>
                <el-table-column prop="name" :label="t('dataBank.colVarName')" min-width="140" />
                <el-table-column :label="t('dataBank.colSource')" width="90">
                  <template #default="{ row }">{{ sourceLabel(row.source) }}</template>
                </el-table-column>
                <el-table-column prop="value" :label="t('dataBank.colValue')" min-width="180">
                  <template #default="{ row }">
                    <span
                      v-if="row.value"
                      class="db-cell-text db-cell-clickable"
                      :title="t('dataBank.cellClickExpand')"
                      @click="openExpandValue(row)"
                    >{{ row.value }}</span>
                    <span v-else class="db-empty">—</span>
                  </template>
                </el-table-column>
                <el-table-column :label="t('dataBank.colRefs')" width="80">
                  <template #default="{ row }">
                    <span v-if="varUseCount(row.name)">{{ t('dataBank.refCount', { n: varUseCount(row.name) }) }}</span>
                    <span v-else class="db-empty">0</span>
                  </template>
                </el-table-column>
                <el-table-column :label="t('dataBank.colUpdatedAt')" width="150">
                  <template #default="{ row }">
                    <span v-if="row.updated_at" :title="utcTitle(row.updated_at)">{{ formatTime(row.updated_at) }}</span>
                    <span v-else class="db-empty">—</span>
                  </template>
                </el-table-column>
                <el-table-column :label="t('dataBank.colNotes')" min-width="140" resizable>
                  <template #default="{ row }">
                    <span
                      v-if="row.description"
                      class="db-cell-link"
                      :title="t('dataBank.cellClickExpand')"
                      @click="openExpandCell(row, 'description', row.description)"
                    >{{ row.description }}</span>
                    <span v-else class="db-empty">—</span>
                  </template>
                </el-table-column>
                <el-table-column :label="t('dataBank.colActions')" width="110" fixed="right" align="center">
                  <template #default="{ row }">
                    <div class="ai-ops">
                      <el-tooltip v-if="!readonly" :content="t('dataBank.edit')" placement="top">
                        <button type="button" class="ai-op" @click="openVarDialog(row)">
                          <el-icon :size="18"><edit /></el-icon>
                        </button>
                      </el-tooltip>
                      <el-tooltip v-if="!readonly" :content="t('dataBank.del')" placement="top">
                        <button type="button" class="ai-op is-danger" @click="onDeleteVar(row)">
                          <el-icon :size="18"><delete /></el-icon>
                        </button>
                      </el-tooltip>
                    </div>
                  </template>
                </el-table-column>
                <template #empty>
                  <div class="db-empty-state">{{ t('dataBank.emptyNoSetVars') }}</div>
                </template>
              </el-table>
            </div>
            <div class="db-pager">
              <el-pagination
                layout="prev, pager, next, sizes"
                :total="varTotal"
                :page-size="varPageSize"
                :page-sizes="[20, 50, 100, 200]"
                :current-page="varPage"
                @current-change="onVarPageChange"
                @size-change="onVarSizeChange"
              />
            </div>
          </section>
        </div>
      </el-tab-pane>
    </el-tabs>

    <bank-op-dialog
      v-model="opDialogVisible"
      :project-id="props.projectId"
      :readonly="readonly"
      :op="opDialogTarget"
      :api-id="props.apiId"
      :sets="bankSets"
      :default-set-slug="activeSetSlug"
      :draft="opDialogDraft"
      @draft-consumed="onDraftConsumed"
      @saved="onOpSaved"
      @vars-written="onVarsWritten"
    />

    <code-expand-dialog
      v-model="expandValueVisible"
      v-model:text="expandValueText"
      :title="expandValueTitle"
      :format="expandValueFormat"
      storage-key="simmock:db-var-value-wrap"
      readonly
    />

    <!-- Variable Create / Edit Dialog (with explicit duplicate overwrite confirmation) -->
    <el-dialog
      v-model="varDialogVisible"
      :title="varForm.id ? t('dataBank.varDlgEdit') : t('dataBank.varDlgNew')"
      width="480px"
      append-to-body
      :close-on-click-modal="false"
    >
      <el-form :model="varForm" label-width="88px" size="small">
        <el-form-item :label="t('dataBank.varSetLabel')" required>
          <el-select v-model="varForm.set_id" style="width: 100%" @change="onVarFormSetChange">
            <el-option v-for="s in orderedSets" :key="s.id" :label="`${s.name} (${s.slug})`" :value="s.id" />
          </el-select>
        </el-form-item>
        <el-form-item :label="t('dataBank.varNameLabel')" required>
          <el-input v-model="varForm.name" :placeholder="t('dataBank.varNamePH')" maxlength="120" />
        </el-form-item>
        <el-form-item :label="t('dataBank.varValueLabel')">
          <var-text-area
            :model-value="varForm.value ?? ''"
            :rows="3"
            :project-id="props.projectId"
            :api-id="props.apiId ?? null"
            :placeholder="editingSecretExisting ? t('dataBank.secretKeepPH') : ''"
            scene="bank_var"
            @update:model-value="varForm.value = $event"
          />
          <div v-if="editingSecretExisting" class="db-hint">{{ t('dataBank.secretKeepHint') }}</div>
        </el-form-item>
        <el-form-item :label="t('dataBank.varNotesLabel')">
          <el-input v-model="varForm.description" type="textarea" :rows="2" maxlength="500" />
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button size="small" @click="varDialogVisible = false" :icon="Close">{{ t('dataBank.cancel') }}</el-button>
        <el-button size="small" type="primary" :loading="saving" @click="onSaveVar" :icon="Check">{{ t('dataBank.save') }}</el-button>
      </template>
    </el-dialog>

    <!-- Variable Set Create / Edit Dialog -->
    <el-dialog
      v-model="setDialogVisible"
      :title="setForm.id ? t('dataBank.setDlgEdit') : t('dataBank.setDlgNew')"
      width="440px"
      append-to-body
      :close-on-click-modal="false"
    >
      <el-form :model="setForm" label-width="80px" size="small">
        <el-form-item :label="t('dataBank.setSlugLabel')" required>
          <el-input
            v-model="setForm.slug"
            :placeholder="t('dataBank.setSlugPH')"
            maxlength="64"
            autocomplete="off"
          />
          <div class="db-slug-hint" :class="{ 'is-invalid': setForm.slug && !isValidCustomSetSlug(setForm.slug) }">
            {{ t('dataBank.setSlugHint') }}
          </div>
        </el-form-item>
        <el-form-item :label="t('dataBank.setNameLabel')" required>
          <el-input v-model="setForm.name" :placeholder="t('dataBank.setNamePH')" maxlength="120" />
        </el-form-item>
        <el-form-item :label="t('dataBank.setDescLabel')">
          <el-input v-model="setForm.description" type="textarea" :rows="2" maxlength="500" />
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button size="small" @click="setDialogVisible = false">{{ t('dataBank.cancel') }}</el-button>
        <el-button size="small" type="primary" :loading="setSaving" @click="onSaveSet">{{ t('dataBank.save') }}</el-button>
      </template>
    </el-dialog>
  </el-drawer>
</template>

<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { useTableColumnResize } from '@/utils/useContainerNarrow'
import { useDrawerSize } from '@/composables/useDrawerSize'
import { ElMessage } from 'element-plus'
import { approveOperationRun, confirmTwoHopWrite } from '@/utils/bankWriteGuard'
import { confirmAction } from '@/utils/confirm'
import { Check, Close, Delete, Edit, Plus, Search, VideoPlay } from '@/components/icons'
import {
  PAGE_SIZE,
  createBankSet,
  createVariable,
  deleteBankSet,
  deleteOperation,
  deleteVariable,
  getBankUsage,
  getOperation,
  listAllSetVariables,
  listBankSets,
  listOperations,
  listVariables,
  runOperation,
  updateBankSet,
  updateVariable,
  type BankOperation,
  type BankUsage,
  type BankVariable,
  type BankVariableSet,
  type OperationRunResult,
} from '@/api/bank'
import { invalidateBankVars } from '@/utils/bankVarNames'
import { formatTime, utcTitle } from '@/utils/datetime'
import { sourceLabel, sourceOptions } from '@/utils/varSource'
import { isValidCustomSetSlug } from '@/utils/tplCompletion'
import BankOpDialog from './BankOpDialog.vue'
import CodeExpandDialog from '@/components/common/CodeExpandDialog.vue'
import VarTextArea from './VarTextArea.vue'
import { useAssistantOverlay } from '@/composables/useAssistantOverlay'
import {
  lastResourceIdInPage,
  onAssistantApplied,
  shouldAutoOpenBankOp,
  shouldReloadBankOps,
  shouldReloadBankVariables,
  type AssistantAppliedDetail,
} from '@/utils/assistantApplied'
import { useAssistantPageBridgeStore } from '@/stores/assistantPageBridge'
import { useAssistantHandoffStore, type BankOpHandoffPayload } from '@/stores/assistantHandoff.ts'
import { isBankOpHandoffStillCurrent, planBankOpHandoffConsume } from '@/utils/bankOpHandoffConsume.ts'
import BodyPreviewBox from '@/components/common/BodyPreviewBox.vue'
import { buildStepTestResult, type StepTestResult } from '@/utils/stepTestFormat'

const { t } = useI18n()

const props = defineProps<{
  visible: boolean
  projectId: string
  readonly?: boolean
  apiId?: string | null
}>()

const emit = defineEmits<{
  (e: 'update:visible', v: boolean): void
  (e: 'changed'): void
}>()

useAssistantOverlay(() => props.visible, 'data-bank')

const activeTab = ref('operations')
const drawerSize = useDrawerSize('68%', '95%')
const tabsRef = ref<HTMLElement>()
const tableRef = ref<any>(null)
useTableColumnResize(tabsRef, tableRef)

const bankSets = ref<BankVariableSet[]>([])
const activeSetId = ref('')
const orderedSets = computed(() =>
  [...bankSets.value].sort((a, b) => {
    const ab = isBuiltinSet(a) ? 0 : 1
    const bb = isBuiltinSet(b) ? 0 : 1
    if (ab !== bb) return ab - bb
    if (a.sort_order !== b.sort_order) return a.sort_order - b.sort_order
    return a.slug.localeCompare(b.slug)
  }),
)
const activeSet = computed(() => orderedSets.value.find((s) => s.id === activeSetId.value) ?? orderedSets.value[0] ?? null)
const activeSetSlug = computed(() => activeSet.value?.slug || 'global')

function isBuiltinSet(s: Pick<BankVariableSet, 'is_builtin' | 'slug'>): boolean {
  return Boolean(s.is_builtin || s.slug === 'global')
}

const operations = ref<BankOperation[]>([])
const variables = ref<BankVariable[]>([])
const saving = ref(false)
const runningId = ref<string | null>(null)
const usage = ref<BankUsage | null>(null)
function varUseCount(name: string): number {
  return usage.value?.variables.find((v) => v.name === name)?.used_by_count || 0
}

function opTypeLabel(opType: BankOperation['op_type']): string {
  if (opType === 'db_query') return t('dataBank.typeDbQuery')
  if (opType === 'redis_cmd') return t('dataBank.typeRedis')
  return t('dataBank.typeHttp')
}
function opTypeTagType(opType: BankOperation['op_type']): 'success' | 'warning' | 'info' {
  if (opType === 'db_query') return 'success'
  if (opType === 'redis_cmd') return 'info'
  return 'warning'
}
function opTargetText(row: BankOperation): string {
  if (row.op_type === 'db_query') return row.sql_text || ''
  if (row.op_type === 'redis_cmd') {
    const args = Array.isArray(row.redis_args) && row.redis_args.length ? ` ${row.redis_args.join(' ')}` : ''
    return `${row.redis_command || ''}${args}`.trim()
  }
  return row.http_url || ''
}

// ---- Operations ----
const opKeyword = ref('')
const opSetFilter = ref('')
const opTypeFilter = ref<'db_query' | 'http_request' | 'redis_cmd' | ''>('')
const opPage = ref(1)
const opPageSize = ref(PAGE_SIZE)
const opTotal = ref(0)

function onQueryOps() {
  opPage.value = 1
  void reloadOpsOnly()
}

let opsListSeq = 0
async function reloadOpsOnly() {
  clearOpHighlight()
  const listSeq = ++opsListSeq
  try {
    let target = opPage.value
    let r = await listOperations(props.projectId, {
      page: target,
      pageSize: opPageSize.value,
      keyword: opKeyword.value.trim() || undefined,
      opType: opTypeFilter.value || undefined,
      setSlug: opSetFilter.value || undefined,
    })
    if (listSeq !== opsListSeq) return
    if (r.data.items.length === 0 && target > 1) {
      target -= 1
      r = await listOperations(props.projectId, {
        page: target,
        pageSize: opPageSize.value,
        keyword: opKeyword.value.trim() || undefined,
        opType: opTypeFilter.value || undefined,
        setSlug: opSetFilter.value || undefined,
      })
      if (listSeq !== opsListSeq) return
    }
    operations.value = r.data.items
    opTotal.value = r.data.total
    opPage.value = Math.min(target, Math.max(1, Math.ceil(r.data.total / opPageSize.value)))
  } catch { /* axios interceptor handles error */ }
}
function onOpPageChange(p: number) {
  opPage.value = p
  void reloadOpsOnly()
}
function onOpSizeChange(size: number) {
  opPageSize.value = size
  opPage.value = 1
  void reloadOpsOnly()
}

// ---- Variable Sets ----
async function loadSets() {
  try {
    const res = await listBankSets(props.projectId)
    bankSets.value = res.data ?? []
    if (!bankSets.value.some((s) => s.id === activeSetId.value)) {
      const globalSet = bankSets.value.find((s) => isBuiltinSet(s)) ?? bankSets.value[0]
      activeSetId.value = globalSet?.id ?? ''
    }
  } catch { /* axios interceptor handles error */ }
}

function selectSet(s: BankVariableSet) {
  activeSetId.value = s.id
  varPage.value = 1
  void loadVariables()
}

const setDialogVisible = ref(false)
const setSaving = ref(false)
const setForm = ref<{ id?: string; slug: string; name: string; description: string }>({
  slug: '',
  name: '',
  description: '',
})

function openSetDialog(row?: BankVariableSet) {
  if (props.readonly) return
  if (row && isBuiltinSet(row)) return
  setForm.value = row
    ? { id: row.id, slug: row.slug, name: row.name, description: row.description || '' }
    : { slug: '', name: '', description: '' }
  setDialogVisible.value = true
}

async function onSaveSet() {
  if (props.readonly) return
  const slug = setForm.value.slug.trim()
  const name = setForm.value.name.trim()
  if (!isValidCustomSetSlug(slug)) {
    ElMessage.warning(t('dataBank.setSlugInvalid'))
    return
  }
  if (!name) {
    ElMessage.warning(t('dataBank.setNameRequired'))
    return
  }
  setSaving.value = true
  try {
    const payload = { slug, name, description: setForm.value.description.trim() }
    const saved = setForm.value.id
      ? await updateBankSet(props.projectId, setForm.value.id, payload)
      : await createBankSet(props.projectId, payload)
    ElMessage.success(t('dataBank.setSaved'))
    setDialogVisible.value = false
    invalidateBankVars(props.projectId)
    await reload()
    activeSetId.value = saved.data.id
    await loadVariables()
    emit('changed')
  } finally {
    setSaving.value = false
  }
}

async function onDeleteSet(row: BankVariableSet) {
  if (props.readonly || isBuiltinSet(row)) return
  const ok = await confirmAction(
    t('dataBank.deleteSetConfirm', { name: row.name, slug: row.slug }),
    t('dataBank.deleteConfirmTitle'),
  )
  if (!ok) return
  await deleteBankSet(props.projectId, row.id)
  ElMessage.success(t('dataBank.setDeleted'))
  if (opSetFilter.value === row.slug) opSetFilter.value = ''
  invalidateBankVars(props.projectId)
  await reload()
  emit('changed')
}

// ---- Scoped Variables ----
const varKeyword = ref('')
const varSourceFilter = ref('')
const varPage = ref(1)
const varPageSize = ref(PAGE_SIZE)
const varTotal = ref(0)
const varSourceOptions = sourceOptions()

function onQueryVars() {
  varPage.value = 1
  void loadVariables()
}
function onVarPageChange(p: number) {
  varPage.value = p
  void loadVariables()
}
function onVarSizeChange(size: number) {
  varPageSize.value = size
  varPage.value = 1
  void loadVariables()
}

let varSeq = 0
async function loadVariables() {
  const seq = ++varSeq
  const setSlug = activeSetSlug.value
  try {
    const vars = await listVariables(props.projectId, {
      page: varPage.value,
      pageSize: varPageSize.value,
      keyword: varKeyword.value.trim() || undefined,
      source: varSourceFilter.value || undefined,
      setSlug,
    })
    if (seq === varSeq) {
      variables.value = vars.data.items
      varTotal.value = vars.data.total
      varPage.value = Math.min(varPage.value, Math.max(1, Math.ceil(vars.data.total / varPageSize.value)))
    }
  } catch { /* axios interceptor handles error */ }
}

let opSeq = 0
async function reload() {
  const seq = ++opSeq
  await loadSets()
  const opsP = reloadOpsOnly()
  const varsP = loadVariables()
  await Promise.all([opsP, varsP])
  try {
    const u = await getBankUsage(props.projectId)
    if (seq === opSeq) usage.value = u.data
  } catch { /* non-blocking */ }
}

function onOpen() {
  void reload().catch(() => {})
  void consumePendingHandoff()
}

// ---- Assistant Applied Events ----
const pageBridge = useAssistantPageBridgeStore()
const highlightOpId = ref<string | null>(null)
let highlightTimer: ReturnType<typeof setTimeout> | null = null
let appliedQueue: AssistantAppliedDetail[] = []
let appliedFlushScheduled = false
let appliedEpoch = 0
let varsEpoch = 0
let stopAssistantApplied: (() => void) | null = null

function clearOpHighlight(): void {
  if (highlightTimer != null) {
    clearTimeout(highlightTimer)
    highlightTimer = null
  }
  highlightOpId.value = null
}

function resetAppliedState(): void {
  appliedEpoch += 1
  varsEpoch += 1
  appliedQueue = []
  appliedFlushScheduled = false
  varsReloadScheduled = false
  clearOpHighlight()
}

let varsReloadScheduled = false
function scheduleVarsReload(): void {
  if (varsReloadScheduled) return
  varsReloadScheduled = true
  const epoch = varsEpoch
  const pid = props.projectId
  queueMicrotask(async () => {
    varsReloadScheduled = false
    if (epoch !== varsEpoch || !props.visible || props.projectId !== pid) return
    await loadSets()
    await loadVariables()
  })
}

function handleAssistantApplied(detail: AssistantAppliedDetail): void {
  if (shouldReloadBankVariables(detail, props.projectId)) {
    if (props.visible) scheduleVarsReload()
    return
  }
  if (!shouldReloadBankOps(detail, props.projectId)) return
  if (!props.visible) return
  appliedQueue.push(detail)
  if (appliedFlushScheduled) return
  appliedFlushScheduled = true
  queueMicrotask(() => { void flushAppliedBatch() })
}

async function flushAppliedBatch(): Promise<void> {
  appliedFlushScheduled = false
  if (appliedQueue.length === 0) return
  const batch = appliedQueue.splice(0)
  if (!props.visible) return
  const projectId = props.projectId
  const epoch = ++appliedEpoch
  if (batch.some((item) => item.action !== 'delete')) activeTab.value = 'operations'
  await reload()
  if (epoch !== appliedEpoch || !props.visible || props.projectId !== projectId) return
  const ids = batch
    .map((item) => item.resource_id)
    .filter((id): id is string => typeof id === 'string' && id.length > 0)
  const hitId = lastResourceIdInPage(ids, operations.value.map((op) => op.id))
  if (hitId != null) {
    highlightOpId.value = hitId
    if (highlightTimer != null) clearTimeout(highlightTimer)
    highlightTimer = setTimeout(() => {
      highlightOpId.value = null
      highlightTimer = null
    }, 3000)
    return
  }
  if (batch.length !== 1) return
  const detail = batch[0]
  if (!shouldAutoOpenBankOp(detail, {
    projectId,
    visible: props.visible,
    readonly: !!props.readonly,
    dirty: pageBridge.hasDirtyOverlay(),
    inCurrentPage: false,
    batchSize: batch.length,
  })) return
  try {
    const { data } = await getOperation(projectId, detail.resource_id as string)
    if (epoch !== appliedEpoch || !props.visible || props.projectId !== projectId) return
    openOpDialog(data)
  } catch {
    if (epoch !== appliedEpoch || !props.visible || props.projectId !== projectId) return
    ElMessage.error(t('dataBank.handoffOpUnavailable'))
  }
}

function opRowClassName({ row }: { row: BankOperation }): string {
  return highlightOpId.value != null && row.id === highlightOpId.value ? 'db-row-highlight' : ''
}

onMounted(() => {
  onOpen()
  stopAssistantApplied = onAssistantApplied(handleAssistantApplied)
})
onUnmounted(() => {
  stopAssistantApplied?.()
  stopAssistantApplied = null
  resetAppliedState()
})

// ---- Operation Dialog & Handoff ----
const opDialogVisible = ref(false)
const opDialogTarget = ref<BankOperation | null>(null)
const handoff = useAssistantHandoffStore()
const opDialogDraft = ref<BankOpHandoffPayload | null>(null)
const handoffBusy = ref(false)
let handoffEpoch = 0
let reopeningForDraft = false

function openOpDialog(row?: BankOperation, draft?: BankOpHandoffPayload | null) {
  if (props.readonly) return
  opDialogTarget.value = row || null
  opDialogDraft.value = draft ?? null
  if (opDialogVisible.value) {
    reopeningForDraft = true
    opDialogVisible.value = false
    void nextTick(() => {
      reopeningForDraft = false
      opDialogVisible.value = true
    })
    return
  }
  opDialogVisible.value = true
}

function onDraftConsumed() {
  opDialogDraft.value = null
  handoffBusy.value = false
  if (handoff.pending) queueMicrotask(() => { void consumePendingHandoff() })
}

async function consumePendingHandoff() {
  const decision = planBankOpHandoffConsume({
    visible: props.visible,
    drawerProjectId: props.projectId,
    readonly: !!props.readonly,
    busy: handoffBusy.value,
    pending: handoff.pending,
  })
  if (decision.action !== 'consume') return

  const draft = decision.draft
  const epoch = ++handoffEpoch
  handoffBusy.value = true
  let committed = false
  try {
    let row: BankOperation | undefined
    if (draft.operation_id != null) {
      try {
        const { data } = await getOperation(props.projectId, draft.operation_id)
        if (epoch !== handoffEpoch || !stillCurrent(draft)) return
        row = data
      } catch {
        if (epoch !== handoffEpoch || !stillCurrent(draft)) return
        ElMessage.error(t('dataBank.handoffOpUnavailable'))
        handoff.clearBankOpDraft()
        return
      }
    }
    if (epoch !== handoffEpoch || !stillCurrent(draft) || props.readonly) return
    handoff.consumeBankOpDraft()
    activeTab.value = 'operations'
    committed = true
    openOpDialog(row, draft)
  } finally {
    if (!committed) {
      handoffBusy.value = false
      const latest = handoff.pending
      if (latest && latest !== draft) queueMicrotask(() => { void consumePendingHandoff() })
    }
  }
}

function stillCurrent(draft: BankOpHandoffPayload): boolean {
  return isBankOpHandoffStillCurrent({
    pending: handoff.pending,
    draft,
    visible: props.visible,
    drawerProjectId: props.projectId,
  })
}

watch(() => props.visible, (visible) => {
  if (visible) {
    void consumePendingHandoff()
    return
  }
  handoffEpoch += 1
  opDialogDraft.value = null
  handoffBusy.value = false
  opDialogVisible.value = false
  resetAppliedState()
})

watch(() => props.projectId, () => {
  handoffEpoch += 1
  opDialogDraft.value = null
  handoffBusy.value = false
  opDialogVisible.value = false
  activeSetId.value = ''
  resetAppliedState()
  if (handoff.pending) queueMicrotask(() => { void consumePendingHandoff() })
})

watch(opDialogVisible, (open) => {
  if (open || reopeningForDraft) return
  handoffEpoch += 1
  opDialogDraft.value = null
  handoffBusy.value = false
})

watch(() => props.readonly, (readonly) => {
  if (!readonly) void consumePendingHandoff()
})

watch(() => handoff.pending, () => { void consumePendingHandoff() })

function onOpSaved() {
  invalidateBankVars(props.projectId)
  void reload().catch(() => {})
  emit('changed')
}

function onVarsWritten() {
  varKeyword.value = ''
  varSourceFilter.value = ''
  varPage.value = 1
  invalidateBankVars(props.projectId)
  void reload().catch(() => {})
}

async function onDeleteOp(row: BankOperation) {
  if (props.readonly) return
  if (!(await confirmAction(t('dataBank.deleteOpConfirm', { name: row.name }), t('dataBank.deleteConfirmTitle')))) return
  await deleteOperation(props.projectId, row.id)
  ElMessage.success(t('dataBank.deleted'))
  if (operations.value.length <= 1 && opPage.value > 1) opPage.value -= 1
  invalidateBankVars(props.projectId)
  await reload()
  emit('changed')
}

const runResultVisible = ref(false)
const runResult = ref<OperationRunResult | null>(null)
const runResultView = ref<StepTestResult | null>(null)

async function onRunOp(row: BankOperation) {
  const approval = await approveOperationRun(props.projectId, row, props.apiId ?? undefined)
  if (!approval) return
  runningId.value = row.id
  const t0 = performance.now()
  try {
    let { data } = await runOperation(props.projectId, row.id, {
      request_ctx: approval.requestCtx,
    })
    if (data.need_confirm || data.preview_only) {
      const ok = await confirmTwoHopWrite(row, data, approval.requestCtx)
      if (!ok) return
      ;({ data } = await runOperation(props.projectId, row.id, {
        request_ctx: approval.requestCtx,
        confirm_token: data.confirm_token,
      }))
    }
    const ms = Math.round(performance.now() - t0)
    runResult.value = data
    runResultView.value = buildStepTestResult(row, -1, ms, data)
    runResultVisible.value = true
  } finally {
    runningId.value = null
  }
}

// ---- Variable Create / Edit (with duplicate overwrite confirmation) ----
const varDialogVisible = ref(false)
const editingSecretExisting = ref(false)
const varForm = ref<Partial<BankVariable> & { id?: string; set_id?: string; set_slug?: string }>({})

function openVarDialog(row?: BankVariable) {
  if (props.readonly) return
  if (row) {
    const isSecret = Boolean(row.is_secret)
    editingSecretExisting.value = isSecret
    varForm.value = {
      id: row.id,
      name: row.name,
      value: isSecret ? '' : (row.value ?? ''),
      is_secret: isSecret,
      description: row.description ?? '',
      set_id: row.set_id || activeSetId.value,
      set_slug: row.set_slug || activeSetSlug.value,
    }
  } else {
    editingSecretExisting.value = false
    varForm.value = {
      name: '',
      value: '',
      is_secret: false,
      description: '',
      set_id: activeSetId.value,
      set_slug: activeSetSlug.value,
    }
  }
  varDialogVisible.value = true
}

function onVarFormSetChange(setId: string) {
  const hit = bankSets.value.find((s) => s.id === setId)
  if (hit) varForm.value.set_slug = hit.slug
}

async function onSaveVar() {
  if (props.readonly) return
  const trimmedName = (varForm.value.name || '').trim()
  if (!trimmedName || !/^[a-zA-Z_][a-zA-Z0-9_]*$/.test(trimmedName)) {
    ElMessage.warning(t('dataBank.varNameRequired'))
    return
  }
  const targetSet = bankSets.value.find((s) => s.id === varForm.value.set_id) ?? activeSet.value
  const targetSetId = targetSet?.id || varForm.value.set_id
  const targetSetSlug = targetSet?.slug || varForm.value.set_slug || 'global'
  const hasValueInput = (varForm.value.value ?? '') !== ''

  saving.value = true
  try {
    // Check duplicates against the full unsliced set variable list (never truncated at 200).
    const existingList = await listAllSetVariables(props.projectId, targetSetSlug, true)
    const duplicate = (existingList.data ?? []).find(
      (v) => v.name === trimmedName && v.id !== varForm.value.id,
    )
    if (duplicate) {
      if (
        varForm.value.id
        && varForm.value.id !== duplicate.id
        && editingSecretExisting.value
        && !hasValueInput
        && !duplicate.is_secret
      ) {
        ElMessage.warning(t('dataBank.secretMoveNeedsValue'))
        return
      }
      const confirmMsg = duplicate.is_secret
        ? t('dataBank.overwriteSecretConfirm', { set: targetSetSlug, name: trimmedName })
        : t('dataBank.overwriteConfirm', { set: targetSetSlug, name: trimmedName })
      const ok = await confirmAction(confirmMsg, t('dataBank.overwriteConfirmTitle'))
      if (!ok) return
      const overwritePayload: Partial<BankVariable> = {
        name: trimmedName,
        description: varForm.value.description ?? '',
        set_id: targetSetId,
        set_slug: targetSetSlug,
      }
      if (duplicate.is_secret || editingSecretExisting.value) {
        overwritePayload.is_secret = true
        if (hasValueInput) overwritePayload.value = varForm.value.value
      } else {
        overwritePayload.value = varForm.value.value ?? ''
      }
      await updateVariable(props.projectId, duplicate.id, overwritePayload)
      if (varForm.value.id && varForm.value.id !== duplicate.id) {
        await deleteVariable(props.projectId, varForm.value.id)
      }
    } else if (varForm.value.id) {
      const patchPayload: Partial<BankVariable> = {
        name: trimmedName,
        description: varForm.value.description ?? '',
        set_id: targetSetId,
        set_slug: targetSetSlug,
      }
      if (editingSecretExisting.value) {
        patchPayload.is_secret = true
        if (hasValueInput) patchPayload.value = varForm.value.value
      } else {
        patchPayload.value = varForm.value.value ?? ''
      }
      await updateVariable(props.projectId, varForm.value.id, patchPayload)
    } else {
      await createVariable(props.projectId, {
        name: trimmedName,
        value: varForm.value.value ?? '',
        is_secret: Boolean(varForm.value.is_secret),
        description: varForm.value.description ?? '',
        set_id: targetSetId,
        set_slug: targetSetSlug,
      })
    }
    ElMessage.success(t('dataBank.varSaved'))
    varDialogVisible.value = false
    if (targetSetId) activeSetId.value = targetSetId
    varKeyword.value = ''
    varSourceFilter.value = ''
    invalidateBankVars(props.projectId)
    await reload()
    emit('changed')
  } finally {
    saving.value = false
  }
}

const expandValueVisible = ref(false)
const expandValueTitle = ref('')
const expandValueText = ref('')
const expandValueFormat = ref<'json' | 'xml' | 'html' | 'text' | 'sql'>('json')

function openExpandValue(row: BankVariable) {
  expandValueTitle.value = t('dataBank.expandValueTitle', { name: row.name })
  expandValueText.value = row.value ?? ''
  expandValueFormat.value = 'json'
  expandValueVisible.value = true
}

const EXPAND_FIELD_KEY: Record<'target' | 'description', string> = {
  target: 'dataBank.colTarget',
  description: 'dataBank.colNotes',
}
function openExpandCell(
  row: { name: string; op_type?: BankOperation['op_type'] },
  field: 'target' | 'description',
  text: string | null | undefined,
) {
  const isSql = row.op_type === 'db_query' && field === 'target'
  expandValueTitle.value = t('dataBank.expandTitle', { field: t(EXPAND_FIELD_KEY[field]), name: row.name })
  expandValueText.value = text ?? ''
  expandValueFormat.value = isSql ? 'sql' : 'text'
  expandValueVisible.value = true
}

async function onDeleteVar(row: BankVariable) {
  if (props.readonly) return
  if (!(await confirmAction(t('dataBank.deleteVarConfirm', { name: row.name }), t('dataBank.deleteConfirmTitle')))) return
  await deleteVariable(props.projectId, row.id)
  ElMessage.success(t('dataBank.deleted'))
  if (variables.value.length <= 1 && varPage.value > 1) varPage.value -= 1
  invalidateBankVars(props.projectId)
  await reload()
  emit('changed')
}
</script>

<style scoped>
.db-filter {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
  margin-bottom: 10px;
}
.db-filter-kw {
  flex: 1;
  min-width: 140px;
  max-width: 280px;
}
.db-filter-type {
  width: 140px;
}
.db-filter-acts {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-left: auto;
}
.db-sets-layout {
  display: flex;
  gap: 12px;
  min-height: 0;
  flex: 1;
}
.db-sets-sidebar {
  width: 210px;
  flex: none;
  border: 1px solid var(--el-border-color-lighter);
  border-radius: 8px;
  padding: 10px;
  display: flex;
  flex-direction: column;
  gap: 8px;
  background: var(--el-fill-color-blank);
}
.db-sets-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
}
.db-sets-title {
  font-size: 12px;
  font-weight: 600;
  color: var(--el-text-color-primary);
}
.db-sets-list {
  list-style: none;
  padding: 0;
  margin: 0;
  display: flex;
  flex-direction: column;
  gap: 4px;
  overflow-y: auto;
}
.db-set-item {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
  padding: 7px 8px;
  border-radius: 6px;
  cursor: pointer;
  border: 1px solid transparent;
}
.db-set-item:hover {
  background: var(--el-fill-color-light);
}
.db-set-item.is-active {
  background: var(--el-color-primary-light-9);
  border-color: var(--el-color-primary-light-5);
}
.db-set-main {
  min-width: 0;
  flex: 1;
}
.db-set-name-row {
  display: flex;
  align-items: center;
  gap: 6px;
}
.db-set-name {
  font-size: 13px;
  font-weight: 500;
  color: var(--el-text-color-primary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.db-set-meta {
  display: flex;
  align-items: center;
  gap: 6px;
  margin-top: 2px;
}
.db-set-count {
  font-size: 11px;
  color: var(--el-text-color-secondary);
}
.db-set-acts {
  display: flex;
  align-items: center;
  gap: 2px;
}
.db-set-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 22px;
  height: 22px;
  border: 0;
  border-radius: 4px;
  background: transparent;
  color: var(--el-text-color-secondary);
  cursor: pointer;
}
.db-set-btn:hover {
  background: var(--el-fill-color);
  color: var(--el-color-primary);
}
.db-set-btn.is-danger:hover {
  color: var(--el-color-danger);
}
.db-sets-content {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
}
.db-slug-chip {
  font-size: 11px;
  padding: 1px 5px;
  border-radius: 4px;
  background: var(--el-fill-color-light);
  color: var(--el-text-color-regular);
}
.db-slug-hint {
  margin-top: 4px;
  font-size: 11px;
  line-height: 1.4;
  color: var(--el-text-color-secondary);
}
.db-slug-hint.is-invalid {
  color: var(--el-color-danger);
}
.db-cell-text {
  display: block;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.db-cell-clickable {
  cursor: pointer;
  border-radius: 3px;
}
.db-cell-clickable:hover {
  background: rgba(64, 158, 255, 0.12);
  text-decoration: underline;
  text-decoration-style: dotted;
}
.db-cell-link {
  display: block;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  cursor: pointer;
  border-bottom: 1px dashed transparent;
}
.db-cell-link:hover {
  border-bottom-color: var(--el-color-primary);
  color: var(--el-color-primary);
}
.db-pager {
  display: flex;
  justify-content: flex-end;
  margin-top: 10px;
}
.db-empty-state {
  padding: 24px 0;
  font-size: 12px;
  color: var(--el-text-color-secondary);
}
.db-var-count {
  margin-bottom: 8px;
}
.db-hint {
  font-size: 12px;
  color: var(--el-text-color-secondary);
}
.db-empty {
  font-size: 12px;
  color: var(--el-text-color-placeholder);
}
.db-run-head {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
  margin: 8px 0 6px;
  font-size: 12px;
}
.db-run-op {
  color: var(--mp-color-text-primary);
  font-weight: 600;
}
.db-run-status.is-ok {
  color: var(--mp-chip-get);
}
.db-run-detail,
.db-run-ms {
  color: var(--mp-color-text-secondary);
}
.db-run-ms {
  margin-left: auto;
}
.db-run-truncated {
  margin: 4px 0 0;
  font-size: 11px;
  color: var(--mp-chip-template);
}
.db-run-write {
  margin: 6px 0 0;
  font-size: 12px;
  color: var(--el-color-primary);
}
.db-run-capture {
  margin-bottom: 8px;
}
.db-cap-tag {
  margin: 2px 4px 2px 0;
}
.ai-ops {
  display: inline-flex;
  align-items: center;
  gap: 6px;
}
.ai-op {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 30px;
  height: 30px;
  border: 1px solid var(--el-border-color-lighter);
  border-radius: 6px;
  background: var(--mp-color-bg-card);
  color: var(--el-color-primary);
  cursor: pointer;
}
.ai-op:hover {
  border-color: var(--el-color-primary);
  background: var(--el-color-primary-light-9);
}
.ai-op.is-danger:hover {
  border-color: var(--el-color-danger);
  background: var(--el-color-danger-light-9);
}
.ai-op:disabled {
  opacity: 0.5;
  cursor: not-allowed;
}
</style>

<style>
.db-drawer .el-drawer__body {
  display: flex;
  flex-direction: column;
  overflow: hidden;
  padding-top: 8px;
  padding-bottom: 12px;
}
.db-drawer .el-tabs {
  flex: 1;
  display: flex;
  flex-direction: column;
  min-height: 0;
}
.db-drawer .el-tabs__header {
  flex: none;
}
.db-drawer .el-tabs__content {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
}
.db-drawer .el-tab-pane {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
}
.db-drawer .db-table-scroll {
  flex: 1;
  min-height: 0;
  overflow: auto;
}
.db-drawer .el-table__body tr.db-row-highlight > td {
  background: var(--el-color-primary-light-9) !important;
  transition: background-color 0.4s ease;
}
</style>
