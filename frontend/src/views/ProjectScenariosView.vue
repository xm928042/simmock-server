<template>
  <div class="tc-page">
    <header class="tc-head">
      <div class="tc-head-text">
        <h1 class="tc-title">{{ t('teamConsole.scenarios.pageTitle') }}</h1>
        <p class="tc-subtitle">{{ t('teamConsole.scenarios.pageSubtitle') }}</p>
      </div>
      <div class="tc-head-actions">
        <el-button :loading="activeTab === 'scenarios' ? scenariosLoading : plansLoading" @click="reloadActive">
          <el-icon><Refresh /></el-icon>
          <span>{{ t('common.action.refresh') }}</span>
        </el-button>
        <el-tooltip
          :content="canEditProject ? (activeTab === 'scenarios' ? t('teamConsole.scenarios.newScenario') : t('teamConsole.scenarios.newPlan')) : readonlyTip"
          placement="bottom"
        >
          <span>
            <el-button
              type="primary"
              :disabled="!canEditProject"
              @click="activeTab === 'scenarios' ? openCreateScenario() : openCreatePlan()"
            >
              <el-icon><Plus /></el-icon>
              <span>{{ activeTab === 'scenarios' ? t('teamConsole.scenarios.newScenario') : t('teamConsole.scenarios.newPlan') }}</span>
            </el-button>
          </span>
        </el-tooltip>
      </div>
    </header>

    <el-alert
      v-if="lastBankOpsWarning.length > 0"
      type="warning"
      :title="t('teamConsole.scenarios.mainBankWarningTitle')"
      :description="lastBankOpsWarning.join('; ')"
      show-icon
      closable
      @close="lastBankOpsWarning = []"
    />

    <el-tabs v-model="activeTab" @tab-change="onTabChange">
      <el-tab-pane :label="t('teamConsole.scenarios.tabScenarios')" name="scenarios">
        <form class="tc-toolbar" @submit.prevent="loadScenarios(1)">
          <el-input
            v-model="scenarioSearch"
            :placeholder="t('teamConsole.scenarios.searchPlaceholder')"
            clearable
            class="tc-search-input"
          />
          <el-button type="primary" native-type="submit" :loading="scenariosLoading">
            <el-icon><Search /></el-icon>
            <span>{{ t('common.action.search') }}</span>
          </el-button>
        </form>

        <div v-loading="scenariosLoading" class="tc-table-wrap">
          <el-table :data="scenarios" size="small" stripe row-key="id">
            <el-table-column prop="scenario_key" :label="t('teamConsole.scenarios.colScenarioKey')" min-width="150">
              <template #default="{ row }">
                <code class="tc-mono">{{ row.scenario_key }}</code>
              </template>
            </el-table-column>
            <el-table-column prop="name" :label="t('teamConsole.scenarios.colName')" min-width="160" show-overflow-tooltip />
            <el-table-column :label="t('teamConsole.scenarios.colPhases')" width="210">
              <template #default="{ row }">
                <span class="tc-mono">
                  {{ Array.isArray(row.setup_steps) ? row.setup_steps.length : 0 }} /
                  {{ Array.isArray(row.main_steps) ? row.main_steps.length : 0 }} /
                  {{ Array.isArray(row.teardown_steps) ? row.teardown_steps.length : 0 }}
                </span>
                <el-tag
                  v-if="hasMainBankOpStep(row)"
                  size="small"
                  type="warning"
                  class="tc-inline-tag"
                >
                  <el-icon><Warning /></el-icon>
                </el-tag>
              </template>
            </el-table-column>
            <el-table-column :label="t('teamConsole.scenarios.colHash')" min-width="140">
              <template #default="{ row }">
                <el-tooltip :content="row.canonical_hash" placement="top">
                  <code class="tc-mono">{{ row.canonical_hash.slice(0, 12) }}</code>
                </el-tooltip>
              </template>
            </el-table-column>
            <el-table-column :label="t('teamConsole.scenarios.colUpdatedAt')" width="170">
              <template #default="{ row }">
                <span :title="utcTitle(row.updated_at)">{{ formatTime(row.updated_at) }}</span>
              </template>
            </el-table-column>
            <el-table-column :label="t('teamConsole.scenarios.colActions')" width="110" align="center">
              <template #default="{ row }">
                <div v-if="canEditProject" class="tc-ops">
                  <el-tooltip :content="t('common.action.edit')" placement="top">
                    <button type="button" class="tc-op" :aria-label="t('common.action.edit')" @click="openEditScenario(row)">
                      <el-icon :size="16"><Edit /></el-icon>
                    </button>
                  </el-tooltip>
                  <el-tooltip :content="t('common.action.delete')" placement="top">
                    <button
                      type="button"
                      class="tc-op mp-icon-danger"
                      :aria-label="t('common.action.delete')"
                      @click="onDeleteScenario(row)"
                    >
                      <el-icon :size="16"><Delete /></el-icon>
                    </button>
                  </el-tooltip>
                </div>
                <span v-else class="tc-muted">{{ t('teamConsole.env.readonlyTip') }}</span>
              </template>
            </el-table-column>
          </el-table>
        </div>

        <div class="tc-pager">
          <el-pagination
            layout="prev, pager, next, total"
            :total="scenarioTotal"
            :page-size="20"
            :current-page="scenarioPage"
            @current-change="loadScenarios"
          />
        </div>
      </el-tab-pane>

      <el-tab-pane :label="t('teamConsole.scenarios.tabLoadPlans')" name="loadPlans">
        <form class="tc-toolbar" @submit.prevent="loadPlans(1)">
          <el-input
            v-model="planSearch"
            :placeholder="t('teamConsole.scenarios.searchPlaceholder')"
            clearable
            class="tc-search-input"
          />
          <el-select
            v-model="planScenarioFilter"
            clearable
            :placeholder="t('teamConsole.scenarios.filterScenarioAll')"
            class="tc-filter-select"
            @change="loadPlans(1)"
          >
            <el-option
              v-for="s in scenarioOptions"
              :key="s.id"
              :label="`${s.name} (${s.scenario_key})`"
              :value="s.id"
            />
          </el-select>
          <el-button type="primary" native-type="submit" :loading="plansLoading">
            <el-icon><Search /></el-icon>
            <span>{{ t('common.action.search') }}</span>
          </el-button>
        </form>

        <div v-loading="plansLoading" class="tc-table-wrap">
          <el-table :data="plans" size="small" stripe row-key="id">
            <el-table-column prop="plan_key" :label="t('teamConsole.scenarios.colPlanKey')" min-width="140">
              <template #default="{ row }">
                <code class="tc-mono">{{ row.plan_key }}</code>
              </template>
            </el-table-column>
            <el-table-column prop="name" :label="t('teamConsole.scenarios.colName')" min-width="150" show-overflow-tooltip />
            <el-table-column :label="t('teamConsole.scenarios.colScenario')" min-width="150" show-overflow-tooltip>
              <template #default="{ row }">
                <span>{{ scenarioLabelById(row.scenario_id) }}</span>
              </template>
            </el-table-column>
            <el-table-column prop="target_env_slug" :label="t('teamConsole.scenarios.colTargetEnv')" width="130">
              <template #default="{ row }">
                <code class="tc-mono">{{ row.target_env_slug }}</code>
              </template>
            </el-table-column>
            <el-table-column :label="t('teamConsole.scenarios.colProfile')" min-width="190">
              <template #default="{ row }">
                <span class="tc-mono">
                  {{ row.profile?.mode }} · VU {{ row.profile?.max_vus ?? 0 }}
                  <template v-if="row.profile?.duration_sec"> · {{ row.profile.duration_sec }}s</template>
                </span>
              </template>
            </el-table-column>
            <el-table-column :label="t('teamConsole.scenarios.colPushReport')" width="120" align="center">
              <template #default="{ row }">
                <el-tag size="small" :type="row.push_report_to_server ? 'success' : 'info'">
                  {{ row.push_report_to_server ? t('teamConsole.scenarios.pushEnabled') : t('teamConsole.scenarios.pushDisabled') }}
                </el-tag>
              </template>
            </el-table-column>
            <el-table-column :label="t('teamConsole.scenarios.colHash')" width="120">
              <template #default="{ row }">
                <el-tooltip :content="row.canonical_hash" placement="top">
                  <code class="tc-mono">{{ row.canonical_hash.slice(0, 12) }}</code>
                </el-tooltip>
              </template>
            </el-table-column>
            <el-table-column :label="t('teamConsole.scenarios.colActions')" width="110" align="center">
              <template #default="{ row }">
                <div v-if="canEditProject" class="tc-ops">
                  <el-tooltip :content="t('common.action.edit')" placement="top">
                    <button type="button" class="tc-op" :aria-label="t('common.action.edit')" @click="openEditPlan(row)">
                      <el-icon :size="16"><Edit /></el-icon>
                    </button>
                  </el-tooltip>
                  <el-tooltip :content="t('common.action.delete')" placement="top">
                    <button
                      type="button"
                      class="tc-op mp-icon-danger"
                      :aria-label="t('common.action.delete')"
                      @click="onDeletePlan(row)"
                    >
                      <el-icon :size="16"><Delete /></el-icon>
                    </button>
                  </el-tooltip>
                </div>
                <span v-else class="tc-muted">{{ t('teamConsole.env.readonlyTip') }}</span>
              </template>
            </el-table-column>
          </el-table>
        </div>

        <div class="tc-pager">
          <el-pagination
            layout="prev, pager, next, total"
            :total="planTotal"
            :page-size="20"
            :current-page="planPage"
            @current-change="loadPlans"
          />
        </div>
      </el-tab-pane>
    </el-tabs>
  </div>

  <el-dialog
    v-model="scenarioDialogVisible"
    :title="editingScenarioId ? t('teamConsole.scenarios.dlgEditScenario') : t('teamConsole.scenarios.dlgNewScenario')"
    width="760px"
    :close-on-click-modal="false"
  >
    <el-alert
      v-if="dialogWarnings.length > 0"
      type="warning"
      :title="t('teamConsole.scenarios.mainBankWarningTitle')"
      :description="dialogWarnings.join('; ')"
      show-icon
      :closable="false"
      class="tc-alert"
    />
    <el-form label-position="top" size="small">
      <div class="tc-form-grid">
        <el-form-item :label="t('teamConsole.scenarios.fieldScenarioKey')">
          <el-input v-model="scenarioForm.scenario_key" maxlength="64" />
        </el-form-item>
        <el-form-item :label="t('teamConsole.scenarios.fieldName')">
          <el-input v-model="scenarioForm.name" maxlength="120" />
        </el-form-item>
      </div>
      <el-form-item :label="t('teamConsole.scenarios.fieldDesc')">
        <el-input v-model="scenarioForm.description" />
      </el-form-item>
      <el-form-item :label="t('teamConsole.scenarios.fieldVariablesJson')">
        <el-input v-model="scenarioForm.variablesJson" type="textarea" :rows="3" class="tc-json-input" />
      </el-form-item>
      <el-form-item :label="t('teamConsole.scenarios.fieldSetupSteps')">
        <el-input v-model="scenarioForm.setupStepsJson" type="textarea" :rows="4" class="tc-json-input" />
      </el-form-item>
      <el-form-item :label="t('teamConsole.scenarios.fieldMainSteps')">
        <el-input v-model="scenarioForm.mainStepsJson" type="textarea" :rows="5" class="tc-json-input" />
      </el-form-item>
      <el-form-item :label="t('teamConsole.scenarios.fieldTeardownSteps')">
        <el-input v-model="scenarioForm.teardownStepsJson" type="textarea" :rows="4" class="tc-json-input" />
      </el-form-item>
    </el-form>
    <template #footer>
      <el-button @click="scenarioDialogVisible = false">
        <el-icon><Close /></el-icon>
        <span>{{ t('common.action.cancel') }}</span>
      </el-button>
      <el-button type="primary" :loading="savingScenario" @click="onSaveScenario">
        <el-icon><Check /></el-icon>
        <span>{{ t('common.action.save') }}</span>
      </el-button>
    </template>
  </el-dialog>

  <el-dialog
    v-model="planDialogVisible"
    :title="editingPlanId ? t('teamConsole.scenarios.dlgEditPlan') : t('teamConsole.scenarios.dlgNewPlan')"
    width="720px"
    :close-on-click-modal="false"
  >
    <el-form label-position="top" size="small">
      <div class="tc-form-grid">
        <el-form-item :label="t('teamConsole.scenarios.fieldPlanKey')">
          <el-input v-model="planForm.plan_key" maxlength="64" />
        </el-form-item>
        <el-form-item :label="t('teamConsole.scenarios.fieldName')">
          <el-input v-model="planForm.name" maxlength="120" />
        </el-form-item>
        <el-form-item :label="t('teamConsole.scenarios.fieldScenario')">
          <el-select v-model="planForm.scenario_id" filterable>
            <el-option
              v-for="s in scenarioOptions"
              :key="s.id"
              :label="`${s.name} (${s.scenario_key})`"
              :value="s.id"
            />
          </el-select>
        </el-form-item>
        <el-form-item :label="t('teamConsole.scenarios.fieldTargetEnv')">
          <el-input v-model="planForm.target_env_slug" maxlength="64" />
        </el-form-item>
        <el-form-item :label="t('teamConsole.scenarios.fieldMode')">
          <el-select v-model="planForm.mode">
            <el-option value="fixed_vu" :label="t('teamConsole.scenarios.modeFixedVu')" />
            <el-option value="constant_rps" :label="t('teamConsole.scenarios.modeConstantRps')" />
            <el-option value="ramping" :label="t('teamConsole.scenarios.modeRamping')" />
            <el-option value="spike" :label="t('teamConsole.scenarios.modeSpike')" />
          </el-select>
        </el-form-item>
        <el-form-item :label="t('teamConsole.scenarios.fieldMaxVus')">
          <el-input-number v-model="planForm.max_vus" :min="1" :max="100000" />
        </el-form-item>
        <el-form-item :label="t('teamConsole.scenarios.fieldTargetRps')">
          <el-input-number v-model="planForm.target_rps" :min="0" :max="1000000" />
        </el-form-item>
        <el-form-item :label="t('teamConsole.scenarios.fieldDurationSec')">
          <el-input-number v-model="planForm.duration_sec" :min="1" :max="86400" />
        </el-form-item>
      </div>
      <el-form-item :label="t('teamConsole.scenarios.fieldPushReport')">
        <el-switch v-model="planForm.push_report_to_server" />
      </el-form-item>
      <el-form-item :label="t('teamConsole.scenarios.fieldStagesJson')">
        <el-input v-model="planForm.stagesJson" type="textarea" :rows="3" class="tc-json-input" />
      </el-form-item>
      <el-form-item :label="t('teamConsole.scenarios.fieldDatasetsJson')">
        <el-input v-model="planForm.datasetsJson" type="textarea" :rows="3" class="tc-json-input" />
      </el-form-item>
      <el-form-item :label="t('teamConsole.scenarios.fieldSlaRulesJson')">
        <el-input v-model="planForm.slaRulesJson" type="textarea" :rows="4" class="tc-json-input" />
      </el-form-item>
    </el-form>
    <template #footer>
      <el-button @click="planDialogVisible = false">
        <el-icon><Close /></el-icon>
        <span>{{ t('common.action.cancel') }}</span>
      </el-button>
      <el-button type="primary" :loading="savingPlan" @click="onSavePlan">
        <el-icon><Check /></el-icon>
        <span>{{ t('common.action.save') }}</span>
      </el-button>
    </template>
  </el-dialog>
