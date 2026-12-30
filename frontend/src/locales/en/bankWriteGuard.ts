/**
 * Write-gate copy for bank operations (utils/bankWriteGuard.ts).
 */
export default {
  unknownTable: 'unknown table',
  jsonParseFailed: 'Could not parse the JSON: {msg}',
  ctxMustBeObject:
    "The request context must be a JSON object, e.g. {'{'} \"query\": {'{'} \"id\": 1{'}'}{'}'}",

  ctxPrompt:
    'The SQL contains :request.* bind placeholders. A test run has no real request, so paste a request context (JSON); the shape is below — edit it to your real inputs; leave it empty to provide no context:\n{sample}',
  ctxPromptTitle: 'Request context',
  ctxPromptConfirm: 'Use these parameters',
  cancel: 'Cancel',

  // Duplicate keys are detected by the backend (on the raw text, before parsing);
  // the copy lives here. Backticked key names mirror the JSON source, don't plain-text them.
  ctxDuplicateTitle: 'Duplicate keys in the request context',
  ctxDuplicateKeys:
    'The request context contains duplicate keys: {keys}. JSON parsing keeps only the last value, so earlier ones have no effect. Remove the duplicates and try again.',
  ctxDuplicateKey: '`{key}`',
  ctxDuplicateKeyAt: '`{key}` (line {line})',
  ctxDuplicateMore: ', plus {n} more duplicate key(s)',
  ctxDuplicateSep: ', ',

  countUnavailable: 'Unknown (this statement does not support a row-count preview, e.g. INSERT)',
  rowsAfterExec: 'affected rows will be returned after execution',
  countRows: '{count} row(s)',
  countByParam: ' (previewed with your parameters)',

  confirmText: 'This operation writes to table {table}, affecting about {count}{noWhere}. Run it?',
  confirmNonSqlText: 'Execute write operation: {summary} ({count})?',
  noWhere: ' (no WHERE clause)',
  confirmTitle: 'Confirm Write',
  confirmOk: 'Run it',
}
