// Pure IPC mapping; production injects Tauri invoke, tests may inject a recorder.
// A browser/mock store must never impersonate the native SQLite kernel.
export function createKernelBridge(invoke, isAvailable) {
  function call(command, args) {
    if (!isAvailable()) return Promise.reject(new Error('NATIVE_HOST_REQUIRED'));
    return invoke(command, args);
  }
  return {
    available: isAvailable,
    systemBarAppearance: light => call('app_system_bar_appearance', { light: Boolean(light) }),
    projectLinks: () => call('app_project_links',{}),
    projectLinkSet: args => call('app_project_link_set',args),
    contextTasks: grantId => call('app_context_tasks',{grantId}),
    contextList: () => call('app_context_list',{}),
    contextRead: (grantId,refresh=false) => call(refresh?'app_context_refresh':'app_context_read',{grantId}),
    nativePermission: (connectionId,sessionId,requestId,permissionId,optionId) => call('app_native_permission',{connectionId,sessionId,requestId,permissionId,optionId}),
    nativeTerminalAction: (connectionId,sessionId,payload) => call('app_native_terminal_action',{connectionId,sessionId,...(payload||{})}),
    nativeCancel: (connectionId,sessionId,requestId) => call('app_native_cancel',{connectionId,sessionId,requestId}),
    nativeRelease: (connectionId,sessionId) => call('app_native_cancel',{connectionId,sessionId,requestId:'__bob_release_holder__'}),
    nativeAcknowledgeUnknown: (connectionId,sessionId) => call('app_native_cancel',{connectionId,sessionId,requestId:'__bob_ack_unknown__'}),
    nativeEvents: (connectionId,sessionId,after=0,epoch='') => call('app_native_events',{connectionId,sessionId,after,epoch}),
    dshReceipt: (connectionId,sessionId,text,requestId) => call('app_dsh_receipt',{connectionId,sessionId,text,requestId}),
    dshPreview: (connectionId,sessionId,path,known=null,messageSequence=null) => call('app_dsh_preview',{connectionId,sessionId,path,known,messageSequence}),
    dshToolPolicySet: args => call('app_dsh_tool_policy_set',args),
    dshInventory: (connectionId,refresh=false) => call('app_dsh_inventory',{connectionId,refresh}),
    dshWorkspaceGrant: (connectionId,path) => call('app_dsh_workspace_grant',{connectionId,path}),
    dshList: connectionId => call('app_dsh_list', {connectionId}),
    dshLive: (connectionId,sessionId) => call('app_dsh_live',{connectionId,sessionId}),
    dshCancel: (connectionId,sessionId) => call('app_dsh_cancel',{connectionId,sessionId}),
    dshAnswer: (connectionId,sessionId,callId,answers) => call('app_dsh_answer',{connectionId,sessionId,callId,answers}),
    dshPermissionSet: (connectionId,sessionId,approvalMode) => call('app_dsh_permission_set',{connectionId,sessionId,approvalMode}),
    dshCreate: (connectionId,sessionId,workspace,title) => call('app_dsh_create',{connectionId,sessionId,workspace,title}),
    nativeSetup: args => call('app_native_setup',args),
    pairedSessionSetup: (ownerId,command,args={}) => call('app_paired_session_setup',{ownerId,command,args}),
    dshPage: (connectionId,sessionId,before=null,through=null,after=null) => call('app_dsh_page',{connectionId,sessionId,before,through,after}),
    dshHistory: (connectionId,sessionId) => call('app_dsh_history',{connectionId,sessionId}),
    dshPrompt: (connectionId,sessionId,text,requestId,attachments=null,options=null) => call('app_dsh_prompt',{connectionId,sessionId,text,requestId,...(attachments?.length?{attachments}:{}),...(options?.takeover?{takeover:true}:{}),...(options?.approvalMode?{approvalMode:options.approvalMode}:{}),...(options?.workspace?{workspace:options.workspace}:{}),...(options?.model?{model:options.model}:{}),...(options?.reasoningEffort?{reasoningEffort:options.reasoningEffort}:{})}),
    attachmentUploadChunk: ({ connectionId, uploadId, chunkIndex, totalChunks, totalSize, name, type, dataBase64 }) =>
      call('app_attachment_upload_chunk', { connectionId, uploadId, chunkIndex, totalChunks, totalSize, name, type, dataBase64 }),
    attachmentFinalize: ({ connectionId, uploadId, totalChunks, name, type, expectedSha256 = null }) =>
      call('app_attachment_finalize', { connectionId, uploadId, totalChunks, name, type, ...(expectedSha256 ? { expectedSha256 } : {}) }),
    claudeCapabilities: (connectionId=null) => call('app_claude_capabilities',{connectionId}),
    claudeSessions: (connectionId=null) => call('app_claude_sessions',{connectionId}),
    claudeHistory: (connectionId,sessionId) => call('app_claude_history',{connectionId,sessionId}),
    claudePrompt: ({connectionId,sessionId,text,requestId,parentVersionId=null,detachedHoldMs=null}) => call('app_claude_prompt',{connectionId,sessionId,text,requestId,parentVersionId,detachedHoldMs}),
    claudeCancel: (connectionId,sessionId,requestId) => call('app_claude_cancel',{connectionId,sessionId,requestId}),
    claudeReconcile: (connectionId,sessionId) => call('app_claude_reconcile',{connectionId,sessionId}),
    claudeReview: ({connectionId,sessionId,versionId,verdict,note=null}) => call('app_claude_review',{connectionId,sessionId,versionId,verdict,note}),
    claudeArtifacts: (connectionId,sessionId) => call('app_claude_artifacts',{connectionId,sessionId}),
    claudePreview: (connectionId,sessionId,path,versionId=null) => call('app_claude_preview',{connectionId,sessionId,path,versionId}),
    subagentDispatch: (grant, request) => call('app_subagent_dispatch', { grant, request }),
    subagentExecute: (grant, runId, actions) => call('app_subagent_execute', { grant, runId, actions }),
    subagentCancel: (parentTaskId, runId = null, reason = 'EXPLICIT_CANCEL') =>
      call('app_subagent_cancel', { parentTaskId, runId, reason }),
    subagentReconcile: () => call('app_subagent_reconcile', {}),
    subagentStatus: runId => call('app_subagent_status', { runId }),
    subagentList: parentTaskId => call('app_subagent_list', { parentTaskId }),
    scheduleEdit: payload => call('app_schedule_edit', payload),
    bootstrap: () => call('app_bootstrap'),
    syncHome: () => call('app_home_sync'),
    topologySync: payload => call('app_topology_sync', payload),
    pairingCapabilities: () => call('app_pairing_capabilities'),
    pairingQrCreate: args =>
      args !== undefined ? call('app_pairing_qr_create', args) : call('app_pairing_qr_create'),
    pairingQrPropose: invitationCode => call('app_pairing_qr_propose', { invitationCode }),
    scanPairingCode: () => call('app_scan_pairing_code'),
    scanCode: () => call('app_scan_code'),
    takePhoto: () => call('app_take_photo'),
    recognizeSpeech: (lang = '', prompt = '') =>
      call('app_recognize_speech', { lang: lang ?? '', prompt: prompt ?? '' }),
    nodeDiscover: address => call('app_node_discover', { address }),
    nodeConnect: payload => call('app_node_connect', payload),
    securityLockStatus: () => call('app_security_lock_status'),
    securityLockSet: payload => call('app_security_lock_set', payload),
    securityLockUnlock: (payload = {}) => call('app_security_lock_unlock', payload),
    pairingDeviceCode: () => call('app_pairing_device_code'),
    pairingReset: () => call('app_pairing_reset'),
    pairingRecover: () => call('app_pairing_recover'),
    pairingStatus: () => call('app_pairing_status'),
    pairingHomeInvite: (deviceCode, bindAddress, advertisedHost) =>
      call('app_pairing_home_invite', { deviceCode, bindAddress, advertisedHost }),
    pairingPropose: invitationCode => call('app_pairing_propose', { invitationCode }),
    pairingRevoke: () => call('app_pairing_revoke'),
    pairingHomeConfirm: () => call('app_pairing_home_confirm'),
    pairingFinish: () => call('app_pairing_finish'),
    pairingEnableHome: () => call('app_pairing_enable_home'),
    readiness: () => call('app_readiness'),
    history: sessionId => call('app_history', { sessionId }),
    acceptMessage: request => {
      const payload = {
        requestId: request.request_id,
        messageId: request.message_id,
        sessionId: request.session_id,
        content: request.content,
      };
      if (request.expected_draft_revision !== undefined) {
        payload.expectedDraftRevision = request.expected_draft_revision;
      }
      return call('app_accept', payload);
    },
    prewarm: () => call('app_prewarm'),
    assistantConversation: () => call('app_assistant_conversation'),
    assistantExecute: requestId => call('app_assistant_execute', {requestId}),
    assistantPoll: sessionId => call('app_assistant_poll', {sessionId}),
    catalog: () => call('app_catalog'),
    createProject: (projectId, title) => call('app_project_create', { projectId, title }),
    renameProject: (projectId, title, expectedVersion = null) =>
      call('app_project_rename', { projectId, title, ...(expectedVersion != null ? { expectedVersion } : {}) }),
    archiveProject: (projectId, archived = true, expectedVersion = null) =>
      call('app_project_archive', { projectId, archived, ...(expectedVersion != null ? { expectedVersion } : {}) }),
    deleteProject: (projectId, expectedVersion = null) =>
      call('app_project_delete', { projectId, ...(expectedVersion != null ? { expectedVersion } : {}) }),
    mergeProjects: (sourceProjectId, targetProjectId, expectedSourceVersion = null, expectedTargetVersion = null) =>
      call('app_project_merge', {
        sourceProjectId,
        targetProjectId,
        ...(expectedSourceVersion != null ? { expectedSourceVersion } : {}),
        ...(expectedTargetVersion != null ? { expectedTargetVersion } : {}),
      }),
    archivedProjects: () => call('app_project_archived_list', {}),
    createConversation: (conversationId, projectId, title) =>
      call('app_conversation_create', {
        conversationId,
        projectId: projectId ?? null,
        title: title ?? '',
      }),
    promoteConversation: (conversationIdOrObj, projectId, title) => {
      if (conversationIdOrObj && typeof conversationIdOrObj === 'object') {
        return call('app_conversation_promote', {
          conversationId: conversationIdOrObj.conversationId,
          projectId: conversationIdOrObj.projectId,
          title: conversationIdOrObj.title ?? '',
        });
      }
      return call('app_conversation_promote', {
        conversationId: conversationIdOrObj,
        projectId,
        title: title ?? '',
      });
    },
    deleteConversation: conversationId =>
      call('app_conversation_delete', { conversationId }),
    renameConversation: (conversationId, title) =>
      call('app_conversation_rename', { conversationId, title }),
    moveConversation: (conversationId, projectId) =>
      call('app_conversation_move', { conversationId, projectId: projectId ?? null }),
    remoteSessionTitles: () =>
      call('app_conversation_remote_titles', {}),
    setRemoteSessionTitle: (targetConnectionId, sessionId, title) =>
      call('app_conversation_remote_title_set', {
        targetConnectionId,
        sessionId,
        title: title ?? '',
      }),
    selectConversation: conversationId =>
      call('app_conversation_select', { conversationId }),
    saveViewState: ({
      conversationId,
      draft,
      scrollAnchorMessageId,
      scrollOffset,
      markRead,
    }) =>
      call('app_view_state_save', {
        conversationId,
        draft: draft ?? null,
        scrollAnchorMessageId:
          scrollAnchorMessageId === undefined ? null : scrollAnchorMessageId,
        scrollOffset: scrollOffset ?? null,
        markRead: markRead ?? false,
      }),
    savePreferences: ({ sidebarGroupMode, locale, theme }) =>
      call('app_preferences_save', {
        sidebarGroupMode: sidebarGroupMode ?? null,
        locale: locale ?? null,
        theme: theme ?? null,
      }),
    providerGet: () => call('app_provider_get'),
    providerSave: ({
      providerKind,
      label,
      baseUrl,
      modelId,
      apiKey,
      clearKey,
      enabled,
    }) =>
      call('app_provider_save', {
        providerKind,
        label,
        baseUrl,
        modelId,
        apiKey: apiKey ?? null,
        clearKey: clearKey ?? false,
        enabled: enabled ?? true,
      }),
    providerTest: () => call('app_provider_test'),
    routeGet: sessionId => call('app_route_get', { sessionId }),
    routeSet: (sessionId, route) => call('app_route_set', { sessionId, route }),
    modelHubGet: () => call('app_model_hub_get'),
    modelHubRemoteSnapshot: () => call('app_model_hub_snapshot'),
    quotaCheckpointSync: () => call('app_quota_checkpoint_sync'),
    modelPresetsList: () => call('app_model_presets_list', {}),
    providerKeySet: (providerIdOrObj, apiKey, clearKey) => {
      if (typeof providerIdOrObj === 'object' && providerIdOrObj !== null) {
        return call('app_provider_key_set', {
          providerId: providerIdOrObj.providerId,
          apiKey: providerIdOrObj.apiKey ?? null,
          clearKey: providerIdOrObj.clearKey ?? false,
        });
      }
      return call('app_provider_key_set', {
        providerId: providerIdOrObj,
        apiKey: apiKey ?? null,
        clearKey: clearKey ?? false,
      });
    },
    modelRoleAssign: (roleOrObj, modelEntryId) => {
      if (typeof roleOrObj === 'object' && roleOrObj !== null) {
        const entryId =
          roleOrObj.modelEntryId ||
          `${roleOrObj.providerId}::${roleOrObj.modelId}`;
        return call('app_model_role_assign', {
          role: roleOrObj.role,
          modelEntryId: entryId,
        });
      }
      return call('app_model_role_assign', { role: roleOrObj, modelEntryId });
    },
    providerVariantSet: (providerId, variant) =>
      call('app_provider_variant_set', { providerId, variant }),
    catalogSyncSettingsSet: (enabled, customUrl = '') =>
      call('app_catalog_sync_settings_set', { enabled: Boolean(enabled), customUrl: String(customUrl || '') }),
    customModelSave: ({ name, modelId, baseUrl, apiKey }) =>
      call('app_custom_model_save', {
        name,
        modelId: modelId ?? '',
        baseUrl,
        apiKey: apiKey ?? '',
      }),
    customModelDelete: id => call('app_custom_model_delete', { id }),
    remoteNodeSave: ({ id, label, baseUrl, token, clearToken, selectedProjectId, enabled, deviceId }) =>
      call('app_remote_node_save', {
        id: id ?? null,
        label: label ?? null,
        baseUrl,
        token: token ?? null,
        clearToken: clearToken ?? false,
        selectedProjectId: selectedProjectId ?? null,
        ...(deviceId ? { deviceId } : {}),
        enabled: enabled ?? true,
      }),
    remoteNodeDelete: id => call('app_remote_node_delete', { id }),
    onlineBeginPairing: ({ origin, clientInstanceId, clientName }) =>
      call('app_online_begin_pairing', {
        origin,
        clientInstanceId,
        clientName: clientName ?? null,
      }),
    onlineExchangePairing: ({ origin, pairingId, clientInstanceId, verifier }) =>
      call('app_online_exchange_pairing', {
        origin,
        pairingId,
        clientInstanceId,
        verifier: verifier ?? null,
      }),
    onlineSync: ({ origin, projectId, after }) =>
      call('app_online_sync', {
        origin,
        projectId: projectId ?? null,
        after: after ?? null,
      }),
    onlineSubmitOperation: ({
      origin,
      operationKind,
      projectId,
      taskId,
      prompt,
      parentVersionId,
      requestId,
      verdict,
      versionId,
      note,
      artifactPath,
      annotations,
    }) =>
      call('app_online_submit_operation', {
        origin,
        operationKind,
        projectId,
        taskId: taskId ?? null,
        prompt: prompt ?? null,
        parentVersionId: parentVersionId ?? null,
        requestId: requestId ?? null,
        verdict: verdict ?? null,
        versionId: versionId ?? null,
        note: note ?? null,
        artifactPath: artifactPath ?? null,
        annotations: annotations ?? null,
      }),
    onlineRevoke: ({ origin, localOnly }) =>
      call('app_online_revoke', {
        origin,
        localOnly: localOnly ?? false,
      }),
    registrySave: registry => call('app_registry_save', { registry: registry ?? null }),
    modelVisibilitySet: (providerId, modelId, visible) =>
      call('app_model_visibility_set', { providerId, modelId, visible: Boolean(visible) }),
    modelsDiscover: providerId =>
      call('app_models_discover', { providerId: providerId ?? null }),
    personalSnapshot: () => call('app_personal_snapshot'),
    scheduleCreate: ({
      id,
      projectId,
      taskId,
      title,
      kind,
      startAt,
      dueAtMs,
      timing,
      endAt,
      reminderAt,
      notes,
    }) =>
      call('app_schedule_create', {
        id,
        projectId: projectId ?? null,
        taskId: taskId ?? null,
        title,
        kind: kind ?? 'event',
        startAt: startAt ?? null,
        endAt: endAt ?? dueAtMs ?? null,
        reminderAt: reminderAt ?? null,
        notes: notes ?? '',
        timing: timing ?? {},
      }),
    scheduleStatus: (id, status) => call('app_schedule_status', { id, status }),
    scheduleDelete: id => call('app_schedule_delete', { id }),
    noteUpsert: ({ id, projectId, conversationId, title, bodyMarkdown, body, tags }) =>
      call('app_note_upsert', {
        id,
        projectId: projectId ?? null,
        conversationId: conversationId ?? null,
        title,
        bodyMarkdown: bodyMarkdown ?? body ?? '',
        tags: tags ?? [],
      }),
    noteDelete: id => call('app_note_delete', { id }),
    ticketUpsert: ({ id, title, category, ticketMeta, startAt, endAt, notesSummary }) =>
      call('app_ticket_upsert', {
        id,
        title,
        category: category ?? 'general',
        ticketMeta: ticketMeta ?? {},
        startAt: startAt ?? null,
        endAt: endAt ?? null,
        notesSummary: notesSummary ?? '',
      }),
    captureMediaPut: (mime, base64) => call('app_capture_media_put', { mime, base64 }),
    captureMediaGet: (mediaId, captureId) => call('app_capture_media_get', { mediaId: mediaId || null, captureId: captureId || null }),
    captureVisionTarget: () => call('app_capture_vision_target'),
    captureRecognize: (mediaId, modelRef) => call('app_capture_recognize', { mediaId, modelRef }),
    ticketRecognize: (mediaId, modelRef = null, id = null) =>
      call('app_ticket_recognize', { mediaId, modelRef: modelRef ?? null, id: id ?? null }),
    captureCreate: ({ id, sourceMessageId, messageId, contentRef, content, projectId, newProjectTitle, mediaId }) =>
      call('app_capture_create', {
        id,
        sourceMessageId: sourceMessageId ?? messageId ?? null,
        contentRef: contentRef ?? content ?? '',
        projectId: projectId ?? null,
        newProjectTitle: newProjectTitle ?? null,
        mediaId: mediaId ?? null,
      }),
    inboxList: (status = null) => call('app_inbox_list', { status: status || null }),
    inboxCapture: ({ id, content, mediaId = null }) =>
      call('app_inbox_capture', { id, content: content ?? '', mediaId: mediaId || null }),
    inboxTriageSet: ({
      captureId,
      destination = null,
      batchId = null,
      expectedVersion,
      projectId = null,
      dueAtMs = null,
    }) =>
      call('app_inbox_triage_set', {
        captureId,
        destination: destination || null,
        batchId: batchId || null,
        expectedVersion,
        ...(projectId ? { projectId } : {}),
        ...(dueAtMs != null ? { dueAtMs } : {}),
      }),
    inboxTriageDraft: ({ regenerate = false } = {}) =>
      call('app_inbox_triage_draft', { regenerate: Boolean(regenerate) }),
    inboxTriageClose: ({ batchId, status }) =>
      call('app_inbox_triage_close', { batchId, status }),
    inboxResolutionSet: ({ captureId, resolutionStatus, resolutionNote = null }) =>
      call('app_inbox_resolution_set', {
        captureId,
        resolutionStatus,
        resolutionNote: resolutionNote || null,
      }),
    inboxUpdateContent: ({ captureId, content }) =>
      call('app_inbox_update_content', { captureId, content }),
    inboxCheckImplemented: ({ projectId = null, captureIds = null } = {}) =>
      call('app_inbox_check_implemented', {
        projectId: projectId || null,
        captureIds: Array.isArray(captureIds) ? captureIds : null,
      }),
    linkTriage: ({ url, note = '', projects = [] }) =>
      call('app_link_triage', {
        url,
        note: note || '',
        projects: Array.isArray(projects) ? projects : [],
      }),
    htmlReviewVerify: payload => call('app_html_review_verify', payload || {}),
    htmlReviewRulesList: ({ projectId, taskId = null }) =>
      call('app_html_review_rules_list', { projectId, taskId }),
    htmlReviewRuleUpsert: ({ rule, promoteToProject = false }) =>
      call('app_html_review_rule_upsert', { rule, promoteToProject: Boolean(promoteToProject) }),
    htmlReviewRuleToggle: ({ projectId, ruleId, enabled }) =>
      call('app_html_review_rule_toggle', { projectId, ruleId, enabled: Boolean(enabled) }),
    htmlReviewRuleDelete: ({ projectId, ruleId }) =>
      call('app_html_review_rule_delete', { projectId, ruleId }),
    htmlReviewRulesExport: ({ projectId, desensitized = false }) =>
      call('app_html_review_rules_export', { projectId, desensitized: Boolean(desensitized) }),
    memoryState: (id, newState) => call('app_memory_state', { id, newState }),
    decisionRecord: ({
      id,
      projectId,
      taskId,
      sourceMessageId,
      body,
      rationaleJson,
      status,
      supersedesId,
    }) =>
      call('app_decision_record', {
        id,
        projectId: projectId ?? null,
        taskId: taskId ?? null,
        sourceMessageId: sourceMessageId ?? null,
        body,
        rationaleJson: rationaleJson ?? '{}',
        status: status ?? 'proposed',
        supersedesId: supersedesId ?? null,
      }),
    decisionStatus: (id, status) => call('app_decision_status', { id, status }),
    execute: requestId => call('app_execute', { requestId }),
    executions: sessionId => call('app_executions', { sessionId }),
    cancel: executionId => call('app_cancel', { executionId }),
    jarvisChat: ({ sessionId, requestId, messageId = null, content = null, attachments = undefined }) =>
      call('app_jarvis_chat', {
        sessionId,
        requestId,
        messageId,
        content,
        ...(Array.isArray(attachments) && attachments.length > 0 ? { attachments } : {}),
      }),
    jarvisWorkerTasks: (sessionId = null, afterSeq = 0) =>
      call('app_jarvis_worker_tasks', { sessionId, afterSeq }),
    jarvisWorkerCancel: taskId => call('app_jarvis_worker_cancel', { taskId }),
    jarvisApprovalsList: (sessionId = null) => call('app_jarvis_approvals_list', { sessionId }),
    jarvisApprove: approvalId => call('app_jarvis_approve', { approvalId }),
    jarvisReject: approvalId => call('app_jarvis_reject', { approvalId }),
    jarvisBudgetGet: () => call('app_jarvis_budget_get', {}),
    jarvisBudgetSet: monthlyCapUsd => call('app_jarvis_budget_set', { monthlyCapUsd }),
    orchestrationList: (conversationId = null) =>
      call('app_orchestration_list', { conversationId }),
    orchestrationAccept: runId => call('app_orchestration_accept', { runId }),
    orchestrationContinue: ({ runId, prompt = null, extraRounds = 1 }) =>
      call('app_orchestration_continue', {
        runId,
        prompt: prompt ?? null,
        extra_rounds: extraRounds,
      }),
    orchestrationCancel: runId => call('app_orchestration_cancel', { runId }),
    dshQueueGet: (connectionId, sessionId) =>
      call('app_dsh_queue_get', { connectionId, sessionId }),
    dshQueueSet: payload => call('app_dsh_queue_set', payload || {}),
    dshQueueDispatch: (connectionId, sessionId, force = false) =>
      call('app_dsh_queue_dispatch', { connectionId, sessionId, force }),
    nodeBootstrapWorkspace: ({
      connectionId = 'local',
      slug,
      gitUrl = null,
      branch = null,
      parentDir = null,
      title = null,
    }) =>
      call('app_node_bootstrap_workspace', {
        connectionId,
        slug,
        gitUrl: gitUrl ?? null,
        branch: branch ?? null,
        parentDir: parentDir ?? null,
        title: title ?? null,
      }),
    clusterComputeStatus: () => call('app_cluster_compute_status', {}),
    nodeProjectStatus: ({ connectionId = 'local', workspace = null, slug = null }) =>
      call('app_node_project_status', {
        connectionId,
        workspace: workspace ?? null,
        slug: slug ?? null,
      }),
    offloadRun: payload => call('app_offload_run', payload || {}),
    offloadList: (limit = 20) => call('app_offload_list', { limit }),
    offloadGet: runId => call('app_offload_get', { runId }),
    offloadMedia: ({ runId, filename }) =>
      call('app_offload_media', { runId, filename }),
    featuresList: () => call('app_features_list', {}),
    featureKeep: name => call('app_feature_keep', { name }),
    featureRollback: (name, targetVersion = null) =>
      call('app_feature_rollback', { name, targetVersion }),
    featureToggle: (name, enabled) => call('app_feature_toggle', { name, enabled }),
    featureCall: (name, route, payload = {}) =>
      call('app_feature_call', { name, route, payload }),
    featureSaveStorage: (name, storage) =>
      call('app_feature_storage_save', { name, storage }),
    featureReportError: (name, error) => call('app_feature_report_error', { name, error }),
    browserSessionsList: () => call('app_browser_sessions_list', {}),
    browserSessionOpen: target => call('app_browser_session_open', { target }),
    browserSessionClear: domain => call('app_browser_session_clear', { domain }),
    browserTakeoverComplete: takeoverId => call('app_browser_takeover_complete', { takeoverId }),
    proactivityGet: () => call('app_proactivity_get', {}),
    proactivitySet: (args = {}) => {
      const { level, quietHoursStart = '22:00', quietHoursEnd = '08:00' } =
        typeof args === 'number' ? { level: args } : args;
      return call('app_proactivity_set', { level, quietHoursStart, quietHoursEnd });
    },
    pushVapidPublicKey: () => call('app_push_vapid_public_key', {}),
    pushSubscribe: subscription => call('app_push_subscribe', { subscription }),
    pushStatus: () => call('app_push_status', {}),
    pushTest: () => call('app_push_test', {}),
    localArchiveExport: (sourceLabel = null) =>
      call('app_local_archive_export', { sourceLabel }),
    remoteHomeImportArchive: (origin, sourceLabel = null) =>
      call('app_remote_home_import_archive', { origin, sourceLabel }),
    remoteHomeStream: (origin, payload = {}) =>
      call('app_remote_home_stream', { origin, payload }),
    fileIntakeStatus: () => call('app_file_intake_status', {}),
    fileIntakeConfigure: ({ archiveRootDir, managedUnsortedDir = null }) =>
      call('app_file_intake_configure', {
        archiveRootDir,
        managedUnsortedDir: managedUnsortedDir ?? null,
      }),
    fileIntakeStagePaths: ({ batchId = null, paths, projectPresets = null }) =>
      call('app_file_intake_stage_paths', {
        batchId: batchId ?? null,
        paths,
        projectPresets: projectPresets ?? null,
      }),
    fileIntakeCommitBatch: ({ batchId, items }) =>
      call('app_file_intake_commit_batch', { batchId, items }),
    fileIntakeCancel: batchId => call('app_file_intake_cancel', { batchId }),
    fileIntakeSearch: ({ query, authorizedProjects, limit = 50 }) =>
      call('app_file_intake_search', { query, authorizedProjects, limit }),
    fileIntakeOpenReplica: ({ replicaId, authorizedProjects }) =>
      call('app_file_intake_open_replica', {
        replicaId,
        authorizedProjects: Array.isArray(authorizedProjects) ? authorizedProjects : [],
      }),
    fileIntakeUndo: ({ targetActionId, restoreToAlternatePath = null }) =>
      call('app_file_intake_undo', {
        targetActionId,
        restoreToAlternatePath: restoreToAlternatePath ?? null,
      }),
    fileIntakeReconcile: () => call('app_file_intake_reconcile', {}),
    fileIntakeRememberRule: ({
      scope = 'user',
      keyword,
      projectId,
      category,
      suggestedSubpath = null,
    }) =>
      call('app_file_intake_remember_rule', {
        scope,
        keyword,
        projectId,
        category,
        suggestedSubpath: suggestedSubpath ?? null,
      }),
    shareIntakePeek: () => call('app_share_intake_peek', {}),
    shareIntakeConsume: ({
      batchId = null,
      delegationMode,
      projectId = null,
      allowCloudLlm = false,
    }) =>
      call('app_share_intake_consume', {
        batchId: batchId ?? null,
        delegationMode,
        projectId: projectId ?? null,
        allowCloudLlm: Boolean(allowCloudLlm),
      }),
    shareIntakeDiscard: ({ batchId = null } = {}) =>
      call('app_share_intake_discard', {
        batchId: batchId ?? null,
      }),
    shareIntakeClearEphemeral: ({ batchId = null } = {}) =>
      call('app_share_intake_clear_ephemeral', {
        batchId: batchId ?? null,
      }),
    shareIntakeListSaved: () => call('app_share_intake_list_saved', {}),
    pluginsList: () => call('app_plugins_list', {}),
    pluginInstall: ({ pluginId = 'ai-forum', repoUrl = null, tarballUrl = null } = {}) =>
      call('app_plugin_install', {
        pluginId,
        repoUrl: repoUrl || null,
        tarballUrl: tarballUrl || null,
      }),
    pluginConfigure: payload => call('app_plugin_configure', payload || {}),
    pluginUninstall: ({ pluginId = 'ai-forum' } = {}) =>
      call('app_plugin_uninstall', { pluginId }),
    pluginAiForumRun: ({ topic, level = 'L2', brainMode = null, subscriptionCli = null, approveApi = null }) =>
      call('app_plugin_ai_forum_run', {
        topic,
        level,
        brainMode: brainMode || null,
        subscriptionCli: subscriptionCli || null,
        approveApi,
      }),
    sessionArchiveScan: (connectionId = 'local', nodeName = null, minBytes = null) =>
      call('app_session_archive_scan', {
        connectionId,
        ...(nodeName ? { nodeName } : {}),
        ...(minBytes ? { minBytes } : {}),
      }),
    sessionArchiveCompact: payload => call('app_session_archive_compact', payload || {}),
    sessionArchiveList: (filters = {}) => call('app_session_archive_list', filters || {}),
    sessionArchiveGet: idOrSession =>
      call('app_session_archive_get', { archiveId: idOrSession, sessionId: idOrSession }),
  };
}