</template>

<script setup lang="ts">
defineEmits<{ (e: 'api-basic-saved'): void }>()

import { computed, inject, reactive, ref, watch, type Ref } from 'vue'
import { useRoute } from 'vue-router'
import { useI18n } from 'vue-i18n'
import { ElMessage } from 'element-plus'
import { Check, Close, Delete, Edit, Plus, Refresh, Search, Warning } from '@/components/icons'
import type { Project } from '@/api/projects'
import {
  createLoadPlan,
  createScenario,
  deleteLoadPlan,
  deleteScenario,
  getScenario,
  listLoadPlans,
  listScenarios,
  patchLoadPlan,
  patchScenario,
  type DatasetBindingSpec,
  type LoadPlanRecord,
  type LoadProfileMode,
  type LoadStageSpec,
  type ScenarioRecord,
  type ScenarioStepSpec,
  type SlaRuleSpec,
} from '@/api/scenarios'
import { confirmAction } from '@/utils/confirm'
import { formatTime, utcTitle } from '@/utils/datetime'
import { userFacingErrorText } from '@/utils/errorText'

const { t } = useI18n()
const route = useRoute()

const workbenchProject = inject<Ref<Project | null>>('workbenchProject', ref(null))
const workbenchProjectRef = inject<Ref<string>>('workbenchProjectRef', ref(''))
const canEditProject = inject<Ref<boolean>>('canEditProject', ref(false))
const readonlyTip = inject<Ref<string>>('workbenchReadonlyTip', ref(''))

