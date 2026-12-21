<!--
  资源选择器（规格 §8）：选中后往响应模板 body 插入 `asset:<id>`。

  ## 为什么它是「省得手打」而不是「必经之路」

  body 始终可见可改 —— 专家可以直接写 `asset:12`。这个弹层只是把
  「去资源库找那张图 → 复制它的 id」这两步省掉。所以它**刻意没有**
  「只允许从列表选」的强约束，也不阻止手工编辑。

  ## 缩略图为什么经 axios 而不是 <img :src>

  `/assets/{id}/raw` 要成员权限，而全站鉴权只有 Bearer 头（`api/client.ts`，
  没有 cookie / withCredentials）。`<img>` 发不了自定义请求头 → 必然 401。
  所以缩略图走 `fetchAssetBlob` + objectURL，与 `utils/assetLibrary.ts` 的
  `cacheThumbBytes` / `thumbLimiter` 同一套（**不引图像库、不在服务端生成缩略图**）。

  ## ⚠️ 关闭弹层必须释放缩略图

  弹层的生命周期比页面短得多（一开一关就是一轮），
  `disposeThumbCache` 不跑就是每开一次泄漏一整页原图（最坏 220MB）。
  这一条是本组件最容易漏的：page 级卸载有 `onUnmounted` 兜着，
  弹层级只能靠 watch 那个 visible。
-->
<template>
  <el-dialog v-model="visible" :title="t('assetPicker.title')" width="800px" class="ap-dialog" @open="onOpen">
    <!-- 三个筛选条件一行：名称 / 类型 / 资源ID。窄屏（<900px）下 flex-wrap 换行，
         不会把 ID 框挤出弹窗 —— 那样用户会以为筛选不存在。 -->
    <div class="ap-filters">
      <el-input v-model="keyword" :placeholder="t('assets.namePlaceholder')" clearable class="ap-search"
                @keyup.enter="search()" @clear="search()" />
      <el-select v-model="kindFilter" class="ap-kind" @change="search()">
        <el-option v-for="o in ASSET_KIND_OPTIONS" :key="o.value" :label="t(o.labelKey)" :value="o.value" />
      </el-select>
      <el-input v-model="assetIdRaw" :placeholder="t('assets.idPlaceholder')" clearable class="ap-id"
                @keyup.enter="search()" @clear="search()" />
    </div>
    <p v-if="idError" class="ap-err" data-testid="ap-id-error">{{ idError }}</p>
    <!-- `row-key="id"` 不是可选项，是**筛选能正确工作的前提**（实测踩出来的）。
         el-table 缺 row-key 时按**数组下标**识别行：`?asset_id=6` 筛出 1 行后
         再筛 `?asset_id=1`，下标 0 的那行被复用成新数据，但 DOM 节点没重建，
         结果停在上一帧 —— 界面上是「筛了没反应」，请求其实每次都发出去了。
         资源库页一直有 row-key="id"，只有这个弹窗漏了。 -->
    <div class="ap-table-wrap">
    <el-table :data="items" v-loading="loading" border height="100%"
              row-key="id" @row-click="onPick" highlight-current-row>
      <el-table-column label="" width="56">
        <template #default="{ row }">
          <img v-if="thumbUrlForRow(row.id) && isPreviewableImageMime(row.mime)"
               class="ap-thumb" :src="thumbUrlForRow(row.id)" :alt="row.name" loading="lazy" />
          <!-- url 型的图标：悬浮显示**完整** URL。
               ⚠️ 包一层 `<span>` 不是装饰：`el-icon` 是组件根节点，一旦被谁加上
               `pointer-events: none`（或将来换图标组件时带上），tooltip 的
               mouseenter 收不到就**静默不弹且不报错** —— 这种失败最难查。
               span 是「能收到鼠标事件」的结构性保证。
               ⚠️ **故意不做成链接**：这个弹窗里点击整行 = 选中资源并插入引用，
               要加链接目标就得 @click.stop 挡误触（漏了 stop → 点图标变成选中，
               stop 位置写错 → 图标点不动），多一个出错面且没有对应的收益。 -->
          <el-tooltip v-else-if="row.kind === 'url'" placement="top" :show-after="200"
                      popper-class="ap-url-tip">
            <span class="ap-url-icon"><el-icon :size="20"><LinkIcon /></el-icon></span>
            <template #content>{{ row.url }}</template>
          </el-tooltip>
          <el-icon v-else><Document /></el-icon>
        </template>
      </el-table-column>
      <el-table-column prop="name" :label="t('assets.fieldName')" min-width="160" />
      <!--
        就是这一整串。与资源库页同一份实现（AssetRefCell），不各写一份。
        宽度 136 = 10 位 id 整串不截断的理由见 AssetLibraryView 同列注释。
      -->
      <el-table-column :label="t('assets.idPlaceholder')" width="136">
        <template #default="{ row }"><AssetRefCell :id="row.id" /></template>
      </el-table-column>
      <el-table-column :label="t('assets.colKind')" width="110">
        <template #default="{ row }">
          <el-tag size="small" :type="row.kind === 'upload' ? 'success' : 'warning'">
            {{ row.kind === 'upload' ? t('assets.kindUpload') : t('assets.kindUrl') }}
          </el-tag>
        </template>
      </el-table-column>
      <el-table-column prop="mime" :label="t('assets.colFormat')" width="110" show-overflow-tooltip>
        <!-- ⚠️ 必须用 slot 而不是 `prop="mime"`：URL 型资源的 mime **恒为**
             `application/octet-stream` —— 后端 `create_url_asset` 硬编码，
             注释写明「URL 型不存字节，mime 没有嗅探依据，绝不按扩展名推断」。
             直接渲染 row.mime 等于**把一个没有依据的值当事实展示**，比不显示更糟
             （用户会以为那就是对方的 Content-Type）。所以这一列对 url 型显示 `—`，
             与同一行的「大小」列同一口径（那里也是 url 型给 `—`）。 -->
        <template #default="{ row }">
          {{ row.kind === 'url' ? '—' : row.mime }}
        </template>
      </el-table-column>
      <el-table-column :label="t('assets.colSize')" width="96">
        <template #default="{ row }">
          {{ row.kind === 'url' ? '—' : formatBytes(row.size_bytes) }}
        </template>
      </el-table-column>
      <!-- ref_count 的语义是「**有几份响应模板引用了它**」，不是引用次数 -->
      <el-table-column :label="t('assets.colRefs')" width="76">
        <template #default="{ row }">{{ row.ref_count ?? 0 }}</template>
      </el-table-column>
    </el-table>
    </div>
    <div class="ap-foot">
      <span class="ap-total">{{ t('assetPicker.total', { n: total }) }}</span>
      <el-pagination small layout="prev, pager, next" :total="total" :page-size="PAGE_SIZE"
                     :current-page="page" @current-change="goPage" />
    </div>
    <p class="ap-hint">{{ t('assetPicker.hintPrefix') }} <code>asset:&lt;{{ t('assets.idPlaceholder') }}&gt;</code> {{ t('assetPicker.hintSuffix') }}</p>
  </el-dialog>
