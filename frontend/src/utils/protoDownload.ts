/**
 * gRPC `.proto` 资产筛选、接口聚合、词法级动态裁剪、安全路径消毒与纯 TS 无压缩 PKZIP 打包工具。
 *
 * 保持纯函数实现（无 Vue / DOM 强耦合），供 Node 单测直接验证。
 */
import type { ApiItem } from '../api/apis.ts'
import type { Asset } from '../api/assets.ts'

export interface ProtoLinkedApi {
  id: string
  name: string
  label: string
  service: string
  methodName: string
  useReflection: boolean
}

export interface ProtoAssetEntry {
  asset: Asset
  isCurrent: boolean
  apis: ProtoLinkedApi[]
}

export interface ProtoSelectionState {
  apiIds: string[]
  standaloneAssetIds: string[]
}

export interface ProtoDownloadPlanItem {
  asset: Asset
  selectedApis: ProtoLinkedApi[]
  prune: boolean
}

export interface PruneProtoTarget {
  service: string
  methodName: string
}

export interface PruneProtoResult {
  content: string
  pruned: boolean
  matchedCount: number
  removedCount: number
}

export interface ZipEntryInput {
  path: string
  data: Uint8Array
}

export interface ResolvedProtoDependency {
  asset: Asset
  zipPath: string
  requiredBy: string[]
  importedAs: string[]
}

export interface ProtoInlineDepInput {
  asset: Asset
  zipPath: string
  source: string
  importedAs: string[]
}

export interface InlineProtoBundleResult {
  inlined: boolean
  content: string
  inlinedPaths: string[]
  fallbackReason?: string
}

export interface ResolvedProtoDownloadFile {
  asset: Asset
  selectedApis: ProtoLinkedApi[]
  pruned: boolean
  keptCount: number
  inlined: boolean
  inlinedPaths: string[]
  contentText: string | null
  entryPath: string
}

export interface BatchProtoDownloadPlanResult {
  files: ResolvedProtoDownloadFile[]
  fallbackDeps: ResolvedProtoDependency[]
  inlinedDepPaths: string[]
  missingImports: string[]
  zipPathOverrides: Record<string, string>
}

export interface ProtoDependencyResolution {
  dependencies: ResolvedProtoDependency[]
  zipPathOverrides: Record<string, string>
  missingImports: string[]
}

export interface ResolveProtoImportMatch {
  asset: Asset
  zipPath: string
}

/** 仅允许已上传（非外链 url）的 `.proto` 资产进入下载列表。 */
export function isDownloadableProtoAsset(
  asset: Pick<Asset, 'kind' | 'filename' | 'mime_type' | 'mime'>,
): boolean {
  if (asset.kind === 'url') return false
  const filename = (asset.filename || '').toLowerCase()
  const mime = (asset.mime_type || asset.mime || '').toLowerCase()
  return filename.endsWith('.proto') || mime.includes('proto')
}

/** 匹配 `grpc_spec.proto_asset_key` 与资产字段（与 GrpcSpecBar / ApiDetailView 同口径）。 */
export function matchesProtoAssetKey(
  asset: Pick<Asset, 'asset_key' | 'filename' | 'name' | 'relative_path'>,
  key: string | null | undefined,
): boolean {
  const needle = (key || '').trim()
  if (!needle) return false
  return (
    (asset.asset_key || '').trim() === needle
    || (asset.filename || '').trim() === needle
    || (asset.relative_path || '').trim() === needle
    || (asset.name || '').trim() === needle
  )
}

function normalizeProtoServiceName(raw: string | null | undefined): string {
  return (raw || '').trim().replace(/^\/+/, '').replace(/^\.+/, '')
}

function resolveApiServiceAndMethod(api: ApiItem): { service: string; methodName: string } {
  let service = normalizeProtoServiceName(api.grpc_spec?.service)
  let methodName = (api.grpc_spec?.method_name || '').trim().replace(/^\/+/, '')
  if (!service || !methodName) {
    const trimmedPath = (api.path || '').trim().replace(/^\/+/, '')
    const slashIdx = trimmedPath.indexOf('/')
    if (slashIdx > 0) {
      const pathSvc = normalizeProtoServiceName(trimmedPath.slice(0, slashIdx))
      const pathMethod = trimmedPath.slice(slashIdx + 1).trim()
      if (!service && pathSvc) service = pathSvc
      if (!methodName && pathMethod && !pathMethod.includes('/')) methodName = pathMethod
    }
  }
  return { service, methodName }
}

function grpcApiDisplayLabel(api: ApiItem, service: string, methodName: string): string {
  if (service && methodName) return `${service}/${methodName}`
  const path = (api.path || '').trim()
  if (path) return path
  return (api.name || '').trim() || api.id
}

/**
 * 过滤可下载 `.proto` 资产并聚合其关联的 gRPC 接口；
 * 当前接口关联的 `.proto` 置顶，其余按文件名升序排列。
 */
export function buildProtoAssetEntries(
  assets: readonly Asset[],
  apis: readonly ApiItem[],
  currentProtoKey?: string | null,
): ProtoAssetEntry[] {
  const protoAssets = assets.filter(isDownloadableProtoAsset)
  const grpcApis = apis.filter((api) => String(api.protocol || '').toLowerCase() === 'grpc')
  const key = (currentProtoKey || '').trim()

  const entries: ProtoAssetEntry[] = protoAssets.map((asset) => {
    const linked: ProtoLinkedApi[] = []
    for (const api of grpcApis) {
      const apiProtoKey = (api.grpc_spec?.proto_asset_key || '').trim()
      if (!apiProtoKey || !matchesProtoAssetKey(asset, apiProtoKey)) continue
      const { service, methodName } = resolveApiServiceAndMethod(api)
      const label = grpcApiDisplayLabel(api, service, methodName)
      linked.push({
        id: api.id,
        name: (api.name || '').trim() || label,
        label,
        service,
        methodName,
        useReflection: api.grpc_spec?.use_reflection === true,
      })
    }
    linked.sort((a, b) => a.label.localeCompare(b.label))
    return {
      asset,
      isCurrent: Boolean(key) && matchesProtoAssetKey(asset, key),
      apis: linked,
    }
  })

  entries.sort((a, b) => {
    if (a.isCurrent !== b.isCurrent) return a.isCurrent ? -1 : 1
    const byName = (a.asset.filename || a.asset.name || '').localeCompare(
      b.asset.filename || b.asset.name || '',
    )
    if (byName !== 0) return byName
    return a.asset.id.localeCompare(b.asset.id)
  })
  return entries
}

/** 计算旧版整文件默认预选 ID 集合（保留兼容与既有单测）。 */
export function defaultSelectedProtoIds(entries: readonly ProtoAssetEntry[]): string[] {
  const currentIds = entries.filter((e) => e.isCurrent).map((e) => e.asset.id)
  if (currentIds.length > 0) return currentIds
  if (entries.length === 1) return [entries[0].asset.id]
  return []
}

/** 计算「文件 → 接口」两级勾选弹窗的默认选中状态。 */
export function defaultSelectionState(
  entries: readonly ProtoAssetEntry[],
  currentApiId?: string | null,
): ProtoSelectionState {
  const targetApiId = (currentApiId || '').trim()
  if (targetApiId) {
    for (const entry of entries) {
      if (entry.apis.some((api) => api.id === targetApiId)) {
        return { apiIds: [targetApiId], standaloneAssetIds: [] }
      }
    }
  }

  const currentEntries = entries.filter((e) => e.isCurrent)
  if (currentEntries.length > 0) {
    const apiIds: string[] = []
    const standaloneAssetIds: string[] = []
    for (const entry of currentEntries) {
      if (entry.apis.length > 0) {
        for (const api of entry.apis) apiIds.push(api.id)
      } else {
        standaloneAssetIds.push(entry.asset.id)
      }
    }
    return { apiIds, standaloneAssetIds }
  }

  const allApiIds = entries.flatMap((e) => e.apis.map((a) => a.id))
  const allStandaloneIds = entries.filter((e) => e.apis.length === 0).map((e) => e.asset.id)
  if (allApiIds.length + allStandaloneIds.length === 1) {
    return { apiIds: allApiIds, standaloneAssetIds: allStandaloneIds }
  }
  return { apiIds: [], standaloneAssetIds: [] }
}