const projectRef = computed(() => {
  const injected = workbenchProjectRef.value?.trim()
  if (injected) return injected
  const raw = String(route.params.id ?? '').trim()
  if (workbenchProject.value?.code) return workbenchProject.value.code
  if (raw && !/^\d+$/.test(raw)) return raw
  return ''
})

const activeTab = ref<'scenarios' | 'loadPlans'>('scenarios')

const scenarios = ref<ScenarioRecord[]>([])
const scenarioOptions = ref<ScenarioRecord[]>([])
const scenarioTotal = ref(0)
const scenarioPage = ref(1)
const scenarioSearch = ref('')
const scenariosLoading = ref(false)
const lastBankOpsWarning = ref<string[]>([])

const plans = ref<LoadPlanRecord[]>([])
const planTotal = ref(0)
const planPage = ref(1)
const planSearch = ref('')
const planScenarioFilter = ref('')
const plansLoading = ref(false)

const scenarioDialogVisible = ref(false)
const editingScenarioId = ref<string | null>(null)
const savingScenario = ref(false)
const dialogWarnings = ref<string[]>([])
const scenarioForm = reactive({
  scenario_key: '',
  name: '',
  description: '',
  variablesJson: '{}',
  setupStepsJson: '[]',
  mainStepsJson: '[]',
  teardownStepsJson: '[]',
})

