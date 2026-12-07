<template>
  <div class="tc-page">
    <header class="tc-head">
      <div class="tc-head-text">
        <h1 class="tc-title">{{ t('teamConsole.env.pageTitle') }}</h1>
        <p class="tc-subtitle">{{ t('teamConsole.env.pageSubtitle') }}</p>
      </div>
      <div class="tc-head-actions">
        <el-button :loading="loading" @click="loadEnvironments">
          <el-icon><Refresh /></el-icon>
          <span>{{ t('common.action.refresh') }}</span>
        </el-button>
        <el-button :loading="syncLoading" @click="openSyncPreview">
          <el-icon><Connection /></el-icon>
          <span>{{ t('teamConsole.env.syncPreviewBtn') }}</span>
        </el-button>
        <el-tooltip
          :content="canEditProject ? t('teamConsole.env.newEnv') : readonlyTip"
          placement="bottom"
        >
          <span>
            <el-button type="primary" :disabled="!canEditProject" @click="openCreateDialog">
              <el-icon><Plus /></el-icon>
              <span>{{ t('teamConsole.env.newEnv') }}</span>
            </el-button>
          </span>
        </el-tooltip>
      </div>
    </header>

    <div class="tc-toolbar">
      <el-radio-group v-model="scopeFilter" size="small">
        <el-radio-button value="all">
          {{ t('teamConsole.env.tabAll', { n: scopeSummary.total }) }}
        </el-radio-button>
        <el-radio-button value="local">
          {{ t('teamConsole.env.tabLocal', { n: scopeSummary.local }) }}
        </el-radio-button>
        <el-radio-button value="server">
          {{ t('teamConsole.env.tabServer', { n: scopeSummary.server }) }}
        </el-radio-button>
      </el-radio-group>
    </div>

    <el-alert
      v-if="loadError"
      type="error"
      :title="loadError"
      :closable="false"
      show-icon
      class="tc-alert"
    />

    <div v-loading="loading" class="tc-table-wrap">
      <el-table :data="visibleEnvironments" size="small" stripe row-key="id">
        <el-table-column prop="slug" :label="t('teamConsole.env.colSlug')" min-width="150" show-overflow-tooltip>
          <template #default="{ row }">
            <code class="tc-mono">{{ row.slug }}</code>
          </template>
        </el-table-column>
        <el-table-column prop="name" :label="t('teamConsole.env.colName')" min-width="160" show-overflow-tooltip />
        <el-table-column :label="t('teamConsole.env.colScope')" width="130">
          <template #default="{ row }">
            <el-tag size="small" :type="row.scope === 'server' ? 'primary' : 'info'">
              {{ row.scope === 'server' ? t('teamConsole.env.scopeServer') : t('teamConsole.env.scopeLocal') }}
            </el-tag>
          </template>
        </el-table-column>
        <el-table-column :label="t('teamConsole.env.colDefault')" width="96" align="center">
          <template #default="{ row }">
            <el-tag v-if="row.is_default" size="small" type="success">
              {{ t('teamConsole.env.badgeDefault') }}
            </el-tag>
            <span v-else class="tc-muted">—</span>
          </template>
        </el-table-column>
        <el-table-column :label="t('teamConsole.env.colVarCount')" width="96" align="right">
          <template #default="{ row }">{{ row.variables.length }}</template>
        </el-table-column>
        <el-table-column :label="t('teamConsole.env.colSecret')" width="140">
          <template #default="{ row }">
            <el-tag v-if="row.has_secret" size="small" type="warning">
              {{ t('teamConsole.env.badgeHasSecret', { n: row.secret_keys.length }) }}
            </el-tag>
            <span v-else class="tc-muted">{{ t('teamConsole.env.badgeNoSecret') }}</span>
          </template>
        </el-table-column>
        <el-table-column :label="t('teamConsole.env.colUpdatedAt')" width="170">
          <template #default="{ row }">
            <span :title="utcTitle(row.updated_at)">{{ formatTime(row.updated_at) }}</span>
          </template>
        </el-table-column>
        <el-table-column :label="t('teamConsole.env.colActions')" width="110" align="center">
          <template #default="{ row }">
            <div v-if="canEditProject" class="tc-ops">
              <el-tooltip :content="t('common.action.edit')" placement="top">
                <button type="button" class="tc-op" :aria-label="t('common.action.edit')" @click="openEditDialog(row)">
                  <el-icon :size="16"><Edit /></el-icon>
                </button>
              </el-tooltip>
              <el-tooltip :content="t('common.action.delete')" placement="top">
                <button
                  type="button"
                  class="tc-op mp-icon-danger"
                  :aria-label="t('common.action.delete')"
                  @click="onDeleteEnvironment(row)"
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

    <section v-if="syncVisible" class="tc-section">
      <div class="tc-section-head">
        <h2>{{ t('teamConsole.env.syncTitle') }}</h2>
        <div class="tc-sync-controls">
          <el-checkbox v-model="syncIncludeLocal" @change="fetchSyncPreview">
            {{ t('teamConsole.env.syncIncludeLocal') }}
          </el-checkbox>
          <el-button size="small" :loading="syncLoading" @click="fetchSyncPreview">
            <el-icon><Refresh /></el-icon>
            <span>{{ t('teamConsole.env.syncRefresh') }}</span>
          </el-button>
        </div>
      </div>

      <div v-if="syncSnapshot" v-loading="syncLoading" class="tc-sync-body">
        <div class="tc-stat-grid">
          <div class="tc-stat-card">
            <div class="tc-stat-label">{{ t('teamConsole.env.syncTotalHashes') }}</div>
            <div class="tc-stat-value">{{ baseHashRows.length }}</div>
          </div>
          <div class="tc-stat-card">
            <div class="tc-stat-label">{{ t('teamConsole.env.syncPresetCount') }}</div>
            <div class="tc-stat-value">{{ managedPresetCount }}</div>
          </div>
          <div class="tc-stat-card">
            <div class="tc-stat-label">{{ t('teamConsole.env.syncEnvsCount') }}</div>
            <div class="tc-stat-value">{{ syncSnapshot.project.environments.length }}</div>
          </div>
          <div class="tc-stat-card">
            <div class="tc-stat-label">{{ t('teamConsole.env.syncApisCount') }}</div>
            <div class="tc-stat-value">{{ syncSnapshot.project.apis.length }}</div>
          </div>
          <div class="tc-stat-card">
            <div class="tc-stat-label">{{ t('teamConsole.env.syncScenariosCount') }}</div>
            <div class="tc-stat-value">{{ syncSnapshot.project.scenarios.length }}</div>
          </div>
          <div class="tc-stat-card">
            <div class="tc-stat-label">{{ t('teamConsole.env.syncLoadPlansCount') }}</div>
            <div class="tc-stat-value">{{ syncSnapshot.project.load_plans.length }}</div>
          </div>
          <div class="tc-stat-card">
            <div class="tc-stat-label">{{ t('teamConsole.env.syncAssetsCount') }}</div>
            <div class="tc-stat-value">{{ syncSnapshot.project.assets_manifest.length }}</div>
          </div>
        </div>

        <el-table
          v-if="baseHashRows.length > 0"
          :data="baseHashRows"
          size="small"
          max-height="260"
          stripe
        >
          <el-table-column prop="entityKey" :label="t('teamConsole.env.syncHashKey')" min-width="220">
            <template #default="{ row }">
              <code class="tc-mono">{{ row.entityKey }}</code>
            </template>
          </el-table-column>
          <el-table-column prop="hash" :label="t('teamConsole.env.syncHashVal')" min-width="320" show-overflow-tooltip>
            <template #default="{ row }">
              <code class="tc-mono">{{ row.hash }}</code>
            </template>
          </el-table-column>
        </el-table>
        <el-empty v-else :description="t('teamConsole.env.syncEmpty')" :image-size="48" />
      </div>
    </section>
  </div>

  <el-dialog
    v-model="dialogVisible"
    :title="editingId ? t('teamConsole.env.dlgEdit') : t('teamConsole.env.dlgNew')"
    width="780px"
    :close-on-click-modal="false"
  >
    <el-form label-width="110px" size="small">
      <div class="tc-form-grid">
        <el-form-item :label="t('teamConsole.env.fieldSlug')">
          <el-input v-model="form.slug" :placeholder="t('teamConsole.env.slugPlaceholder')" maxlength="64" />
        </el-form-item>
        <el-form-item :label="t('teamConsole.env.fieldName')">
          <el-input v-model="form.name" :placeholder="t('teamConsole.env.namePlaceholder')" maxlength="120" />
        </el-form-item>
        <el-form-item :label="t('teamConsole.env.fieldScope')">
          <el-select v-model="form.scope">
            <el-option value="local" :label="t('teamConsole.env.scopeLocal')" />
            <el-option value="server" :label="t('teamConsole.env.scopeServer')" />
          </el-select>
        </el-form-item>
        <el-form-item :label="t('teamConsole.env.fieldDefault')">
          <el-switch v-model="form.is_default" />
          <span class="tc-inline-hint">{{ t('teamConsole.env.fieldDefaultHint') }}</span>
        </el-form-item>
      </div>

      <div class="tc-vars-header">
        <h2>{{ t('teamConsole.env.variablesHeading') }}</h2>
        <el-button size="small" @click="addVariableRow">
          <el-icon><Plus /></el-icon>
          <span>{{ t('teamConsole.env.addVariable') }}</span>
        </el-button>
      </div>

      <el-alert
        type="info"
        :title="t('teamConsole.env.secretMaskedHint')"
        :closable="false"
        show-icon
        class="tc-alert"
      />

      <el-table v-if="form.variables.length > 0" :data="form.variables" size="small" border>
        <el-table-column :label="t('teamConsole.env.varKey')" min-width="140">
          <template #default="{ row }">
            <el-tooltip
              :content="t('teamConsole.env.secretKeyLockedHint')"
              :disabled="!row.hasStoredSecret"
              placement="top"
            >
              <el-input
                v-model="row.key"
                size="small"
                :disabled="row.hasStoredSecret"
                :placeholder="t('teamConsole.env.varKeyPH')"
              />
            </el-tooltip>
          </template>
        </el-table-column>
        <el-table-column :label="t('teamConsole.env.varSecret')" width="84" align="center">
          <template #default="{ row }">
            <el-switch v-model="row.is_secret" size="small" @change="onSecretToggle(row)" />
          </template>
        </el-table-column>
        <el-table-column :label="t('teamConsole.env.varValue')" min-width="210">
          <template #default="{ row }">
            <div v-if="row.is_secret" class="tc-secret-cell">
              <el-input
                v-model="row.secretInput"
                type="password"
                show-password
                size="small"
                :disabled="row.clearSecret"
                :placeholder="row.hasStoredSecret ? t('teamConsole.env.varSecretKeepPH') : t('teamConsole.env.varSecretNewPH')"
              />
              <el-checkbox v-if="row.hasStoredSecret" v-model="row.clearSecret" size="small">
                {{ t('teamConsole.env.varClearSecret') }}
              </el-checkbox>
            </div>
            <el-input
              v-else
              v-model="row.default_value"
              size="small"
              :placeholder="t('teamConsole.env.varDefaultPH')"
            />
          </template>
        </el-table-column>
        <el-table-column :label="t('teamConsole.env.varDesc')" min-width="130">
          <template #default="{ row }">
            <el-input v-model="row.description" size="small" :placeholder="t('teamConsole.env.varDescPH')" />
          </template>
        </el-table-column>
        <el-table-column width="56" align="center">
          <template #default="{ $index }">
            <button
              type="button"
              class="tc-op mp-icon-danger"
              :aria-label="t('common.action.remove')"
              @click="removeVariableRow($index)"
            >
              <el-icon :size="16"><Delete /></el-icon>
            </button>
          </template>
        </el-table-column>
      </el-table>
      <el-empty v-else :description="t('teamConsole.env.varEmpty')" :image-size="40" />
    </el-form>

    <template #footer>
      <el-button @click="dialogVisible = false">
        <el-icon><Close /></el-icon>
        <span>{{ t('common.action.cancel') }}</span>
      </el-button>
      <el-button type="primary" :loading="saving" @click="onSaveEnvironment">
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
import { Check, Close, Connection, Delete, Edit, Plus, Refresh } from '@/components/icons'
import type { Project } from '@/api/projects'
import {
  createEnvironment,
  deleteEnvironment,
  listEnvironments,
  patchEnvironment,
  type EnvironmentDto,
  type EnvironmentScope,
  type EnvVariableItem,
} from '@/api/environments'
import { pullProjectSync, type SyncPullResponse } from '@/api/sync'
import { confirmAction } from '@/utils/confirm'
import { formatTime, utcTitle } from '@/utils/datetime'
import { userFacingErrorText } from '@/utils/errorText'
import { computeEnvScopeSummary, maskSecretVariableValue } from '@/utils/loadTrends'

