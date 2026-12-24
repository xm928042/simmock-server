// frontend/src/utils/varTokens.ts
export interface VarSpan { open: number; end: number; inner: string; closed: boolean }
export type VarKind = 'function' | 'global' | 'interface' | 'interface-missing' | 'request' | 'faker' | 'path' | 'path_params' | 'upstream' | 'plain' | 'unknown' | 'unclosed';

/** 与后端 _scan_placeholders 同语义：括号配对扫描（`{` 进栈/`}` 出栈），跳过引号内括号，`$${` 为转义字面量。
 * 唯一有意分歧：未闭合时后端按字面量跳过并继续向后扫描（可能渲染后方合法占位符），
 * 前端为提示明确起见标整段红并截断（保守红，R2-D4 备注）。 */
export function scanVarSpans(text: string): VarSpan[] {
  const out: VarSpan[] = [];
  let i = 0;
  while (i < text.length) {
    // $${ → 转义字面量 ${，不产出 span（后端 expr=None 同语义）
    if (text.startsWith('$${', i)) { i += 3; continue; }
    if (!text.startsWith('${', i)) { i++; continue; }
    const open = i;
    let depth = 1, j = open + 2, inS = false, inD = false;
    while (j < text.length && depth > 0) {
      const ch = text[j];
      if (inS) { if (ch === '\\') j++; else if (ch === "'") inS = false; }
      else if (inD) { if (ch === '\\') j++; else if (ch === '"') inD = false; }
      else if (ch === "'") inS = true;
      else if (ch === '"') inD = true;
      else if (ch === '{') depth++;
      else if (ch === '}') depth--;
      j++;
    }
    if (depth === 0) { out.push({ open, end: j, inner: text.slice(open + 2, j - 1), closed: true }); i = j; }
    else { out.push({ open, end: text.length, inner: text.slice(open + 2), closed: false }); break; }
  }
  return out;
}

export interface ClassifyCtx { functions: Set<string>; interfaceVars: Set<string> }

/**
 * 文本里有没有需要送后端渲染的内容。
 *
 * 复用 `scanVarSpans`（含 `$${` 转义与未闭合保守判定），不另写正则
 * 「试一试」的零引用快速路径与分批过滤都以此为准。
 *
 * `$${` 不产出 span，但**必须算作引用**：后端 `render_refs` 会把它还原成
 * 字面量 `${`（escape-only 也走渲染，与 step_runner 同口径）。若这里判 false，
 * 该字段被零引用快速路径跳过，预判显示 `$${x}` 而真跑（后端渲染后）拿到
 * `${x}` —— 两条路给出不同正文。
 */
export function hasVarReferences(text: string): boolean {
  return scanVarSpans(text).length > 0 || text.includes('$${')
}

/**
 * 自动识别守卫：
 * 已知函数 / vars.interface.（接口级变量，按名单判存在）/ vars.global.（项目级变量，唯一规范名）/
 * request / faker / path / path_params / upstream（后紧跟 `.` / `(` / `[`）判可渲染；
 * vars.interface. 缺失名判 interface-missing，其余 unknown（当纯文本）。
 *
 * 口径：
 * `vars.global` 是项目级变量的**唯一**名字，`vars.project` 不再识别 —— 硬切，
 * 不是别名。旧模板里的 `${vars.project.x}` 在前端会着成纯文本（求值归后端管）。
 * `vars.interface` 是接口级变量的**唯一**名字（本接口的持久值 + 本次请求期捕获）。
 * 旧名 `vars.bank` 同样**硬切、不再识别**：后端 `_HEADER_KNOWN_NS` 现在只有
 * `vars.interface.`，旧写法走后端「命名空间不存在」那支。前端若还认它，就会
 * 反过来制造三方不一致——「前端着色成可渲染、后端报命名空间不存在」。
 */
export function classifyInner(inner: string, ctx: ClassifyCtx): VarKind {
  const s = inner.trim();
  if (!s) return 'unknown';
  if (s.startsWith('vars.interface.')) return ctx.interfaceVars.has(s.slice('vars.interface.'.length)) ? 'interface' : 'interface-missing';
  if (s.startsWith('vars.global.')) return 'global';
  // ⚠️ `path_params` 必须在列：手册 §7.2 明确写 `path.id` 与 `path_params.id` **等价**，
  // 后端 `_HEADER_KNOWN_NS` 也已收录 —— 前端少了它就会"后端渲染、前端不着色"。
  // ⚠️ 分隔符是 `[.(]` 而不是 `\.`：`${faker("en_US").ein()}` 这种**命名空间调用**形态
  // 也属已知项。
  // upstream（0053）：后端 `_HEADER_KNOWN_NS` 已收录，前端不同步就会"后端渲染、前端不着色"。
  const m = /^(request|faker|path|path_params|upstream)[.(]/.exec(s);
  if (m) return m[1] as VarKind;
  if (/^faker_(?:zh|zh_cn|zh_tw|en|en_us|en_gb|ja|ja_jp|ko|ko_kr|de|de_de|fr|fr_fr|es|es_es|pt|pt_br|ru|ru_ru)\./.test(s)) {
    return 'faker';
  }
  // `[` 形态单独认（不并进上面那条正则：test_manual_consistency 用 `[.(]`
  // 的形状对账前后端名单，改形状会破坏该守卫）。后端 `_HEADER_FN_CALL_RE`
  // 已支持 `request['method']` 等形态，前端必须同口径，否则"后端渲染、前端不着色"。
  const b = /^(request|faker|path|path_params|upstream)\[/.exec(s);
  if (b) return b[1] as VarKind;
  // R2-D1：裸函数名（无括号调用）后端判未知→字面透出，
  // 前端必须同口径（名后紧跟 `(` 或 `.` 才算 function），否则“着色可渲染实际不渲染”。
  const fn = /^([a-zA-Z_][a-zA-Z0-9_]*)\s*[.(]/.exec(s)?.[1] ?? '';
  if (fn && ctx.functions.has(fn)) return 'function';
  return 'unknown';
}

/**
 * 后端/前端共用的渲染资格判断：function / interface / global / request / faker / path 可渲染，
 * unknown / unclosed / plain 不可（含未闭合直接不可）。
 *
 * ⚠️ `interface` 必须在列：`vars.interface` 是接口级命名空间，后端 `_HEADER_KNOWN_NS` 认它。
 * `interface-missing` 不在列是故意的：名字不在名单里，后端按未定义处理，前端也不该渲染。
 */
export function shouldRender(span: VarSpan, ctx: ClassifyCtx): boolean {
  if (!span.closed) return false;
  const k = classifyInner(span.inner, ctx);
  return k === 'function' || k === 'interface' || k === 'global' || k === 'request' || k === 'faker' || k === 'path' || k === 'path_params' || k === 'upstream';
}