/** 根据用户勾选的接口与公共依赖文件生成下载计划。 */
export function buildProtoDownloadPlan(
  entries: readonly ProtoAssetEntry[],
  selectedApiIds: ReadonlySet<string>,
  selectedStandaloneAssetIds: ReadonlySet<string>,
): ProtoDownloadPlanItem[] {
  const plan: ProtoDownloadPlanItem[] = []
  for (const entry of entries) {
    if (entry.apis.length > 0) {
      const selectedApis = entry.apis.filter((api) => selectedApiIds.has(api.id))
      if (selectedApis.length === 0) continue
      plan.push({
        asset: entry.asset,
        selectedApis,
        prune: selectedApis.length < entry.apis.length,
      })
    } else if (selectedStandaloneAssetIds.has(entry.asset.id)) {
      plan.push({
        asset: entry.asset,
        selectedApis: [],
        prune: false,
      })
    }
  }
  return plan
}

// ---- 词法级 `.proto` 动态裁剪器（支持注释、字符串转义、嵌套花括号与多 service） ----

interface ProtoToken {
  text: string
  start: number
  end: number
}

function skipWhitespaceAndComments(src: string, idx: number): number {
  const n = src.length
  let i = idx
  while (i < n) {
    const ch = src[i]
    if (ch === ' ' || ch === '\t' || ch === '\r' || ch === '\n') {
      i += 1
      continue
    }
    if (ch === '/' && i + 1 < n && src[i + 1] === '/') {
      i += 2
      while (i < n && src[i] !== '\n') i += 1
      continue
    }
    if (ch === '/' && i + 1 < n && src[i + 1] === '*') {
      i += 2
      while (i + 1 < n && !(src[i] === '*' && src[i + 1] === '/')) i += 1
      i = i + 1 < n ? i + 2 : n
      continue
    }
    break
  }
  return i
}

function skipStringLiteral(src: string, idx: number): number {
  const quote = src[idx]
  let i = idx + 1
  const n = src.length
  while (i < n) {
    const ch = src[i]
    if (ch === '\\') {
      i += 2
      continue
    }
    if (ch === quote) return i + 1
    i += 1
  }
  return n
}

function isIdentChar(ch: string): boolean {
  return (
    (ch >= 'a' && ch <= 'z')
    || (ch >= 'A' && ch <= 'Z')
    || (ch >= '0' && ch <= '9')
    || ch === '_'
    || ch === '.'
  )
}

function readNextToken(src: string, idx: number): ProtoToken | null {
  const start = skipWhitespaceAndComments(src, idx)
  if (start >= src.length) return null
  const ch = src[start]
  if (ch === '"' || ch === "'") {
    const end = skipStringLiteral(src, start)
    return { text: src.slice(start, end), start, end }
  }
  if (isIdentChar(ch)) {
    let end = start + 1
    while (end < src.length && isIdentChar(src[end])) end += 1
    return { text: src.slice(start, end), start, end }
  }
  return { text: ch, start, end: start + 1 }
}

/** 扫描成对花括号 `{ ... }`，返回闭合 `}` 之后的索引；未闭合返回 `-1`。 */
function findMatchingBraceEnd(src: string, openBraceIdx: number): number {
  let depth = 0
  let i = openBraceIdx
  while (i < src.length) {
    const tok = readNextToken(src, i)
    if (!tok) return -1
    if (tok.text === '{') depth += 1
    else if (tok.text === '}') {
      depth -= 1
      if (depth === 0) return tok.end
    }
    i = tok.end
  }
  return -1
}

/** 扩展删除区间以吃掉同行前导空白与尾部单个换行符，避免残留空行或缩进。 */
function expandRangeToWholeLine(src: string, start: number, end: number): [number, number] {
  let s = start
  let lineStart = start
  while (lineStart > 0 && src[lineStart - 1] !== '\n') lineStart -= 1
  if (/^[ \t]*$/.test(src.slice(lineStart, start))) {
    s = lineStart
  }
  let e = end
  if (e < src.length && src[e] === '\r' && src[e + 1] === '\n') {
    e += 2
  } else if (e < src.length && src[e] === '\n') {
    e += 1
  }
  return [s, e]
}

interface ParsedRpc {
  methodName: string
  start: number
  end: number
}

interface ParsedService {
  serviceName: string
  start: number
  end: number
  rpcs: ParsedRpc[]
}

function parseServiceRpcs(src: string, bodyStart: number, bodyEnd: number): ParsedRpc[] {
  const rpcs: ParsedRpc[] = []
  let i = bodyStart
  while (i < bodyEnd) {
    const tok = readNextToken(src, i)
    if (!tok || tok.start >= bodyEnd) break
    if (tok.text === '{') {
      const closeEnd = findMatchingBraceEnd(src, tok.start)
      if (closeEnd < 0) break
      i = closeEnd
      continue
    }
    if (tok.text === 'rpc') {
      const nameTok = readNextToken(src, tok.end)
      if (!nameTok || nameTok.start >= bodyEnd) break
      let stmtEnd = -1
      let cursor = nameTok.end
      while (cursor < bodyEnd) {
        const inner = readNextToken(src, cursor)
        if (!inner || inner.start >= bodyEnd) break
        if (inner.text === ';') {
          stmtEnd = inner.end
          break
        }
        if (inner.text === '{') {
          const closeEnd = findMatchingBraceEnd(src, inner.start)
          if (closeEnd < 0) break
          stmtEnd = closeEnd
          // 某些写法在 `}` 后允许可选 `;`
          const maybeSemi = readNextToken(src, closeEnd)
          if (maybeSemi && maybeSemi.start < bodyEnd && maybeSemi.text === ';') {
            stmtEnd = maybeSemi.end
          }
          break
        }
        cursor = inner.end
      }
      if (stmtEnd > tok.start) {
        rpcs.push({
          methodName: nameTok.text,
          start: tok.start,
          end: stmtEnd,
        })
        i = stmtEnd
        continue
      }
    }
    i = tok.end
  }
  return rpcs
}

/**
 * 动态裁剪 `.proto` 源文件，仅保留 `targets` 命中的 `(service, methodName)` RPC 定义。
 * 若整个文件没有任何目标命中（配置与源码不一致），或所有 RPC 都被保留，则原样返回且 `pruned: false`。
 */
export function pruneProtoSource(
  source: string,
  targets: readonly PruneProtoTarget[],
): PruneProtoResult {
  if (!source || targets.length === 0) {
    return { content: source, pruned: false, matchedCount: 0, removedCount: 0 }
  }

  let pkg = ''
  const services: ParsedService[] = []
  let i = 0
  while (i < source.length) {
    const tok = readNextToken(source, i)
    if (!tok) break
    if (tok.text === '{') {
      const closeEnd = findMatchingBraceEnd(source, tok.start)
      if (closeEnd < 0) break
      i = closeEnd
      continue
    }
    if (tok.text === 'package') {
      const pkgTok = readNextToken(source, tok.end)
      if (pkgTok && pkgTok.text !== ';') {
        pkg = normalizeProtoServiceName(pkgTok.text)
        const semi = readNextToken(source, pkgTok.end)
        i = semi ? semi.end : pkgTok.end
        continue
      }
    }
    if (tok.text === 'service') {
      const nameTok = readNextToken(source, tok.end)
      const braceTok = nameTok ? readNextToken(source, nameTok.end) : null
      if (nameTok && braceTok && braceTok.text === '{') {
        const closeEnd = findMatchingBraceEnd(source, braceTok.start)
        if (closeEnd < 0) break
        const rpcs = parseServiceRpcs(source, braceTok.end, closeEnd - 1)
        services.push({
          serviceName: nameTok.text,
          start: tok.start,
          end: closeEnd,
          rpcs,
        })
        i = closeEnd
        continue
      }
    }
    i = tok.end
  }

  const normalizedTargets = targets.map((t) => ({
    service: normalizeProtoServiceName(t.service),
    methodName: (t.methodName || '').trim().replace(/^\/+/, ''),
  }))

  let matchedCount = 0
  let removedCount = 0
  const removals: [number, number][] = []

  for (const svc of services) {
    const fullName = pkg ? `${pkg}.${svc.serviceName}` : svc.serviceName
    const svcRemovedRanges: [number, number][] = []
    let svcKept = 0

    for (const rpc of svc.rpcs) {
      const kept = normalizedTargets.some((target) => {
        if (target.methodName !== rpc.methodName) return false
        if (target.service === fullName) return true
        return !pkg && target.service === svc.serviceName
      })
      if (kept) {
        matchedCount += 1
        svcKept += 1
      } else {
        removedCount += 1
        svcRemovedRanges.push(expandRangeToWholeLine(source, rpc.start, rpc.end))
      }
    }

    if (svc.rpcs.length > 0 && svcKept === 0) {
      removals.push(expandRangeToWholeLine(source, svc.start, svc.end))
    } else {
      removals.push(...svcRemovedRanges)
    }
  }

  if (matchedCount === 0 || removedCount === 0) {
    return { content: source, pruned: false, matchedCount, removedCount: 0 }
  }

  removals.sort((a, b) => b[0] - a[0])
  let content = source
  let lastStart = content.length + 1
  for (const [rawStart, rawEnd] of removals) {
    const end = Math.min(rawEnd, lastStart)
    if (rawStart < end) {
      content = content.slice(0, rawStart) + content.slice(end)
      lastStart = rawStart
    }
  }
  content = content.replace(/(\r?\n){3,}/g, '$1$1')
  return { content, pruned: true, matchedCount, removedCount }
}

