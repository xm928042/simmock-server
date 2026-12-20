/**
 * 六页查询栏自适应的运行时主验收（computed style + 命中测试 + 控件实开）。
 *
 * 为什么需要它：scripts/mp-ops.test.mts 里的 PostCSS 守卫只是对源码的
 * smoke test —— 它不建模浏览器级联、Element Plus 皮肤、外部样式注入。
 * 真正的行为边界（容器 ≥1200 显示第 4 项并隐藏“无事可做”的开关 /
 * <1200 收起为 3 项 + 开关）必须在浏览器里量 computed style。
 *
 * 2026-11-03 用户要求把宽档自适应扩到六页：项目列表、全局变量、资源库、
 * 调用日志、用户管理、审计日志。本脚本逐页跑同一套宽度矩阵：
 *   - 四页只有 1–3 个条件、没有收起项 → 所有宽度全显；
 *   - 调用日志 7 项（收起 4）→ 宽档多显 1 项，开关保留（还有 3 项）；
 *   - 审计日志 4 项（收起 1）→ 宽档全显并隐藏开关。
 *
 * 覆盖的假绿（2026-11-03 审计实证）：
 *   - display:none 之外的隐藏：visibility/opacity/pointer-events/0 高度；
 *   - 祖先 opacity/filter/clip-path/mask-image、transform 移出屏幕；
 *   - 字段容器还在、但内部控件（.el-select / input）被藏掉；
 *   - 标签被裁切、文字透明/与背景同色/text-indent；
 *   - 页面级横向溢出（body::after 等）；
 *   - 开关看似有宽度但不可点击、开关文字/图标透明；
 *   - 只采几个代表宽度会漏掉窄带 @media（如 1700–1800px）；本脚本另做
 *     650–1850px 连续扫描（10px 步进）+ 1491–1499px 逐像素边界；
 *   - 条件/按钮被推到第二行、首行留空（只比相对 top 会漏，必须对齐网格内容顶）；
 *   - 下拉已选文字/占位符、查询按钮文字透明（只查控件矩形会漏）。
 *
 * 前置：后端（默认 8000）与前端 dev server（默认 5173）已启动，且至少有一个项目
 * （项目内三页需要 /projects/:id/workbench/*）。
 * 用法：npm run test:audit-adaptive
 * 可用环境变量覆盖：AUDIT_BASE_URL / AUDIT_API_URL / AUDIT_USERNAME /
 * AUDIT_PASSWORD。变异/调试时可再收窄：AUDIT_ONLY_PAGES（中文页名，逗号分隔）、
 * AUDIT_ONLY_WIDTHS（视口宽，逗号分隔）、AUDIT_SKIP_INTERACTIONS=1、
 * AUDIT_SKIP_ENGLISH=1、AUDIT_EXTRA_CSS（注入攻击 CSS）；默认不设 = 全量六页。
 *
 * 残余风险（诚实声明，不假装 100% 覆盖）：
 *   - 只测 computed style 与命中，不做逐像素比对；极端合成效果
 *     （e.g. mix-blend-mode 让文字与背景同色）仍可能漏；
 *   - 阈值是工程折中：opacity < 0.5、文字对比度 < 2.5:1 判失败；
 *   - 下拉实开只验证审计页第 4 项的 5 个资源类型选项。
 */
import { chromium } from 'playwright'

const BASE_URL = process.env.AUDIT_BASE_URL ?? 'http://127.0.0.1:5173'
const API_URL = process.env.AUDIT_API_URL ?? 'http://127.0.0.1:8000'
const USERNAME = process.env.AUDIT_USERNAME ?? 'admin'
const PASSWORD = process.env.AUDIT_PASSWORD ?? 'SimMockDev!2026'
/** 仅用于变异验证：注入一段 CSS 后跑同一套断言，证明验收能抓住回归。 */
const EXTRA_CSS = process.env.AUDIT_EXTRA_CSS ?? ''
/** 仅用于变异验证：让匹配的请求以 ERR_ABORTED 失败，证明错误收集不是空的。 */
const ABORT_URL = process.env.AUDIT_ABORT_URL ?? ''

const DEFAULT_WIDTHS = [
  3840, 2560, 1920, 1800, 1750, 1700, 1600, 1499, 1498, 1497, 1496,
  1280, 1024, 768, 560, 375,
]
/* 仅用于变异/调试的收窄旋钮；默认不设 = 全量六页/16 档。
   ⚠️ 判据用 `!== undefined` 而不是真值：显式设成空串是“写错了”，
   必须报错，不能静默回退成全量（第十轮复审：空串此前跑了全部宽度）。 */
const ONLY_PAGES =
  process.env.AUDIT_ONLY_PAGES === undefined
    ? []
    : process.env.AUDIT_ONLY_PAGES.split(',').map((s) => s.trim()).filter(Boolean)
const ONLY_WIDTHS =
  process.env.AUDIT_ONLY_WIDTHS === undefined
    ? null
    : process.env.AUDIT_ONLY_WIDTHS.split(',').map(Number).filter((n) => Number.isFinite(n) && n > 0)
if (process.env.AUDIT_ONLY_PAGES !== undefined && ONLY_PAGES.length === 0) {
  throw new Error('AUDIT_ONLY_PAGES 为空：要么不设，要么给至少一个页面名')
}
if (process.env.AUDIT_ONLY_WIDTHS !== undefined && ONLY_WIDTHS.length === 0) {
  throw new Error('AUDIT_ONLY_WIDTHS 没有有效视口宽（必须是 >0 的数字，逗号分隔）')
}
const SKIP_INTERACTIONS = process.env.AUDIT_SKIP_INTERACTIONS === '1'
const SKIP_ENGLISH = process.env.AUDIT_SKIP_ENGLISH === '1'
const WIDTHS = ONLY_WIDTHS ?? DEFAULT_WIDTHS
const ENGLISH_WIDTHS = [1920, 1498]