</template>

<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
// ⚠️ `Link` 在 setup 里起别名 LinkIcon，模板里用 `<LinkIcon />` 而不是 `<link />`：
// `link` 是 HTML 原生 **void 标签**，Vue 编译器不把它当组件解析 —— 渲染成空元素，
// 而 `vue-tsc` 与 `vite build` **都不报错**（本项目已踩过这个坑）。
// 这个坑只对**与原生标签同名**的组件名成立，`document` / `picture` 不受影响。
import { Link as LinkIcon, Document } from '@/components/icons'
import {
  listAssets,
  fetchAssetBlob,
  formatBytes,
  PAGE_SIZE,
  type Asset,
} from '@/api/assets'
import {
  assetKindParam,
  ASSET_KIND_OPTIONS,
  cacheThumbBytes,
  createThumbCache,
  disposeThumbCache,
  evictThumbs,
  isPreviewableImageMime,
  parseAssetIdFilter,
  thumbLimiter,
  thumbUrlFor,
  THUMB_BYTES_BUDGET as THUMB_BUDGET,
  THUMB_COUNT_MAX,
  type ThumbCache,
} from '@/utils/assetLibrary'
import { useAssistantOverlay } from '@/composables/useAssistantOverlay'
import { onAssistantApplied, shouldReloadAssets } from '@/utils/assistantApplied'
import AssetRefCell from './AssetRefCell.vue'

const { t } = useI18n()

const visible = defineModel<boolean>({ default: false })
const props = defineProps<{ projectId: string }>()
const emit = defineEmits<{ (e: 'pick', asset: Asset): void }>()
useAssistantOverlay(() => visible.value, 'asset-picker')

const items = ref<Asset[]>([])
const total = ref(0)
const page = ref(1)
const keyword = ref('')
const loading = ref(false)

/* 筛选---------- */
/** 类型筛选。空串 = 不过滤（不是「什么都不返回」，那会被当成 bug 报上来） */
const kindFilter = ref<'' | 'upload' | 'url'>('')
/** ID 输入框的**原始**字符串：单独存是因为校验要针对用户实际敲的东西 */
const assetIdRaw = ref('')
/** 校验通过、真正发给后端的 id。null = 不过滤 */
const assetIdFilter = ref<string | null>(null)
const idError = ref('')