// ---- `.proto` import 解析与传递依赖收集 ----

/** 归一化 `.proto` import 路径（统一斜杠、消解 `./` 与内部 `..`，越界或为空返回空串）。 */
export function normalizeProtoImportPath(raw: string): string {
  if (!raw) return ''
  const cleaned = raw
    .replace(/\\/g, '/')
    .replace(/[\u0000-\u001f\u007f]/g, '')
    .trim()
    .replace(/^\/+/, '')
  if (!cleaned) return ''
  const stack: string[] = []
  for (const seg of cleaned.split('/')) {
    const s = seg.trim()
    if (!s || s === '.') continue
    if (s === '..') {
      if (stack.length === 0) return ''
      stack.pop()
      continue
    }
    stack.push(s)
  }
  return stack.join('/')
}

/** 判断是否为 Protobuf 内置 well-known 类型（如 `google/protobuf/timestamp.proto`）。 */
export function isWellKnownProtoImport(importPath: string): boolean {
  const normalized = normalizeProtoImportPath(importPath)
  return normalized.startsWith('google/protobuf/')
}

function unquoteProtoStringLiteral(raw: string): string {
  if (raw.length < 2) return ''
  const quote = raw[0]
  if ((quote !== '"' && quote !== "'") || raw[raw.length - 1] !== quote) return ''
  let out = ''
  for (let i = 1; i < raw.length - 1; i += 1) {
    const ch = raw[i]
    if (ch === '\\' && i + 1 < raw.length - 1) {
      i += 1
      out += raw[i]
    } else {
      out += ch
    }
  }
  return out
}

/** 提取 `.proto` 顶层 `import` 语句（支持 `public`/`weak`/`option` 与单/双引号，跳过注释与花括号块）。 */
export function extractProtoImports(source: string): string[] {
  if (!source) return []
  const seen = new Set<string>()
  const out: string[] = []
  let atStatementStart = true
  let i = 0

  while (i < source.length) {
    const tok = readNextToken(source, i)
    if (!tok) break

    if (tok.text === '{') {
      const closeEnd = findMatchingBraceEnd(source, tok.start)
      if (closeEnd < 0) break
      i = closeEnd
      atStatementStart = true
      continue
    }

    if (tok.text === ';') {
      atStatementStart = true
      i = tok.end
      continue
    }

    if (atStatementStart && tok.text === 'import') {
      let nextTok = readNextToken(source, tok.end)
      if (nextTok && (nextTok.text === 'public' || nextTok.text === 'weak' || nextTok.text === 'option')) {
        nextTok = readNextToken(source, nextTok.end)
      }
      if (nextTok && (nextTok.text.startsWith('"') || nextTok.text.startsWith("'"))) {
        const normalized = normalizeProtoImportPath(unquoteProtoStringLiteral(nextTok.text))
        if (normalized && !seen.has(normalized)) {
          seen.add(normalized)
          out.push(normalized)
        }
        i = nextTok.end
        atStatementStart = false
        continue
      }
    }

    atStatementStart = false
    i = tok.end
  }

  return out
}

function protoDirname(path: string): string {
  const idx = path.lastIndexOf('/')
  return idx >= 0 ? path.slice(0, idx) : ''
}

function protoBasename(path: string): string {
  const idx = path.lastIndexOf('/')
  return idx >= 0 ? path.slice(idx + 1) : path
}

/** 按优先级将单个 import 路径匹配到项目内的可下载 `.proto` 资产。 */
export function resolveProtoImportAsset(
  importPath: string,
  importerAsset: Asset,
  allAssets: readonly Asset[],
): ResolveProtoImportMatch | null {
  const normalizedImport = normalizeProtoImportPath(importPath)
  if (!normalizedImport) return null

  const importerRel = normalizeProtoImportPath(importerAsset.relative_path || '')
  const importerCanon = importerRel || normalizeProtoImportPath(importerAsset.filename || '')
  const importerDir = protoDirname(importerCanon)
  const relToImporter = importerDir
    ? normalizeProtoImportPath(`${importerDir}/${normalizedImport}`)
    : ''
  const importBasename = protoBasename(normalizedImport)

  const candidates = allAssets
    .filter((asset) => asset.id !== importerAsset.id && isDownloadableProtoAsset(asset))
    .map((asset) => {
      const relPath = normalizeProtoImportPath(asset.relative_path || '')
      const canonPath = relPath || normalizeProtoImportPath(asset.filename || '')
      const baseName = protoBasename(asset.filename || canonPath)
      return { asset, relPath, canonPath, baseName }
    })

  // 1. 精确匹配 relative_path
  const exactRel = candidates.find((c) => c.relPath && c.relPath === normalizedImport)
  if (exactRel) {
    return {
      asset: exactRel.asset,
      zipPath: sanitizeZipEntryPath(exactRel.asset.relative_path, exactRel.asset.filename),
    }
  }

  // 2. 精确匹配 canonPath（relative_path 或 filename）
  const exactCanon = candidates.find((c) => c.canonPath === normalizedImport)
  if (exactCanon) {
    return {
      asset: exactCanon.asset,
      zipPath: sanitizeZipEntryPath(
        exactCanon.asset.relative_path || exactCanon.asset.filename,
        exactCanon.asset.filename,
      ),
    }
  }

  // 3. 相对于导入方目录的精确匹配
  if (relToImporter) {
    const exactRelative = candidates.find(
      (c) => (c.relPath && c.relPath === relToImporter) || c.canonPath === relToImporter,
    )
    if (exactRelative) {
      return {
        asset: exactRelative.asset,
        zipPath: sanitizeZipEntryPath(
          exactRelative.asset.relative_path || exactRelative.asset.filename,
          exactRelative.asset.filename,
        ),
      }
    }
  }

  // 4. 唯一后缀匹配（`.../demo/common.proto`）
  const suffixMatches = candidates.filter(
    (c) => c.canonPath.endsWith(`/${normalizedImport}`),
  )
  if (suffixMatches.length === 1) {
    const hit = suffixMatches[0]
    return {
      asset: hit.asset,
      zipPath: sanitizeZipEntryPath(
        hit.asset.relative_path || hit.asset.filename,
        hit.asset.filename,
      ),
    }
  }

  // 5. 唯一 basename 兜底（若资产无 relative_path，则按 import 路径覆盖 ZIP 内路径）
  if (importBasename) {
    const baseMatches = candidates.filter((c) => c.baseName === importBasename)
    if (baseMatches.length === 1) {
      const hit = baseMatches[0]
      const zipPath = hit.relPath
        ? sanitizeZipEntryPath(hit.asset.relative_path, hit.asset.filename)
        : sanitizeZipEntryPath(normalizedImport, hit.asset.filename)
      return { asset: hit.asset, zipPath }
    }
  }

  return null
}

/**
 * BFS 解析主选 `.proto` 文件的全部传递 `import` 依赖（自动防环与去重）。
 */
