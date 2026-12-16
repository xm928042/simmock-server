/**
 * SSE（Server-Sent Events）增量解析与 wire-format 预览（纯逻辑，零 DOM/Vue 依赖）。
 *
 * 解析遵循 SSE 规范：
 * - 行结束符支持 `\r\n` / `\r` / `\n`，且可被任意 chunk 边界拆断；
 * - 以 `:` 开头的行是注释（忽略）；
 * - `data:` 多行以 `\n` 拼接，冒号后仅剥除一个空格；
 * - `event:` 缺省为 `message`；
 * - `id:` 仅在值不含 `\0` 时更新，并跨事件保留；
 * - 没有 `data:` 行的空事件块不产出帧。
 */
import type { SseEventSpec } from '../api/examples.ts'

export interface ParsedSseFrame {
  id: string | null
  event: string
  data: string
  raw: string
}

export interface SseStreamParser {
  feed(chunk: string): ParsedSseFrame[]
  flush(): ParsedSseFrame[]
}

export function createSseStreamParser(): SseStreamParser {
  let buffer = ''
  let pendingCR = false
  let lastEventId: string | null = null
  let eventType = ''
  let dataLines: string[] = []
  let rawLines: string[] = []
  let out: ParsedSseFrame[] = []

  function dispatch(): void {
    if (dataLines.length > 0) {
      out.push({
        id: lastEventId,
        event: eventType || 'message',
        data: dataLines.join('\n'),
        raw: rawLines.join('\n'),
      })
    }
    eventType = ''
    dataLines = []
    rawLines = []
  }

  function processLine(line: string): void {
    if (line === '') {
      dispatch()
      return
    }
    rawLines.push(line)
    if (line.startsWith(':')) return

    const colon = line.indexOf(':')
    const field = colon < 0 ? line : line.slice(0, colon)
    let value = colon < 0 ? '' : line.slice(colon + 1)
    if (value.startsWith(' ')) value = value.slice(1)

    if (field === 'data') {
      dataLines.push(value)
    } else if (field === 'event') {
      eventType = value
    } else if (field === 'id') {
      if (!value.includes('\0')) lastEventId = value
    }
  }

  function feed(chunk: string): ParsedSseFrame[] {
    out = []
    let text = chunk
    if (pendingCR) {
      if (text.startsWith('\n')) text = text.slice(1)
      pendingCR = false
    }
    for (const ch of text) {
      if (ch === '\r') {
        processLine(buffer)
        buffer = ''
        pendingCR = true
      } else if (ch === '\n') {
        if (!pendingCR) {
          processLine(buffer)
          buffer = ''
        }
        pendingCR = false
      } else {
        pendingCR = false
        buffer += ch
      }
    }
    return out
  }

  function flush(): ParsedSseFrame[] {
    out = []
    pendingCR = false
    if (buffer !== '') {
      processLine(buffer)
      buffer = ''
    }
    dispatch()
    return out
  }

  return { feed, flush }
}

export function formatSseWirePreview(events: SseEventSpec[]): string {
  const frames: string[] = []
  for (const ev of events ?? []) {
    const lines: string[] = []
    if (ev.id != null && ev.id !== '') lines.push(`id: ${ev.id}`)
    if (ev.event) lines.push(`event: ${ev.event}`)
    const data = ev.data ?? ''
    for (const line of data.split('\n')) lines.push(`data: ${line}`)
    frames.push(lines.join('\n'))
  }
  return frames.join('\n\n')
}
