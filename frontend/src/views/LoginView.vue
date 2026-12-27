<template>
  <div class="login-page" @click="onBgClick">
    <!-- 底层：星尘 + 随机流星（canvas，纯装饰；不支持 canvas 时回落到 CSS 渐变） -->
    <canvas ref="netCanvas" class="net-bg" aria-hidden="true" />
    <div
      v-if="starTip"
      class="star-tip"
      :class="{ gold: starTip.gold, achievement: starTip.achieve }"
      :style="{ left: starTip.x + 'px', top: starTip.y + 'px' }"
      @click.stop
    >
      <div v-if="starTip.achieve" class="star-tip-banner">★ ACHIEVEMENT UNLOCKED ★</div>
      <div class="star-tip-head">
        <span class="star-tip-fmt" :class="'fmt-' + starTip.tone">{{ starTip.fmt }}</span>
        <span class="star-tip-method" :class="'m-' + starTip.method.toLowerCase()">{{ starTip.method }}</span>
        <span class="star-tip-path">{{ starTip.path }}</span>
        <span class="star-tip-status" :class="'st-' + starTip.statusTone">{{ starTip.status }}</span>
      </div>
      <pre class="star-tip-body" v-html="starTip.html" />
      <div class="star-tip-foot">{{ starTip.ms }}ms · {{ starTip.footTag }}</div>
    </div>
    <main class="login-card" role="form" :aria-label="t('auth.login.formAria')">
      <!-- 左：品牌区 -->
      <aside class="login-left">
        <div class="brand-block">
          <div class="brand-line">
            <BrandMark class="brand-logo" />
            <div class="brand-title">SimMock</div>
          </div>
          <div class="terminal">
            <div class="terminal-header">
              <span class="td red"></span>
              <span class="td yellow"></span>
              <span class="td green"></span>
              <span class="terminal-title">{{ t('auth.login.terminalTitle') }}</span>
            </div>
            <div class="terminal-body">
              <span ref="typeTarget" class="type-target"><span class="cursor"></span></span>
              <div ref="interceptLog" class="intercept-log"></div>
            </div>
          </div>
        </div>
      </aside>

      <!-- 右：表单 -->
      <section class="login-right">
        <div class="form-header">
          <div class="form-title">{{ t('auth.login.welcome') }}</div>
          <div class="form-subtitle">{{ t('auth.login.subtitle') }}</div>
        </div>

        <el-form
          ref="formRef"
          :model="form"
          :rules="rules"
          label-position="top"
          hide-required-asterisk
          :show-message="false"
          class="login-form"
          :class="{ shake: shaking }"
          @keyup.enter="onSubmit"
        >
          <el-form-item prop="username" class="input-group">
            <label class="input-label">{{ t('auth.login.account') }}</label>
            <el-input
              ref="usernameInput"
              v-model="form.username"
              :placeholder="t('auth.login.username')"
              autocomplete="username"
              :prefix-icon="User"
            />
          </el-form-item>

          <el-form-item prop="password" class="input-group">
            <label class="input-label">{{ t('auth.login.password') }}</label>
            <el-input
              v-model="form.password"
              type="password"
              show-password
              :placeholder="t('auth.login.password')"
              autocomplete="current-password"
              :prefix-icon="Lock"
            />
          </el-form-item>

          <div class="remember-row">
            <el-checkbox v-model="rememberMe">{{ t('auth.login.remember') }}</el-checkbox>
            <span class="forgot-link" @click="forgotPassword">{{ t('auth.login.forgot') }}</span>
          </div>

          <button type="button" class="login-btn" :class="{ success: loginOk }" :disabled="loading" @click="onSubmit">
            <span v-if="loading && !loginOk" class="btn-spinner" />{{ loginOk ? t('auth.login.success') : loading ? t('auth.login.submitting') : t('auth.login.submit') }}
          </button>
        </el-form>

        <div class="form-footer">
          <i18n-t keypath="auth.login.footerLink" tag="span">
            <template #apply><span class="apply-link" @click="applyAccount">{{ t('auth.login.apply') }}</span></template>
          </i18n-t>
        </div>
      </section>
    </main>
  </div>
</template>

