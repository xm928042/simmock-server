<!-- 简单的键值对编辑组件，给响应头/匹配条件这种 dict 字段用 -->
<template>
  <div class="kv-editor">
    <div v-if="label" class="kv-label">{{ label }}</div>
    <table class="kv-table">
      <thead>
        <tr>
          <th style="width: 32px"></th>
          <th style="width: 36%">key</th>
          <th>value</th>
          <th style="width: 32px"></th>
        </tr>
      </thead>
      <tbody>
        <tr v-for="(row, idx) in rows" :key="row._id" :class="{ 'is-locked': isLocked(row.k) }">
          <td class="kv-cell-enable">
            <el-tooltip
              :content="row.enabled === false ? '未勾选：该响应头不下发（仍会保存）' : '勾选：该响应头随响应下发'"
              placement="top"
            >
              <el-checkbox
                :model-value="row.enabled !== false" :disabled="readonly"
                :aria-label="`启用响应头 ${row.k || ''}`"
                @update:model-value="(v: any) => { row.enabled = !!v; emitUp() }"
              />
            </el-tooltip>
          </td>
          <td>
            <el-autocomplete
              v-model="row.k"
              :disabled="readonly || isLocked(row.k)"
              :fetch-suggestions="responseHeaderSuggestions"
              size="small"
              placeholder="字段名（支持联想）"
              clearable
              @select="(v: any) => { row.k = v.value; emitUp() }"
              @clear="emitUp"
              @change="emitUp"
              @input="emitUp"
              @update:model-value="emitUp"
            />
          </td>
          <td>
            <!-- locked 行包一层 tooltip：disabled 的输入框不派发鼠标事件，
                 不包它就看不到「为什么这行动不了」，只剩一个灰框。
                 用 readonly 而不是 disabled：VarInput 只认 readonly，
                 且 readonly 仍会把值显示出来（disabled 的空框会让人以为值丢了）。 -->
            <el-tooltip v-if="isLocked(row.k)" :content="lockedHint" placement="top">
              <span class="kv-locked-cell">
                <VarInput v-if="varsEnabled" :model-value="row.v" plain :readonly="true" :interface-vars="interfaceVars" :interface-var-sources="interfaceVarSources" :global-var-sources="globalVarSources" :request-ctx="requestCtx" :project-id="projectId" :api-id="apiId" @update:model-value="row.v = $event; emitUp()" />
                <el-input v-else v-model="row.v" size="small" readonly />
              </span>
            </el-tooltip>
            <VarInput v-else-if="varsEnabled" :model-value="row.v" plain :readonly="readonly" placeholder="值（支持 ${函数} / ${vars.interface.*} / ${vars.global.*}）" :interface-vars="interfaceVars" :interface-var-sources="interfaceVarSources" :global-var-sources="globalVarSources" :request-ctx="requestCtx" :project-id="projectId" :api-id="apiId" @update:model-value="row.v = $event; emitUp()" />
            <el-input v-else v-model="row.v" size="small" placeholder="值" :disabled="readonly" @change="emitUp" @input="emitUp" />
          </td>
          <!--
            操作列**不排除锁定行**：资源格式下
            Content-Type 被锁（值不生效），若连删除也一起藏掉，而表格
            恰好只有这一行，用户就再也清不掉它 —— 表格里没有任何可用操作。
            锁定的语义是「值不由你填」，不是「这行不许动」：删除它 =
            清空响应头，运行时按 response_format / 资源 mime 自行派发 CT。
          -->
          <td class="kv-cell-action" v-if="!readonly">
            <el-tooltip content="删除该行" placement="top">
              <el-button link size="small" class="mp-icon-danger" aria-label="删除该行" @click.stop="removeRow(idx)" @mousedown.stop>
                <el-icon><delete /></el-icon>
              </el-button>
            </el-tooltip>
          </td>
        </tr>
      </tbody>
    </table>
    <el-button v-if="!readonly" size="small" plain :icon="Plus" @click="addRow">新增</el-button>
  </div>
</template>

<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { Delete, Plus } from '@/components/icons'
import type { RequestCtx } from '@/api/template'
import VarInput from './VarInput.vue'
import { isHeaderKeyLocked } from '@/utils/assetLibrary'

