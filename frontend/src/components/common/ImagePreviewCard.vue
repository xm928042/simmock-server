<!--
  图片/资源响应预览卡（规格 §8）。

  字节来自 `/examples/{id}/image`，也就是**从库里那份 response_body 现取现解码**：

  - **未保存的草稿看不到预览**（端点读的不是编辑器里的内容）→ 有未保存改动时
    置灰并说明原因，而不是显示一张「旧的但看起来对」的图骗用户。
  - 调用日志的「查看图片」复用同一条端点，所以那里显示的是**当前**内容而非
    历史快照（日志不存 base64 全文）—— 文案里写明这一点。
  - 附件类资源（PDF 等）**不内联渲染**，只给下载入口。判定用白名单而不是
    `mime.startsWith('image/')`：前缀判定会把 `image/svg+xml` 划进「可渲染」
    那一侧，而 nosniff 不阻止浏览器执行 SVG 里的 `<script>`。这一条在
    `utils/assetLibrary.ts` 的 `isPreviewableImageMime`，与后端
    `asset_store.is_bitmap_mime` 同一个集合（六个位图 mime）。

  objectURL 生命周期走 `createObjectUrlHolder`（同文件）：加载期间切换
  example / 组件卸载时，在途请求回来的 url 必须**就地 revoke**，否则每切一次
  泄漏一个 Blob（内联图片虽小，资源可达 11MB）。
-->
<template>
  <div class="ipc">
    <!-- 未保存：不发请求。端点读的是库里那份，看了也是旧的 -->
    <div v-if="!exampleId" class="ipc-tip">保存后可预览</div>
    <div v-else-if="dirty" class="ipc-tip">有未保存的改动，保存后才能预览</div>
    <template v-else-if="loading">
      <el-skeleton :rows="2" animated />
    </template>
    <div v-else-if="error" class="ipc-tip ipc-tip--err">{{ error }}</div>
    <!-- URL 型：只回指针，平台不代抓（服务端永不请求那个地址） -->
    <template v-else-if="externalUrl">
      <div class="ipc-tip">该响应跳转到外部地址（平台不抓取）</div>
      <a class="ipc-link" :href="externalUrl" target="_blank" rel="noopener noreferrer">
        {{ externalUrl }}
      </a>
    </template>
    <template v-else-if="objectUrl">
      <img v-if="renderable" :src="objectUrl" class="ipc-img" :alt="alt" />
      <div v-else class="ipc-tip">
        附件类响应，不内联渲染
        <a class="ipc-link" :href="objectUrl" :download="downloadName">下载</a>
      </div>
      <p v-if="meta" class="ipc-meta">{{ meta }}</p>
    </template>
    <div v-else class="ipc-tip">暂无可预览的内容</div>
  </div>
</template>

<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue'
import { fetchExampleImage, exampleImageErrorText } from '@/api/assetImage'
import { formatBytes } from '@/api/assets'
import {
  createObjectUrlHolder,
  isPreviewableImageMime,
  readExampleImagePayload,
} from '@/utils/assetLibrary'

const props = defineProps<{
  projectId: string
  /** 未保存的草稿拿不到（端点读的是库里那份）→ 传 null / undefined */
  exampleId: string | null | undefined
  /** 有未保存改动时置灰：预览会是旧的 */
  dirty?: boolean
  /** `<img>` 的 alt，同时用作下载文件名 */
  alt?: string
}>()

const holder = createObjectUrlHolder({
  createUrl: (b: Blob) => URL.createObjectURL(b),
  revokeUrl: (u: string) => URL.revokeObjectURL(u),
})
const objectUrl = ref('')
const loading = ref(false)
const error = ref('')
const externalUrl = ref('')
const mime = ref('')
const size = ref(0)

const renderable = computed(() => isPreviewableImageMime(mime.value))
const downloadName = computed(() => props.alt || 'download')
const meta = computed(() =>
  mime.value ? `${mime.value} · ${formatBytes(size.value)}` : '',
)

function reset() {
  holder.release()
  objectUrl.value = ''
  mime.value = ''
  size.value = 0
  externalUrl.value = ''
}

async function load() {
  reset()
  error.value = ''
  if (!props.exampleId || props.dirty) return
  // begin() 返回本次的接管凭据：期间若又发起一次加载或组件卸载，旧的在途
  // 请求回来就会被判过期、就地 revoke（而不是覆盖当前的 url 造成泄漏）。
  const ticket = holder.begin()
  loading.value = true
  try {
    const { data } = await fetchExampleImage(props.projectId, props.exampleId)
    const payload = await readExampleImagePayload(data)
    if (!holder.isCurrent(ticket)) return   // 已被更新的请求或卸载取代
    if (payload.kind === 'url') {
      externalUrl.value = payload.url
      return
    }
    // ⚠️ createObjectURL 只吃 Blob。上游给的不是 Blob 时它会抛，而那个抛点若在
    // try 之外就是 unhandledrejection —— 预览卡永远空着、连错误都看不到。
    if (!(payload.blob instanceof Blob)) throw new TypeError('预览响应不是 Blob')
    mime.value = payload.blob.type || ''
    size.value = payload.blob.size
    objectUrl.value = holder.adopt(ticket, payload.blob)
  } catch (e) {
    if (!holder.isCurrent(ticket)) return
    error.value = await exampleImageErrorText(e, '预览不可用')
  } finally {
    // 只有仍是当前的那一次才收尾：过期请求改状态会把新请求的 loading 抹掉
    if (holder.isCurrent(ticket)) loading.value = false
  }
}

// 监 exampleId 与 dirty 两个：切响应要重取，改成未保存要置灰（反之亦然）
watch(() => [props.exampleId, props.dirty], load, { immediate: true })
// ⚠️ 卸载时**两个都要调，但先后无所谓**（这一点是实测结论，不是设计意图）：
//   - 只调 `dispose()` 会**泄漏当前那张图** —— dispose 按设计不 revoke
//     （它无法判断那些 url 是否还在被渲染），所以 release 不能漏。
//   - 但「必须先 release 再 dispose、顺序不能换」是**过度声称**：实测
//     `dispose()` 不清 live 引用，两者对 live 正交，先 dispose 也照样回收。
//     依据见 `utils/assetLibrary.ts` 的 `createObjectUrlHolder` docstring。
//     （原注释在这里写死了顺序，与那份 docstring 的实测结论矛盾 —— 注释
//     之间的矛盾比注释缺失更费时间，因为它会让人不敢改任一处。）
// 这条路径没有单元测试守着（仓库无 jsdom），所以它写在这里而不是只存在于 commit 里。
onBeforeUnmount(() => {
  holder.release()
  holder.dispose()
})
</script>

<style scoped>
.ipc { padding: 8px 0; }
.ipc-img {
  max-width: 100%;
  max-height: 320px;
  object-fit: contain;
  border: 1px solid var(--mp-color-border-light, #eef0f3);
  border-radius: 4px;
  background: var(--mp-color-bg-card);
}
.ipc-tip { font-size: 12px; color: #909399; }
.ipc-tip--err { color: var(--mp-color-danger); word-break: break-all; }
.ipc-meta { font-size: 12px; color: #909399; margin: 6px 0 0; }
.ipc-link { color: var(--el-color-primary, #409eff); word-break: break-all; }
</style>
