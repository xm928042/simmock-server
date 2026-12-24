<template>
  <Teleport to="body">
    <div
      v-if="items.length > 0"
      ref="popupRef"
      class="var-suggest-popup"
      :class="`is-tone-${tone || 'auto'}`"
      role="listbox"
      :style="{
        left: `${pos.left}px`,
        top: `${pos.top}px`,
        width: `${pos.width}px`,
      }"
    >
      <div ref="listRef" class="var-suggest-list" @mouseleave="onListLeave">
        <div
          v-for="(item, idx) in items"
          :key="item.id"
          role="option"
          tabindex="-1"
          :aria-selected="idx === activeIndex"
          class="var-suggest-option"
          :class="{ 'is-active': idx === activeIndex }"
          @mouseenter="onRowEnter(idx)"
          @mousedown.prevent="emit('pick', idx)"
        >
          <span class="var-suggest-main">
            <span class="var-suggest-badge" :class="`is-${item.kind}`">
              {{ badgeLabel(item.kind) }}
            </span>
            <span class="var-suggest-label">{{ item.signature || item.label }}</span>
            <el-icon v-if="item.isSecret" :size="11" class="var-suggest-lock" aria-hidden="true">
              <Lock />
            </el-icon>
          </span>
          <span class="var-suggest-aside">
            <span v-if="item.isSecret" class="var-suggest-detail">
              {{ t('varInput.secretMasked') }}
            </span>
            <span v-else-if="detailText(item)" class="var-suggest-detail">
              {{ detailText(item) }}
            </span>
            <button
              v-if="hasDetailContent(item)"
              type="button"
              class="var-suggest-info-btn"
              :class="{ 'is-pinned': detailPinned && idx === activeIndex }"
              :title="t('varInput.detailToggleTip')"
              :aria-label="t('varInput.detailToggleTip')"
              :aria-pressed="detailPinned && idx === activeIndex"
              tabindex="-1"
              @mousedown.stop.prevent="onTogglePin(idx)"
            >
              <el-icon :size="12" aria-hidden="true">
                <InfoFilled />
              </el-icon>
            </button>
          </span>
        </div>
      </div>
      <div class="var-suggest-footer">
        <span class="var-suggest-footer-hint">{{ t('varInput.kbdHint') }}</span>
        <button
          v-if="activeItem && hasDetailContent(activeItem)"
          type="button"
          class="var-suggest-footer-toggle"
          :class="{ 'is-pinned': detailPinned }"
          :title="t('varInput.detailToggleTip')"
          :aria-pressed="detailPinned"
          tabindex="-1"
          @mousedown.stop.prevent="onTogglePin(activeIndex)"
        >
          <el-icon :size="11" aria-hidden="true">
            <InfoFilled />
          </el-icon>
          <span>{{ t('varInput.detailToggle') }}</span>
        </button>
      </div>
    </div>

    <div
      v-if="detailItem"
      ref="detailCardRef"
      class="var-suggest-detail-card"
      :class="`is-tone-${tone || 'auto'}`"
      role="region"
      :aria-label="t('varInput.detailToggle')"
      :style="{
        left: `${detailPos.left}px`,
        top: `${detailPos.top}px`,
        width: `${detailPos.width}px`,
      }"
      @mouseenter="onCardEnter"
      @mouseleave="onCardLeave"
      @mousedown.prevent
    >
      <div class="var-suggest-card-head">
        <span class="var-suggest-badge" :class="`is-${detailItem.kind}`">
          {{ badgeLabel(detailItem.kind) }}
        </span>
        <span class="var-suggest-card-title">{{ detailItem.signature || detailItem.label }}</span>
        <span v-if="detailItem.returns && !detailItem.isSecret" class="var-suggest-card-returns">
          {{ t('varInput.detailReturns') }}: {{ detailItem.returns }}
        </span>
      </div>

      <div v-if="detailItem.isSecret" class="var-suggest-card-secret">
        <el-icon :size="12" class="var-suggest-lock" aria-hidden="true">
          <Lock />
        </el-icon>
        <span>{{ t('varInput.secretMasked') }}</span>
      </div>
      <template v-else>
        <div v-if="detailItem.correctedFromAlias" class="var-suggest-card-note">
          {{ t('varInput.aliasCorrected') }}
        </div>
        <div v-if="fullDescription(detailItem)" class="var-suggest-card-desc">
          {{ fullDescription(detailItem) }}
        </div>
        <div v-if="extraDocumentation(detailItem)" class="var-suggest-card-doc">
          {{ extraDocumentation(detailItem) }}
        </div>
        <div v-if="detailItem.example && detailItem.example.trim()" class="var-suggest-card-example">
          <span class="var-suggest-card-example-label">{{ t('varInput.detailExample') }}</span>
          <pre class="var-suggest-card-code"><code>{{ detailItem.example.trim() }}</code></pre>
        </div>
      </template>
    </div>
  </Teleport>