let cache: ThumbCache = createThumbCache()
const keepIds = new Set<string>()

function readIdFilter(): string | null | undefined {
  const res = parseAssetIdFilter(assetIdRaw.value)
  if (!res.ok) {
    idError.value = res.message
    return undefined
  }
  idError.value = ''
  return res.value
}

async function search() {
  const id = readIdFilter()
  if (id === undefined) return
  assetIdFilter.value = id
  page.value = 1
  await load(1)
}

function goPage(p: number) {
  // 翻页也走一遍校验：用户可能先搜成功了、再把 ID 改成非法值然后点下一页。
  // 那时若照发，上一页的结果会带着一个**根本没生效**的筛选条件显示出来。
  const id = readIdFilter()
  if (id === undefined) return
  assetIdFilter.value = id
  load(p)
}

let pickerLoadSeq = 0
async function load(p: number) {
  if (!props.projectId) return
  const seq = ++pickerLoadSeq
  loading.value = true
  let target = Math.max(1, Math.floor(p))
  const query = {
    keyword: keyword.value,
    kind: assetKindParam(kindFilter.value),
    assetId: assetIdFilter.value,
  }
  try {
    let { data } = await listAssets(props.projectId, { page: target, ...query })
    if (data.items.length === 0 && target > 1) {
      target -= 1
      ;({ data } = await listAssets(props.projectId, { page: target, ...query }))
    }
    if (seq !== pickerLoadSeq) return
    page.value = target
    items.value = data.items
    total.value = data.total
    keepIds.clear()
    for (const a of data.items) keepIds.add(a.id)
    // 换页后先回收上一页的缩略图，再按需预取本页 —— 否则两页叠加
    // 会超过预算，而预取本来就只需要当前页
    const stale = evictThumbs(cache, { budgetBytes: THUMB_BUDGET, countMax: THUMB_COUNT_MAX })
    for (const gone of stale) URL.revokeObjectURL(gone.url)
    prefetch(data.items)
  } catch {
    if (seq !== pickerLoadSeq) return
    items.value = []
    total.value = 0
  } finally {
    if (seq === pickerLoadSeq) loading.value = false
  }
}

function prefetch(list: Asset[]) {
  for (const a of list) {
    if (a.kind !== 'upload') continue                       // URL 型只有地址，没有字节
    if (!isPreviewableImageMime(a.mime)) continue          // 非位图不出缩略图（也不建 URL）
    if (thumbUrlFor(cache, a.id) !== undefined) continue
    void thumbLimiter.run(async () => {
      await cacheThumbBytes(
        cache, a.id,
        // fetchAssetBlob 回的是 AxiosResponse，要的是 .data（Blob）——
        // 直接传它会让 createObjectURL 拿到一个「不是 Blob」的对象
        async () => (await fetchAssetBlob(props.projectId, a.id)).data,
        { createUrl: (b) => URL.createObjectURL(b), revokeUrl: (u) => URL.revokeObjectURL(u) },
        { budgetBytes: THUMB_BUDGET, countMax: THUMB_COUNT_MAX, keepIds },
      )
      // 渲染层读的是普通对象 cache（不是响应式），所以每次预取完都要
      // bump 一下让模板重算 —— 否则新到的那格永远是占位图标。
      // 淘汰也顺带在这里重算：被 revoke 的 URL 必须从已渲染的格里消失。
      bumpThumbTick()
    })
  }
}

/** 缩略图增删的信号量：缓存是普通对象不是响应式，模板要靠它重渲染 */
const thumbTick = ref(0)
function bumpThumbTick() { thumbTick.value += 1 }
function thumbUrlForRow(id: string): string | undefined {
  void thumbTick.value   // 建立依赖：tick 变则重算
  return thumbUrlFor(cache, id)
}

function onPick(row: Asset) {
  emit('pick', row)
  visible.value = false
}

function onOpen() {
  // 每次打开都从第一页重新查 —— 上次的筛选不该悄悄留着。
  // 四个都要重置：漏掉任何一个，用户会看到「上次筛出来的结果」却毫无提示。
  keyword.value = ''
  kindFilter.value = ''
  assetIdRaw.value = ''
  assetIdFilter.value = null
  idError.value = ''
  load(1)
}

let pickerEpoch = 0
let pickerReloadQueued = false
let stopAssistantApplied: (() => void) | null = null