const failures = []
function check(label, ok, detail) {
  if (ok) {
    console.log(`✓ ${label}`)
  } else {
    failures.push(label)
    console.log(`✗ ${label}${detail === undefined ? '' : ` — ${JSON.stringify(detail)}`}`)
  }
}

async function login() {
  const res = await fetch(`${API_URL}/api/auth/login`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ username: USERNAME, password: PASSWORD }),
  })
  if (!res.ok) throw new Error(`登录失败 ${res.status}: ${await res.text()}`)
  const data = await res.json()
  if (!data.access_token) throw new Error(`登录响应没有 access_token: ${JSON.stringify(data)}`)
  return data.access_token
}

async function firstProjectId(token) {
  const fixed = Number.parseInt(process.env.AUDIT_PROJECT_ID ?? '', 10)
  if (Number.isFinite(fixed) && fixed > 0) return fixed
  const res = await fetch(`${API_URL}/api/projects`, {
    headers: { Authorization: `Bearer ${token}` },
  })
  if (!res.ok) throw new Error(`读取项目列表失败 ${res.status}: ${await res.text()}`)
  const data = await res.json()
  const items = Array.isArray(data) ? data : (data.items ?? [])
  if (!items.length) throw new Error('没有项目：项目内三页（变量/资源库/调用日志）无法验收')
  return items[0].id
}

/** 一次布局刷新：容器查询在 layout 阶段生效，两帧后读 computed style 才稳。 */
function settle(page) {
  return page.evaluate(
    () =>
      new Promise((resolve) => {
        requestAnimationFrame(() => requestAnimationFrame(() => resolve(null)))
      }),
  )
}

/** 等 .mp-page 宽度连续 3 帧不变。
    侧栏/内容区有 ~300ms 过渡：只等两帧会在 375px 读到 133px 的中间态，
    把「字段内滚动」误报成回归（实测 139 → 246 需要 ~300ms）。 */
function waitStableOnce(page) {
  return page.evaluate(
    () =>
      new Promise((resolve, reject) => {
        const start = performance.now()
        let prev = -1
        let same = 0
        const tick = () => {
          const w = Math.round(document.querySelector('.mp-page')?.getBoundingClientRect().width ?? 0)
          if (w === prev) same++
          else {
            same = 0
            prev = w
          }
          if (same >= 3) resolve(null)
          else if (performance.now() - start > 2000) {
            reject(new Error('布局 2s 内未稳定（.mp-page 宽度仍在变）'))
          } else requestAnimationFrame(tick)
        }
        requestAnimationFrame(tick)
      }),
  )
}

