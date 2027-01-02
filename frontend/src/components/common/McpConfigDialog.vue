<template>
  <el-dialog
    :model-value="modelValue"
    :title="t('common.mcpConfig.title')"
    width="640px"
    append-to-body
    destroy-on-close
    @update:model-value="emit('update:modelValue', $event)"
  >
    <div class="mcp-cfg-meta">
      <div class="mcp-cfg-field">
        <span class="mcp-cfg-label">{{ t('common.mcpConfig.endpointLabel') }}</span>
        <code class="mcp-cfg-code">{{ mcpEndpoint }}</code>
      </div>
      <div class="mcp-cfg-field">
        <span class="mcp-cfg-label">{{ t('common.mcpConfig.profileLabel') }}</span>
        <el-select v-model="selectedProfile" size="small" style="width: 260px">
          <el-option :label="t('common.mcpConfig.profileAssistant')" value="assistant-core" />
          <el-option :label="t('common.mcpConfig.profileReadonly')" value="readonly" />
          <el-option :label="t('common.mcpConfig.profileFull')" value="full" />
        </el-select>
      </div>
    </div>

    <el-alert
      :type="isPlaintextToken ? 'warning' : 'info'"
      :closable="false"
      show-icon
      class="mcp-cfg-alert"
      :title="isPlaintextToken ? t('common.mcpConfig.oneTimeHint') : t('common.mcpConfig.placeholderHint', { placeholder: '<YOUR_TOKEN>' })"
    />
    <p class="mcp-cfg-scope">
      {{
        tokenKind === 'smp'
          ? t('common.mcpConfig.smpHint', { project: projectCode || '-' })
          : t('common.mcpConfig.smuHint')
      }}
    </p>

    <el-tabs v-model="activeClient" size="small">
      <el-tab-pane label="Cursor" name="cursor" />
      <el-tab-pane label="Claude Code" name="claude" />
      <el-tab-pane label="Codex" name="codex" />
      <el-tab-pane label="Antigravity" name="antigravity" />
    </el-tabs>

    <pre class="mcp-cfg-pre"><code>{{ renderedSnippet }}</code></pre>

    <template #footer>
      <el-button size="small" @click="emit('update:modelValue', false)">
        {{ t('common.action.close') }}
      </el-button>
      <el-button size="small" type="primary" :icon="CopyDocument" @click="onCopy">
        {{ t('common.mcpConfig.copyBtn') }}
      </el-button>
    </template>
  </el-dialog>
</template>

<script setup lang="ts">
import { computed, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { ElMessage } from 'element-plus'

import { CopyDocument } from '@/components/icons'
import { copyToClipboard } from '@/utils/clipboard'

type ClientTab = 'cursor' | 'claude' | 'codex' | 'antigravity'
type ProfileValue = 'assistant-core' | 'readonly' | 'full'

const props = withDefaults(
  defineProps<{
    modelValue: boolean
    tokenKind: 'smu' | 'smp'
    /** Pass plaintext ONLY from one-time token creation dialogs; existing rows MUST omit it. */
    tokenValue?: string
    projectCode?: string
  }>(),
  {
    tokenValue: '',
    projectCode: '',
  },
)

const emit = defineEmits<{
  (e: 'update:modelValue', value: boolean): void
}>()

const { t } = useI18n()
const activeClient = ref<ClientTab>('cursor')
const selectedProfile = ref<ProfileValue>('assistant-core')

const isPlaintextToken = computed(() => Boolean(props.tokenValue && props.tokenValue.trim().length > 0))
const effectiveToken = computed(() => (isPlaintextToken.value ? props.tokenValue.trim() : '<YOUR_TOKEN>'))

const mcpEndpoint = computed(() => {
  const origin = typeof window !== 'undefined' && window.location?.origin
    ? window.location.origin
    : 'https://your-simmock-server.example.com'
  return `${origin}/mcp`
})

const renderedSnippet = computed(() => {
  const url = mcpEndpoint.value
  const token = effectiveToken.value
  const profile = selectedProfile.value
  const serverName = props.tokenKind === 'smp' && props.projectCode
    ? `simmock-${props.projectCode}`
    : 'simmock-server'

  if (activeClient.value === 'cursor') {
    return JSON.stringify(
      {
        mcpServers: {
          [serverName]: {
            url,
            headers: {
              Authorization: `Bearer ${token}`,
              'X-SimMock-MCP-Domains': profile,
            },
          },
        },
      },
      null,
      2,
    )
  }

  if (activeClient.value === 'claude') {
    return [
      `# Option A: CLI command`,
      `claude mcp add --transport http ${serverName} "${url}" \\`,
      `  --header "Authorization: Bearer ${token}" \\`,
      `  --header "X-SimMock-MCP-Domains: ${profile}"`,
      ``,
      `# Option B: .mcp.json`,
      JSON.stringify(
        {
          mcpServers: {
            [serverName]: {
              type: 'http',
              url,
              headers: {
                Authorization: `Bearer ${token}`,
                'X-SimMock-MCP-Domains': profile,
              },
            },
          },
        },
        null,
        2,
      ),
    ].join('\n')
  }

  if (activeClient.value === 'codex') {
    return [
      `# ~/.codex/config.toml`,
      `[mcp_servers.${serverName.replace(/[^a-zA-Z0-9_]/g, '_')}]`,
      `url = "${url}"`,
      `http_headers = { "Authorization" = "Bearer ${token}", "X-SimMock-MCP-Domains" = "${profile}" }`,
    ].join('\n')
  }

  return JSON.stringify(
    {
      mcpServers: {
        [serverName]: {
          serverUrl: url,
          headers: {
            Authorization: `Bearer ${token}`,
            'X-SimMock-MCP-Domains': profile,
          },
        },
      },
    },
    null,
    2,
  )
})

async function onCopy() {
  try {
    await copyToClipboard(renderedSnippet.value)
    ElMessage.success(t('common.mcpConfig.copied'))
  } catch {
    ElMessage.error(t('common.copy.failed'))
  }
}
</script>

<style scoped>
.mcp-cfg-meta {
  display: flex;
  flex-direction: column;
  gap: 8px;
  margin-bottom: 12px;
}
.mcp-cfg-field {
  display: flex;
  align-items: center;
  gap: 10px;
}
.mcp-cfg-label {
  font-size: 12px;
  color: var(--el-text-color-secondary);
  min-width: 96px;
}
.mcp-cfg-code {
  font-size: 12px;
  padding: 2px 6px;
  border-radius: 4px;
  background: var(--el-fill-color-light);
}
.mcp-cfg-alert {
  margin-bottom: 8px;
}
.mcp-cfg-scope {
  margin: 0 0 10px;
  font-size: 12px;
  color: var(--el-text-color-secondary);
}
.mcp-cfg-pre {
  margin: 0;
  padding: 12px;
  border-radius: 6px;
  border: 1px solid var(--el-border-color-lighter);
  background: var(--el-fill-color-light);
  color: var(--el-text-color-primary);
  font-family: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
  font-size: 12px;
  line-height: 1.5;
  overflow: auto;
  max-height: 300px;
  white-space: pre;
}
</style>
