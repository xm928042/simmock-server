// frontend/src/utils/varSuggest.ts
/**
 * `${…}` 输入联想的纯逻辑（VarInput 的 plain 分支 / VarTextArea 共用）。
 *
 * 从 `components/workbench/VarInput.vue` **搬出**，不是复制。
 * 原先这套「片段识别 + 候选构造 + 插入」只活在 VarInput 的 script setup 里，
 * VarTextArea 要用就只能再抄一份 —— 抄出来的第二份词法与排序必然漂移
 * （本项目已多次栽在「手写第二份词法器」上）。所以：
 * 片段识别只有本文件的 `typedTemplateFragment`；
 * 候选顺序只在 `buildVarSuggestions` 里定；
 * 替换起点只在 `insertSuggestion` 里用同一个正则算。
 *
 * 候选顺序 = 优先级：命名空间 → 真实变量 → 函数名。**不要**退化成
 * 「全部塞进 Set 再 sort().slice(0,40)」：函数清单有 400 条，排序后
 * request / path / vars.* 永远被截掉，打 `${` 只能看到 base64_* / date_* / faker.*。
 */

const BRACED_FRAGMENT_RE = /\$\{([\p{ID_Start}_$][\p{ID_Continue}$.]*)?$/u
const BARE_DOLLAR_FRAGMENT_RE = /(^|[^$])\$([\p{ID_Start}_][\p{ID_Continue}$.]*)?$/u

/** 光标前是否处在 `${xxx` 或裸 `$xxx`（排除 `$$`、`$数字`、`$空白`）里；是则返回已打的片段（可为空串），否则 null。 */
export function typedTemplateFragment(text: string): string | null {
  const src = text || ''
  const braced = BRACED_FRAGMENT_RE.exec(src)
  if (braced) return braced[1] ?? ''
  const bare = BARE_DOLLAR_FRAGMENT_RE.exec(src)
  if (bare) return bare[2] ?? ''
  return null
}

/**
 * 输入单字符 `{` 且紧跟 `$` 时自动闭合为 `${|}`。
 * 退格、删除、多字符粘贴或光标后已有 `}` 时返回 null。
 */
export function autoCloseTemplateBrace(
  prevText: string,
  nextText: string,
  caretAfterInput: number,
): { text: string; caret: number } | null {
  const prev = prevText || ''
  const next = nextText || ''
  if (next.length !== prev.length + 1) return null
  if (!Number.isFinite(caretAfterInput) || caretAfterInput < 2 || caretAfterInput > next.length) {
    return null
  }
  if (next[caretAfterInput - 1] !== '{' || next[caretAfterInput - 2] !== '$') return null
  if (prev.slice(0, caretAfterInput - 1) !== next.slice(0, caretAfterInput - 1)) return null
  if (prev.slice(caretAfterInput - 1) !== next.slice(caretAfterInput)) return null
  if (next[caretAfterInput] === '}') return null
  return {
    text: next.slice(0, caretAfterInput) + '}' + next.slice(caretAfterInput),
    caret: caretAfterInput,
  }
}

export interface VarSuggestOptions {
  /** 项目级变量名（`vars.global.*`）。调用方按现有名册顺序传，本函数不排序。 */
  globalNames: string[]
  /** 接口级变量名（`vars.interface.*`）。 */
  interfaceNames: string[]
  /** 函数名清单（含指令与带参展示名，本函数负责过滤）。 */
  functionNames: string[]
}

/**
 * 联想候选。`query` 是 `typedTemplateFragment` 已提取出的片段（如 `vars.gl`，
 * 可为空串 = 刚打出 `${`）。是否「处在 `${` 里」由调用方先用
 * `typedTemplateFragment` 判断；本函数只做「前缀过滤 + 排序 + 截断」。
 */
export function buildVarSuggestions(query: string, opts: VarSuggestOptions): string[] {
  const typed = query || ''

  // 顺序 = 优先级：命名空间 → 真实变量 → 函数名。
  const head: string[] = ['request', 'path', 'faker']
  for (const n of opts.interfaceNames || []) head.push(`vars.interface.${n}`)
  for (const n of opts.globalNames || []) head.push(`vars.global.${n}`)

  const fnPart: string[] = []
  for (const n of opts.functionNames || []) {
    // 只收「能放进 ${...} 的标识符」：清单里混着指令（`$if`/`$raw`/`$${ 转义`）
    // 与带参展示名（`${repeat(arr)}`），插进去是非法语法。
    if (!/^[A-Za-z_][\w.]*$/.test(n)) continue
    // 文档占位名（`path.x` / `vars.global.x` / `vars.interface.x`）也是清单里的
    // 条目，但插入后运行时必然「变量未定义」—— 以 `.x` 结尾的一律不收。
    if (/(^|\.)x$/.test(n)) continue
    fnPart.push(n)
  }

  // 复制后再排序：不修改调用方传进来的数组（Set 迭代顺序即调用方给的顺序）。
  const ordered = [...new Set([...head, ...fnPart.sort()])]
  return ordered.filter((n) => n.startsWith(typed)).slice(0, 40)
}

function hasEvenUnescapedDoubleQuotes(slice: string): boolean {
  let count = 0
  let escaped = false
  for (let i = 0; i < slice.length; i += 1) {
    const ch = slice[i]
    if (escaped) {
      escaped = false
      continue
    }
    if (ch === '\\') {
      escaped = true
      continue
    }
    if (ch === '"') count += 1
  }
  return count % 2 === 0
}

function findTemplateReplaceEnd(src: string, openIdx: number, tailStart: number): number {
  if (src[tailStart] === '}') return tailStart + 1
  let braceDepth = 0
  for (let j = tailStart; j < src.length; j += 1) {
    const ch = src[j]
    if (ch === '\n' || ch === '\r') break
    if (ch === '$' && src[j + 1] === '{') break
    if (ch === '{') {
      braceDepth += 1
      continue
    }
    if (ch === '}') {
      if (braceDepth > 0) {
        braceDepth -= 1
        continue
      }
      if (hasEvenUnescapedDoubleQuotes(src.slice(openIdx + 2, j))) {
        return j + 1
      }
      break
    }
  }
  return tailStart
}

/**
 * 把候选补全进 `${...}`。
 *
 * `caret` 之前的文本里，若以未完成的 `${片段` 结尾，则把整段 `${...}`
 * （含选区及同一占位符内紧随其后的旧内容与闭合 `}`，不跨行、不越过下一处 `${`、
 * 也不误吞未闭合 JSON 字符串的外层 `}`）替换为 `${value}`；没有片段就在选区处
 * 插入 `${value}`。返回的新 caret 落在 `}` 之后。
 */
export function insertSuggestion(
  text: string,
  caret: number,
  value: string,
  selectionEnd?: number,
): { text: string; caret: number } {
  const src = text || ''
  const at = Math.max(0, Math.min(Number.isFinite(caret) ? caret : src.length, src.length))
  const rawEnd = selectionEnd === undefined || !Number.isFinite(selectionEnd) ? at : selectionEnd
  const selEnd = Math.max(at, Math.min(rawEnd, src.length))
  const before = src.slice(0, at)
  const braced = BRACED_FRAGMENT_RE.exec(before)
  if (braced) {
    const start = braced.index
    const replaceEnd = findTemplateReplaceEnd(src, start, selEnd)
    const inserted = '${' + value + '}'
    return {
      text: src.slice(0, start) + inserted + src.slice(replaceEnd),
      caret: start + inserted.length,
    }
  }
  const bare = BARE_DOLLAR_FRAGMENT_RE.exec(before)
  const start = bare ? bare.index + bare[1].length : at
  const inserted = '${' + value + '}'
  return {
    text: src.slice(0, start) + inserted + src.slice(selEnd),
    caret: start + inserted.length,
  }
}
