<!--
  添加成员弹窗。
  设计口径：
  候选只来自 /member-candidates，后端已排除 owner 与现有成员 —— 从数据源头
  保证「已添加的人不会再出现在候选里」，而不是前端再筛一遍。
  搜索走后端（用户名 / 昵称模糊），250ms 防抖 + 请求序号防竞态：慢请求回来
  时若关键词已变，直接丢弃，避免列表被旧结果覆盖。
  勾选状态用 Map<id, UserBrief> 而不是只存 id：搜索换词后已选的人可能不在
  当前结果里，提交时仍要拿得到 username。
  提交复用 /members/batch（按用户名逐条返回），部分失败留在弹窗内展示原因；
  成功的人已刷新进成员表，候选同步重拉。
-->
<template>
  <el-dialog
    :model-value="modelValue"
    :title="t('projects.members.addDialogTitle')"
    width="560px"
    class="add-members-dialog"
    :close-on-click-modal="false"
    :show-close="!submitting"
    :close-on-press-escape="!submitting"
    @update:model-value="(v: boolean) => emit('update:modelValue', v)"
    @open="onOpen"
    @closed="onClosed"
  >
    <el-input
      ref="searchRef"
      v-model="keyword"
      :prefix-icon="Search"
      :placeholder="t('projects.members.searchPlaceholder')"
      clearable
      @input="onKeywordInput"
    />

    <div v-loading="loading" class="am-list">
      <template v-if="candidates.length">
        <div class="am-all">
          <el-checkbox
            :model-value="allSelected"
            :indeterminate="someSelected"
            @update:model-value="(v: any) => toggleAll(!!v)"
          >{{ t('projects.members.selectAll') }}</el-checkbox>
        </div>
        <div v-for="u in candidates" :key="u.id" class="am-row">
          <el-checkbox
            class="am-check"
            :model-value="selected.has(u.id)"
            @update:model-value="toggle(u)"
          >
            <span class="am-name">{{ u.username }}</span>
            <span v-if="u.display_name" class="am-display">{{ u.display_name }}</span>
            <el-tag v-if="u.is_admin" size="small" type="warning" class="am-role">
              {{ t('projects.members.adminTag') }}
            </el-tag>
          </el-checkbox>
        </div>
      </template>
      <el-empty v-else-if="!loading" :description="emptyText" :image-size="72" />
    </div>

    <p v-if="total > candidates.length" class="am-hint">
      {{ t('projects.members.candidateOverflow', { total, shown: candidates.length }) }}
    </p>

    <div v-if="failures.length" class="am-failures">
      <p class="am-failures-title">{{ t('projects.members.addFailedTitle') }}</p>
      <p v-for="f in failures" :key="f.username" class="am-failure">
        <b>{{ f.username }}</b>
        <span class="am-failure-reason">{{ failureText(f) }}</span>
      </p>
    </div>

    <template #footer>
      <div class="am-footer">
        <div class="am-footer-selected">
          <span class="am-count" aria-live="polite">
            {{ t('projects.members.selectedMembers', { n: selectedCount }) }}
          </span>
          <!-- 跨搜索词选择会保留在 Map 里但不在当前列表：给一个显式的清除入口，
               避免用户把前几次搜索选的隐藏用户一起提交。 -->
          <el-button
            v-if="selectedCount > 0"
            link
            type="primary"
            :icon="Close"
            @click="clearSelected"
          >
            {{ t('projects.members.clearSelected') }}
          </el-button>
        </div>
        <div class="am-footer-actions">
          <el-button :disabled="submitting" :icon="Close" @click="close">{{ t('common.action.cancel') }}</el-button>
          <el-button
            type="primary"
            :icon="Plus"
            :loading="submitting"
            :disabled="selectedCount === 0"
            @click="onSubmit"
          >
            {{ selectedCount > 0 ? t('projects.members.addSelected', { n: selectedCount }) : t('projects.members.add') }}
          </el-button>
        </div>
      </div>
    </template>
  </el-dialog>
</template>