/** 读取任意一页查询栏的真实渲染状态。 */
function measureOnce(page) {
  return page.evaluate(() => {
    const style = (el) => getComputedStyle(el)
    const inViewport = (r) =>
      r.width > 0 &&
      r.height > 0 &&
      r.right > 0 &&
      r.bottom > 0 &&
      r.left < window.innerWidth &&
      r.top < window.innerHeight
    const parseColor = (s) => {
      if (!s || s === 'transparent') return { r: 0, g: 0, b: 0, a: 0 }
      const m = /rgba?\(([^)]+)\)/.exec(s)
      if (!m) return null
      const p = m[1].split(/[,\s/]+/).filter(Boolean).map(Number)
      return { r: p[0] ?? 0, g: p[1] ?? 0, b: p[2] ?? 0, a: p.length > 3 ? p[3] : 1 }
    }
    /* 祖先链也要查：opacity/filter/clip-path/mask 不继承，只查元素自身会漏掉
       「整页透明仍全绿」（审计 N1-N8）。阈值取 0.5：禁用态常见 0.5~0.6，
       但查询字段基线是 1；0.06 这类「几乎不可见」必须判失败。 */
    const chainHidden = (el) => {
      for (let n = el; n; n = n.parentElement) {
        const cs = style(n)
        if (cs.display === 'none' || cs.visibility === 'hidden' || cs.visibility === 'collapse') return true
        if (cs.contentVisibility === 'hidden') return true
        if (Number(cs.opacity) < 0.5) return true
        if (cs.filter && cs.filter !== 'none') return true
        if (cs.clipPath && cs.clipPath !== 'none') return true
        const mask = cs.maskImage || cs.webkitMaskImage
        if (mask && mask !== 'none') return true
      }
      return false
    }
    const visible = (el, rect = el.getBoundingClientRect()) =>
      !chainHidden(el) && inViewport(rect) && style(el).pointerEvents !== 'none'
    /* 取元素与视口的交集中心做命中测试：被祖先裁掉/被别的东西盖住/
       被 transform 移到屏幕外都会在这里露馅。 */
    const hitOk = (el) => {
      const r = el.getBoundingClientRect()
      const left = Math.max(r.left, 0)
      const right = Math.min(r.right, window.innerWidth)
      const top = Math.max(r.top, 0)
      const bottom = Math.min(r.bottom, window.innerHeight)
      if (right <= left || bottom <= top) return false
      const hit = document.elementFromPoint((left + right) / 2, (top + bottom) / 2)
      return !!hit && (hit === el || el.contains(hit))
    }
    /* 有效背景：从根往下把半透明背景逐层混合，用于文字对比度。 */
    const effectiveBg = (el) => {
      const chain = []
      for (let n = el; n; n = n.parentElement) chain.push(n)
      let bg = { r: 255, g: 255, b: 255, a: 1 }
      for (const n of chain.reverse()) {
        const c = parseColor(style(n).backgroundColor)
        if (!c || c.a <= 0) continue
        bg = {
          r: c.r * c.a + bg.r * (1 - c.a),
          g: c.g * c.a + bg.g * (1 - c.a),
          b: c.b * c.a + bg.b * (1 - c.a),
          a: 1,
        }
      }
      return bg
    }
    const luminance = ({ r, g, b }) => {
      const f = (v) => {
        v /= 255
        return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4
      }
      return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b)
    }
    /* 文字可见：fill/color 有实体 alpha、与有效背景对比度 ≥2.5:1、
       text-indent 没有把文字整体挪出盒子。只看 color 会漏掉
       -webkit-text-fill-color 和「与背景同色」（审计 A5/A6）。 */
    const textOk = (el) => {
      const cs = style(el)
      const fill = cs.webkitTextFillColor && cs.webkitTextFillColor !== 'currentcolor'
        ? cs.webkitTextFillColor
        : cs.color
      const fg = parseColor(fill)
      if (!fg || fg.a < 0.3) return false
      const bg = effectiveBg(el)
      const comp = {
        r: fg.r * fg.a + bg.r * (1 - fg.a),
        g: fg.g * fg.a + bg.g * (1 - fg.a),
        b: fg.b * fg.a + bg.b * (1 - fg.a),
      }
      const l1 = luminance(comp)
      const l2 = luminance(bg)
      const ratio = (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05)
      if (ratio < 2.5) return false
      const indent = Math.abs(parseFloat(cs.textIndent) || 0)
      return indent <= 50
    }
    const clippedByAncestor = (el) => {
      const r = el.getBoundingClientRect()
      for (let n = el.parentElement; n; n = n.parentElement) {
        const cs = style(n)
        if (cs.overflowX !== 'visible' || cs.overflowY !== 'visible') {
          const ar = n.getBoundingClientRect()
          if (
            r.left < ar.left - 1 ||
            r.right > ar.right + 1 ||
            r.top < ar.top - 1 ||
            r.bottom > ar.bottom + 1
          ) return true
        }
      }
      return false
    }
    /* 只查纵向裁切：横向溢出常是刻意的省略号（长项目名），纵向被压扁
       则文字实际看不见（第十轮复审：`.au-filter-toggle{height:10px;
       overflow:hidden}`、`.el-select__placeholder{height:10px}` 曾全绿）。 */
    const clippedVertically = (el) => {
      const r = el.getBoundingClientRect()
      for (let n = el.parentElement; n; n = n.parentElement) {
        const cs = style(n)
        if (cs.overflowY !== 'visible') {
          const ar = n.getBoundingClientRect()
          if (r.top < ar.top - 1 || r.bottom > ar.bottom + 1) return true
        }
      }
      return false
    }
    /* `.el-icon` 只查矩形会漏掉 `color:transparent` / `svg{fill:transparent}`：
       EP 图标路径用 currentColor，颜色透明时矩形仍是 13×13（第十轮复审）。
       svg 的 fill 在 Chromium 实测会继承到 path，两者都要查。
       ⚠️ 还要查 svg 自身的 color 与各图形节点的 fill/stroke：只改
       `.el-icon path{fill:transparent}` 时 svg 的 computed fill 仍是可见色，
       但所有图形都没有墨迹（第十轮复审后的自查）。 */
    const paintVisible = (v) => {
      if (!v || v === 'none' || v === 'transparent') return false
      /* 无法解析的 paint（url(#gradient)/color()/系统色）按“有墨迹”处理：
         这里只负责抓 alpha=0 的确定不可见，不能把不认识的写法判成隐藏。 */
      if (!/^rgba?\(/.test(v)) return true
      const c = parseColor(v)
      return !!c && c.a >= 0.3
    }
    const iconTextProblems = (el) => {
      const cs = style(el)
      const fill = cs.webkitTextFillColor && cs.webkitTextFillColor !== 'currentcolor'
        ? cs.webkitTextFillColor
        : cs.color
      const fg = parseColor(fill)
      if (!fg || fg.a < 0.3) return true
      const svg = el.querySelector('svg')
      if (!svg) return false
      const svgCs = style(svg)
      const svgColor = parseColor(svgCs.webkitTextFillColor && svgCs.webkitTextFillColor !== 'currentcolor'
        ? svgCs.webkitTextFillColor
        : svgCs.color)
      if (!svgColor || svgColor.a < 0.3) return true
      const shapes = [...svg.querySelectorAll('path, circle, rect, line, polyline, polygon, ellipse')]
      if (shapes.length === 0) return false
      return shapes.every((sp) => {
        const scs = style(sp)
        return !paintVisible(scs.fill) && !paintVisible(scs.stroke)
      })
    }

    const mpPage = document.querySelector('.mp-page')
    const grid = document.querySelector('.mp-query .mp-grid')
    const form = document.querySelector('.mp-query-body')
    const toggle = document.querySelector('.au-filter-toggle, .lg-filter-toggle')
    const acts = document.querySelector('.mp-query .mp-acts')
    const fields = [...(grid?.querySelectorAll('.mp-fld') ?? [])]
    const shown = fields.filter((f) => visible(f))
    const extra = document.querySelector('.au-fld-extra, .lg-fld-extra')
    const last = shown[shown.length - 1]
    const cols = grid
      ? style(grid).gridTemplateColumns.split(' ').filter(Boolean).length
      : 0
    /* 容器查询量的是内容盒，不是 rect：.mp-page 在全局页有 1px 边框，
       项目内页没有 —— 统一用 clientWidth（排除边框、包含 padding）减 padding。
       直接 rect-2 会让项目内页在 1498px 被误判成 1199（实测 5 列却按 4 列断）。 */
    const pageCs = mpPage ? style(mpPage) : null
    const padX = pageCs
      ? (parseFloat(pageCs.paddingLeft) || 0) + (parseFloat(pageCs.paddingRight) || 0)
      : 0

    const labels = shown.flatMap((f) => [...f.querySelectorAll('.mp-fld-l')])
    const labelProblems = labels.filter((l) => {
      const r = l.getBoundingClientRect()
      return (
        !visible(l, r) ||
        !hitOk(l) ||
        !textOk(l) ||
        parseFloat(style(l).fontSize) <= 0 ||
        l.scrollWidth > l.clientWidth + 1 ||
        l.scrollHeight > l.clientHeight + 1 ||
        clippedByAncestor(l)
      )
    }).length
    const fieldHitProblems = shown.filter((f) => !hitOk(f)).length
    /* 字段容器还在、内部控件却没了是第七轮审计 P0-1：
       `.au-fld-extra .el-select{display:none}` 时容器仍是 flex、label 仍可见。
       每个可见字段至少要有一个可命中、尺寸正常的控件。 */
    const controlOf = (f) =>
      f.querySelector('.el-select, .el-input, .el-date-editor, input, textarea, button')
    /* ⚠️ 不能把 .el-select__input 算进去：Element Plus 在非 filterable
       下拉里把它设为 opacity:0（只为可访问性/测量），它是“故意隐藏”的。
       真正给用户看的是 .el-select__wrapper 与已选文本。 */
    const controlNodes = (root) => [
      root,
      ...root.querySelectorAll(
        '.el-select__wrapper, .el-input__wrapper, input:not(.el-select__input), textarea',
      ),
    ]
    const controlProblems = shown.filter((f) => {
      const c = controlOf(f)
      if (!c) return true
      const r = c.getBoundingClientRect()
      if (!visible(c, r) || !hitOk(c) || r.width < 40 || r.height < 18) return true
      return controlNodes(c).some((n) => {
        const nr = n.getBoundingClientRect()
        return !visible(n, nr) || nr.width < 20 || nr.height < 14
      })
    }).length
    /* 控件矩形还在、里面的已选文字/占位符/输入值却透明：第八轮审计 P2-3。
       只查 wrapper/input 的可见性抓不到 `.el-select__placeholder{opacity:0}`。 */
    const controlTextProblems = shown.filter((f) => {
      const c = controlOf(f)
      if (!c) return true
      const textRoots = [
        ...c.querySelectorAll(
          '.el-select__selected-item, .el-select__placeholder, .el-input__inner, .el-range-input',
        ),
      ].filter(
        /* Element Plus 在非 filterable 下拉里放了一个 `.el-select__input-wrapper`
           （内部是 opacity:0 的 input 与 visibility:hidden 的测宽 span）——
           它是“故意隐藏”，不是回归。⚠️ 只跳过**实际不可见**的 wrapper：
           若将来 EP 让它显示真实文本，仍要检查（第十轮复审）。 */
        (el) => {
          if (!el.classList.contains('el-select__input-wrapper')) return true
          const r = el.getBoundingClientRect()
          return !(
            chainHidden(el) ||
            r.width <= 0 ||
            r.height <= 0 ||
            style(el).pointerEvents === 'none'
          )
        },
      )
      if (textRoots.length === 0) return false
      return textRoots.some((root) => {
        const els = [root, ...root.querySelectorAll('span')]
        return els.some((el) => {
          const r = el.getBoundingClientRect()
          /* 测宽 span 的 visibility:hidden 是 EP 的刻意隐藏（第十轮复审）。 */
          if (el.classList.contains('el-select__input-calculator')) return false
          if (!visible(el, r)) return true
          if (el.scrollHeight > el.clientHeight + 1 || clippedVertically(el)) return true
          if (el.tagName === 'SPAN' && parseFloat(style(el).fontSize) <= 0) return true
          if (el.tagName === 'INPUT' || el.tagName === 'TEXTAREA') {
            if (parseFloat(style(el).fontSize) <= 0) return true
            /* 原生 placeholder 是伪元素：只量 input 自身的 color 抓不到
               `.el-input__inner::placeholder{color:transparent}`（第九轮审计）。
               第十轮复审补：opacity/visibility/font-size 是零可见性，
               颜色还要与输入框有效背景算对比度（白底白字 1.0:1）。 */
            if (el.getAttribute('placeholder')) {
              const ps = getComputedStyle(el, '::placeholder')
              if (Number(ps.opacity) < 0.5) return true
              if (ps.visibility === 'hidden' || ps.visibility === 'collapse') return true
              if (parseFloat(ps.fontSize) <= 0) return true
              const fill = ps.webkitTextFillColor && ps.webkitTextFillColor !== 'currentcolor'
                ? ps.webkitTextFillColor
                : ps.color
              const fg = parseColor(fill)
              if (!fg || fg.a < 0.3) return true
              const bg = effectiveBg(el)
              const comp = {
                r: fg.r * fg.a + bg.r * (1 - fg.a),
                g: fg.g * fg.a + bg.g * (1 - fg.a),
                b: fg.b * fg.a + bg.b * (1 - fg.a),
              }
              const l1 = luminance(comp)
              const l2 = luminance(bg)
              const ratio = (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05)
              if (ratio < 2.5) return true
            }
          }
          return el.tagName === 'SPAN' || el.tagName === 'INPUT' ? !textOk(el) : false
        })
      })
    }).length

    /* “4 条件 + 按钮 = 5 格满行”的产品口径：只要一行装得下，
       所有可见条件 + 按钮就必须在同一行。只量列数/可见数抓不到
       “条件被挤到第二行、首行留空”的回归（用户原始截图正是这个形态）。 */
    const shownTops = shown.map((f) => Math.round(f.getBoundingClientRect().top))
    const fieldsSameRow =
      shownTops.length <= 1 || shownTops.every((t) => Math.abs(t - shownTops[0]) <= 4)
    /* 只比字段之间/字段与按钮的相对 top，抓不到「所有条件一起被推到第 2 行、
       首行全空」。必须和栅格内容顶比：字段要从第一条网格线开始。 */
    const gridCs = grid ? style(grid) : null
    const gridContentTop = grid
      ? grid.getBoundingClientRect().top +
        (parseFloat(gridCs?.borderTopWidth) || 0) +
        (parseFloat(gridCs?.paddingTop) || 0)
      : null
    const firstRowOk =
      gridContentTop === null || shown.length === 0
        ? true
        : Math.abs(shown[0].getBoundingClientRect().top - gridContentTop) <= 4

    const innerProblems = (root) =>
      [...root.querySelectorAll('span, .el-icon')].filter((el) => {
        const r = el.getBoundingClientRect()
        if (!visible(el, r)) return true
        /* 字号 0 的 span 仍保留矩形，`visible`/颜色都抓不到 —— 文字实际
           看不见（第九轮审计：`font-size:0` 可骗过只查 opacity 的断言）。 */
        if (el.tagName === 'SPAN' && parseFloat(style(el).fontSize) <= 0) return true
        /* 图标颜色透明：矩形还在但图形看不见（第十轮复审）。 */
        if (el.classList.contains('el-icon') && iconTextProblems(el)) return true
        if (el.classList.contains('el-icon')) return false
        /* 文字被祖先压扁/裁掉（第十轮复审：height:10px + overflow:hidden）。 */
        if (el.scrollHeight > el.clientHeight + 1 || clippedVertically(el)) return true
        return el.tagName === 'SPAN' ? !textOk(el) : false
      }).length

    const toggleVisible = toggle ? visible(toggle) : false
    const toggleHit = toggle ? toggleVisible && hitOk(toggle) : false
    const extraVisible = extra ? visible(extra) && hitOk(extra) : false
    /* 查询按钮组也必须可见可点：只量字段会漏掉
       `.mp-query .mp-acts{visibility:hidden}`（审计 A22）。 */
    const actsButtons = acts ? [...acts.querySelectorAll('button')] : []
    const actsProblems = acts
      ? actsButtons.length === 0
        ? 1
        : actsButtons.filter((b) => {
            const r = b.getBoundingClientRect()
            return !visible(b, r) || !hitOk(b)
          }).length
      : 0
    /* 开关本身的文字/图标也要可见：只量按钮矩形会漏掉
       `.au-filter-toggle *{opacity:.06}` / 文字透明。 */
    const toggleInnerProblems = toggle && toggleVisible ? innerProblems(toggle) : 0
    /* 查询/重置按钮的文字 span 也要可见：只量按钮矩形会漏
       `.mp-query .mp-acts button span{opacity:0}`（第八轮审计 P2-3）。 */
    const actsInnerProblems = acts
      ? actsButtons.reduce((n, b) => n + innerProblems(b), 0)
      : 0

    return {
      pageContentW: mpPage ? Math.round(mpPage.clientWidth - padX) : 0,
      cols,
      gridDisplay: grid ? style(grid).display : null,
      totalFields: fields.length,
      visibleCount: shown.length,
      fieldDisplays: shown.map((f) => style(f).display),
      extraDisplay: extra ? style(extra).display : null,
      extraVisible,
      toggleDisplay: toggle ? style(toggle).display : null,
      toggleVisible,
      toggleHit,
      fieldsSameRow,
      firstRowOk,
      actsSameRow:
        last && acts
          ? Math.abs(last.getBoundingClientRect().top - acts.getBoundingClientRect().top) < 4
          : null,
      labelProblems,
      fieldHitProblems,
      controlProblems,
      controlTextProblems,
      actsProblems,
      actsInnerProblems,
      toggleInnerProblems,
      fldOverflow: shown.some((f) => f.scrollWidth > f.clientWidth + 1),
      formOverflow: form ? form.scrollWidth > form.clientWidth + 1 : null,
      pageOverflow: document.documentElement.scrollWidth > window.innerWidth + 1,
    }
  })
}

