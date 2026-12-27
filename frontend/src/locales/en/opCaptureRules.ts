/**
 * Bank operation capture-rule validation (utils/opCaptureRules.ts).
 */
export default {
  guideSet: 'Use the bare name `{name}` and pick target set `{set}`',
  guideReserved: 'Use the bare name `{name}` and choose a valid non-reserved variable set',
  varsRef:
    'Variable name {raw} is invalid: `vars.{ns}.` is how a template references a variable, not the name itself. {guide}',
  varsRefBare:
    'Variable name {raw} is invalid: `vars.{ns}.` is how a template references a variable, not the name itself. Use a valid bare name (start with a letter; letters, digits and underscores only)',
  invalidSetSlug:
    'Target variable set slug `{slug}` is invalid: must match ^[a-z_][a-z0-9_]*$ and not use a reserved namespace',
  globalRef:
    'Variable name {raw} is invalid: {prefix} must be followed by a bare name (start with a letter; letters, digits and underscores only)',
  plain: 'Variable name {raw} is invalid: start with a letter; letters, digits and underscores only',
  textNotJson:
    'This body is not JSON, so the path cannot be backfilled automatically; write the JSONPath and regex by hand in the variable row',
}