<script setup lang="ts">
import { specificErrorText } from '@/utils/errorText'
import { computed, onMounted, onUnmounted, reactive, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { useI18n } from 'vue-i18n'
import { type FormInstance, type FormRules } from 'element-plus'
import { BrandMark, User, Lock } from '@/components/icons'
import { login } from '@/api/auth'
import { useAuthStore } from '@/stores/auth'
import { currentLocale } from '@/locales/index.ts'
import { createStarMockSession, type StarMockPayload } from '@/utils/loginStarMock'
import { safePostLoginRedirect } from '@/utils/desktopAuth'

const route = useRoute()
const router = useRouter()
const authStore = useAuthStore()
const { t } = useI18n()

const formRef = ref<FormInstance>()
const usernameInput = ref<{ focus: () => void } | null>(null)
const loading = ref(false)
// 记住我：只记用户名 + 持久化 token。
// token 持久化由 authStore.setToken(remember) 负责；这里仅做用户名回填。
const CRED_KEY = 'simmock:cred'
const rememberMe = ref(true)
const shaking = ref(false)
const typeTarget = ref<HTMLElement | null>(null)
const interceptLog = ref<HTMLElement | null>(null)
const netCanvas = ref<HTMLCanvasElement | null>(null)
const loginOk = ref(false)

const form = reactive({ username: '', password: '' })
/* 校验文案随语言切换：computed 让 el-form 拿到新的 rules 对象 */
const rules = computed<FormRules>(() => ({
  username: [{ required: true, message: t('auth.login.usernameRequired'), trigger: 'blur' }],
  password: [{ required: true, message: t('auth.login.passwordRequired'), trigger: 'blur' }],
}))

let netReducedMq: MediaQueryList | null = null
function onNetReducedChange() {
  if (netReducedMq?.matches) stopNetBg()
  else startNetBg()
}

onMounted(() => {
  // 记住我：只回填用户名；历史版本若存过明文密码，一次性清除
  try {
    const raw = localStorage.getItem(CRED_KEY)
    if (raw) {
      const saved = JSON.parse(raw)
      if (saved?.username) form.username = saved.username
      if (saved && 'password' in saved) {
        localStorage.setItem(CRED_KEY, JSON.stringify({ username: saved.username || '' }))
      }
      rememberMe.value = true
    } else {
      rememberMe.value = false
    }
  } catch {
    /* ignore */
  }
  // 自动聚焦用户名，减少一次点击
  usernameInput.value?.focus()
  // 启动终端 JSON 流式输出
  scheduleType(400)
  // 启动背景星尘粒子
  startNetBg()
  // 系统「减弱动态效果」运行中切换时，2D 星尘与底层 3D 场景一起停/启
  netReducedMq = window.matchMedia('(prefers-reduced-motion: reduce)')
  netReducedMq.addEventListener('change', onNetReducedChange)
  // 被跳回登录页且带了 reason=expired（token 过期 / 被挤下线）：
  // 终端回填一条中性提示。延一拍出手，免得和开场动画抢首屏；
  // 文案不透露"别处登录"——后端同样只给中性 401。
  if (route.query.reason === 'expired') {
    setTimeout(() => appendIntercept(401, t('auth.login.sessionExpired'), null), 600)
  }
})

onUnmounted(() => {
  window.clearTimeout(typeTimer)
  netReducedMq?.removeEventListener('change', onNetReducedChange)
  netReducedMq = null
  stopNetBg()
})

async function onSubmit() {
  if (!formRef.value) return
  // 前端校验失败也回填终端（本地 CHECK，未发请求）：收集各字段 message 并去重
  const valid = await formRef.value
    .validate()
    .then(() => true)
    .catch((fields) => {
      const msgs = Object.values(
        (fields ?? {}) as Record<string, Array<{ message?: string }>>,
      )
        .flat()
        .map((f) => f?.message)
        .filter((m): m is string => !!m)
      appendIntercept('VALID', [...new Set(msgs)].join('；') || t('auth.login.formInvalid'), null, {
        kind: 'info',
        method: 'CHECK',
        path: '/login/form',
      })
      return false
    })
  if (!valid) return

  loginOk.value = false
  loading.value = true
  const t0 = Date.now()
  try {
    const res = await login(form)
    authStore.setToken(res.data.access_token, rememberMe.value)
    // 记住我：只存用户名（token 持久化已由上一行按勾选处理）
    try {
      if (rememberMe.value) {
        localStorage.setItem(CRED_KEY, JSON.stringify({ username: form.username }))
      } else {
        localStorage.removeItem(CRED_KEY)
      }
    } catch {
      /* ignore */
    }
    await authStore.fetchUser()
    // 成功：按钮变绿 + 终端回填这次登录（唯一反馈通道），随即跳转
    loginOk.value = true
    appendIntercept(200, t('auth.login.loginSuccess'), Date.now() - t0, { kind: 'ok' })
    const redirect = safePostLoginRedirect(route.query.redirect)
    router.replace(redirect)
  } catch (err: any) {
    const data = err?.response?.data
    const detail = data?.detail
    // 422 detail 是数组（含 input 回显的 password_cipher，绝不能直接渲染）：
    // 只取第一条的人话 msg，去掉 pydantic 的 "Value error, " 前缀
    // 先走全局链（message_key → message → detail → 传输层 → 兜底），
    // 再叠登录页特有的两步：公钥轮换判定、以及**绝不再回退 err.message**
    // （那是 axios 英文引擎原文，会出现在左侧终端里）。
    let msg: string = specificErrorText(err) || data?.message || ''
    if (!msg) {
      if (typeof detail === 'string') msg = detail
      else if (Array.isArray(detail)) msg = detail[0]?.msg ?? ''
    }
    msg = msg.replace(/^Value error, /, '')
    // 公钥轮换的兜底（正常走 withFreshPubkey 自动重试，用户基本看不到）
    if (msg.includes('key_id')) msg = t('auth.login.timeout')
    if (!msg) msg = t('auth.login.failed')
    // 失败：输入区轻微抖动，
    // 左侧终端回填这次拦截的真实信息（唯一的文字反馈通道，不回显任何凭证）
    triggerShake()
    appendIntercept(err?.response?.status ?? 'ERR', msg, Date.now() - t0)
  } finally {
    loading.value = false
  }
}

function triggerShake() {
  shaking.value = false
  requestAnimationFrame(() => {
    shaking.value = true
  })
  window.setTimeout(() => {
    shaking.value = false
  }, 400)
}

// ===== 左侧终端 JSON 流式输出（打字机）=====
// 文案随语言切换重建（品牌名与 slogan 是目录里的两条）；切换时清空重播。
function buildCodeSegments(): Array<{ text: string; cls?: string }> {
  return [
    { text: '{' },
    { text: '\n  "code": ', cls: 'key' },
    { text: '200', cls: 'number' },
    { text: ',' },
    { text: '\n  "name": ', cls: 'key' },
    { text: `"${t('auth.login.terminalBrand')}"`, cls: 'string' },
    { text: ',' },
    { text: '\n  "title": ', cls: 'key' },
    { text: `"${t('auth.login.terminalSlogan')}"`, cls: 'string' },
    { text: ',' },
    { text: '\n  "status": ', cls: 'key' },
    { text: '"ready"', cls: 'string' },
    { text: ',' },
    { text: '\n  "mock": ', cls: 'key' },
    { text: 'true', cls: 'boolean' },
    { text: '\n}' },
  ]
}
let CODE_SEGMENTS = buildCodeSegments()
let segIndex = 0
let charPos = 0
/* 单链式 setTimeout：切换语言要重启打字机，旧链必须被取消，否则两链并发出重复字符 */
let typeTimer = 0
function scheduleType(delay: number) {
  window.clearTimeout(typeTimer)
  typeTimer = window.setTimeout(typeNext, delay)
}
function typeNext() {
  const target = typeTarget.value
  if (!target) return
  // 全部输出完 → 短暂停留后清空重播；一旦回填过拦截信息就停在现场
  if (segIndex >= CODE_SEGMENTS.length) {
    if (interceptMode) return
    window.clearTimeout(typeTimer)
    typeTimer = window.setTimeout(() => {
      if (typeTarget.value) typeTarget.value.innerHTML = '<span class="cursor"></span>'
      segIndex = 0
      charPos = 0
      typeNext()
    }, 4000)
    return
  }
  const seg = CODE_SEGMENTS[segIndex]
  const text = seg.text
  const cursor = target.querySelector('.cursor')
  if (charPos < text.length) {
    const ch = text.charAt(charPos)
    if (ch === '\n') {
      target.insertBefore(document.createElement('br'), cursor)
    } else {
      const span = document.createElement('span')
      span.className = seg.cls || ''
      span.textContent = ch
      target.insertBefore(span, cursor)
    }
    charPos++
    scheduleType(32 + Math.random() * 50)
  } else {
    segIndex++
    charPos = 0
    scheduleType(90)
  }
}

// ===== 背景：星尘 + 随机流星 =====
// 星尘漂移；鼠标靠近时被点亮推开，带整体视差与辉光跟随。
// 流星没有固定轨道/连线：起点、方向、速度（慢/中/快三档）、寿命都是随机的。
// 星星与流星都可点：悬停放大 + pointer，点击后在鼠标旁弹出 fake mock 返回（starTip）。
// 同一 id 永远是同一份内容（种子 = id，刷新页面才重排）。
interface Star { id: number; x: number; y: number; r: number; depth: number; vx: number; vy: number; ox: number; oy: number; tw: number; kind: 'normal' | 'runner'; taps: number; test?: boolean; mock?: StarHit }
// 结构与 Star 的公共字段对齐，复用 showStarTip / fakeMockFor
interface Meteor { id: number; x: number; y: number; vx: number; vy: number; age: number; life: number; tail: number; cyan: boolean; r: number; kind: 'normal'; taps: number; mock?: StarHit }
// 星点与流星共用的 mock 目标：只依赖 id/kind/taps/mock
type MockTarget = Pick<Star, 'id' | 'kind' | 'taps'> & { mock?: StarHit }
type StarHit = StarMockPayload & { x: number; y: number }
const starTip = ref<StarHit | null>(null)
let starTipTimer = 0
const starMockSession = createStarMockSession()
// 点击卡片空白处（非登录卡）才允许命中星星，避免弹层遮挡表单
function starClickable(e: MouseEvent) {
  return (e.target as HTMLElement).closest('.login-card, .star-tip') == null
}
function showStarTip(star: MockTarget, sx: number, sy: number) {
  // 同星同内容：第一次点开生成并缓存，后续直接复用（仅重算弹窗位置）；
  // runner 例外：追逐进度（taps）每次点都变，需失效缓存重算
  if (star.kind === 'runner') star.mock = undefined
  if (!star.mock) {
    const generated = starMockSession.generate(star, {
      escaped: t('auth.login.starEscaped'),
      almost: t('auth.login.starAlmost'),
      remaining: (n) => t('auth.login.starRemaining', { n }),
      caught: t('auth.login.starCaught'),
      title: t('auth.login.starTitle'),
    })
    star.mock = { ...generated, x: 0, y: 0 }
  }
  const pad = 16
  const widthMap = { compact: 290, medium: 340, wide: 420 } as const
  const estW = star.mock.achieve ? 350 : widthMap[star.mock.width]
  const lineCount = star.mock.html.split('\n').length
  const estH = Math.min(390, (star.mock.achieve ? 120 : 88) + lineCount * 20)
  starTip.value = {
    ...star.mock,
    x: Math.min(Math.max(sx + 18, pad), Math.max(pad, window.innerWidth - estW - pad)),
    y: Math.min(Math.max(sy - estH - 14, pad), Math.max(pad, window.innerHeight - estH - pad)),
  }
  window.clearTimeout(starTipTimer)
  starTipTimer = window.setTimeout(() => {
    starTip.value = null
  }, star.mock.achieve ? 8000 : 4000)
}
function onBgClick(e: MouseEvent) {
  if (!starClickable(e)) return
  // 星点优先（24px），未命中再找流星头部（24px）
  let best: MockTarget | null = null
  let bestD2 = 24 * 24
  const w = window.innerWidth
  const h = window.innerHeight
  const px = netMouse.inside ? (netMouse.gx - w / 2) * 0.035 : 0
  const py = netMouse.inside ? (netMouse.gy - h / 2) * 0.035 : 0
  for (const s of netStars) {
    const dx = s.x + px * s.depth + s.ox - e.clientX
    const dy = s.y + py * s.depth + s.oy - e.clientY
    const d2 = dx * dx + dy * dy
    if (d2 < bestD2) {
      bestD2 = d2
      best = s
    }
  }
  if (!best) {
    for (const m of netMeteors) {
      const dx = m.x - e.clientX
      const dy = m.y - e.clientY
      const d2 = dx * dx + dy * dy
      if (d2 < bestD2) {
        bestD2 = d2
        best = m
      }
    }
  }
  if (best) {
    // runner 被点中一次记一次，三次后束手就擒
    if (best.kind === 'runner') best.taps += 1
    const rippleCol = best.kind === 'runner' ? '#34D399' : (best as Meteor).cyan ? '#7DF3FF' : '#C7D2FE'
    netRipples.push({ x: e.clientX, y: e.clientY, r: 4, max: 44, col: rippleCol })
    showStarTip(best, e.clientX, e.clientY)
  } else {
    starTip.value = null
  }
}
let netRaf = 0
let netStars: Star[] = []
let netMeteors: Meteor[] = []
let netMeteorSeq = 100000
let netMeteorHoverId = -1
let netRipples: Array<{ x: number; y: number; r: number; max: number; col: string }> = []
let netLast = 0
let netT = 0
let netHover: Star | null = null
let netHoverT = 0
// runner 逃跑冷静期：瞬移后 0.6s 内不再跑，防止一帧内反复横跳
let netFleeT = 0
const netMouse = { x: -9999, y: -9999, gx: -9999, gy: -9999, inside: false }
function spawnMeteor(w: number, h: number, initial: boolean): Meteor {
  // 速度分三档：慢 24-60 / 中 62-140 / 快 155-285 px/s，避免所有流星同频
  const tier = Math.random()
  const speed = tier < 0.35 ? 24 + Math.random() * 36 : tier < 0.8 ? 62 + Math.random() * 78 : 155 + Math.random() * 130
  const ang = Math.random() * Math.PI * 2
  const life = 4 + Math.random() * 5
  return {
    id: netMeteorSeq++,
    x: Math.random() * w,
    y: Math.random() * h,
    vx: Math.cos(ang) * speed,
    vy: Math.sin(ang) * speed,
    // initial=true 时随机已飞一段时间，避免首屏 12 颗同时淡入
    age: initial ? Math.random() * life * 0.8 : 0,
    life,
    tail: 24 + speed * 0.34 + Math.random() * 28,
    cyan: Math.random() < 0.22,
    r: 1.1 + Math.random() * 0.8,
    kind: 'normal',
    taps: 0,
  }
}
function seedMeteors() {
  netMeteors = []
  netMeteorSeq = 100000
  netMeteorHoverId = -1
  const w = window.innerWidth
  const h = window.innerHeight
  for (let i = 0; i < 12; i++) netMeteors.push(spawnMeteor(w, h, true))
}
function seedStars() {
  const w = window.innerWidth
  const h = window.innerHeight
  const n = Math.max(120, Math.min(260, Math.round((w * h) / 5500)))
  netStars = Array.from({ length: n }, (_, i) => {
    // 彩蛋种类由 id 决定：会跑的星约 2%，同星恒定
    const roll = (i * 2654435761) % 100
    const kind = roll < 2 ? 'runner' : 'normal'
    return {
      id: i,
      kind,
      taps: 0,
      x: Math.random() * w,
      y: Math.random() * h,
      r: 0.8 + Math.random() * 1.6,
      depth: 0.3 + Math.random() * 0.7,
      vx: (Math.random() - 0.5) * 9,
      vy: (Math.random() - 0.5) * 9,
      ox: 0,
      oy: 0,
      tw: 0.5 + Math.random(),
    }
  })
  // 测试钩子：?redstar=1 时在右侧空白处放一颗大红色 runner，不跑，点 3 次看成就
  if (new URLSearchParams(window.location.search).has('redstar')) {
    netStars.push({
      id: 99991, kind: 'runner', taps: 0, test: true,
      x: w * 0.5, y: 56, r: 7, depth: 0, vx: 0, vy: 0, ox: 0, oy: 0, tw: 1,
    })
  }
}
function startNetBg() {
  const cv = netCanvas.value
  if (!cv || window.matchMedia('(prefers-reduced-motion: reduce)').matches) return
  const ctx = cv.getContext('2d')
  if (!ctx) return
  const fit = () => {
    const dpr = Math.min(window.devicePixelRatio || 1, 2)
    cv.width = window.innerWidth * dpr
    cv.height = window.innerHeight * dpr
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0)
    seedStars()
    seedMeteors()
  }
  const onMove = (e: MouseEvent) => {
    netMouse.x = e.clientX
    netMouse.y = e.clientY
    netMouse.inside = true
    // 悬停命中节流计算（约 8/帧）：渲染循环只读 netHover，避免每帧全量扫描
    const now = performance.now()
    if (now - netHoverT < 120) return
    netHoverT = now
    netHover = null
    netMeteorHoverId = -1
    const overCard = (e.target as HTMLElement | null)?.closest?.('.login-card, .star-tip') != null
    if (overCard) return
    const w = window.innerWidth
    const h = window.innerHeight
    const px = (netMouse.gx - w / 2) * 0.035
    const py = (netMouse.gy - h / 2) * 0.035
    const H2 = 18 * 18
    for (const s of netStars) {
      const dx = s.x + px * s.depth + s.ox - e.clientX
      const dy = s.y + py * s.depth + s.oy - e.clientY
      if (dx * dx + dy * dy < H2) {
        netHover = s
        break
      }
    }
    // 流星头部同样可悬停（位置每帧变，这里用上一帧坐标，18px 内算命中）
    if (!netHover) {
      for (const m of netMeteors) {
        const dx = m.x - e.clientX
        const dy = m.y - e.clientY
        if (dx * dx + dy * dy < H2) {
          netMeteorHoverId = m.id
          break
        }
      }
    }
    // runner 逃跑：鼠标靠近 70px 内，往反方向瞬移（冷静 0.6s，瞬移后清悬停）
    if (now - netFleeT > 600) {
      const F2 = 70 * 70
      for (const s of netStars) {
        if (s.kind !== 'runner' || s.test) continue
        const dx = s.x + px * s.depth + s.ox - e.clientX
        const dy = s.y + py * s.depth + s.oy - e.clientY
        if (dx * dx + dy * dy < F2) {
          const w = window.innerWidth
          const h = window.innerHeight
          const ang = Math.atan2(dy, dx) + (Math.random() - 0.5) * 1.2
          const dist = 140 + Math.random() * 160
          s.x = Math.min(Math.max(s.x + Math.cos(ang) * dist, 20), w - 20)
          s.y = Math.min(Math.max(s.y + Math.sin(ang) * dist, 20), h - 20)
          s.ox = 0
          s.oy = 0
          s.mock = undefined
          netFleeT = now
          if (netHover === s) netHover = null
          break
        }
      }
    }
  }
  const onLeave = () => {
    netMouse.inside = false
  }
  fit()
  window.addEventListener('resize', fit)
  window.addEventListener('mousemove', onMove)
  document.documentElement.addEventListener('mouseleave', onLeave)
  netLast = performance.now()
  netT = 0
  const frame = (ts: number) => {
    netRaf = requestAnimationFrame(frame)
    const dt = Math.min(ts - netLast, 50)
    netLast = ts
    netT += dt
    const w = window.innerWidth
    const h = window.innerHeight
    ctx.clearRect(0, 0, w, h)
    const k = 0.12
    netMouse.gx += (netMouse.x - netMouse.gx) * k
    netMouse.gy += (netMouse.y - netMouse.gy) * k
    // 鼠标辉光（平滑跟随）：这一层只保留指针反馈，不做大面积底光。
    const orb = (x: number, y: number, r: number, col: string, a: number) => {
      const g = ctx.createRadialGradient(x, y, 0, x, y, r)
      g.addColorStop(0, col)
      g.addColorStop(1, 'transparent')
      ctx.globalAlpha = a
      ctx.fillStyle = g
      ctx.beginPath()
      ctx.arc(x, y, r, 0, 7)
      ctx.fill()
      ctx.globalAlpha = 1
    }
    if (netMouse.inside) {
      orb(netMouse.gx, netMouse.gy, 260, '#818CF8', 0.16)
    }
    // 星尘：漂移 + 视差 + 靠近鼠标被点亮推开；悬停态读 netHover 缓存
    const R = 170
    const px = netMouse.inside ? (netMouse.gx - w / 2) * 0.035 : 0
    const py = netMouse.inside ? (netMouse.gy - h / 2) * 0.035 : 0
    netStars.forEach((s) => {
      s.x += (s.vx * dt) / 1000
      s.y += (s.vy * dt) / 1000
      if (s.x < -10) s.x = w + 10
      else if (s.x > w + 10) s.x = -10
      if (s.y < -10) s.y = h + 10
      else if (s.y > h + 10) s.y = -10
      const rx = s.x + px * s.depth + s.ox
      const ry = s.y + py * s.depth + s.oy
      let a = 0.42
      if (netMouse.inside) {
        const dx = rx - netMouse.gx
        const dy = ry - netMouse.gy
        const d = Math.hypot(dx, dy)
        if (d < R && d > 0.01) {
          const f = 1 - d / R
          const push = 0.08
          s.ox += ((dx / d) * f * 26 - s.ox) * push
          s.oy += ((dy / d) * f * 26 - s.oy) * push
          a = 0.42 + f * 0.58
        } else {
          s.ox *= 0.94
          s.oy *= 0.94
        }
      } else {
        s.ox *= 0.94
        s.oy *= 0.94
      }
      a *= 0.75 + 0.25 * Math.sin(netT * 0.001 * s.tw + s.x)
      // 悬停反馈：读 mousemove 节流缓存的 netHover，本循环内零查询
      let rr = s.r
      if (netHover === s) {
        rr = s.r * 1.8
        a = Math.min(1, a + 0.35)
      }
      ctx.globalAlpha = Math.max(0, Math.min(1, a))
      // runner 被悬停时画绿色暗示"可抓"；测试星画大红
      if (s.test) {
        ctx.save()
        ctx.shadowColor = '#EF4444'
        ctx.shadowBlur = 14
      }
      ctx.fillStyle = s.test ? '#EF4444' : netHover === s && s.kind === 'runner' ? '#6EE7B7' : '#C7D2FE'
      ctx.beginPath()
      ctx.arc(rx, ry, rr, 0, 7)
      ctx.fill()
      if (s.test) ctx.restore()
    })
    ctx.globalAlpha = 1
    // 悬停光标统一处理：星点或流星命中都算可点
    if (cv) cv.style.cursor = netHover || netMeteorHoverId >= 0 ? 'pointer' : ''
    drawMeteors(ctx, dt, w, h)
    // 点击波纹
    netRipples = netRipples.filter((rp) => {
      rp.r += dt * 0.05
      if (rp.r >= rp.max) return false
      ctx.globalAlpha = Math.max(0, 1 - rp.r / rp.max) * 0.7
      ctx.strokeStyle = rp.col
      ctx.lineWidth = 1.5
      ctx.beginPath()
      ctx.arc(rp.x, rp.y, rp.r, 0, 7)
      ctx.stroke()
      ctx.globalAlpha = 1
      return true
    })
  }
  netRaf = requestAnimationFrame(frame)
  ;(startNetBg as unknown as { cleanup?: () => void }).cleanup = () => {
    window.removeEventListener('resize', fit)
    window.removeEventListener('mousemove', onMove)
    document.documentElement.removeEventListener('mouseleave', onLeave)
  }
}
function drawMeteors(ctx: CanvasRenderingContext2D, dt: number, w: number, h: number) {
  // 随机补充，保持 12-15 颗；每帧最多补一颗，避免同帧集体出现
  if (netMeteors.length < 15 && Math.random() < 0.05) netMeteors.push(spawnMeteor(w, h, false))
  netMeteors = netMeteors.filter((m) => {
    m.age += dt / 1000
    if (m.age > m.life) return false
    m.x += (m.vx * dt) / 1000
    m.y += (m.vy * dt) / 1000
    if (m.x < -80 || m.x > w + 80 || m.y < -80 || m.y > h + 80) return false
    // 随机淡入淡出，避免凭空闪现/消失
    const a = Math.max(0, Math.min(1, m.age / 0.6) * Math.min(1, (m.life - m.age) / 1.3))
    if (a <= 0.01) return true
    const sp = Math.hypot(m.vx, m.vy) || 1
    const ux = m.vx / sp
    const uy = m.vy / sp
    const isH = netMeteorHoverId === m.id
    // 拖尾：沿运动反方向的渐隐点列
    for (let k = 7; k >= 1; k--) {
      const d = (m.tail * k) / 7
      ctx.globalAlpha = a * Math.pow(1 - k / 8, 2) * 0.55
      ctx.fillStyle = m.cyan ? '#7DF3FF' : '#A5B4FC'
      ctx.beginPath()
      ctx.arc(m.x - ux * d, m.y - uy * d, Math.max(0.3, m.r * (1 - k / 9)), 0, 7)
      ctx.fill()
    }
    // 头部光晕 + 亮核（悬停放大）
    ctx.globalAlpha = a * (isH ? 0.22 : 0.12)
    ctx.fillStyle = m.cyan ? '#38BDF8' : '#818CF8'
    ctx.beginPath()
    ctx.arc(m.x, m.y, isH ? 12 : 6, 0, 7)
    ctx.fill()
    ctx.globalAlpha = a
    ctx.fillStyle = m.cyan ? '#C8FCFF' : '#E2E8FF'
    ctx.beginPath()
    ctx.arc(m.x, m.y, isH ? 3.2 : m.r, 0, 7)
    ctx.fill()
    ctx.globalAlpha = 1
    return true
  })
}
function stopNetBg() {
  cancelAnimationFrame(netRaf)
  ;(startNetBg as unknown as { cleanup?: () => void }).cleanup?.()
  netStars = []
  netMeteors = []
  netMeteorHoverId = -1
  netRipples = []
  netHover = null
  netMouse.inside = false
  window.clearTimeout(starTipTimer)
}