</template>

<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { InfoFilled, Lock } from '@/components/icons'
import {
  placeSuggestDetailCard,
  type VarSuggestionItem,
  type VarSuggestionKind,
} from '@/utils/varSuggest'

const props = defineProps<{
  items: VarSuggestionItem[]
  activeIndex: number
  pos: { left: number; top: number; width: number }
  tone?: 'auto' | 'dark' | 'light'
}>()

const emit = defineEmits<{
  (e: 'update:activeIndex', index: number): void
  (e: 'pick', index: number): void
}>()

const { t, te } = useI18n()
const popupRef = ref<HTMLElement | null>(null)
const listRef = ref<HTMLElement | null>(null)
const detailCardRef = ref<HTMLElement | null>(null)

const detailPinned = ref(false)
const hoveringList = ref(false)
const hoveringCard = ref(false)
const detailPos = ref({ left: 0, top: 0, width: 288 })
let hoverCloseTimer: ReturnType<typeof setTimeout> | null = null

const activeItem = computed<VarSuggestionItem | null>(() => props.items[props.activeIndex] ?? null)

function clearHoverTimer(): void {
  if (hoverCloseTimer) {
    clearTimeout(hoverCloseTimer)
    hoverCloseTimer = null
  }
}

function badgeLabel(kind: VarSuggestionKind): string {
  switch (kind) {
    case 'env':
      return t('varInput.badgeContext')
    case 'global':
      return t('varInput.badgeGlobal')
    case 'interface':
      return t('varInput.badgeInterface')
    case 'context':
      return t('varInput.badgeContext')
    case 'faker':
      return t('varInput.badgeFaker')
    case 'function':
      return t('varInput.badgeFunction')
    case 'preset':
      return t('varInput.badgePreset')
  }
}

function detailText(item: VarSuggestionItem): string {
  if (item.correctedFromAlias) return t('varInput.aliasCorrected')
  if (item.detail && item.detail.trim()) return item.detail
  if (item.detailKey) return t(item.detailKey)
  return ''
}

function fullDescription(item: VarSuggestionItem): string {
  if (item.isSecret) return t('varInput.secretMasked')
  if (item.detail && item.detail.trim()) return item.detail.trim()
  if (item.detailKey) return t(item.detailKey)
  return ''
}

function extraDocumentation(item: VarSuggestionItem): string {
  if (item.isSecret || !item.documentation?.trim()) return ''
  const raw = item.documentation.trim()
  const resolved = te(raw) ? t(raw) : raw
  if (!resolved) return ''
  const sig = item.signature || item.label
  if (resolved === sig || resolved === fullDescription(item)) return ''
  return resolved
}

function hasDetailContent(item: VarSuggestionItem): boolean {
  if (item.isSecret) return true
  if (fullDescription(item)) return true
  if (extraDocumentation(item)) return true
  if (item.example?.trim()) return true
  if (item.returns?.trim()) return true
  if (item.correctedFromAlias) return true
  if (item.signature && item.signature !== item.label) return true
  return (item.signature || item.label).length > 18
}

const detailItem = computed<VarSuggestionItem | null>(() => {
  if (!hoveringList.value && !hoveringCard.value && !detailPinned.value) return null
  const item = activeItem.value
  if (!item || !hasDetailContent(item)) return null
  return item
})

function updateDetailPos(): void {
  if (typeof window === 'undefined' || !detailItem.value) return
  const popupRect = popupRef.value?.getBoundingClientRect()
  const popup = popupRect
    ? {
        left: popupRect.left,
        top: popupRect.top,
        width: popupRect.width,
        height: popupRect.height,
      }
    : {
        left: props.pos.left,
        top: props.pos.top,
        width: props.pos.width,
        height: popupRef.value?.offsetHeight || 220,
      }
  const card = {
    width: 288,
    height: detailCardRef.value?.offsetHeight || 140,
  }
  const placed = placeSuggestDetailCard(popup, card, {
    width: window.innerWidth,
    height: window.innerHeight,
  })
  detailPos.value = { left: placed.left, top: placed.top, width: placed.width }
}

function onRowEnter(idx: number): void {
  clearHoverTimer()
  hoveringList.value = true
  emit('update:activeIndex', idx)
}

function onListLeave(): void {
  clearHoverTimer()
  hoverCloseTimer = setTimeout(() => {
    hoveringList.value = false
    hoverCloseTimer = null
  }, 150)
}