export async function resolveTransitiveProtoDependencies(
  primaryAssets: readonly Asset[],
  allAssets: readonly Asset[],
  loadSourceText: (asset: Asset) => Promise<string>,
): Promise<ProtoDependencyResolution> {
  const primaryIds = new Set(primaryAssets.map((a) => a.id))
  const visited = new Set<string>(primaryIds)
  const queue: Asset[] = [...primaryAssets]
  const depMap = new Map<string, ResolvedProtoDependency>()
  const zipPathOverrides: Record<string, string> = {}
  const missingSet = new Set<string>()

  while (queue.length > 0) {
    const current = queue.shift()!
    const sourceText = await loadSourceText(current)
    const imports = extractProtoImports(sourceText)
    const currentDisplay = normalizeProtoImportPath(current.relative_path || '')
      || current.filename
      || current.name
      || current.id
    const currentRel = normalizeProtoImportPath(current.relative_path || '')
    const currentCanon = currentRel || normalizeProtoImportPath(current.filename || '')

    for (const imp of imports) {
      const match = resolveProtoImportAsset(imp, current, allAssets)
      if (!match) {
        const isSelfImport = imp === currentRel || imp === currentCanon
        if (!isSelfImport && !isWellKnownProtoImport(imp)) {
          missingSet.add(imp)
        }
        continue
      }

      const matchedRel = normalizeProtoImportPath(match.asset.relative_path || '')
      const defaultZipPath = sanitizeZipEntryPath(match.asset.filename, match.asset.filename)
      if (!matchedRel && match.zipPath !== defaultZipPath) {
        zipPathOverrides[match.asset.id] = match.zipPath
      }

      if (!primaryIds.has(match.asset.id)) {
        const existing = depMap.get(match.asset.id)
        if (existing) {
          if (!existing.requiredBy.includes(currentDisplay)) {
            existing.requiredBy.push(currentDisplay)
          }
          if (!existing.importedAs.includes(imp)) {
            existing.importedAs.push(imp)
          }
        } else {
          depMap.set(match.asset.id, {
            asset: match.asset,
            zipPath: match.zipPath,
            requiredBy: [currentDisplay],
            importedAs: [imp],
          })
        }
      }

      if (!visited.has(match.asset.id)) {
        visited.add(match.asset.id)
        queue.push(match.asset)
      }
    }
  }

  return {
    dependencies: Array.from(depMap.values()).sort((a, b) => a.zipPath.localeCompare(b.zipPath)),
    zipPathOverrides,
    missingImports: Array.from(missingSet).sort(),
  }
}

// ---- 单文件 `.proto` 依赖内联打包（免解压 / 免配置 import path） ----

interface DetectedProtoSyntax {
  kind: 'proto2' | 'proto3' | 'edition'
  value: string
}

function detectProtoSyntax(source: string): DetectedProtoSyntax {
  let atStatementStart = true
  let i = 0
  while (i < source.length) {
    const tok = readNextToken(source, i)
    if (!tok) break
    if (tok.text === '{') {
      const closeEnd = findMatchingBraceEnd(source, tok.start)
      if (closeEnd < 0) break
      i = closeEnd
      atStatementStart = true
      continue
    }
    if (tok.text === ';') {
      atStatementStart = true
      i = tok.end
      continue
    }
    if (atStatementStart && tok.text === 'syntax') {
      const eqTok = readNextToken(source, tok.end)
      const valTok = eqTok && eqTok.text === '=' ? readNextToken(source, eqTok.end) : null
      if (valTok && (valTok.text.startsWith('"') || valTok.text.startsWith("'"))) {
        const value = unquoteProtoStringLiteral(valTok.text).trim()
        if (value === 'proto3') return { kind: 'proto3', value: 'proto3' }
        if (value === 'proto2') return { kind: 'proto2', value: 'proto2' }
        return { kind: 'edition', value }
      }
    }
    if (atStatementStart && tok.text === 'edition') {
      const eqTok = readNextToken(source, tok.end)
      const valTok = eqTok && eqTok.text === '=' ? readNextToken(source, eqTok.end) : null
      if (valTok && (valTok.text.startsWith('"') || valTok.text.startsWith("'"))) {
        return { kind: 'edition', value: unquoteProtoStringLiteral(valTok.text).trim() }
      }
    }
    atStatementStart = false
    i = tok.end
  }
  return { kind: 'proto2', value: 'proto2' }
}

function extractProtoPackage(source: string): string {
  let atStatementStart = true
  let i = 0
  while (i < source.length) {
    const tok = readNextToken(source, i)
    if (!tok) break
    if (tok.text === '{') {
      const closeEnd = findMatchingBraceEnd(source, tok.start)
      if (closeEnd < 0) break
      i = closeEnd
      atStatementStart = true
      continue
    }
    if (tok.text === ';') {
      atStatementStart = true
      i = tok.end
      continue
    }
    if (atStatementStart && tok.text === 'package') {
      const pkgTok = readNextToken(source, tok.end)
      if (pkgTok && pkgTok.text !== ';') {
        return normalizeProtoServiceName(pkgTok.text)
      }
    }
    atStatementStart = false
    i = tok.end
  }
  return ''
}

interface TopLevelProtoType {
  kind: 'message' | 'enum'
  name: string
  start: number
  end: number
  text: string
  enumValues: string[]
}

function extractDirectEnumValues(source: string, bodyStart: number, bodyEnd: number): string[] {
  const values: string[] = []
  let atStatementStart = true
  let i = bodyStart
  while (i < bodyEnd) {
    const tok = readNextToken(source, i)
    if (!tok || tok.start >= bodyEnd) break
    if (tok.text === '{') {
      const closeEnd = findMatchingBraceEnd(source, tok.start)
      if (closeEnd < 0) break
      i = closeEnd
      atStatementStart = true
      continue
    }
    if (tok.text === ';') {
      atStatementStart = true
      i = tok.end
      continue
    }
    if (atStatementStart) {
      if (tok.text === 'option' || tok.text === 'reserved') {
        atStatementStart = false
        i = tok.end
        continue
      }
      const nextTok = readNextToken(source, tok.end)
      if (nextTok && nextTok.start < bodyEnd && nextTok.text === '=') {
        values.push(tok.text)
      }
    }
    atStatementStart = false
    i = tok.end
  }
  return values
}

function extractTopLevelProtoTypes(source: string): {
  types: TopLevelProtoType[]
  hasExtend: boolean
} {
  const types: TopLevelProtoType[] = []
  let hasExtend = false
  let atStatementStart = true
  let i = 0

  while (i < source.length) {
    const tok = readNextToken(source, i)
    if (!tok) break
    if (tok.text === '{') {
      const closeEnd = findMatchingBraceEnd(source, tok.start)
      if (closeEnd < 0) break
      i = closeEnd
      atStatementStart = true
      continue
    }
    if (tok.text === ';') {
      atStatementStart = true
      i = tok.end
      continue
    }
    if (atStatementStart && tok.text === 'extend') {
      hasExtend = true
      atStatementStart = false
      i = tok.end
      continue
    }
    if (atStatementStart && (tok.text === 'message' || tok.text === 'enum')) {
      const nameTok = readNextToken(source, tok.end)
      const braceTok = nameTok ? readNextToken(source, nameTok.end) : null
      if (nameTok && braceTok && braceTok.text === '{') {
        const closeEnd = findMatchingBraceEnd(source, braceTok.start)
        if (closeEnd < 0) break
        const enumValues = tok.text === 'enum'
          ? extractDirectEnumValues(source, braceTok.end, closeEnd - 1)
          : []
        types.push({
          kind: tok.text,
          name: nameTok.text,
          start: tok.start,
          end: closeEnd,
          text: source.slice(tok.start, closeEnd),
          enumValues,
        })
        i = closeEnd
        atStatementStart = true
        continue
      }
    }
    atStatementStart = false
    i = tok.end
  }

  return { types, hasExtend }
}

function resolveMappedType(tokenText: string, refMap: ReadonlyMap<string, string>): string | null {
  const exact = refMap.get(tokenText)
  if (exact) return exact

  // 支持嵌套类型后缀（如 demo.common.Money.Unit 或 .demo.common.Money.Unit）
  let dotIdx = tokenText.lastIndexOf('.')
  while (dotIdx > 0) {
    const prefix = tokenText.slice(0, dotIdx)
    const mapped = refMap.get(prefix)
    if (mapped) {
      return `${mapped}${tokenText.slice(dotIdx)}`
    }
    dotIdx = tokenText.lastIndexOf('.', dotIdx - 1)
  }
  return null
}

function skipStatementToSemicolon(source: string, startIdx: number, limit: number): number {
  let i = startIdx
  while (i < limit) {
    const tok = readNextToken(source, i)
    if (!tok || tok.start >= limit) return limit
    if (tok.text === '{') {
      const closeEnd = findMatchingBraceEnd(source, tok.start)
      if (closeEnd < 0) return limit
      i = closeEnd
      continue
    }
    if (tok.text === ';') {
      return tok.end
    }
    i = tok.end
  }
  return limit
}