// ===== 左侧终端：登录失败回填拦截信息 =====
// 一旦回填，打字机停止清空重播，终端停在"介绍 JSON + 拦截日志"的现场
let interceptMode = false
function escHtml(s: string) {
  return s.replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c] as string))
}
function appendIntercept(
  status: number | string,
  msg: string,
  ms: number | null,
  opts: { kind?: 'fail' | 'info' | 'ok'; method?: string; path?: string } = {},
) {
  interceptMode = true
  const box = interceptLog.value
  if (!box) return
  const { kind = 'fail', method = 'POST', path = '/api/auth/login' } = opts
  const time = new Date().toLocaleTimeString('zh-CN', { hour12: false })
  const mark =
    kind === 'ok'
      ? `<span class="il-ok">✓ ${escHtml(String(status))}</span>`
      : kind === 'info'
        ? `<span class="il-info">ℹ ${escHtml(String(status))}</span>`
        : `<span class="il-fail">✕ ${escHtml(String(status))}</span>`
  const subLabel =
    kind === 'ok'
      ? t('auth.login.interceptResult')
      : kind === 'info'
        ? t('auth.login.interceptHint')
        : t('auth.login.interceptReason')
  const line = document.createElement('div')
  line.className = 'il-line'
  line.innerHTML =
    `<div class="il-head"><span class="il-time">${time}</span> ` +
    mark + ' ' +
    `<span class="il-method">${escHtml(method)}</span> <span class="il-path">${escHtml(path)}</span> ` +
    `<span class="il-ms">${ms == null ? 'local' : `${ms}ms`}</span></div>` +
    `<div class="il-sub">${subLabel}：${escHtml(msg)}</div>`
  box.appendChild(line)
  // 下方日志区独立滚动（无滚动条）：回填后自动沉底，保证最新一条可见
  box.scrollTop = box.scrollHeight
  while (box.children.length > 10) box.firstChild?.remove()
}