const planDialogVisible = ref(false)
const editingPlanId = ref<string | null>(null)
const savingPlan = ref(false)
const planForm = reactive<{
  plan_key: string
  name: string
  scenario_id: string
  target_env_slug: string
  mode: LoadProfileMode
  max_vus: number
  target_rps: number
  duration_sec: number
  push_report_to_server: boolean
  stagesJson: string
  datasetsJson: string
  slaRulesJson: string
}>({
  plan_key: '',
  name: '',
  scenario_id: '',
  target_env_slug: 'local',
  mode: 'fixed_vu',
  max_vus: 10,
  target_rps: 0,
  duration_sec: 30,
  push_report_to_server: false,
  stagesJson: '[]',
  datasetsJson: '[]',
  slaRulesJson: '[]',
})

function hasMainBankOpStep(row: ScenarioRecord): boolean {
  return Array.isArray(row.main_steps) && row.main_steps.some((s) => s.kind === 'bank_op')
}

function scenarioLabelById(id: string): string {
  const found =
    scenarioOptions.value.find((s) => s.id === id) ??
    scenarios.value.find((s) => s.id === id)
  return found ? `${found.name} (${found.scenario_key})` : id
}

async function loadScenarioOptions() {
  if (!projectRef.value) return
  try {
    const { data } = await listScenarios(
      projectRef.value,
      { page: 1, page_size: 100 },
      { silent: true },
    )
    scenarioOptions.value = data.items
  } catch {
    // 下拉选项辅助加载失败时保留既有选项
  }
}

