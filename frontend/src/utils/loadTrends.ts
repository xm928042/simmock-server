/**
 * Pure helper utilities for Iteration 4A3 team console (trends, masking, env summary).
 * Zero Vue / DOM imports so Node unit tests can import directly.
 */

export interface EnvScopeLike {
  scope: string
}

export interface EnvScopeSummary {
  total: number
  local: number
  server: number
}

export interface TrendChartPoint {
  x: number
  y: number
  value: number
}

/**
 * Computes SVG `(x, y)` coordinates for a numeric series, guarding against
 * empty arrays, single points, constant series, non-finite inputs, and huge-span overflow.
 */
export function buildTrendChartPoints(
  values: readonly number[],
  width: number,
  height: number,
  pad = 8,
): TrendChartPoint[] {
  if (!Array.isArray(values) || values.length === 0) return []
  if (!Number.isFinite(width) || !Number.isFinite(height) || width <= 0 || height <= 0) {
    return []
  }

  const safePad = Number.isFinite(pad) && pad >= 0 ? Math.min(pad, width / 2, height / 2) : 0
  const innerW = Math.max(0, width - safePad * 2)
  const innerH = Math.max(0, height - safePad * 2)

  const clean = values.map((v) => (Number.isFinite(v) ? v : 0))
  if (clean.length === 1) {
    const x = Number((safePad + innerW / 2).toFixed(2))
    const y = Number((safePad + innerH / 2).toFixed(2))
    return [{ x, y, value: clean[0] }]
  }

  let min = clean[0]
  let max = clean[0]
  for (const v of clean) {
    if (v < min) min = v
    if (v > max) max = v
  }
  const span = max - min
  const useScaled = !Number.isFinite(span)
  const halfMin = min / 2
  const halfSpan = max / 2 - halfMin
  const denom = clean.length - 1

  return clean.map((v, idx) => {
    const x = safePad + (idx / denom) * innerW
    let ratio = 0.5
    if (useScaled) {
      ratio = halfSpan === 0 ? 0.5 : (v / 2 - halfMin) / halfSpan
    } else if (span !== 0) {
      ratio = (v - min) / span
    }
    const clampedRatio = Number.isFinite(ratio) ? Math.min(1, Math.max(0, ratio)) : 0.5
    const y = safePad + innerH - clampedRatio * innerH
    return {
      x: Number(x.toFixed(2)),
      y: Number(y.toFixed(2)),
      value: v,
    }
  })
}

/**
 * Maps a numeric series into SVG `<polyline>` `"x,y x,y ..."` coordinates.
 * Safely handles empty arrays, single points, constant values, huge spans, and non-finite inputs.
 */
export function buildTrendPolylinePoints(
  values: readonly number[],
  width: number,
  height: number,
  pad = 8,
): string {
  return buildTrendChartPoints(values, width, height, pad)
    .map((pt) => `${pt.x},${pt.y}`)
    .join(' ')
}

/** Formats a ratio in `[0, 1]` as a percentage string (e.g. `0.955` -> `95.5%`). */
export function formatPercent(ratio: number): string {
  if (!Number.isFinite(ratio)) return '0.0%'
  return `${(ratio * 100).toFixed(1)}%`
}

/** Formats millisecond latency values cleanly (`ms` or `s`). */
export function formatLatencyMs(ms: number): string {
  if (!Number.isFinite(ms) || ms < 0) return '—'
  if (ms >= 1000) return `${(ms / 1000).toFixed(2)} s`
  if (ms > 0 && ms < 10) return `${ms.toFixed(2)} ms`
  return `${ms.toFixed(1)} ms`
}

/**
 * Masks secret environment variables so plaintext is never rendered in UI tables or inputs.
 */
export function maskSecretVariableValue(isSecret: boolean, defaultValue: unknown): string {
  if (isSecret) return '••••••••'
  if (defaultValue === null || defaultValue === undefined) return ''
  return String(defaultValue)
}

/** Summarizes environment counts grouped by `local` vs `server` dual-track scope. */
export function computeEnvScopeSummary(envs: readonly EnvScopeLike[]): EnvScopeSummary {
  let local = 0
  let server = 0
  for (const env of envs) {
    if (env.scope === 'local') local += 1
    else if (env.scope === 'server') server += 1
  }
  return {
    total: envs.length,
    local,
    server,
  }
}
