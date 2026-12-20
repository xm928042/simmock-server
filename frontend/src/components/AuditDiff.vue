<!--
  变更详情 — 唯一的审计详情视图（字段级 diff）
  渲染 computeAuditDiff 产出的字段变更列表：
  短字符串 / 数字 / 布尔：单行 key: before → after
  长文本 / JSON：单独成块，上下展示 before / after，红绿底色区分
  create / delete：一句话说明 + 新增/删除字段列表
  无快照：只显示一行「无快照数据」
  ⚠️ 不再额外提供「查看完整 JSON」的原始快照开关：它与字段级 diff 同源
  （都来自 snapshot_before/after），且无快照时会并列出现多条空提示。
  无 props 副作用，纯展示组件。
-->
<template>
  <div class="audit-diff">
    <!-- 无快照（如评论、日志清理等非资源型动作）：只给一句空态，
         不再并列显示「无字段级变更」+「完整 JSON 开关」+「无快照数据」。 -->
    <div v-if="!hasSnapshot" class="ad-empty">{{ t('audit.noSnapshot') }}</div>

    <template v-else>
      <!-- 删除 / 新建：先给一句话说明，再列出删除/新增的字段（computeAuditDiff 已算好） -->
      <div v-if="isDelete" class="ad-notice ad-notice-delete">
        {{ t('audit.deletedResource') }}
      </div>
      <div v-else-if="isCreate" class="ad-notice ad-notice-create">
        {{ t('audit.createdResource') }}
      </div>

      <div v-if="diffs.length === 0 && !isCreate && !isDelete" class="ad-empty">{{ t('audit.noFieldDiff') }}</div>

      <ul v-else-if="diffs.length" class="ad-list">
        <li v-for="d in diffs" :key="d.key" class="ad-item" :class="`kind-${d.kind}`">
          <div class="ad-field">
            <span class="ad-key">{{ d.key }}</span>
            <span class="ad-badge" :class="`badge-${d.kind}`">{{ kindLabel(d.kind) }}</span>
          </div>

          <!-- 短值 / 标量：行内 before → after -->
          <div v-if="d.valueType === 'short' || d.valueType === 'scalar'" class="ad-inline">
            <template v-if="d.kind === 'changed'">
              <span class="ad-val ad-before">{{ formatValue(d.before) }}</span>
              <span class="ad-arrow">→</span>
              <span class="ad-val ad-after">{{ formatValue(d.after) }}</span>
            </template>
            <template v-else-if="d.kind === 'added'">
              <span class="ad-val ad-after">{{ formatValue(d.after) }}</span>
            </template>
            <template v-else>
              <span class="ad-val ad-before">{{ formatValue(d.before) }}</span>
            </template>
          </div>

          <!-- 长文本 / JSON：上下分块 -->
          <div v-else class="ad-block">
            <div v-if="d.kind !== 'added'" class="ad-block-row ad-block-before">
              <span class="ad-block-sign">-</span>
              <body-preview-box :text="prettyValue(d.before)" format="auto" max-height="360px" />
            </div>
            <div v-if="d.kind !== 'removed'" class="ad-block-row ad-block-after">
              <span class="ad-block-sign">+</span>
              <body-preview-box :text="prettyValue(d.after)" format="auto" max-height="360px" />
            </div>
          </div>
        </li>
      </ul>
    </template>
  </div>
</template>

<script setup lang="ts">
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'
import {
  computeAuditDiff,
  formatValue,
  type DiffKind,
  type FieldDiff,
} from '@/utils/auditDiff'
import BodyPreviewBox from '@/components/common/BodyPreviewBox.vue'

const props = defineProps<{
  before: Record<string, any> | null
  after: Record<string, any> | null
}>()

const { t } = useI18n()

// 无任何快照（非资源型动作）：只显示一行空态
const hasSnapshot = computed(() => Boolean(props.before || props.after))
// delete = 只有 before；create = 只有 after
const isDelete = computed(() => Boolean(props.before) && !props.after)
const isCreate = computed(() => !props.before && Boolean(props.after))