function rewriteProtoTypeReferences(
  source: string,
  refMap: ReadonlyMap<string, string>,
): string {
  if (!source || refMap.size === 0) return source
  const replacements: [number, number, string][] = []

  const pushIfMapped = (tok: ProtoToken | null) => {
    if (!tok) return
    const mapped = resolveMappedType(tok.text, refMap)
    if (mapped && mapped !== tok.text) {
      replacements.push([tok.start, tok.end, mapped])
    }
  }

  const scanMessageOrOneofBody = (bodyStart: number, bodyEnd: number) => {
    let i = bodyStart
    while (i < bodyEnd) {
      const tok = readNextToken(source, i)
      if (!tok || tok.start >= bodyEnd) break
      if (tok.text === ';') {
        i = tok.end
        continue
      }
      if (tok.text === '{') {
        const closeEnd = findMatchingBraceEnd(source, tok.start)
        if (closeEnd < 0) break
        i = closeEnd
        continue
      }
      if (
        tok.text === 'option'
        || tok.text === 'reserved'
        || tok.text === 'extensions'
        || tok.text === 'extend'
      ) {
        i = skipStatementToSemicolon(source, tok.end, bodyEnd)
        continue
      }
      if (tok.text === 'enum') {
        const nameTok = readNextToken(source, tok.end)
        const braceTok = nameTok ? readNextToken(source, nameTok.end) : null
        if (nameTok && braceTok && braceTok.text === '{') {
          const closeEnd = findMatchingBraceEnd(source, braceTok.start)
          if (closeEnd < 0) break
          i = closeEnd
          continue
        }
        i = tok.end
        continue
      }
      if (tok.text === 'message' || tok.text === 'oneof') {
        const nameTok = readNextToken(source, tok.end)
        const braceTok = nameTok ? readNextToken(source, nameTok.end) : null
        if (nameTok && braceTok && braceTok.text === '{') {
          const closeEnd = findMatchingBraceEnd(source, braceTok.start)
          if (closeEnd < 0) break
          scanMessageOrOneofBody(braceTok.end, closeEnd - 1)
          i = closeEnd
          continue
        }
        i = tok.end
        continue
      }
      if (tok.text === 'map') {
        const ltTok = readNextToken(source, tok.end)
        const keyTok = ltTok && ltTok.text === '<' ? readNextToken(source, ltTok.end) : null
        const commaTok = keyTok ? readNextToken(source, keyTok.end) : null
        const valTok = commaTok && commaTok.text === ',' ? readNextToken(source, commaTok.end) : null
        const gtTok = valTok ? readNextToken(source, valTok.end) : null
        if (ltTok?.text === '<' && commaTok?.text === ',' && valTok && gtTok?.text === '>') {
          pushIfMapped(valTok)
          i = skipStatementToSemicolon(source, gtTok.end, bodyEnd)
          continue
        }
      }

      // 普通字段声明：[optional | repeated | required] <Type> <fieldName> = <num> ...;
      let typeTok: ProtoToken | null = tok
      if (tok.text === 'optional' || tok.text === 'repeated' || tok.text === 'required') {
        typeTok = readNextToken(source, tok.end)
      }
      if (typeTok && typeTok.start < bodyEnd) {
        if (typeTok.text === 'group') {
          i = skipStatementToSemicolon(source, typeTok.end, bodyEnd)
          continue
        }
        const fieldNameTok = readNextToken(source, typeTok.end)
        if (
          fieldNameTok
          && fieldNameTok.start < bodyEnd
          && fieldNameTok.text !== ';'
          && fieldNameTok.text !== '{'
          && fieldNameTok.text !== '='
        ) {
          pushIfMapped(typeTok)
        }
        i = skipStatementToSemicolon(source, typeTok.end, bodyEnd)
        continue
      }
      i = tok.end
    }
  }

  const scanServiceBody = (bodyStart: number, bodyEnd: number) => {
    let i = bodyStart
    while (i < bodyEnd) {
      const tok = readNextToken(source, i)
      if (!tok || tok.start >= bodyEnd) break
      if (tok.text === '{') {
        const closeEnd = findMatchingBraceEnd(source, tok.start)
        if (closeEnd < 0) break
        i = closeEnd
        continue
      }
      if (tok.text === 'rpc') {
        const nameTok = readNextToken(source, tok.end)
        const openReq = nameTok ? readNextToken(source, nameTok.end) : null
        if (openReq && openReq.text === '(') {
          let reqTok = readNextToken(source, openReq.end)
          if (reqTok && reqTok.text === 'stream') {
            reqTok = readNextToken(source, reqTok.end)
          }
          if (reqTok && reqTok.text !== ')') {
            pushIfMapped(reqTok)
          }
          const closeReq = reqTok ? readNextToken(source, reqTok.end) : null
          const returnsTok = closeReq && closeReq.text === ')'
            ? readNextToken(source, closeReq.end)
            : null
          const openResp = returnsTok && returnsTok.text === 'returns'
            ? readNextToken(source, returnsTok.end)
            : null
          if (openResp && openResp.text === '(') {
            let respTok = readNextToken(source, openResp.end)
            if (respTok && respTok.text === 'stream') {
              respTok = readNextToken(source, respTok.end)
            }
            if (respTok && respTok.text !== ')') {
              pushIfMapped(respTok)
            }
            i = skipStatementToSemicolon(source, respTok ? respTok.end : openResp.end, bodyEnd)
            continue
          }
        }
      }
      i = tok.end
    }
  }

  let atStatementStart = true
  let i = 0
  while (i < source.length) {
    const tok = readNextToken(source, i)
    if (!tok) break
    if (tok.text === '{') {
      const closeEnd = findMatchingBraceEnd(source, tok.start)
      if (closeEnd < 0) break
      i = closeEnd
      atStatementStart = true
      continue
    }
    if (tok.text === ';') {
      atStatementStart = true
      i = tok.end
      continue
    }
    if (atStatementStart && tok.text === 'message') {
      const nameTok = readNextToken(source, tok.end)
      const braceTok = nameTok ? readNextToken(source, nameTok.end) : null
      if (nameTok && braceTok && braceTok.text === '{') {
        const closeEnd = findMatchingBraceEnd(source, braceTok.start)
        if (closeEnd < 0) break
        scanMessageOrOneofBody(braceTok.end, closeEnd - 1)
        i = closeEnd
        atStatementStart = true
        continue
      }
    }
    if (atStatementStart && tok.text === 'service') {
      const nameTok = readNextToken(source, tok.end)
      const braceTok = nameTok ? readNextToken(source, nameTok.end) : null
      if (nameTok && braceTok && braceTok.text === '{') {
        const closeEnd = findMatchingBraceEnd(source, braceTok.start)
        if (closeEnd < 0) break
        scanServiceBody(braceTok.end, closeEnd - 1)
        i = closeEnd
        atStatementStart = true
        continue
      }
    }
    atStatementStart = false
    i = tok.end
  }

  if (replacements.length === 0) return source
  replacements.sort((a, b) => b[0] - a[0])
  let out = source
  let lastStart = out.length + 1
  for (const [start, end, replacement] of replacements) {
    if (start < end && end <= lastStart) {
      out = out.slice(0, start) + replacement + out.slice(end)
      lastStart = start
    }
  }
  return out
}

function removeInlinedImportStatements(
  source: string,
  inlinedImportPaths: ReadonlySet<string>,
): { content: string; insertOffset: number } {
  const removals: [number, number][] = []
  let headerEndOrig = 0
  let atStatementStart = true
  let i = 0

  while (i < source.length) {
    const tok = readNextToken(source, i)
    if (!tok) break
    if (tok.text === '{') {
      const closeEnd = findMatchingBraceEnd(source, tok.start)
      if (closeEnd < 0) break
      i = closeEnd
      atStatementStart = true
      continue
    }
    if (tok.text === ';') {
      atStatementStart = true
      i = tok.end
      continue
    }
    if (atStatementStart && (tok.text === 'syntax' || tok.text === 'edition' || tok.text === 'package')) {
      const stmtEnd = skipStatementToSemicolon(source, tok.end, source.length)
      if (stmtEnd > headerEndOrig) headerEndOrig = stmtEnd
      i = stmtEnd
      atStatementStart = true
      continue
    }
    if (atStatementStart && tok.text === 'import') {
      let pathTok = readNextToken(source, tok.end)
      if (pathTok && (pathTok.text === 'public' || pathTok.text === 'weak' || pathTok.text === 'option')) {
        pathTok = readNextToken(source, pathTok.end)
      }
      const stmtEnd = skipStatementToSemicolon(source, pathTok ? pathTok.end : tok.end, source.length)
      if (pathTok && (pathTok.text.startsWith('"') || pathTok.text.startsWith("'"))) {
        const normalized = normalizeProtoImportPath(unquoteProtoStringLiteral(pathTok.text))
        if (normalized && inlinedImportPaths.has(normalized)) {
          removals.push(expandRangeToWholeLine(source, tok.start, stmtEnd))
        } else if (stmtEnd > headerEndOrig) {
          headerEndOrig = stmtEnd
        }
      } else if (stmtEnd > headerEndOrig) {
        headerEndOrig = stmtEnd
      }
      i = stmtEnd
      atStatementStart = true
      continue
    }
    atStatementStart = false
    i = tok.end
  }

  // 计算移除 import 后 insertOffset 的偏移（跟踪 headerEndOrig 之前被删掉的长度）
  removals.sort((a, b) => a[0] - b[0])
  let removedBeforeHeader = 0
  let cursor = 0
  for (const [rawStart, rawEnd] of removals) {
    const start = Math.max(rawStart, cursor)
    if (start >= rawEnd) continue
    if (start < headerEndOrig) {
      removedBeforeHeader += Math.min(rawEnd, headerEndOrig) - start
    }
    cursor = rawEnd
  }

  let content = source
  for (let idx = removals.length - 1; idx >= 0; idx -= 1) {
    const [rawStart, rawEnd] = removals[idx]
    if (rawStart < rawEnd && rawEnd <= content.length) {
      content = content.slice(0, rawStart) + content.slice(rawEnd)
    }
  }

  let insertOffset = Math.max(0, Math.min(content.length, headerEndOrig - removedBeforeHeader))
  // 跳过紧随 header 末尾的换行符
  if (content[insertOffset] === '\r' && content[insertOffset + 1] === '\n') {
    insertOffset += 2
  } else if (content[insertOffset] === '\n') {
    insertOffset += 1
  }
  return { content, insertOffset }
}