/* 本地跑全量要几分钟；并行会话保存文件或 Vite 触发整页刷新时，
   正在执行的 evaluate 会以「Execution context was destroyed」中断。
   这不是布局回归，但也不该静默放过：重试一次并打印警告；若刷新后
   状态未恢复（例如展开态被重置），后续断言仍会红。 */
const isNavigationError = (e) =>
  /Execution context was destroyed|navigated to another location/i.test(
    String(e?.message ?? e),
  )

/* 首屏数据请求在途时，查询按钮会进入 el-button 的 is-loading 态：
   `pointer-events:none` 且该属性被内部 icon/span 继承。它既不是布局
   回归、也不该算「控件不可用」（用户正在查询）——但若恰好在请求返回前
   测量，就会读成 actsProblems=1 / actsInnerProblems=4（第十轮全量：
   审计页 3840/2560 两个宽度偶发，1920 之后请求已完成即恢复）。
   测量前等它退出加载态；15s 仍未结束则放行，让原有断言暴露真实问题。 */
async function waitNotLoading(page) {
  try {
    await page.waitForFunction(
      () =>
        !document.querySelector(
          '.mp-query .mp-acts button.is-loading, .mp-bar button.is-loading',
        ),
      { timeout: 15000 },
    )
  } catch {
    /* 超时交给原有断言判定，不在这里吞成绿 */
  }
}

