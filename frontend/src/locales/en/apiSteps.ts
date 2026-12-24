/**
 * API-level pre/post step editor (ApiStepsPane).
 */
export default {
  titlePre: 'Pre-steps',
  titlePost: 'Post-steps',
  hintPre: 'Runs in order; falls back to the template level when empty',
  hintPost: 'Runs after the response, writing variables back by scope',
  helpTipPre: 'Open the manual: pre-steps and the Data Bank',
  helpTipPost: 'Open the manual: post-steps and the Data Bank',
  emptyPre: 'No pre-steps yet',
  emptyPost: 'No post-steps yet',

  manageBank: 'Manage Data Bank',
  pickOp: 'Pick a Data Bank operation',
  typeDbQuery: 'Database query',
  typeHttp: 'HTTP request',
  opOption: '#{id} {name} · {type}',
  opMissingTip: 'Operation #{id} was deleted — pick another',
  opDeleted: 'deleted',
  opRestrictedTip: 'Only project members can view operation details',

  timeoutTip: 'Per-step timeout: how long this step may run on its own (10 s by default)',
  timeoutLabel: 'Timeout',
  seconds: 's',
  testStepTip: 'Test-run this step; the result shows in the preview below',
  continueFailTip:
    'Continue on failure: skip this step (using the fallback variables) instead of failing the whole request with a 500',
  continueFailOn: 'Continue on failure is on — click to turn it off',
  editOpTip:
    'Edit this Data Bank operation (opens the edit dialog only, not the Data Bank drawer)',
  removeStep: 'Remove this step',
  addStep: 'Add step',

  previewTitle: 'Step preview',
  previewHint: 'Click ▷ on a step to test-run it; results show here per step.',
  stepNo: 'Step {n}',
  ok: 'Passed',
  fail: 'Failed',
  truncated: 'The response body is too long; the preview shows the first 200KB only',
}