function onCardEnter(): void {
  clearHoverTimer()
  hoveringCard.value = true
}

function onCardLeave(): void {
  clearHoverTimer()
  hoverCloseTimer = setTimeout(() => {
    hoveringCard.value = false
    hoverCloseTimer = null
  }, 150)
}

function onTogglePin(idx: number): void {
  clearHoverTimer()
  if (idx !== props.activeIndex) {
    emit('update:activeIndex', idx)
    detailPinned.value = true
    return
  }
  detailPinned.value = !detailPinned.value
}

watch(
  () => props.items.length,
  (len) => {
    if (len === 0) {
      clearHoverTimer()
      hoveringList.value = false
      hoveringCard.value = false
      detailPinned.value = false
    }
  },
)

watch(
  [() => props.pos.left, () => props.pos.top, () => props.pos.width, () => detailItem.value?.id],
  () => {
    if (detailItem.value) void nextTick(updateDetailPos)
  },
  { immediate: true },
)

onBeforeUnmount(() => {
  clearHoverTimer()
})

function scrollActiveIntoView(): void {
  const container = listRef.value
  if (!container) return
  const el = container.querySelector('.is-active') as HTMLElement | null
  el?.scrollIntoView({ block: 'nearest' })
}

function getHeight(): number {
  return popupRef.value?.offsetHeight || 0
}

defineExpose({
  scrollActiveIntoView,
  getHeight,
})
</script>

<style scoped>
.var-suggest-popup {
  position: fixed;
  top: 0;
  left: 0;
  z-index: 3600;
  display: flex;
  flex-direction: column;
  min-width: 280px;
  max-width: calc(100vw - 16px);
  max-height: 268px;
  border: 1px solid var(--mp-suggest-border);
  border-radius: 8px;
  background: var(--mp-suggest-bg);
  box-shadow: var(--mp-suggest-shadow);
  overflow: hidden;
}

.var-suggest-popup.is-tone-light,
.var-suggest-detail-card.is-tone-light {
  border-color: var(--mp-color-border-strong);
  background: #ffffff;
  box-shadow: 0 10px 26px rgba(15, 23, 42, 0.14);
}

.var-suggest-list {
  flex: 1 1 auto;
  overflow-y: auto;
  padding: 4px;
  display: flex;
  flex-direction: column;
  gap: 1px;
}

.var-suggest-option {
  box-sizing: border-box;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  width: 100%;
  min-height: 28px;
  padding: 4px 8px;
  border: 0;
  border-radius: 6px;
  background: transparent;
  color: var(--mp-color-text-regular);
  font-family: var(--mp-font-sans);
  font-size: 12px;
  text-align: left;
  cursor: pointer;
  user-select: none;
}

.var-suggest-option:hover,
.var-suggest-option.is-active {
  background: var(--mp-suggest-hover-bg);
  color: var(--mp-color-text-primary);
}

.var-suggest-main {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
  flex: 0 1 auto;
}

.var-suggest-aside {
  display: inline-flex;
  align-items: center;
  justify-content: flex-end;
  gap: 4px;
  min-width: 0;
  flex: 1 1 auto;
}

.var-suggest-badge {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  height: 16px;
  padding: 0 5px;
  border-radius: 4px;
  font-size: 10px;
  font-weight: 600;
  line-height: 1;
  flex-shrink: 0;
  background: var(--mp-suggest-badge-preset-bg);
  color: var(--mp-suggest-badge-preset-fg);
}

.var-suggest-badge.is-env {
  background: var(--mp-suggest-badge-env-bg);
  color: var(--mp-suggest-badge-env-fg);
}

.var-suggest-badge.is-global {
  background: var(--mp-suggest-badge-global-bg);
  color: var(--mp-suggest-badge-global-fg);
}

.var-suggest-badge.is-interface {
  background: var(--mp-suggest-badge-interface-bg);
  color: var(--mp-suggest-badge-interface-fg);
}

.var-suggest-badge.is-context {
  background: var(--mp-suggest-badge-context-bg);
  color: var(--mp-suggest-badge-context-fg);
}

.var-suggest-badge.is-faker {
  background: var(--mp-suggest-badge-faker-bg);
  color: var(--mp-suggest-badge-faker-fg);
}

.var-suggest-badge.is-function {
  background: var(--mp-suggest-badge-function-bg);
  color: var(--mp-suggest-badge-function-fg);
}

.var-suggest-badge.is-preset {
  background: var(--mp-suggest-badge-preset-bg);
  color: var(--mp-suggest-badge-preset-fg);
}