async function loadScenarios(page = 1) {
  if (!projectRef.value) return
  scenariosLoading.value = true
  scenarioPage.value = page
  try {
    const { data } = await listScenarios(
      projectRef.value,
      {
        page,
        page_size: 20,
        q: scenarioSearch.value.trim() || undefined,
      },
      { silent: true },
    )
    scenarios.value = data.items
    scenarioTotal.value = data.total
  } catch (e) {
    ElMessage.error(userFacingErrorText(e))
  } finally {
    scenariosLoading.value = false
  }
}

async function loadPlans(page = 1) {
  if (!projectRef.value) return
  plansLoading.value = true
  planPage.value = page
  try {
    const { data } = await listLoadPlans(
      projectRef.value,
      {
        page,
        page_size: 20,
        q: planSearch.value.trim() || undefined,
        scenario_id: planScenarioFilter.value || undefined,
      },
      { silent: true },
    )
    plans.value = data.items
    planTotal.value = data.total
  } catch (e) {
    ElMessage.error(userFacingErrorText(e))
  } finally {
    plansLoading.value = false
  }
}

function onTabChange(tab: string | number) {
  if (tab === 'loadPlans' && plans.value.length === 0) {
    void loadPlans(1)
  }
}

function reloadActive() {
  if (activeTab.value === 'scenarios') void loadScenarios(scenarioPage.value)
  else void loadPlans(planPage.value)
}

