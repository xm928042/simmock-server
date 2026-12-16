/**
 * 资源库（utils/assetLibrary.ts）：日志预览准入、指纹提示、跳转提示、
 * fetch 失败话术、批量上传汇总、资源 ID / 类型筛选。
 *
 * ⚠️ `assetBodyHint` 里的 `<` 用 `{'<'}`
 * 包住：裸 `<` 在 vue-i18n 里是 HTML 片段语法（虽然纯文本里一般能过，
 * 但 `asset:<资源ID>` 这种紧贴中文的形态会触发解析异常）。
 */
export default {
  // ---- 日志预览准入 ----
  logGateNoExample: '该条日志没有关联响应模板（未命中，或模板已被删除），无法预览',
  logGateNoProject: '拿不到所属项目，无法定位响应模板',

  // ---- 指纹（sha256）核对 ----
  shaChanged: '图已变更（这是当前版本）',
  shaUnknownNoDigest: '无法核对是否变更（当前环境不支持计算指纹）',
  shaUnknownNoBaseline: '无法核对是否变更（这条日志没有可比对的指纹）',
  shaUnknownDirtyBaseline: '无法核对是否变更（日志里的指纹格式异常）',
  shaUnknownShortDigest: '无法核对是否变更（当前内容的指纹异常）',
  shaUnknown: '无法核对是否变更',

  // ---- 跳转提示 ----
  redirectWithUrl: '响应发生了跳转，下面显示的是跳转终点的内容：{url}',
  redirectPlain: '响应发生了跳转，下面显示的是跳转终点的内容',

  // ---- fetch 失败（不出现英文异常类名） ----
  fetchFailedNetwork:
    '请求失败：浏览器没有收到响应。若该响应跳转到外部地址，可能是浏览器跨站策略拦截，或目标站点不可达。',
  fetchFailedOther: '请求失败：浏览器没有收到响应。',

  // ---- 批量上传汇总 ----
  uploadDone: '已上传 {n} 个文件',
  uploadDonePrefix: '成功 {n} 个，',
  uploadFailed: '{fail} 个上传失败：{list}',
  uploadFailureItem: '{file}（{reason}）',
  uploadMore: '；另有 {n} 个失败',

  // ---- 正文形态 ----
  assetBodyHint: '正文不是 asset:{\'<\'}资源ID> 形态，保存后取不到资源；可点卡片上的「从资源库选择」或「手动填写 ID」',
  assetBodyBadIdHint: '资源 ID 格式无效（需为合法 UUID 或资源标识）；保存后取不到资源',

  // ---- 筛选 ----
  idInvalid: '资源 ID 格式无效（请输入完整 UUID、前缀或资源标识）',
  kindAll: '全部类型',
  kindUpload: '本地上传',
  kindUrl: '外部链接',
}
