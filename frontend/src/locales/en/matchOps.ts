/**
 * Match operators (utils/matchOps.ts).
 */
export default {
  opEqualTo: 'Equals',
  opNotEqual: 'Does not equal',
  opContains: 'Contains',
  opNotContains: 'Does not contain',
  opMatches: 'Regex',
  opExists: 'Exists',
  opAbsent: 'Does not exist',
  unknownOp: '{op} (unknown)',
  regexPlaceholder: 'Enter a regular expression, e.g. ^\\d+$',
  valuePlaceholder: "Value (supports {'${env.*}'} / {'${'}vars.{'<'}set_slug{'>'}.*{'}'})",
}
