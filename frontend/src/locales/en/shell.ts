/**
 * App shell: rail navigation, current project card, mock endpoint, user menu.
 */
export default {
  brand: 'SimMock',
  nav: {
    groupEntry: 'Entry',
    groupCurrent: 'Current project',
    groupGlobal: 'Global',
    projects: 'Projects',
    workbench: 'Workbench',
    vars: 'Global Variables',
    assets: 'Assets',
    logs: 'Call Logs',
    stats: 'Call Stats',
    settings: 'Project Settings',
    audit: 'Audit Log',
    users: 'User Management',
    system: 'System Settings',
    manual: 'User Manual',
  },
  project: {
    loading: 'Loading…',
    cardTip: '{name} — open workbench',
    public: 'Public',
    private: 'Private',
  },
  endpoint: {
    copyTip: 'Copy mock endpoint: {url}',
  },
  search: {
    placeholder: 'Search projects / APIs / templates…',
    empty: 'No matches',
    groupProjects: 'Projects',
    groupApis: 'APIs',
    groupExamples: 'Templates',
    groupLogs: 'Call Logs',
    // `|` 是复数分隔符，选档由 `{n}` 驱动（实测 {n:1} → item）。与 `common.items`
    // 同构；只有一条结果时说 "1 items" 是英文界面最显眼的破绽。
    ariaResults: 'Search results: {n} item | Search results: {n} items',
    templateFallback: 'Template #{id}',
  },
  rail: {
    hoverOn: 'Hover to expand: on (click to turn off)',
    hoverOff: 'Hover to expand: off (click to turn on)',
    hoverToggleAria: 'Toggle hover expand',
    hoverStateOn: 'on',
    hoverStateOff: 'off',
    hoverRow: 'Hover: {state}',
  },
  user: {
    fallback: 'User',
    admin: 'Admin',
    member: 'Member',
    changePassword: 'Change Password',
    center: 'Personal center',
    users: 'User Management',
    system: 'System Settings',
    logout: 'Sign Out',
  },
  password: {
    forcedTitle: 'Change your password on first sign-in',
    title: 'Change Password',
    old: 'Current password',
    new: 'New password',
    confirm: 'Confirm new password',
    oldRequired: 'Enter your current password',
    newRequired: 'Enter a new password',
    confirmRequired: 'Enter the new password again',
    mismatch: 'Passwords do not match',
    updated: 'Password updated — use the new one next time you sign in',
  },
}
