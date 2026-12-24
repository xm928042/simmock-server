<!-- 匹配条件的一行（表格的一行）。四组（Header/Query/Path/Body）共用。

     为什么要抽出来：ExampleEditor.vue 里四组的行模板高度重复共 111 行
     （该文件已 2383 行），且本次改造要同时改这四份。本组件**不认识分组**——
     分组差异（key 是联想框还是普通框、联想源、placeholder）全部由 props 传入，
     父级也不必知道行内部的判定逻辑。

     样式归属见规格 §3.2：<tr>/<td> 的样式在这里（.mcr-*），
     而 <table>/<th> 的框线在父级——那些元素渲染在父级模板里，
     本组件的 scoped 规则够不到。 -->
<template>
  <tr class="mcr-row">
    <!-- key：联想框或普通输入框，由 keyMode 决定 -->
    <td class="mcr-td mcr-td-enable">
      <el-tooltip :content="item.enabled === false ? t('matchCond.disabledTip') : t('matchCond.enabledTip')" placement="top">
        <el-checkbox
          :model-value="!!item.key && item.enabled !== false" :disabled="readonly"
          :aria-label="t('matchCond.enableAria', { key: item.key || '' })"
          @update:model-value="(v: any) => { item.enabled = !!v; emit('change') }"
        />
      </el-tooltip>
    </td>
    <td class="mcr-td mcr-td-key">
      <VarInput
        v-if="keyMode === 'autocomplete'"
        v-model="item.key"
        plain
        tone="dark"
        :readonly="readonly"
        :placeholder="keyPlaceholder"
        :static-suggestions="staticKeySuggestions"
        :open-static-on-focus="staticKeySuggestions.length > 0"
        :interface-vars="interfaceVars"
        :interface-var-sources="interfaceVarSources"
        :global-var-sources="globalVarSources"
        :request-ctx="requestCtx"
        :project-id="projectId"
        :api-id="apiId"
        scene="match_condition"
      />
      <el-input
        v-else
        v-model="item.key"
        :disabled="readonly"
        :placeholder="keyPlaceholder"
        :title="keyTitle || undefined"
        size="small"
      />
    </td>

    <!-- 运算符 -->
    <td class="mcr-td mcr-td-op">
      <el-select
        v-model="item.operator" size="small" :disabled="readonly" popper-class="ee-dark-popper"
      >
        <el-option
          v-for="o in resolvedOptions"
          :key="o.value"
          :label="o.label"
          :value="o.value"
        />
      </el-select>
    </td>

    <!-- 值：存在/不存在不比对值，整格留空 -->
    <td class="mcr-td mcr-td-val">
      <VarInput
        v-if="showsValueInput(item.operator)"
        v-model="item.value"
        plain
        tone="dark"
        :readonly="readonly"
        :placeholder="matchValuePlaceholder(item.operator)"
        :interface-vars="interfaceVars"
        :interface-var-sources="interfaceVarSources"
        :global-var-sources="globalVarSources"
        :request-ctx="requestCtx"
        :project-id="projectId"
        :api-id="apiId"
        scene="match_condition"
      />
    </td>

    <!-- 操作：Aa/测 在左，删除在右 -->
    <td class="mcr-td mcr-td-act">
      <div class="mcr-acts">
        <el-tooltip v-if="showsCaseToggle(item.operator)" :content="t('matchCond.ignoreCase')" placement="top">
          <button
            type="button"
            class="ci-toggle"
            :class="{ active: item.caseInsensitive }"
            :disabled="readonly"
            @click="item.caseInsensitive = !item.caseInsensitive"
          >Aa</button>
        </el-tooltip>
        <el-tooltip v-if="showsRegexTest(item.operator)" :content="t('matchCond.testRegexTip')" placement="top">
          <el-button size="small" link type="primary" @click="testMatchRegex" :icon="VideoPlay">{{ t('matchCond.testButton') }}</el-button>
        </el-tooltip>
        <!-- 没有辅助控件时撑开左侧，把删除键顶到右边 -->
        <span v-if="!showsCaseToggle(item.operator) && !showsRegexTest(item.operator)" class="mcr-act-gap" />
        <el-button
          v-if="!readonly"
          size="small"
          class="mp-icon-danger"
          link
          :aria-label="t('matchCond.removeAria')"
          @click="emit('remove')"
        >
          <el-icon><delete /></el-icon>
        </el-button>
      </div>
    </td>
  </tr>
</template>