const diffs = computed<FieldDiff[]>(() =>
  computeAuditDiff(props.before, props.after),
)

function kindLabel(kind: DiffKind): string {
  if (kind === 'added') return t('audit.kindAdded')
  if (kind === 'removed') return t('audit.kindRemoved')
  return t('audit.kindModified')
}

/** 长文本/JSON 的多行展示：对象走 JSON.stringify(2)，字符串原样 */
function prettyValue(value: unknown): string {
  if (value === null || value === undefined) return t('audit.unset')
  if (typeof value === 'object') {
    try {
      return JSON.stringify(value, null, 2)
    } catch {
      return String(value)
    }
  }
  return String(value)
}
</script>

<style scoped>
.audit-diff {
  padding: 8px 4px;
}
.ad-empty {
  color: var(--mp-color-text-secondary);
  font-size: 13px;
  padding: 8px 0;
}
.ad-notice {
  font-size: 13px;
  padding: 8px 12px;
  border-radius: 6px;
  display: inline-block;
  margin-bottom: 10px;
}
.ad-notice-delete {
  background: rgba(245, 108, 108, 0.1);
  color: var(--mp-color-danger);
}
.ad-notice-create {
  background: rgba(103, 194, 58, 0.12);
  color: var(--mp-color-success);
}
.ad-list {
  list-style: none;
  margin: 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: 10px;
}
.ad-item {
  border: 1px solid var(--mp-color-border-light);
  border-radius: 6px;
  padding: 8px 10px;
  background: var(--mp-color-bg-card);
}
.ad-field {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-bottom: 6px;
}
.ad-key {
  font-family: 'JetBrains Mono', 'SFMono-Regular', Menlo, Consolas, monospace;
  font-size: 12.5px;
  font-weight: 600;
  color: var(--mp-color-text-primary);
}
.ad-badge {
  font-size: 11px;
  padding: 0 6px;
  border-radius: 4px;
  line-height: 18px;
}
.badge-changed {
  background: var(--mp-color-primary-soft);
  color: var(--mp-color-primary);
}
.badge-added {
  background: rgba(103, 194, 58, 0.12);
  color: var(--mp-color-success);
}
.badge-removed {
  background: rgba(245, 108, 108, 0.12);
  color: var(--mp-color-danger);
}

.ad-inline {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
  font-size: 12.5px;
}
.ad-val {
  font-family: 'JetBrains Mono', 'SFMono-Regular', Menlo, Consolas, monospace;
  padding: 1px 6px;
  border-radius: 4px;
  word-break: break-all;
}
.ad-before {
  background: rgba(245, 108, 108, 0.1);
  color: var(--mp-color-danger);
  text-decoration: line-through;
  text-decoration-color: rgba(245, 108, 108, 0.5);
}
.ad-after {
  background: rgba(103, 194, 58, 0.12);
  color: var(--mp-color-success);
}
.ad-arrow {
  color: var(--mp-color-text-secondary);
}

.ad-block {
  display: flex;
  flex-direction: column;
  gap: 4px;
}
.ad-block-row {
  display: flex;
  gap: 6px;
  border-radius: 4px;
  padding: 4px 6px;
}
/* 盒子要与 -/+ 符号并排，需自己吃满剩余宽度
   （Vue 会把父 scope id 打到子组件根元素，裸类名即可命中） */
.ad-block-row .mp-body-box { flex: 1; min-width: 0; }
.ad-block-before {
  background: rgba(245, 108, 108, 0.08);
}
.ad-block-after {
  background: rgba(103, 194, 58, 0.08);
}
.ad-block-sign {
  font-family: monospace;
  font-weight: 700;
  flex: 0 0 auto;
}
.ad-block-before .ad-block-sign {
  color: var(--mp-color-danger);
}
.ad-block-after .ad-block-sign {
  color: var(--mp-color-success);
}

</style>