<script setup lang="ts">
import { computed, nextTick, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { ElMessage } from 'element-plus'
import { Close, Plus, Search } from '@/components/icons'
import {
  batchAddMembers,
  listMemberCandidates,
} from '@/api/members'
import type { UserBrief } from '@/api/auth'

const props = defineProps<{
  modelValue: boolean
  projectId: string
}>()
const emit = defineEmits<{
  (e: 'update:modelValue', v: boolean): void
  (e: 'added'): void
}>()

const { t } = useI18n()

const searchRef = ref<{ focus: () => void } | null>(null)
const keyword = ref('')
const candidates = ref<UserBrief[]>([])
const total = ref(0)
const loading = ref(false)
const submitting = ref(false)
/** 唯一真源：id → 用户对象。换搜索词后已选的人仍可提交。 */
const selected = ref(new Map<string, UserBrief>())
const failures = ref<{ username: string; message: string; reason?: string | null }[]>([])

// 后端只给中文 message 兜底；界面文案按 reason 走 i18n（未知原因用通用文案，
// 避免把后端中文直出到英文界面，也满足模板禁止裸 .message 的守卫）。
const FAIL_REASON_KEYS: Record<string, string> = {
  not_found: 'projects.members.addFailNotFound',
  already_member: 'projects.members.addFailAlreadyMember',
  owner: 'projects.members.addFailOwner',
}

function failureText(f: { reason?: string | null }): string {
  const key =
    (f.reason && FAIL_REASON_KEYS[f.reason]) || 'projects.members.addFailUnknown'
  return t(key)
}

let debounceTimer: ReturnType<typeof setTimeout> | undefined
let requestSeq = 0

const selectedCount = computed(() => selected.value.size)
const allSelected = computed(
  () => candidates.value.length > 0 && candidates.value.every((u) => selected.value.has(u.id)),
)
const someSelected = computed(() => {
  const hit = candidates.value.filter((u) => selected.value.has(u.id)).length
  return hit > 0 && hit < candidates.value.length
})
const emptyText = computed(() =>
  keyword.value.trim()
    ? t('projects.members.noMatch')
    : t('projects.members.allAdded'),
)

async function loadCandidates() {
  const my = ++requestSeq
  loading.value = true
  try {
    const res = await listMemberCandidates(props.projectId, keyword.value.trim(), 50)
    if (my !== requestSeq) return
    candidates.value = res.data.items
    total.value = res.data.total
  } catch {
    if (my !== requestSeq) return
    candidates.value = []
    total.value = 0
  } finally {
    if (my === requestSeq) loading.value = false
  }
}

function onKeywordInput() {
  // 关键词一变就让在途请求作废：否则慢请求会在防抖窗口内把旧关键词的结果
  // 写回列表（注释承诺的「关键词已变即丢弃」需要在这里也递增序号）。
  requestSeq += 1
  if (debounceTimer) clearTimeout(debounceTimer)
  debounceTimer = setTimeout(() => void loadCandidates(), 250)
}

function toggle(u: UserBrief) {
  const next = new Map(selected.value)
  if (next.has(u.id)) next.delete(u.id)
  else next.set(u.id, u)
  selected.value = next
}

function toggleAll(on: boolean) {
  const next = new Map(selected.value)
  for (const u of candidates.value) {
    if (on) next.set(u.id, u)
    else next.delete(u.id)
  }
  selected.value = next
}

async function onSubmit() {
  if (selected.value.size === 0 || submitting.value) return
  // 与后端单次上限同口径（批量添加接口按用户名逐条处理，超过 50 直接拒绝）
  if (selected.value.size > 50) {
    ElMessage.warning(t('errors.member.batchTooLarge'))
    return
  }
  const users = [...selected.value.values()]
  submitting.value = true
  failures.value = []
  try {
    const res = await batchAddMembers(props.projectId, users.map((u) => u.username))
    const { added, failed } = res.data
    emit('added')
    if (failed.length === 0) {
      ElMessage.success(t('projects.members.addedCount', { n: added.length }))
      close()
      return
    }
    // 部分失败：成功的人已经进成员表，失败原因留在弹窗里逐条展示。
    failures.value = failed
    selected.value = new Map()
    await loadCandidates()
  } catch {
    /* 拦截器已提示 */
  } finally {
    submitting.value = false
  }
}

function onOpen() {
  void loadCandidates()
  nextTick(() => searchRef.value?.focus())
}

function onClosed() {
  if (debounceTimer) clearTimeout(debounceTimer)
  requestSeq += 1
  keyword.value = ''
  candidates.value = []
  total.value = 0
  selected.value = new Map()
  failures.value = []
  loading.value = false
  submitting.value = false
}

function clearSelected() {
  selected.value = new Map()
}

function close() {
  emit('update:modelValue', false)
}
</script>

<style scoped>
:global(.add-members-dialog .el-dialog__body) {
  display: flex;
  flex-direction: column;
  overflow: hidden;
}
.am-list {
  margin-top: 12px;
  flex: 1 1 auto;
  min-height: 120px;
  overflow-y: auto;
  border: 1px solid var(--mp-color-border-light);
  border-radius: 6px;
}
.am-all {
  position: sticky;
  top: 0;
  z-index: 1;
  padding: 6px 12px;
  background: var(--mp-color-bg-card);
  border-bottom: 1px solid var(--mp-color-border-light);
}
.am-row {
  padding: 2px 12px;
}
.am-row + .am-row {
  border-top: 1px solid var(--mp-color-border-light);
}
.am-row:hover {
  background: var(--mp-color-bg-soft);
}
.am-check {
  width: 100%;
  padding: 8px 0;
  margin-right: 0;
}
.am-check :deep(.el-checkbox__label) {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}
.am-name {
  font-weight: 500;
  color: var(--mp-color-text-primary);
}
.am-display {
  font-size: 13px;
  color: var(--mp-color-text-secondary);
}
.am-role {
  margin-left: auto;
}
.am-hint {
  flex: none;
  margin: 8px 0 0;
  font-size: 12px;
  color: var(--mp-color-text-secondary);
}
.am-failures {
  flex: none;
  margin-top: 12px;
  padding: 8px 12px;
  border-radius: 6px;
  background: var(--mp-color-danger-soft);
  color: var(--mp-color-danger);
  font-size: 13px;
}
.am-failures-title {
  margin: 0 0 4px;
  font-weight: 600;
}
.am-failure {
  margin: 2px 0;
}
.am-failure-reason {
  margin-left: 4px;
}
.am-footer {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  flex-wrap: wrap;
}
.am-footer-selected {
  display: flex;
  align-items: center;
  gap: 4px;
  flex-wrap: wrap;
}
.am-count {
  font-size: 13px;
  color: var(--mp-color-text-regular);
}
.am-footer-actions {
  display: flex;
  gap: 8px;
}
</style>
