/**
 * Shared contract helpers for artifact revision & version-bound approval.
 * Keeps single-draft tasks honest (never fabricating duplicate V1/V2 entries)
 * and preserves explicit versionId/verdict/note/annotations through every bridge hop.
 */

export function buildTaskReviewVersions(task, snapshot = {}) {
  const explicit = Array.isArray(task?.versions) && task.versions.length
    ? task.versions
    : Array.isArray(snapshot?.versions) && snapshot.versions.length
      ? snapshot.versions
      : null;
  if (explicit) {
    return explicit.map((v, idx) => ({
      ...v,
      id: v?.id || `V${idx + 1}`,
      versionLabel: v?.versionLabel || `V${idx + 1}`,
    }));
  }

  const artPath =
    task?.artifact_path ||
    snapshot?.artifact_path ||
    task?.title ||
    'deliverable.md';
  const mimeType = task?.mime_type || 'text/markdown';

  const parentId = task?.parent_version_id || snapshot?.parent_version_id || null;
  const latestId = task?.latest_artifact_version_id || snapshot?.latest_artifact_version_id || null;

  const v1Content =
    snapshot?.parent_content ??
    snapshot?.v1_content ??
    task?.initial_output ??
    snapshot?.summary ??
    '';
  const rawV2Content =
    snapshot?.current_content ??
    snapshot?.v2_content ??
    task?.latest_output ??
    snapshot?.verification_output ??
    null;

  const v1Image = task?.imageUrl || null;
  const v2Image = task?.latestImageUrl || null;

  const firstId = parentId || latestId || 'V1';
  const hasDistinctId = Boolean(parentId && latestId && parentId !== latestId);
  const hasDistinctText =
    rawV2Content !== null &&
    rawV2Content !== undefined &&
    String(rawV2Content) !== '' &&
    String(rawV2Content) !== String(v1Content);
  const hasDistinctImage = Boolean(v2Image && v2Image !== v1Image);
  const hasDistinctV2 = hasDistinctId || hasDistinctText || hasDistinctImage;

  const versions = [
    {
      id: firstId,
      versionLabel: 'V1',
      path: artPath,
      mimeType,
      textContent: String(v1Content || ''),
      imageUrl: v1Image,
      createdAt: task?.created_at || new Date().toISOString(),
      parentVersionId: null,
    },
  ];

  if (hasDistinctV2) {
    versions.push({
      id: latestId && latestId !== firstId ? latestId : 'V2',
      versionLabel: 'V2',
      path: artPath,
      mimeType,
      textContent:
        rawV2Content !== null && rawV2Content !== undefined
          ? String(rawV2Content)
          : String(v1Content || ''),
      imageUrl: v2Image || v1Image,
      createdAt: task?.updated_at || new Date().toISOString(),
      parentVersionId: firstId,
    });
  }

  return versions;
}

export function buildOnlineOperationPayload(payload, defaults = {}) {
  const kind =
    payload?.operationKind ||
    payload?.kind ||
    payload?.operationType ||
    defaults.operationKind ||
    'continue_task';
  const annotations = Array.isArray(payload?.annotations) && payload.annotations.length
    ? payload.annotations
    : null;
  return {
    origin: payload?.origin ?? defaults.origin ?? '',
    operationKind: kind,
    projectId: payload?.projectId ?? defaults.projectId ?? '',
    taskId: payload?.taskId ?? null,
    prompt: payload?.prompt ?? payload?.instruction ?? null,
    parentVersionId: payload?.parentVersionId ?? null,
    requestId: payload?.requestId ?? defaults.requestId ?? null,
    verdict: payload?.verdict ?? null,
    versionId: payload?.versionId ?? null,
    note: payload?.note ?? null,
    artifactPath: payload?.artifactPath ?? null,
    annotations,
  };
}