function openCreateScenario() {
  editingScenarioId.value = null
  dialogWarnings.value = []
  scenarioForm.scenario_key = ''
  scenarioForm.name = ''
  scenarioForm.description = ''
  scenarioForm.variablesJson = '{}'
  scenarioForm.setupStepsJson = '[]'
  scenarioForm.mainStepsJson = '[]'
  scenarioForm.teardownStepsJson = '[]'
  scenarioDialogVisible.value = true
}

async function openEditScenario(row: ScenarioRecord) {
  editingScenarioId.value = row.id
  dialogWarnings.value = []
  scenarioForm.scenario_key = row.scenario_key
  scenarioForm.name = row.name
  scenarioForm.description = row.description || ''
  scenarioForm.variablesJson = JSON.stringify(row.variables ?? {}, null, 2)
  scenarioForm.setupStepsJson = JSON.stringify(row.setup_steps ?? [], null, 2)
  scenarioForm.mainStepsJson = JSON.stringify(row.main_steps ?? [], null, 2)
  scenarioForm.teardownStepsJson = JSON.stringify(row.teardown_steps ?? [], null, 2)
  scenarioDialogVisible.value = true
  if (!projectRef.value) return
  try {
    const { data } = await getScenario(projectRef.value, row.id, { silent: true })
    dialogWarnings.value = data.main_bank_ops_warning ?? []
  } catch {
    // 弹窗打开时辅助获取告警，失败不影响编辑表单展示
  }
}

function parseJsonObject(raw: string, fieldLabel: string): Record<string, unknown> | null {
  try {
    const parsed = JSON.parse(raw)
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
      ElMessage.warning(t('teamConsole.scenarios.jsonObjectErr', { field: fieldLabel }))
      return null
    }
    return parsed as Record<string, unknown>
  } catch {
    ElMessage.warning(t('teamConsole.scenarios.jsonObjectErr', { field: fieldLabel }))
    return null
  }
}

function parseJsonArray<T>(raw: string, fieldLabel: string): T[] | null {
  try {
    const parsed = JSON.parse(raw)
    if (!Array.isArray(parsed)) {
      ElMessage.warning(t('teamConsole.scenarios.jsonArrayErr', { field: fieldLabel }))
      return null
    }
    return parsed as T[]
  } catch {
    ElMessage.warning(t('teamConsole.scenarios.jsonArrayErr', { field: fieldLabel }))
    return null
  }
}