interface EditableVarRow {
  key: string
  default_value: string
  is_secret: boolean
  description: string
  secretInput: string
  hasStoredSecret: boolean
  clearSecret: boolean
}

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

const allEnvironments = ref<EnvironmentDto[]>([])
const scopeFilter = ref<'all' | EnvironmentScope>('all')
const loading = ref(false)
const loadError = ref('')

const scopeSummary = computed(() => computeEnvScopeSummary(allEnvironments.value))
const visibleEnvironments = computed(() => {
  if (scopeFilter.value === 'all') return allEnvironments.value
  return allEnvironments.value.filter((env) => env.scope === scopeFilter.value)
})

const dialogVisible = ref(false)
const editingId = ref<string | null>(null)
const saving = ref(false)
const form = reactive<{
  slug: string
  name: string
  scope: EnvironmentScope
  is_default: boolean
  variables: EditableVarRow[]
}>({
  slug: '',
  name: '',
  scope: 'local',
  is_default: false,
  variables: [],
})

const syncVisible = ref(false)
const syncIncludeLocal = ref(true)
const syncLoading = ref(false)
const syncSnapshot = ref<SyncPullResponse | null>(null)

const baseHashRows = computed(() => {
  const hashes = syncSnapshot.value?.base_hashes ?? {}
  return Object.entries(hashes)
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([entityKey, hash]) => ({ entityKey, hash }))
})