async function recoverFromNavigation(page) {
  try {
    reloadAt = Date.now()
    await page.waitForLoadState('load', { timeout: 5000 })
    await page.waitForSelector('.mp-query .mp-fld', { timeout: 10000 })
    await page.evaluate(() => document.fonts.ready)
    await waitStableOnce(page)
    await page.waitForTimeout(200)
    await waitNotLoading(page)
    await settle(page)
    /* HMR 重载后按钮/文字可能还要一两帧才恢复；实测 1230px 曾抓到
       「按钮组刚重建、文字 span 尚未可见」的中间态并误报一次。最多等
       1s，只影响刷新后的恢复路径，不改变正常测量的判据。 */
    for (let i = 0; i < 5; i++) {
      const m = await measureOnce(page)
      if (
        m.actsProblems === 0 &&
        m.actsInnerProblems === 0 &&
        m.labelProblems === 0 &&
        m.controlTextProblems === 0
      ) break
      await page.waitForTimeout(200)
      await settle(page)
    }
    return true
  } catch {
    return false
  }
}

async function waitStable(page) {
  try {
    return await waitStableOnce(page)
  } catch (e) {
    if (!isNavigationError(e) || !(await recoverFromNavigation(page))) throw e
    console.log('⚠ 页面被外部刷新（HMR/并行改动），已重试一次')
    return waitStableOnce(page)
  }
}

