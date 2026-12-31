/**
 * 系统设置草稿逻辑的断言（utils/systemSettingsDraft.ts）。
 *
 * 跑法（scripts/ 下无测试运行器，见 scripts/README.md）：
 *   cd frontend && node --experimental-strip-types scripts/system-settings-draft.test.mts
 * 预期末行「N 条断言全部通过」，退出码 0。整组跑：cd frontend && npm test
 *
 * ================================ 断言清单（6 组 / 61 条）================================
 *   1) parseRate / toCount：拆 `N/unit`、非法兜底（10）
 *   2) canonicalOf / isEnvLocked / isDirty：脏判定的三条边界
 *   3) draftOf / boolDraft / intDraft：展示值映射
 *   4) ★ 限流双控件合成（rateCount/rateUnit/setRateCount/setRateUnit）
 *   5) ★ planTabSave：提交前校验（空值 / 非法限流 / 正常项）
 *   6) 脏数据不得把纯函数炸掉
 *
 * ★★ 组 4 是本文件存在的**主要理由**：重构中出过一次双重转换 bug ——
 *   展示层把 `N/unit` 拆成次数/单位，写回时又合成 `N/unit`，中途有一层
 *   把「次数」当「完整值」又 parse 一次，正则不匹配掉进兜底，
 *   表现是「保存成功、库里是 7、界面显示 10」。4.5/4.6 就是钉死它的。
 */
import {
  boolDraft,
  canonicalOf,
  describeSkip,
  dirtyOf,
  draftOf,
  intDraft,
  isDirty,
  isEnvLocked,
  parseRate,
  planTabSave,
  rateCount,
  rateUnit,
  setRateCount,
  setRateUnit,
  toCount,
  type Drafts,
} from '../src/utils/systemSettingsDraft.ts'
import type { SystemSettingItem } from '../src/api/systemSettings.ts'

let fails = 0
let pass = 0

function eq(actual: unknown, expected: unknown, label: string) {
  const a = JSON.stringify(actual), e = JSON.stringify(expected)
  if (a !== e) {
    console.error(`✗ ${label}\n    实际 ${a}\n    期望 ${e}`)
    fails++
  } else {
    pass++
    console.log(`✓ ${label}`)
  }
}
function yes(cond: boolean, label: string) {
  if (cond) { pass++; console.log(`✓ ${label}`) }
  else { console.error(`✗ ${label}`); fails++ }
}

/** 造一项配置。drafts 相关的测试都靠它，保证字段齐全。 */
function item(o: Partial<SystemSettingItem> = {}): SystemSettingItem {
  return {
    key: 'k', type: 'str', label: '标签', description: '', group: 'G',
    value: '', effective: '', source: 'default', ...o,
  }
}
const RATE = item({ key: 'login_rate_limit', type: 'str', label: '登录限流' })

// ---- 1) parseRate / toCount（9）----
{
  eq(parseRate('7/minute'), { count: 7, unit: 'minute' }, '1.1 常规 N/minute')
  eq(parseRate('30/second'), { count: 30, unit: 'second' }, '1.2 second')
  eq(parseRate('12/HOUR'), { count: 12, unit: 'hour' }, '1.3 大写单位也认（转小写）')
  eq(parseRate(' 5/hour '), { count: 5, unit: 'hour' }, '1.4 首尾空白容忍')
  eq(parseRate('abc'), { count: 10, unit: 'minute' }, '1.5 非法 → 合法兜底（UI 永远有值可显示）')
  eq(parseRate(''), { count: 10, unit: 'minute' }, '1.6 空串 → 兜底')
  eq(parseRate(undefined), { count: 10, unit: 'minute' }, '1.7 undefined → 兜底')
  eq(parseRate('7'), { count: 10, unit: 'minute' }, '1.8 ★只有次数（缺 /unit）→ 兜底，不是 7')
  eq(toCount('7'), 7, '1.9 toCount 正常')
}

// ---- 2) canonicalOf / isEnvLocked / isDirty（13）----
{
  const b1 = item({ key: 'b1', type: 'bool', value: 'false', effective: false })
  const b2 = item({ key: 'b2', type: 'bool', value: 'false', effective: true })
  eq(canonicalOf(b1), 'false', '2.1 bool canonical 取 effective')
  // env 改了生效值但库里是 false：用 value 比较会误判「没改」，
  // 用 effective 比较才对（控件显示的也是生效值）
  eq(canonicalOf(b2), 'true', '2.2 ★env 覆盖时 canonical 跟 effective 而非 value')
  eq(canonicalOf(item({ value: '180' })), '180', '2.3 非 bool canonical 取 value')
  eq(canonicalOf(item({ value: '' })), '', '2.4 空值 canonical 是空串')

  const envLock = item({ type: 'bool', source: 'env', effective: true, value: 'false' })
  yes(isEnvLocked(envLock), '2.5 env 且生效 → 锁定')
  yes(!isEnvLocked(item({ type: 'bool', source: 'env', effective: false })), '2.6 env 但未生效 → 不锁')
  yes(!isEnvLocked(item({ source: 'db' })), '2.7 db 来源 → 不锁')

  const t = item({ key: 't', value: '180' })
  yes(!isDirty(t, {}), '2.8 没草稿 → 不脏')
  yes(!isDirty(t, { t: '180' }), '2.9 草稿 == 库值 → 不脏')
  yes(isDirty(t, { t: '181' }), '2.10 草稿 != 库值 → 脏')
  // ★env 锁定项即便有草稿也不算脏：控件已置灰，用户根本改不出来，
  //   留着它只会让保存按钮莫名可点、并把它当"改动"提交（后端会拒）
  yes(!isDirty(envLock, { [envLock.key]: 'true' }), '2.11 ★env 锁定项有草稿也不算脏')

  const items = [item({ key: 'a', value: '1' }), item({ key: 'b', value: '2' }), item({ key: 'c', value: '3' })]
  eq(dirtyOf(items, { b: '99' }).map((i) => i.key), ['b'], '2.12 dirtyOf 只挑脏的')
  eq(dirtyOf(items, {}).length, 0, '2.13 无草稿 → 空')
}

