export function previewErrorKey(code) {
  return ({
    DSH_FILE_NOT_FOUND: 'filePreviewNotFound',
    DSH_FILE_CONTEXT_AMBIGUOUS: 'filePreviewContextAmbiguous',
    DSH_FILE_TIMEOUT: 'filePreviewTimeout',
    DSH_FILE_UNAVAILABLE: 'filePreviewReadFailed',
    DSH_FILE_TYPE_UNSUPPORTED: 'filePreviewUnsupportedType',
    DSH_FILE_TOO_LARGE: 'filePreviewTooLarge',
    DSH_FILE_OUTSIDE_WORKSPACE: 'filePreviewOutsideWorkspace',
    DSH_FILE_NOT_REFERENCED: 'filePreviewNotReferenced',
    DSH_FILE_PATH_REJECTED: 'filePreviewPathRejected',
    DSH_SESSION_NOT_FOUND: 'filePreviewSessionNotFound',
  })[code] || 'filePreviewFailed';
}

export function formatPreviewErrorCode(code) {
  return String(code || '').replace(/^DSH_/, '');
}