async function measure(page) {
  try {
    return await measureOnce(page)
  } catch (e) {
    if (!isNavigationError(e) || !(await recoverFromNavigation(page))) throw e
    console.log('⚠ 页面被外部刷新（HMR/并行改动），已重试一次')
    return measureOnce(page)
  }
}

async function setWidth(page, width) {
  await page.setViewportSize({ width, height: 1080 })
  await waitStable(page)
}

/** 内容盒宽度决定列数（与 theme.css 的四档边界一致；
    ≤559 档最终是 1 列，不是 2 列 —— 后面那条 1fr 规则同特异度且更晚）。 */
function colsOf(contentW) {
  if (contentW >= 1200) return 5
  if (contentW >= 860) return 4
  if (contentW >= 560) return 3
  return 1
}

function expectations(cfg, m) {
  const wide = m.pageContentW >= 1200
  /* collapsedVisible 显式声明窄档可见项：项目列表总数只有 2，收起 1 后可见 1；
     其余页沿用历史口径 3（调用日志 7-4=3、审计日志 4-1=3），不改它们的期望。 */
  const base = cfg.collapsedVisible ?? (cfg.hidden === 0 ? cfg.total : 3)
  return {
    wide,
    cols: colsOf(m.pageContentW),
    visible: cfg.hidden === 0 ? cfg.total : wide ? Math.min(cfg.total, 4) : base,
    extra: cfg.hidden > 0 ? wide : false,
    toggle: cfg.hidden > 0 ? (wide ? !cfg.allFit : true) : false,
  }
}

function cleanOk(m) {
  return (
    !m.fldOverflow &&
    m.formOverflow === false &&
    !m.pageOverflow &&
    m.labelProblems === 0 &&
    m.fieldHitProblems === 0 &&
    m.controlProblems === 0 &&
    m.controlTextProblems === 0 &&
    m.actsProblems === 0 &&
    m.actsInnerProblems === 0 &&
    m.toggleInnerProblems === 0 &&
    m.fieldDisplays.every((d) => d === 'flex')
  )
}

function assertLayout(cfg, label, m) {
  const e = expectations(cfg, m)
  check(
    `${label}：结构（${e.cols} 列 / 可见 ${e.visible} / 共 ${cfg.total} / grid）`,
    m.cols === e.cols &&
      m.gridDisplay === 'grid' &&
      m.visibleCount === e.visible &&
      m.totalFields === cfg.total &&
      m.fieldDisplays.every((d) => d === 'flex'),
    m,
  )
  /* 一行装得下就不得换行：覆盖“第 4 项/按钮被挤到第二行、首行留空”。 */
  if (e.visible > 0) {
    check(`${label}：首行从网格顶部开始`, m.firstRowOk, m)
  }
  if (e.visible > 0 && e.visible <= e.cols) {
    check(`${label}：可见条件同排（${e.visible} ≤ ${e.cols} 格）`, m.fieldsSameRow, m)
  }
  if (e.visible > 0 && e.visible + 1 <= e.cols) {
    check(`${label}：条件与按钮同排（${e.visible}+1 ≤ ${e.cols} 格）`, m.actsSameRow, m)
  }
  if (cfg.hidden > 0) {
    check(
      `${label}：第 4 项 ${e.extra ? '显示' : '隐藏'} + 开关 ${e.toggle ? '可见可命中' : '隐藏且不可命中'}`,
      m.extraVisible === e.extra &&
        m.extraDisplay === (e.extra ? 'flex' : 'none') &&
        (e.toggle
          ? m.toggleVisible && m.toggleHit
          : m.toggleDisplay === 'none' && !m.toggleVisible && !m.toggleHit),
      m,
    )
  } else {
    check(
      `${label}：无收起项、无开关`,
      m.extraDisplay === null && m.toggleDisplay === null,
      m,
    )
  }
  check(`${label}：无裁切/透明/溢出/控件不可用`, cleanOk(m), m)
}

const token = await login()
const projectId = await firstProjectId(token)
const ALL_PAGES = [
  /* 项目列表只有 2 个查询条件，全部常显，无收起项、无展开开关。 */
  { name: '项目列表', path: '/projects', total: 2, hidden: 0, allFit: false },
  { name: '全局变量', path: `/projects/${projectId}/workbench/vars`, total: 2, hidden: 0, allFit: false },
  { name: '资源库', path: `/projects/${projectId}/workbench/assets`, total: 3, hidden: 0, allFit: false },
  { name: '调用日志', path: `/projects/${projectId}/workbench/logs`, total: 7, hidden: 4, allFit: false },
  { name: '用户管理', path: '/users', total: 3, hidden: 0, allFit: false },
  { name: '审计日志', path: '/audit', total: 4, hidden: 1, allFit: true },
]
const PAGES = ALL_PAGES.filter((p) => ONLY_PAGES.length === 0 || ONLY_PAGES.includes(p.name))
if (PAGES.length === 0) throw new Error(`AUDIT_ONLY_PAGES 没有匹配的页面：${ONLY_PAGES.join(',')}`)

