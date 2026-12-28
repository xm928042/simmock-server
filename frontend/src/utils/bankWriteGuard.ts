/**
 * 写操作试运行的红色确认闸门 + 请求上下文采集。
 *
 * 从 DataBankDrawer 抽出来共用：数据银行抽屉的「试运行」和前后置步骤的
 * 「试运行这一步」是同一条破坏性路径，必须只有一份实现——两处各写一遍
 * 迟早会漏掉某处，而漏掉的后果是写操作不经确认直接落库。
 *
 * 采集请求上下文：参数化写入（`WHERE id = :request.query.id`）
 * 恰恰是最该被红框拦住的形态，而它按定义无法在界面上"试一下"——运行前
 * 没人给得出那个 id。ctx 由用户在运行时贴 JSON 提供，前后端两端同一份。
 *
 * 本仓库前端**没有测试运行器**（无 vitest/jest），按既有约定
 * 用 node 的类型剥离跑 `frontend/scripts/` 下**已入库**的 .mts 脚本
 * （入库理由见 scripts/README.md：/tmp 会被清空，而这些断言是本文件唯一的
 * 防回归证据；放在 scripts/ 不在 tsconfig 的 include 里，不进 vue-tsc / vite）。
 *
 * cd frontend && node --experimental-strip-types \
 * import ./scripts/register-guard-hook.mjs \
 * scripts/bank-write-guard.placeholder.test.mts
 * cd frontend && node --experimental-strip-types \
 * import ./scripts/register-guard-hook.mjs \
 * scripts/bank-write-guard.parse.test.mts
 * cd frontend && node --experimental-strip-types \
 * import ./scripts/register-guard-hook.mjs \
 * scripts/bank-write-guard.table-name.test.mts
 * # 或整组一起跑（CI 的 `npm test` 跑的就是这条）：
 * cd frontend && npm test
 *
 * 预期各自末行「N passed, 0 failed」，退出码 0。当前基线：
 * **31 + 34 + 51 = 116 条断言全过**（加上 matchOps 的 53 条与 pickRule / sqlFormat /
 * opCaptureRules 三组，前端共 250 条），node v24。`--import` 那行是 node 解析钩子，
 * 替 vite 补 `@/` 别名与无扩展名相对路径——没有它连本文件都 import 不进来。
 * 红了先判断是实现错还是断言错——**不要改断言去迁就实现**。
 *
 * 断言清单（3 个脚本 / 116 条）：
 *
 * 1) mayHaveBindPlaceholder（31 条，5 组）
 * 必问（14 条）= 后端 sql_bind_placeholders **实测会命中**的串逐条点名：
 * request.query.* / headers.*（含 `-`@`）/ body.*（多级）/ body 整体 /
 * **:request.path、:request.method** / :response.body.*、:response.status /
 * 一句多占位 / 前后空白 / 大写段名 / 多级点段。改任一侧都会红。
 * 必不问（9 条）= 后端实测**不**命中：非参数化写（最常见形态，零打扰）、
 * 无 WHERE 删、普通读、串里 `a:b`、**`12:30.00`（段首是数字）**、
 * 注释里 `: x.y`（冒号后有空格）、缺点号的 `:request`、空串。
 * 刻意偏宽（4 条）= 后端不认仍先问：`:Vars.x`、`:Request.query.x`、
 * `:resp.onse.x`（拼错段名，后端会 400 点名，先问给用户改的机会）、
 * 以及非 ASCII 段名 `:变量.x` 判**不问**（后端 ASCII 正则同样不认，问了
 * 也修不好——这是"偏宽"的例外，别把它当偏宽的例子）。
 * 鲁棒性（4 条）：null/undefined/0/{} 一律不抛、返回 false。
 * 幂等（1 条）：同一输入连调两次仍为 true——带 /g 的模块级共享正则会因
 * lastIndex 粘连而第二次返回 false，钉死"单跑绿、连点两次错"的坑。
 * 2) parseRequestContextInput（30 条，5 组）+ formatDuplicateKeyList（4 条）
 * 「解析失败不静默吞」的承重处：
 * 空（4 条）：三种空白形态与 `{}` 都放行成 ctx={}（显式"不绑"，不是错误），
 * 且空输入的 ctx 必须是真·空对象（否则 JSON.stringify 会丢字段）。
 * 合法对象（5 条）：原样透传（键序不重排）；**值层面**的 0/false/数组必须
 * 放行（它们是合法参数，不是"非对象"）；`response` 段放行；容忍前后空白。
 * 非法 JSON（7 条）：6 种坏串 + 截断串都要报错，且提示里带得动的信息。
 * 能 parse 但不是对象（9 条）：null/[]/[{}]/0/false/"x"/42 全部挡下
 * `0` 尤其危险（element-plus inputValidator 约定假值即放行，
 * return true 就会把 0 当 ctx 发出去、被后端 pydantic 拒成 422）。
 * 非法类型（5 条）：null/undefined 视为不绑；0/123/true 不炸且按非对象挡下。
 * formatDuplicateKeyList（4 条）：重复键提示的键名串——带行号 / 无行号不漏
 * undefined / 超过 3 条报余数 / 空列表给空串（调用方无需再判空）。
 * 检测在后端（解析前原文），前端这里只保证提示不丢信息。
 *
 * 3) guessTableName（51 条 / scripts/bank-write-guard.table-name.test.mts）
 * 红框文案「该操作将写入表 X」的**唯一**输入源，而那句话本系列刚被改过：
 * 前本函数**零断言**。分组：
 * 写入动词（15 条）：update / delete from / insert into 三个分支；关键字与表名
 * 之间是**空白**（换行、缩进都算）；关键字优先于 from 兜底（子查询里的 from、
 * `insert into dst select * from src` 都不得抢跑）；分号与前后置注释不影响。
 * 引号与点分段（12 条）：`` `db`.`t` ``、`"db"."t"`、反引号+双引号混写、裸引号表名
 * 猜不出（8 条）：`SELECT 1` / 空串 / 纯空白 → 「未知表」；`truncate` 与
 * `replace into` 都是 **MySQL 写操作**但动词不在白名单 → 「未知表」
 * （**安全降级不是错名**，钉住它免得有人随手加白名单把整条正则改坏）。
 * 鲁棒性（5 条）：null/undefined/0/false/{} 一律不抛、返回「未知表」。
 * `{}` 这条是 补断言时**当场变红**的（原本 `sql || ''` 放 truthy 的
 * 非字符串过、炸在 s.match 上），已把实现改成 `String(sql ?? '')`。
 * 技术上真正的原因是：本文件三个纯函数里只有本函数对入参调 **String 方法**
 * （`s.match`），另两个走 `RegExp.test` / `String()`，本身就会隐式转型。
 * **但要说清：这不是修线上崩溃**——后端 pydantic
 * （backend/app/schemas/bank.py:106）把 sql_text 声明成 `str | None`，
 * 非字符串过不了后端校验，生产路径上到不了这里。改它是让本函数对自己的
 * 契约诚实（尽力猜、猜不出返回「未知表」，而不是抛）：
 * 哪天这个字段被放宽、或脏数据从非 pydantic 路径进来，红框那句兜底文案
 * 抛异常会让整条红框连同行数预览一起消失，比说错表名更糟。
 * 已知反例（5 条，其中 4 条是 **characterization 基线、不是期望行为**）：
 * 关键字后面紧跟的 token 会被无脑当表名（`delete from where id=1` → `where`）、
 * 字符串字面量里的动词会被当真。那几条 SQL 本身语法非法/是只读语句，走不到
 * 红框；固化现状只为有人改这条正则时会被告知"这里的行为变过了"。三段表名截断
 * 到两段则是 docstring **明写**的契约上限，不是反例。
 * 红框整句（7 条）：三条判据绑在一起 —— ① 源码形态仍是
 * `return tr('bankWriteGuard.confirmText', { table: guessTableName(sql), … })`
 * （句子走哪个目录键、表名从哪个口进来，都被钉住）；② 调**导出函数**渲染，
 * 与写死的中文逐字比对「有 WHERE / 无 WHERE / 猜不出表名」三种整句；
 * ③ **"confirmWriteRun 确实调用 draftWriteConfirmText"**（句子只有一份实现）。
 * 另加"5 种带引号形态的输出无引号残留"。**这里踩过一次坑**：第一版在本测试
 * 文件里抄了一份模板串来渲染，于是改文案后 `npm test` 仍 EXIT=0——假绿灯；
 * 读真源码才把"改文案"变成可失败的断言。
 * （任务 8）：模板串搬进 `draftWriteConfirmText`（草稿试运行的
 * preview 端点弹同一句红框，两处各写一遍必然漂移），抠取点跟着搬。
 * 句子搬进语言目录，源码里不再有模板串可抠；
 * 判据换成上面三条（键名 + 供值口 + 整句渲染），**强度不变**。
 * 变异验证：重跑 4 个变异体 —— 目录改一个词红 3 条、供值口换裸 sql
 * 红 4 条、confirmWriteRun 自己拼红 1 条、目录键名改错一位红 4 条，**全部变红**。
 *
 * ============================ 改这个文件前先知道三件事 ============================
 * 1) **mayHaveBindPlaceholder 不是正确性依据**，只是"要不要问用户"的 UX 提示。
 * 真正判定缺哪个占位的是后端（sql_bind_placeholders），它猜错了后端仍会 400
 * 点名那个占位。唯一硬要求是**超集**：后端会认的，前端一定要问。
 * 2) **请求上下文输入框高约 52px**（element-plus 结构性限制：message-box 的
 * el-input 只透传 type/placeholder/class，rows 默认 2）。可用但看不全
 * 粘贴 JSON 不受影响，期望形状同时出现在 message 正文与 placeholder。
 * 要变高得在 styles/theme.css 给 .el-message-box textarea 加 min-height。
 * 3) `request_ctx` 是**运行时输入，不落库**（产品决策：不做参数持久化）。
 * 用户在上下文里贴的 token/口令只活在这一次请求里：bank.py 不写日志、
 * main.py 无缓冲请求体的中间件。
 * ===========================================================================
 */

