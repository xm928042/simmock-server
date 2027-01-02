<template>
  <div class="dt-root">
    <!-- Personal Space Sync Summary -->
    <el-card class="ss-card dt-card" shadow="never">
      <div class="dt-head">
        <div>
          <h2 class="dt-title">{{ t('preferences.personalSync.title') }}</h2>
          <p class="dt-desc">{{ t('preferences.personalSync.desc') }}</p>
        </div>
        <el-button size="small" :loading="syncLoading" @click="loadSyncSummary">
          {{ t('preferences.personalSync.refreshBtn') }}
        </el-button>
      </div>

      <div class="dt-stats-grid" v-loading="syncLoading">
        <div class="dt-stat-cell">
          <div class="dt-stat-label">{{ t('preferences.personalSync.requests') }}</div>
          <div class="dt-stat-val">{{ syncSummary.requestsCount }}</div>
        </div>
        <div class="dt-stat-cell">
          <div class="dt-stat-label">{{ t('preferences.personalSync.environments') }}</div>
          <div class="dt-stat-val">{{ syncSummary.environmentsCount }}</div>
        </div>
        <div class="dt-stat-cell">
          <div class="dt-stat-label">{{ t('preferences.personalSync.bankSets') }}</div>
          <div class="dt-stat-val">{{ syncSummary.bankSetsCount }}</div>
        </div>
        <div class="dt-stat-cell">
          <div class="dt-stat-label">{{ t('preferences.personalSync.updatedAt') }}</div>
          <div class="dt-stat-val dt-stat-time" :title="syncSummary.updatedAt ? utcTitle(syncSummary.updatedAt) : undefined">
            {{ syncSummary.updatedAt ? formatTime(syncSummary.updatedAt) : t('preferences.personalSync.neverSynced') }}
          </div>
        </div>
      </div>
    </el-card>

    <!-- Desktop Connection & Access Tokens (smu_) -->
    <el-card class="ss-card dt-card" shadow="never">
      <div class="dt-head">
        <div>
          <h2 class="dt-title">{{ t('preferences.tokens.title') }}</h2>
          <p class="dt-desc">{{ t('preferences.tokens.desc') }}</p>
        </div>
        <div class="dt-head-actions">
          <el-button size="small" @click="openMcpConfig('')">
            {{ t('preferences.tokens.mcpConfigBtn') }}
          </el-button>
          <el-button size="small" type="primary" :icon="Plus" @click="openCreateDialog">
            {{ t('preferences.tokens.createBtn') }}
          </el-button>
        </div>
      </div>

      <el-table :data="tokens" size="small" border v-loading="tokensLoading">
        <el-table-column prop="name" :label="t('preferences.tokens.colName')" min-width="140" />
        <el-table-column :label="t('preferences.tokens.colPrefix')" min-width="130">
          <template #default="{ row }">
            <code class="dt-prefix">{{ row.token_prefix }}</code>
          </template>
        </el-table-column>
        <el-table-column :label="t('preferences.tokens.colCreated')" min-width="150">
          <template #default="{ row }">
            <span :title="utcTitle(row.created_at)">{{ formatTime(row.created_at) }}</span>
          </template>
        </el-table-column>
        <el-table-column :label="t('preferences.tokens.colLastUsed')" min-width="150">
          <template #default="{ row }">
            <span v-if="row.last_used_at" :title="utcTitle(row.last_used_at)">{{ formatTime(row.last_used_at) }}</span>
            <span v-else class="dt-muted">{{ t('preferences.tokens.neverUsed') }}</span>
          </template>
        </el-table-column>
        <el-table-column :label="t('preferences.tokens.colExpires')" min-width="150">
          <template #default="{ row }">
            <span v-if="row.expires_at" :title="utcTitle(row.expires_at)">{{ formatTime(row.expires_at) }}</span>
            <span v-else class="dt-muted">{{ t('preferences.tokens.neverExpires') }}</span>
          </template>
        </el-table-column>
        <el-table-column :label="t('preferences.tokens.colStatus')" width="100" align="center">
          <template #default="{ row }">
            <el-tag size="small" :type="statusTagType(row.status)">
              {{ statusLabel(row.status) }}
            </el-tag>
          </template>
        </el-table-column>
        <el-table-column :label="t('preferences.tokens.colActions')" width="180" align="center" fixed="right">
          <template #default="{ row }">
            <template v-if="row.status === 'active'">
              <el-button size="small" link type="primary" @click="openMcpConfig('')">
                {{ t('preferences.tokens.mcpConfigBtn') }}
              </el-button>
              <el-button
                size="small"
                link
                type="danger"
                :loading="revokingId === row.id"
                @click="onRevoke(row)"
              >
                {{ t('preferences.tokens.revokeBtn') }}
              </el-button>
            </template>
            <span v-else class="dt-muted">-</span>
          </template>
        </el-table-column>
        <template #empty>
          <span class="dt-muted">{{ t('preferences.tokens.empty') }}</span>
        </template>
      </el-table>
    </el-card>

    <!-- Create Token Dialog -->
    <el-dialog
      v-model="createOpen"
      :title="t('preferences.tokens.createDlgTitle')"
      width="420px"
      append-to-body
      destroy-on-close
      :close-on-click-modal="false"
    >
      <el-form label-position="top" size="small" @submit.prevent="onCreateToken">
        <el-form-item :label="t('preferences.tokens.nameLabel')" required>
          <el-input
            v-model="createName"
            maxlength="120"
            :placeholder="t('preferences.tokens.namePlaceholder')"
          />
        </el-form-item>
        <el-form-item :label="t('preferences.tokens.ttlLabel')">
          <el-select v-model="createTtlDays" style="width: 100%">
            <el-option
              v-for="days in DESKTOP_TOKEN_TTL_OPTIONS"
              :key="days"
              :label="t('preferences.tokens.ttlOption', { days })"
              :value="days"
            />
          </el-select>
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button size="small" @click="createOpen = false">{{ t('common.action.cancel') }}</el-button>
        <el-button size="small" type="primary" :loading="creating" @click="onCreateToken">
          {{ t('preferences.tokens.createSubmit') }}
        </el-button>
      </template>
    </el-dialog>

    <!-- One-time Plaintext Token Copy Dialog (never persisted anywhere) -->
    <el-dialog
      v-model="createdOpen"
      :title="t('preferences.tokens.createdDlgTitle')"
      width="480px"
      append-to-body
      destroy-on-close
      :close-on-click-modal="false"
      @closed="onCreatedDialogClosed"
    >
      <el-alert
        type="warning"
        :closable="false"
        show-icon
        :title="t('preferences.tokens.createdWarn')"
        class="dt-warn"
      />
      <div class="dt-copy-row">
        <el-input :model-value="createdTokenPlaintext" readonly size="small" class="dt-token-input" />
        <el-button size="small" type="primary" @click="onCopyCreated">
          {{ t('preferences.tokens.copyBtn') }}
        </el-button>
      </div>
      <template #footer>
        <el-button size="small" @click="openMcpConfig(createdTokenPlaintext)">
          {{ t('preferences.tokens.mcpConfigBtn') }}
        </el-button>
        <el-button size="small" type="primary" @click="createdOpen = false">
          {{ t('preferences.tokens.closeBtn') }}
        </el-button>
      </template>
    </el-dialog>

    <McpConfigDialog
      :model-value="mcpConfigOpen"
      token-kind="smu"
      :token-value="mcpConfigTokenValue"
      @update:model-value="onMcpConfigVisibilityChange"
    />
  </div>