const managedPresetCount = computed(() => {
  const dsList = syncSnapshot.value?.project.bank?.datasources ?? []
  return dsList.filter((d) => Boolean(d.managed_by_server)).length
})

async function loadEnvironments() {
  if (!projectRef.value) return
  loading.value = true
  loadError.value = ''
  try {
    const { data } = await listEnvironments(projectRef.value, undefined, { silent: true })
    allEnvironments.value = data.items
  } catch (e) {
    loadError.value = userFacingErrorText(e)
  } finally {
    loading.value = false
  }
}

async function fetchSyncPreview() {
  if (!projectRef.value) return
  syncLoading.value = true
  try {
    const { data } = await pullProjectSync(
      projectRef.value,
      { include_local_envs: syncIncludeLocal.value },
      { silent: true },
    )
    syncSnapshot.value = data
  } catch (e) {
    ElMessage.error(userFacingErrorText(e))
  } finally {
    syncLoading.value = false
  }
}

function openSyncPreview() {
  syncVisible.value = true
  void fetchSyncPreview()
}

function openCreateDialog() {
  editingId.value = null
  form.slug = ''
  form.name = ''
  form.scope = scopeFilter.value === 'server' ? 'server' : 'local'
  form.is_default = false
  form.variables = []
  dialogVisible.value = true
}