async function onSaveScenario() {
  if (!projectRef.value) return
  const key = scenarioForm.scenario_key.trim()
  const name = scenarioForm.name.trim()
  if (!key) {
    ElMessage.warning(t('teamConsole.scenarios.validationKeyRequired'))
    return
  }
  if (!name) {
    ElMessage.warning(t('teamConsole.scenarios.validationNameRequired'))
    return
  }

  const variables = parseJsonObject(scenarioForm.variablesJson, t('teamConsole.scenarios.fieldVariablesJson'))
  if (!variables) return
  const setupSteps = parseJsonArray<ScenarioStepSpec>(scenarioForm.setupStepsJson, t('teamConsole.scenarios.fieldSetupSteps'))
  if (!setupSteps) return
  const mainSteps = parseJsonArray<ScenarioStepSpec>(scenarioForm.mainStepsJson, t('teamConsole.scenarios.fieldMainSteps'))
  if (!mainSteps) return
  const teardownSteps = parseJsonArray<ScenarioStepSpec>(scenarioForm.teardownStepsJson, t('teamConsole.scenarios.fieldTeardownSteps'))
  if (!teardownSteps) return

  savingScenario.value = true
  try {
    const payload = {
      scenario_key: key,
      name,
      description: scenarioForm.description.trim(),
      variables,
      setup_steps: setupSteps,
      main_steps: mainSteps,
      teardown_steps: teardownSteps,
    }
    const res = editingScenarioId.value
      ? await patchScenario(projectRef.value, editingScenarioId.value, payload, { silent: true })
      : await createScenario(projectRef.value, payload, { silent: true })
    const warnings = res.data.main_bank_ops_warning ?? []
    lastBankOpsWarning.value = warnings
    dialogWarnings.value = warnings
    ElMessage.success(t('teamConsole.scenarios.scenarioSaved'))
    scenarioDialogVisible.value = false
    await Promise.all([loadScenarios(scenarioPage.value), loadScenarioOptions()])
  } catch (e) {
    ElMessage.error(userFacingErrorText(e))
  } finally {
    savingScenario.value = false
  }
}

async function onDeleteScenario(row: ScenarioRecord) {
  if (!projectRef.value) return
  const ok = await confirmAction(
    t('teamConsole.scenarios.confirmDeleteScenario', { name: row.name }),
  )
  if (!ok) return
  try {
    await deleteScenario(projectRef.value, row.id, { silent: true })
    ElMessage.success(t('teamConsole.scenarios.scenarioDeleted'))
    await Promise.all([loadScenarios(scenarioPage.value), loadScenarioOptions()])
  } catch (e) {
    ElMessage.error(userFacingErrorText(e))
  }
}

function openCreatePlan() {
  editingPlanId.value = null
  planForm.plan_key = ''
  planForm.name = ''
  planForm.scenario_id = scenarioOptions.value[0]?.id ?? scenarios.value[0]?.id ?? ''
  planForm.target_env_slug = 'local'
  planForm.mode = 'fixed_vu'
  planForm.max_vus = 10
  planForm.target_rps = 0
  planForm.duration_sec = 30
  planForm.push_report_to_server = false
  planForm.stagesJson = '[]'
  planForm.datasetsJson = '[]'
  planForm.slaRulesJson = '[]'
  planDialogVisible.value = true
}

function openEditPlan(row: LoadPlanRecord) {
  editingPlanId.value = row.id
  planForm.plan_key = row.plan_key
  planForm.name = row.name
  planForm.scenario_id = row.scenario_id
  planForm.target_env_slug = row.target_env_slug
  planForm.mode = row.profile?.mode ?? 'fixed_vu'
  planForm.max_vus = row.profile?.max_vus ?? 10
  planForm.target_rps = row.profile?.target_rps ?? 0
  planForm.duration_sec = row.profile?.duration_sec ?? 30
  planForm.push_report_to_server = row.push_report_to_server
  planForm.stagesJson = JSON.stringify(row.profile?.stages ?? [], null, 2)
  planForm.datasetsJson = JSON.stringify(row.datasets ?? [], null, 2)
  planForm.slaRulesJson = JSON.stringify(row.sla_rules ?? [], null, 2)
  planDialogVisible.value = true
}