// ---- 3) draftOf / boolDraft / intDraft（11）----
{
  const s = item({ key: 's', value: 'abc' })
  eq(draftOf(s, {}), 'abc', '3.1 无草稿 → 库值')
  eq(draftOf(s, { s: 'xyz' }), 'xyz', '3.2 有草稿 → 草稿')
  eq(draftOf(RATE, {}), '', '3.3 限流项无草稿 → 原始值（不是只有次数）')
  // ★这条是双重转换 bug 的根：曾经这里对限流项特判返回「次数」，
  //   而 rateCount 又拿返回值 parse 一次 → 兜底成 10。
  const rate = item({ key: 'login_rate_limit', value: '7/minute' })
  eq(draftOf(rate, {}), '7/minute', '3.4 ★限流项原样返回完整 N/unit（不拆）')

  const b = item({ type: 'bool', value: 'true', effective: true })
  yes(boolDraft(b, {}), '3.5 bool 无草稿取库值 true')
  yes(!boolDraft(b, { [b.key]: 'false' }), '3.6 bool 有草稿取草稿')
  // ★env 覆盖：库里 value=false、环境变量让 effective=true —— 开关显示必须跟 effective，
  //   否则「总开关已生效」时界面还显示关闭，依赖它显隐的白名单行也会跟着错。
  const envOn = item({ type: 'bool', value: 'false', effective: true, source: 'env' })
  yes(boolDraft(envOn, {}), '3.6a ★无草稿时 bool 跟 effective（env 覆盖库值）')
  yes(!boolDraft(envOn, { [envOn.key]: 'false' }), '3.6b ★有草稿时仍以草稿为准')

  eq(intDraft(item({ key: 'i', value: '180' }), {}), 180, '3.7 int 正常')
  eq(intDraft(item({ key: 'i', value: '' }), { i: '' }), undefined, '3.8 ★空串 → undefined（清空框不是 NaN）')
  // '90.' 被 Number() 归一成 90（int 设置没有小数，末尾的点是噪音）
  eq(intDraft(item({ key: 'i', value: '' }), { i: '90.' }), 90, '3.9 "90." 归一成 90（不是 NaN）')
  eq(intDraft(item({ key: 'i', value: '' }), { i: 'abc' }), undefined, '3.10 非法 → undefined')
}

// ---- 4) ★ 限流双控件合成（15）----
{
  const r = item({ key: 'login_rate_limit', value: '10/minute' })
  eq(rateCount(r, {}), '10', '4.1 次数：无草稿取库值')
  eq(rateUnit(r, {}), 'minute', '4.2 单位：无草稿取库值')
  // ★★ 本组存在的理由：草稿是完整 '7/minute'，拆一次就对。
  //   若 draftOf 对限流项只返回次数，这里会拿到 '7' 匹配不上正则 → 兜底 10。
  eq(rateCount(r, { [r.key]: '7/minute' }), '7', '4.3 ★草稿 7/minute → 次数 7（不是兜底的 10）')
  eq(rateUnit(r, { [r.key]: '7/second' }), 'second', '4.4 ★草稿 7/second → 单位 second')

  eq(setRateCount(r, {}, '7'), { [r.key]: '7/minute' }, '4.5 改次数保留原单位')
  eq(setRateCount(r, { [r.key]: '7/minute' }, '3'), { [r.key]: '3/minute' }, '4.6 ★连续改次数保留单位，不回退')
  eq(setRateUnit(r, { [r.key]: '7/minute' }, 'hour'), { [r.key]: '7/hour' }, '4.7 ★改单位保留草稿里的次数（7 不是 10）')
  // 只改单位不丢次数 —— 这是两个控件共享一个草稿键的全部意义
  eq(setRateUnit(r, { [r.key]: '42/minute' }, 'second'), { [r.key]: '42/second' }, '4.8 ★改单位不丢次数')
  // 非法次数照存（保存时才拦），否则用户打错一位就没法继续改
  eq(setRateCount(r, {}, 'abc'), { [r.key]: 'abc/minute' }, '4.9 非法次数照存不弹回')
  eq(setRateCount(r, {}, ''), { [r.key]: '/minute' }, '4.10 清空次数 → 草稿留空位（保存时会被拦）')
  eq(setRateCount(r, {}, '7.9'), { [r.key]: '7/minute' }, '4.11 小数向下取整')

  // 往返：改完次数再改单位，结果必须等于直接设成目标值
  let d: Drafts = {}
  d = setRateCount(r, d, '25')
  d = setRateUnit(r, d, 'second')
  eq(d, { [r.key]: '25/second' }, '4.12 ★往返：改次数→改单位 == 直接设目标值')
}