const browser = await chromium.launch({ headless: true })
const context = await browser.newContext({ viewport: { width: 1600, height: 1080 } })
await context.addInitScript((t) => {
  localStorage.setItem('simmock:token', t)
  if (!localStorage.getItem('simmock:lang')) localStorage.setItem('simmock:lang', 'zh-CN')
  // 用 sessionStorage 跨 reload 保留：英文场景会整页刷新，不能丢掉刷新前的拒绝。
  try {
    window.__auditRuntimeErrors = JSON.parse(sessionStorage.getItem('__auditRuntimeErrors') || '[]')
  } catch {
    window.__auditRuntimeErrors = []
  }
  if (!Array.isArray(window.__auditRuntimeErrors)) window.__auditRuntimeErrors = []
  window.addEventListener('unhandledrejection', (e) => {
    window.__auditRuntimeErrors.push(`unhandledrejection: ${e.reason?.message ?? e.reason}`)
    try {
      sessionStorage.setItem('__auditRuntimeErrors', JSON.stringify(window.__auditRuntimeErrors))
    } catch {
      /* sessionStorage 不可用时只丢跨页记录，不把验收搞挂 */
    }
  })
}, token)
const page = await context.newPage()

const pageErrors = []
page.on('pageerror', (e) => pageErrors.push(`pageerror: ${e.message}`))
page.on('console', (m) => {
  if (m.type() === 'error') pageErrors.push(`console: ${m.text()}`)
})
page.on('response', (r) => {
  if (r.status() >= 400) pageErrors.push(`HTTP ${r.status()} ${r.url()}`)
})
/* ERR_ABORTED 只在 reload/导航前后短暂出现是正常的（旧页面的在途请求被取消）；
   其余时间点连同 fetch/xhr 一起报，避免审计注入的 route.abort 被整体吞掉。 */
let reloadAt = 0
page.on('requestfailed', (r) => {
  if (r.failure()?.errorText === 'net::ERR_ABORTED' && Date.now() - reloadAt < 5000) return
  pageErrors.push(`requestfailed ${r.resourceType()} ${r.url()} ${r.failure()?.errorText ?? ''}`)
})

async function waitReady() {
  await page.waitForSelector('.mp-query .mp-fld', { timeout: 20000 })
  await page.evaluate(() => document.fonts.ready)
  await waitStable(page)
  /* Vue Router 的初始重定向可能晚于查询栏出现；不等它会在随后的
     measure() 里撞上 “Execution context was destroyed”（本机实测）。 */
  await page.waitForTimeout(200)
  /* 首屏列表请求结束前查询按钮是 is-loading（pointer-events:none），
     此时测量会把「正在查询」误报成「控件不可用」（见 waitNotLoading）。 */
  await waitNotLoading(page)
  await settle(page)
}

async function openPage(cfg) {
  reloadAt = Date.now()
  /* 不再拼 ?w=Date.now()：Vue Router 会把它规范化掉并触发一次 replace，
     正好落在 measure() 时就是 “Execution context was destroyed”。Vite dev
     本来就不缓存 HTML，去掉缓存串没有副作用。 */
  await page.goto(`${BASE_URL}${cfg.path}`, { waitUntil: 'load' })
  try {
    await waitReady()
  } catch (e) {
    if (!isNavigationError(e) || !(await recoverFromNavigation(page))) throw e
    console.log('⚠ 页面在就绪阶段被外部刷新（HMR/并行改动），已重试一次')
  }
  if (EXTRA_CSS) {
    await page.addStyleTag({ content: EXTRA_CSS })
    await waitStable(page)
    await settle(page)
  }
}

async function testExpandCollapse(cfg, width, toggleSelector) {
  await setWidth(page, width)
  const before = await measure(page)
  if (!before.toggleHit) {
    check(`${cfg.name} ${width}px 展开前提：开关可命中`, false, before)
    return
  }
  await page.click(toggleSelector)
  await settle(page)
  const expanded = await measure(page)
  check(
    `${cfg.name} ${width}px 展开：${cfg.total} 项全显且无裁切`,
    expanded.visibleCount === cfg.total && expanded.extraVisible && cleanOk(expanded),
    expanded,
  )
  await page.click(toggleSelector)
  await settle(page)
  const collapsed = await measure(page)
  /* 宽容器里自动展开项不受 filterExpanded 控制（CSS 有意为之），所以
     收起后应回到“点击前”的状态，而不是硬编码 3 项：调用日志在 1498px
     容器仍 ≥1200，收起后第 4 项依然显示。 */
  check(
    `${cfg.name} ${width}px 收起：回到点击前的 ${before.visibleCount} 项 + 开关`,
    collapsed.visibleCount === before.visibleCount &&
      collapsed.extraVisible === before.extraVisible &&
      collapsed.toggleVisible &&
      cleanOk(collapsed),
    collapsed,
  )
}