.var-suggest-label {
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12px;
  color: var(--mp-color-text-primary);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.var-suggest-lock {
  color: var(--mp-color-warning);
  flex-shrink: 0;
}

.var-suggest-detail {
  font-size: 11px;
  color: var(--mp-color-text-secondary);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  max-width: 190px;
  flex-shrink: 1;
}

.var-suggest-info-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 18px;
  height: 18px;
  padding: 0;
  border: 0;
  border-radius: 4px;
  background: transparent;
  color: var(--mp-color-text-secondary);
  cursor: pointer;
  flex-shrink: 0;
  opacity: 0;
  transition: opacity 120ms ease, color 120ms ease, background-color 120ms ease;
}

.var-suggest-option:hover .var-suggest-info-btn,
.var-suggest-option.is-active .var-suggest-info-btn {
  opacity: 0.78;
}

.var-suggest-info-btn:hover,
.var-suggest-info-btn.is-pinned {
  opacity: 1;
  color: var(--mp-color-primary);
  background: var(--mp-suggest-hover-bg);
}

@media (hover: none) {
  .var-suggest-info-btn {
    opacity: 0.8;
  }
}

.var-suggest-footer {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 4px 8px;
  border-top: 1px solid var(--mp-color-border-light);
  background: var(--mp-suggest-footer-bg);
  color: var(--mp-color-text-secondary);
  font-size: 10.5px;
}

.var-suggest-footer-hint {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.var-suggest-footer-toggle {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  padding: 1px 6px;
  border: 1px solid transparent;
  border-radius: 4px;
  background: transparent;
  color: var(--mp-color-text-secondary);
  font-family: var(--mp-font-sans);
  font-size: 10.5px;
  line-height: 1.4;
  cursor: pointer;
  flex-shrink: 0;
}

.var-suggest-footer-toggle:hover,
.var-suggest-footer-toggle.is-pinned {
  color: var(--mp-color-primary);
  border-color: var(--mp-suggest-border);
  background: var(--mp-suggest-hover-bg);
}

.var-suggest-detail-card {
  position: fixed;
  top: 0;
  left: 0;
  z-index: 3601;
  box-sizing: border-box;
  display: flex;
  flex-direction: column;
  gap: 8px;
  max-height: 268px;
  overflow-y: auto;
  padding: 10px 12px;
  border: 1px solid var(--mp-suggest-border);
  border-radius: 8px;
  background: var(--mp-suggest-bg);
  box-shadow: var(--mp-suggest-shadow);
  color: var(--mp-color-text-regular);
  font-family: var(--mp-font-sans);
  font-size: 12px;
  line-height: 1.5;
}

.var-suggest-card-head {
  display: flex;
  align-items: flex-start;
  flex-wrap: wrap;
  gap: 6px;
}

.var-suggest-card-title {
  flex: 1 1 auto;
  min-width: 0;
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12px;
  font-weight: 600;
  color: var(--mp-color-text-primary);
  white-space: pre-wrap;
  word-break: break-word;
  overflow-wrap: anywhere;
}

.var-suggest-card-returns {
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 10.5px;
  line-height: 1.4;
  padding: 1px 5px;
  border-radius: 4px;
  background: var(--mp-suggest-footer-bg);
  color: var(--mp-color-text-secondary);
  border: 1px solid var(--mp-color-border-light);
  white-space: pre-wrap;
  word-break: break-word;
}

.var-suggest-card-secret {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  color: var(--mp-color-warning);
  font-size: 12px;
}

.var-suggest-card-note {
  font-size: 11px;
  color: var(--mp-color-warning);
  white-space: pre-wrap;
  word-break: break-word;
  overflow-wrap: anywhere;
}

.var-suggest-card-desc,
.var-suggest-card-doc {
  font-size: 12px;
  color: var(--mp-color-text-regular);
  white-space: pre-wrap;
  word-break: break-word;
  overflow-wrap: anywhere;
}

.var-suggest-card-doc {
  color: var(--mp-color-text-secondary);
  font-size: 11.5px;
  border-top: 1px solid var(--mp-color-border-light);
  padding-top: 6px;
}

.var-suggest-card-example {
  display: flex;
  flex-direction: column;
  gap: 4px;
  border-top: 1px solid var(--mp-color-border-light);
  padding-top: 6px;
}

.var-suggest-card-example-label {
  font-size: 10.5px;
  font-weight: 600;
  color: var(--mp-color-text-secondary);
}

.var-suggest-card-code {
  margin: 0;
  padding: 6px 8px;
  border-radius: 6px;
  border: 1px solid var(--mp-color-border-light);
  background: var(--mp-suggest-footer-bg);
  color: var(--mp-color-text-primary);
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 11.5px;
  line-height: 1.45;
  white-space: pre-wrap;
  word-break: break-word;
  overflow-wrap: anywhere;
}
</style>