function renameTopLevelDeclHeader(
  blockText: string,
  kind: 'message' | 'enum',
  newName: string,
): string {
  const kwTok = readNextToken(blockText, 0)
  if (!kwTok || kwTok.text !== kind) return blockText
  const nameTok = readNextToken(blockText, kwTok.end)
  if (!nameTok) return blockText
  return blockText.slice(0, nameTok.start) + newName + blockText.slice(nameTok.end)
}

interface InlinedTypeSymbol {
  depPkg: string
  origName: string
  targetName: string
}

function buildRefMapForPackage(
  curPkg: string,
  symbols: readonly InlinedTypeSymbol[],
): Map<string, string> {
  const map = new Map<string, string>()
  const curParts = curPkg ? curPkg.split('.') : []

  for (const sym of symbols) {
    const full = sym.depPkg ? `${sym.depPkg}.${sym.origName}` : sym.origName
    map.set(full, sym.targetName)
    map.set(`.${full}`, sym.targetName)

    if (sym.depPkg && curPkg) {
      if (sym.depPkg === curPkg) {
        map.set(sym.origName, sym.targetName)
      } else {
        const depParts = sym.depPkg.split('.')
        const maxPrefix = Math.min(curParts.length, depParts.length)
        for (let len = 1; len <= maxPrefix; len += 1) {
          if (curParts[len - 1] !== depParts[len - 1]) break
          const suffix = depParts.slice(len).join('.')
          if (suffix) {
            map.set(`${suffix}.${sym.origName}`, sym.targetName)
          }
        }
      }
    } else if (!sym.depPkg && !curPkg) {
      map.set(sym.origName, sym.targetName)
    }
  }

  return map
}

/**
 * 将主 `.proto` 的本地传递 `import` 依赖内联为单个自包含 `.proto` 文件，
 * 以便直接导入 Postman / grpcurl 而无需解压或配置 `Add import paths`。
 * 遇到语法版本不一致、`edition`、`extend` 或顶层枚举值冲突时安全回退（`inlined: false`）。
 */
export function bundleSingleProtoWithDependencies(
  mainSource: string,
  mainAsset: Asset,
  deps: readonly ProtoInlineDepInput[],
): InlineProtoBundleResult {
  if (!mainSource || deps.length === 0) {
    return { inlined: false, content: mainSource, inlinedPaths: [] }
  }

  const mainSyntax = detectProtoSyntax(mainSource)
  if (mainSyntax.kind === 'edition') {
    return {
      inlined: false,
      content: mainSource,
      inlinedPaths: [],
      fallbackReason: 'syntax_mismatch',
    }
  }

  const parsedDeps: {
    dep: ProtoInlineDepInput
    pkg: string
    types: TopLevelProtoType[]
  }[] = []

  for (const dep of deps) {
    const depSyntax = detectProtoSyntax(dep.source)
    if (depSyntax.kind === 'edition' || depSyntax.kind !== mainSyntax.kind) {
      return {
        inlined: false,
        content: mainSource,
        inlinedPaths: [],
        fallbackReason: 'syntax_mismatch',
      }
    }
    const parsed = extractTopLevelProtoTypes(dep.source)
    if (parsed.hasExtend) {
      return {
        inlined: false,
        content: mainSource,
        inlinedPaths: [],
        fallbackReason: 'unsupported_extend',
      }
    }
    parsedDeps.push({
      dep,
      pkg: extractProtoPackage(dep.source),
      types: parsed.types,
    })
  }

  const mainPkg = extractProtoPackage(mainSource)
  const mainParsed = extractTopLevelProtoTypes(mainSource)

  // 检查顶层枚举值冲突（protobuf 中同 package 下顶层 enum 的枚举值共享作用域）
  const usedEnumValues = new Set<string>()
  for (const t of mainParsed.types) {
    if (t.kind !== 'enum') continue
    for (const val of t.enumValues) {
      if (usedEnumValues.has(val)) {
        return {
          inlined: false,
          content: mainSource,
          inlinedPaths: [],
          fallbackReason: 'enum_value_collision',
        }
      }
      usedEnumValues.add(val)
    }
  }
  for (const pd of parsedDeps) {
    for (const t of pd.types) {
      if (t.kind !== 'enum') continue
      for (const val of t.enumValues) {
        if (usedEnumValues.has(val)) {
          return {
            inlined: false,
            content: mainSource,
            inlinedPaths: [],
            fallbackReason: 'enum_value_collision',
          }
        }
        usedEnumValues.add(val)
      }
    }
  }

  // 为依赖文件中的每个顶层 message/enum 分配唯一目标名
  const usedNames = new Set<string>(mainParsed.types.map((t) => t.name))
  const symbols: InlinedTypeSymbol[] = []
  const allocatedPerDep: {
    dep: ProtoInlineDepInput
    pkg: string
    entries: { type: TopLevelProtoType; targetName: string }[]
  }[] = []

  for (const pd of parsedDeps) {
    const entries: { type: TopLevelProtoType; targetName: string }[] = []
    for (const t of pd.types) {
      let targetName = t.name
      if (usedNames.has(targetName)) {
        const prefix = pd.pkg ? pd.pkg.replace(/\./g, '_') : 'Imported'
        let candidate = `${prefix}_${t.name}`
        let seq = 2
        while (usedNames.has(candidate)) {
          candidate = `${prefix}_${t.name}_${seq}`
          seq += 1
        }
        targetName = candidate
      }
      usedNames.add(targetName)
      symbols.push({ depPkg: pd.pkg, origName: t.name, targetName })
      entries.push({ type: t, targetName })
    }
    allocatedPerDep.push({ dep: pd.dep, pkg: pd.pkg, entries })
  }

  // 收集需要移除的 import 路径集合（兼容相对/后缀/basename 多种引用写法）
  const inlinedImportPaths = new Set<string>()
  for (const dep of deps) {
    const normZip = normalizeProtoImportPath(dep.zipPath)
    if (normZip) inlinedImportPaths.add(normZip)
    const normRel = normalizeProtoImportPath(dep.asset.relative_path || '')
    if (normRel) inlinedImportPaths.add(normRel)
    for (const raw of dep.importedAs) {
      const norm = normalizeProtoImportPath(raw)
      if (norm) inlinedImportPaths.add(norm)
    }
  }
  const mainNormRel = normalizeProtoImportPath(mainAsset.relative_path || '')
  if (mainNormRel) inlinedImportPaths.delete(mainNormRel)

  // 收集依赖中引用的 well-known import（主文件未声明时提升到主文件头部）
  const mainExistingImports = new Set(extractProtoImports(mainSource))
  const hoistedWellKnown: string[] = []
  for (const dep of deps) {
    for (const imp of extractProtoImports(dep.source)) {
      if (
        isWellKnownProtoImport(imp)
        && !mainExistingImports.has(imp)
        && !hoistedWellKnown.includes(imp)
      ) {
        hoistedWellKnown.push(imp)
      }
    }
  }

  // 改写依赖类型块内的引用与冲突声明名
  const inlinedSections: string[] = []
  for (const item of allocatedPerDep) {
    if (item.entries.length === 0) continue
    const depRefMap = buildRefMapForPackage(item.pkg, symbols)
    const rewrittenBlocks = item.entries.map(({ type, targetName }) => {
      let block = type.text
      if (targetName !== type.name) {
        block = renameTopLevelDeclHeader(block, type.kind, targetName)
      }
      return rewriteProtoTypeReferences(block, depRefMap)
    })
    inlinedSections.push(`// Inlined from ${item.dep.zipPath}\n\n${rewrittenBlocks.join('\n\n')}`)
  }

  // 改写主文件引用并移除已内联的 import 语句
  const mainRefMap = buildRefMapForPackage(mainPkg, symbols)
  const rewrittenMain = rewriteProtoTypeReferences(mainSource, mainRefMap)
  const { content: strippedMain, insertOffset } = removeInlinedImportStatements(
    rewrittenMain,
    inlinedImportPaths,
  )

  const hoistedText = hoistedWellKnown.map((p) => `import "${p}";`).join('\n')
  const insertionParts: string[] = []
  if (hoistedText) insertionParts.push(hoistedText)
  if (inlinedSections.length > 0) insertionParts.push(inlinedSections.join('\n\n'))
  const insertBlock = insertionParts.length > 0 ? `\n${insertionParts.join('\n\n')}\n\n` : ''

  const merged = (
    strippedMain.slice(0, insertOffset)
    + insertBlock
    + strippedMain.slice(insertOffset)
  )
    .replace(/(\r?\n){3,}/g, '$1$1')
    .replace(/[ \t]+\n/g, '\n')
    .trimEnd() + '\n'

  // 后置校验：确认没有任何被内联的 import 语句残留
  const remainingImports = extractProtoImports(merged)
  if (remainingImports.some((imp) => inlinedImportPaths.has(imp))) {
    return {
      inlined: false,
      content: mainSource,
      inlinedPaths: [],
      fallbackReason: 'unresolved_after_inline',
    }
  }

  return {
    inlined: true,
    content: merged,
    inlinedPaths: deps.map((d) => d.zipPath),
  }
}

