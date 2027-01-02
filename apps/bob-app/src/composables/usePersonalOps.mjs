import { ref } from 'vue';
import { classifyUniversalDrop, parseNaturalTodo } from '../quick-todo-parser.mjs';
import { normalizeCapturedPhotoPayload } from '../ticket-barcode.mjs';

export function usePersonalOps(ctx) {
  const {
    t,
    available,
    kernelBridge,
    clientState,
    saveClientState,
    sessionId,
    catalog,
    messages,
    locallyAccepted,
    draft,
    controller,
    activeDrawer,
    settingsOpen,
    navigationOpen,
    newConversationPending,
    currentConversation,
    activeConversationItem,
    handleWorkOpenConversation,
    flushCurrentViewState,
    applyCatalogPreferences,
    reload,
  } = ctx;

const personalOps = ref({
  schedules: [],
  notes: [],
  captures: [],
  memories: [],
  decisions: [],
  pending_sync_count: 0,
});
const personalBusy = ref(false);
const personalFault = ref(null);

async function loadPersonalOps() {
  if (!available || !kernelBridge.personalSnapshot) return;
  const snap = await kernelBridge.personalSnapshot(null).catch(() => null);
  if (snap) {
    personalOps.value = {
      schedules: Array.isArray(snap.schedules) ? snap.schedules : [],
      notes: Array.isArray(snap.notes) ? snap.notes : [],
      captures: Array.isArray(snap.captures) ? snap.captures : [],
      memories: Array.isArray(snap.memories) ? snap.memories : [],
      decisions: Array.isArray(snap.decisions) ? snap.decisions : [],
      pending_sync_count: Number(snap.pending_sync_count) || 0,
    };
  }
}

async function saveCalendarItem(payload) {
  if (!available) throw new Error('NATIVE_HOST_REQUIRED');
  if (payload.expectedVersion != null) await kernelBridge.scheduleEdit(payload);
  else await kernelBridge.scheduleCreate(payload);
  await loadPersonalOps();
}

async function handleCreateSchedule(payload) {
  if (personalBusy.value) return { ok: false, error: 'BUSY' };
  personalBusy.value = true;
  personalFault.value = null;
  try {
    if (available && kernelBridge.scheduleCreate) {
      await kernelBridge.scheduleCreate({
        id: payload.id,
        projectId: payload.projectId ?? null,
        taskId: payload.taskId ?? null,
        title: payload.title,
        kind: payload.kind ?? 'event',
        startAt: payload.startAt ?? null,
        endAt: payload.endAt ?? payload.dueAtMs ?? null,
        reminderAt: payload.reminderAt ?? null,
        notes: payload.notes,
        timing: payload.timing ?? {},
      });
      await loadPersonalOps();
    } else {
      personalOps.value.schedules.unshift({
        id: payload.id,
        project_id: payload.projectId ?? null,
        task_id: payload.taskId ?? null,
        title: payload.title,
        kind: payload.kind ?? 'event',
        start_at: payload.startAt ?? null,
        end_at: payload.endAt ?? payload.dueAtMs ?? null,
        status: 'scheduled',
        notes: payload.notes,
        timing: payload.timing ?? {},
      });
    }
    return { ok: true, id: payload.id };
  } catch (err) {
    const msg = String(err?.message || err || 'SCHEDULE_CREATE_FAILED');
    personalFault.value = msg;
    return { ok: false, error: msg };
  } finally {
    personalBusy.value = false;
  }
}

const quickTodoReceipt = ref(null);
const quickTodoBusy = ref(false);
let quickTodoReceiptTimer = null;

function dismissQuickTodoReceipt() {
  if (quickTodoReceiptTimer) {
    clearTimeout(quickTodoReceiptTimer);
    quickTodoReceiptTimer = null;
  }
  quickTodoReceipt.value = null;
}

function scheduleReceiptAutoDismiss(ms = 18000) {
  if (quickTodoReceiptTimer) clearTimeout(quickTodoReceiptTimer);
  if (typeof setTimeout === 'function') {
    quickTodoReceiptTimer = setTimeout(() => {
      quickTodoReceipt.value = null;
      quickTodoReceiptTimer = null;
    }, ms);
    if (typeof quickTodoReceiptTimer?.unref === 'function') {
      quickTodoReceiptTimer.unref();
    }
  }
}

async function captureQuickTodo(rawText) {
  const parsed = parseNaturalTodo(rawText, {
    now: new Date(),
    projects: ctx.catalog?.value?.projects || ctx.projectList?.value || [],
  });
  if (!parsed) return { ok: false, error: 'EMPTY' };
  if (quickTodoBusy.value) return { ok: false, error: 'BUSY' };
  quickTodoBusy.value = true;
  try {
    const id = `sched-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`;
    const res = await handleCreateSchedule({
      id,
      projectId: parsed.projectId,
      title: parsed.title,
      kind: 'todo',
      startAt: null,
      endAt: parsed.endAt,
      timing: parsed.timing,
      notes: '',
    });
    if (!res?.ok) {
      personalFault.value = res?.error || 'SCHEDULE_CREATE_FAILED';
      return res || { ok: false, error: 'SCHEDULE_CREATE_FAILED' };
    }
    quickTodoReceipt.value = {
      id,
      captureType: 'todo',
      title: parsed.title,
      dateLabel: parsed.dateLabel,
      projectId: parsed.projectId,
      projectTitle: parsed.projectTitle,
      rawText: parsed.rawText,
    };
    scheduleReceiptAutoDismiss(15000);
    return { ok: true, id, captureType: 'todo', parsed };
  } finally {
    quickTodoBusy.value = false;
  }
}

async function captureUniversalDrop(rawText, preClassified = null) {
  const projects = ctx.catalog?.value?.projects || ctx.projectList?.value || [];
  const classified =
    preClassified ||
    classifyUniversalDrop(rawText, {
      now: new Date(),
      projects,
    });
  if (!classified || classified.intent === 'chat') {
    return { ok: false, intent: 'chat' };
  }
  if (classified.intent === 'todo') {
    return captureQuickTodo(classified.todo?.rawText || rawText);
  }
  if (quickTodoBusy.value) return { ok: false, error: 'BUSY' };
  quickTodoBusy.value = true;
  try {
    if (classified.intent === 'idea') {
      const id = `spark-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`;
      const content = classified.projectTitle
        ? `[${classified.projectTitle}] ${classified.body}`
        : classified.body;
      if (available && kernelBridge?.inboxCapture) {
        await kernelBridge.inboxCapture({ id, content });
        if (classified.projectId && kernelBridge.inboxTriageSet) {
          await kernelBridge
            .inboxTriageSet({
              captureId: id,
              destination: 'note',
              projectId: classified.projectId,
            })
            .catch(() => null);
        }
        await ctx.inbox?.loadInbox?.().catch(() => null);
      }
      quickTodoReceipt.value = {
        id,
        captureType: 'idea',
        title: classified.title,
        body: classified.body,
        dateLabel: null,
        projectId: classified.projectId,
        projectTitle: classified.projectTitle,
        rawText: classified.rawText,
      };
      scheduleReceiptAutoDismiss(16000);
      return { ok: true, id, captureType: 'idea', classified };
    }

    if (classified.intent === 'link') {
      const pendingId = `spark-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`;
      quickTodoReceipt.value = {
        id: pendingId,
        captureType: 'link',
        loading: true,
        title: classified.note || classified.url,
        url: classified.url,
        projectId: classified.projectId,
        projectTitle: classified.projectTitle,
        rawText: classified.rawText,
      };
      let triage = null;
      if (available && typeof kernelBridge?.linkTriage === 'function') {
        triage = await kernelBridge
          .linkTriage({
            url: classified.url,
            note: classified.note || '',
            projects: projects.map(p => ({ id: p.id, title: p.title })),
          })
          .catch(() => null);
      }
      const title = triage?.title || classified.note || classified.url;
      const suggestedKind = triage?.suggested_kind || classified.suggestedKind || 'read_later';
      const projectId = triage?.suggested_project_id || classified.projectId || null;
      const projectTitle = triage?.suggested_project_title || classified.projectTitle || null;
      const summary = triage?.summary || classified.note || classified.url;
      const keyPoints = Array.isArray(triage?.key_points) ? triage.key_points : [];
      const recommendation = triage?.recommendation || 'read';
      const sourceType = triage?.source_type || 'article';
      const durationLabel = triage?.duration_label || null;

      if (suggestedKind === 'todo') {
        const schedId = `sched-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`;
        const todoTitle = classified.note ? `${classified.note} (${title})` : title;
        const res = await handleCreateSchedule({
          id: schedId,
          projectId,
          title: todoTitle.slice(0, 120),
          kind: 'todo',
          startAt: null,
          endAt: null,
          timing: {},
          notes: `${classified.url}\n${summary}`,
        });
        if (!res?.ok) {
          dismissQuickTodoReceipt();
          return res || { ok: false, error: 'SCHEDULE_CREATE_FAILED' };
        }
        quickTodoReceipt.value = {
          id: schedId,
          captureType: 'link',
          storedAs: 'todo',
          loading: false,
          title,
          url: classified.url,
          summary,
          keyPoints,
          recommendation,
          sourceType,
          durationLabel,
          projectId,
          projectTitle,
          rawText: classified.rawText,
        };
        scheduleReceiptAutoDismiss(25000);
        return { ok: true, id: schedId, captureType: 'link', storedAs: 'todo', triage };
      }

      const contentLines = [
        `${title}`,
        classified.url,
        ...(classified.note ? [`附注：${classified.note}`] : []),
        ...(keyPoints.length ? keyPoints.map(pt => `- ${pt}`) : []),
      ];
      if (available && kernelBridge?.inboxCapture) {
        await kernelBridge.inboxCapture({
          id: pendingId,
          content: contentLines.join('\n'),
        });
        if (projectId && kernelBridge.inboxTriageSet) {
          await kernelBridge
            .inboxTriageSet({
              captureId: pendingId,
              destination: suggestedKind === 'idea' ? 'note' : 'keep',
              projectId,
            })
            .catch(() => null);
        }
        await ctx.inbox?.loadInbox?.().catch(() => null);
      }
      quickTodoReceipt.value = {
        id: pendingId,
        captureType: 'link',
        storedAs: suggestedKind === 'idea' ? 'idea' : 'read_later',
        loading: false,
        title,
        url: classified.url,
        summary,
        keyPoints,
        recommendation,
        sourceType,
        durationLabel,
        projectId,
        projectTitle,
        rawText: classified.rawText,
      };
      scheduleReceiptAutoDismiss(25000);
      return { ok: true, id: pendingId, captureType: 'link', storedAs: suggestedKind, triage };
    }

    return { ok: false, intent: 'chat' };
  } finally {
    quickTodoBusy.value = false;
  }
}

async function undoQuickTodo() {
  const receipt = quickTodoReceipt.value;
  if (!receipt?.id) return null;
  const storedAs = receipt.storedAs || receipt.captureType || 'todo';
  if (storedAs === 'todo') {
    const deleted = await handleDeleteSchedule(receipt.id);
    if (deleted) {
      dismissQuickTodoReceipt();
      return receipt.rawText;
    }
    return null;
  }
  if (available && kernelBridge?.inboxTriageSet) {
    await kernelBridge
      .inboxTriageSet({
        captureId: receipt.id,
        destination: 'merged',
        customLabel: 'undone',
      })
      .catch(() => null);
    await ctx.inbox?.loadInbox?.().catch(() => null);
  }
  dismissQuickTodoReceipt();
  return receipt.rawText;
}

async function reclassifyQuickCapture(targetKind) {
  const receipt = quickTodoReceipt.value;
  if (!receipt?.id || quickTodoBusy.value) return false;
  const currentStored = receipt.storedAs || receipt.captureType || 'todo';
  if (targetKind === currentStored) return true;
  quickTodoBusy.value = true;
  try {
    if (targetKind === 'todo') {
      const schedId = `sched-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`;
      const res = await handleCreateSchedule({
        id: schedId,
        projectId: receipt.projectId || null,
        title: receipt.title,
        kind: 'todo',
        startAt: null,
        endAt: null,
        timing: {},
        notes: receipt.url ? `${receipt.url}\n${receipt.summary || ''}` : receipt.body || '',
      });
      if (!res?.ok) return false;
      if (currentStored !== 'todo' && available && kernelBridge?.inboxTriageSet) {
        await kernelBridge
          .inboxTriageSet({ captureId: receipt.id, destination: 'todo', projectId: receipt.projectId || null })
          .catch(() => null);
      }
      quickTodoReceipt.value = {
        ...receipt,
        id: schedId,
        captureType: receipt.captureType === 'link' ? 'link' : 'todo',
        storedAs: 'todo',
      };
      scheduleReceiptAutoDismiss(18000);
      return true;
    }
    if (targetKind === 'idea') {
      const sparkId = `spark-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`;
      if (currentStored === 'todo') {
        await handleDeleteSchedule(receipt.id).catch(() => null);
      }
      if (available && kernelBridge?.inboxCapture) {
        const content = receipt.url
          ? `${receipt.title}\n${receipt.url}\n${receipt.summary || ''}`
          : receipt.projectTitle
            ? `[${receipt.projectTitle}] ${receipt.title}`
            : receipt.title;
        await kernelBridge.inboxCapture({ id: sparkId, content });
        if (receipt.projectId && kernelBridge.inboxTriageSet) {
          await kernelBridge
            .inboxTriageSet({ captureId: sparkId, destination: 'note', projectId: receipt.projectId })
            .catch(() => null);
        }
        await ctx.inbox?.loadInbox?.().catch(() => null);
      }
      quickTodoReceipt.value = {
        ...receipt,
        id: sparkId,
        captureType: receipt.captureType === 'link' ? 'link' : 'idea',
        storedAs: 'idea',
      };
      scheduleReceiptAutoDismiss(18000);
      return true;
    }
    return false;
  } finally {
    quickTodoBusy.value = false;
  }
}

async function saveQuickLinkToKnowledge() {
  const receipt = quickTodoReceipt.value;
  if (!receipt || quickTodoBusy.value) return false;
  quickTodoBusy.value = true;
  try {
    const lines = [
      receipt.url ? `- 来源：${receipt.url}` : '',
      receipt.sourceType ? `- 类型：${receipt.sourceType}` : '',
      receipt.recommendation ? `- 建议：${receipt.recommendation}` : '',
      '',
      receipt.summary || '',
      '',
      ...(Array.isArray(receipt.keyPoints) ? receipt.keyPoints.map(pt => `- ${pt}`) : []),
    ].filter(Boolean);
    await handleSaveNote({
      id: `note-link-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
      projectId: receipt.projectId || null,
      title: receipt.title,
      bodyMarkdown: lines.join('\n'),
      tags: ['link-triage', receipt.sourceType || 'article'].filter(Boolean),
    });
    quickTodoReceipt.value = { ...receipt, savedToKnowledge: true };
    scheduleReceiptAutoDismiss(12000);
    return true;
  } finally {
    quickTodoBusy.value = false;
  }
}

async function handleCreateProjectTodo({ projectId, title }) {
  if (!title) return;
  await handleCreateSchedule({
    id: `sched-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
    projectId: projectId || null,
    title,
    kind: 'todo',
    startAt: null,
    notes: '',
  });
}

async function handleStartTodoSession({ projectId, todo }) {
  if (!todo) return;
  const targetProjectId = projectId || todo.project_id;
  if (!targetProjectId) {
    ctx.openProjectDirectory();
    return;
  }
  const existingConv = (catalog.value?.conversations || []).find(
    c => c.project_id === targetProjectId,
  );
  const promptText = todo.notes ? `${todo.title}\n${todo.notes}` : todo.title;
  if (existingConv) {
    await handleWorkOpenConversation(existingConv.id);
    draft.value = promptText;
    controller.loadDraft(promptText, 0);
  } else if (available && kernelBridge.createConversation) {
    await flushCurrentViewState();
    const cid = `conv-${crypto.randomUUID().slice(0, 8)}`;
    const snap = await kernelBridge
      .createConversation(cid, targetProjectId, todo.title.slice(0, 48))
      .catch(() => null);
    if (snap) {
      applyCatalogPreferences(snap);
      if (typeof ctx.activateLocalConversation === 'function') {
        await ctx.activateLocalConversation(cid, { draftText: promptText });
      } else {
        ctx.remoteConversation && (ctx.remoteConversation.value = null);
        try { localStorage.removeItem('bob-active-remote'); } catch {}
        locallyAccepted.clear();
        sessionId.value = cid;
        newConversationPending.value = false;
        clientState.selectedConversation = cid;
        saveClientState(clientState);
        draft.value = promptText;
        controller.loadDraft(promptText, 0);
        activeDrawer.value = 'chat';
        settingsOpen.value = false;
        navigationOpen.value = false;
        await reload();
      }
    }
  } else {
    if (typeof ctx.navigateToChat === 'function') ctx.navigateToChat();
    else {
      activeDrawer.value = 'chat';
      settingsOpen.value = false;
    }
    draft.value = promptText;
    controller.loadDraft(promptText, 0);
  }
}

async function handleOpenProjectTodo(todo) {
  if (!todo) return;
  await handleStartTodoSession({ projectId: todo.project_id, todo });
}

async function handlePromoteTodoToProject(todo) {
  if (!todo || !todo.title) return;
  const pid = `proj-${crypto.randomUUID().slice(0, 8)}`;
  if (available && kernelBridge.createProject) {
    const snap = await kernelBridge.createProject(pid, todo.title).catch(() => null);
    if (snap) applyCatalogPreferences(snap);
  } else if (catalog.value?.projects) {
    catalog.value.projects.push({ id: pid, title: todo.title });
  }
  todo.project_id = pid;
  await handleStartTodoSession({ projectId: pid, todo });
}

async function handleUpdateScheduleStatus(payload) {
  if (personalBusy.value) return;
  personalBusy.value = true;
  personalFault.value = null;
  try {
    if (available && kernelBridge.scheduleStatus) {
      await kernelBridge.scheduleStatus(payload.id, payload.status);
      await loadPersonalOps();
    } else {
      const target = personalOps.value.schedules.find(s => s.id === payload.id);
      if (target) target.status = payload.status;
    }
  } catch (err) {
    personalFault.value = String(err?.message || err || 'SCHEDULE_UPDATE_FAILED');
  } finally {
    personalBusy.value = false;
  }
}

async function handleSaveNote(payload) {
  if (personalBusy.value) return;
  personalBusy.value = true;
  personalFault.value = null;
  try {
    if (available && kernelBridge.noteUpsert) {
      await kernelBridge.noteUpsert({
        id: payload.id,
        title: payload.title,
        body: payload.body,
        tags: payload.tags,
      });
      await loadPersonalOps();
    } else {
      const idx = personalOps.value.notes.findIndex(n => n.id === payload.id);
      if (idx >= 0) personalOps.value.notes[idx] = { ...payload };
      else personalOps.value.notes.unshift({ ...payload });
    }
  } catch (err) {
    personalFault.value = String(err?.message || err || 'NOTE_SAVE_FAILED');
  } finally {
    personalBusy.value = false;
  }
}

const recognizingTicket = ref(false);
const composerTicketFileRef = ref(null);

async function handleDeleteSchedule(id) {
  if (!id || personalBusy.value) return false;
  personalBusy.value = true;
  personalFault.value = null;
  try {
    if (available && kernelBridge.scheduleDelete) {
      await kernelBridge.scheduleDelete(id);
      await loadPersonalOps();
    } else {
      personalOps.value.schedules = personalOps.value.schedules.filter(s => s.id !== id);
    }
    return true;
  } catch (err) {
    personalFault.value = String(err?.message || err || 'SCHEDULE_DELETE_FAILED');
    return false;
  } finally {
    personalBusy.value = false;
  }
}

async function handleDeleteNote(id) {
  if (!id || personalBusy.value) return;
  personalBusy.value = true;
  personalFault.value = null;
  try {
    if (available && kernelBridge.noteDelete) {
      await kernelBridge.noteDelete(id);
      await loadPersonalOps();
    } else {
      personalOps.value.notes = personalOps.value.notes.filter(n => n.id !== id);
    }
  } catch (err) {
    personalFault.value = String(err?.message || err || 'NOTE_DELETE_FAILED');
  } finally {
    personalBusy.value = false;
  }
}

async function handleSaveTicket(payload) {
  if (!payload?.title || personalBusy.value) return false;
  personalBusy.value = true;
  personalFault.value = null;
  try {
    if (available && kernelBridge.ticketUpsert) {
      await kernelBridge.ticketUpsert(payload);
      await loadPersonalOps();
    } else {
      const cat = payload.category || 'general';
      const note = {
        id: payload.id || `ticket-${Date.now()}`,
        title: payload.title,
        tags: ['ticket', `ticket:${cat}`],
        body_markdown: JSON.stringify({
          kind: 'ticket',
          category: cat,
          title: payload.title,
          start_at_ms: payload.startAt || null,
          end_at_ms: payload.endAt || null,
          ticket: payload.ticketMeta || {},
        }),
        updated_at: Date.now(),
      };
      const idx = personalOps.value.notes.findIndex(n => n.id === note.id);
      if (idx >= 0) personalOps.value.notes[idx] = note;
      else personalOps.value.notes.unshift(note);
    }
    return true;
  } catch (err) {
    personalFault.value = String(err?.message || err || 'TICKET_SAVE_FAILED');
    return false;
  } finally {
    personalBusy.value = false;
  }
}

async function handleDeleteTicket(ticketItem) {
  if (!ticketItem?.id || personalBusy.value) return;
  personalBusy.value = true;
  personalFault.value = null;
  try {
    if (available && kernelBridge.noteDelete) {
      await kernelBridge.noteDelete(ticketItem.id);
      if (kernelBridge.scheduleDelete) {
        await kernelBridge.scheduleDelete(`sched-${ticketItem.id}`).catch(() => {});
      }
      await loadPersonalOps();
    } else {
      personalOps.value.notes = personalOps.value.notes.filter(n => n.id !== ticketItem.id);
      personalOps.value.schedules = personalOps.value.schedules.filter(
        s => s.id !== `sched-${ticketItem.id}`,
      );
    }
  } catch (err) {
    personalFault.value = String(err?.message || err || 'TICKET_DELETE_FAILED');
  } finally {
    personalBusy.value = false;
  }
}

async function handleRecognizeTicketFile(fileOrPhoto) {
  if (!fileOrPhoto || recognizingTicket.value) return;
  const directPhoto = normalizeCapturedPhotoPayload(fileOrPhoto);
  if (!directPhoto) {
    if (
      !['image/png', 'image/jpeg', 'image/webp'].includes(fileOrPhoto.type) ||
      fileOrPhoto.size > 8 * 1024 * 1024
    ) {
      personalFault.value = t('captureImageInvalid');
      return;
    }
  }
  recognizingTicket.value = true;
  personalFault.value = null;
  try {
    let mime = directPhoto?.mime || '';
    let base64 = directPhoto?.base64 || '';
    if (!directPhoto) {
      const data = await new Promise((resolve, reject) => {
        const reader = new FileReader();
        reader.onload = () => resolve(reader.result);
        reader.onerror = reject;
        reader.readAsDataURL(fileOrPhoto);
      });
      mime = fileOrPhoto.type;
      base64 = String(data || '').split(',')[1] || '';
    }
    const stored = await kernelBridge.captureMediaPut(mime, base64);
    let modelRef = null;
    try {
      const target = await kernelBridge.captureVisionTarget();
      modelRef = target?.model_ref || null;
    } catch {
      modelRef = null;
    }
    const result = await kernelBridge.ticketRecognize(stored.id, modelRef);
    await loadPersonalOps();
    if (activeDrawer.value === 'chat' && result?.text) {
      messages.value.push({
        id: `msg-ticket-${Date.now()}`,
        role: 'assistant',
        source: 'direct_provider',
        content: result.text,
        send_state: 'reply_saved',
      });
    }
  } catch {
    personalFault.value = t('captureRecognitionFailed');
  } finally {
    recognizingTicket.value = false;
  }
}

function handleComposerTicketFileChange(event) {
  const file = event.target?.files?.[0];
  if (event.target) event.target.value = '';
  if (!file) return;
  void handleRecognizeTicketFile(file);
}

async function handleCreateCapture(payload) {
  if (personalBusy.value) return;
  personalBusy.value = true;
  personalFault.value = null;
  try {
    if (available && kernelBridge.captureCreate) {
      await kernelBridge.captureCreate({
        id: payload.id,
        conversationId: sessionId.value,
        messageId: null,
        content: payload.content,
      });
      await loadPersonalOps();
    } else {
      personalOps.value.captures.unshift({
        id: payload.id,
        content_ref: payload.content,
      });
    }
  } catch (err) {
    personalFault.value = String(err?.message || err || 'CAPTURE_SAVE_FAILED');
  } finally {
    personalBusy.value = false;
  }
}

async function handleUpdateMemory(payload) {
  if (personalBusy.value) return;
  personalBusy.value = true;
  personalFault.value = null;
  try {
    if (available && kernelBridge.memoryState) {
      await kernelBridge.memoryState(payload.id, payload.state);
      await loadPersonalOps();
    } else {
      const target = personalOps.value.memories.find(m => m.id === payload.id);
      if (target) target.state = payload.state;
    }
  } catch (err) {
    personalFault.value = String(err?.message || err || 'MEMORY_UPDATE_FAILED');
  } finally {
    personalBusy.value = false;
  }
}

async function handleCreateDecision(payload) {
  if (personalBusy.value) return;
  personalBusy.value = true;
  personalFault.value = null;
  try {
    if (available && kernelBridge.decisionRecord) {
      await kernelBridge.decisionRecord({
        id: payload.id,
        body: payload.body,
        status: payload.status ?? 'accepted',
      });
      await loadPersonalOps();
    } else {
      personalOps.value.decisions.unshift({
        id: payload.id,
        project_id: 'proj-local',
        body: payload.body,
        status: payload.status ?? 'accepted',
      });
    }
  } catch (err) {
    personalFault.value = String(err?.message || err || 'DECISION_SAVE_FAILED');
  } finally {
    personalBusy.value = false;
  }
}

async function handleUpdateDecision(payload) {
  if (personalBusy.value) return;
  personalBusy.value = true;
  personalFault.value = null;
  try {
    if (available && kernelBridge.decisionStatus) {
      await kernelBridge.decisionStatus(payload.id, payload.status);
      await loadPersonalOps();
    } else {
      const target = personalOps.value.decisions.find(d => d.id === payload.id);
      if (target) target.status = payload.status;
    }
  } catch (err) {
    personalFault.value = String(err?.message || err || 'DECISION_UPDATE_FAILED');
  } finally {
    personalBusy.value = false;
  }
}

async function promoteConversationToWork() {
  if (!available) {
    ctx.openProjectDirectory();
    return;
  }
  personalFault.value = null;
  try {
    await flushCurrentViewState();
    const title = currentConversation.value || t('newProject');
    const existingPid = activeConversationItem.value?.project_id;
    const pid = existingPid || `proj-${crypto.randomUUID().slice(0, 8)}`;
    if (kernelBridge.promoteConversation && sessionId.value) {
      const snap = await kernelBridge.promoteConversation(sessionId.value, pid, title);
      if (snap) applyCatalogPreferences(snap);
    } else if (kernelBridge.createProject) {
      const snap = await kernelBridge.createProject(pid, title);
      if (snap) applyCatalogPreferences(snap);
    }
    await reload();
    ctx.openProjectDetail(pid);
  } catch (err) {
    personalFault.value = String(err?.message || err || 'PROJECT_CREATE_FAILED');
  }
}

  return Object.assign(ctx, {
    personalOps,
    personalBusy,
    personalFault,
    recognizingTicket,
    composerTicketFileRef,
    loadPersonalOps,
    saveCalendarItem,
    handleCreateSchedule,
    quickTodoReceipt,
    quickTodoBusy,
    captureQuickTodo,
    captureUniversalDrop,
    undoQuickTodo,
    reclassifyQuickCapture,
    saveQuickLinkToKnowledge,
    dismissQuickTodoReceipt,
    handleCreateProjectTodo,
    handleStartTodoSession,
    handleOpenProjectTodo,
    handlePromoteTodoToProject,
    handleUpdateScheduleStatus,
    handleSaveNote,
    handleDeleteSchedule,
    handleDeleteNote,
    handleSaveTicket,
    handleDeleteTicket,
    handleRecognizeTicketFile,
    handleComposerTicketFileChange,
    handleCreateCapture,
    handleUpdateMemory,
    handleCreateDecision,
    handleUpdateDecision,
    promoteConversationToWork,
  });
}
