/**
 * Global variables page: query bar, batch action bar, variables table,
 * the selected-rows dialog and the create/edit dialog.
 */
export default {
  // ---- Page head / query bar ----
  pageTitle: 'Global variables',
  fieldVarName: 'Variable',
  searchVarPH: 'Search variable name',
  fieldSource: 'Source',
  sourceAll: 'All',
  reset: 'Reset',

  // ---- Action bar ----
  countTotal: '{n} in total',
  selectedCount: 'Selected {n} rows',
  clear: 'Clear',
  deleteSelected: 'Delete selected',
  newVar: 'New variable',

  // ---- Table ----
  colVarName: 'Variable',
  colValue: 'Value',
  colSource: 'Source',
  colUpdatedAt: 'Updated',
  colActions: 'Actions',
  cellClickExpand: 'Click to view enlarged',
  readonly: 'Read-only',

  // ---- Selected dialog ----
  selectedTitle: 'Selected variables',
  emptySelected: 'Nothing selected yet',
  remove: 'Remove',
  close: 'Close',

  // ---- Edit dialog ----
  dlgEdit: 'Edit variable',
  dlgNew: 'New variable',
  namePH: 'Start with a letter; letters, digits and underscores only',
  colNotes: 'Notes',
  readonlySuffix: ' (read-only)',

  // ---- Script messages ----
  expandTitle: 'Variable value: {name}',
  expandNotesTitle: 'Notes: {name}',
  nameRequired: 'Enter a variable name',
  secretLabel: 'Secret variable',
  secretKeepPlaceholder: 'Leave blank to keep existing secret; check “Clear secret” below to wipe it',
  clearSecretLabel: 'Clear existing secret',
  saved: 'Variable saved',
  deleteConfirm: 'Delete variable “{name}”? Template references will no longer resolve.',
  deleteConfirmTitle: 'Confirm Delete',
  deleted: 'Deleted',
  batchConfirm: 'Delete the selected {n} variables? Template references to them will no longer resolve.',
  batchConfirmTitle: 'Confirm Batch Delete',
  batchDeleted: '{n} variables deleted',
  batchNoneDeleted: 'Nothing was deleted: {list}',
  batchPartial: 'Deleted {del}, {fail} failed: {list}',

  // ---- Postman-style batch create dialog ----
  batchDlgTitle: 'New / Batch add variables',
  batchDlgIfaceTitle: 'New / Batch add variable set entries',
  batchModeTable: 'Table',
  batchModeBulk: 'Bulk Edit',
  batchClearEmpty: 'Clear empty',
  batchRowCount: '{n} ready',
  batchValueCol: "Value (supports {'${}'} autocomplete)",
  batchAddGhostPH: '+ Add variable',
  batchBulkPlaceholder: "One KEY=VALUE per line, optional {'# note'}; e.g.:\nhost=https://api.example.com\ntrace_id={'${faker.uuid()}'} # Trace ID",
  batchBulkHint: "Paste .env / KEY=VALUE lines and switch back to Table to parse and validate; supports {'${}'} autocomplete.",
  batchExpandValue: 'Expand value editor',
  batchRemoveRow: 'Remove row',
  batchErrorSummary: 'Fix {n} issue(s) before saving:',
  batchRowLabel: 'Row {row}',
  batchNameInvalid: 'Start with a letter or underscore; letters, digits and underscores only',
  batchNameDuplicate: 'Duplicate variable name “{name}” in this batch',
  batchValueTooLarge: 'Value exceeds 65,535 UTF-8 bytes ({bytes} bytes)',
  batchEmptySubmit: 'Enter at least one variable name',
  batchLimitExceeded: 'At most 100 variables can be added at once',
  batchApiRequired: 'Select an interface first',
  batchSaved: 'Added {n} variable(s)',
  batchSaveBtn: 'Save all ({n})',
}