/**
 * 统一准备单文件与批量 `.proto` 下载计划：
 * 按每个主选文件独立解析其传递 `import` 依赖（即使依赖文件自身也在主选列表中，例如「全选」），
 * 并对每个文件执行裁剪 + 自动依赖内联，使批量 ZIP 解压出的每个 `.proto` 均可直接独立导入 Postman / grpcurl。
 * 仅当某个文件无法安全内联（语法混用、`edition`、`extend`、顶层枚举值冲突或缺失依赖）时，
 * 保留其原始 `import` 并将其非主选本地依赖放入 `fallbackDeps`。
 */
export async function prepareProtoDownloadBundle(
  primaryPlan: readonly ProtoDownloadPlanItem[],
  allAssets: readonly Asset[],
  loadSourceText: (asset: Asset) => Promise<string>,
): Promise<BatchProtoDownloadPlanResult> {
  const primaryIds = new Set(primaryPlan.map((p) => p.asset.id))
  const files: ResolvedProtoDownloadFile[] = []
  const fallbackDepMap = new Map<string, ResolvedProtoDependency>()
  const inlinedDepPathSet = new Set<string>()
  const missingSet = new Set<string>()
  const zipPathOverrides: Record<string, string> = {}

  const recordFallbackDep = (dep: ResolvedProtoDependency) => {
    if (primaryIds.has(dep.asset.id)) return
    const existing = fallbackDepMap.get(dep.asset.id)
    if (existing) {
      for (const req of dep.requiredBy) {
        if (!existing.requiredBy.includes(req)) existing.requiredBy.push(req)
      }
      for (const imp of dep.importedAs) {
        if (!existing.importedAs.includes(imp)) existing.importedAs.push(imp)
      }
    } else {
      fallbackDepMap.set(dep.asset.id, {
        asset: dep.asset,
        zipPath: dep.zipPath,
        requiredBy: [...dep.requiredBy],
        importedAs: [...dep.importedAs],
      })
    }
  }

  for (const item of primaryPlan) {
    const rawText = await loadSourceText(item.asset)
    let workingText = rawText
    let pruned = false
    let keptCount = item.selectedApis.length

    if (item.prune && item.selectedApis.length > 0) {
      const prunedResult = pruneProtoSource(rawText, item.selectedApis)
      if (prunedResult.pruned) {
        workingText = prunedResult.content
        pruned = true
        keptCount = prunedResult.matchedCount
      }
    }

    const depRes = await resolveTransitiveProtoDependencies(
      [item.asset],
      allAssets,
      loadSourceText,
    )
    for (const missing of depRes.missingImports) {
      missingSet.add(missing)
    }
    Object.assign(zipPathOverrides, depRes.zipPathOverrides)

    let inlined = false
    let inlinedPaths: string[] = []
    if (depRes.dependencies.length > 0 && depRes.missingImports.length === 0) {
      const depInputs: ProtoInlineDepInput[] = await Promise.all(
        depRes.dependencies.map(async (dep) => ({
          asset: dep.asset,
          zipPath: dep.zipPath,
          source: await loadSourceText(dep.asset),
          importedAs: dep.importedAs,
        })),
      )
      const bundled = bundleSingleProtoWithDependencies(workingText, item.asset, depInputs)
      if (bundled.inlined) {
        workingText = bundled.content
        inlined = true
        inlinedPaths = bundled.inlinedPaths
        for (const p of bundled.inlinedPaths) {
          inlinedDepPathSet.add(p)
        }
      } else {
        for (const dep of depRes.dependencies) {
          recordFallbackDep(dep)
        }
      }
    } else if (depRes.dependencies.length > 0) {
      for (const dep of depRes.dependencies) {
        recordFallbackDep(dep)
      }
    }

    const entryPath = sanitizeZipEntryPath(
      zipPathOverrides[item.asset.id] || item.asset.relative_path || item.asset.filename,
      item.asset.filename,
    )
    files.push({
      asset: item.asset,
      selectedApis: [...item.selectedApis],
      pruned,
      keptCount,
      inlined,
      inlinedPaths,
      contentText: (pruned || inlined) ? workingText : null,
      entryPath,
    })
  }

  return {
    files,
    fallbackDeps: Array.from(fallbackDepMap.values()).sort((a, b) => a.zipPath.localeCompare(b.zipPath)),
    inlinedDepPaths: Array.from(inlinedDepPathSet).sort(),
    missingImports: Array.from(missingSet).sort(),
    zipPathOverrides,
  }
}

function cleanPathSegments(raw: string | null | undefined): string[] {
  if (!raw) return []
  return raw
    .replace(/\\/g, '/')
    .replace(/^\/+/, '')
    .split('/')
    .map((seg) => seg.replace(/[\u0000-\u001f\u007f]/g, '').trim())
    .filter((seg) => seg.length > 0 && seg !== '.' && seg !== '..')
}

/** 消毒 ZIP 条目路径：防 Zip Slip 路径穿越、归一化斜杠并剥离控制字符。 */
export function sanitizeZipEntryPath(
  rawPath: string | null | undefined,
  fallbackFilename: string,
): string {
  const primary = cleanPathSegments(rawPath)
  if (primary.length > 0) return primary.join('/')
  const fallback = cleanPathSegments(fallbackFilename)
  if (fallback.length > 0) return fallback[fallback.length - 1]
  return 'file.proto'
}

/** 大小写不敏感去重 ZIP 条目路径（兼容 macOS / Windows 解压不互相覆盖）。 */
export function dedupeZipEntryPaths(paths: readonly string[]): string[] {
  const used = new Set<string>()
  const out: string[] = []
  for (const raw of paths) {
    let candidate = raw
    let lower = candidate.toLowerCase()
    if (!used.has(lower)) {
      used.add(lower)
      out.push(candidate)
      continue
    }
    const slashIdx = raw.lastIndexOf('/')
    const dir = slashIdx >= 0 ? raw.slice(0, slashIdx + 1) : ''
    const base = slashIdx >= 0 ? raw.slice(slashIdx + 1) : raw
    const dotIdx = base.lastIndexOf('.')
    const stem = dotIdx > 0 ? base.slice(0, dotIdx) : base
    const ext = dotIdx > 0 ? base.slice(dotIdx) : ''
    let seq = 2
    while (true) {
      candidate = `${dir}${stem}-${seq}${ext}`
      lower = candidate.toLowerCase()
      if (!used.has(lower)) {
        used.add(lower)
        out.push(candidate)
        break
      }
      seq += 1
    }
  }
  return out
}