</template>

<script setup lang="ts">
import { onMounted, reactive, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { ElMessage } from 'element-plus'

import { Plus } from '@/components/icons'
import McpConfigDialog from '@/components/common/McpConfigDialog.vue'
import {
  createUserToken,
  listUserTokens,
  revokeUserToken,
  type UserTokenMetadata,
} from '@/api/auth'
import { getPersonalSync } from '@/api/personalSync'
import { copyToClipboard } from '@/utils/clipboard'
import { confirmAction } from '@/utils/confirm'
import { formatTime, utcTitle } from '@/utils/datetime'
import {
  DEFAULT_DESKTOP_TOKEN_NAME,
  DEFAULT_DESKTOP_TOKEN_TTL_DAYS,
  DESKTOP_TOKEN_TTL_OPTIONS,
} from '@/utils/desktopAuth'

const { t } = useI18n()

const tokens = ref<UserTokenMetadata[]>([])
const tokensLoading = ref(false)
const revokingId = ref<string | null>(null)

const createOpen = ref(false)
const createName = ref(DEFAULT_DESKTOP_TOKEN_NAME)
const createTtlDays = ref<number>(DEFAULT_DESKTOP_TOKEN_TTL_DAYS)
const creating = ref(false)

const createdOpen = ref(false)
const createdTokenPlaintext = ref('')
const mcpConfigOpen = ref(false)
const mcpConfigTokenValue = ref('')

function openMcpConfig(plaintext: string) {
  mcpConfigTokenValue.value = plaintext
  mcpConfigOpen.value = true
}

function onMcpConfigVisibilityChange(open: boolean) {
  mcpConfigOpen.value = open
  if (!open) {
    mcpConfigTokenValue.value = ''
  }
}

const syncLoading = ref(false)
const syncSummary = reactive({
  requestsCount: 0,
  environmentsCount: 0,
  bankSetsCount: 0,
  updatedAt: '',
})

async function loadTokens() {
  tokensLoading.value = true
  try {
    const res = await listUserTokens()
    tokens.value = res.data?.items ?? []
  } catch {
    /* axios interceptor reports error */
  } finally {
    tokensLoading.value = false
  }
}

async function loadSyncSummary() {
  syncLoading.value = true
  try {
    const res = await getPersonalSync()
    const space = res.data?.space
    syncSummary.requestsCount = Array.isArray(space?.requests) ? space.requests.length : 0
    syncSummary.environmentsCount = Array.isArray(space?.environments) ? space.environments.length : 0
    syncSummary.bankSetsCount = Array.isArray(space?.bank?.sets) ? space.bank.sets.length : 0
    syncSummary.updatedAt = typeof space?.updated_at === 'string' ? space.updated_at : ''
  } catch {
    /* axios interceptor reports error */
  } finally {
    syncLoading.value = false
  }
}

function statusTagType(status: UserTokenMetadata['status']): 'success' | 'warning' | 'info' {
  if (status === 'active') return 'success'
  if (status === 'expired') return 'warning'
  return 'info'
}

function statusLabel(status: UserTokenMetadata['status']): string {
  if (status === 'active') return t('preferences.tokens.statusActive')
  if (status === 'expired') return t('preferences.tokens.statusExpired')
  return t('preferences.tokens.statusRevoked')
}

function onCreatedDialogClosed() {
  createdTokenPlaintext.value = ''
  if (!mcpConfigOpen.value) {
    mcpConfigTokenValue.value = ''
  }
}

function openCreateDialog() {
  createName.value = DEFAULT_DESKTOP_TOKEN_NAME
  createTtlDays.value = DEFAULT_DESKTOP_TOKEN_TTL_DAYS
  createOpen.value = true
}

async function onCreateToken() {
  const trimmed = createName.value.trim()
  if (!trimmed) {
    ElMessage.warning(t('preferences.tokens.nameRequired'))
    return
  }
  creating.value = true
  try {
    const res = await createUserToken({
      name: trimmed,
      expires_in_days: createTtlDays.value,
    })
    createOpen.value = false
    createdTokenPlaintext.value = res.data.token
    createdOpen.value = true
    await loadTokens()
  } catch {
    /* axios interceptor reports error */
  } finally {
    creating.value = false
  }
}

async function onCopyCreated() {
  if (!createdTokenPlaintext.value) return
  try {
    await copyToClipboard(createdTokenPlaintext.value)
    ElMessage.success(t('preferences.tokens.copied'))
  } catch {
    /* ignore */
  }
}

async function onRevoke(row: UserTokenMetadata) {
  const ok = await confirmAction(
    t('preferences.tokens.revokeConfirm', { name: row.name }),
    t('preferences.tokens.revokeTitle'),
  )
  if (!ok) return
  revokingId.value = row.id
  try {
    await revokeUserToken(row.id)
    ElMessage.success(t('preferences.tokens.revoked'))
    await loadTokens()
  } catch {
    /* axios interceptor reports error */
  } finally {
    revokingId.value = null
  }
}

onMounted(() => {
  void loadTokens()
  void loadSyncSummary()
})
</script>

<style scoped>
.dt-root {
  display: flex;
  flex-direction: column;
  gap: 16px;
}
.dt-head {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 16px;
  margin-bottom: 14px;
}
.dt-head-actions {
  display: flex;
  align-items: center;
  gap: 8px;
}
.dt-title {
  margin: 0 0 4px;
  font-size: 14px;
  font-weight: 600;
  color: var(--el-text-color-primary);
}
.dt-desc {
  margin: 0;
  font-size: 12px;
  color: var(--el-text-color-secondary);
}
.dt-stats-grid {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(150px, 1fr));
  gap: 12px;
}
.dt-stat-cell {
  border: 1px solid var(--el-border-color-lighter);
  border-radius: 8px;
  padding: 12px 14px;
  background: var(--el-fill-color-blank);
}
.dt-stat-label {
  font-size: 12px;
  color: var(--el-text-color-secondary);
  margin-bottom: 6px;
}
.dt-stat-val {
  font-size: 20px;
  font-weight: 600;
  color: var(--el-text-color-primary);
}
.dt-stat-time {
  font-size: 13px;
  font-weight: 500;
}
.dt-prefix {
  font-size: 12px;
  background: var(--el-fill-color-light);
  padding: 2px 6px;
  border-radius: 4px;
}
.dt-muted {
  color: var(--el-text-color-secondary);
  font-size: 12px;
}
.dt-warn {
  margin-bottom: 12px;
}
.dt-copy-row {
  display: flex;
  gap: 8px;
  align-items: center;
}
.dt-token-input {
  flex: 1;
}
</style>
