/**
 * Monaco template completion: context variables and directive docs
 * (utils/tplCompletionProvider.ts).
 *
 * The braces in `directiveSwitch` are escaped as `{'{'}` / `{'}'}` — a bare
 * `{ ... }` is parsed as a vue-i18n placeholder and throws on compile.
 */
export default {
  ctxRequest: 'Request object (method/path/headers/query/body/...)',
  ctxPath: 'Path parameters dict',
  ctxFaker: 'faker namespace (faker.name(), ...)',

  propMethod: 'HTTP method',
  propPath: 'Request path (without the query string)',
  propHeaders: 'Request headers dict (keys are case-sensitive)',
  propQuery: 'Query parameters dict',
  propPathParams: 'Path parameters dict',
  propBody: 'Request body (parsed JSON object, raw text for non-JSON, null if empty)',
  propRawBody: 'Raw body string',
  propForm: 'Form fields dict (application/x-www-form-urlencoded)',
  propClientIp: 'Client IP string',

  directiveIf:
    "**JSON mode only**: XML/HTML/text do not interpret this directive; use ${'{'}condition ? A : B{'}'} for conditionals. Conditional branch: when the expression is true take $then, otherwise $else; without $else the node is removed.",
  directiveThen: '**JSON mode only.** Node used when $if is true.',
  directiveElse: '**JSON mode only.** Node used when $if is false. Optional.',
  directiveSet: '**JSON mode only**: XML/HTML/text do not interpret this directive. Declares local variables; other keys in the same object can reference these names.',
  directiveSwitch:
    "**JSON mode only**: XML/HTML/text do not interpret this directive; use ${'{'}condition ? A : B{'}'} for conditionals. Multi-branch selection: the value is an **array**; the first branch whose $if is true wins, with an optional {'{'} \"$else\": ... {'}'} at the end as a fallback.",
  directiveRaw: '**JSON mode only**: XML/HTML/text do not interpret this directive. Emit as-is, skipping template rendering. Often used to pass a whole JSON document through.',

  directiveHeader: '**{key}** — Mock API Platform directive',
  examplePrefix: 'Example: `',
}