const props = defineProps<{
  /** 内标题：为空不渲染（外层已有表单 label 时可省略，避免重复） */
  label?: string
  modelValue: Record<string, string>
  /** 只读：禁用输入 + 隐藏增删行 */
  readonly?: boolean
  /** 接口级变量名名单（透传给 VarInput 做 `vars.interface.*` 缺失染色） */
  interfaceVars?: string[]
  /** 接口级变量名→来源 op 名（透传给 VarInput hover 显示来源） */
  interfaceVarSources?: Record<string, string>
  /** 项目级变量名→来源 op 名（透传给 VarInput 的 `vars.global.*` hover） */
  globalVarSources?: Record<string, string>
  /** 模拟请求上下文（透传给 VarInput 悬浮预览） */
  requestCtx?: RequestCtx | Record<string, any>
  /** 项目 id：hover 回显 ${vars.global.*} 的值要读变量表 */
  projectId?: string | null
  /** 接口 id：hover 回显 ${vars.interface.*} 的持久值要读变量表；缺省 = 不读接口级 */
  apiId?: string | null
  /** 变量模式开关：默认 false 保持原 el-input；仅需变量着色的场景显式开启 */
  varsEnabled?: boolean
  /**
   * **锁定这些 key 的那一行**（置灰 + 值只读 + tooltip 说明原因）。
   *
   * ⚠️ 锁定**不影响删除**：删除按钮在锁定行照常显示（删除 = 清空该行）。
   * 唯一一行恰好被锁时若连删除都没有，用户就没有任何办法清空响应头。
   *
   * 为什么需要它：有些键的值不由用户填而由别的字段推导，填了也**不生效**。
   * 规格 §6/§8 要求的就是这个 —— 图片/资源格式下 `Content-Type` 由
   * 解码出来的字节（或资源的 mime）决定，运行时会**忽略**用户填的值。
   * 让人白填一个不生效的键，比不让人填更糟。
   *
   * 比对**大小写不敏感**（HTTP 头名不区分大小写，而本组件里
   * `content-type` 与 `Content-Type` 都合法 —— `ExampleEditor`
   * 的 `findContentTypeKey` 正是按这个口径找的）。
   *
   * 类型是 `readonly string[]` 而不是 `string[]`：本组件**只读**它，
   * 而传进来的 `CONTENT_TYPE_LOCK` 就是只读常量 —— 声明成可变数组会逼着
   * 调用方造一份可拷贝的副本（那才是「为了迁就类型而复制数据」）。
   * `readonly` 在结构类型上仍可赋给 `string[]` 的形参？**不能**
   * `readonly string[]` 与 `string[]` 在 TS 里不兼容（这正是 vue-tsc 报
   * TS4104 的原因），所以这里也一并用 `readonly`，两边对齐。
   *
   * 默认空数组 ⇒ 行为与加这个 prop 之前**逐字相同**。
   */
  lockedKeys?: readonly string[]
  /** 锁定行的 tooltip 文案。默认给一句中性的，调用方可覆盖成具体原因。 */
  lockedHint?: string
}>()
const emit = defineEmits<{
  (e: 'update:modelValue', v: Record<string, string>): void
}>()

interface Row {
  /** 仅前端用的稳定 key，让 v-for 不依赖 index/k；
   * 解决"输入时父组件触发 watch 全量替换 rows，导致输入框跳行/丢字符"问题 */
  _id: string
  k: string
  v: string
  /* 是否生效：false = 保留但不下发这个响应头。缺省 true。 */
  enabled?: boolean
}

function newId() { return Math.random().toString(36).slice(2, 9) }

/** 判定本身在 utils/assetLibrary（可单测）：这里只做 prop 接线。 */
function isLocked(key: string): boolean {
  return isHeaderKeyLocked(key, props.lockedKeys || [])
}

const lockedHint = computed(() =>
  props.lockedHint || '该响应头由响应格式决定，此处填写不会生效',
)

function entriesFromModel(v: Record<string, any>): Row[] {
  const entries: Row[] = Object.entries(v || {}).map(([k, raw]) => {
    // 兼容「保留但不生效」形态：{ value: '...', enabled: false }
    const isObj = raw !== null && typeof raw === 'object'
    return {
      _id: newId(),
      k,
      v: String(isObj ? (raw as any).value ?? '' : raw ?? ''),
      enabled: isObj ? (raw as any).enabled !== false : true,
    }
  })
  // 初始至少有一行空行，方便用户直接输入
  if (entries.length === 0) entries.push({ _id: newId(), k: '', v: '' })
  return entries
}

/**
 * 把当前 rows 折叠成 dict（与 emitUp 内部逻辑保持一致）。
 * 用来在 watch 父值变化时判断"父值是不是我自己刚 emit 上去的回声"。
 */
