// Pure frontend controller & helpers for Unsorted private file intake (`WP-U1-B3`).
// Zero direct FS/network side effects; delegates exclusively via injected kernelBridge.

export function formatByteSize(bytes) {
  const n = Number(bytes || 0);
  if (!Number.isFinite(n) || n <= 0) return '0 B';
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  if (n < 1024 * 1024 * 1024) return `${(n / (1024 * 1024)).toFixed(1)} MB`;
  return `${(n / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

export function applyCandidateOverrides(candidates, overrides = {}) {
  const preliminary = (candidates || []).map(item => {
    if (!item || !item.ok || !item.intake_item_id) return item;
    const ov = overrides[item.intake_item_id] || {};

    const rawProjectId =
      ov.project_id !== undefined ? ov.project_id : (item.project_id ?? null);
    const cleanProjectId =
      rawProjectId && String(rawProjectId).trim() ? String(rawProjectId).trim() : null;
    const origProjectId =
      item.project_id && String(item.project_id).trim() ? String(item.project_id).trim() : null;
    const projectChanged = cleanProjectId !== origProjectId;
    const effectiveProjectState =
      cleanProjectId == null
        ? 'unassigned'
        : projectChanged
          ? 'manual'
          : item.project_state === 'conflict' || item.project_state === 'unassigned'
            ? 'manual'
            : item.project_state;

    const sensitivity = ov.sensitivity ?? item.sensitivity ?? 'local_standard';
    const category = ov.category ?? item.category ?? 'other';
    const versionLabel =
      ov.version_label !== undefined
        ? ov.version_label && String(ov.version_label).trim()
          ? String(ov.version_label).trim()
          : null
        : (item.version_label ?? null);
    const targetSubpath =
      ov.target_subpath !== undefined
        ? ov.target_subpath && String(ov.target_subpath).trim()
          ? String(ov.target_subpath).trim()
          : null
        : (item.target_subpath ?? null);
    const targetFileName =
      ov.target_file_name !== undefined
        ? ov.target_file_name && String(ov.target_file_name).trim()
          ? String(ov.target_file_name).trim()
          : item.file_name ?? null
        : (item.target_file_name ?? item.file_name ?? null);
    const useFastMove = Boolean(ov.use_fast_move && item.fast_move_eligible);

    const hasDupMaps =
      Array.isArray(item.exact_duplicate_project_ids) &&
      Array.isArray(item.same_name_conflict_project_ids);
    const hasExactDup = projectChanged
      ? Boolean(
          cleanProjectId &&
            hasDupMaps &&
            item.exact_duplicate_project_ids.includes(cleanProjectId),
        )
      : Boolean(
          (Array.isArray(item.exact_duplicate_version_ids) &&
            item.exact_duplicate_version_ids.length > 0) ||
            (cleanProjectId &&
              Array.isArray(item.exact_duplicate_project_ids) &&
              item.exact_duplicate_project_ids.includes(cleanProjectId)),
        );
    const dbSameNameConflict = projectChanged
      ? Boolean(
          cleanProjectId &&
            hasDupMaps &&
            item.same_name_conflict_project_ids.includes(cleanProjectId),
        )
      : Boolean(
          item.same_name_different_content ||
            (cleanProjectId &&
              Array.isArray(item.same_name_conflict_project_ids) &&
              item.same_name_conflict_project_ids.includes(cleanProjectId)),
        );
    const duplicateCheckStale = Boolean(cleanProjectId && projectChanged && !hasDupMaps);

    return {
      ...item,
      project_id: cleanProjectId,
      project_state: effectiveProjectState,
      category,
      sensitivity,
      version_label: versionLabel,
      target_subpath: targetSubpath,
      target_file_name: targetFileName,
      use_fast_move: useFastMove,
      exact_duplicate_version_ids: projectChanged
        ? []
        : Array.isArray(item.exact_duplicate_version_ids)
          ? item.exact_duplicate_version_ids
          : [],
      has_exact_duplicate: hasExactDup,
      same_name_different_content: dbSameNameConflict,
      duplicate_check_stale: duplicateCheckStale,
      batch_duplicate: false,
    };
  });

  const batchShaCounts = new Map();
  const batchTargetNameHashes = new Map();
  const batchCanonicalNameHashes = new Map();
  for (const item of preliminary) {
    if (!item || !item.ok || !item.intake_item_id) continue;
    const sha = item.content_sha256 ? String(item.content_sha256) : '';
    const projKey = item.project_id ? String(item.project_id) : '__unassigned__';
    if (sha) {
      const shaKey = `${projKey}::${sha}`;
      batchShaCounts.set(shaKey, (batchShaCounts.get(shaKey) || 0) + 1);
    }
    const targetName = String(item.target_file_name || item.file_name || '').trim().toLowerCase();
    if (targetName && sha) {
      const tKey = `${projKey}::${targetName}`;
      let set = batchTargetNameHashes.get(tKey);
      if (!set) {
        set = new Set();
        batchTargetNameHashes.set(tKey, set);
      }
      set.add(sha);
    }
    const canonicalName = String(item.file_name || '').trim().toLowerCase();
    if (canonicalName && sha) {
      const cKey = `${projKey}::${canonicalName}`;
      let set = batchCanonicalNameHashes.get(cKey);
      if (!set) {
        set = new Set();
        batchCanonicalNameHashes.set(cKey, set);
      }
      set.add(sha);
    }
  }

  return preliminary.map(item => {
    if (!item || !item.ok || !item.intake_item_id) return item;
    const sha = item.content_sha256 ? String(item.content_sha256) : '';
    const projKey = item.project_id ? String(item.project_id) : '__unassigned__';
    const targetName = String(item.target_file_name || item.file_name || '').trim().toLowerCase();
    const canonicalName = String(item.file_name || '').trim().toLowerCase();
    const batchDup = Boolean(sha && (batchShaCounts.get(`${projKey}::${sha}`) || 0) > 1);
    const batchSameNameDiff = Boolean(
      (targetName && (batchTargetNameHashes.get(`${projKey}::${targetName}`)?.size || 0) > 1) ||
        (canonicalName && (batchCanonicalNameHashes.get(`${projKey}::${canonicalName}`)?.size || 0) > 1),
    );
    if (!batchDup && !batchSameNameDiff) return item;
    return {
      ...item,
      batch_duplicate: item.batch_duplicate || batchDup,
      same_name_different_content: item.same_name_different_content || batchSameNameDiff,
    };
  });
}

export function markCommittedDuplicatesOnRemaining(
  remainingCandidates,
  committedTargets = [],
  outcomes = [],
) {
  const succeededIds = new Set(
    (outcomes || []).filter(o => o?.ok && o?.intake_item_id).map(o => o.intake_item_id),
  );
  const committed = (committedTargets || []).filter(
    t => t && succeededIds.has(t.intake_item_id) && t.project_id,
  );
  if (committed.length === 0) return remainingCandidates || [];

  return (remainingCandidates || []).map(item => {
    if (!item || !item.ok) return item;
    const itemSha = item.content_sha256 ? String(item.content_sha256) : '';
    const itemName = String(item.file_name || '').trim().toLowerCase();
    const origProj = item.project_id ? String(item.project_id).trim() : null;

    let nextExactProjects = Array.isArray(item.exact_duplicate_project_ids)
      ? [...item.exact_duplicate_project_ids]
      : null;
    let nextNameProjects = Array.isArray(item.same_name_conflict_project_ids)
      ? [...item.same_name_conflict_project_ids]
      : null;
    let sameNameNow = Boolean(item.same_name_different_content);
    let exactVersionIds = Array.isArray(item.exact_duplicate_version_ids)
      ? [...item.exact_duplicate_version_ids]
      : [];
    let stale = false;

    for (const target of committed) {
      const targetProj = String(target.project_id).trim();
      const targetSha = target.content_sha256 ? String(target.content_sha256) : '';
      const targetName = String(target.file_name || '').trim().toLowerCase();
      const sameSha = Boolean(itemSha && targetSha && itemSha === targetSha);
      const sameCanonName = Boolean(itemName && targetName && itemName === targetName);

      if (sameSha) {
        if (nextExactProjects) {
          if (!nextExactProjects.includes(targetProj)) nextExactProjects.push(targetProj);
        } else {
          stale = true;
        }
        if (origProj === targetProj) {
          const verId =
            (outcomes || []).find(o => o?.intake_item_id === target.intake_item_id)?.version_id ||
            `committed_${target.intake_item_id}`;
          if (!exactVersionIds.includes(verId)) exactVersionIds.push(verId);
        }
      } else if (sameCanonName) {
        if (nextNameProjects) {
          if (!nextNameProjects.includes(targetProj)) nextNameProjects.push(targetProj);
        } else {
          stale = true;
        }
        if (origProj === targetProj) {
          sameNameNow = true;
        }
      }
    }

    return {
      ...item,
      exact_duplicate_version_ids: exactVersionIds,
      ...(nextExactProjects ? { exact_duplicate_project_ids: nextExactProjects } : {}),
      ...(nextNameProjects ? { same_name_conflict_project_ids: nextNameProjects } : {}),
      same_name_different_content: sameNameNow,
      has_exact_duplicate: Boolean(item.has_exact_duplicate || exactVersionIds.length > 0),
      duplicate_check_stale: Boolean(item.duplicate_check_stale || stale),
    };
  });
}

export function isLowRiskCandidate(item) {
  if (!item || !item.ok) return false;
  if (item.project_state !== 'manual' || !item.project_id) return false;
  if (
    item.sensitivity === 'local_restricted' ||
    item.sensitivity === 'confirmed_table' ||
    item.sensitivity === 'unclassified'
  ) {
    return false;
  }
  if (item.duplicate_check_stale || item.batch_duplicate || item.has_exact_duplicate) {
    return false;
  }
  if (Array.isArray(item.exact_duplicate_version_ids) && item.exact_duplicate_version_ids.length > 0) {
    return false;
  }
  if (item.same_name_different_content) return false;
  return true;
}

export function splitLowRiskBatch(items) {
  const lowRisk = [];
  const attention = [];
  for (const item of items || []) {
    if (!item?.ok) {
      attention.push(item);
    } else if (isLowRiskCandidate(item)) {
      lowRisk.push(item);
    } else {
      attention.push(item);
    }
  }
  return { lowRisk, attention };
}

export function summarizeDiskUsage(usage) {
  const est = Number(usage?.estimated_additional_bytes ?? usage?.estimatedAdditionalBytes ?? 0);
  const stg = Number(usage?.staging_occupied_bytes ?? usage?.stagingOccupiedBytes ?? 0);
  const arch = Number(usage?.verified_archive_bytes ?? usage?.verifiedArchiveBytes ?? 0);
  return {
    estimatedAdditionalBytes: est,
    stagingOccupiedBytes: stg,
    verifiedArchiveBytes: arch,
    estimatedLabel: formatByteSize(est),
    stagingLabel: formatByteSize(stg),
    archiveLabel: formatByteSize(arch),
  };
}

export function buildCommitPayload(candidates, overrides = {}) {
  return applyCandidateOverrides(candidates, overrides)
    .filter(item => item?.ok && item?.intake_item_id)
    .map(item => ({
      intake_item_id: item.intake_item_id,
      source_path: item.source_path,
      file_name: item.file_name,
      project_id: item.project_id && String(item.project_id).trim() ? String(item.project_id).trim() : null,
      category: item.category ?? 'other',
      sensitivity: item.sensitivity ?? 'local_standard',
      version_label: item.version_label ?? null,
      target_subpath: item.target_subpath ?? null,
      target_file_name: item.target_file_name ?? item.file_name ?? null,
      use_fast_move: Boolean(item.use_fast_move && item.fast_move_eligible),
    }));
}

export function isClientPointInRect(position, rect, devicePixelRatio = 1) {
  if (!position || !rect) return false;
  if (typeof position.x !== 'number' || typeof position.y !== 'number') return false;
  const dpr = Number(devicePixelRatio) > 0 ? Number(devicePixelRatio) : 1;
  const cssX = position.x / dpr;
  const cssY = position.y / dpr;
  return cssX >= rect.left && cssX <= rect.right && cssY >= rect.top && cssY <= rect.bottom;
}

export function createProgressTracker(batchId = '') {
  return {
    batchId: String(batchId || ''),
    maxSeq: null,
    currentActionId: '',
    finishedActionIds: new Set(),
    maxBytesByAction: new Map(),
  };
}

export function shouldAcceptProgressEvent(payload, tracker) {
  if (!payload || !tracker || !tracker.batchId || payload.batch_id !== tracker.batchId) {
    return false;
  }
  const hasSeq = typeof payload.action_seq === 'number' && Number.isFinite(payload.action_seq);
  if (hasSeq) {
    if (tracker.maxSeq !== null && payload.action_seq < tracker.maxSeq) {
      return false;
    }
    if (
      tracker.maxSeq === payload.action_seq &&
      tracker.currentActionId &&
      payload.action_id &&
      payload.action_id !== tracker.currentActionId
    ) {
      return false;
    }
  } else {
    if (payload.action_id && tracker.finishedActionIds.has(payload.action_id)) {
      return false;
    }
    if (
      tracker.currentActionId &&
      payload.action_id &&
      payload.action_id !== tracker.currentActionId
    ) {
      tracker.finishedActionIds.add(tracker.currentActionId);
    }
  }

  const actionKey = payload.action_id || (hasSeq ? `seq_${payload.action_seq}` : '__default__');
  if (typeof payload.bytes_copied === 'number' && Number.isFinite(payload.bytes_copied)) {
    const prevBytes = tracker.maxBytesByAction.get(actionKey);
    if (prevBytes !== undefined && payload.bytes_copied < prevBytes) {
      return false;
    }
    tracker.maxBytesByAction.set(actionKey, payload.bytes_copied);
  }

  if (hasSeq) {
    if (tracker.maxSeq !== null && payload.action_seq > tracker.maxSeq && tracker.currentActionId) {
      tracker.finishedActionIds.add(tracker.currentActionId);
    }
    tracker.maxSeq = payload.action_seq;
  }
  if (payload.action_id) {
    tracker.currentActionId = payload.action_id;
  }
  return true;
}

export function createFileIntakeController(bridge) {
  if (!bridge) throw new Error('KERNEL_BRIDGE_REQUIRED');

  return {
    async loadStatus() {
      return bridge.fileIntakeStatus();
    },

    async configure({ archiveRootDir, managedUnsortedDir = null }) {
      return bridge.fileIntakeConfigure({ archiveRootDir, managedUnsortedDir });
    },

    async stagePaths({ paths, presets = [], batchId = null }) {
      const cleanPaths = (paths || []).map(p => String(p || '').trim()).filter(Boolean);
      if (cleanPaths.length === 0) {
        return {
          batch_id: batchId || '',
          items: [],
          estimated_additional_bytes: 0,
          staging_occupied_bytes: 0,
          verified_archive_bytes: 0,
        };
      }
      return bridge.fileIntakeStagePaths({
        batchId,
        paths: cleanPaths,
        projectPresets: presets,
      });
    },

    async commitBatch({ batchId, candidates, overrides = {} }) {
      const items = buildCommitPayload(candidates, overrides);
      if (!batchId || items.length === 0) {
        return {
          batch_id: batchId || '',
          outcomes: [],
          staging_occupied_bytes: 0,
          verified_archive_bytes: 0,
          usage_error: null,
        };
      }
      return bridge.fileIntakeCommitBatch({ batchId, items });
    },

    async cancelBatch(batchId) {
      if (!batchId) return false;
      return bridge.fileIntakeCancel(batchId);
    },

    async search({ query, authorizedProjects, limit = 50 }) {
      const q = String(query || '').trim();
      const projects = (authorizedProjects || []).map(p => String(p || '').trim()).filter(Boolean);
      if (!q || projects.length === 0) {
        return { hits: [], total_count: 0 };
      }
      return bridge.fileIntakeSearch({ query: q, authorizedProjects: projects, limit });
    },

    async openReplica(replicaId, authorizedProjects) {
      if (!replicaId) throw new Error('FILE_INTAKE_NOT_FOUND');
      const projects = (authorizedProjects || []).map(p => String(p || '').trim()).filter(Boolean);
      if (projects.length === 0) {
        throw new Error('FILE_INTAKE_UNAUTHORIZED');
      }
      return bridge.fileIntakeOpenReplica({ replicaId, authorizedProjects: projects });
    },

    async undoArchive({ targetActionId, restoreToAlternatePath = null }) {
      if (!targetActionId) throw new Error('FILE_INTAKE_NOT_FOUND');
      return bridge.fileIntakeUndo({ targetActionId, restoreToAlternatePath });
    },

    async reconcile() {
      return bridge.fileIntakeReconcile();
    },

    async rememberRule({ scope = 'user', keyword, projectId, category, suggestedSubpath = null }) {
      return bridge.fileIntakeRememberRule({
        scope,
        keyword,
        projectId,
        category,
        suggestedSubpath,
      });
    },
  };
}