function openEditDialog(row: EnvironmentDto) {
  editingId.value = row.id
  form.slug = row.slug
  form.name = row.name
  form.scope = row.scope
  form.is_default = row.is_default
  const secretSet = new Set(row.secret_keys)
  form.variables = row.variables.map((v) => ({
    key: v.key,
    default_value: v.is_secret ? '' : maskSecretVariableValue(false, v.default_value),
    is_secret: v.is_secret,
    description: v.description || '',
    secretInput: '',
    hasStoredSecret: v.is_secret && secretSet.has(v.key),
    clearSecret: false,
  }))
  dialogVisible.value = true
}

function addVariableRow() {
  form.variables.push({
    key: '',
    default_value: '',
    is_secret: false,
    description: '',
    secretInput: '',
    hasStoredSecret: false,
    clearSecret: false,
  })
}

function removeVariableRow(index: number) {
  form.variables.splice(index, 1)
}

function onSecretToggle(row: EditableVarRow) {
  if (row.is_secret) {
    // 切换为敏感变量时清空明文默认值，绝不泄露或误提明文
    row.default_value = ''
  } else {
    row.secretInput = ''
    row.clearSecret = false
  }
}

async function onSaveEnvironment() {
  if (!projectRef.value) return
  const slug = form.slug.trim()
  const name = form.name.trim()
  if (!slug) {
    ElMessage.warning(t('teamConsole.env.validationSlugRequired'))
    return
  }
  if (!name) {
    ElMessage.warning(t('teamConsole.env.validationNameRequired'))
    return
  }

  const seenKeys = new Set<string>()
  const variables: EnvVariableItem[] = []
  const secretValues: Record<string, string> = {}
  const clearSecretKeys: string[] = []

  for (const row of form.variables) {
    const key = row.key.trim()
    if (!key) {
      ElMessage.warning(t('teamConsole.env.validationVarKeyRequired'))
      return
    }
    if (seenKeys.has(key)) {
      ElMessage.warning(t('teamConsole.env.validationVarKeyDup', { key }))
      return
    }
    seenKeys.add(key)

    variables.push({
      key,
      default_value: row.is_secret ? null : row.default_value,
      is_secret: row.is_secret,
      description: row.description.trim(),
    })

    if (row.is_secret) {
      if (row.clearSecret) {
        clearSecretKeys.push(key)
      } else if (row.secretInput !== '') {
        secretValues[key] = row.secretInput
      }
    }
  }

  saving.value = true
  try {
    if (editingId.value) {
      await patchEnvironment(
        projectRef.value,
        editingId.value,
        {
          slug,
          name,
          scope: form.scope,
          is_default: form.is_default,
          variables,
          secret_values: Object.keys(secretValues).length > 0 ? secretValues : undefined,
          clear_secret_keys: clearSecretKeys.length > 0 ? clearSecretKeys : undefined,
        },
        { silent: true },
      )
    } else {
      await createEnvironment(
        projectRef.value,
        {
          slug,
          name,
          scope: form.scope,
          is_default: form.is_default,
          variables,
          secret_values: Object.keys(secretValues).length > 0 ? secretValues : undefined,
        },
        { silent: true },
      )
    }
    ElMessage.success(t('teamConsole.env.saved'))
    dialogVisible.value = false
    await loadEnvironments()
    if (syncVisible.value) {
      await fetchSyncPreview()
    }
  } catch (e) {
    ElMessage.error(userFacingErrorText(e))
  } finally {
    saving.value = false
  }
}

