<template>
  <div class="desktop-auth-page">
    <main class="desktop-auth-card" role="main" :aria-label="t('auth.desktopAuth.pageTitle')">
      <header class="da-head">
        <div class="da-brand-row">
          <BrandMark class="da-logo" />
          <span class="da-brand-name">{{ t('auth.desktopAuth.appName') }}</span>
        </div>
        <h1 class="da-title">{{ t('auth.desktopAuth.pageTitle') }}</h1>
        <p class="da-subtitle">{{ t('auth.desktopAuth.subtitle') }}</p>
      </header>

      <section v-if="cancelled" class="da-state-box">
        <el-alert
          type="info"
          :closable="false"
          show-icon
          :title="t('auth.desktopAuth.cancelledTitle')"
          :description="t('auth.desktopAuth.cancelledDesc')"
        />
        <div class="da-actions">
          <el-button type="primary" @click="goProjects">
            {{ t('auth.desktopAuth.backToProjects') }}
          </el-button>
        </div>
      </section>

      <section v-else class="da-body">
        <el-alert
          v-if="!redirectCheck.valid"
          type="error"
          :closable="false"
          show-icon
          class="da-alert"
          :title="t('auth.desktopAuth.invalidRedirectTitle')"
          :description="t('auth.desktopAuth.invalidRedirectDesc')"
        />
        <el-alert
          v-else-if="!pkceParamsValid"
          type="error"
          :closable="false"
          show-icon
          class="da-alert"
          :title="t('auth.desktopAuth.invalidParamsTitle')"
          :description="t('auth.desktopAuth.invalidParamsDesc')"
        />

        <div class="da-meta">
          <div class="da-meta-row">
            <span class="da-meta-label">{{ t('auth.desktopAuth.appLabel') }}</span>
            <span class="da-meta-value da-strong">{{ t('auth.desktopAuth.appName') }}</span>
          </div>
          <div class="da-meta-row">
            <span class="da-meta-label">{{ t('auth.desktopAuth.accountLabel') }}</span>
            <span class="da-meta-value">{{ displayUsername }}</span>
          </div>
          <div class="da-meta-row">
            <span class="da-meta-label">{{ t('auth.desktopAuth.redirectLabel') }}</span>
            <code class="da-meta-code">{{ redirectUri || '-' }}</code>
          </div>
        </div>

        <el-form label-position="top" class="da-form" @submit.prevent="onConfirm">
          <el-form-item :label="t('auth.desktopAuth.tokenNameLabel')">
            <el-input
              v-model="tokenName"
              maxlength="120"
              :placeholder="t('auth.desktopAuth.tokenNamePlaceholder')"
              :disabled="!canConfirm || submitting"
            />
          </el-form-item>

          <el-form-item :label="t('auth.desktopAuth.ttlLabel')">
            <el-select v-model="ttlDays" class="da-ttl-select" :disabled="!canConfirm || submitting">
              <el-option
                v-for="days in DESKTOP_TOKEN_TTL_OPTIONS"
                :key="days"
                :label="t('auth.desktopAuth.ttlOption', { days })"
                :value="days"
              />
            </el-select>
          </el-form-item>
        </el-form>

        <el-alert
          type="warning"
          :closable="false"
          show-icon
          class="da-alert"
          :title="t('auth.desktopAuth.privilegeTitle')"
          :description="t('auth.desktopAuth.privilegeDesc')"
        />

        <p class="da-notice">{{ t('auth.desktopAuth.scopeNotice') }}</p>

        <div class="da-actions">
          <el-button :disabled="submitting" @click="onCancel">
            {{ t('auth.desktopAuth.cancelBtn') }}
          </el-button>
          <el-button
            type="primary"
            :loading="submitting"
            :disabled="!canConfirm"
            @click="onConfirm"
          >
            {{ t('auth.desktopAuth.confirmBtn') }}
          </el-button>
        </div>
      </section>
    </main>
  </div>
</template>

<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { useI18n } from 'vue-i18n'
import { ElMessage } from 'element-plus'

import { BrandMark } from '@/components/icons'
import { desktopAuthorize } from '@/api/auth'
import { useAuthStore } from '@/stores/auth'
import { specificErrorText } from '@/utils/errorText'
import {
  DEFAULT_DESKTOP_TOKEN_NAME,
  DEFAULT_DESKTOP_TOKEN_TTL_DAYS,
  DESKTOP_TOKEN_TTL_OPTIONS,
  isValidDesktopAuthState,
  isValidPkceChallenge,
  validateDesktopRedirectUri,
} from '@/utils/desktopAuth'

