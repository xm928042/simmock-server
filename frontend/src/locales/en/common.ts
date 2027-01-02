/**
 * Common copy shared across pages.
 *
 * Keep the same key shape as `zh-CN/common.ts` — parity is enforced by
 * `scripts/locales-parity.test.mts`.
 */
export default {
  action: {
    save: 'Save',
    cancel: 'Cancel',
    submit: 'Submit',
    delete: 'Delete',
    edit: 'Edit',
    create: 'Create',
    multiSelect: 'Multi-select',
    exitMultiSelect: 'Exit multi-select',
    selectAll: 'Select all',
    unselectAll: 'Deselect all',
    remove: 'Remove',
    close: 'Close',
    copy: 'Copy',
    refresh: 'Refresh',
    search: 'Search',
    reset: 'Reset',
    format: 'Format',
    expand: 'Edit enlarged',
    retry: 'Retry',
    setDefault: 'Set as default',
    codeThemeToLight: 'Switch to light theme',
    codeThemeToDark: 'Switch to dark theme',
    download: 'Download',
    fullscreen: 'Full screen',
  },
  state: {
    enabled: 'Enabled',
    default: 'Default',
    failed: 'Failed',
    empty: '(empty)',
  },
  all: 'All',
  filter: {
    collapse: 'Collapse filters',
    expand: 'Expand filters',
  },
  list: {
    totalItems: '{n} in total',
  },
  count: {
    items: '{n} item | {n} items',
    total: '{n} total',
  },

  /* Code expand dialog (components/common/CodeExpandDialog.vue). */
  codeExpand: {
    wrapTip: 'Word wrap: on/off (remembered)',
    chars: '{n} character | {n} characters',
  },
  // 英文 "unsaved" 无单复数变化，所以不能写成复数管道 —— 那会让 vue-i18n 把
  // `|` 当分隔符、按 n 选分支，而两分支相同等于空转（且掩盖了"这里不需要管道"）。
  unsavedCount: '{n} unsaved',
  noChanges: 'No changes',
  actions: 'Actions',
  sep: {
    list: ', ',
    semicolon: '; ',
    /* Colon between a label and its value (English needs half-width + space). */
    label: ': ',
  },
  helpAria: 'View help',
  resizeColumnTip: 'Drag to resize the column',
  confirmTitle: 'Confirm',
  field: {
    name: 'Name',
    notes: 'Notes',
  },
  copy: {
    success: 'Mock endpoint copied',
    failed: 'Copy failed — copy manually',
    idCopied: 'Copied ID: {id}',
    clickToCopyId: 'ID: {id} (click to copy full ID)',
    clonedName: '{name} (copy)',
  },
  password: {
    ruleLength: '8–128 characters',
    ruleUpper: 'Uppercase letter',
    ruleLower: 'Lowercase letter',
    ruleDigit: 'Number',
    ruleNoSpace: 'No spaces',
    needLength: 'Password must be 8–128 characters',
    needUpper: 'Password must include an uppercase letter',
    needLower: 'Password must include a lowercase letter',
    needDigit: 'Password must include a number',
    needNoSpace: 'Password must not contain spaces',
    mustBeString: 'Password must be a string',
  },
  mcpConfig: {
    title: 'MCP Client Configuration',
    endpointLabel: 'MCP Endpoint',
    profileLabel: 'Domain Profile',
    profileReadonly: 'Read-only & diagnostics (readonly)',
    profileAssistant: 'Assistant core (assistant-core)',
    profileFull: 'Full server profile (full)',
    clientLabel: 'Client',
    placeholderHint: 'Existing tokens cannot be revealed again; replace {placeholder} manually and never commit real tokens to Git.',
    oneTimeHint: 'This snippet embeds the newly created one-time plaintext token. It will not be shown again after closing this dialog; never commit it to Git.',
    smpHint: 'Project token (smp_) is strictly scoped to its bound project: {project}.',
    smuHint: 'Personal token (smu_) follows your project RBAC permissions across accessible projects.',
    copyBtn: 'Copy Config',
    copied: 'MCP configuration copied',
    disabledTitle: 'Built-in AI Retired — Use Unified MCP',
    disabledDesc: 'This server has disabled the built-in Web AI assistant. Connect a local coding agent (Cursor, Claude Code, Codex, Antigravity) via /mcp for reads, debugging, and transactional writes.',
    openGuideBtn: 'Open MCP Setup',
    liteBanner: 'AI lite mode active: drawer chat and workflow planning are disabled; use offline diagnostic APIs or connect a local agent via /mcp.',
  },
}
