import test from 'node:test';
import assert from 'node:assert/strict';
import {previewErrorKey, formatPreviewErrorCode} from '../src/preview-error.mjs';
test('missing file and ambiguous context are not reported as node offline',()=>{
 assert.equal(previewErrorKey('DSH_FILE_NOT_FOUND'),'filePreviewNotFound');
 assert.equal(previewErrorKey('DSH_FILE_CONTEXT_AMBIGUOUS'),'filePreviewContextAmbiguous');
 assert.equal(previewErrorKey('DSH_FILE_TIMEOUT'),'filePreviewTimeout');
 assert.equal(previewErrorKey('DSH_FILE_TYPE_UNSUPPORTED'),'filePreviewUnsupportedType');
 assert.equal(previewErrorKey('DSH_FILE_TOO_LARGE'),'filePreviewTooLarge');
 assert.equal(previewErrorKey('DSH_FILE_OUTSIDE_WORKSPACE'),'filePreviewOutsideWorkspace');
 assert.equal(previewErrorKey('DSH_FILE_NOT_REFERENCED'),'filePreviewNotReferenced');
 assert.equal(previewErrorKey('DSH_FILE_PATH_REJECTED'),'filePreviewPathRejected');
 assert.equal(previewErrorKey('DSH_SESSION_NOT_FOUND'),'filePreviewSessionNotFound');
 assert.equal(previewErrorKey('DSH_UNAVAILABLE'),'filePreviewFailed');
 assert.equal(formatPreviewErrorCode('DSH_FILE_TYPE_UNSUPPORTED'),'FILE_TYPE_UNSUPPORTED');
 assert.equal(formatPreviewErrorCode('HARNESS_UNAVAILABLE'),'HARNESS_UNAVAILABLE');
});
