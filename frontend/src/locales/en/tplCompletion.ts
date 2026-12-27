/**
 * Template editor completion (utils/tplCompletion.ts): namespace descriptions and
 * the variable-source fallback labels.
 *
 * Only `detail`/`documentation` are UI copy; the `v.source === '自动写入'` check in
 * the code compares a backend **data value** and stays untranslated (translating it
 * would make the comparison never match).
 */
export default {
  nsGlobalDetail: 'Built-in global variable set (shared across APIs)',
  nsGlobalDoc:
    'The built-in `global` Data Bank variable set, shared across APIs and protected from deletion, renaming, or slug changes. Variable names must match `^[a-zA-Z_][a-zA-Z0-9_]*$`.',
  nsVarSetDetail: 'Custom variable set (Data Bank)',
  nsVarSetDoc:
    "A named project variable set referenced via `vars.{'<'}set_slug{'>'}.{'<'}var_name{'>'}`. Slugs must match `^[a-z_][a-z0-9_]*$` and cannot collide with reserved namespaces.",

  varSetVarDetail: 'Variable set entry (Data Bank)',
  globalFromWriteback: 'Global variable (written back by an API)',
  globalPlain: 'Global variable',
}