function forgotPassword() {
  appendIntercept(200, t('auth.login.forgotHint'), null, {
    kind: 'info', method: 'GET', path: '/api/users/reset-policy',
  })
}

function applyAccount() {
  appendIntercept(403, t('auth.login.registerClosed'), null, {
    kind: 'info', method: 'GET', path: '/api/auth/register',
  })
}

/* 语言切换兜底：登录页已无切换入口（默认跟随浏览器语言）；若未来语言在挂载后
   仍被切换，终端是逐字打出来的，不重启就会留着旧语言；星星的 fake 返回按生成时的
   语言缓存，也一并失效重算。 */
watch(currentLocale, () => {
  CODE_SEGMENTS = buildCodeSegments()
  interceptMode = false
  if (interceptLog.value) interceptLog.value.innerHTML = ''
  if (typeTarget.value) typeTarget.value.innerHTML = '<span class="cursor"></span>'
  segIndex = 0
  charPos = 0
  starTip.value = null
  netStars.forEach((star) => { star.mock = undefined })
  netMeteors.forEach((meteor) => { meteor.mock = undefined })
  starMockSession.reset()
  scheduleType(120)
})
</script>

<style scoped>
/*
 * ⚠️ 这里必须是 height:100dvh + overflow-y:auto，不能是 height:100vh + overflow:hidden：
 * 实测，旧写法在窄视口把 990px 高的卡片垂直居中后上下切死
 * 768x900 卡片顶 -45px、390x844 登录按钮超出视口 5px、375x667 超出 94px、
 * 320x568 超出 143px，且 docScrollH==vh 无任何可滚动祖先（页面滚不动），
 * 375/320 下 elementFromPoint(按钮中心) 返回 null = 触屏点击落空。
 * 这违反 WCAG SC 1.4.10 Reflow 与 SC 2.1.1 Keyboard（手机用户打不开登录页）。
 *
 * ⚠️ 也不能用 min-height:100dvh：App.vue 把 html/body/#app 全钉成 height:100%，
 * 外层没有滚动能力，滚动必须由 .login-page 自己承担；而 min-height 的 flex 容器
 * 会被内容撑到内容高（768x900 实测 clientH=1022 > vh=900），overflow:auto
 * 在"容器和内容一样高"时无从可滚 —— 等于没修。必须用固定 height 锁住容器边界。
 *
 * ⚠️ align-items 用 flex-start 而非 center：flex 滚动容器里 center 有经典 bug
 * 内容超过容器时，居中会把头部推到负坐标（768x900 实测卡片 [-106,884]，
 * 顶部 106px 被切、要滚才看得见，而视觉上完全看不出"上面还有东西"）。
 * flex-start 让内容从顶部堆起，超高时靠滚动兜底，两端都不会丢。
 *
 * ⚠️ 但 flex-start 一刀切会让**能放下的正常桌面**也失去垂直居中（用户反馈
 * 「为什么都不居中了」）。居中与不裁切是可以同时拿到的：flex-start 定住对齐
 * 容器，再给卡片 `margin: auto 0` —— 交叉轴 auto margin 在**有剩余空间时**居中，
 * 在**空间为负时按规范解析为 0**，于是超高自动退回顶端、靠滚动兜底。
 * 两条一起写才是完整语义：flex-start 是"溢出时的对齐"，auto margin 是"放得下时的居中"。
 * （不用 `align-items: safe center`：它对 flex 交叉轴的支持面比 auto margin 窄，
 * 而这里是登录页，浏览器/内嵌 WebView 版本不可控。）
 */
