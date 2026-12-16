import { isPreviewableImageMime } from './assetLibrary.ts'

/** 文本预览硬上限：256 KiB。10MB 文本全文塞进 <pre> 会卡死渲染。 */
export const TEXT_PREVIEW_BYTES = 256 * 1024

/** 表格预览上限：行/列都封顶，避免一个 10MB 的 CSV 把主线程拖死。 */
export const TABLE_PREVIEW_ROWS = 200
export const TABLE_PREVIEW_COLS = 30

export type AssetPreviewKind =
  | 'image'
  | 'pdf'
  | 'text'
  | 'csv'
  | 'json'
  | 'spreadsheet'
  | 'none'

/** 取小写扩展名（不含点）。只用于**已知格式**的预览分流，不参与安全判定。 */
export function fileExtensionOf(filename: string | null | undefined): string {
  const base = (filename ?? '').split(/[\\/]/).pop() ?? ''
  const at = base.lastIndexOf('.')
  return at > 0 ? base.slice(at + 1).toLowerCase() : ''
}

/**
 * 预览类型判定。
 *
 * 判定顺序：位图白名单 → pdf → csv → xlsx → json → text/plain → none。
 *
 * ⚠️ **扩展名必须参与**：后端的 mime 来自 magic number，CSV / JSON 都被嗅探成
 * `text/plain`，xlsx 被嗅探成 `application/zip`（ZIP 头）。只看 mime 的话
 * 前者会退化成纯文本、后者直接落到「不支持」—— 而用户上传的正是这两类。
 * 扩展名只用来**选渲染方式**，不参与任何安全判定：字节仍然走带 Bearer 的
 * `/raw`，服务端对非位图强制 attachment 的不变量不变。
 */
export function assetPreviewKindOf(
  mime: string | null | undefined,
  filename?: string | null,
): AssetPreviewKind {
  if (isPreviewableImageMime(mime)) return 'image'
  const base = (mime ?? '').split(';')[0].trim().toLowerCase()
  const ext = fileExtensionOf(filename)
  if (base === 'application/pdf') return 'pdf'
  if (ext === 'csv' || ext === 'tsv' || base === 'text/csv'
      || base === 'text/tab-separated-values') return 'csv'
  if (ext === 'xlsx'
      || base === 'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet') {
    return 'spreadsheet'
  }
  if (ext === 'json' || base === 'application/json') return 'json'
  if (base === 'text/plain' || base.startsWith('text/')) return 'text'
  return 'none'
}

/**
 * CSV / TSV 的分隔符。判定与 {@link assetPreviewKindOf} 同一口径（扩展名 + mime），
 * 必须成对使用：只把 .tsv 判成表格、却按逗号切列，整张表会塌成一列。
 */
export function csvDelimiterOf(
  mime: string | null | undefined,
  filename?: string | null,
): string {
  const base = (mime ?? '').split(';')[0].trim().toLowerCase()
  return fileExtensionOf(filename) === 'tsv' || base === 'text/tab-separated-values'
    ? '\t'
    : ','
}

export interface CsvPreview {
  rows: string[][]
  /** 行数或列数被截断（UI 要提示「仅显示前 N 行」）。 */
  truncated: boolean
}

/**
 * RFC 4180 风格的 CSV/TSV 解析（带引号、双引号转义、字段内换行、CRLF）。
 *
 * 只解析调用方已经截断好的文本（预览层先 `slice(0, TEXT_PREVIEW_BYTES)`），
 * 再加行/列双重上限：即使有人贴进一整个 256KB 的单行 CSV，也不会造出
 * 几十万个 DOM 单元格。**纯函数**，node 下可直接单测。
 */