import { i18n } from '../locales/index.ts'
import { jsonErrorInlineText, normalizeJsonEdgeWhitespace } from './jsonErrorText.ts'

/** 目录取值：调用时取，切语言后立即生效。 */
const tr = (key: string, named?: Record<string, unknown>): string =>
  i18n.global.t(key, named ?? {}) as string
import { ElMessageBox } from 'element-plus'
import { countBankOperation, type BankOperation } from '@/api/bank'
import { checkJsonDuplicates, type JsonDuplicateKey } from '@/api/template'

/**
 * SQL 里是否**可能**有需要绑定值的占位（`:标识符.` 形态）。
 *
 * 唯一必须成立的不变量是【超集】：后端 sql_bind_placeholders 会认的占位，
 * 代价是用户被后端 400 堵死、而界面里**没有任何地方能填**。
 *
 * 也就是说这个判定**不是正确性依据**，只是"要不要问用户"的 UX 提示：
 * 真正判定缺哪个占位的是后端，猜错了它仍会 400 点名那个占位。
 *
 * 口径与后端 _BIND_RE/_BIND_RESPONSE_RE 对齐：冒号 + 标识符（首字符必须是
 * 字母/下划线）+ 点。段首限制成字母**不会漏问**——后端只认 :request. 与
 * response. 两个前缀，都是字母开头。
 *
 * 仍然"偏宽"处：未知前缀（:Vars.x）、大小写不同（:Request.query.x）、
 * 拼错段名（:resp.onse.x）一律先问，后端说它不认也无妨（留空即可）。
 * 而 `12:30.00`（段首是数字）、注释里的 `: x.y`（冒号后有空格）不触发
 * 这两类后端同样不认，多问纯属打扰。**手册里"偏宽"的例子要取自上面这一段。**
 */