// ---- 5) planTabSave（9）----
{
  const a = item({ key: 'a', value: '1' })
  const b = item({ key: 'b', value: '2' })
  const plan = planTabSave([a, b], { a: '9' })
  eq(plan, [{ kind: 'submit', item: a, value: '9' }], '5.1 只提交脏项，且带上待发值')
  eq(planTabSave([a], {}), [], '5.2 无脏项 → 空计划（不点保存就不发请求）')

  const empty = planTabSave([a], { a: '' })
  eq(empty.map((p) => p.kind), ['skip'], '5.3 ★空值被拦（清空 ≠ 删除设置）')
  eq(empty[0].kind === 'skip' && describeSkip(empty[0].item, ''), '标签（不能为空）', '5.4 skip 的提示文案（按草稿值判因）')
  // ★曾经 describeSkip 读的是 item.value（库里旧值），清空一个有值的框
  //   就会被说成「格式不对」——答非所问。
  eq(describeSkip(a, ''), '标签（不能为空）', '5.4b ★原因取自草稿而非库里的旧值')

  const badRate = planTabSave([RATE], { [RATE.key]: 'abc' })
  eq(badRate.map((p) => p.kind), ['skip'], '5.5 ★非法限流被前端拦住（不发注定 4xx 的请求）')
  eq(badRate[0].kind === 'skip' && describeSkip(badRate[0].item, 'abc'), '登录限流（次数需为正整数）', '5.6 限流 skip 文案点名次数')
  eq(planTabSave([RATE], { [RATE.key]: '0/minute' }).map((p) => p.kind), ['skip'], '5.7 次数 0 被拦')
  eq(planTabSave([RATE], { [RATE.key]: '7/minute' }).map((p) => p.kind), ['submit'], '5.8 合法限流照发')
  const mixed = planTabSave([a, RATE], { a: '', [RATE.key]: '7/minute' })
  eq(mixed.map((p) => p.kind), ['skip', 'submit'], '5.9 ★混合：一项非法不影响另一项照发')

  const s3Prefix = item({ key: 'storage_s3_path_prefix', value: 'simmock' })
  const s3Region = item({ key: 'storage_s3_region', value: 'ENAM' })
  const aiProxy = item({ key: 'ai_default_proxy', value: 'http://127.0.0.1:7890' })
  const sqliteDir = item({ key: 'sqlite_data_dir', value: '/var/lib/simmock/sqlite' })
  eq(
    planTabSave([s3Prefix], { storage_s3_path_prefix: '' }),
    [{ kind: 'submit', item: s3Prefix, value: '' }],
    '5.10 storage_s3_path_prefix 允许清空保存',
  )
  eq(
    planTabSave([s3Region], { storage_s3_region: '' }),
    [{ kind: 'submit', item: s3Region, value: '' }],
    '5.11 storage_s3_region 允许清空保存',
  )
  eq(
    planTabSave([aiProxy, sqliteDir], { ai_default_proxy: '', sqlite_data_dir: '' }),
    [
      { kind: 'submit', item: aiProxy, value: '' },
      { kind: 'submit', item: sqliteDir, value: '' },
    ],
    '5.12 ai_default_proxy 和 sqlite_data_dir 允许清空保存',
  )
  const intItem = item({ key: 'asset_quota_mb', type: 'int', value: '200' })
  eq(planTabSave([intItem], { asset_quota_mb: '' }).map((p) => p.kind), ['skip'], '5.13 int 项清空仍被拦截')
  const rateWithVal = item({ key: 'login_rate_limit', type: 'str', label: '登录限流', value: '10/minute' })
  eq(planTabSave([rateWithVal], { [rateWithVal.key]: '' }).map((p) => p.kind), ['skip'], '5.14 login_rate_limit 清空仍被拦截')
}

// ---- 6) 脏数据（4）----
{
  eq(parseRate(null), { count: 10, unit: 'minute' }, '6.1 null → 兜底')
  eq(parseRate('7/day'), { count: 10, unit: 'minute' }, '6.2 未知单位 → 兜底')
  // toCount 的契约是「非法/越界回 undefined」（不是 NaN）——
  // NaN 会在下游参与算术悄悄变成 NaN，undefined 至少能被显式判掉
  eq(toCount('abc'), undefined, '6.3 toCount("abc") → undefined')
  eq(toCount('100001'), undefined, '6.4 toCount 超上限 → undefined')
}

console.log(fails ? `\n${pass} 条断言：${pass} 通过, ${fails} 失败` : `\n${pass} 条断言全部通过`)
process.exit(fails ? 1 : 0)