const route = useRoute()
const router = useRouter()
const authStore = useAuthStore()
const { t } = useI18n()

function firstQuery(raw: unknown): string {
  const val = Array.isArray(raw) ? raw[0] : raw
  return typeof val === 'string' ? val : ''
}

const redirectUri = computed(() => firstQuery(route.query.redirect_uri))
const codeChallenge = computed(() => firstQuery(route.query.code_challenge))
const codeChallengeMethod = computed(() => firstQuery(route.query.code_challenge_method) || 'S256')
const authState = computed(() => firstQuery(route.query.state))

const redirectCheck = computed(() => validateDesktopRedirectUri(redirectUri.value))
const pkceParamsValid = computed(
  () =>
    codeChallengeMethod.value === 'S256'
    && isValidPkceChallenge(codeChallenge.value)
    && isValidDesktopAuthState(authState.value),
)
const canConfirm = computed(() => redirectCheck.value.valid && pkceParamsValid.value && !submitting.value)

const tokenName = ref(firstQuery(route.query.token_name).trim() || DEFAULT_DESKTOP_TOKEN_NAME)
const ttlDays = ref<number>(DEFAULT_DESKTOP_TOKEN_TTL_DAYS)
const submitting = ref(false)
const cancelled = ref(false)

const displayUsername = computed(() => authStore.user?.username || '-')

onMounted(() => {
  if (!authStore.user && authStore.token) {
    void authStore.fetchUser()
  }
})

async function onConfirm() {
  if (!canConfirm.value) return
  submitting.value = true
  try {
    const trimmedName = tokenName.value.trim() || DEFAULT_DESKTOP_TOKEN_NAME
    const res = await desktopAuthorize({
      redirect_uri: redirectUri.value,
      code_challenge: codeChallenge.value,
      code_challenge_method: 'S256',
      state: authState.value,
      token_name: trimmedName,
      expires_in_days: ttlDays.value,
    })
    window.location.assign(res.data.redirect_url)
  } catch (err: any) {
    const msg = specificErrorText(err) || t('auth.desktopAuth.authorizeFailed')
    ElMessage.error(msg)
  } finally {
    submitting.value = false
  }
}

function onCancel() {
  cancelled.value = true
}

function goProjects() {
  void router.replace({ name: 'projects' })
}
</script>

<style scoped>
.desktop-auth-page {
  min-height: 100vh;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 24px;
  background: var(--el-bg-color-page);
}
.desktop-auth-card {
  width: min(480px, 100%);
  padding: 28px;
  border-radius: 12px;
  border: 1px solid var(--el-border-color-lighter);
  background: var(--el-bg-color);
  box-shadow: 0 12px 32px rgba(15, 23, 42, 0.08);
}
.da-head {
  margin-bottom: 20px;
}
.da-brand-row {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-bottom: 12px;
}
.da-logo {
  width: 24px;
  height: 24px;
}
.da-brand-name {
  font-size: 16px;
  font-weight: 700;
  color: var(--el-text-color-primary);
}
.da-title {
  margin: 0 0 6px;
  font-size: 20px;
  font-weight: 600;
  color: var(--el-text-color-primary);
}
.da-subtitle {
  margin: 0;
  font-size: 13px;
  color: var(--el-text-color-secondary);
}
.da-alert {
  margin-bottom: 16px;
}
.da-meta {
  border: 1px solid var(--el-border-color-lighter);
  border-radius: 8px;
  padding: 12px 14px;
  margin-bottom: 18px;
  display: flex;
  flex-direction: column;
  gap: 10px;
}
.da-meta-row {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 12px;
  font-size: 13px;
}
.da-meta-label {
  color: var(--el-text-color-secondary);
  flex: none;
}
.da-meta-value {
  color: var(--el-text-color-primary);
  text-align: right;
  word-break: break-all;
}
.da-strong {
  font-weight: 600;
}
.da-meta-code {
  font-size: 12px;
  color: var(--el-text-color-primary);
  background: var(--el-fill-color-light);
  padding: 2px 6px;
  border-radius: 4px;
  word-break: break-all;
  text-align: right;
}
.da-ttl-select {
  width: 100%;
}
.da-notice {
  margin: 4px 0 20px;
  font-size: 12px;
  line-height: 1.5;
  color: var(--el-text-color-secondary);
}
.da-actions {
  display: flex;
  justify-content: flex-end;
  gap: 10px;
  margin-top: 16px;
}
</style>