export function parseCsvPreview(
  text: string,
  opts: { delimiter?: string; maxRows?: number; maxCols?: number } = {},
): CsvPreview {
  const delimiter = opts.delimiter ?? ','
  const maxRows = Math.max(1, Math.floor(opts.maxRows ?? TABLE_PREVIEW_ROWS))
  const maxCols = Math.max(1, Math.floor(opts.maxCols ?? TABLE_PREVIEW_COLS))
  const src = text.replace(/^\uFEFF/, '')
  const rows: string[][] = []
  let row: string[] = []
  let field = ''
  let inQuotes = false
  let truncated = false
  let extraCols = false

  const pushField = () => {
    if (row.length < maxCols) row.push(field)
    else { extraCols = true; truncated = true }
    field = ''
  }
  const endRow = (): boolean => {
    pushField()
    rows.push(row)
    row = []
    return rows.length >= maxRows
  }

  for (let i = 0; i < src.length; i++) {
    const ch = src[i]
    if (inQuotes) {
      if (ch === '"') {
        if (src[i + 1] === '"') { field += '"'; i++ }
        else inQuotes = false
      } else field += ch
      continue
    }
    if (ch === '"' && field === '') { inQuotes = true; continue }
    if (ch === delimiter) { pushField(); continue }
    if (ch === '\n' || ch === '\r') {
      if (ch === '\r' && src[i + 1] === '\n') i++
      if (endRow()) {
        // 到行上限：只有后面还有非空白内容才算真的截断（恰好 N 行 + 末尾换行
        // 不应提示「仅显示前 N 行」，那会让用户以为漏了内容）。
        truncated = /\S/.test(src.slice(i + 1))
        break
      }
      continue
    }
    field += ch
  }
  // 末行没有换行符：有内容才收；末尾换行已在循环里收过，不重复加空行。
  if (!truncated && (field !== '' || row.length > 0)) endRow()
  if (extraCols) truncated = true
  return { rows, truncated }
}

/** 把工作表单元格显示成文本（xlsx 解析库会给出 string/number/boolean/Date/null）。 */
export function spreadsheetCellText(value: unknown): string {
  if (value == null) return ''
  if (value instanceof Date) {
    if (Number.isNaN(value.getTime())) return ''
    const pad = (n: number) => String(n).padStart(2, '0')
    /*
     * read-excel-file 的 parseExcelDate 返回的是 **UTC+0** 的 Date（库源码注释
     * 原话）；这里必须用 getUTC*。用本地 getter 时，Asia/Shanghai 会把
     * `` 显示成 `08:00`，负时区还会退一天
     */
    const y = value.getUTCFullYear()
    const md = `${pad(value.getUTCMonth() + 1)}-${pad(value.getUTCDate())}`
    const hm = `${pad(value.getUTCHours())}:${pad(value.getUTCMinutes())}`
    return value.getUTCHours() === 0 && value.getUTCMinutes() === 0
      ? `${y}-${md}`
      : `${y}-${md} ${hm}`
  }
  return String(value)
}

/** 把 xlsx 的行列数据裁到预览上限，并把单元格转成文本。 */
export function normalizeSpreadsheetRows(
  data: readonly (readonly unknown[])[],
  maxRows: number = TABLE_PREVIEW_ROWS,
  maxCols: number = TABLE_PREVIEW_COLS,
): CsvPreview {
  const rows: string[][] = []
  let truncated = false
  const rowLimit = Math.max(1, Math.floor(maxRows))
  const colLimit = Math.max(1, Math.floor(maxCols))
  for (const raw of data) {
    if (rows.length >= rowLimit) { truncated = true; break }
    if (raw.length > colLimit) truncated = true
    rows.push(Array.from(raw.slice(0, colLimit), spreadsheetCellText))
  }
  return { rows, truncated }
}

export interface TextPreview {
  text: string
  shownBytes: number
  totalBytes: number
  truncated: boolean
}

/** 只解码前 cap 字节。fatal:false：截断落在多字节字符中间时给替换符而不是抛。 */
export function decodeTextPreview(
  head: Uint8Array,
  totalBytes: number,
  capBytes: number = TEXT_PREVIEW_BYTES,
): TextPreview {
  const limit = Math.max(0, Math.min(head.length, Math.floor(capBytes)))
  const text = new TextDecoder('utf-8', { fatal: false }).decode(head.subarray(0, limit))
  return { text, shownBytes: limit, totalBytes, truncated: totalBytes > limit }
}

export interface DownloadNameSource {
  id: string
  name: string
  filename: string
}

/** 去掉路径分隔符与控制字符；空/`.`/`..` 视为没有文件名。 */
function safeBaseName(raw: string): string {
  const base = raw.split(/[\\/]/).pop() ?? ''
  const cleaned = base.replace(/[\u0000-\u001f\u007f]/g, '').trim()
  return cleaned === '.' || cleaned === '..' ? '' : cleaned
}

export function downloadFilenameOf(asset: DownloadNameSource): string {
  return safeBaseName(String(asset.filename ?? ''))
    || safeBaseName(String(asset.name ?? ''))
    || `asset-${asset.id}`
}