<script setup lang="ts">
import { computed, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { ElMessage, ElMessageBox } from 'element-plus'
import { Delete, VideoPlay } from '@/components/icons'
import VarInput from './VarInput.vue'
import type { RequestCtx } from '@/api/template'
import {
  localizedOperatorOptions,
  resolveOperatorOptions,
  matchValuePlaceholder,
  showsCaseToggle,
  showsRegexTest,
  showsValueInput,
  type MatchCond,
} from '@/utils/matchOps'

const props = withDefaults(defineProps<{
  item: MatchCond
  readonly?: boolean
  operatorOptions?: { label: string; value: string }[]
  keyMode?: 'autocomplete' | 'input'
  keyPlaceholder?: string
  keyTitle?: string
  suggestions?: (q: string, cb: (r: { value: string }[]) => void) => void
  /** 接口级变量名名单（透传给 VarInput 做 `vars.interface.*` 缺失染色） */
  interfaceVars?: string[]
  /** 接口级变量名→来源 op 名（透传给 VarInput hover 显示来源） */
  interfaceVarSources?: Record<string, string>
  /** 项目级变量名→来源 op 名（透传给 VarInput 的 `vars.global.*` hover） */
  globalVarSources?: Record<string, string>
  // 必须与 VarInput 的同名 prop 保持同一个 union：TypeScript 里 interface 没有
  // 隐式索引签名，RequestCtx 不能赋值给 Record<string, any>，只标后者会报类型错。
  requestCtx?: RequestCtx | Record<string, any>
  /** 项目 id：hover 回显 ${vars.global.*} 的值要读变量表 */
  projectId?: string | null
  /** 接口 id：hover 回显 ${vars.interface.*} 的持久值要读变量表；缺省 = 不读接口级 */
  apiId?: string | null
}>(), {
  readonly: false,
  keyMode: 'input',
  keyPlaceholder: '',
  keyTitle: '',
})

const emit = defineEmits<{ (e: 'remove'): void; (e: 'change'): void }>()

const { t } = useI18n()

const staticKeySuggestions = computed<string[]>(() => {
  if (props.keyMode !== 'autocomplete' || !props.suggestions) return []
  let captured: string[] = []
  props.suggestions('', (rows) => {
    captured = (rows || []).map((r) => r.value).filter(Boolean)
  })
  return captured
})

/**
 * 勾选框跟随内容自动切换：
 * 空行（没有 key）→ 不勾选；
 * 空 → 有内容：自动勾上（开始生效）；
 * 有 → 清空：自动取消（不再生效）。
 * 只在**值发生变化**时触发；首次渲染不动，否则会把用户手动取消勾选的
 * 存量条件（enabled:false）在重新打开时又勾回来。
 */
watch(
  () => props.item.key,
  (now, prev) => {
    const has = !!String(now || '').trim()
    const had = !!String(prev || '').trim()
    if (has === had) return
    props.item.enabled = has
    emit('change')
  },
)

/** 未知运算符补原值选项，避免下拉空白（见 matchOps.resolveOperatorOptions）。
 *  选项文案在**计算时**按当前语言取：写成 withDefaults 的默认值会随 setup 冻结。 */
const resolvedOptions = computed(() =>
  resolveOperatorOptions(props.operatorOptions ?? localizedOperatorOptions(), props.item.operator),
)

/** 「测」按钮：浏览器端拿样例值试一次正则，仅供参考，不落库 */
async function testMatchRegex() {
  try {
    const { value } = await ElMessageBox.prompt(
      t('matchCond.promptMessage'),
      t('matchCond.promptTitle'),
      { confirmButtonText: t('matchCond.promptConfirm'), cancelButtonText: t('matchCond.promptCancel') },
    )
    let hit = false
    try {
      hit = new RegExp(props.item.value || '', props.item.caseInsensitive ? 'i' : '').test(value || '')
    } catch (e: any) {
      ElMessage.error(t('matchCond.invalidRegex', { msg: e?.message || String(e) }))
      return
    }
    if (hit) ElMessage.success(t('matchCond.hit'))
    else ElMessage.warning(t('matchCond.miss'))
  } catch { /* 用户取消 */ }
}
</script>

<style scoped>
.mcr-td { padding: 3px 4px; vertical-align: middle; }
/* 操作列横向 padding 比别列少 2px，宽度预算见下方 .mcr-acts 的注释 */
.mcr-td-act { padding: 3px 2px; }
.mcr-td :deep(.el-input),
.mcr-td :deep(.el-select),
.mcr-td :deep(.var-input-plain-wrap) { width: 100%; }
/* key 字段名用等宽：header/query/body 的 key 常含 . - _ 等，等宽更好对齐 */
.mcr-td-key :deep(input) {
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12.5px;
}
.mcr-acts {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 2px;
}
/*
 * 操作列宽度（改这一列前先读）：
 * <col style="width:96px"> 由 ExampleEditor.vue 里 .ee-match-tbl 的四个 colgroup 写死，
 * 配 table-layout: fixed → 列宽不从内容走，单元格内容盒 = 96 - 左右 padding 2×2 = 92px
 * （92px 是 Playwright 实测的 clientWidth，不是算出来的）。
 * 最挤的一行是「正则」：Aa 与「测」同时在场（后端 honor caseInsensitive，故 matches
 * 也要给 Aa 入口，见 matchOps.showsCaseToggle），再加删除键 = **三个**控件。
 * 父级 66px → 96px 时的实测对照（同一页面强制 col 宽度各量一次）：
 * 列宽 66px：内容盒 62，控件 Aa 24 + 测 14.5 + 🗑 14.5 = 53，间隙各 4.5
 * 列宽 96px：内容盒 92，控件同（53），间隙各 19.5
 * → **别用 `clientWidth − scrollWidth` 当余量**：.mcr-acts 是 flex 容器
 * （space-between + .mcr-act-gap 撑位），剩余空间全被吞进间隙，
 * scrollWidth 恒等于 clientWidth（实测 92/92），那个差值永远是 0，是假象。
 * 真判据是**控件宽度之和**：最小需求 = 53 + gap 2×2 = 57px，
 * 本列还能再吃下 92 − 57 = **35px** 才会溢出（改宽前只剩 62 − 57 = 5px，
 * 这就是它当初"看起来刚好填满、余量为 0"的由来）。
 * 另有一条从 element-plus/dist/index.css 继承来的隐性宽度，下面已重置（漏算它就翻车）：
 * `.el-button + .el-button { margin-left: 12px }`。el-tooltip 不产生包裹元素
 * （OnlyChild 直接 cloneVNode），所以「测」与「🗑」是相邻兄弟，这条 margin 精确命中，
 * 且**只在「正则」行命中**（等于行 Aa 挡在中间、存在行只有 🗑）。
 *
 * **改这一列请用浏览器量，不要手算**：固定列宽下 flex 既不溢出报警，
 * 也不会把按钮压成 0 宽（.ci-toggle 显式 flex-shrink:0；el-button 的 min-width:auto
 * = min-content，有下限）。失败模式是**内容直接画出单元格右框**——padding / gap /
 * margin / 边框任何一处改动都会翻车，肉眼还容易漏。
 * 要往这一列再加控件，先把父级那 96px 加宽（四个 colgroup 一起改）。
 */
.mcr-acts :deep(.el-button.is-link) { padding: 2px 1px; border-width: 0; }
.mcr-acts :deep(.el-button + .el-button) { margin-left: 0; }
.mcr-act-gap { flex: 1 1 auto; }

/* .ci-toggle 从 ExampleEditor.vue 搬来：scoped 样式只作用于本组件的模板元素，
   按钮渲染在本组件里，留在父级不会命中。
   尺寸由 28px 收到 24px（不是随手改的）：「正则」行现在要同列放下 Aa+测+🗑 三件，
   而操作列 96px 是父级 colgroup 写死的，预算见 .mcr-acts 上方那段实测注释
   （控件 53 + 最小 gap 4 = 57px 需求，内容盒 92px，富余 35px）。24px 与设计稿一致。 */
.ci-toggle {
  width: 24px;
  height: 24px;
  box-sizing: border-box; /* 显式写出来，不依赖 Chrome UA 对 button 的 border-box 默认 */
  border: 1px solid var(--mp-color-border);
  border-radius: 4px;
  background: var(--mp-color-bg-card);
  color: var(--mp-color-text-secondary);
  font-size: 12px;
  font-weight: 700;
  font-family: var(--mp-font-sans);
  cursor: pointer;
  flex-shrink: 0;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  transition:
    background-color 150ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1)),
    border-color 150ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1)),
    color 150ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1)),
    transform 150ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1));
}
.ci-toggle:active:not(:disabled) {
  transform: scale(0.95);
}
.ci-toggle:hover {
  border-color: var(--mp-color-text-secondary);
  color: var(--mp-color-text-secondary);
}
.ci-toggle.active {
  background: var(--mp-color-primary-soft);
  border-color: var(--mp-color-primary);
  color: var(--mp-color-primary);
}
</style>