try {
  if (ABORT_URL) await page.route(ABORT_URL, (route) => route.abort('aborted'))

  // ① 六页中文宽度矩阵
  for (const cfg of PAGES) {
    await openPage(cfg)
    const counts = await page.evaluate(() => ({
      mpPages: document.querySelectorAll('.mp-page').length,
      grids: document.querySelectorAll('.mp-query .mp-grid').length,
      toggles: document.querySelectorAll('.au-filter-toggle, .lg-filter-toggle').length,
      extras: document.querySelectorAll('.au-fld-extra, .lg-fld-extra').length,
      fields: document.querySelectorAll('.mp-query .mp-grid .mp-fld').length,
    }))
    check(
      `${cfg.name}：选择器唯一（栅格 1 / 开关 ${cfg.hidden > 0 ? 1 : 0} / 展开锚点 ${cfg.hidden > 0 ? 1 : 0}）`,
      counts.mpPages === 1 &&
        counts.grids === 1 &&
        counts.fields === cfg.total &&
        counts.extras === (cfg.hidden > 0 ? 1 : 0) &&
        counts.toggles === (cfg.hidden > 0 ? 1 : 0),
      counts,
    )
    for (const width of WIDTHS) {
      await setWidth(page, width)
      assertLayout(cfg, `${cfg.name} ${width}px`, await measure(page))
    }
  }

  // ①b 连续扫描：离散视口会漏掉窄 @media/@container 带（第八轮审计 P2-1）。
  //     650–1850 每 10px（覆盖 560/860/1200 内容盒边界两侧）；
  //     1491–1499、1153–1165、683–695 逐像素：前一段是 5 列/4 列边界
  //     （全局页 1499/1498、项目内页 1497/1496），后两段分别是 4 列/3 列
  //     （内容 860）与 3 列/1 列（内容 560）边界，两类页面的 1px 边框差异
  //     都在这两段里（第九轮审计：10px 步进采不到精确边界）。
  if (!SKIP_INTERACTIONS) {
    for (const cfg of PAGES) {
      await openPage(cfg)
      for (let width = 650; width <= 1850; width += 10) {
        await setWidth(page, width)
        assertLayout(cfg, `${cfg.name} 连续 ${width}px`, await measure(page))
      }
      for (const [from, to] of [[1491, 1499], [1153, 1165], [683, 695]]) {
        for (let width = from; width <= to; width++) {
          await setWidth(page, width)
          assertLayout(cfg, `${cfg.name} 边界 ${width}px`, await measure(page))
        }
      }
    }
  }

  // ② 有收起项的页展开/收起：1440px（内容盒约 1190）在所有页都是 4 列档，
  //    开关必然可见可点；1498px 内容盒刚好 1200，allFit 页会按设计隐藏开关，
  //    所以只对「宽档仍保留收起项」的页（调用日志）在 1498px 测。
  if (!SKIP_INTERACTIONS) for (const cfg of PAGES.filter((p) => p.hidden > 0)) {
    await openPage(cfg)
    const sel = cfg.name === '调用日志' ? '.lg-filter-toggle' : '.au-filter-toggle'
    if (!cfg.allFit) await testExpandCollapse(cfg, 1498, sel)
    await testExpandCollapse(cfg, 1440, sel)
  }

  // ③ 审计页第 4 项下拉必须真的能展开、5 个资源类型选项可见
  const auditPage = PAGES.find((p) => p.name === '审计日志')
  if (!SKIP_INTERACTIONS && auditPage) {
  await openPage(auditPage)
  await setWidth(page, 1920)
  // 点 wrapper 而不是根节点：EP 的展开监听挂在 .el-select__wrapper 上；
  // popper 是异步挂载 + 过渡，只等两帧会偶发读到 0（本机实测一次假红）。
  await page.click('.au-fld-extra .el-select__wrapper')
  await page
    .waitForFunction(
      () =>
        [...document.querySelectorAll('.el-select-dropdown__item')].some((o) => {
          const r = o.getBoundingClientRect()
          return r.width > 0 && r.height > 0
        }),
      { timeout: 5000 },
    )
    .catch(() => {})
  const dropdown = await page.evaluate(() => {
    const poppers = [...document.querySelectorAll('.el-select__popper, .el-popper')].filter((p) => {
      const cs = getComputedStyle(p)
      const r = p.getBoundingClientRect()
      return cs.display !== 'none' && cs.visibility !== 'hidden' && r.width > 0 && r.height > 0
    })
    const options = poppers
      .flatMap((p) => [...p.querySelectorAll('.el-select-dropdown__item')])
      .filter((o) => {
        const r = o.getBoundingClientRect()
        return r.width > 0 && r.height > 0
      })
    return { poppers: poppers.length, options: options.length }
  })
  check('审计日志第 4 项：下拉可展开且 5 个资源类型选项可见', dropdown.poppers >= 1 && dropdown.options >= 5, dropdown)
  await page.keyboard.press('Escape')
  await settle(page)
  }

  // ④ 英文长标签：六页在宽档与 4 列档都不能溢出/裁切
  if (!SKIP_ENGLISH) {
  await page.evaluate(() => localStorage.setItem('simmock:lang', 'en'))
  for (const cfg of PAGES) {
    await openPage(cfg)
    for (const width of ENGLISH_WIDTHS) {
      await setWidth(page, width)
      assertLayout(cfg, `英文 ${cfg.name} ${width}px`, await measure(page))
    }
  }
  }

  const windowErrors = await page.evaluate(() => window.__auditRuntimeErrors ?? [])
  check('无未处理的 Promise 拒绝', windowErrors.length === 0, windowErrors.slice(0, 5))
  check('无页面/控制台/HTTP/请求失败错误', pageErrors.length === 0, pageErrors.slice(0, 10))
} finally {
  if (failures.length > 0) {
    try {
      await page.screenshot({ path: '/tmp/audit-adaptive-failure.png', fullPage: true })
    } catch {
      /* 页面已崩溃时不掩盖原始失败 */
    }
  }
  await browser.close()
}

if (failures.length > 0) {
  console.error(`\n${failures.length} 条运行时断言失败`)
  process.exit(1)
}
console.log('\n六页查询栏自适应验收全部通过')