/** 行 → 后端字典。**只有「不生效」才写成对象**，生效时仍是字符串（存量形状不变） */
function rowsToDict(rs: Row[]): Record<string, any> {
  const out: Record<string, any> = {}
  for (const r of rs) {
    if (!r.k.trim()) continue
    out[r.k.trim()] = r.enabled === false ? { value: r.v, enabled: false } : r.v
  }
  return out
}

function dictEquals(a: Record<string, string>, b: Record<string, string>): boolean {
  const ak = Object.keys(a)
  const bk = Object.keys(b)
  if (ak.length !== bk.length) return false
  for (const k of ak) {
    if (a[k] !== b[k]) return false
  }
  return true
}

const rows = ref<Row[]>(entriesFromModel(props.modelValue))

watch(
  () => props.modelValue,
  (next) => {
    // 关键修复：如果父值与"当前 rows 折叠出来的 dict"已等价，说明这次
    // 父值变化是本组件自己 emitUp 引发的回声，直接跳过，否则会把用户
    // 当前正在输入的那一行整体重建，造成"输入跳行 / 焦点丢失 / 新增的
    // 空行突然被吞掉或跳位置"等怪象。
    const current = rowsToDict(rows.value)
    const incoming = next || {}
    if (dictEquals(current, incoming)) return
    rows.value = entriesFromModel(incoming)
  },
)

function addRow() {
  rows.value.push({ _id: newId(), k: '', v: '' })
}
function removeRow(idx: number) {
  rows.value.splice(idx, 1)
  // 不要变成空行列表，留一行空行方便继续输入
  if (rows.value.length === 0) rows.value.push({ _id: newId(), k: '', v: '' })
  emitUp()
}
const RESPONSE_HEADER_SUGGESTIONS = [
  { value: 'Content-Type' },
  { value: 'Content-Length' },
  { value: 'Content-Disposition' },
  { value: 'Content-Encoding' },
  { value: 'Accept-Ranges' },
  { value: 'Content-Range' },
  { value: 'Cache-Control' },
  { value: 'ETag' },
  { value: 'Last-Modified' },
  { value: 'Expires' },
  { value: 'Vary' },
  { value: 'Set-Cookie' },
  { value: 'Access-Control-Allow-Origin' },
  { value: 'Access-Control-Allow-Methods' },
  { value: 'Access-Control-Allow-Headers' },
  { value: 'Access-Control-Allow-Credentials' },
  { value: 'Access-Control-Expose-Headers' },
  { value: 'Access-Control-Max-Age' },
  { value: 'X-Accel-Buffering' },
  { value: 'Sec-WebSocket-Protocol' },
  { value: 'X-RateLimit-Limit' },
  { value: 'X-RateLimit-Remaining' },
  { value: 'X-RateLimit-Reset' },
  { value: 'X-Content-Type-Options' },
  { value: 'X-Request-Id' },
  { value: 'X-Trace-Id' },
  { value: 'Location' },
  { value: 'Retry-After' },
  { value: 'WWW-Authenticate' },
]

function responseHeaderSuggestions(query: string, cb: (results: { value: string }[]) => void) {
  const q = query.toLowerCase()
  const filtered = RESPONSE_HEADER_SUGGESTIONS.filter(h => h.value.toLowerCase().includes(q))
  cb(filtered.length > 0 ? filtered : RESPONSE_HEADER_SUGGESTIONS)
}

function emitUp() {
  emit('update:modelValue', rowsToDict(rows.value))
}
</script>

<style scoped>
.kv-editor { margin: 8px 0 12px; }
.kv-label {
  font-size: 12px;
  color: #606266;
  margin-bottom: 4px;
  font-weight: 500;
}
.kv-table {
  width: 100%;
  border-collapse: collapse;
  margin-bottom: 6px;
  font-size: 12.5px;
}
.kv-table th, .kv-table td {
  border: 1px solid #ebeef5;
  padding: 3px 4px;
}
.kv-table th {
  background: var(--mp-color-bg-soft);
  font-weight: 500;
  color: #909399;
}
/* 操作列居中：图标按钮比"×"字符更需要稳定的视觉中心 */
.kv-cell-action { text-align: center; }
/* 锁定行：灰底 + 斜纹，一眼看出「这行不是给你填的」而不是「暂时不可用」 */
.kv-table tr.is-locked td { background: var(--mp-color-bg-soft); }
/* inline-block 而不是 block：包着 tooltip 的 span 若撑满整格，
   hover 热区会覆盖整行，用户会以为整行都被锁了 */
.kv-locked-cell { display: inline-block; min-width: 0; }
</style>