async function onSavePlan() {
  if (!projectRef.value) return
  const key = planForm.plan_key.trim()
  const name = planForm.name.trim()
  const envSlug = planForm.target_env_slug.trim()
  if (!key) {
    ElMessage.warning(t('teamConsole.scenarios.validationKeyRequired'))
    return
  }
  if (!name) {
    ElMessage.warning(t('teamConsole.scenarios.validationNameRequired'))
    return
  }
  if (!planForm.scenario_id) {
    ElMessage.warning(t('teamConsole.scenarios.validationScenarioRequired'))
    return
  }
  if (!envSlug) {
    ElMessage.warning(t('teamConsole.scenarios.validationEnvRequired'))
    return
  }

  const stages = parseJsonArray<LoadStageSpec>(planForm.stagesJson, t('teamConsole.scenarios.fieldStagesJson'))
  if (!stages) return
  const datasets = parseJsonArray<DatasetBindingSpec>(planForm.datasetsJson, t('teamConsole.scenarios.fieldDatasetsJson'))
  if (!datasets) return
  const slaRules = parseJsonArray<SlaRuleSpec>(planForm.slaRulesJson, t('teamConsole.scenarios.fieldSlaRulesJson'))
  if (!slaRules) return

  savingPlan.value = true
  try {
    const profile = {
      mode: planForm.mode,
      max_vus: Math.max(1, Number(planForm.max_vus) || 1),
      ...(planForm.mode === 'constant_rps' && planForm.target_rps > 0
        ? { target_rps: Number(planForm.target_rps) }
        : {}),
      duration_sec: Math.max(1, Number(planForm.duration_sec) || 1),
      ...(stages.length > 0 || planForm.mode === 'ramping' || planForm.mode === 'spike'
        ? { stages }
        : {}),
    }
    const payload = {
      plan_key: key,
      name,
      scenario_id: planForm.scenario_id,
      target_env_slug: envSlug,
      profile,
      datasets,
      sla_rules: slaRules,
      push_report_to_server: planForm.push_report_to_server,
    }
    if (editingPlanId.value) {
      await patchLoadPlan(projectRef.value, editingPlanId.value, payload, { silent: true })
    } else {
      await createLoadPlan(projectRef.value, payload, { silent: true })
    }
    ElMessage.success(t('teamConsole.scenarios.planSaved'))
    planDialogVisible.value = false
    await loadPlans(planPage.value)
  } catch (e) {
    ElMessage.error(userFacingErrorText(e))
  } finally {
    savingPlan.value = false
  }
}

async function onDeletePlan(row: LoadPlanRecord) {
  if (!projectRef.value) return
  const ok = await confirmAction(
    t('teamConsole.scenarios.confirmDeletePlan', { name: row.name }),
  )
  if (!ok) return
  try {
    await deleteLoadPlan(projectRef.value, row.id, { silent: true })
    ElMessage.success(t('teamConsole.scenarios.planDeleted'))
    await loadPlans(planPage.value)
  } catch (e) {
    ElMessage.error(userFacingErrorText(e))
  }
}

watch(
  projectRef,
  (val) => {
    if (!val) return
    void loadScenarioOptions()
    void loadScenarios(1)
    void loadPlans(1)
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
  flex-wrap: wrap;
}

.tc-toolbar {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-bottom: 12px;
  flex-wrap: wrap;
}

.tc-search-input {
  width: 240px;
}

.tc-filter-select {
  width: 220px;
}

.tc-table-wrap {
  overflow-x: auto;
}

.tc-pager {
  display: flex;
  justify-content: flex-end;
  margin-top: 12px;
}

.tc-mono {
  font-family: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
  font-size: 12px;
}

.tc-muted {
  color: var(--mp-color-text-secondary);
  font-size: 12px;
}

.tc-inline-tag {
  margin-left: 6px;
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

.tc-form-grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 8px 16px;
}

.tc-json-input {
  font-family: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
}

.tc-alert {
  margin-bottom: 12px;
}
</style>