.login-page {
  position: relative;
  box-sizing: border-box;
  height: 100vh;
  height: 100dvh; /* 移动端浏览器工具栏会伸缩，dvh 才是真实可视高 */
  overflow-y: auto;
  overflow-x: hidden;
  -webkit-overflow-scrolling: touch;
  display: flex;
  align-items: flex-start;
  justify-content: center;
  padding: 32px 20px;
  /* B 方案深色底：近黑墨蓝 + 极缓径向光，卡片下方不留大面积彩色星云 */
  background:
    radial-gradient(1100px 760px at 50% 50%, rgba(79, 70, 229, 0.11), transparent 70%),
    linear-gradient(160deg, #060a14 0%, #090e1d 60%, #0a1022 100%);
}
/* 星尘背景画布：铺满登录页，卡片之下 */
.net-bg {
  position: absolute;
  top: 0; right: 0; bottom: 0; left: 0;
  width: 100%;
  height: 100%;
  pointer-events: none;
}
/* 星星弹出的 mock 响应卡片：跟随点击位置，深色玻璃态 + 克制语法高亮（均满足 WCAG ≥ 4.5:1） */
.star-tip {
  position: absolute;
  z-index: 2;
  min-width: 280px;
  width: max-content;
  max-width: min(420px, calc(100vw - 32px));
  background: rgba(8, 12, 30, 0.94);
  border: 1px solid rgba(129, 140, 248, 0.35);
  border-radius: 10px;
  box-shadow: 0 12px 40px rgba(0, 0, 0, 0.5);
  padding: 10px 12px 8px;
  font-family: 'JetBrains Mono', 'Fira Code', ui-monospace, Menlo, monospace;
  animation: star-tip-in 0.22s ease;
  pointer-events: auto;
}
@keyframes star-tip-in {
  from { opacity: 0; transform: translateY(6px) scale(0.97); }
  to { opacity: 1; }
}
.star-tip-head {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 11px;
  padding-bottom: 8px;
  border-bottom: 1px solid rgba(255, 255, 255, 0.08);
}
.star-tip-fmt {
  flex: none;
  font-size: 10px;
  line-height: 1.3;
  font-weight: 700;
  letter-spacing: 0.06em;
  border-radius: 4px;
  padding: 1px 6px;
  border: 1px solid transparent;
}
.star-tip-fmt.fmt-indigo {
  background: rgba(99, 102, 241, 0.18);
  border-color: rgba(129, 140, 248, 0.42);
  color: #c7d2fe;
}
.star-tip-fmt.fmt-sky {
  background: rgba(56, 189, 248, 0.16);
  border-color: rgba(125, 211, 252, 0.38);
  color: #bae6fd;
}
.star-tip-fmt.fmt-slate {
  background: rgba(148, 163, 184, 0.16);
  border-color: rgba(148, 163, 184, 0.36);
  color: #e2e8f0;
}
.star-tip-fmt.fmt-violet {
  background: rgba(139, 92, 246, 0.18);
  border-color: rgba(192, 132, 252, 0.40);
  color: #ddd6fe;
}
.star-tip-fmt.fmt-emerald {
  background: rgba(16, 185, 129, 0.16);
  border-color: rgba(52, 211, 153, 0.38);
  color: #a7f3d0;
}
.star-tip-fmt.fmt-amber {
  background: rgba(245, 158, 11, 0.18);
  border-color: rgba(251, 191, 36, 0.42);
  color: #fde68a;
}
.star-tip-method { flex: none; font-weight: 700; color: #93c5fd; }
.star-tip-method.m-get,
.star-tip-method.m-head,
.star-tip-method.m-options { color: #93c5fd; }
.star-tip-method.m-post { color: #86efac; }
.star-tip-method.m-put,
.star-tip-method.m-patch { color: #fcd34d; }
.star-tip-method.m-delete { color: #fca5a5; }
.star-tip-method.m-ws { color: #c4b5fd; }
.star-tip-path {
  color: #a5b4fc;
  flex: 1;
  min-width: 0;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.star-tip-status { flex: none; font-weight: 700; color: #34d399; }
.star-tip-status.st-ok { color: #34d399; }
.star-tip-status.st-info { color: #7dd3fc; }
.star-tip-status.st-warn { color: #fbbf24; }
.star-tip-status.st-err { color: #f87171; }
.star-tip-body {
  margin: 8px 0 4px;
  max-height: 280px;
  overflow: auto;
  overscroll-behavior: contain;
  scrollbar-width: thin;
  scrollbar-color: rgba(148, 163, 184, 0.35) transparent;
  font-size: 11.5px;
  line-height: 1.75;
  color: #e8ebf7;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}
.star-tip-body::-webkit-scrollbar { width: 6px; height: 6px; }
.star-tip-body::-webkit-scrollbar-thumb {
  background: rgba(148, 163, 184, 0.35);
  border-radius: 3px;
}
.star-tip-body :deep(.sj-k) { color: #818cf8; }
.star-tip-body :deep(.sj-v) { color: #86efac; }
.star-tip-body :deep(.sj-n) { color: #fca5a5; }
.star-tip-body :deep(.sj-b) { color: #c084fc; }
.star-tip-body :deep(.sj-t) { color: #7dd3fc; }
.star-tip-body :deep(.sj-c) { color: #94a3b8; }
.star-tip.gold {
  border-color: rgba(251, 191, 36, 0.65);
  box-shadow: 0 12px 40px rgba(0, 0, 0, 0.5), 0 0 32px rgba(251, 191, 36, 0.25);
}
.star-tip.gold .star-tip-fmt {
  background: #fbbf24;
  border-color: #fbbf24;
  color: #0b1026;
}
/* 成就弹层：更大 + 顶部金色横幅 + 8 秒停留（普通弹层 4 秒） */
.star-tip.achievement {
  width: 350px;
  border-width: 2px;
  animation: achieve-pop 260ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1));
}
@keyframes achieve-pop {
  from { opacity: 0; transform: scale(0.94); }
  to { opacity: 1; }
}
@media (prefers-reduced-motion: reduce) {
  .star-tip,
  .star-tip.achievement {
    animation: none;
  }
}
.star-tip-banner {
  margin: -10px -12px 8px;
  padding: 8px 12px;
  font-size: 12px;
  font-weight: 700;
  letter-spacing: 0.14em;
  text-align: center;
  color: #0b1026;
  background: linear-gradient(135deg, #fbbf24, #f59e0b);
  border-radius: 8px 8px 0 0;
}
.star-tip-foot {
  font-size: 10px;
  color: #94a3b8;
  text-align: right;
}
.login-card {
  position: relative;
  z-index: 1;
  /* 交叉轴 auto margin：放得下时垂直居中，放不下（空间为负）时解析为 0、
     回到 flex-start，不会被推成负坐标 —— 见 .login-page 注释。 */
  margin: auto 0;
  display: grid;
  grid-template-columns: 1fr 1fr;
  width: 900px;
  max-width: 100%;
  min-height: 540px;
  background: #fff;
  border-radius: 16px;
  overflow: hidden;
  box-shadow: 0 40px 100px rgba(0, 0, 0, 0.58), 0 8px 28px rgba(0, 0, 0, 0.35), 0 0 0 1px rgba(255, 255, 255, 0.05);
}

/* ---------- 左：品牌区 ---------- */
.login-left {
  position: relative;
  display: flex;
  flex-direction: column;
  justify-content: center;
  align-items: center;
  text-align: center;
  padding: 44px 40px;
  color: #fff;
  background: #0f172a;
  overflow: hidden;
}
.login-left::after {
  content: '';
  position: absolute;
  bottom: -60px;
  right: -60px;
  width: 220px;
  height: 220px;
  border: 1px solid rgba(255, 255, 255, 0.08);
  border-radius: 50%;
}
.brand-block {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 24px;
  position: relative;
  z-index: 1;
}
.brand-line {
  display: flex;
  align-items: center;
  gap: 16px;
}
.brand-logo {
  width: 54px;
  height: 54px;
  flex: none;
}
.brand-title {
  font-size: 28px;
  font-weight: 700;
  line-height: 1.2;
  letter-spacing: 0.5px;
  text-align: left;
}
.brand-desc {
  margin: 0;
  font-size: 16px;
  font-weight: 500;
  line-height: 1.7;
  color: rgba(255, 255, 255, 0.85);
  text-align: center;
  max-width: 300px;
  letter-spacing: 1px;
}

/* 终端窗口（左侧 JSON 流式输出）*/
.terminal {
  width: 380px;
  max-width: 100%;
  background: rgba(0, 0, 0, 0.4);
  border: 1px solid rgba(255, 255, 255, 0.08);
  border-radius: 12px;
  overflow: hidden;
  backdrop-filter: blur(10px);
  box-shadow: 0 20px 60px rgba(0, 0, 0, 0.3);
  text-align: left;
}
@media (prefers-reduced-transparency: reduce) {
  .terminal {
    backdrop-filter: none;
    background: rgba(15, 23, 42, 0.94);
  }
}
.terminal-header {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 12px 16px;
  background: rgba(255, 255, 255, 0.03);
  border-bottom: 1px solid rgba(255, 255, 255, 0.06);
}
.td {
  width: 10px;
  height: 10px;
  border-radius: 50%;
}
.td.red { background: #ff5f56; }
.td.yellow { background: #ffbd2e; }
.td.green { background: #27c93f; }
.terminal-title {
  margin-left: 8px;
  font-size: 11px;
  /* 0.3 在 #101520 上只有 2.7:1（e2e 扫描实测），终端标题虽是装饰字
     仍属可读文本；0.55 → ≈5:1，两种主题共用同一终端配色 */
  color: rgba(255, 255, 255, 0.55);
  font-family: 'JetBrains Mono', 'Fira Code', ui-monospace, Menlo, monospace;
}
.terminal-body {
  padding: 18px 16px;
  height: 300px;
  display: flex;
  flex-direction: column;
  overflow: hidden;
  font-family: 'JetBrains Mono', 'Fira Code', ui-monospace, Menlo, monospace;
  font-size: 13px;
  line-height: 1.8;
  color: #a5b4fc;
}
.type-target {
  display: block;
  flex: none;
  /* 逐字符 span 里的行首空格默认会被 white-space: normal 折叠（实测宽度 0），
     必须显式保留空白；pre-wrap 同时保留窄视口下的自动折行 */
  white-space: pre-wrap;
  /* 未来若出现无空格长 token（URL/长标识符），在这里断行而不是横向溢出 */
  overflow-wrap: anywhere;
  /* 高度跟随内容：英文 slogan 让 title 折成两行（7 行 → 8 行），
     写死 12.8em + overflow: hidden 会把末尾的 "}" 裁掉。
     min-height 锁 7 行基线防打字抖动；flex: none 保证下方日志再多也压不扁这里，
     日志在自己的滚动区里消化。 */
  min-height: 12.8em;
}
:deep(.terminal-body .key) { color: #818cf8; }
:deep(.terminal-body .string) { color: #86efac; }
:deep(.terminal-body .number) { color: #fca5a5; }
:deep(.terminal-body .boolean) { color: #c084fc; }
.cursor {
  display: inline-block;
  width: 8px;
  height: 15px;
  background: #6366f1;
  vertical-align: middle;
  margin-left: 2px;
  animation: blink 1s step-end infinite;
}
@keyframes blink {
  0%,
  100% { opacity: 1; }
  50% { opacity: 0; }
}
.json-snippet {
  margin: 0;
  text-align: left;
}
.json-snippet {
  font-family: 'JetBrains Mono', 'Fira Code', ui-monospace, Menlo, Consolas, monospace;
  font-size: 11.5px;
  line-height: 1.95;
  color: rgba(255, 255, 255, 0.72);
  position: relative;
  z-index: 1;
}
.jb { color: #e2e8f0; }
.jk { color: #7dd3fc; }
.js { color: #86efac; }
.jn { color: #fbbf24; }
.jp { color: rgba(255, 255, 255, 0.35); }

/* 拦截日志（登录失败回填；动态 innerHTML 需 :deep 才能命中 scoped 样式） */
:deep(.intercept-log:empty) { display: none; }
:deep(.intercept-log) {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  /* 日志多于剩余空间时在这里滚动，上方 JSON 不被压缩；
     细滚动条让"还有内容"可见（隐藏滚动条会让用户误以为展示不全） */
  overscroll-behavior: contain;
  scrollbar-width: thin;
  scrollbar-color: rgba(255, 255, 255, 0.35) transparent;
  margin-top: 8px;
  padding-top: 8px;
  border-top: 1px dashed rgba(255, 255, 255, 0.12);
  font-family: 'JetBrains Mono', 'Fira Code', ui-monospace, Menlo, monospace;
  font-size: 11px;
  line-height: 2;
}
:deep(.intercept-log::-webkit-scrollbar) { width: 8px; height: 0; }
:deep(.intercept-log::-webkit-scrollbar-thumb) {
  /*
   * 0.35 白在终端底（#090e19 叠色）上约 3.2:1，达到非文本 UI 3:1；
   * 0.22 只有约 1.95:1
   */
  background: rgba(255, 255, 255, 0.35);
  border-radius: 4px;
}
:deep(.il-line) {
  animation: il-in 0.3s ease;
}
:deep(.il-head) {
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
@keyframes il-in {
  from { opacity: 0; transform: translateY(6px); }
  to { opacity: 1; }
}
:deep(.il-time) { color: rgba(255, 255, 255, 0.35); }
:deep(.il-fail) { color: #f87171; font-weight: 600; }
:deep(.il-ok) { color: #34d399; font-weight: 600; }
:deep(.il-info) { color: #7dd3fc; font-weight: 600; }
:deep(.il-method) { color: #fbbf24; font-weight: 600; }
:deep(.il-path) { color: #a5b4fc; }
:deep(.il-ms) { color: rgba(255, 255, 255, 0.45); }
:deep(.il-sub) {
  color: rgba(255, 255, 255, 0.75);
  overflow-wrap: anywhere;
  line-height: 1.7;
  margin: 1px 0 5px;
}

/* ---------- 右：表单 ---------- */
.login-right {
  display: flex;
  flex-direction: column;
  justify-content: center;
  padding: 48px 46px;
}
.form-header { margin-bottom: 26px; }
.form-title {
  font-size: 22px;
  font-weight: 700;
  color: #1f2937;
}
.form-subtitle {
  margin-top: 5px;
  font-size: 13.5px;
  color: #9ca3af;
}
.login-form { display: block; }
.input-group { margin-bottom: 20px; }

/* 输入框：默认灰边，聚焦品牌色 + 柔和 ring */
:deep(.login-form .el-input__wrapper) {
  box-shadow: 0 0 0 1px #e5e7eb inset !important;
  border-radius: 10px;
}
:deep(.login-form .el-input__wrapper.is-focus) {
  box-shadow: 0 0 0 1px #4f46e5 inset, 0 0 0 4px #e0e7ff !important;
}
.remember-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  margin: -2px 0 16px;
}
.forgot-link {
  font-size: 13px;
  color: var(--mp-color-primary);
  font-weight: 500;
  cursor: pointer;
}
.forgot-link:hover { color: var(--mp-color-primary-hover); }
.apply-link {
  font-size: 13px;
  color: var(--mp-color-primary);
  font-weight: 600;
  cursor: pointer;
}
.apply-link:hover { color: var(--mp-color-primary-hover); text-decoration: underline; }
@keyframes shake {
  0%,
  100% { transform: translateX(0); }
  20%,
  60% { transform: translateX(-7px); }
  40%,
  80% { transform: translateX(7px); }
}
.shake { animation: shake 0.4s ease; }

.input-label {
  display: block;
  font-size: 13px;
  font-weight: 500;
  color: #4b5563;
  margin: 0 0 8px;
}
.login-btn {
  width: 100%;
  height: 46px;
  margin-top: 6px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 8px;
  background: linear-gradient(135deg, #0f172a 0%, #312e81 100%);
  color: #fff;
  border: none;
  border-radius: 10px;
  font-size: 14px;
  font-weight: 600;
  cursor: pointer;
  transition: background 0.2s ease, filter 0.2s ease, transform 0.1s ease;
}
.login-btn:hover:not(:disabled) { filter: brightness(1.18); }
.login-btn:active:not(:disabled) { transform: translateY(1px); }
.login-btn:disabled { opacity: 0.7; cursor: not-allowed; }
/* 登录成功：按钮变绿（与终端 ✓ 200 的薄荷绿呼应） */
.login-btn.success {
  background: linear-gradient(135deg, #065f46 0%, #059669 100%);
}
.btn-spinner {
  width: 14px; height: 14px;
  border: 2px solid rgba(255, 255, 255, 0.4);
  border-top-color: #fff;
  border-radius: 50%;
  animation: spin 0.7s linear infinite;
}
@keyframes spin { to { transform: rotate(360deg); } }

.form-footer {
  margin-top: 20px;
  font-size: 13px;
  color: #9ca3af;
  text-align: center;
}

.reset-tip {
  margin-top: 14px;
  font-size: 12px;
  color: var(--mp-color-text-secondary);
  text-align: center;
}

/* 窄屏：单栏。
   ⚠️ 这里除了换栏，还要管**高度**：旧版只有 grid-template-columns 那一行，
   卡片仍是 990px（.login-left 的 terminal + 品牌区撑开的固定内容高），
   在 ≤820px 的矮屏上照样被上下切死。
   关键实现细节（768x900 实测踩过一轮）：滚动必须由 **.login-page 自己**承担，
   不能在 .login-card 上设 max-height + overflow-y:auto —— .login-page 是
   min-height 的 flex 容器，子项会被 flex 拉伸到容器高，卡片自己的 max-height
   于是失效（实测 cardMaxH=868 但 card 仍 868 高且 pageH 被钉在 900，
   docScrollH==vh 页面滚不动，按钮落在卡片内部滚动区、页面级 elementFromPoint
   取不到 → 触屏点击落空）。所以这里只让页面可滚 + 卡片贴顶，高度全部交给内容。 */
@media (max-width: 820px) {
  .login-card { grid-template-columns: 1fr; width: 100%; min-height: auto; }
  .login-left { padding: 30px 26px; min-height: 190px; }
  .login-right { padding: 30px 26px; }
  .login-page { padding: 16px; background: #fff; align-items: flex-start; }
}

/* 更矮的屏（横屏手机 / 小窗口）：连品牌区也压掉，只留表单本体。
   断点按内容定：终端块 + 品牌标题在 620px 以下必然挤掉登录按钮。
   注意这条**不设 max-height**：卡片跟着页面一起滚，靠隐藏 .login-left
   把高度压到一屏内（实测隐藏后卡片 446px，390/375/320 三个视口全部一屏放得下）。 */
@media (max-height: 620px), (max-width: 480px) {
  .login-left { display: none; }
  /*
   * ⚠️ 隐藏左栏必须同时把栅格收成 1 列，否则 `.login-card` 仍是
   * `1fr 1fr` 的两列：表单落进第 1 列、第 2 列留一块纯白，卡片还是一个
   * 900px 的半空壳。
   * 收成单列后按表单本身的舒适宽限一下（420px），大屏不再被 900px 撑开。
   */
  .login-card { grid-template-columns: 1fr; width: min(420px, 100%); }
  .form-header { margin-bottom: 12px; }
}

/* 中间地带：820px 断点内的单栏卡片 + 视口高 620~960。
   实测 768x900 是唯一还需要滚动的组合（卡片 990px vs 可用 868px）——
   桌面窗口拖到这个尺寸时登录按钮要滚一下才看得见。这里把终端窗口收掉
   （它是品牌区里最高的一块，实测 ~220px），卡片降到一屏内。
   注意不能简单隐藏 .login-left：820~480px 之间左栏是唯一的品牌表达。 */
@media (min-width: 481px) and (max-width: 820px) and (max-height: 960px) {
  .login-left .terminal { display: none; }
  .login-left { min-height: auto; padding: 22px 26px; }
  .login-card { min-height: auto; }
}
</style>