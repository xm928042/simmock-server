/**
 * Asset library (utils/assetLibrary.ts).
 */
export default {
  logGateNoExample:
    'This log has no linked response template (it never matched, or the template was deleted), so it cannot be previewed',
  logGateNoProject:
    'The owning project could not be determined, so the response template cannot be located',

  shaChanged: 'The image has changed (this is the current version)',
  shaUnknownNoDigest: 'Cannot check for changes (this environment cannot compute a fingerprint)',
  shaUnknownNoBaseline: 'Cannot check for changes (this log has no fingerprint to compare against)',
  shaUnknownDirtyBaseline: 'Cannot check for changes (the fingerprint in the log is malformed)',
  shaUnknownShortDigest: 'Cannot check for changes (the current content’s fingerprint is malformed)',
  shaUnknown: 'Cannot check for changes',

  redirectWithUrl:
    'The response was redirected; what is shown below comes from the redirect target: {url}',
  redirectPlain: 'The response was redirected; what is shown below comes from the redirect target',

  fetchFailedNetwork:
    'The request failed: the browser received no response. If the response redirects to an external address, this may be a cross-site policy block, or the target site may be unreachable.',
  fetchFailedOther: 'The request failed: the browser received no response.',

  uploadDone: 'Uploaded {n} file(s)',
  uploadDonePrefix: '{n} succeeded, ',
  uploadFailed: '{fail} upload(s) failed: {list}',
  uploadFailureItem: '{file} ({reason})',
  uploadMore: '; {n} more failed',

  assetBodyHint:
    'The body is not in asset:{\'<\'}resourceID> form, so no resource will be found after saving — use “Pick from library” or “Enter ID manually” on the card',
  assetBodyBadIdHint:
    'The asset ID format is invalid (must be a valid UUID or asset key); the reference will not resolve after saving',

  idInvalid: 'Invalid resource ID (enter a full UUID, prefix, or asset key)',
  kindAll: 'All types',
  kindUpload: 'Local upload',
  kindUrl: 'External link',
}
