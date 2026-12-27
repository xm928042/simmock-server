/**
 * Monaco hover / diagnostic copy for the variable input
 * (components/workbench/VarInput.vue).
 *
 * The `}` inside a message must be written `{'}'}` — a bare closing brace makes
 * vue-i18n throw "Unexpected closing brace" (caught by locales-parity #7).
 * In `**${expr}**` the `$` is literal and `{expr}` is the placeholder.
 */
export default {
  fnHeader: '**{name}** — function',
  examplePrefix: 'Example: `',

  globalWithSource: '**${expr}** — global variable (source: {source})',
  globalNoSource:
    '**${expr}** — global variable (defined manually or not captured yet; resolves to undefined)',
  varSetWithSource: '**${expr}** — variable set `{set}` (source: {source})',
  varSetNoSource:
    '**${expr}** — variable set `{set}` (resolves to undefined if not captured yet)',
  envVarDoc: '**${expr}** — environment variable (`env.*`)',
  ctxVar: '**{name}** — context variable ({kind})',
  unknownVar: '**${expr}** — unknown variable (unknown); not rendered, output as written',

  previewLine: 'Live preview (300 ms debounce): {text}',
  previewType: 'Type {type}: {value}',
  requestFailed: 'Request failed: {msg}',
  unknownError: 'Unknown error',
  copyPreview: 'Copy preview value',

  unclosedHover: '**Unclosed variable** — missing `{\'}\'}`, fix it before rendering',
  unclosedMarker: 'Unclosed variable: missing `{\'}\'}`',
  insertVarTrigger: "Insert variable or function ({'${...}'})",
  ctxVars: "Variable set namespace (vars.{'<'}set_slug{'>'}.*)",
  badgeGlobal: 'Global',
  badgeVarSet: 'Set',
  badgeContext: 'Ctx',
  badgeFaker: 'Faker',
  badgeFunction: 'Fn',
  badgePreset: 'Preset',
  aliasCorrected: 'Auto-corrected to canonical namespace',
  secretMasked: 'Secret variable (masked)',
  kbdHint: '↑↓ Navigate · Enter/Tab Insert · Esc Close',
  detailToggle: 'Details',
  detailToggleTip: 'View or pin full details',
  detailReturns: 'Returns',
  detailExample: 'Example',
  fakerLocaleZh: 'Simplified Chinese faker (zh_CN)',
  fakerLocaleZhTw: 'Traditional Chinese faker (zh_TW)',
  fakerLocaleEn: 'English faker (en)',
  fakerLocaleEnUs: 'US English faker (en_US)',
  fakerLocaleEnGb: 'UK English faker (en_GB)',
  fakerLocaleJa: 'Japanese faker (ja_JP)',
  fakerLocaleKo: 'Korean faker (ko_KR)',
  fakerLocaleDe: 'German faker (de_DE)',
  fakerLocaleFr: 'French faker (fr_FR)',
  fakerLocaleEs: 'Spanish faker (es_ES)',
  fakerLocalePt: 'Portuguese faker (pt_BR)',
  fakerLocaleRu: 'Russian faker (ru_RU)',
}
