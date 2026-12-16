<template>
  <span
    v-if="proto === 'http'"
    :class="['pb-tag', sizeClass, methodClass]"
    :title="title"
  >{{ badgeText }}</span>
  <span
    v-else
    :class="['pb-tag', 'proto-tag', `proto-${proto}`, sizeClass]"
    :title="title"
  >{{ badgeText }}</span>
</template>

<script setup lang="ts">
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'
import type { ApiProtocol } from '@/api/apis'
import { normalizeProtocol, protocolBadgeText } from '@/utils/protocolMeta'

const { t } = useI18n()

const props = withDefaults(defineProps<{
  protocol?: string | null
  method?: string | null
  size?: 'sm' | 'md'
  path?: string | null
}>(), {
  protocol: 'http',
  method: 'GET',
  size: 'sm',
  path: '',
})

const HTTP_METHOD_KEYS = new Set(['get', 'post', 'put', 'delete', 'patch', 'head', 'options'])

const proto = computed<ApiProtocol>(() => normalizeProtocol(props.protocol))
const badgeText = computed(() => protocolBadgeText(proto.value, props.method || 'GET'))
const sizeClass = computed(() => (props.size === 'md' ? 'pb-md' : 'pb-sm'))
/** Unknown methods fall back to the patch token instead of losing a background. */
const methodClass = computed(() => {
  const m = (props.method || 'GET').toLowerCase()
  return `pb-method-${HTTP_METHOD_KEYS.has(m) ? m : 'patch'}`
})

const protoLabel = computed(() => {
  switch (proto.value) {
    case 'graphql': return t('protocol.nameGraphql')
    case 'sse': return t('protocol.nameSse')
    case 'websocket': return t('protocol.nameWebsocket')
    case 'grpc': return t('protocol.nameGrpc')
    default: return t('protocol.nameHttp')
  }
})

const title = computed(() => t('protocol.badgeTip', {
  protocol: protoLabel.value,
  method: (props.method || 'GET').toUpperCase(),
  path: props.path || '',
}))
</script>

<style scoped>
.pb-tag {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  color: #ffffff;
  flex-shrink: 0;
  line-height: 1.4;
  white-space: nowrap;
}
.pb-sm {
  font-size: 11px;
  padding: 1px 5px;
  border-radius: 3px;
  font-weight: 700;
  letter-spacing: 0.4px;
}
.pb-md {
  font-size: 11px;
  padding: 2px 7px;
  border-radius: 4px;
  font-weight: 700;
  letter-spacing: 0.4px;
}
.pb-method-get { background: var(--mp-chip-get-solid); }
.pb-method-post { background: var(--mp-chip-post-solid); }
.pb-method-put { background: var(--mp-chip-put-solid); }
.pb-method-delete { background: var(--mp-chip-delete-solid); }
.pb-method-patch { background: var(--mp-chip-patch-solid); }
.pb-method-head { background: var(--mp-chip-head-solid); }
.pb-method-options { background: var(--mp-chip-head-solid); }
</style>