export function mayHaveBindPlaceholder(sql: string): boolean {
  return /:[A-Za-z_][A-Za-z0-9_]*\./.test(sql || '')
}

/**
 * 从 SQL 里猜表名（点分段 `db`.`t` / db.t / t 整体吞掉）；猜不出给「未知表」。
 *
 * `String(sql ?? '')` 而非 `sql || ''`：后者放 truthy 的非字符串（{}、[]）过，
 * 然后炸在 s.match 上——而本文件另两个被测函数（mayHaveBindPlaceholder 的正则
 * .test、parseRequestContextInput 的显式 String）都保证任何入参不抛。
 * 三者口径必须一致：红框那句「该操作将写入表 X」是脏数据下唯一还能显示的兜底文案，
 * 在这里抛异常会让整条红框连同行数预览一起消失，比说错表名更糟。
 */
export function guessTableName(sql: string): string {
  const s = String(sql ?? '')
  const seg = '[`"]?[\\w]+[`"]?(?:\\.[`"]?[\\w]+[`"]?)?'
  const m = s.match(new RegExp(`\\b(?:update|delete\\s+from|insert\\s+into)\\s+(${seg})`, 'i'))
    || s.match(new RegExp(`from\\s+(${seg})`, 'i'))
  const name = (m?.[1] || '').replace(/[`"]/g, '')
  return name || tr('bankWriteGuard.unknownTable')
}

export type RequestContextOutcome =
  /** SQL 里没有 `:x.` 形态：不必打扰用户，按无上下文试运行（与历史一致） */
  | { status: 'skip' }
  /** 用户填了（留空也算填：显式选了"不绑"，而不是"还没填"） */
  | { status: 'given'; ctx: Record<string, unknown> }
  /** 用户关掉了输入框 → 调用方必须中止，不要带着空 ctx 往下跑 */
  | { status: 'cancelled' }

/**
 * 解析用户在输入框里贴的请求上下文。纯函数（不碰 element-plus，可单测）。
 *
 * - 空 → { ok: true, ctx: {} }：显式选择"不绑"，不是错误（后端会点名缺哪个占位）
 * - 非法 JSON / 非对象（null、数组、0、false、"x"）→ { ok: false, error: 可操作提示 }
 *   **不静默吞**：静默放过等于让用户以为填好了，然后吃一个看不懂的 400/422
 */
export function parseRequestContextInput(
  raw: string,
): { ok: true; ctx: Record<string, unknown> } | { ok: false; error: string } {
  // String(...) 而非 (raw || '').trim()：后者对 123 这类真值非字符串会在
  // .trim() 上抛 TypeError（而 0/null 反而侥幸不抛，更难查）
  const src = String(raw ?? '')
  const s = src.trim()
  if (!s) return { ok: true, ctx: {} }
  const srcForParse = normalizeJsonEdgeWhitespace(src)
  let parsed: unknown
  try {
    parsed = JSON.parse(srcForParse)
  } catch (e: any) {
    // JSON.parse 的英文原文不上屏：翻成「第 N 行第 M 列：原因」
    return {
      ok: false,
      error: tr('bankWriteGuard.jsonParseFailed', {
        msg: jsonErrorInlineText(e, srcForParse),
      }),
    }
  }
  // 用 s 判空而不是 parsed：`0` / `false` / `""` 都能 JSON.parse 成功，但它们不是
  // 上下文对象，放行过去会被后端 pydantic 拒成 422（比就地提示难懂得多）
  if (parsed === null || typeof parsed !== 'object' || Array.isArray(parsed)) {
    return { ok: false, error: tr('bankWriteGuard.ctxMustBeObject') }
  }
  return { ok: true, ctx: parsed as Record<string, unknown> }
}

/**
 * 把重复键列表拼成一句可读的键名串（数据银行 Headers 与请求上下文共用）。
 *
 * 只点名前 3 条、其余报数量：重复键通常就一两个，真写了一串时把输入框撑爆
 * 反而看不到重点；「另有 N 个」保证用户知道还有别的要改。
 * 行号可能缺失（后端定位索引的保守回退），缺失时只给键名，**不输出 undefined**。
 */
export function formatDuplicateKeyList(
  dups: readonly { key: string; line?: number | null }[],
): string {
  if (!dups.length) return ''
  const parts = dups.slice(0, 3).map((d) =>
    d.line == null
      ? tr('bankWriteGuard.ctxDuplicateKey', { key: d.key })
      : tr('bankWriteGuard.ctxDuplicateKeyAt', { key: d.key, line: d.line }))
  const more = dups.length > 3
    ? tr('bankWriteGuard.ctxDuplicateMore', { n: dups.length - 3 })
    : ''
  return parts.join(tr('bankWriteGuard.ctxDuplicateSep')) + more
}

/**
 * 解析前原文的重复键（后端检测；数据银行 Headers 与请求上下文共用）。
 *
 * 检查器不可用时返回空列表、**不阻断主流程**：重复键检测是增量提示，不是
 * 新闸门；主流程随后自己也会发请求，两端解析口径差异不该让用户卡在弹窗里。
 */
export async function findJsonDuplicateKeys(text: string): Promise<JsonDuplicateKey[]> {
  if (!text.trim()) return []
  try {
    const { data } = await checkJsonDuplicates(text, { silent: true })
    return data.valid ? data.duplicates : []
  } catch {
    return []
  }
}

/**
 * 让用户贴一份请求上下文 JSON（运行时输入，不落库）。
 *
 * 形态与后端 bind_sql_params 的 ctx 一致：query / headers / body / path /
 * method，另可选 response（试运行没有真实请求，:response.* 只能手填）。
 * 留空 = 不绑：交给后端判定，届时它会点名缺哪个占位。
 *
 * 输入框用的是 element-plus 现成能力（ElMessageBox.prompt + inputType:
 * 'textarea'，与 MatchCondRow 的正则测试同一形态），不自造组件。
 * 已知限制：el-input 只接 type/placeholder/class，
 * 不透传 rows/autosize，所以多行框固定 ~52px 高（内容 136px，需内部滚动）。
 * 想变高得在全局样式里给 .el-message-box textarea 加 min-height
 * 属 styles/theme.css，本次范围外，留给后续；粘贴 JSON 不受影响（粘进去即可）。
 *
 * 重复键：`JSON.parse` 会静默「后者覆盖」，而检测必须在解析前
 * 拿原文——前端没有权威 JSON 词法器，所以发后端检查。发现重复键时**不静默
 * 放过**：弹说明 → 重新打开输入框并预填原文。
 */
export async function promptRequestContext(
  sql: string,
): Promise<RequestContextOutcome> {
  if (!mayHaveBindPlaceholder(sql)) return { status: 'skip' }
  const sample = JSON.stringify({ query: {}, headers: {}, path: '', method: 'GET' }, null, 2)
  // 上一轮被重复键拦下的原文；只在本函数内流转，不落库
  let draft = ''
  for (;;) {
    let value: string
    try {
      ;({ value } = await ElMessageBox.prompt(
        tr('bankWriteGuard.ctxPrompt', { sample }),
        tr('bankWriteGuard.ctxPromptTitle'),
        {
          inputType: 'textarea',
          inputPlaceholder: sample,
          inputValue: draft,
          confirmButtonText: tr('bankWriteGuard.ctxPromptConfirm'),
          cancelButtonText: tr('bankWriteGuard.cancel'),
          // 解析失败就地提示并阻止提交（element-plus：返回字符串即报错）
          inputValidator: (v: string) => {
            const r = parseRequestContextInput(v)
            return r.ok ? true : r.error
          },
        },
      ))
    } catch {
      return { status: 'cancelled' }
    }
    // 走一遍纯函数而不是"假定 validator 拦住了"：万一它日后被改松，
    // 坏 ctx 也不会进请求体（宁可退化成"不绑"，让后端点名缺哪个占位）
    const parsed = parseRequestContextInput(value)
    if (!parsed.ok) return { status: 'given', ctx: {} }

    const dups = await findJsonDuplicateKeys(value)
    if (!dups.length) return { status: 'given', ctx: parsed.ctx }

    draft = value
    try {
      await ElMessageBox.alert(
        tr('bankWriteGuard.ctxDuplicateKeys', { keys: formatDuplicateKeyList(dups) }),
        tr('bankWriteGuard.ctxDuplicateTitle'),
        { type: 'warning' },
      )
    } catch {
      // 关掉 alert（Esc / 遮罩）也继续回到输入框：本轮绝不能带着重复键往下跑
    }
  }
}

/** 行数不可预览时的文案（draftWriteConfirmText 共用同一句）。是函数：
 *  常量在 import 时求值一次，切语言会冻结。 */
export function countUnavailableText(): string {
  return tr('bankWriteGuard.countUnavailable')
}

/**
 * 写操作红框的整句文案 —— **唯一**来源。
 *
 * 为什么抽出来：草稿试运行（BankOpDialog 的 ▶，走 bank-operations/preview 拿
 * `affected_rows` / `count_unavailable`）也要弹同一句红框。两处各写一遍模板串，
 * 迟早漂移出一句「抽屉里说写入表 users、弹窗里说写入表未知表」的红框。
 * 已保存操作的走 `countBankOperation` 拿行数，草稿走 preview 端点自己算，
 * 差别只在 `countText` 怎么来，句子必须逐字相同。
 */
export function draftWriteConfirmText(sql: string, countText: string, hasWhere: boolean): string {
  return tr('bankWriteGuard.confirmText', {
    table: guessTableName(sql),
    count: countText,
    noWhere: hasWhere ? '' : tr('bankWriteGuard.noWhere'),
  })
}

/**
 * 写操作的红框闸门（approveOperationRun 的写分支，两处调用点共用）。
 *
 * 规则（与后端 is_write + 写闸门一致）：
 * - 先调 COUNT 拿预估影响行数；COUNT 失败（如 INSERT / 多表更新）按未知处理
 * - 无 WHERE，或影响 > 1 行 → 弹红框确认；影响 1 行且有 WHERE → 免确认
 * - 用户点取消 → 返回 **false**，调用方必须真的不执行
 *
 * requestCtx 给了就带给 COUNT，红框里的行数才是"按这份参数"算出来的。
 */
export async function confirmWriteRun(
  projectId: string, row: BankOperation,
  requestCtx?: Record<string, unknown>,
  apiId?: string | null,
): Promise<boolean> {
  const sql = row.sql_text || ''
  const hasWhere = /\bwhere\b/i.test(sql)
  let countText = tr('bankWriteGuard.rowsAfterExec')
  let needConfirm = true
  try {
    const { data } = await countBankOperation(projectId, row.id, requestCtx, apiId)
    if (data.count == null || data.count_unavailable) {
      countText = tr('bankWriteGuard.rowsAfterExec')
      needConfirm = true
    } else {
      const byParam = Object.keys(requestCtx ?? {}).length > 0
      countText = tr('bankWriteGuard.countRows', { count: data.count })
        + (byParam ? tr('bankWriteGuard.countByParam') : '')
      needConfirm = !hasWhere || data.count > 1
    }
  } catch {
    /* COUNT 失败（如 INSERT/多表更新 400，拦截器已提示）：行数未知，照样红框确认 */
  }
  if (!needConfirm) return true
  try {
    await ElMessageBox.confirm(
      draftWriteConfirmText(sql, countText, hasWhere),
      tr('bankWriteGuard.confirmTitle'),
      {
        type: 'error',
        confirmButtonText: tr('bankWriteGuard.confirmOk'),
        cancelButtonText: tr('bankWriteGuard.cancel'),
      },
    )
    return true
  } catch {
    return false
  }
}

/** Confirms a backend two-hop `preview_only`/`need_confirm` response before resending with `confirm_token`. */
export async function confirmTwoHopWrite(
  row: BankOperation,
  preview: {
    preview_sql?: string | null
    estimated_rows?: number | null
  },
  requestCtx?: Record<string, unknown>,
): Promise<boolean> {
  const est = typeof preview.estimated_rows === 'number' && Number.isFinite(preview.estimated_rows)
    ? preview.estimated_rows
    : null
  const byParam = Object.keys(requestCtx ?? {}).length > 0
  const countText = est == null
    ? tr('bankWriteGuard.rowsAfterExec')
    : tr('bankWriteGuard.countRows', { count: est }) + (byParam ? tr('bankWriteGuard.countByParam') : '')
  const summary = preview.preview_sql
    || row.sql_text
    || (row.op_type === 'redis_cmd'
      ? `${(row.redis_command || '').toUpperCase()} ${(row.redis_args || []).join(' ')}`.trim()
      : `${(row.http_method || 'POST').toUpperCase()} ${row.http_url || ''}`.trim())
  const message = row.op_type === 'db_query'
    ? draftWriteConfirmText(summary, countText, /\bwhere\b/i.test(summary))
    : tr('bankWriteGuard.confirmNonSqlText', { summary, count: countText })
  try {
    await ElMessageBox.confirm(
      message,
      tr('bankWriteGuard.confirmTitle'),
      {
        type: 'error',
        confirmButtonText: tr('bankWriteGuard.confirmOk'),
        cancelButtonText: tr('bankWriteGuard.cancel'),
      },
    )
    return true
  } catch {
    return false
  }
}

/** 放行凭证：requestCtx 为 undefined = 按无上下文试运行（与历史调用一致） */
export interface OperationRunApproval {
  requestCtx: Record<string, unknown> | undefined
}

/**
 * 「试运行」前的统一入口：先采集 ctx，再过写闸门，返回放行凭证。
 * 返回 null = 用户取消（输入框或红框），调用方必须真的不执行。
 *
 * 只读 db_query 没有红框，但同样需要 ctx——否则参数化读操作在界面上照样没处填参数。
 * http_request 一律不碰 ctx（见下方注释）。写操作的红框闸门与表名猜测仍只有
 * confirmWriteRun 一份实现。
 */
export async function approveOperationRun(
  projectId: string, row: BankOperation,
  apiId?: string | null,
): Promise<OperationRunApproval | null> {
  // 只有 db_query 才问上下文：http_request 分支根本不收 binds（后端走
  // run_http_request(op)），问出来的 ctx 会被原样丢弃——而脏数据里 http 操作
  // 是可能残留带占位的 sql_text 的（_validate_operation_payload 对 http 类型
  // 只校验 http_url、**不清空** sql_text），那样用户会白填一个框。
  let requestCtx: Record<string, unknown> | undefined
  if (row.op_type === 'db_query') {
    const prompt = await promptRequestContext(row.sql_text || '')
    if (prompt.status === 'cancelled') return null  // 用户关掉输入框 → 中止
    requestCtx = prompt.status === 'given' ? prompt.ctx : undefined
  }
  if (row.op_type === 'db_query' && row.is_write) {
    if (!(await confirmWriteRun(projectId, row, requestCtx, apiId))) return null
  }
  return { requestCtx }
}