async function onDeleteEnvironment(row: EnvironmentDto) {
  if (!projectRef.value) return
  const ok = await confirmAction(
    t('teamConsole.env.confirmDelete', { name: row.name, slug: row.slug }),
  )
  if (!ok) return
  try {
    await deleteEnvironment(projectRef.value, row.id, { silent: true })
    ElMessage.success(t('teamConsole.env.deleted'))
    await loadEnvironments()
    if (syncVisible.value) {
      await fetchSyncPreview()
    }
  } catch (e) {
    ElMessage.error(userFacingErrorText(e))
  }
}

watch(
  projectRef,
  (val) => {
    if (!val) return
    void loadEnvironments()
    if (syncVisible.value) void fetchSyncPreview()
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
  justify-content: space-between;
  gap: 12px;
  flex-wrap: wrap;
}

.tc-table-wrap {
  overflow-x: auto;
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

.tc-section {
  border-top: 1px solid var(--mp-color-border);
  padding-top: 16px;
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.tc-section-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  flex-wrap: wrap;
}

.tc-section-head h2 {
  margin: 0;
  font-size: 14px;
  font-weight: 600;
  color: var(--mp-color-text-primary);
}

.tc-sync-controls {
  display: flex;
  align-items: center;
  gap: 12px;
}

.tc-sync-body {
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.tc-stat-grid {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(140px, 1fr));
  gap: 10px;
}

.tc-stat-card {
  border: 1px solid var(--mp-color-border);
  border-radius: var(--mp-radius-md);
  padding: 10px 12px;
  background: var(--mp-color-bg-page);
}

.tc-stat-label {
  font-size: 12px;
  color: var(--mp-color-text-secondary);
}

.tc-stat-value {
  margin-top: 4px;
  font-size: 18px;
  font-weight: 600;
  color: var(--mp-color-text-primary);
}

.tc-form-grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 8px 16px;
}

.tc-inline-hint {
  margin-left: 10px;
  font-size: 12px;
  color: var(--mp-color-text-secondary);
}

.tc-vars-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  margin: 8px 0;
}

.tc-vars-header h2 {
  margin: 0;
  font-size: 13px;
  font-weight: 600;
  color: var(--mp-color-text-primary);
}

.tc-secret-cell {
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.tc-alert {
  margin-bottom: 4px;
}
</style>
