import { readFileSync } from 'node:fs'
import {
  safePostLoginRedirect,
  validateDesktopRedirectUri,
} from '../src/utils/desktopAuth.ts'

let pass = 0
let fail = 0
function eq(actual: unknown, expected: unknown, label: string) {
  if (JSON.stringify(actual) === JSON.stringify(expected)) {
    pass += 1
    console.log(`PASS ${label}`)
  } else {
    fail += 1
    console.error(`FAIL ${label}: got ${JSON.stringify(actual)}, want ${JSON.stringify(expected)}`)
  }
}

// 1) safePostLoginRedirect
eq(safePostLoginRedirect('/desktop-auth?redirect_uri=http%3A%2F%2F127.0.0.1%3A9000%2Fcallback&state=abc'),
  '/desktop-auth?redirect_uri=http%3A%2F%2F127.0.0.1%3A9000%2Fcallback&state=abc',
  'preserves same-origin path with query params')
eq(safePostLoginRedirect('/projects/demo/workbench'), '/projects/demo/workbench', 'preserves nested relative path')
eq(safePostLoginRedirect(['/projects', '/other']), '/projects', 'rejects array query param')
eq(safePostLoginRedirect('//evil.com'), '/projects', 'rejects protocol-relative URL')
eq(safePostLoginRedirect('https://evil.com/callback'), '/projects', 'rejects external https URL')
eq(safePostLoginRedirect('/\\evil.com'), '/projects', 'rejects backslash path')
eq(safePostLoginRedirect('/ok\r\nSet-Cookie: x=1'), '/projects', 'rejects CRLF injection')
eq(safePostLoginRedirect(''), '/projects', 'falls back on empty string')
eq(safePostLoginRedirect(undefined), '/projects', 'falls back on undefined')

// 2) validateDesktopRedirectUri
eq(validateDesktopRedirectUri('http://127.0.0.1:43123/callback').valid, true, 'accepts IPv4 loopback callback')
eq(validateDesktopRedirectUri('http://[::1]:43123/callback').valid, true, 'accepts IPv6 loopback callback')
eq(validateDesktopRedirectUri('https://127.0.0.1:43123/callback').valid, false, 'rejects https scheme')
eq(validateDesktopRedirectUri('http://127.0.0.1/callback').valid, false, 'rejects missing port')
eq(validateDesktopRedirectUri('http://user@127.0.0.1:43123/callback').valid, false, 'rejects userinfo')
eq(validateDesktopRedirectUri('http://127.0.0.1:43123/callback?x=1').valid, false, 'rejects query string')
eq(validateDesktopRedirectUri('http://127.0.0.1:43123/callback#frag').valid, false, 'rejects fragment')
eq(validateDesktopRedirectUri('http://localhost:43123/callback').valid, false, 'rejects non-IP hostname')

// 3) previewOperation passes http_config (incl. follow_redirects) and DataBankDrawer checks full unsliced set list
const bankApiSrc = readFileSync(new URL('../src/api/bank.ts', import.meta.url), 'utf8')
eq(
  /export function previewOperation[\s\S]*?const httpConfig = opType === 'http_call' \? buildHttpConfig\(payload\) : undefined[\s\S]*?http_config: httpConfig/.test(bankApiSrc),
  true,
  'previewOperation forwards http_config built from payload (incl. follow_redirects)',
)
eq(
  /export async function listAllSetVariables/.test(bankApiSrc),
  true,
  'bank.ts exports unsliced listAllSetVariables helper',
)
const drawerSrc = readFileSync(new URL('../src/components/workbench/DataBankDrawer.vue', import.meta.url), 'utf8')
eq(drawerSrc.includes('listAllSetVariables(props.projectId, targetSetSlug, true)'), true,
  'DataBankDrawer duplicate check uses unsliced listAllSetVariables')
eq(drawerSrc.includes('overwriteSecretConfirm') && drawerSrc.includes('if (hasValueInput) patchPayload.value = varForm.value.value'), true,
  'DataBankDrawer preserves secret ciphertext when value is empty on edit/overwrite')

console.log(`\ndesktop-auth: ${pass} passed, ${fail} failed`)
if (fail > 0) process.exit(1)