onMounted(() => {
  stopAssistantApplied = onAssistantApplied((detail) => {
    if (!shouldReloadAssets(detail, props.projectId)) return
    if (!visible.value || pickerReloadQueued) return
    pickerReloadQueued = true
    const epoch = pickerEpoch
    const pid = props.projectId
    queueMicrotask(() => {
      pickerReloadQueued = false
      if (epoch !== pickerEpoch || !visible.value || props.projectId !== pid) return
      void load(page.value)
    })
  })
})

// 关掉弹层即释放：否则「一开一关」就是一轮泄漏（一页最坏 220MB）
watch(visible, (v) => {
  if (!v) {
    pickerEpoch += 1
    pickerReloadQueued = false
    for (const gone of disposeThumbCache(cache)) URL.revokeObjectURL(gone.url)
    cache = createThumbCache()
  }
})
watch(() => props.projectId, () => {
  pickerEpoch += 1
  pickerReloadQueued = false
})
onBeforeUnmount(() => {
  pickerEpoch += 1
  pickerReloadQueued = false
  stopAssistantApplied?.()
  stopAssistantApplied = null
  for (const gone of disposeThumbCache(cache)) URL.revokeObjectURL(gone.url)
})

</script>

<style scoped>
/* 筛选栏：名称输入自适应占满余量，另两个定宽。窄屏换行而不是把 ID 框挤出去。 */
.ap-filters {
  display: flex;
  gap: 8px;
  margin-bottom: 8px;
  flex-wrap: wrap;
  align-items: center;
}
.ap-search { flex: 1 1 220px; min-width: 0; }
.ap-kind { flex: 0 0 118px; }
.ap-id { flex: 0 0 176px; }
/* 错误提示占独立一行，不挤动表格 —— 表格在跳动会让「哪行被筛掉了」更难判断 */
.ap-err {
  margin: 0 0 8px;
  font-size: 12px;
  color: var(--mp-color-danger, #f56c6c);
}
.ap-thumb { width: 32px; height: 32px; object-fit: cover; border-radius: 4px; }
/* url 型图标的触发壳：撑满行高让小图标也有个稳定的悬浮热区，
   且**保证**鼠标事件落在普通 span 上而不是 el-icon（见模板里的注释） */
.ap-url-icon { display: inline-flex; align-items: center; cursor: help; }

/* ── URL tooltip 的 popper ──────────────────────────────────────────────
   ⚠️ 必须 `:global`：popper 被 teleport 到 body 下，scoped 的 data 属性选择器
   够不到它 —— 写在 scoped 里**会静默失效**（不报错，只是长 URL 又变回一条
   被截断的黑条）。同类先例：其它 teleport 浮层的 :global 写法。
   字体栈与 TemplateEditor / MatchCondRow / AssetRefCell 同一份：同一段 URL 在
   两个界面长得不一样，用户会以为是两样东西。（仓库没有全局等宽类，.mono 是
   ProjectListView 的 scoped，用不了。） */
:global(.el-popper.ap-url-tip) {
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  /* content-box 默认会让 padding 把实际宽度撑破 max-width（实测 460>440） */
  box-sizing: border-box;
  max-width: min(460px, calc(100vw - 24px));
  /* 极长 URL 不至于高过视口；滚动仍可读、可选中 */
  max-height: 40vh;
  overflow: auto;
  line-height: 1.5;
  font-size: 12px;
  /* ⚠️ 必须是 `break-all` 而不是 `break-word`：`el-popper` 自带的是
     `overflow-wrap: break-word`，它只在**有空格处**断，而 URL 通常一整段没有
     空格 → 结果横向溢出、还是看不全。这一条是「长 URL 必须能看完」的关键。 */
  word-break: break-all;
  /* 鼠标要能进得去、选中、复制。默认 enterable=true 只保证 popper 不消失，
     选中与否还得显式写出来 —— 将来谁给全局加 user-select: none 就废了。 */
  user-select: text;
  cursor: text;
}
:global(.ap-dialog) {
  height: min(620px, calc(100vh - 48px));
  height: min(620px, calc(100dvh - 48px));
}
:global(.ap-dialog .el-dialog__body) {
  display: flex;
  flex-direction: column;
  overflow: hidden;
}
.ap-table-wrap {
  flex: 1 1 auto;
  min-height: 180px;
  overflow: hidden;
}
.ap-table-wrap :deep(.el-table) {
  min-width: 0;
}
.ap-foot { flex: none; display: flex; align-items: center; justify-content: space-between; margin-top: 8px; }
.ap-total { font-size: 12px; color: var(--mp-color-text-secondary); }
.ap-hint { flex: none; font-size: 12px; color: var(--mp-color-text-secondary); margin: 8px 0 0; }
.ap-hint code { background: var(--mp-color-bg-soft); padding: 0 4px; border-radius: 3px; }
</style>