function sanitizeProtoNameSegment(
  raw: string | null | undefined,
  fallback: string,
  opts?: { lowercase?: boolean; asciiIdOnly?: boolean },
): string {
  let cleaned = (raw || '').trim()
  if (opts?.lowercase) {
    cleaned = cleaned.toLowerCase()
  }
  cleaned = opts?.asciiIdOnly
    ? cleaned.replace(/[^a-z0-9._-]+/g, '-')
    : cleaned.replace(/[\u0000-\u001f\u007f/\\:*?"<>|\s]+/g, '-')
  cleaned = cleaned
    .replace(/\.{2,}/g, '-')
    .replace(/-+/g, '-')
    .replace(/^[._-]+|[._-]+$/g, '')
  return cleaned || fallback
}

/** 格式化本地下载时间戳为紧凑 14 位 `YYYYMMDDHHmmss`（跨平台文件名安全）。 */
export function formatProtoDownloadTimestamp(now: Date = new Date()): string {
  const pad = (n: number) => String(n).padStart(2, '0')
  return (
    `${now.getFullYear()}`
    + `${pad(now.getMonth() + 1)}`
    + `${pad(now.getDate())}`
    + `${pad(now.getHours())}`
    + `${pad(now.getMinutes())}`
    + `${pad(now.getSeconds())}`
  )
}

/**
 * 生成单文件 `.proto` 下载文件名：`<project_code>-<api_name>-<time>.proto`。
 * 整文件多 RPC 或无绑定接口时，`api_name` 回退为原 `.proto` 文件名主干。
 */
export function buildSingleProtoFilename(opts: {
  projectCode?: string | null
  apiName?: string | null
  fallbackFilename?: string | null
  now?: Date
}): string {
  const code = sanitizeProtoNameSegment(opts.projectCode, 'project', {
    lowercase: true,
    asciiIdOnly: true,
  })
  const baseName = (opts.fallbackFilename || '').split(/[\\/]/).pop() ?? ''
  const stem = baseName.replace(/\.proto$/i, '')
  const apiSeg =
    sanitizeProtoNameSegment(opts.apiName, '')
    || sanitizeProtoNameSegment(stem, 'schema')
  const ts = formatProtoDownloadTimestamp(opts.now)
  return `${code}-${apiSeg}-${ts}.proto`
}

/** 生成批量 ZIP 顶层根目录预览模板：`<project_id>-time-protos`（避免提示文案里时间戳跳变）。 */
export function buildProtoZipRootDirTemplate(projectId?: string | null): string {
  const pid = sanitizeProtoNameSegment(projectId, 'project', {
    lowercase: true,
    asciiIdOnly: true,
  })
  return `${pid}-time-protos`
}

/** 生成安全的 ZIP 顶层根目录名：`<project_id>-<time>-protos`。 */
export function buildProtoZipRootDir(projectId?: string | null, now?: Date): string {
  const pid = sanitizeProtoNameSegment(projectId, 'project', {
    lowercase: true,
    asciiIdOnly: true,
  })
  const ts = formatProtoDownloadTimestamp(now)
  return `${pid}-${ts}-protos`
}

/** 生成安全的 ZIP 下载文件名：`<project_id>-<time>-protos.zip`。 */
export function buildProtoZipFilename(projectId?: string | null, now?: Date): string {
  return `${buildProtoZipRootDir(projectId, now)}.zip`
}

const CRC32_TABLE = (() => {
  const table = new Uint32Array(256)
  for (let i = 0; i < 256; i += 1) {
    let c = i
    for (let j = 0; j < 8; j += 1) {
      c = (c & 1) !== 0 ? (0xedb88320 ^ (c >>> 1)) : (c >>> 1)
    }
    table[i] = c >>> 0
  }
  return table
})()

/** 标准 IEEE 802.3 CRC-32（`"123456789"` → `0xcbf43926`）。 */
export function crc32(bytes: Uint8Array): number {
  let crc = 0xffffffff
  for (let i = 0; i < bytes.length; i += 1) {
    crc = CRC32_TABLE[(crc ^ bytes[i]) & 0xff] ^ (crc >>> 8)
  }
  return (crc ^ 0xffffffff) >>> 0
}

/**
 * 构建零依赖标准 PKZIP 2.0 STORE（无压缩）字节流。
 * 设置通用位标志 `0x0800` 以声明 UTF-8 文件名编码。
 */
export function buildStoredZipBytes(files: readonly ZipEntryInput[]): Uint8Array {
  const encoder = new TextEncoder()
  const sanitized = files.map((f) => sanitizeZipEntryPath(f.path, 'file.proto'))
  const uniquePaths = dedupeZipEntryPaths(sanitized)

  const localParts: Uint8Array[] = []
  const centralParts: Uint8Array[] = []
  let localOffset = 0
  let centralSize = 0

  for (let i = 0; i < files.length; i += 1) {
    const nameBytes = encoder.encode(uniquePaths[i])
    const data = files[i].data
    const checksum = crc32(data)
    const size = data.byteLength

    // Local File Header (30 bytes + name)
    const localHeader = new Uint8Array(30 + nameBytes.length)
    const lv = new DataView(localHeader.buffer)
    lv.setUint32(0, 0x04034b50, true) // signature
    lv.setUint16(4, 20, true)         // version needed (2.0)
    lv.setUint16(6, 0x0800, true)     // general purpose bit flag (UTF-8)
    lv.setUint16(8, 0, true)          // compression method (0 = STORE)
    lv.setUint16(10, 0, true)         // mod time
    lv.setUint16(12, 0x0021, true)    // mod date (1980-01-01)
    lv.setUint32(14, checksum, true)  // crc32
    lv.setUint32(18, size, true)      // compressed size
    lv.setUint32(22, size, true)      // uncompressed size
    lv.setUint16(26, nameBytes.length, true)
    lv.setUint16(28, 0, true)         // extra length
    localHeader.set(nameBytes, 30)

    localParts.push(localHeader, data)

    // Central Directory File Header (46 bytes + name)
    const centralHeader = new Uint8Array(46 + nameBytes.length)
    const cv = new DataView(centralHeader.buffer)
    cv.setUint32(0, 0x02014b50, true) // signature
    cv.setUint16(4, 20, true)         // version made by
    cv.setUint16(6, 20, true)         // version needed
    cv.setUint16(8, 0x0800, true)     // UTF-8 flag
    cv.setUint16(10, 0, true)         // STORE
    cv.setUint16(12, 0, true)         // mod time
    cv.setUint16(14, 0x0021, true)    // mod date
    cv.setUint32(16, checksum, true)  // crc32
    cv.setUint32(20, size, true)      // compressed size
    cv.setUint32(24, size, true)      // uncompressed size
    cv.setUint16(28, nameBytes.length, true)
    cv.setUint16(30, 0, true)         // extra length
    cv.setUint16(32, 0, true)         // comment length
    cv.setUint16(34, 0, true)         // disk number start
    cv.setUint16(36, 0, true)         // internal attrs
    cv.setUint32(38, 0, true)         // external attrs
    cv.setUint32(42, localOffset, true)
    centralHeader.set(nameBytes, 46)

    centralParts.push(centralHeader)
    localOffset += localHeader.byteLength + size
    centralSize += centralHeader.byteLength
  }

  // End of Central Directory Record (22 bytes)
  const eocd = new Uint8Array(22)
  const ev = new DataView(eocd.buffer)
  ev.setUint32(0, 0x06054b50, true)
  ev.setUint16(4, 0, true)
  ev.setUint16(6, 0, true)
  ev.setUint16(8, files.length, true)
  ev.setUint16(10, files.length, true)
  ev.setUint32(12, centralSize, true)
  ev.setUint32(16, localOffset, true)
  ev.setUint16(20, 0, true)

  const totalSize = localOffset + centralSize + eocd.byteLength
  const out = new Uint8Array(totalSize)
  let offset = 0
  for (const part of localParts) {
    out.set(part, offset)
    offset += part.byteLength
  }
  for (const part of centralParts) {
    out.set(part, offset)
    offset += part.byteLength
  }
  out.set(eocd, offset)
  return out
}

/** 触发浏览器 Blob 文件下载，点击后异步回收 objectURL。 */
export function triggerBlobDownload(blob: Blob, filename: string): void {
  const url = URL.createObjectURL(blob)
  try {
    const a = document.createElement('a')
    a.href = url
    a.download = filename
    a.rel = 'noopener'
    document.body.appendChild(a)
    a.click()
    a.remove()
  } finally {
    setTimeout(() => URL.revokeObjectURL(url), 0)
  }
}
