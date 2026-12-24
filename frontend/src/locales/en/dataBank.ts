/**
 * Data Bank drawer: operation assets table, test-run result, the two variable scopes
 * (global / interface) and the variable dialog.
 */
export default {
  // ---- Shell ----
  title: 'Data Bank',
  tabOps: 'Operations ({n})',

  // ---- Operations tab ----
  opSearchPH: 'Search name / SQL / URL / notes',
  typeAll: 'All types',
  typeDbQuery: 'Database query',
  typeHttp: 'HTTP request',
  query: 'Search',
  newOp: 'New operation',
  colName: 'Name',
  colType: 'Type',
  colTarget: 'Target',
  colCapture: 'Captured',
  captureItems: '{n} items',
  colNotes: 'Notes',
  colActions: 'Actions',
  colVarName: 'Variable',
  colSource: 'Source',
  colValue: 'Value',
  colRefs: 'References',
  colUpdatedAt: 'Updated',
  colApi: 'API',
  writeTag: 'Write',
  run: 'Test run',
  edit: 'Edit',
  del: 'Delete',
  cellClickExpand: 'Click to view enlarged',

  // ---- Test-run result ----
  runResultTitle: 'Test-run result',
  capturedVars: 'Captured bank variables:',
  noCaptured: '(no new variables, or none matched)',
  captureSkipped: '({n} rules were skipped because the request budget ran out; they count as misses)',
  runOk: 'Succeeded',
  runTruncated: 'The response body is too long; the preview shows the first 200KB only',

  // ---- Variables tab ----
  tabVars: 'Variables',
  tabGlobal: 'Global variables',
  tabInterface: 'Interface variables',
  varSearchPH: 'Search variable name',
  sourceAll: 'All sources',
  newVar: 'New variable',
  countMatch: '{n} matching',
  countTotal: '{n} total',
  manualSource: 'Manual',
  refCount: '{n} uses',
  pickApiPH: 'Pick an interface',
  pickApiHint: 'Pick an interface to see its variables',
  emptyPickApi: 'Pick an interface above first.',
  emptyNoMatch: 'No matching interface variables.',
  emptyNoVars: 'This interface has no variables yet.',

  // ---- Variable dialog ----
  varDlgEdit: 'Edit variable',
  varDlgNew: 'New variable',
  varNameLabel: 'Variable',
  varNamePH: 'Start with a letter; letters, digits and underscores only',
  varValueLabel: 'Value',
  varApiLabel: 'Interface',
  varNotesLabel: 'Notes',
  cancel: 'Cancel',
  save: 'Save',

  // ---- Script messages ----
  expandValueTitle: 'Variable value: {name}',
  expandTitle: '{field}: {name}',
  deleteOpConfirm: 'Delete operation “{name}”? Pre-steps that reference it will break.',
  deleteVarConfirm: 'Delete variable “{name}”? Template references will no longer resolve.',
  deleteConfirmTitle: 'Confirm Delete',
  deleted: 'Deleted',
  ifaceVarNeedsApi: 'Interface variables must belong to an interface',
  varSaved: 'Variable saved',
  handoffOpUnavailable: 'The operation requested by AI cannot be opened (it may have been deleted or you lack permission); this jump was cancelled.',
}
