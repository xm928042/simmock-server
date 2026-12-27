/**
 * Monaco template completion: context variables and directive docs
 * (utils/tplCompletionProvider.ts).
 *
 * The braces in `directiveSwitch` are escaped as `{'{'}` / `{'}'}` — a bare
 * `{ ... }` is parsed as a vue-i18n placeholder and throws on compile.
 */
export default {
  ctxEnv: 'Environment variables (env.*)',
  ctxVars: "Variable set namespace (vars.{'<'}set_slug{'>'}.*)",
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
    "**JSON mode only**: XML/HTML/text do not interpret this directive; use ${'{'}A if condition else B{'}'} for conditionals. Conditional branch: when the expression is true take $then, otherwise $else; without $else the node is removed.",
  directiveThen: '**JSON mode only.** Node used when $if is true.',
  directiveElse: '**JSON mode only.** Node used when $if is false. Optional.',
  directiveSet: '**JSON mode only**: XML/HTML/text do not interpret this directive. Declares local variables; other keys in the same object can reference these names.',
  directiveSwitch:
    "**JSON mode only**: XML/HTML/text do not interpret this directive; use ${'{'}A if condition else B{'}'} for conditionals. Multi-branch selection: paired with a `cases` object map ({'{'} \"$switch\": \"expr\", \"cases\": {'{'} \"k\": ... {'}'}, \"$default\": ... {'}'}).",
  directiveDefault: '**JSON mode only.** Fallback branch node paired with $switch when no key in `cases` matches.',
  directiveRaw: '**JSON mode only**: XML/HTML/text do not interpret this directive. Emit as-is, skipping template rendering. Often used to pass a whole JSON document through.',

  directiveHeader: '**{key}** — Mock API Platform directive',
  examplePrefix: 'Example: `',
}
