/**
 * Client-side validation for MengDeck Desktop PKCE loopback redirects.
 * Mirrors `backend/src/routers/auth.rs::validate_desktop_redirect_uri`.
 */
export interface DesktopRedirectCheckResult {
  valid: boolean
  reason?: string
}

const LOOPBACK_CALLBACK_RE = /^http:\/\/(127\.0\.0\.1|\[::1\]):(\d+)\/callback$/

export const DESKTOP_TOKEN_TTL_OPTIONS = [30, 90, 180, 365] as const
export const DEFAULT_DESKTOP_TOKEN_TTL_DAYS = 90
export const DEFAULT_DESKTOP_TOKEN_NAME = 'MengDeck Desktop'

export function validateDesktopRedirectUri(raw: string): DesktopRedirectCheckResult {
  if (
    !raw
    || raw.length > 512
    || raw !== raw.trim()
    || /[\x00-\x1f\x7f]/.test(raw)
    || raw.includes('\\')
    || raw.includes('@')
  ) {
    return { valid: false, reason: 'invalid_url' }
  }

  let parsed: URL
  try {
    parsed = new URL(raw)
  } catch {
    return { valid: false, reason: 'invalid_url' }
  }

  if (parsed.protocol !== 'http:') {
    return { valid: false, reason: 'invalid_scheme' }
  }
  if (parsed.username !== '' || parsed.password !== '') {
    return { valid: false, reason: 'userinfo_not_allowed' }
  }
  if (parsed.hostname !== '127.0.0.1' && parsed.hostname !== '[::1]') {
    return { valid: false, reason: 'non_loopback_host' }
  }

  // Check raw string explicitly so default port `:80` (stripped by URL.port) is handled strictly.
  const m = LOOPBACK_CALLBACK_RE.exec(raw)
  if (!m) {
    if (parsed.search || parsed.hash) {
      return { valid: false, reason: 'query_or_fragment_not_allowed' }
    }
    if (parsed.pathname !== '/callback') {
      return { valid: false, reason: 'invalid_path' }
    }
    return { valid: false, reason: 'missing_or_invalid_port' }
  }

  const portNum = Number(m[2])
  if (!Number.isInteger(portNum) || portNum <= 0 || portNum > 65535) {
    return { valid: false, reason: 'missing_or_invalid_port' }
  }
  if (parsed.pathname !== '/callback') {
    return { valid: false, reason: 'invalid_path' }
  }
  if (parsed.search || parsed.hash) {
    return { valid: false, reason: 'query_or_fragment_not_allowed' }
  }

  return { valid: true }
}

export function isValidPkceChallenge(raw: string): boolean {
  return raw.length >= 43 && raw.length <= 128 && /^[A-Za-z0-9\-_]+$/.test(raw)
}

export function isValidDesktopAuthState(raw: string): boolean {
  const trimmed = raw.trim()
  return trimmed.length > 0 && trimmed.length <= 256 && !/[\x00-\x1f\x7f]/.test(trimmed)
}

/**
 * Restricts post-login redirect targets to safe same-origin relative paths.
 * Rejects arrays, external URLs, protocol-relative paths (`//...`), backslashes, and CRLF.
 */
export function safePostLoginRedirect(raw: unknown): string {
  if (typeof raw !== 'string') return '/projects'
  if (
    !raw.startsWith('/')
    || raw.startsWith('//')
    || raw.includes('\\')
    || /[\r\n]/.test(raw)
  ) {
    return '/projects'
  }
  return raw
}
