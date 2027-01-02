<script setup>
import {artifactPath} from '../artifact-path.mjs';
import {isNotAcceptedReceipt} from '../native-receipt.mjs';
import NativeActivity from './NativeActivity.vue';
import {unconfirmActivity,settleNativeActivity,orderedNativeActivities,waitingNativeApproval} from '../native-activity.mjs';
import { computed, ref, watch, onBeforeUnmount, onUnmounted, nextTick, provide, inject } from 'vue';
import { useI18n } from 'vue-i18n';
import { kernelBridge } from '../native-bridge.mjs';
import MessageContent from './MessageContent.vue';
import {createChatScroll} from '../chat-scroll.mjs';
import DshFilePreview from './DshFilePreview.vue';
import SessionArtifactsPanel from './SessionArtifactsPanel.vue';
import NodeStorageManagerModal from './NodeStorageManagerModal.vue';
import { extractSessionArtifacts } from '../session-artifacts.mjs';
import HarnessIcon from './HarnessIcon.vue';
import CustomSelect from './CustomSelect.vue';
import {readingCache,readingKey,connectionPrefix} from '../reading-cache.mjs';
import {isTestOrScratchSession, resolveRemoteSessionTitle} from '../conversation-directory.mjs';
import {createPersistentPreviewCache} from '../persistent-preview-cache.mjs';
import {CHUNK_UPLOAD_THRESHOLD,MAX_ATTACHMENT_BYTES,bytesToBase64,prepareAttachmentBinary,uploadAttachmentChunks} from '../attachment-upload.mjs';
import { buildHarnessEffortOptions, buildHarnessModelOptions, resolveModelLabel, resolveEffortLabel } from '../harness-models.mjs';
import { loadQueueState, saveQueueState, loadQueuedMessages, saveQueuedMessages, enqueueQueuedMessage, insertQueuedMessageAt, prependQueuedMessages, removeQueuedMessage, takeQueuedMessage, updateQueuedMessage, buildSteerContinuationPrompt, coalesceQueuedMessages, queuePreviewText } from '../chat-queue.mjs';
import { appendComparePrompt } from '../mobile-ux-helpers.mjs';
import { isNativeTextInHistory, selectDeduplicatedNativeMessages } from '../native-draft-dedup.mjs';
const props=defineProps({nodes:{type:Array,default:()=>[]}, target:{type:Object,default:null}});
const {t, locale}=useI18n();
const connection=ref(''), sessions=ref([]), selected=ref(null), history=ref(null), search=ref(''), busy=ref(false), sending=ref(false), error=ref(''), notice=ref(''), draft=ref(''), pending=ref(null);
const reader=ref(null), loadingOlder=ref(false);let lastTop=0;
const awayFromLatest=ref(false),chatContent=ref(null);
const chatScroll=createChatScroll(value=>{awayFromLatest.value=value;});
watch([reader,chatContent],()=>chatScroll.bind(reader.value),{flush:'post'});
const pullUpDistance=ref(0),attachments=ref([]),fileInput=ref(null);let touchStartY=null,wheelOverscroll=0,wheelResetTimer;
const PERSISTED_APPROVAL_MODES = ['full_auto', 'workspace_auto', 'interactive', 'read_only', 'deny'];
const APPROVAL_MODES = ['workspace_auto', 'interactive', 'full_auto', 'read_only', 'deny'];
function readSavedApprovalMode() {
  try {
    const store = typeof localStorage !== 'undefined' ? localStorage : globalThis.localStorage;
    const saved = store?.getItem?.('bob.dsh.approvalMode.v2');
    if (saved && PERSISTED_APPROVAL_MODES.includes(saved)) return saved;
  } catch {}
  return 'full_auto';
}
const approvalMode=ref(readSavedApprovalMode()),sessionApprovalOverrides=ref({}),pendingPermissionElevation=ref(null),switchingPermissionMode=ref(false),takeoverPrompt=ref(null),terminalHolderOverride=ref(null),bobHolderOverride=ref(null),handoffCardOpen=ref(false),releasingHolder=ref(false),copiedCliCmd=ref(false);
watch(approvalMode, val => {
  try {
    const store = typeof localStorage !== 'undefined' ? localStorage : globalThis.localStorage;
    if (PERSISTED_APPROVAL_MODES.includes(val)) store?.setItem?.('bob.dsh.approvalMode.v2', val);
  } catch {}
});
const composerInput = ref(null);
async function cancelTakeover() {
  if (sending.value) return;
  const session = selected.value;
  takeoverPrompt.value = null;
  // Dismiss only: preserve draft/attachments and never send or cancel a remote task.
  await nextTick();
  if (selected.value === session) composerInput.value?.focus({ preventScroll: true });
}

const activeTerminalHolder=computed(()=>terminalHolderOverride.value||history.value?.terminal_holder||null);
const holderHarness=computed(()=>{
  const h=activeTerminalHolder.value?.harness;
  if(h)return h;
  const sid=String(selected.value?.id||'');
  if(sid.startsWith('claude-jsonl:'))return 'claude';
  if(sid.startsWith('codex:'))return 'codex';
  if(sid.startsWith('agy:'))return 'agy';
  if(sid.startsWith('grok:'))return 'grok';
  const idx=sid.indexOf(':');
  return idx>0?sid.slice(0,idx):'';
});
const holderMode=computed(()=>activeTerminalHolder.value?.mode||'');
const isRemoteProtected=computed(()=>Boolean(activeTerminalHolder.value?.busy&&activeTerminalHolder.value?.remote_control));
const isClaudeRemoteControl=isRemoteProtected;
const isExternalHolderBusy=computed(()=>Boolean(activeTerminalHolder.value?.busy&&!activeTerminalHolder.value?.remote_control));
const isExternalTerminalWaitingApproval=computed(()=>Boolean((isExternalHolderBusy.value&&activeTerminalHolder.value?.waiting_approval)||isExternalCodexWaitingApproval.value));
const externalWaitingSummary=computed(()=>{
  const h=activeTerminalHolder.value;
  if(!h?.waiting_approval)return '';
  const parts=[];
  if(h.waiting_tool)parts.push(String(h.waiting_tool));
  if(Number.isFinite(Number(h.waiting_step))&&Number(h.waiting_step)>0)parts.push(t('externalTerminalWaitingStep',{step:Number(h.waiting_step)}));
  if(h.waiting_detail)parts.push(String(h.waiting_detail));
  return parts.join(' · ');
});
const isClaudeTerminalBusy=isExternalHolderBusy;
const activeBobHolder=computed(()=>bobHolderOverride.value!==null?bobHolderOverride.value:(history.value?.bob_holder||null));
const isBobBackgroundIdleHeld=computed(()=>Boolean(activeBobHolder.value?.held&&!activeBobHolder.value?.running));
const holderBusyBadgeKey=computed(()=>{
  if(holderMode.value==='codex_app_server')return 'codexAppServerBusyBadge';
  if(holderMode.value==='codex_terminal'||holderHarness.value==='codex')return 'codexTerminalBusyBadge';
  if(holderHarness.value==='agy')return 'agyTerminalBusyBadge';
  if(holderMode.value==='grok_terminal'||holderHarness.value==='grok')return 'grokTerminalBusyBadge';
  if(holderMode.value==='cli_terminal')return 'cliTerminalBusyBadge';
  return 'claudeTerminalBusyBadge';
});
const remoteProtectedTitleKey=computed(()=>(holderHarness.value==='agy'||holderMode.value==='agy_ide')?'agyIdeProtectedTitle':'claudeRemoteControlTitle');
const remoteProtectedDescKey=computed(()=>(holderHarness.value==='agy'||holderMode.value==='agy_ide')?'agyIdeProtectedDesc':'claudeRemoteControlDesc');
const TAKEOVER_KEY_MAP={
  codex_app_server:{title:'codexHotTakeoverConfirmTitle',desc:'codexHotTakeoverConfirmDesc'},
  codex_terminal:{title:'codexTakeoverConfirmTitle',desc:'codexTakeoverConfirmDesc'},
  codex:{title:'codexTakeoverConfirmTitle',desc:'codexTakeoverConfirmDesc'},
  agy_terminal:{title:'agyTakeoverConfirmTitle',desc:'agyTakeoverConfirmDesc'},
  agy:{title:'agyTakeoverConfirmTitle',desc:'agyTakeoverConfirmDesc'},
  grok_terminal:{title:'grokTakeoverConfirmTitle',desc:'grokTakeoverConfirmDesc'},
  grok:{title:'grokTakeoverConfirmTitle',desc:'grokTakeoverConfirmDesc'},
  cli_terminal:{title:'cliTakeoverConfirmTitle',desc:'cliTakeoverConfirmDesc'},
  claude:{title:'claudeTakeoverConfirmTitle',desc:'claudeTakeoverConfirmDesc'},
};
const activeTakeoverKeys=computed(()=>{
  const p=takeoverPrompt.value;
  const h=p?.harness||holderHarness.value;
  const m=p?.mode||(p?.can_hot_interrupt&&h==='codex'?'codex_app_server':'')||holderMode.value;
  return TAKEOVER_KEY_MAP[m]||TAKEOVER_KEY_MAP[h]||TAKEOVER_KEY_MAP.claude;
});
function canReadOrResume(s){return Boolean(s&&(s.historyReadable!==false||s.resumable===true));}
const isInterruptedCliSession=computed(()=>Boolean(selected.value?.harness==='agy'&&(selected.value?.cliInterrupted===true||history.value?.cli_interrupted===true||(selected.value?.historyReadable===false&&selected.value?.resumable===true))));
const isDshNativeSession=computed(()=>Boolean(selected.value?.id&&String(selected.value.id).startsWith('session-')));
const supportsApprovalMode=computed(()=>/^(claude-jsonl|grok|agy|copilot|kimi|qoder|zcode|workbuddy|goose|codex):|^session-/.test(selected.value?.id||''));
function currentSessionKey(){return `${connection.value||''}:${selected.value?.id||''}`;}
const effectiveApprovalMode=computed(()=>{
  const ov=sessionApprovalOverrides.value[currentSessionKey()];
  if(ov&&APPROVAL_MODES.includes(ov))return ov;
  if(isDshNativeSession.value){
    return ['full_auto','workspace_auto','read_only'].includes(approvalMode.value)?approvalMode.value:'full_auto';
  }
  return approvalMode.value;
});
const supportsTerminalHandoff=computed(()=>/^(claude-jsonl|grok|codex|agy|copilot|kimi|qoder|zcode|workbuddy|goose):/.test(selected.value?.id||''));
function shellQuoteArg(v){
  const s=String(v||'').trim();
  if(!s)return '';
  return /^[A-Za-z0-9_./:~-]+$/.test(s)?s:`'${s.replace(/'/g,"'\\''")}'`;
}
function buildCliResumeCommand(s,h){
  const sid=String(s?.id||'');
  const ws=String(s?.workspace||h?.workspace||'').trim();
  const prefix=ws?`cd ${shellQuoteArg(ws)} && `:'';
  if(sid.startsWith('claude-jsonl:'))return `${prefix}claude --resume ${shellQuoteArg(sid.slice('claude-jsonl:'.length))}`;
  if(sid.startsWith('grok:'))return `${prefix}grok --resume ${shellQuoteArg(sid.slice('grok:'.length))}`;
  if(sid.startsWith('codex:'))return `${prefix}codex resume ${shellQuoteArg(sid.slice('codex:'.length))}`;
  if(sid.startsWith('agy:'))return `${prefix}agy`;
  if(sid.startsWith('copilot:'))return `${prefix}copilot --resume ${shellQuoteArg(sid.slice('copilot:'.length))}`;
  if(sid.startsWith('kimi:'))return `${prefix}kimi`;
  if(sid.startsWith('qoder:'))return `${prefix}qodercli`;
  if(sid.startsWith('zcode:'))return `${prefix}zcode`;
  if(sid.startsWith('workbuddy:'))return `${prefix}workbuddy`;
  if(sid.startsWith('goose:'))return `${prefix}goose`;
  return '';
}
const cliResumeCommand=computed(()=>buildCliResumeCommand(selected.value,history.value));
async function copyCliResumeCommand(){
  const cmd=cliResumeCommand.value;
  if(!cmd)return;
  try{
    await globalThis.navigator?.clipboard?.writeText?.(cmd);
    copiedCliCmd.value=true;
    setTimeout(()=>{copiedCliCmd.value=false;},1800);
  }catch{}
}
async function handoffToTerminal(){
  if(!selected.value||releasingHolder.value)return;
  if(activeBobHolder.value?.held){
    if(activeBobHolder.value?.running){notice.value=t('bobHolderBusyNotice');return;}
    releasingHolder.value=true;
    const conn=connection.value,sid=selected.value.id;
    try{
      const res=kernelBridge.nativeRelease
        ?await kernelBridge.nativeRelease(conn,sid)
        :await kernelBridge.nativeCancel(conn,sid,'__bob_release_holder__');
      if(res?.status==='busy'||res?.released===false){
        notice.value=t('bobHolderBusyNotice');
        return;
      }
      bobHolderOverride.value={held:false,running:false,kind:null,pid:null};
      if(history.value)history.value={...history.value,bob_holder:bobHolderOverride.value};
      notice.value=t('bobHolderReleasedNotice');
      handoffCardOpen.value=true;
    }catch(e){
      error.value=fault(e);
    }finally{
      releasingHolder.value=false;
    }
    return;
  }
  handoffCardOpen.value=!handoffCardOpen.value;
}
function confirmTakeoverSend(){
  if(!draft.value.trim()&&!attachments.value.length)draft.value=t('agyResumeDefaultPrompt');
  void send({takeover:true});
}
const externalTerminalBusy=ref(false),externalTerminalError=ref('');
function takeoverExternalWaitingContinue(){
  if(!draft.value.trim()&&!attachments.value.length)draft.value=t('externalTerminalTakeoverResumePrompt');
  void send({takeover:true});
}
function takeoverExternalWaitingSkip(){
  const detail=String(activeTerminalHolder.value?.waiting_detail||'').trim();
  draft.value=detail?t('externalTerminalTakeoverSkipPromptWithCmd',{command:detail.slice(0,120)}):t('externalTerminalTakeoverSkipPrompt');
  void send({takeover:true});
}
async function releaseExternalTerminalOnly(){
  if(!selected.value?.id||!connection.value||externalTerminalBusy.value)return;
  externalTerminalBusy.value=true;externalTerminalError.value='';
  try{
    if(typeof kernelBridge.nativeTerminalAction==='function'){
      await kernelBridge.nativeTerminalAction(connection.value,selected.value.id,{action:'release_holder'});
    }else if(typeof kernelBridge.nativeRelease==='function'){
      await kernelBridge.nativeRelease(connection.value,selected.value.id);
    }
    notice.value=t('externalTerminalReleasedNotice');
    setTimeout(()=>{void forceRefresh();},500);
  }catch(e){
    externalTerminalError.value=t('externalTerminalTmuxFailed',{reason:fault(e)});
  }finally{
    externalTerminalBusy.value=false;
  }
}
async function sendExternalTerminalChoice(optionIndex, cancel=false){
  const holder=activeTerminalHolder.value;
  if(!selected.value?.id||!connection.value||!holder?.tmux_pane||externalTerminalBusy.value)return;
  externalTerminalBusy.value=true;externalTerminalError.value='';
  try{
    await kernelBridge.nativeTerminalAction(connection.value,selected.value.id,{
      action:'tmux_select',
      paneId:holder.tmux_pane,
      optionIndex:cancel?null:optionIndex,
      cancel:Boolean(cancel),
    });
    notice.value=t('externalTerminalTmuxSentNotice');
    setTimeout(()=>{void forceRefresh();},800);
  }catch(e){
    externalTerminalError.value=t('externalTerminalTmuxFailed',{reason:fault(e)});
  }finally{
    externalTerminalBusy.value=false;
  }
}
const permissionModeOptions=computed(()=>{
  if(isDshNativeSession.value){
    return [
      { value: 'full_auto', label: t('permissionModeFullAuto') },
      { value: 'workspace_auto', label: t('permissionModeWorkspaceAuto') },
      { value: 'read_only', label: t('permissionModeReadOnly') },
    ];
  }
  return [
    { value: 'full_auto', label: t('permissionModeFullAuto') },
    { value: 'workspace_auto', label: t('permissionModeWorkspaceAuto') },
    { value: 'interactive', label: t('permissionModeInteractive') },
    { value: 'read_only', label: t('permissionModeReadOnly') },
    { value: 'deny', label: t('permissionModePlan') },
  ];
});
async function applyDshPermissionMode(nextMode, isElevatedConfirm=false){
  if(!selected.value||switchingPermissionMode.value)return;
  const g=generation,sid=selected.value.id,cid=connection.value,key=`${cid||''}:${sid||''}`;
  switchingPermissionMode.value=true;error.value='';
  try{
    if(typeof kernelBridge.dshPermissionSet==='function'){
      await kernelBridge.dshPermissionSet(cid,sid,nextMode);
    }
    if(g!==generation||disposed)return;
    sessionApprovalOverrides.value={...sessionApprovalOverrides.value,[key]:nextMode};
    approvalMode.value=nextMode;
    pendingPermissionElevation.value=null;
    notice.value=t(isElevatedConfirm?'permissionElevateAppliedDsh':'permissionModeSwitchedNotice');
  }catch{
    if(g===generation)error.value=t('permissionElevateFailed');
  }finally{
    if(g===generation)switchingPermissionMode.value=false;
  }
}
function onSelectApprovalMode(nextMode){
  if(!APPROVAL_MODES.includes(nextMode)||!selected.value||switchingPermissionMode.value)return;
  if(nextMode==='full_auto'){
    if(effectiveApprovalMode.value==='full_auto')return;
    pendingPermissionElevation.value={connectionId:connection.value,sessionId:selected.value.id};
    return;
  }
  pendingPermissionElevation.value=null;
  const key=currentSessionKey();
  sessionApprovalOverrides.value={...sessionApprovalOverrides.value,[key]:nextMode};
  approvalMode.value=nextMode;
  if(!isDshNativeSession.value){
    notice.value=t('permissionModeSwitchedNotice');
    return;
  }
  void applyDshPermissionMode(nextMode,false);
}

const selectedModel = ref('');
const selectedEffort = ref('');
const modelPickerOpen = ref(false);
const modelPickerRef = ref(null);
const modelPillRef = ref(null);
function handleModelPickerPointerDown(event) {
  if (!modelPickerOpen.value) return;
  const target = event?.target;
  if (modelPickerRef.value?.contains?.(target) || modelPillRef.value?.contains?.(target)) return;
  modelPickerOpen.value = false;
}
function handleModelPickerKeydown(event) {
  if (event?.key === 'Escape' && modelPickerOpen.value) {
    event.preventDefault();
    modelPickerOpen.value = false;
    modelPillRef.value?.focus?.();
  }
}
if (typeof document !== 'undefined') {
  document.addEventListener('pointerdown', handleModelPickerPointerDown, true);
  document.addEventListener('keydown', handleModelPickerKeydown);
}
watch(() => selected.value?.id, () => {
  modelPickerOpen.value = false;
});
const safeInject = (key, fallback) => (typeof inject === 'function' ? inject(key, fallback) : fallback);
const sessionConfigOpen = safeInject('remoteSessionConfigOpen', ref(false));
const bobAppShell = safeInject('bobAppShell', null);
const remoteSessionTitleOverride = safeInject('remoteSessionTitleOverride', ref(''));
const remoteSessionSubtitle = safeInject('remoteSessionSubtitle', ref(''));
const customSessionTitle = ref('');
const bloatDismissedSession = ref('');
const archiveConfirmOpen = ref(false);
const archiveAlsoCompact = ref(true);
const archivingNow = ref(false);
const archiveError = ref('');
const archiveDoneBanner = ref(null);
const activeArchiveDigest = ref(null);
const archiveContinueInput = ref('');
const archiveGalleryZoom = ref(null);
const storageManagerOpen = ref(false);

function formatArchiveBytes(bytes) {
  const n = Number(bytes || 0);
  if (!Number.isFinite(n) || n <= 0) return '0 B';
  if (n >= 1024 * 1024 * 1024) return `${(n / (1024 * 1024 * 1024)).toFixed(2)} GB`;
  if (n >= 1024 * 1024) return `${(n / (1024 * 1024)).toFixed(1)} MB`;
  return `${Math.max(1, Math.round(n / 1024))} KB`;
}

function archiveMediaUrl(file) {
  const cid = encodeURIComponent(connection.value || activeArchiveDigest.value?.node_id || 'local');
  return `/api/session-archive/media/${encodeURIComponent(file)}?connectionId=${cid}`;
}

async function loadActiveArchiveDigest(sid) {
  activeArchiveDigest.value = null;
  if (!sid || typeof kernelBridge.sessionArchiveGet !== 'function') return;
  try {
    const res = await kernelBridge.sessionArchiveGet(sid);
    if (res && selected.value?.id === sid) {
      activeArchiveDigest.value = res;
    }
  } catch {
    // Session is not archived yet — normal for active sessions.
  }
}

watch(
  () => selected.value?.id,
  sid => {
    archiveConfirmOpen.value = false;
    archiveError.value = '';
    archiveGalleryZoom.value = null;
    archiveContinueInput.value = '';
    loadActiveArchiveDigest(sid);
  },
  { immediate: true },
);

const currentNodeDisplayName = computed(() => {
  if (props.target?.node?.label || props.target?.node?.name) {
    return props.target.node.label || props.target.node.name;
  }
  const found = (props.nodes || []).find(n => n && n.id === connection.value);
  return found?.label || found?.name || connection.value || 'Local';
});

const sessionLogSizeLabel = computed(() => {
  const bytes = Number(history.value?.file_size_bytes || 0);
  if (!Number.isFinite(bytes) || bytes <= 0) return '';
  if (bytes >= 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
  if (bytes >= 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${Math.max(1, Math.round(bytes / 1024))} KB`;
});
const showSessionBloatBanner = computed(() =>
  Boolean(
    selected.value &&
    (history.value?.bloat_warning || history.value?.history_windowed) &&
    sessionLogSizeLabel.value &&
    bloatDismissedSession.value !== currentSessionKey()
  ),
);
function dismissSessionBloatBanner() {
  bloatDismissedSession.value = currentSessionKey();
}
function openArchiveConfirm() {
  archiveError.value = '';
  archiveAlsoCompact.value = true;
  archiveConfirmOpen.value = true;
}
function launchHandoffWithPrompt(customPrompt = null, customDigest = null) {
  if (!selected.value || typeof bobAppShell?.startHandoffConversation !== 'function') return;
  const rawTitle = String(customSessionTitle.value || selected.value?.title || '').trim();
  const ws = String(customDigest?.workspace || history.value?.workspace || selected.value?.workspace || '').trim();
  const msgs = Array.isArray(history.value?.messages) ? history.value.messages : [];
  const recentUsers = msgs.filter(m => m && m.role === 'user' && String(m.text || '').trim()).slice(-3);
  const lastAssistant = [...msgs].reverse().find(m => m && m.role === 'assistant' && String(m.text || '').trim());
  const stripThinkingAndTools = (raw) => String(raw || '')
    .replace(/```thinking[\s\S]*?```/gi, '')
    .split('\n')
    .filter(ln => !/^\s*(?:[-*]\s+)?`?\[(?:Tool|ToolResult|Thinking)(?::|\])/i.test(ln))
    .join('\n')
    .trim();
  const clip = (s, n) => {
    const txt = String(s || '').replace(/\s+/g, ' ').trim();
    return txt.length > n ? `${txt.slice(0, n)}...` : txt;
  };
  let prompt = '';
  if (customPrompt) {
    prompt = customPrompt;
  } else {
    const lines = [
      `请续接上一个阶段会话${sessionLogSizeLabel.value ? `（旧会话日志已达 ${sessionLogSizeLabel.value}，已切换至干净新会话）` : ''}。`,
      ws ? `工作区：\`${ws}\`` : '',
      rawTitle ? `原会话：${rawTitle}` : '',
      '请优先读取项目里的 `HANDOFF.md`（如有 `CURRENT_STAGE.md` / `DECISIONS.md` 一并查阅）并检查 `git status` / `git log -5`，不要重复读取大段历史日志。',
    ];
    const latestUsers = recentUsers.slice(-2);
    if (latestUsers.length) {
      lines.push('最近用户关注点：');
      latestUsers.forEach(m => lines.push(`- ${clip(m.text, 200)}`));
    }
    const cleanSummary = lastAssistant ? clip(stripThinkingAndTools(lastAssistant.text), 300) : '';
    if (cleanSummary) {
      lines.push(`上一阶段最新回复摘要：${cleanSummary}`);
    }
    lines.push('确认现状后，请简述当前进度与下一步计划，准备继续推进。');
    prompt = lines.filter(Boolean).join('\n');
  }
  const links = bobAppShell?.projectAssociations?.value?.links || [];
  const sid = String(selected.value?.id || '');
  const harness = sessionHarnessKind.value || 'codex';
  const matchedLink = links.find(l => l && l.connection_id === connection.value && l.session_id === sid);
  const projectId = selected.value?.project_id || matchedLink?.project_id || null;
  const suffix = t('sessionHandoffTitleSuffix');
  const nextTitle = rawTitle ? `${rawTitle.replace(new RegExp(`\\s*·\\s*${suffix}$`), '')} · ${suffix}` : suffix;
  bobAppShell.startHandoffConversation({
    nodeId: connection.value || '',
    harness,
    workspace: ws,
    projectId,
    title: nextTitle,
    prompt,
    model: selectedModel.value || observedSessionModel.value || '',
    effort: selectedEffort.value || observedSessionEffort.value || '',
    approvalMode: effectiveApprovalMode.value || 'workspace_auto',
  });
}
function triggerSessionHandoff() {
  if (!selected.value) return;
  if (showSessionBloatBanner.value && !activeArchiveDigest.value) {
    openArchiveConfirm();
    return;
  }
  launchHandoffWithPrompt();
}
async function confirmArchiveAndHandoff(alsoArchive) {
  if (!selected.value || archivingNow.value) return;
  archiveError.value = '';
  if (!alsoArchive) {
    archiveConfirmOpen.value = false;
    launchHandoffWithPrompt();
    return;
  }
  archivingNow.value = true;
  try {
    const links = bobAppShell?.projectAssociations?.value?.links || [];
    const sid = String(selected.value?.id || '');
    const matchedLink = links.find(l => l && l.connection_id === connection.value && l.session_id === sid);
    const projectId = selected.value?.project_id || matchedLink?.project_id || null;
    const digest = await kernelBridge.sessionArchiveCompact({
      connectionId: connection.value || 'local',
      nodeId: connection.value || 'local',
      nodeName: currentNodeDisplayName.value,
      sessionId: sid,
      harness: sessionHarnessKind.value || 'codex',
      projectId,
      projectName: projectId,
      workspace: history.value?.workspace || selected.value?.workspace || null,
      sessionTitle: String(customSessionTitle.value || selected.value?.title || sid).trim(),
      generateDigest: true,
    });
    activeArchiveDigest.value = digest;
    archiveDoneBanner.value = {
      saved: formatArchiveBytes(digest?.bytes_saved || 0),
      images: Number(digest?.images_extracted || 0),
    };
    archiveConfirmOpen.value = false;
    const nextPrompt = [
      `承接自归档会话「${digest.session_title}」（节点：${digest.node_name}，项目：${digest.project_name || '当前项目'}，周期：${digest.time_span_label}）。`,
      digest.workspace ? `工作区：\`${digest.workspace}\`` : '',
      digest.handoff_prompt || digest.summary_markdown,
    ]
      .filter(Boolean)
      .join('\n\n');
    launchHandoffWithPrompt(nextPrompt, digest);
  } catch (err) {
    archiveError.value = t('sessionArchiveFailed', {
      reason: String(err?.message || err || 'ARCHIVE_FAILED'),
    });
  } finally {
    archivingNow.value = false;
  }
}
function continueFromArchiveDigest() {
  const digest = activeArchiveDigest.value;
  if (!digest) return;
  const extra = archiveContinueInput.value.trim();
  const artifactLines = (digest.artifacts || []).slice(0, 8).map(a => `- \`${a.path}\``).join('\n');
  const prompt = [
    `承接自归档会话「${digest.session_title}」（节点：${digest.node_name}，项目：${digest.project_name || '当前项目'}，周期：${digest.time_span_label}）。`,
    digest.workspace ? `工作区：\`${digest.workspace}\`` : '',
    digest.handoff_prompt || '',
    artifactLines ? `关键产物路径：\n${artifactLines}` : '',
    extra ? `本轮新目标：${extra}` : '',
  ]
    .filter(Boolean)
    .join('\n\n');
  launchHandoffWithPrompt(prompt, digest);
}

function sessionTitleStorageKey() {
  const cid = connection.value || '';
  const sid = selected.value?.id || '';
  return cid && sid ? `bob.sessionTitle:${cid}:${sid}` : '';
}

function loadCustomSessionTitle() {
  customSessionTitle.value = '';
  const cid = connection.value || '';
  const sid = selected.value?.id || '';
  const fallback = selected.value?.customTitle || '';
  if (fallback && fallback.trim()) {
    customSessionTitle.value = fallback.trim();
  } else {
    try {
      const key = sessionTitleStorageKey();
      if (key && typeof localStorage !== 'undefined') {
        const saved = localStorage.getItem(key);
        if (saved && saved.trim()) customSessionTitle.value = saved.trim();
      }
    } catch {}
  }
  remoteSessionTitleOverride.value = customSessionTitle.value;
  if (cid && sid && typeof kernelBridge.remoteSessionTitles === 'function') {
    Promise.resolve().then(() => kernelBridge.remoteSessionTitles()).then(res => {
      if ((connection.value || '') !== cid || (selected.value?.id || '') !== sid) return;
      const serverTitle = resolveRemoteSessionTitle(res?.titles, cid, sid);
      if (serverTitle) {
        customSessionTitle.value = serverTitle;
        remoteSessionTitleOverride.value = serverTitle;
      }
    }).catch(() => {});
  }
}

function saveCustomSessionTitle() {
  const clean = customSessionTitle.value.trim();
  const cid = connection.value || '';
  const sid = selected.value?.id || '';
  remoteSessionTitleOverride.value = clean;
  try {
    const key = sessionTitleStorageKey();
    if (key && typeof localStorage !== 'undefined') {
      if (clean) localStorage.setItem(key, clean);
      else localStorage.removeItem(key);
    }
  } catch {}
  if (typeof window !== 'undefined' && cid && sid) {
    window.dispatchEvent(new CustomEvent('bob:remote-title-changed', { detail: { connectionId: cid, sessionId: sid, title: clean } }));
  }
  if (cid && sid && typeof kernelBridge.setRemoteSessionTitle === 'function') {
    void Promise.resolve().then(() => kernelBridge.setRemoteSessionTitle(cid, sid, clean)).catch(() => {});
  }
}

function onRemoteTitleChangedEvent(event) {
  const detail = event?.detail;
  if (!detail) return;
  if ((connection.value || '') !== detail.connectionId || (selected.value?.id || '') !== detail.sessionId) return;
  const clean = String(detail.title || '').trim();
  customSessionTitle.value = clean;
  remoteSessionTitleOverride.value = clean;
}
if (typeof window !== 'undefined') window.addEventListener('bob:remote-title-changed', onRemoteTitleChangedEvent);

function sessionPrefsStorageKey() {
  const cid = connection.value || '';
  const sid = selected.value?.id || '';
  return cid && sid ? `bob.sessionModelPrefs:${cid}:${sid}` : '';
}

function loadSessionModelPrefs() {
  selectedModel.value = '';
  selectedEffort.value = '';
  loadCustomSessionTitle();
  try {
    const key = sessionPrefsStorageKey();
    if (!key || typeof localStorage === 'undefined') return;
    const raw = localStorage.getItem(key);
    if (!raw) return;
    const parsed = JSON.parse(raw);
    if (typeof parsed?.model === 'string') selectedModel.value = parsed.model;
    if (typeof parsed?.effort === 'string') selectedEffort.value = parsed.effort;
  } catch {}
}

function saveSessionModelPrefs() {
  try {
    const key = sessionPrefsStorageKey();
    if (!key || typeof localStorage === 'undefined') return;
    localStorage.setItem(key, JSON.stringify({ model: selectedModel.value, effort: selectedEffort.value }));
  } catch {}
}

const sessionHarnessKind = computed(() => {
  const sid = String(selected.value?.id || '');
  if (sid.startsWith('codex:')) return 'codex';
  if (sid.startsWith('claude-jsonl:')) return 'claude';
  if (sid.startsWith('grok:')) return 'grok';
  if (sid.startsWith('copilot:')) return 'copilot';
  if (sid.startsWith('kimi:')) return 'kimi';
  if (sid.startsWith('qoder:')) return 'qoder';
  if (sid.startsWith('zcode:')) return 'zcode';
  if (sid.startsWith('workbuddy:')) return 'workbuddy';
  if (sid.startsWith('goose:')) return 'goose';
  if (sid.startsWith('pi:')) return 'pi';
  if (sid.startsWith('agy:')) return 'agy';
  if (sid) return 'dsh';
  return '';
});

const supportsModelOverride = computed(() => ['codex', 'claude', 'grok', 'copilot', 'pi', 'dsh'].includes(sessionHarnessKind.value));
const supportsEffortOverride = computed(() => ['codex', 'claude', 'grok', 'pi', 'dsh'].includes(sessionHarnessKind.value));

const NODE_MODELS_TTL_MS = 24 * 60 * 60 * 1000;
const nodeModelsByConnection = ref({});

async function ensureNodeModels(cid) {
  if (!cid || nodeModelsByConnection.value[cid]) return;
  try {
    if (typeof localStorage !== 'undefined') {
      const raw = localStorage.getItem(`bob.nodeModels:${cid}`);
      if (raw) {
        const parsed = JSON.parse(raw);
        if (parsed?.fetchedAt && Date.now() - parsed.fetchedAt < NODE_MODELS_TTL_MS && parsed.tools && Object.keys(parsed.tools).length > 0) {
          nodeModelsByConnection.value = { ...nodeModelsByConnection.value, [cid]: parsed.tools };
          return;
        }
      }
    }
  } catch {}
  try {
    const inv = await kernelBridge.dshInventory(cid, false);
    const tools = {};
    for (const row of inv?.tools || []) {
      if (row?.id && Array.isArray(row.models) && row.models.length > 0) {
        tools[row.id] = row.models;
      }
    }
    if (Object.keys(tools).length > 0) {
      nodeModelsByConnection.value = { ...nodeModelsByConnection.value, [cid]: tools };
      try {
        if (typeof localStorage !== 'undefined') {
          localStorage.setItem(`bob.nodeModels:${cid}`, JSON.stringify({ fetchedAt: Date.now(), tools }));
        }
      } catch {}
    }
  } catch {}
}

watch([connection, supportsModelOverride], ([cid, ok]) => {
  if (cid && ok) ensureNodeModels(cid);
}, { immediate: true });

const observedSessionModel = computed(() =>
  String(history.value?.active_model || selected.value?.active_model || '').trim(),
);
const observedSessionEffort = computed(() =>
  String(history.value?.active_reasoning_effort || selected.value?.active_reasoning_effort || '').trim().toLowerCase(),
);

const modelOptions = computed(() => {
  const dynamicList = nodeModelsByConnection.value[connection.value || '']?.[sessionHarnessKind.value];
  const obs = observedSessionModel.value;
  const defaultLabel = obs
    ? t('modelNodeDefaultObserved', { model: resolveModelLabel(sessionHarnessKind.value, obs, dynamicList) })
    : t('modelNodeDefault');
  return buildHarnessModelOptions(sessionHarnessKind.value, dynamicList, defaultLabel, obs);
});

const effortOptions = computed(() => {
  const dynamicList = nodeModelsByConnection.value[connection.value || '']?.[sessionHarnessKind.value];
  const obsEff = observedSessionEffort.value;
  const defaultLabel = obsEff
    ? t('effortNodeDefaultObserved', { effort: resolveEffortLabel(obsEff, t) })
    : t('effortNodeDefault');
  return buildHarnessEffortOptions(
    sessionHarnessKind.value,
    selectedModel.value || observedSessionModel.value,
    dynamicList,
    defaultLabel,
    t,
  );
});

function onSelectSessionModel(val) {
  selectedModel.value = String(val || '');
  saveSessionModelPrefs();
}

function onSelectSessionEffort(val) {
  selectedEffort.value = String(val || '');
  saveSessionModelPrefs();
}

const composerModelPillLabel = computed(() => {
  const dynamicList = nodeModelsByConnection.value[connection.value || '']?.[sessionHarnessKind.value];
  const effModel = selectedModel.value || observedSessionModel.value;
  const effEffort = selectedEffort.value || observedSessionEffort.value;
  const parts = [];
  if (effModel) {
    parts.push(resolveModelLabel(sessionHarnessKind.value, effModel, dynamicList));
  } else {
    parts.push(t('modelNodeDefault'));
  }
  if (supportsEffortOverride.value && effEffort) {
    parts.push(resolveEffortLabel(effEffort, t));
  }
  return parts.join(' · ');
});

watch([selected, selectedModel, selectedEffort, observedSessionModel, observedSessionEffort, () => modelOptions.value, () => effortOptions.value], () => {
  if (!selected.value) {
    remoteSessionSubtitle.value = '';
    return;
  }
  const dynamicList = nodeModelsByConnection.value[connection.value || '']?.[sessionHarnessKind.value];
  const effModel = selectedModel.value || observedSessionModel.value;
  const effEffort = selectedEffort.value || observedSessionEffort.value;
  const parts = [];
  if (effModel) {
    parts.push(resolveModelLabel(sessionHarnessKind.value, effModel, dynamicList));
  }
  if (effEffort) {
    parts.push(resolveEffortLabel(effEffort, t));
  }
  remoteSessionSubtitle.value = parts.join(' · ');
}, { immediate: true });

const isSessionResumable = computed(() => Boolean(
  history.value ||
  selected.value?.resumable ||
  /^(codex|claude-jsonl|grok|copilot|kimi|qoder|zcode|workbuddy|goose|pi|agy|dsh):/.test(String(selected.value?.id || ''))
));

const attachmentsUploading = computed(() =>
  attachments.value.some(a => a.status === 'preparing' || a.status === 'uploading'),
);

const uploadProgressSummary = computed(() => {
  const list = attachments.value;
  const active = list.filter(a => a.status === 'preparing' || a.status === 'uploading');
  const totalCount = list.length;
  if (totalCount === 0) return { activeCount: 0, totalCount: 0, pct: 0 };
  const sumPct = list.reduce((sum, a) => {
    if (a.status === 'ready' || a.status === 'staged') return sum + 100;
    if (a.status === 'error') return sum;
    return sum + (Number(a.progress) || 0);
  }, 0);
  return {
    activeCount: active.length,
    totalCount,
    pct: Math.round(sumPct / totalCount),
  };
});

const queuedMessages = ref([]);
const queuedPreview = computed(() => queuePreviewText(queuedMessages.value));
const remoteQueuePaused = ref(false);
const remotePendingSteer = ref(null);
const editingRemoteQueueId = ref(null);
const editingRemoteQueueText = ref('');
let dshStoppedByUser = false;
let dshFlushAfterStop = false;
let remoteSteerDispatching = false;
let activeRemoteBusyQueueKey = null;
let prevRemoteQueueKey = '';
let serverQueueSupported = null;
const pendingAutoFlushAfterBlock = ref(false);
function parseRemoteQueueKey(key) {
  const raw = String(key || '');
  if (!raw.startsWith('bob-dsh-queue:')) return null;
  const rest = raw.slice('bob-dsh-queue:'.length);
  const sep = rest.indexOf(':');
  if (sep <= 0) return null;
  return { connectionId: rest.slice(0, sep), sessionId: rest.slice(sep + 1) };
}
function syncRemoteQueueToServer(key, items, paused) {
  if (serverQueueSupported === false || typeof kernelBridge?.dshQueueSet !== 'function') return;
  const parsed = parseRemoteQueueKey(key);
  if (!parsed) return;
  const sameActive = key === remoteQueueKey();
  void kernelBridge
    .dshQueueSet({
      connectionId: parsed.connectionId,
      sessionId: parsed.sessionId,
      items: Array.isArray(items) ? items : [],
      paused: Boolean(paused) && Array.isArray(items) && items.length > 0,
      model: sameActive ? (selectedModel.value || null) : null,
      reasoningEffort: sameActive ? (selectedEffort.value || null) : null,
      approvalMode: sameActive && supportsApprovalMode.value ? effectiveApprovalMode.value : null,
      workspace: sameActive ? (selected.value?.workspace || history.value?.workspace || null) : null,
    })
    .then(() => {
      serverQueueSupported = true;
    })
    .catch(err => {
      const msg = String(err?.message || err || '');
      if (msg.includes('UNKNOWN_COMMAND') || msg.includes('HTTP_404')) {
        serverQueueSupported = false;
      }
    });
}
async function syncRemoteQueueFromServer(g, cid, sid) {
  if (serverQueueSupported === false || typeof kernelBridge?.dshQueueGet !== 'function') return;
  if (!cid || !sid) return;
  const key = remoteQueueKey(cid, sid);
  try {
    const res = await kernelBridge.dshQueueGet(cid, sid);
    if (g !== generation || disposed || remoteQueueKey() !== key) return;
    serverQueueSupported = true;
    const srvItems = Array.isArray(res?.items) ? res.items : [];
    const srvPaused = Boolean(res?.paused) && srvItems.length > 0;
    const lastDispatchedAt = Number(res?.last_dispatched_at || 0);
    if (srvItems.length > 0) {
      queuedMessages.value = srvItems;
      remoteQueuePaused.value = srvPaused;
      _saveQueueState(key, { items: srvItems, paused: srvPaused });
      return;
    }
    if (queuedMessages.value.length > 0 && lastDispatchedAt > 0) {
      const newestLocal = queuedMessages.value.reduce((m, it) => Math.max(m, Number(it?.createdAt || 0)), 0);
      if (lastDispatchedAt >= newestLocal) {
        queuedMessages.value = [];
        remoteQueuePaused.value = false;
        pendingAutoFlushAfterBlock.value = false;
        _saveQueueState(key, { items: [], paused: false });
        if (res?.last_dispatched_request_id && !awaitingReply.value) {
          awaitingReply.value = res.last_dispatched_request_id;
        }
        if (!busy.value) void refresh();
        void refreshNativeEvents();
      }
    }
  } catch (err) {
    const msg = String(err?.message || err || '');
    if (msg.includes('UNKNOWN_COMMAND') || msg.includes('HTTP_404')) {
      serverQueueSupported = false;
    }
  }
}
function _loadQueueState(key) {
  if (typeof loadQueueState === 'function') return loadQueueState(key);
  const items = loadQueuedMessages(key);
  return { items, paused: false };
}
function _saveQueueState(key, state) {
  if (typeof saveQueueState === 'function') {
    saveQueueState(key, state);
    return;
  }
  saveQueuedMessages(key, Array.isArray(state?.items) ? state.items : []);
}
function _insertQueuedAt(list, item, index = 0) {
  if (typeof insertQueuedMessageAt === 'function') return insertQueuedMessageAt(list, item, index);
  const prev = Array.isArray(list) ? list : [];
  if (!item || typeof item !== 'object') return [...prev];
  const withoutDup = prev.filter(x => x?.id !== item.id);
  const idx = Math.max(0, Math.min(Number.isFinite(index) ? index : 0, withoutDup.length));
  return [...withoutDup.slice(0, idx), item, ...withoutDup.slice(idx)];
}
function _prependQueued(currentList, failedItems) {
  if (typeof prependQueuedMessages === 'function') return prependQueuedMessages(currentList, failedItems);
  const seen = new Set();
  const out = [];
  for (const item of [...(Array.isArray(failedItems) ? failedItems : []), ...(Array.isArray(currentList) ? currentList : [])]) {
    if (!item || !item.id || seen.has(item.id)) continue;
    seen.add(item.id);
    out.push(item);
  }
  return out;
}
function _takeQueued(list, id) {
  if (typeof takeQueuedMessage === 'function') return takeQueuedMessage(list, id);
  const arr = Array.isArray(list) ? list : [];
  const idx = arr.findIndex(x => x?.id === id);
  return idx < 0 ? { item: null, rest: [...arr] } : { item: arr[idx], rest: [...arr.slice(0, idx), ...arr.slice(idx + 1)] };
}
function _updateQueued(list, id, text) {
  if (typeof updateQueuedMessage === 'function') return updateQueuedMessage(list, id, text);
  const trimmed = String(text ?? '').trim();
  return (Array.isArray(list) ? list : []).flatMap(x => {
    if (x?.id !== id) return [x];
    if (!trimmed && !(Array.isArray(x.attachments) && x.attachments.length)) return [];
    return [{ ...x, text: trimmed }];
  });
}
function _removeQueued(list, id) {
  if (typeof removeQueuedMessage === 'function') return removeQueuedMessage(list, id);
  return (Array.isArray(list) ? list : []).filter(x => x?.id !== id);
}
function _buildSteerPrompt(text, opts) {
  if (typeof buildSteerContinuationPrompt === 'function') return buildSteerContinuationPrompt(text, opts);
  return String(text ?? '').trim();
}
function remoteQueueKey(cid = connection.value, sid = selected.value?.id) {
  const c = cid || '';
  const s = sid || '';
  return c && s ? `bob-dsh-queue:${c}:${s}` : '';
}
function persistRemoteQueue(
  key = remoteQueueKey(),
  items = queuedMessages.value,
  paused = remoteQueuePaused.value,
  options = {},
) {
  if (key) {
    _saveQueueState(key, { items, paused });
    if (options?.syncServer !== false) {
      syncRemoteQueueToServer(key, items, paused);
    }
  }
}
function restoreItemToRemoteQueue(targetKey, item, originalIndex = 0) {
  if (!targetKey || !item) return;
  const cleanItem = {
    id: item.id,
    text: item.text,
    attachments: Array.isArray(item.attachments) ? item.attachments : [],
    createdAt: Number(item.createdAt) || Date.now(),
  };
  if (targetKey === remoteQueueKey()) {
    queuedMessages.value = _insertQueuedAt(queuedMessages.value, cleanItem, originalIndex);
    remoteQueuePaused.value = queuedMessages.value.length > 0;
    persistRemoteQueue(targetKey, queuedMessages.value, remoteQueuePaused.value);
    return;
  }
  const existing = _loadQueueState(targetKey);
  const restored = _insertQueuedAt(existing.items, cleanItem, originalIndex);
  _saveQueueState(targetKey, { items: restored, paused: true });
}
function restoreBatchToRemoteQueue(targetKey, failedItems) {
  if (!targetKey || !Array.isArray(failedItems) || failedItems.length === 0) return;
  if (targetKey === remoteQueueKey()) {
    queuedMessages.value = _prependQueued(queuedMessages.value, failedItems);
    remoteQueuePaused.value = queuedMessages.value.length > 0;
    persistRemoteQueue(targetKey, queuedMessages.value, remoteQueuePaused.value);
    return;
  }
  const existing = _loadQueueState(targetKey);
  const merged = _prependQueued(existing.items, failedItems);
  _saveQueueState(targetKey, { items: merged, paused: true });
}
function flushPendingRemoteSteerOnUnmount() {
  if (!remotePendingSteer.value) return;
  const orphan = remotePendingSteer.value;
  remotePendingSteer.value = null;
  const targetKey = orphan.targetQueueKey || remoteQueueKey();
  if (!targetKey) return;
  const existing = _loadQueueState(targetKey);
  const restored = _insertQueuedAt(
    existing.items,
    {
      id: orphan.id,
      text: orphan.text,
      attachments: Array.isArray(orphan.attachments) ? orphan.attachments : [],
      createdAt: Number(orphan.createdAt) || Date.now(),
    },
    orphan.originalIndex ?? 0,
  );
  _saveQueueState(targetKey, { items: restored, paused: true });
}
function isRemoteQueueDispatchBlocked() {
  return Boolean(
    pending.value ||
      sending.value ||
      nativeUnresolved.value ||
      dshQuestionBlocking.value ||
      dshStop.value ||
      syncStatus.value === 'offline_cached',
  );
}
const isRemoteQueueBlocked = computed(() => isRemoteQueueDispatchBlocked());

const sendDisabledReason = computed(() => {
  if (attachmentsUploading.value) return t('sendDisabledUploading');
  if (history.value?.execution_enabled === false || selected.value?.execution_enabled === false) return t('toolPolicyDisabled');
  if (isClaudeRemoteControl.value) return t('claudeRemoteControlTitle');
  if (pending.value) return t('sendDisabledPending');
  if (nativeUnresolved.value) return t('nativeExecutionUnconfirmed');
  if (dshQuestionBlocking.value) return t('dshQuestionWaiting');
  if (!isSessionResumable.value) return t('sendDisabledLoadingHistory');
  return '';
});
async function confirmPermissionElevation(){
  if(!selected.value||switchingPermissionMode.value)return;
  if(isDshNativeSession.value){
    await applyDshPermissionMode('full_auto',true);
    return;
  }
  const key=currentSessionKey();
  sessionApprovalOverrides.value={...sessionApprovalOverrides.value,[key]:'full_auto'};
  approvalMode.value='full_auto';
  pendingPermissionElevation.value=null;
  notice.value=t('permissionElevateAppliedNative');
}
function cancelPermissionElevation(){
  pendingPermissionElevation.value=null;
}
const nodeActivity=ref(null),awaitingReply=ref(null),replying=ref(false);let activityChecked=0;
const isRemoteBusy = computed(() =>
  Boolean(
    sending.value ||
      replying.value ||
      awaitingReply.value ||
      nodeActivity.value?.running === true,
  ),
);
const syncStatus=ref(''),hasNewMessages=ref(false),copiedSeq=ref(null),streamSeq=ref(null),rodIndex=ref(0);let syncTimer,copyTimer,rodTimer;
const rodFrames=['|','/','-','\\'],stripDots=s=>String(s??'').replace(/\s*(?:…|\.{2,})\s*$/,'');
const rodFrame=computed(()=>`\u2060${rodFrames[rodIndex.value%rodFrames.length]}\u2060`);
const isSpinning=computed(()=>Boolean(busy.value||sending.value||replying.value||awaitingReply.value||nodeActivity.value?.running||syncStatus.value==='checking'||syncStatus.value==='syncing'));
function updateRodTicker(){
 if(typeof setInterval!=='function')return;
 if(isSpinning.value&&!rodTimer){rodTimer=setInterval(()=>{rodIndex.value=(rodIndex.value+1)%rodFrames.length;},120);}
 else if(!isSpinning.value&&rodTimer){if(typeof clearInterval==='function')clearInterval(rodTimer);rodTimer=null;}
}
watch(isSpinning,updateRodTicker);
let syncPulseTimer;
function emitTopbarPhase(overridePhase){
 const fn=globalThis.__bobSetRemoteSyncPhase;if(typeof fn!=='function')return;
 if(overridePhase){fn(overridePhase);return;}
 if(!selected.value){fn('');return;}
 if(syncStatus.value==='offline_cached'){fn('offline');return;}
 if(syncStatus.value==='syncing'||sending.value||replying.value||nodeActivity.value?.running){fn('syncing');return;}
 if(syncStatus.value==='checking'||(busy.value&&!history.value)){fn('checking');return;}
 fn('synced');
}
watch([syncStatus,sending,replying,()=>nodeActivity.value?.running,busy],()=>emitTopbarPhase());
const dshLiveState=ref(null);let dshLiveTimer,dshReadCursor=-1;
const isNativeId=id=>/^(agy|claude-jsonl|grok|codex|pi):/.test(id||'');
const dshQuestionView=ref(null);
const answeredDshCallIds=ref({});
const dshQuestionDrafts=ref({});
const dshQuestionBusy=ref({});
const dshQuestionErrors=ref({});
let checkedDshQuestions=false;
const dshQuestions=computed(()=> (dshQuestionView.value?.pending_questions||[]).filter(q=>q&&!answeredDshCallIds.value[q.call_id]));
const dshQuestionBlocking=computed(()=>dshQuestions.value.some(q=>q.state==='open'));
const dshQuestionSource=computed(()=>{
 try{const url=new URL(dshQuestionView.value?.question_source);return url.protocol==='https:'&&!url.username&&!url.password&&!url.search&&!url.hash&&url.pathname==='/'?url.href:null;}
 catch{return null;}
});
function observeDshQuestions(page){
 if(!Array.isArray(page.pending_questions)||page.cursor<(dshQuestionView.value?.cursor??-1))return;
 const present=new Set(page.pending_questions.map(q=>q?.call_id).filter(Boolean));
 const nextAnswered={};
 for(const key of Object.keys(answeredDshCallIds.value)){if(present.has(key))nextAnswered[key]=true;}
 answeredDshCallIds.value=nextAnswered;
 dshQuestionView.value={cursor:page.cursor,pending_questions:page.pending_questions,question_source:page.question_source};
}
function dshAnswerKey(callId,questionId){return `${callId}\u0000${questionId}`;}
function canAnswerDshRequest(request){
 return Boolean(request&&typeof request.call_id==='string'&&request.call_id&&Array.isArray(request.questions)&&request.questions.length>0&&request.questions.every(q=>q&&typeof q.id==='string'&&q.id.trim().length>0)&&typeof kernelBridge.dshAnswer==='function');
}
function getDshAnswerDraft(callId,questionId){
 const entry=dshQuestionDrafts.value[dshAnswerKey(callId,questionId)];
 return {selected:Array.isArray(entry?.selected)?entry.selected:[],custom:typeof entry?.custom==='string'?entry.custom:''};
}
function isDshOptionSelected(callId,questionId,label){
 return getDshAnswerDraft(callId,questionId).selected.includes(label);
}
function toggleDshOption(request,item,label){
 if(!request?.call_id||!item?.id||dshQuestionBusy.value[request.call_id])return;
 const key=dshAnswerKey(request.call_id,item.id);
 const cur=getDshAnswerDraft(request.call_id,item.id);
 const exists=cur.selected.includes(label);
 const nextSelected=item.multi_select
  ?(exists?cur.selected.filter(v=>v!==label):[...cur.selected,label])
  :(exists?[]:[label]);
 dshQuestionDrafts.value={...dshQuestionDrafts.value,[key]:{...cur,selected:nextSelected}};
 if(dshQuestionErrors.value[request.call_id]){const nextErr={...dshQuestionErrors.value};delete nextErr[request.call_id];dshQuestionErrors.value=nextErr;}
}
function setDshCustomAnswer(request,item,value){
 if(!request?.call_id||!item?.id||dshQuestionBusy.value[request.call_id])return;
 const key=dshAnswerKey(request.call_id,item.id);
 const cur=getDshAnswerDraft(request.call_id,item.id);
 dshQuestionDrafts.value={...dshQuestionDrafts.value,[key]:{...cur,custom:String(value??'')}};
 if(dshQuestionErrors.value[request.call_id]){const nextErr={...dshQuestionErrors.value};delete nextErr[request.call_id];dshQuestionErrors.value=nextErr;}
}
function canSubmitDshQuestion(request){
 if(!canAnswerDshRequest(request)||dshQuestionBusy.value[request.call_id])return false;
 return request.questions.every(item=>{
  const entry=getDshAnswerDraft(request.call_id,item.id);
  return entry.selected.length>0||entry.custom.trim().length>0;
 });
}
function buildDshAnswersPayload(request){
 return request.questions.map(item=>{
  const entry=getDshAnswerDraft(request.call_id,item.id);
  const out={id:item.id,selected:[...entry.selected]};
  const custom=entry.custom.trim();
  if(custom)out.custom=custom;
  return out;
 });
}
async function submitDshQuestion(request){
 const id=selected.value?.id,cid=connection.value,g=generation;
 if(!id||!request?.call_id||dshQuestionBusy.value[request.call_id]||!canSubmitDshQuestion(request))return;
 const callId=request.call_id;
 const answers=buildDshAnswersPayload(request);
 let shouldRefresh=false;
 dshQuestionBusy.value={...dshQuestionBusy.value,[callId]:true};
 if(dshQuestionErrors.value[callId]){const nextErr={...dshQuestionErrors.value};delete nextErr[callId];dshQuestionErrors.value=nextErr;}
 try{
  await kernelBridge.dshAnswer(cid,id,callId,answers);
  if(g!==generation||disposed)return;
  answeredDshCallIds.value={...answeredDshCallIds.value,[callId]:true};
  const nextDrafts={...dshQuestionDrafts.value};
  const prefix=`${callId}\u0000`;
  for(const key of Object.keys(nextDrafts)){if(key.startsWith(prefix))delete nextDrafts[key];}
  dshQuestionDrafts.value=nextDrafts;
  notice.value=t('dshQuestionSubmitted');
  checkedDshQuestions=false;
  shouldRefresh=true;
 }catch(e){
  if(g!==generation||disposed)return;
  const raw=String(e?.message||e||'');
  if(raw.includes('REPLY_QUEUED')){
   answeredDshCallIds.value={...answeredDshCallIds.value,[callId]:true};
   notice.value=t('dshQuestionSubmitted');
   checkedDshQuestions=false;
   shouldRefresh=true;
  }else if(raw.includes('DSH_QUESTION_EXPIRED')){
   dshQuestionErrors.value={...dshQuestionErrors.value,[callId]:t('dshQuestionExpired')};
   checkedDshQuestions=false;
   shouldRefresh=true;
  }else{
   dshQuestionErrors.value={...dshQuestionErrors.value,[callId]:typeof fault==='function'?fault(e):raw};
  }
 }finally{
  if(!disposed){
   const nextBusy={...dshQuestionBusy.value};delete nextBusy[callId];dshQuestionBusy.value=nextBusy;
  }
 }
 if(shouldRefresh&&g===generation&&!disposed)await refresh();
}
const dshLiveMessages=computed(()=> (dshLiveState.value?.messages||[]).filter(m=>m.text&&(m.active||!Number.isSafeInteger(m.sequence)||m.sequence>(history.value?.cursor??-1))));
async function refreshDshLive(){
 const g=generation,id=selected.value?.id,cid=connection.value;
 if(!id||isNativeId(id)||disposed||!kernelBridge.dshLive)return;
 try{
  const page=await kernelBridge.dshLive(cid,id);
  if(g!==generation||disposed)return;
  if(page.address?.session_id!==id||page.address?.connection_id!==cid||!Array.isArray(page.messages)||!Number.isSafeInteger(page.cursor))throw Error('DSH_IDENTITY_MISMATCH');
  const el=reader.value,follow=el&&el.scrollHeight-el.scrollTop-el.clientHeight<80;
  const changed=JSON.stringify(page.messages)!==JSON.stringify(dshLiveState.value?.messages||[]);
  if(page.status==='live')dshLiveState.value=page;
  else dshLiveState.value={...page,messages:(dshLiveState.value?.messages||[]).map(m=>({...m,active:false}))};
  replying.value=page.status==='live'&&page.active===true;
  const latest=Math.max(page.cursor,...page.messages.map(m=>Number.isSafeInteger(m.sequence)?m.sequence:-1));
  if(history.value&&latest>history.value.cursor&&latest>dshReadCursor&&!busy.value&&!loadingOlder.value&&!preview.value){dshReadCursor=latest;void refresh();}
  await nextTick();
  if(g!==generation||disposed)return;
  if(changed&&!preview.value){if(follow&&chatScroll.following)scrollToBottom();else hasNewMessages.value=true;}
 }catch(e){if(g===generation&&!disposed){dshLiveState.value={...(dshLiveState.value||{}),status:'reconnecting',messages:(dshLiveState.value?.messages||[]).map(m=>({...m,active:false}))};replying.value=false;}}
 finally{if(g===generation&&!disposed)dshLiveTimer=setTimeout(refreshDshLive,dshLiveState.value?.status==='live'?1000:3000);}
}
const cancelRequest=ref(null),cancelBusy=ref(false);
const dshStop=ref(null);
let dshStopTimer;
let dshStopTargetRequestId=null;
const canStopDsh=computed(()=>!!selected.value&&!isNativeId(selected.value.id)&&
 (dshStop.value!==null||(syncStatus.value!=='offline_cached'&&
 (dshQuestionBlocking.value||nodeActivity.value?.running===true||replying.value||Boolean(awaitingReply.value)))));
function resetDshStop(){clearTimeout(dshStopTimer);dshStop.value=null;dshStopTargetRequestId=null;}
function settleDshIdle(){
 const targetReq=dshStopTargetRequestId;
 resetDshStop();replying.value=false;
 if(targetReq&&awaitingReply.value===targetReq)awaitingReply.value=null;
 nodeActivity.value={running:false,at:Date.now()};
 notice.value=t('dshStopIdle');
}
async function stopDsh(opts={}){
 const id=selected.value?.id,cid=connection.value,g=generation;
 if(!id||!canStopDsh.value||dshStop.value||sending.value)return;
 if(opts?.forSteer!==true&&opts?.keepQueueStopped!==false){
  dshStoppedByUser=true;
  if(remotePendingSteer.value){
   const orphan=remotePendingSteer.value;
   remotePendingSteer.value=null;
   restoreItemToRemoteQueue(orphan.targetQueueKey||remoteQueueKey(),orphan,orphan.originalIndex??0);
  }
  remoteQueuePaused.value=queuedMessages.value.length>0;
  persistRemoteQueue();
 }else if(opts?.forSteer===true){
  dshStoppedByUser=true;
  remoteQueuePaused.value=queuedMessages.value.length>0;
  persistRemoteQueue();
 }
 dshStopTargetRequestId=awaitingReply.value||null;
 dshStop.value={checking:false};notice.value='';
 try{
  const result=await kernelBridge.dshCancel(cid,id);
  if(g!==generation||disposed)return;
  if(result.address?.session_id!==id||result.address?.connection_id!==cid)throw Error('DSH_IDENTITY_MISMATCH');
  if(result.status==='idle'){settleDshIdle();return;}
  if(result.status!=='cancel_requested')throw Error('DSH_CANCEL_UNCONFIRMED');
  dshStop.value={checking:true};activityChecked=0;notice.value=t('dshStopChecking');
  dshStopTimer=setTimeout(()=>{if(g===generation&&dshStop.value){resetDshStop();notice.value=t('dshStopUnconfirmed');}},30000);
 }catch{if(g===generation&&!disposed){resetDshStop();notice.value=t('dshStopUnconfirmed');}}
 finally{if(g===generation&&!disposed)void refresh();}
}
const cancellableRequest=computed(()=>/^(codex|pi|agy|claude-jsonl|grok):/.test(selected.value?.id||'')?Object.entries(nativeDrafts.value).find(([,v])=>v.active&&v.cancelSupported)?.[0]:null);
async function cancelNative(opts={}){
 const rid=cancellableRequest.value,g=generation;if(!rid||cancelBusy.value||cancelRequest.value===rid)return;
 if(opts?.forSteer!==true&&opts?.keepQueueStopped!==false){
  dshStoppedByUser=true;
  if(remotePendingSteer.value){
   const orphan=remotePendingSteer.value;
   remotePendingSteer.value=null;
   restoreItemToRemoteQueue(orphan.targetQueueKey||remoteQueueKey(),orphan,orphan.originalIndex??0);
  }
  remoteQueuePaused.value=queuedMessages.value.length>0;
  persistRemoteQueue();
 }else if(opts?.forSteer===true){
  dshStoppedByUser=true;
  remoteQueuePaused.value=queuedMessages.value.length>0;
  persistRemoteQueue();
 }
 cancelBusy.value=true;
 try{const result=await kernelBridge.nativeCancel(connection.value,selected.value.id,rid);
  if(g!==generation)return;
  if(result.request_id!==rid||result.session_id!==selected.value.id)throw Error('HARNESS_IDENTITY_UNCONFIRMED');
  cancelRequest.value=result.status==='cancel_requested'?rid:null;
  if(result.status==='cancelled'){
   if(awaitingReply.value===rid)awaitingReply.value=null;
   const cur=nativeDrafts.value[rid];
   if(cur){nativeDrafts.value={...nativeDrafts.value,[rid]:{...cur,active:false,terminal:true,status:'cancelled'}};}
   replying.value=Object.values(nativeDrafts.value).some(v=>v?.active===true);
  }
  notice.value=t(result.status==='cancelled'?'nativeCancelled':result.status==='completed'?'dshSyncCompleted':'nativeCancelPending');
 }catch{if(g===generation)notice.value=t('nativeCancelUnconfirmed');}
 finally{cancelBusy.value=false;}
}
const nativeDrafts=ref({});
const acknowledgedUnknownIds=ref({});
function ackUnknownStorageKey(){const cid=connection.value||'',sid=selected.value?.id||'';return cid&&sid?`bob.ackUnknown:${cid}:${sid}`:'';}
function loadAckUnknownIds(){acknowledgedUnknownIds.value={};try{const k=ackUnknownStorageKey();if(!k||typeof localStorage==='undefined')return;const raw=localStorage.getItem(k);if(raw){const arr=JSON.parse(raw);if(Array.isArray(arr)){const m={};for(const id of arr)m[id]=true;acknowledgedUnknownIds.value=m;}}}catch{}}
async function dismissNativeUnresolved(){
  const next={...acknowledgedUnknownIds.value};
  for(const [k,v] of Object.entries(nativeDrafts.value)){if(v?.status==='unknown')next[k]=true;}
  for(const v of (history.value?.request_results||[])){if(v?.status==='unknown'&&v.request_id)next[v.request_id]=true;}
  acknowledgedUnknownIds.value=next;
  try{const k=ackUnknownStorageKey();if(k&&typeof localStorage!=='undefined')localStorage.setItem(k,JSON.stringify(Object.keys(next)));}catch{}
  if(connection.value&&selected.value?.id&&typeof kernelBridge.nativeAcknowledgeUnknown==='function'){
    try{await kernelBridge.nativeAcknowledgeUnknown(connection.value,selected.value.id);}catch{}
    void refresh();void refreshNativeEvents();
  }
}
const nativeFailureText=computed(()=>{const rows=history.value?.request_results||[];const latest=[...rows].sort((a,b)=>(b.observed_at||0)-(a.observed_at||0))[0];if(!latest||!['error','not_accepted'].includes(latest.status))return '';const code=latest.error_code||'HARNESS_FAILED';return t(code==='HARNESS_SESSION_BUSY'?'nativeSessionWriterBusy':code==='HARNESS_STREAM_DISCONNECTED'?'nativeStreamDisconnected':'nativeExecutionFailed')+' · '+code;});
const nativeUnresolved=computed(()=>{
  const ack=acknowledgedUnknownIds.value;
  const rows=history.value?.request_results||[];
  const latestRowSettled=rows.filter(v=>['completed','cancelled','error'].includes(v.status)).reduce((m,v)=>Math.max(m,v.observed_at||0),0);
  const latestDraftSettled=Object.values(nativeDrafts.value).filter(v=>v?.terminal).reduce((m,v)=>Math.max(m,v.timestamp||0),0);
  const latestSettledAt=Math.max(latestRowSettled,latestDraftSettled);
  const draftUnknown=Object.entries(nativeDrafts.value).some(([k,v])=>!k.startsWith('external-codex-')&&v.status==='unknown'&&!ack[k]&&(v.timestamp||0)>=latestSettledAt);
  if(draftUnknown)return true;
  return rows.some(v=>v.status==='unknown'&&!ack[v.request_id]&&(v.observed_at||0)>=latestSettledAt);
});const isExternalCodexWaitingApproval=computed(()=>Object.entries(nativeDrafts.value).some(([k,v])=>k.startsWith('external-codex-')&&(v.activity?.approvals||[]).some(a=>a.status==='pending')));const isExternalCodexRunning=computed(()=>Object.entries(nativeDrafts.value).some(([k,v])=>k.startsWith('external-codex-')&&v.active));let nativeCursor=0,nativeEpoch='',nativeTimer,nativeMore=false;
async function refreshNativeEvents(){
 const g=generation,id=selected.value?.id;
 nativeMore=false;
 if(!id||! /^(agy|claude-jsonl|grok|codex|pi):/.test(id)||disposed)return;
 try{
  const page=await kernelBridge.nativeEvents(connection.value,id,nativeCursor,nativeEpoch);
  if(g!==generation||disposed||page.session_id!==id)return;
  const el=reader.value,follow=el&&el.scrollHeight-el.scrollTop-el.clientHeight<80;
  if(page.reset){
   if(!Number.isSafeInteger(page.cursor)||typeof page.epoch!=='string'||!Array.isArray(page.snapshots)||page.snapshots.some(v=>v.session_id!==id))throw Error('HARNESS_EVENTS_INVALID');
   const restored={};cancelRequest.value=null;
   for(const v of page.snapshots){
    restored[v.request_id]={status:v.status,activity:v.activity||null,text:v.text||'',unconfirmed:v.status==='unknown'&&v.code==='HARNESS_EXTERNAL_TURN_UNCONFIRMED',timestamp:v.observed_at,active:['accepted','running'].includes(v.status),completed:v.status==='completed',terminal:['completed','cancelled','error'].includes(v.status),cancelSupported:v.cancel_supported===true};
    if(v.cancel_pending)cancelRequest.value=v.request_id;
    if(v.request_id===awaitingReply.value&&['completed','cancelled','error'].includes(v.status))awaitingReply.value=null;
   }
   nativeDrafts.value=restored;nativeCursor=page.cursor;nativeEpoch=page.epoch;
   replying.value=Object.values(restored).some(v=>v.active);
   const matchedInitial=Boolean(selected.value?.initialRequestId&&restored[selected.value.initialRequestId]?.active);
   if(!matchedInitial)notice.value=t(page.snapshot_incomplete?'nativeRecoveryPartial':'nativeRecoveryRestored');
   if(page.history_required&&!busy.value&&!loadingOlder.value&&!preview.value)void refresh();
  }else if(page.epoch){
   if(nativeEpoch&&page.epoch!==nativeEpoch)throw Error('HARNESS_EVENTS_EPOCH_CHANGED');
   nativeEpoch=page.epoch;
  }
  for(const event of page.events||[]){
   if(event.sequence<=nativeCursor||event.session_id!==id)continue;
   nativeCursor=event.sequence;
   const rid=event.request_id;
   const settled=(history.value?.request_results||[]).find(r=>r.request_id===rid)?.status;
   if(settled==='completed'||(['error','not_accepted','cancelled'].includes(settled)&&rid!==awaitingReply.value)){
    const retained=settleNativeActivity(nativeDrafts.value[rid]||{timestamp:event.observed_at},settled,event.kind==='activity_snapshot'?event.payload.activity:undefined);
    if(retained)retained.status=settled;
    const next={...nativeDrafts.value};if(retained)next[rid]=retained;else delete next[rid];nativeDrafts.value=next;
    if(rid===awaitingReply.value){awaitingReply.value=null;replying.value=false;}
    continue;
   }
   const current=nativeDrafts.value[rid]||{text:'',timestamp:event.observed_at};
   if(['accepted','running','completed','cancelled','error','unknown'].includes(event.kind))current.status=event.kind;
   if(current.terminal&&!['message_snapshot','activity_snapshot'].includes(event.kind))continue;
   if(['accepted','running','completed'].includes(event.kind))current.unconfirmed=false;
   if(event.kind==='unknown'&&event.payload?.code==='HARNESS_EXTERNAL_TURN_UNCONFIRMED')current.unconfirmed=true;
   if(event.kind==='activity_snapshot')current.activity=current.terminal?unconfirmActivity(event.payload.activity):event.payload.activity||null;
   if(event.kind==='accepted')current.cancelSupported=event.payload.cancel_supported===true;
    if(event.kind==='text_delta')current.text+=event.payload.text||'';
   if(event.kind==='message_snapshot')current.text=event.payload.text||'';
    if(event.kind==='cancel_requested'){cancelRequest.value=rid;notice.value=t('nativeCancelPending');}
   if(['accepted','running','text_delta'].includes(event.kind)){current.active=true;replying.value=true;}
   if(['completed','error','cancelled','unknown'].includes(event.kind)){
    current.active=false;current.terminal=['completed','cancelled','error'].includes(event.kind);replying.value=false;
    current.activity=unconfirmActivity(current.activity);
     if(cancelRequest.value===rid){cancelRequest.value=null;notice.value=t(event.kind==='cancelled'?'nativeCancelled':event.kind==='completed'?'dshSyncCompleted':'nativeCancelUnconfirmed');}
    if(awaitingReply.value===rid)awaitingReply.value=null;
    if(event.kind==='error'||(event.kind==='unknown'&&!rid.startsWith('external-codex-')))error.value=t('nativeExecutionFailed')+' · '+String(event.payload.code||'HARNESS_FAILED');
    if(event.kind==='completed'){
      current.completed=true;error.value='';
      activityChecked=0;
      if(nodeActivity.value?.running===true && !Object.entries(nativeDrafts.value).some(([k,v])=>k!==rid&&v?.active===true)){
        nodeActivity.value={running:false,at:Date.now()};
      }
      if(!busy.value&&!loadingOlder.value&&!preview.value)void refresh();
    }
   }
   nativeDrafts.value={...nativeDrafts.value,[rid]:current};
  }
   if(Number.isSafeInteger(page.cursor))nativeCursor=Math.max(nativeCursor,page.cursor);
   nativeMore=page.has_more===true;
   if(page.external_live && page.external_live!=='live'){
    let touched=false;const next={...nativeDrafts.value};
    for(const [key,value] of Object.entries(next))if(key.startsWith('external-codex-')&&value.active){next[key]={...value,active:false,activity:unconfirmActivity(value.activity)};touched=true;}
    if(touched){nativeDrafts.value=next;replying.value=Object.values(next).some(v=>v.active);}
   }
   // History can settle a request before its terminal event reaches this poll.
   // Derive the indicator from all retained executions, including empty replies.
   replying.value=Object.values(nativeDrafts.value).some(v=>v.active===true);
   if(pendingDecision.value){
    const record=nativeDrafts.value[pendingDecision.value.request];
    const approval=record?.activity?.approvals?.find(v=>v.permission_id===pendingDecision.value.permission);
    if(approval&& !['pending','queued'].includes(approval.status)){
     notice.value=t(approval.status==='denied'?'nativeApprovalDenied':approval.status==='approved'?'nativeApprovalApproved':'nativeApprovalUnconfirmed');
     pendingDecision.value=null;
    }
   }
   if(globalThis.__bobApprovalNotifications?.notifyPendingApproval){
    for(const entry of pendingNativeApprovals.value){
     const ttlText=t('nativeApprovalRemainingMin',{minutes:remainingBarMinutes(entry.approval)});
     const rawTitle=entry.approval.title==='AskUserQuestion'?t('nativeQuestionTitle'):(entry.approval.title||t('nativeApprovalLocal'));
     void globalThis.__bobApprovalNotifications.notifyPendingApproval({
      id:entry.approval.permission_id,
      title:t('approvalNotifyPushTitle'),
      body:`${rawTitle} (${ttlText})`,
     });
    }
   }
   await nextTick();if(follow&&chatScroll.following&&g===generation)scrollToBottom();
 }catch(e){if(g===generation){syncStatus.value='offline_cached';nativeEpoch='';replying.value=false;nativeDrafts.value=Object.fromEntries(Object.entries(nativeDrafts.value).map(([k,v])=>[k,{...v,active:false,activity:unconfirmActivity(v.activity)}]));}}
 finally{if(g===generation&&!disposed)nativeTimer=setTimeout(refreshNativeEvents,nativeMore?0:replying.value||awaitingReply.value?400:5000);}
}
// A live turn can contain several assistant records separated by tool output.
// Compare ordered paragraphs within one user-bounded run, never across turns.
function nativeTextInHistory(text){
 return isNativeTextInHistory(text, history.value?.messages||[]);
}
const nativeActivities=computed(()=>{
 const ordered=orderedNativeActivities(nativeDrafts.value);
 if(!ordered.length)return ordered;
 const now=Date.now();
 const liveOrWaiting=ordered.filter(({id,activity})=>{
  const rec=nativeDrafts.value[id];
  const isActive=rec?.active===true&&!rec?.terminal;
  const hasActionable=(activity?.approvals||[]).some(a=>isActionableNativeApproval(a,now));
  return isActive||hasActionable;
 });
 if(liveOrWaiting.length){
  const ownedLive=liveOrWaiting.filter(({id})=>!String(id||'').startsWith('external-codex-'));
  return ownedLive.length?ownedLive:liveOrWaiting;
 }
 const owned=ordered.filter(({id})=>!String(id||'').startsWith('external-codex-'));
 return (owned.length?owned:ordered).slice(-1);
});
function isActionableNativeApproval(approval,now=Date.now()){
 return Boolean(
  approval?.actionable===true&&
  approval?.status==='pending'&&
  typeof approval?.permission_id==='string'&&
  approval.permission_id.length>0&&
  Number.isFinite(approval?.expires_at)&&
  approval.expires_at>now
 );
}
const pendingNativeApprovals=computed(()=>{
 const now=Date.now();
 const out=[];
 for(const record of nativeActivities.value){
  for(const approval of record.activity?.approvals||[]){
   if(isActionableNativeApproval(approval,now)){
    out.push({requestId:record.id,approval});
   }
  }
 }
 return out;
});
const approvalNotifyPermission=ref(
 globalThis.__bobApprovalNotifications?.getApprovalNotificationState?.()?.permission||'unsupported'
);
async function enableApprovalAlerts(){
 const helper=globalThis.__bobApprovalNotifications;
 if(!helper?.enableApprovalNotifications)return;
 const res=await helper.enableApprovalNotifications(kernelBridge);
 approvalNotifyPermission.value=res?.state?.permission||approvalNotifyPermission.value;
}
function isQuestionApproval(approval){
 if(!approval)return false;
 if(approval.title==='AskUserQuestion')return true;
 const raw=String(approval.detail||'').trim();
 if(!raw)return false;
 try{
  const parsed=JSON.parse(raw);
  return Array.isArray(parsed?.questions)||Array.isArray(parsed?.input?.questions);
 }catch{return false;}
}
function formatBarApprovalDetail(approval){
 const raw=String(approval?.detail||'').trim();
 if(!raw)return '';
 try{
  const parsed=JSON.parse(raw);
  const qs=Array.isArray(parsed?.questions)?parsed.questions:(Array.isArray(parsed?.input?.questions)?parsed.input.questions:null);
  if(qs&&qs.length>0){
   const q0=qs[0]||{};
   const head=String(q0.header||'').trim();
   const body=String(q0.question||q0.prompt||'').trim();
   return head&&body&&!body.startsWith(head)?`${head}：${body}`:(body||head);
  }
  if(typeof parsed?.message==='string'&&parsed.message.trim()){
   const msg=parsed.message.trim();
   const sum=typeof parsed?.summary==='string'?parsed.summary.trim():'';
   return sum?`${msg} · ${sum}`:msg;
  }
  if(typeof parsed?.command==='string'&&parsed.command.trim())return parsed.command.trim();
  if(typeof parsed?.file_path==='string'&&parsed.file_path.trim())return parsed.file_path.trim();
  if(typeof parsed?.filePath==='string'&&parsed.filePath.trim())return parsed.filePath.trim();
 }catch{}
 return raw;
}
function isRecommendedDecisionOption(option){
 const lbl=String(option?.label||'').toLowerCase();
 return lbl.includes('recommended')||lbl.includes('推荐');
}
const decisionCustomDraft=ref('');
async function submitCustomDecision(requestId,permissionId){
 const text=decisionCustomDraft.value.trim();
 if(!text)return;
 decisionCustomDraft.value='';
 await decidePermission(requestId,permissionId,`custom:${text}`);
}
function remainingBarMinutes(approval){
 const left=Number(approval?.expires_at||0)-Date.now();
 return Math.max(1,Math.ceil(left/60000));
}
function barApprovalOptionLabel(option){
 const id=String(option?.id||'').trim();
 const label=String(option?.label||'').trim();
 if(id==='allow_session'||label==='allow_session')return t('nativeApproveSession');
 if(id==='allow_once'&&(!label||label==='allow_once'||label==='Allow once'))return t('nativeApproveOnce');
 if(label&&label!=='allow_once'&&label!=='reject_once')return label;
 return t('nativeApproveOnce');
}
function scrollToNativeApproval(permissionId){
 try{
  const el=reader.value?.querySelector?.(`[data-native-approval-id="${permissionId}"]`);
  el?.scrollIntoView?.({behavior:'smooth',block:'center'});
 }catch{}
}
const busyPermission=ref(''),pendingDecision=ref(null),approvalErrors=ref({});
async function decidePermission(requestId,permissionId,optionId){
 if(busyPermission.value||!selected.value)return;
 const g=generation,address={connection:connection.value,session:selected.value.id};busyPermission.value=permissionId;
 try{
  const result=await kernelBridge.nativePermission(address.connection,address.session,requestId,permissionId,optionId);
  if(result?.error)throw Error(String(result.error?.code||result.error));
  if(result?.permission_id!==permissionId)throw Error('HARNESS_APPROVAL_UNCONFIRMED');
  if(g===generation){delete approvalErrors.value[permissionId];pendingDecision.value={request:requestId,permission:permissionId};notice.value=t('nativeApprovalQueued');await refreshNativeEvents();}
 }catch(e){if(g===generation)approvalErrors.value[permissionId]=String(e?.message||e).includes('HARNESS_TOOL_NOT_GRANTED')?'nativeApprovalRevoked':'nativeApprovalUnconfirmed';}
 finally{busyPermission.value='';}
}

const nativeMessages=computed(()=>selectDeduplicatedNativeMessages({
 drafts:nativeDrafts.value,
 historyMessages:history.value?.messages||[],
 awaitingReplyId:awaitingReply.value,
}));
const displayMessages=computed(()=>{
 const raw=history.value?.messages||[];
 if(!raw.length)return [];
 const out=[];let run=[];
 const flush=()=>{
  if(!run.length)return;
  if(run.length===1){out.push(run[0]);run=[];return;}
  const chunks=[];let sbuf=[];
  const flushSteps=()=>{if(sbuf.length){chunks.push('```thinking\n'+sbuf.map(s=>`- ${s}`).join('\n')+'\n```');sbuf=[];}};
  for(const m of run){
   const tx=String(m.text??'').trim();if(!tx)continue;
   if(/^(?:[-*]\s+)?(?:`?\[(?:Tool|Thinking)(?::\s*[^\]]*)?\]`?)/i.test(tx)&&!tx.includes('\n\n'))sbuf.push(tx.replace(/^\s*[-*]\s+/,'').trim());
   else{flushSteps();chunks.push(tx);}
  }
  flushSteps();
  const anchor=run[run.length-1];
  out.push({...anchor,text:chunks.join('\n\n')||anchor.text});run=[];
 };
 for(const m of raw){if(m.role==='user'){flush();out.push(m);}else run.push(m);}
 flush();
 return out;
});
const syncStatusLabel=computed(()=>stripDots(syncStatus.value==='checking'?t('dshSyncChecking'):syncStatus.value==='syncing'?t('dshSyncUpdating'):syncStatus.value==='synced'?t('dshSyncCompleted'):syncStatus.value==='offline_cached'?t('dshSyncOfflineCached'):''));
async function refreshActivity(g,id){
 const stop=dshStop.value;
 if(Date.now()-activityChecked<(stop?.checking?1800:10000))return;
 activityChecked=Date.now();
 try{
  const list=await kernelBridge.dshList(connection.value);if(g!==generation||disposed)return;
  const row=list.find(s=>s.id===id);nodeActivity.value=typeof row?.running==='boolean'?{running:row.running,at:Date.now()}:null;
  if(stop?.checking&&dshStop.value===stop&&row?.running===false)settleDshIdle();
 }catch{if(g===generation)nodeActivity.value=null}
}
const activityLabel=computed(()=>stripDots(dshQuestionBlocking.value?t('dshQuestionWaiting'):sending.value?t('dshSendingWaitReceipt'):waitingNativeApproval(nativeDrafts.value)?t('nativeApprovalPending'):isExternalTerminalWaitingApproval.value?t('externalTerminalWaitingActivity',{harness:agentLabel.value}):isExternalCodexRunning.value&&!awaitingReply.value?t('codexExternalActiveBadge'):isExternalHolderBusy.value&&!awaitingReply.value?t('externalTerminalRunningActivity',{harness:agentLabel.value,pid:activeTerminalHolder.value?.pid||'?'}):replying.value?t('dshReplying'):nodeActivity.value?.running===true?t('dshNodeProcessing'):awaitingReply.value?t('dshAwaitingReply'):''));
const currentSessionLiveState=computed(()=>{
 if(!selected.value?.id||!connection.value)return '';
 if(dshQuestionBlocking.value||waitingNativeApproval(nativeDrafts.value)||pendingNativeApprovals.value.length>0||isExternalTerminalWaitingApproval.value||(pendingPermissionElevation.value&&pendingPermissionElevation.value.sessionId===selected.value.id))return 'waiting';
 const activelyRunning=Boolean(sending.value||replying.value||awaitingReply.value||nodeActivity.value?.running===true||isExternalHolderBusy.value);
 if(!activelyRunning&&(error.value||pending.value?.execution_status==='error'||pending.value?.execution_status==='unknown'))return 'error';
 if(activelyRunning)return 'running';
 return 'idle';
});
watch([connection,()=>selected.value?.id,currentSessionLiveState,error],([cid,sid,st,err])=>{
 if(typeof window==='undefined'||!cid||!sid||!st)return;
 window.dispatchEvent(new CustomEvent('bob:session-live-state',{detail:{connectionId:cid,sessionId:sid,state:st,reason:st==='error'?String(err||''):''}}));
},{immediate:true});
const agentLabel=computed(()=>{const h=selected.value?.harness||history.value?.harness||'';const sid=String(selected.value?.id||'');if(h==='agy'||sid.startsWith('agy:'))return t('agyAgent');if(h==='grok'||sid.startsWith('grok:'))return 'Grok';if(h==='copilot'||sid.startsWith('copilot:'))return 'Copilot';if(h==='kimi'||sid.startsWith('kimi:'))return 'Kimi Code';if(h==='qoder'||sid.startsWith('qoder:'))return 'Qoder';if(h==='zcode'||sid.startsWith('zcode:'))return 'ZCode';if(h==='workbuddy'||sid.startsWith('workbuddy:'))return 'WorkBuddy';if(h==='goose'||sid.startsWith('goose:'))return 'Goose';if(h==='claude'||selected.value?.toolLabel==='Claude')return t('claudeAgent');if(h==='pi'||selected.value?.toolLabel==='Pi')return 'Pi';if(h==='codex'||selected.value?.toolLabel==='Codex')return 'Codex';return t('dshAgent');});
function formatMessageTime(ts){
 if(ts===null||ts===undefined||ts===''||typeof ts==='boolean')return '';
 const raw=typeof ts==='number'?ts:Number(ts);
 if(Number.isFinite(raw)&&raw<=0)return '';
 const ms=Number.isFinite(raw)?(raw<1e12&&raw>1e9?raw*1000:raw):Date.parse(String(ts));
 if(!Number.isFinite(ms)||ms<946684800000)return '';
 const d=new Date(ms),now=new Date(),p=n=>String(n).padStart(2,'0');
 const hm=`${p(d.getHours())}:${p(d.getMinutes())}`;
 if(d.getFullYear()===now.getFullYear()&&d.getMonth()===now.getMonth()&&d.getDate()===now.getDate())return hm;
 if(d.getFullYear()===now.getFullYear())return `${p(d.getMonth()+1)}-${p(d.getDate())} ${hm}`;
 return `${d.getFullYear()}-${p(d.getMonth()+1)}-${p(d.getDate())} ${hm}`;
}
async function copyMessage(m){
 const raw=String(m?.text??'');
 if(!raw)return false;
 try{
  if(globalThis.navigator?.clipboard?.writeText){await globalThis.navigator.clipboard.writeText(raw);}
  copiedSeq.value=m.sequence;
  clearTimeout(copyTimer);
  copyTimer=setTimeout(()=>{if(copiedSeq.value===m.sequence)copiedSeq.value=null;},1600);
  return true;
 }catch{return false;}
}
function scrollToBottom(){
 chatScroll.bind(reader.value);chatScroll.bottom();
 hasNewMessages.value=false;
 if(reader.value){reader.value.scrollTop=reader.value.scrollHeight;lastTop=reader.value.scrollTop;}
}
const preview=ref(null);let previewScroll=0;
const visualReelOpen = ref(false);
function openAssetPreview(path,sequence) {
  previewScroll = reader.value?.scrollTop || 0;
  clearTimeout(timer);
  preview.value = fileAddress(path,sequence);
}
const sessionVisualAssets = computed(() => {
  if (!selected.value || !displayMessages.value?.length) return [];
  const assetsMap = new Map();
  const fileRegex = /(?:!?\[([^\]]*)\]\(([^)]+)\)|`([^`]+)`|([a-zA-Z0-9_\-./\\]+\.(?:png|jpe?g|webp|svg|html?))|(\/[^\s`"'<>]+\.(?:png|jpe?g|webp|svg|html?)))/gi;
  for (const m of history.value?.messages || []) {
    // Native hosts expose the same observed references used for file reads.
    if (Array.isArray(m.file_references)) {
      for (const path of m.file_references) {
        const ext = path.match(/\.(png|jpe?g|webp|html)$/i)?.[1]?.toLowerCase();
        if (!ext || assetsMap.has(path)) continue;
        assetsMap.set(path, {path, messageSequence:m.sequence, name:path.split('/').pop(), ext, isHtml:ext==='html', role:m.role});
      }
      continue;
    }
    const text = m.text || '';
    let match;
    while ((match = fileRegex.exec(text)) !== null) {
      const candidate = match[2] || match[3] || match[4] || match[5];
      if (!candidate) continue;
      const clean = candidate.trim().split('#')[0].split('?')[0];
      const extMatch = clean.match(/\.(png|jpe?g|webp|svg|html?)$/i);
      if (extMatch) {
        const ext = extMatch[1].toLowerCase();
        const isHtml = ext === 'html' || ext === 'htm';
        const name = clean.split('/').pop().split('\\').pop();
        if (!assetsMap.has(clean)) {
          assetsMap.set(clean, {
            path: clean,
            messageSequence: m.sequence,
            name: (match[1] && !match[1].startsWith('http')) ? match[1] : name,
            ext,
            isHtml,
            role: m.role
          });
        }
      }
    }
  }
  return Array.from(assetsMap.values());
});
const sessionArtifacts = computed(() => extractSessionArtifacts(displayMessages.value));
const isWideDesktop = ref(typeof window !== 'undefined' ? window.innerWidth >= 1280 : false);
function onWindowResizeForArtifacts() {
  if (typeof window !== 'undefined') isWideDesktop.value = window.innerWidth >= 1280;
}
if (typeof window !== 'undefined') {
  window.addEventListener('resize', onWindowResizeForArtifacts);
  onUnmounted(() => window.removeEventListener('resize', onWindowResizeForArtifacts));
}
const artifactsPanelPref = ref((() => {
  try { return typeof localStorage !== 'undefined' ? (localStorage.getItem('bob.artifactsPanel') || '') : ''; }
  catch { return ''; }
})());
const artifactsPanelOpen = computed(() => {
  if (!selected.value || !sessionArtifacts.value.length) return false;
  if (artifactsPanelPref.value === 'open') return true;
  if (artifactsPanelPref.value === 'closed') return false;
  return isWideDesktop.value;
});
function setArtifactsPanelOpen(nextOpen) {
  artifactsPanelPref.value = nextOpen ? 'open' : 'closed';
  try { if (typeof localStorage !== 'undefined') localStorage.setItem('bob.artifactsPanel', artifactsPanelPref.value); } catch {}
}
function toggleArtifactsPanel() {
  setArtifactsPanelOpen(!artifactsPanelOpen.value);
}
function jumpToArtifactMessage(seq) {
  if (seq == null || !reader.value) return;
  const el = reader.value.querySelector(`article[data-sequence="${seq}"]`);
  if (!el) return;
  if (!isWideDesktop.value) setArtifactsPanelOpen(false);
  el.scrollIntoView({ behavior: 'smooth', block: 'center' });
  el.classList.remove('artifact-jump-highlight');
  void el.offsetWidth;
  el.classList.add('artifact-jump-highlight');
  setTimeout(() => el.classList.remove('artifact-jump-highlight'), 1800);
}
const fileCache=createPersistentPreviewCache((a,known)=>kernelBridge.dshPreview(a.connectionId,a.sessionId,a.path,known,a.messageSequence));
const fileAddress=(path,messageSequence=null)=>({messageSequence,connectionId:connection.value,sessionId:selected.value.id,endpoint:nodes.value.find(n=>n.id===connection.value)?.baseUrl||nodes.value.find(n=>n.id===connection.value)?.url||'',path:artifactPath(path),cursor:history.value?.cursor});
let artifactQueue=[],artifactTimer,artifactRunning=false,artifactCount=0;
async function drainArtifacts(){if(artifactRunning||disposed)return;artifactQueue=artifactQueue.filter(x=>x.visible());artifactQueue.sort((a,b)=>b.element.getBoundingClientRect().top-a.element.getBoundingClientRect().top);const item=artifactQueue.shift();if(!item||artifactCount>=6)return;artifactCount++;artifactRunning=true;try{await item.run()}finally{artifactRunning=false;artifactTimer=setTimeout(drainArtifacts,150)}}
provide('dshArtifacts',{peek:(path,seq)=>fileCache.peek(fileAddress(path,seq)),get:(path,seq)=>fileCache.get(fileAddress(path,seq)),enqueue:item=>{if(!artifactQueue.some(x=>x.element===item.element))artifactQueue.push(item);clearTimeout(artifactTimer);artifactTimer=setTimeout(drainArtifacts,250)}});
provide('dshPreviewGet',async(a,onUpdate)=>{
 const cached=await fileCache.peek(a);
 if(!cached)return fileCache.get(a);
 // Return the saved view immediately, then verify its complete resource version.
 setTimeout(()=>fileCache.get(a,{force:true}).then(f=>onUpdate?.(f)).catch(()=>{}),0);
 return {...cached,from_cache:true};
});
async function closePreview(){preview.value=null;await nextTick();if(reader.value){reader.value.scrollTop=previewScroll;lastTop=previewScroll;}clearTimeout(timer);timer=setTimeout(refresh,60000)}
provide('dshOpenFile',(path,seq)=>{previewScroll=reader.value?.scrollTop||0;clearTimeout(timer);preview.value=fileAddress(path,seq)});
const parentOpenMediaLightbox = typeof inject === 'function' ? inject('openMediaLightbox', null) : null;
if (typeof parentOpenMediaLightbox === 'function') {
  provide('openMediaLightbox', (items, idx = 0) => {
    parentOpenMediaLightbox(items, idx, {
      onCompare: prompt => {
        draft.value = typeof appendComparePrompt === 'function'
          ? appendComparePrompt(draft.value, prompt)
          : (draft.value ? `${draft.value}\n${prompt}` : prompt);
        nextTick(() => composerInput.value?.focus({ preventScroll: true }));
      },
    });
  });
}
let generation=0, disposed=false, restoring=false, timer;
const nodes=computed(()=>props.nodes.filter(n=>n.enabled!==false));
const historyKey=()=>readingKey(connection.value,'history',nodes.value.find(n=>n.id===connection.value)?.baseUrl||nodes.value.find(n=>n.id===connection.value)?.url||'',selected.value?.id);
function saveHistory(){if(!history.value)return;const {pending_questions,question_source,...cacheable}=history.value;const messages=history.value.messages.slice(-10);const h={...cacheable,messages,before:messages[0]?.sequence??history.value.before,has_more:history.value.has_more||history.value.messages.length>10};void readingCache.put(historyKey(),h)}
const key=()=>`bob-dsh:${connection.value}:${selected.value?.id || ''}`;
function readState(){try{return JSON.parse(localStorage.getItem(key()) || '{}')}catch{return {}}}
function persist(){if(restoring || !selected.value)return false;try{localStorage.setItem(key(),JSON.stringify({draft:draft.value,pending:pending.value}));return true}catch{error.value=t('dshStorageError');return false}}
watch(draft,persist,{flush:'sync'});
const isListening=ref(false);
let speechRec=null;
async function toggleVoiceInput(){
 if(isListening.value){stopVoiceInput();return;}
 const lang=globalThis.navigator?.language||'zh-CN';
 if(typeof kernelBridge?.recognizeSpeech==='function'){
  isListening.value=true;
  let fallback=false;
  try{
   const res=await kernelBridge.recognizeSpeech(lang,t('voiceInputListening'));
   const spoken=String(res?.text||'').trim();
   if(spoken){draft.value=draft.value?`${draft.value} ${spoken}`:spoken;persist();}
   return;
  }catch(err){
   const msg=String(err?.message||err||'');
   if(msg.includes('SPEECH_CANCELLED')||msg.includes('SPEECH_BUSY'))return;
   fallback=true;
  }finally{isListening.value=false;}
  if(!fallback)return;
 }
 const SR=globalThis.SpeechRecognition||globalThis.webkitSpeechRecognition;
 if(!SR){notice.value=t('voiceInputUnsupported');return;}
 try{
  const rec=new SR();
  rec.continuous=false;
  rec.interimResults=false;
  rec.lang=lang;
  rec.onstart=()=>{isListening.value=true;};
  rec.onresult=e=>{
   const text=Array.from(e.results).map(r=>r[0]?.transcript||'').join('');
   if(text){draft.value=draft.value?`${draft.value} ${text}`:text;persist();}
  };
  rec.onerror=e=>{isListening.value=false;if(e.error!=='no-speech')notice.value=t('voiceInputError');};
  rec.onend=()=>{isListening.value=false;speechRec=null;};
  speechRec=rec;
  rec.start();
 }catch{isListening.value=false;notice.value=t('voiceInputUnsupported');}
}
function stopVoiceInput(){if(speechRec){try{speechRec.stop();}catch{}speechRec=null;}isListening.value=false;}

const archivedSessionIds=ref(new Set());
try{
 const raw=localStorage?.getItem?.('bob-dsh-archived-sessions');
 if(raw){const arr=JSON.parse(raw);if(Array.isArray(arr))archivedSessionIds.value=new Set(arr);}
}catch{}
function toggleArchiveSession(id,e){
 e?.stopPropagation?.();
 const next=new Set(archivedSessionIds.value);
 if(next.has(id))next.delete(id);else next.add(id);
 archivedSessionIds.value=next;
 try{localStorage?.setItem?.('bob-dsh-archived-sessions',JSON.stringify([...next]));}catch{}
}
const searchMatches=ref(new Map());
let searchTimer=null;
watch([search,connection],async([q,conn])=>{
 clearTimeout(searchTimer);
 if(!q?.trim()||!conn){searchMatches.value=new Map();return;}
 searchTimer=setTimeout(async()=>{
  try{
   const matches=await readingCache.findMatches(connectionPrefix(conn),q);
   const map=new Map();
   for(const m of matches){if(m.sessionId)map.set(m.sessionId,m.snippet);}
   searchMatches.value=map;
  }catch{}
 },120);
});

const groups=computed(()=>{
 const map=new Map();
 for(const s of sessions.value){
  if(archivedSessionIds.value.has(s.id))continue;
  if(isTestOrScratchSession(s))continue;
  const q=search.value.trim().toLocaleLowerCase();
  const textMatch=!q || `${s.title} ${s.workspace || ''}`.toLocaleLowerCase().includes(q) || searchMatches.value.has(s.id);
  if(!textMatch)continue;
  const k=typeof s.workspace==='string' && s.workspace ? s.workspace : t('dshNoWorkspace');
  if(!map.has(k))map.set(k,[]);map.get(k).push(s);
 }
 return [...map].map(([name,items])=>({name,items}));
});
const testList=computed(()=>{
 const list=[];
 for(const s of sessions.value){
  if(archivedSessionIds.value.has(s.id))continue;
  if(!isTestOrScratchSession(s))continue;
  const q=search.value.trim().toLocaleLowerCase();
  const textMatch=!q || `${s.title} ${s.workspace || ''}`.toLocaleLowerCase().includes(q) || searchMatches.value.has(s.id);
  if(!textMatch)continue;
  list.push(s);
 }
 return list;
});
const archivedList=computed(()=>{
 const list=[];
 for(const s of sessions.value){
  if(!archivedSessionIds.value.has(s.id))continue;
  const q=search.value.trim().toLocaleLowerCase();
  const textMatch=!q || `${s.title} ${s.workspace || ''}`.toLocaleLowerCase().includes(q) || searchMatches.value.has(s.id);
  if(!textMatch)continue;
  list.push(s);
 }
 return list;
});

const inSessionSearchOpen=ref(false);
const inSessionSearchQuery=ref('');
function toggleInSessionSearch(){
 inSessionSearchOpen.value=!inSessionSearchOpen.value;
 if(!inSessionSearchOpen.value)inSessionSearchQuery.value='';
}
const filteredDisplayMessages=computed(()=>{
 const q=inSessionSearchQuery.value.trim().toLocaleLowerCase();
 if(!q)return displayMessages.value;
 return displayMessages.value.filter(m=>String(m.text||'').toLocaleLowerCase().includes(q));
});
function fault(e){const code=String(e?.message || e);if(code.includes('TOOL_DISABLED'))return t('toolPolicyDisabled');if(code.includes('AGY_'))return t('agyHistoryPending');return `${t(code.includes('DSH_RECEIPT_UNKNOWN')?'dshUncertain':code.includes('DSH_HISTORY_TOO_LARGE')?'dshHistoryTooLarge':code.includes('DSH_HISTORY_TIMEOUT')?'dshHistoryTimeout':code.includes('DSH_HISTORY_UNAVAILABLE')?'dshHistoryUnavailable':'dshError')} · ${code.match(/DSH_[A-Z_]+/)?.[0] || 'DSH_UNAVAILABLE'}`}
async function load(){resetDshStop();dshQuestionView.value=null;const g=++generation;clearTimeout(timer);busy.value=true;error.value='';selected.value=null;history.value=null;sessions.value=[];try{const items=await kernelBridge.dshList(connection.value);if(g===generation&&!disposed)sessions.value=items;}catch(e){if(g===generation)error.value=fault(e)}finally{if(g===generation)busy.value=false}}
watch(connection,()=>{if(connection.value&&!props.target)load()});
function validatePage(h,id){if(h.address.session_id!==id||h.address.connection_id!==connection.value||!Number.isSafeInteger(h.cursor)||!Number.isSafeInteger(h.before)||!Array.isArray(h.messages))throw Error('DSH_IDENTITY_MISMATCH')}
function combine(old,h){if(h.history_snapshot)return h;const map=new Map((old?.messages||[]).map(m=>[m.sequence,m]));for(const m of h.messages)map.set(m.sequence,m);const replacements=[...(old?.replacements||[]),...(h.replacements||[])];for(const op of replacements)for(const seq of map.keys())if(seq>=op.startSeq&&seq<=op.endSeq)map.delete(seq);return {...h,messages:[...map.values()].sort((a,b)=>a.sequence-b.sequence),replacements,workspace:h.workspace||old?.workspace,terminal_holder:h.terminal_holder!==undefined?h.terminal_holder:old?.terminal_holder,bob_holder:h.bob_holder!==undefined?h.bob_holder:old?.bob_holder}}
let olderRequested=false;
async function refresh(){if(!canReadOrResume(selected.value)){error.value=t(selected.value?.historyReason==='AGY_HISTORY_NOT_LOCAL'?'agyHistoryNotLocal':'agyHistoryPending');return;}
 if(!selected.value||busy.value||loadingOlder.value||preview.value)return;
 clearTimeout(timer);const g=generation,id=selected.value.id;busy.value=true;
 clearTimeout(syncTimer);syncStatus.value='checking';emitTopbarPhase('checking');
 try{
  const native=isNativeId(id);
  const h=await kernelBridge.dshPage(connection.value,id,null,null,(native||checkedDshQuestions)?history.value?.cursor??null:null);validatePage(h,id);
  if(g!==generation||disposed||preview.value)return;
  if(!native){
   observeDshQuestions(h);checkedDshQuestions=true;
   const key=`${connection.value||''}:${id}`;
   if(typeof h.approval_mode==='string'&&APPROVAL_MODES.includes(h.approval_mode)&&!sessionApprovalOverrides.value[key]){
    if(h.approval_mode==='full_auto'||h.approval_mode==='read_only'||approvalMode.value!=='full_auto'){
     sessionApprovalOverrides.value={...sessionApprovalOverrides.value,[key]:h.approval_mode};
    }
   }
  }
  await refreshActivity(g,id);if(g!==generation||disposed)return;
  if(h.request_results?.some(r=>r.request_id===awaitingReply.value&&['completed','error','blocked','cancelled'].includes(r.status))){awaitingReply.value=null;replying.value=false;if(nodeActivity.value?.running===true)nodeActivity.value={running:false,at:Date.now()};}
  if(queuedMessages.value.length>0){void syncRemoteQueueFromServer(g,connection.value,id);}
  if(h.terminal_holder!==undefined){terminalHolderOverride.value=null;if(history.value)history.value={...history.value,terminal_holder:h.terminal_holder};}
  if(h.bob_holder!==undefined){bobHolderOverride.value=null;if(history.value)history.value={...history.value,bob_holder:h.bob_holder};}
  if(h.not_modified){
   error.value='';
   if(syncStatus.value==='checking'){syncStatus.value='synced';clearTimeout(syncTimer);syncTimer=setTimeout(()=>{if(syncStatus.value==='synced')syncStatus.value='';},1800);}
   return;
  }
  const first=history.value===null,prevCursor=history.value?.cursor??-1;let additions=h;
  if(!first&&(h.messages.length>0||h.cursor>prevCursor)){syncStatus.value='syncing';}
  if(!first&&awaitingReply.value&&h.messages.some(m=>m.role==='assistant'&&m.sequence>prevCursor)){replying.value=true;}
  if(!first&&notice.value===t('dshAccepted')&&h.messages.some(m=>m.role==='assistant'&&m.sequence>prevCursor))notice.value='';
  // Catch up a burst without losing messages between the old cursor and latest page.
  for(let n=0;!first&&additions.before>history.value.cursor+1&&additions.has_more;n++){
   if(n>=32)throw Error('DSH_PAGE_CATCHUP_REQUIRED');
   const older=await kernelBridge.dshPage(connection.value,id,additions.before,h.cursor);validatePage(older,id);
   if(g!==generation||disposed||preview.value)return;
   if(older.before>=additions.before)throw Error('DSH_PAGE_NO_PROGRESS');
   additions={...combine(older,additions),before:older.before,has_more:older.has_more};
  }
  const el=reader.value,follow=first||(el&&el.scrollHeight-el.scrollTop-el.clientHeight<80);
  const deltaAdded=!first&&(additions.history_snapshot?JSON.stringify(additions.messages)!==JSON.stringify(history.value.messages):additions.messages.some(m=>m.sequence>prevCursor));
  history.value=first||additions.history_snapshot?additions:{...combine(history.value,additions),before:history.value.before,has_more:history.value.has_more};error.value='';
  if(!first&&deltaAdded&&(replying.value||awaitingReply.value||nodeActivity.value?.running)){
   const lastAsst=[...(history.value?.messages||[])].reverse().find(m=>m.role!=='user'&&m.sequence>prevCursor);
   if(lastAsst)streamSeq.value=lastAsst.sequence;
  }
  if(!first){
   if(!follow&&deltaAdded)hasNewMessages.value=true;
   else if(follow)hasNewMessages.value=false;
   syncStatus.value='synced';clearTimeout(syncTimer);syncTimer=setTimeout(()=>{if(syncStatus.value==='synced')syncStatus.value='';},1800);
  }
  if(first||deltaAdded){emitTopbarPhase('syncing');clearTimeout(syncPulseTimer);syncPulseTimer=setTimeout(()=>emitTopbarPhase(),700);}else{emitTopbarPhase();}
  await nextTick();if(g===generation&&!disposed&&follow&&chatScroll.following&&reader.value)scrollToBottom();
  lastTop=reader.value?.scrollTop||0;saveHistory();
 }catch(e){if(g===generation){error.value=fault(e);nodeActivity.value=null;if(history.value!==null){clearTimeout(syncTimer);syncStatus.value='offline_cached';}}}finally{if(g===generation){busy.value=false;const pollMs=(dshStop.value||dshQuestionBlocking.value||awaitingReply.value||replying.value||nodeActivity.value?.running)?1800:isExternalHolderBusy.value?3000:/^(agy|claude-jsonl|codex|grok|pi|copilot|kimi|qoder|zcode|workbuddy|goose):/.test(id)?5000:60000;if(olderRequested&&reader.value?.scrollTop<=24){olderRequested=false;loadOlder()}else{olderRequested=false;timer=setTimeout(refresh,pollMs)}}}
}
async function loadOlder(){
 if(!history.value?.has_more||loadingOlder.value||busy.value||preview.value)return;
 chatScroll.hold();const g=generation,id=selected.value.id,before=history.value.before;loadingOlder.value=true;clearTimeout(timer);
 try{
  const pageKey=readingKey(connection.value,'page',nodes.value.find(n=>n.id===connection.value)?.baseUrl||nodes.value.find(n=>n.id===connection.value)?.url||'',id,before,history.value.cursor);
  const cached=await readingCache.get(pageKey);if(g!==generation||disposed)return;
  const h=cached||await kernelBridge.dshPage(connection.value,id,before,history.value.cursor);validatePage(h,id);
  if(g!==generation||disposed||preview.value)return;
  if(h.has_more&&h.before>=before)throw Error('DSH_PAGE_NO_PROGRESS');
  void readingCache.put(pageKey,h);
  const el=reader.value, height=el?.scrollHeight||0,top=el?.scrollTop||0;
  history.value={...combine(h,history.value),before:h.before,has_more:h.has_more};error.value='';
  await nextTick();if(g===generation&&reader.value){reader.value.scrollTop=top+reader.value.scrollHeight-height;lastTop=reader.value.scrollTop;chatScroll.measure();}
 }catch(e){if(g===generation)error.value=fault(e)}finally{if(g===generation){loadingOlder.value=false;timer=setTimeout(refresh,60000)}}
}
function onScroll(){chatScroll.bind(reader.value);chatScroll.scroll();const el=reader.value,top=el?.scrollTop||0;const upwards=top<lastTop;lastTop=top;if(el&&el.scrollHeight-top-el.clientHeight<80)hasNewMessages.value=false;if(upwards&&top<=24){if(busy.value)olderRequested=true;else loadOlder()}else if(top>24)olderRequested=false}
async function forceRefresh(){if(!selected.value){if(connection.value)return load();return;}clearTimeout(timer);activityChecked=0;error.value='';if(pending.value&&!sending.value)return checkReceipt();await refresh();}
function onReaderTouchStart(e){if(!selected.value)return;const el=reader.value,atBottom=!el||(el.scrollHeight-el.scrollTop-el.clientHeight<=16);touchStartY=atBottom?(e?.touches?.[0]?.clientY??null):null;pullUpDistance.value=0;}
function onReaderTouchMove(e){if(touchStartY===null||!selected.value)return;const y=e?.touches?.[0]?.clientY;if(typeof y!=='number')return;const delta=touchStartY-y,el=reader.value,atBottom=!el||(el.scrollHeight-el.scrollTop-el.clientHeight<=20);if(delta>8&&atBottom)pullUpDistance.value=Math.min(72,Math.round((delta-8)*0.75));else if(delta<=0)pullUpDistance.value=0;}
function onReaderTouchEnd(){const dist=pullUpDistance.value;touchStartY=null;pullUpDistance.value=0;if(dist>=36)void forceRefresh();}
function onReaderWheel(e){if(!selected.value||!(e?.deltaY>24))return;const el=reader.value,atBottom=!el||(el.scrollHeight-el.scrollTop-el.clientHeight<=8);if(!atBottom){wheelOverscroll=0;return;}wheelOverscroll+=e.deltaY;clearTimeout(wheelResetTimer);wheelResetTimer=setTimeout(()=>{wheelOverscroll=0;},450);if(wheelOverscroll>=140){wheelOverscroll=0;void forceRefresh();}}
function openFilePicker(){fileInput.value?.click?.();}
function isTextAttachment(f){const m=String(f?.type||'').toLowerCase(),n=String(f?.name||'').toLowerCase();if(m.startsWith('image/')||m.startsWith('audio/')||m.startsWith('video/')||m==='application/pdf'||m==='application/zip')return false;if(m.startsWith('text/')||m.includes('json')||m.includes('yaml')||m.includes('xml')||m.includes('javascript'))return true;return /\.(txt|md|json|ya?ml|csv|tsv|py|rs|js|mjs|cjs|ts|tsx|jsx|vue|html|css|scss|sh|bat|ps1|toml|ini|cfg|log|sql|gd|tscn)$/i.test(n);}

function updateAttachmentItem(id, patch) {
  attachments.value = attachments.value.map(a => (a.id === id ? { ...a, ...patch } : a));
}

async function uploadAttachmentToNode(attId) {
  const item = attachments.value.find(a => a.id === attId);
  if (!item || !connection.value || !kernelBridge.attachmentUploadChunk || !kernelBridge.attachmentFinalize) return;
  let bytes = item.bytes;
  if ((!bytes || !bytes.length) && item.file) {
    try {
      const prepared = await prepareAttachmentBinary(item.file);
      bytes = prepared.bytes;
      updateAttachmentItem(attId, { bytes, size: prepared.size, name: prepared.name, type: prepared.type });
    } catch {
      updateAttachmentItem(attId, { status: 'error', errorReason: 'FILE_READ_FAILED' });
      return;
    }
  }
  if (!bytes || bytes.length <= 0 || bytes.length > MAX_ATTACHMENT_BYTES) {
    updateAttachmentItem(attId, { status: 'error', errorReason: 'ATTACHMENT_TOO_LARGE' });
    return;
  }
  const pendingUploadId = item.pendingUploadId || `up_${crypto.randomUUID().replace(/-/g, '')}`;
  const uploadedChunks = item.uploadedChunks instanceof Set ? item.uploadedChunks : new Set();
  const initialPct = uploadedChunks.size > 0 ? item.progress || 0 : 0;
  updateAttachmentItem(attId, {
    status: 'uploading',
    progress: initialPct,
    uploadId: '',
    pendingUploadId,
    uploadedChunks,
    errorReason: '',
  });
  const current = attachments.value.find(a => a.id === attId) || item;
  try {
    const fin = await uploadAttachmentChunks({
      connectionId: connection.value,
      bytes,
      name: current.name,
      type: current.type,
      uploadId: pendingUploadId,
      uploadedChunks,
      chunkUpload: args => kernelBridge.attachmentUploadChunk(args),
      finalize: args => kernelBridge.attachmentFinalize(args),
      onProgress: pct => {
        if (attachments.value.some(a => a.id === attId)) {
          updateAttachmentItem(attId, { progress: pct });
        }
      },
      isCancelled: () => !attachments.value.some(a => a.id === attId),
    });
    if (!attachments.value.some(a => a.id === attId)) return;
    updateAttachmentItem(attId, {
      status: 'staged',
      progress: 100,
      uploadId: fin.uploadId,
      sha256: fin.sha256,
      base64: '',
      errorReason: '',
    });
  } catch (err) {
    const code = String(err?.message || err || '');
    if (code === 'UPLOAD_CANCELLED' || !attachments.value.some(a => a.id === attId)) return;
    updateAttachmentItem(attId, { status: 'error', errorReason: code });
  }
}

function retryAttachmentUpload(att) {
  if (att?.id && (att.bytes?.length || att.file)) void uploadAttachmentToNode(att.id);
}

async function appendFilesToAttachments(fileList){
  const files=Array.from(fileList||[]);
  for(const f of files){
    if((f.size||0)>MAX_ATTACHMENT_BYTES)continue;
    const id=crypto.randomUUID();
    const initName=f.name||`attachment_${Date.now()}`;
    const initType=f.type||'';
    attachments.value.push({id,name:initName,size:f.size||0,type:initType,content:'',base64:'',thumbUrl:'',file:f,bytes:null,status:'preparing',progress:8,uploadId:'',pendingUploadId:'',uploadedChunks:new Set(),sha256:'',errorReason:''});
    let content='',base64='';
    let prepared;
    try{
      prepared=await prepareAttachmentBinary(f);
    }catch{
      prepared={bytes:new Uint8Array(0),size:f.size||0,name:initName,type:initType,compressed:false,originalSize:f.size||0};
    }
    if((prepared.size||0)>MAX_ATTACHMENT_BYTES){
      attachments.value=attachments.value.filter(a=>a.id!==id);
      continue;
    }
    const {bytes,size,name,type}=prepared;
    const useChunked=Boolean(connection.value && kernelBridge.attachmentUploadChunk && kernelBridge.attachmentFinalize && size>CHUNK_UPLOAD_THRESHOLD);
    const thumbBlob=bytes.length>0&&typeof Blob!=='undefined'?new Blob([bytes],{type:type||'application/octet-stream'}):f;
    const thumbUrl=type.startsWith('image/')&&typeof URL!=='undefined'&&typeof URL.createObjectURL==='function'?URL.createObjectURL(thumbBlob):'';
    try{
      if(isTextAttachment(f)&&typeof f.text==='function'&&(f.size||0)<=256*1024)content=await f.text();
      if(!useChunked&&bytes.length>0)base64=bytesToBase64(bytes);
    }catch{}
    const pendingUploadId=useChunked?`up_${crypto.randomUUID().replace(/-/g,'')}`:'';
    updateAttachmentItem(id,{name,size,type,content,base64,thumbUrl,bytes,status:useChunked?'uploading':'ready',progress:useChunked?10:100,pendingUploadId,errorReason:''});
    if(useChunked)void uploadAttachmentToNode(id);
  }
}
async function onFilesSelected(e){await appendFilesToAttachments(e?.target?.files);if(e?.target)e.target.value='';}
async function onComposerPaste(e){const items=Array.from(e?.clipboardData?.items||[]);const fileItems=items.filter(it=>it.kind==='file').map(it=>it.getAsFile()).filter(Boolean);if(fileItems.length>0){e.preventDefault();await appendFilesToAttachments(fileItems);}}
async function onComposerDrop(e){const files=Array.from(e?.dataTransfer?.files||[]);if(files.length>0){e.preventDefault();await appendFilesToAttachments(files);}}
function onQuoteToPrompt({path, name}){
  preview.value=null;
  const cleanName=name||path?.split('/')?.pop()||'image';
  const quoteText=`请基于此图 [Attachment: ${cleanName} -> ${path}] 调整：`;
  draft.value=draft.value?`${draft.value}\n\n${quoteText}`:quoteText;
  nextTick(()=>{
    if(typeof document!=='undefined'){
      const el=document.querySelector('.dsh-compose-box textarea');
      if(el){el.focus();el.setSelectionRange(el.value.length,el.value.length);}
    }
  });
}
async function onReviewHtmlArtifact({ path, name, messageSequence }) {
  if (!path || !selected.value || !props.node?.id) return;
  try {
    const orig = await kernelBridge.dshPreview(
      props.node.id,
      selected.value.id,
      path,
      { original: true },
      messageSequence ?? null,
    );
    const bytes = Uint8Array.from(atob(orig?.data || ''), c => c.charCodeAt(0));
    const html = new TextDecoder('utf-8').decode(bytes);
    bobAppShell?.openHtmlDeliveryReview?.({
      candidateHtml: html,
      candidateName: name || path.split('/').pop() || 'candidate.html',
      projectId: selected.value.projectId || selected.value.workspace || 'demo-qian-studio',
      taskId: selected.value.id || 'task-open-day',
    });
  } catch (err) {
    error.value = String(err?.message || err || 'DSH_PREVIEW_UNAVAILABLE');
  }
}
watch(
  () => [
    selected.value?.id || '',
    Boolean(pendingDecision.value),
    Boolean(dshQuestionView.value?.questions?.length),
  ],
  ([_sid, hasDecision, hasQuestion]) => {
    const count = (hasDecision ? 1 : 0) + (hasQuestion ? 1 : 0);
    bobAppShell?.setRemoteDecisionBadge?.(
      count > 0 && selected.value && props.node
        ? { count, node: props.node, session: selected.value }
        : { count: 0, node: null, session: null },
    );
  },
  { immediate: true },
);
function removeAttachment(id){
  const target=attachments.value.find(a=>a.id===id);
  if(target?.thumbUrl&&typeof URL!=='undefined'&&typeof URL.revokeObjectURL==='function'){try{URL.revokeObjectURL(target.thumbUrl);}catch{}}
  attachments.value=attachments.value.filter(a=>a.id!==id);
}
function formatAttachmentBlock(list){if(!list?.length)return '';return list.map(a=>a.content?`[Attachment: ${a.name}]\n\`\`\`\n${String(a.content).slice(0,16384)}\n\`\`\``:`[Attachment: ${a.name} (${a.size||0} bytes)]`).join('\n\n');}
function onComposeKeydown(e){if(e?.key==='Enter'&&!e.shiftKey&&!e.isComposing){e.preventDefault();void send();}}
globalThis.__bobForceRefreshDsh=forceRefresh;
async function open(s){const leavingKey=remoteQueueKey();if(remotePendingSteer.value){const orphan=remotePendingSteer.value;const nextKey=remoteQueueKey(connection.value,s?.id);if((orphan.targetQueueKey||leavingKey)&&((orphan.targetQueueKey||leavingKey)!==nextKey)){remotePendingSteer.value=null;restoreItemToRemoteQueue(orphan.targetQueueKey||leavingKey,orphan,orphan.originalIndex??0);}}if(isRemoteBusy.value){activeRemoteBusyQueueKey='__session_open_reset__';}resetDshStop();dshStoppedByUser=false;dshFlushAfterStop=false;pendingAutoFlushAfterBlock.value=false;editingRemoteQueueId.value=null;editingRemoteQueueText.value='';remoteSteerDispatching=false;checkedDshQuestions=false;dshQuestionView.value=null;answeredDshCallIds.value={};dshQuestionDrafts.value={};dshQuestionBusy.value={};dshQuestionErrors.value={};inSessionSearchOpen.value=false;inSessionSearchQuery.value='';approvalErrors.value={};pendingDecision.value=null;pendingPermissionElevation.value=null;switchingPermissionMode.value=false;cancelRequest.value=null;cancelBusy.value=false;takeoverPrompt.value=null;terminalHolderOverride.value=null;bobHolderOverride.value=null;handoffCardOpen.value=false;releasingHolder.value=false;copiedCliCmd.value=false;chatScroll.reset();clearTimeout(dshLiveTimer);dshLiveState.value=null;dshReadCursor=-1;clearTimeout(nativeTimer);nativeCursor=0;nativeEpoch='';nativeDrafts.value={};nodeActivity.value=null;hasNewMessages.value=false;streamSeq.value=null;syncStatus.value='';pullUpDistance.value=0;attachments.value=[];clearTimeout(syncTimer);activityChecked=0;olderRequested=false;artifactQueue=[];artifactCount=0;persist();++generation;clearTimeout(timer);busy.value=false;loadingOlder.value=false;lastTop=0;selected.value=s;awaitingReply.value=s?.initialRequestId||null;replying.value=Boolean(s?.initialRequestId);prevRemoteQueueKey=remoteQueueKey();if(s?.initialRequestId){activeRemoteBusyQueueKey=prevRemoteQueueKey||null;}const loadedQueue=_loadQueueState(prevRemoteQueueKey);queuedMessages.value=loadedQueue.items;remoteQueuePaused.value=loadedQueue.paused&&loadedQueue.items.length>0;history.value=null;notice.value='';loadSessionModelPrefs();loadAckUnknownIds();const saved=readState();restoring=true;draft.value=saved.draft||'';pending.value=saved.pending||null;restoring=false;if(pending.value)notice.value=t('dshUncertain');const g=generation;const cached=await readingCache.get(historyKey());if(g!==generation||disposed)return;if(cached){try{validatePage(cached,s.id);history.value=cached;syncStatus.value='checking';await nextTick();if(reader.value)reader.value.scrollTop=reader.value.scrollHeight;lastTop=reader.value?.scrollTop||0;}catch{}}if(!canReadOrResume(s)){error.value=t(s.historyReason==='AGY_HISTORY_NOT_LOCAL'?'agyHistoryNotLocal':'agyHistoryPending');return;}void syncRemoteQueueFromServer(g,connection.value,s?.id);await refresh();void refreshNativeEvents();void refreshDshLive()}
function back(){const leavingKey=remoteQueueKey();if(remotePendingSteer.value){const orphan=remotePendingSteer.value;remotePendingSteer.value=null;restoreItemToRemoteQueue(orphan.targetQueueKey||leavingKey,orphan,orphan.originalIndex??0);}resetDshStop();dshQuestionView.value=null;answeredDshCallIds.value={};dshQuestionDrafts.value={};dshQuestionBusy.value={};dshQuestionErrors.value={};inSessionSearchOpen.value=false;inSessionSearchQuery.value='';pendingPermissionElevation.value=null;switchingPermissionMode.value=false;takeoverPrompt.value=null;terminalHolderOverride.value=null;bobHolderOverride.value=null;handoffCardOpen.value=false;releasingHolder.value=false;copiedCliCmd.value=false;clearTimeout(dshLiveTimer);dshLiveState.value=null;clearTimeout(nativeTimer);persist();++generation;clearTimeout(timer);clearTimeout(syncTimer);busy.value=false;selected.value=null;queuedMessages.value=[];remoteQueuePaused.value=false;history.value=null;syncStatus.value='';hasNewMessages.value=false;notice.value='';load()}
async function checkReceipt(){
 if(!pending.value || sending.value)return;
 const g=generation,p= pending.value; sending.value=true;
 try{const receipt=await kernelBridge.dshReceipt(connection.value,selected.value.id,p.text,p.id);
 if(g!==generation||disposed)return;
 if(isNotAcceptedReceipt(receipt,selected.value.id,p.id)){pending.value=null;persist();error.value='';notice.value=t('dshNotDispatched');}
 else if(receipt.status==='accepted' && receipt.session_id===selected.value.id && receipt.request_id===p.id){
 pending.value=null;if(draft.value.trim()===p.text)draft.value='';persist();error.value='';notice.value=t('dshAccepted');
 }else{notice.value=t('dshReceiptStillUnknown');}
 }catch(e){if(g===generation)error.value=fault(e)}finally{sending.value=false;if(g===generation&&!busy.value)refresh()}
}
function dismissPending(){if(!pending.value||sending.value)return;if(!draft.value.trim()&&pending.value.text)draft.value=pending.value.text;pending.value=null;notice.value='';error.value='';persist();void dismissNativeUnresolved();}
function sendResumePrompt(){if(!draft.value.trim())draft.value=t('agyResumeDefaultPrompt');void send();}
async function fillResumePrompt(){if(!draft.value.trim())draft.value=t('agyResumeDefaultPrompt');await nextTick();composerInput.value?.focus?.();}
function lastRemoteUserPrompt() {
  const msgs = history.value?.messages || [];
  for (let i = msgs.length - 1; i >= 0; i -= 1) {
    if (msgs[i]?.role === 'user' && String(msgs[i]?.text || '').trim()) {
      return String(msgs[i].text).trim();
    }
  }
  return '';
}

async function dispatchRemotePendingSteerIfReady() {
  if (remoteSteerDispatching || isRemoteBusy.value || isRemoteQueueDispatchBlocked()) return false;
  const item = remotePendingSteer.value;
  if (!item) return false;
  const targetKey = item.targetQueueKey || remoteQueueKey();
  remotePendingSteer.value = null;
  if ((item.sessionId && item.sessionId !== selected.value?.id) || (targetKey && targetKey !== remoteQueueKey())) {
    restoreItemToRemoteQueue(targetKey, item, item.originalIndex ?? 0);
    return false;
  }
  remoteSteerDispatching = true;
  try {
    const textToSend = String(item.prompt || item.text || '').trim();
    const ok =
      textToSend || (item.attachments && item.attachments.length > 0)
        ? await send({ fromQueue: true, queuedText: textToSend, queuedAttachments: item.attachments || [] })
        : false;
    if (!ok && !pending.value) {
      restoreItemToRemoteQueue(targetKey, item, item.originalIndex ?? 0);
      return false;
    }
    return Boolean(ok);
  } finally {
    remoteSteerDispatching = false;
  }
}

async function steerRemoteQueuedMessage(id) {
  if (isRemoteQueueDispatchBlocked()) return false;
  const targetKey = remoteQueueKey();
  const originalIndex = queuedMessages.value.findIndex(entry => entry?.id === id);
  const { item, rest } = _takeQueued(queuedMessages.value, id);
  if (!item) return false;
  queuedMessages.value = rest;
  remoteQueuePaused.value = rest.length > 0;
  persistRemoteQueue(targetKey, rest, remoteQueuePaused.value);
  const isChinese = !String(locale?.value || 'zh-CN').toLowerCase().startsWith('en');
  if (isRemoteBusy.value) {
    activeRemoteBusyQueueKey = activeRemoteBusyQueueKey || targetKey;
    const prompt = _buildSteerPrompt(item.text, {
      priorPrompt: lastRemoteUserPrompt(),
      isChinese,
    });
    remotePendingSteer.value = {
      ...item,
      sessionId: selected.value?.id || '',
      targetQueueKey: targetKey,
      originalIndex: originalIndex >= 0 ? originalIndex : 0,
      prompt: prompt || item.text,
    };
    if (canStopDsh.value) await stopDsh({ keepQueueStopped: true, forSteer: true });
    else if (cancellableRequest.value) await cancelNative({ keepQueueStopped: true, forSteer: true });
    if (!isRemoteBusy.value && remotePendingSteer.value) {
      return dispatchRemotePendingSteerIfReady();
    }
    return true;
  }
  remotePendingSteer.value = null;
  const ok =
    item.text || (item.attachments && item.attachments.length > 0)
      ? await send({ fromQueue: true, queuedText: item.text, queuedAttachments: item.attachments || [] })
      : false;
  if (!ok && !pending.value) {
    restoreItemToRemoteQueue(targetKey, item, originalIndex >= 0 ? originalIndex : 0);
    return false;
  }
  return Boolean(ok);
}

async function sendRemoteQueuedItemNow(id) {
  if (isRemoteBusy.value || isRemoteQueueDispatchBlocked()) return false;
  const targetKey = remoteQueueKey();
  const originalIndex = queuedMessages.value.findIndex(entry => entry?.id === id);
  const { item, rest } = _takeQueued(queuedMessages.value, id);
  if (!item) return false;
  queuedMessages.value = rest;
  remoteQueuePaused.value = rest.length > 0;
  persistRemoteQueue(targetKey, rest, remoteQueuePaused.value);
  const ok =
    item.text || (item.attachments && item.attachments.length > 0)
      ? await send({ fromQueue: true, queuedText: item.text, queuedAttachments: item.attachments || [] })
      : false;
  if (!ok && !pending.value) {
    restoreItemToRemoteQueue(targetKey, item, originalIndex >= 0 ? originalIndex : 0);
    return false;
  }
  return Boolean(ok);
}

function startEditRemoteQueuedItem(item) {
  if (!item?.id) return;
  editingRemoteQueueId.value = item.id;
  editingRemoteQueueText.value = String(item.text || '');
}

function saveEditRemoteQueuedItem(id) {
  if (!id) return;
  const updated = _updateQueued(queuedMessages.value, id, editingRemoteQueueText.value);
  queuedMessages.value = updated;
  if (updated.length === 0) remoteQueuePaused.value = false;
  persistRemoteQueue();
  editingRemoteQueueId.value = null;
  editingRemoteQueueText.value = '';
}

function cancelEditRemoteQueuedItem() {
  editingRemoteQueueId.value = null;
  editingRemoteQueueText.value = '';
}

function removeRemoteQueuedItem(id) {
  const updated = _removeQueued(queuedMessages.value, id);
  queuedMessages.value = updated;
  if (updated.length === 0) remoteQueuePaused.value = false;
  persistRemoteQueue();
  if (editingRemoteQueueId.value === id) {
    editingRemoteQueueId.value = null;
    editingRemoteQueueText.value = '';
  }
}

async function resumeRemoteQueue() {
  if (isRemoteQueueDispatchBlocked()) return false;
  const targetKey = remoteQueueKey();
  remoteQueuePaused.value = false;
  dshStoppedByUser = false;
  if (queuedMessages.value.length === 0) {
    persistRemoteQueue(targetKey, [], false);
    return false;
  }
  if (isRemoteBusy.value) {
    dshFlushAfterStop = false;
    persistRemoteQueue(targetKey, queuedMessages.value, false);
    return true;
  }
  const snapshotItems = [...queuedMessages.value];
  const merged = coalesceQueuedMessages(snapshotItems);
  queuedMessages.value = [];
  persistRemoteQueue(targetKey, [], false);
  dshFlushAfterStop = false;
  const ok =
    merged.text || merged.attachments.length > 0
      ? await send({ fromQueue: true, queuedText: merged.text, queuedAttachments: merged.attachments })
      : false;
  if (!ok && !pending.value) {
    restoreBatchToRemoteQueue(targetKey, snapshotItems);
    return false;
  }
  return Boolean(ok);
}

async function flushRemoteQueueNow() {
  if (queuedMessages.value.length === 0 || isRemoteQueueDispatchBlocked()) return false;
  if (isRemoteBusy.value) {
    dshFlushAfterStop = true;
    dshStoppedByUser = false;
    remoteQueuePaused.value = false;
    persistRemoteQueue();
    if (canStopDsh.value) await stopDsh({ keepQueueStopped: false });
    else if (cancellableRequest.value) await cancelNative({ keepQueueStopped: false });
    return true;
  }
  return resumeRemoteQueue();
}

function editRemoteQueue() {
  if (queuedMessages.value.length === 0) return;
  const merged = coalesceQueuedMessages(queuedMessages.value);
  queuedMessages.value = [];
  remoteQueuePaused.value = false;
  persistRemoteQueue();
  draft.value = [draft.value.trim(), merged.text].filter(Boolean).join('\n\n');
  persist();
  void nextTick().then(() => composerInput.value?.focus({ preventScroll: true }));
}

function clearRemoteQueue() {
  queuedMessages.value = [];
  remoteQueuePaused.value = false;
  pendingAutoFlushAfterBlock.value = false;
  persistRemoteQueue();
  remotePendingSteer.value = null;
  editingRemoteQueueId.value = null;
  editingRemoteQueueText.value = '';
}

async function dispatchAutoQueuedRemoteBatch(currentKey) {
  if (!currentKey || currentKey !== remoteQueueKey()) return false;
  if (queuedMessages.value.length === 0 || isRemoteQueueDispatchBlocked()) return false;
  const g = generation;
  const cid = connection.value;
  const sid = selected.value?.id;
  if (serverQueueSupported === true && typeof kernelBridge?.dshQueueDispatch === 'function' && cid && sid) {
    try {
      const res = await kernelBridge.dshQueueDispatch(cid, sid, false);
      if (g !== generation || disposed || remoteQueueKey() !== currentKey) return false;
      if (res?.dispatched === true) {
        queuedMessages.value = [];
        remoteQueuePaused.value = false;
        _saveQueueState(currentKey, { items: [], paused: false });
        if (res.request_id) awaitingReply.value = res.request_id;
        notice.value = t('dshAccepted');
        if (!busy.value) void refresh();
        void refreshNativeEvents();
        return true;
      }
      if (res?.reason === 'already_dispatching' || res?.reason === 'empty') {
        void syncRemoteQueueFromServer(g, cid, sid);
        return false;
      }
      if (res?.reason === 'session_busy' || res?.will_retry === true) {
        return false;
      }
      if (res?.paused === true) {
        remoteQueuePaused.value = queuedMessages.value.length > 0;
        _saveQueueState(currentKey, { items: queuedMessages.value, paused: remoteQueuePaused.value });
        return false;
      }
    } catch (err) {
      const msg = String(err?.message || err || '');
      if (msg.includes('UNKNOWN_COMMAND') || msg.includes('HTTP_404')) {
        serverQueueSupported = false;
      } else {
        return false;
      }
    }
  }
  const snapshotItems = [...queuedMessages.value];
  const merged = coalesceQueuedMessages(snapshotItems);
  queuedMessages.value = [];
  persistRemoteQueue(currentKey, [], false);
  if (merged.text || merged.attachments.length > 0) {
    const ok = await send({ fromQueue: true, queuedText: merged.text, queuedAttachments: merged.attachments });
    if (!ok && !pending.value) {
      restoreBatchToRemoteQueue(currentKey, snapshotItems);
      return false;
    }
    return Boolean(ok);
  }
  return false;
}

watch(
  isRemoteBusy,
  (busyNow, wasBusy) => {
    if (busyNow && !wasBusy) {
      activeRemoteBusyQueueKey = remoteQueueKey() || null;
      pendingAutoFlushAfterBlock.value = false;
      return;
    }
    if (wasBusy && !busyNow) {
      const finishedKey = activeRemoteBusyQueueKey;
      activeRemoteBusyQueueKey = null;
      const currentKey = remoteQueueKey();
      const sameSession = !finishedKey || finishedKey === currentKey;
      if (isRemoteQueueDispatchBlocked()) {
        if (sameSession && queuedMessages.value.length > 0 && (dshFlushAfterStop || (!dshStoppedByUser && !remoteQueuePaused.value))) {
          pendingAutoFlushAfterBlock.value = true;
        }
        dshFlushAfterStop = false;
        dshStoppedByUser = false;
        return;
      }
      if (remotePendingSteer.value) {
        dshFlushAfterStop = false;
        dshStoppedByUser = false;
        pendingAutoFlushAfterBlock.value = false;
        void dispatchRemotePendingSteerIfReady();
        return;
      }
      if (!sameSession) {
        dshFlushAfterStop = false;
        dshStoppedByUser = false;
        pendingAutoFlushAfterBlock.value = false;
        return;
      }
      if (queuedMessages.value.length > 0) {
        if (dshFlushAfterStop || (!dshStoppedByUser && !remoteQueuePaused.value)) {
          dshFlushAfterStop = false;
          dshStoppedByUser = false;
          remoteQueuePaused.value = false;
          pendingAutoFlushAfterBlock.value = false;
          void dispatchAutoQueuedRemoteBatch(currentKey);
        } else {
          if (dshStoppedByUser) {
            remoteQueuePaused.value = true;
            persistRemoteQueue();
          }
          dshStoppedByUser = false;
          dshFlushAfterStop = false;
          pendingAutoFlushAfterBlock.value = false;
        }
      } else {
        dshFlushAfterStop = false;
        dshStoppedByUser = false;
        remoteQueuePaused.value = false;
        pendingAutoFlushAfterBlock.value = false;
      }
    }
  },
  { immediate: true },
);

watch(isRemoteQueueBlocked, blocked => {
  if (
    !blocked &&
    pendingAutoFlushAfterBlock.value &&
    !isRemoteBusy.value &&
    !remoteQueuePaused.value &&
    queuedMessages.value.length > 0
  ) {
    pendingAutoFlushAfterBlock.value = false;
    void dispatchAutoQueuedRemoteBatch(remoteQueueKey());
  }
});

async function send(opts={}){
  const takeover=opts?.takeover===true;
  const fromQueue=opts?.fromQueue===true;
  if(!canReadOrResume(selected.value)){error.value=t('agyHistoryPending');return false;}
  if(isRemoteProtected.value){notice.value=t(remoteProtectedTitleKey.value);return false;}
  const attBlock=fromQueue?'':formatAttachmentBlock(attachments.value);
  const text=fromQueue?String(opts.queuedText||'').trim():[draft.value.trim(),attBlock].filter(Boolean).join('\n\n');
  if(!fromQueue&&(attachmentsUploading.value||pending.value||nativeUnresolved.value||dshQuestionBlocking.value||dshStop.value||!text))return false;
  if(fromQueue&&(isRemoteQueueDispatchBlocked()||(!text&&!(opts.queuedAttachments?.length))))return false;
  if(!takeover&&!fromQueue&&isRemoteBusy.value){
    const attPayload=attachments.value.filter(a=>a.uploadId||a.base64).map(a=>a.uploadId?{name:a.name,type:a.type,size:a.size,uploadId:a.uploadId,sha256:a.sha256}:{name:a.name,type:a.type,size:a.size,base64:a.base64});
    try{
      queuedMessages.value=enqueueQueuedMessage(queuedMessages.value,{text,attachments:attPayload});
      persistRemoteQueue();
      draft.value='';
      attachments.value=[];
      persist();
      error.value='';
    }catch{
      error.value=t('chatQueueLimitReached');
    }
    return false;
  }
  if(!takeover&&!fromQueue&&isExternalHolderBusy.value){
    takeoverPrompt.value=activeTerminalHolder.value||{busy:true,remote_control:false,harness:holderHarness.value,mode:holderMode.value};
    return false;
  }
  dshStoppedByUser=false;
  dshFlushAfterStop=false;
  activeRemoteBusyQueueKey=remoteQueueKey()||null;
  const g=generation, address={connection:connection.value,session:selected.value.id};
  const attPayload=fromQueue?(opts.queuedAttachments||[]):attachments.value.filter(a=>a.uploadId||a.base64).map(a=>a.uploadId?{name:a.name,type:a.type,size:a.size,uploadId:a.uploadId,sha256:a.sha256}:{name:a.name,type:a.type,size:a.size,base64:a.base64});
  pending.value={id:crypto.randomUUID(),text};
  if(!persist()){pending.value=null;return false;}
  sending.value=true;error.value='';
  try{
    const requestId=pending.value.id;
    const receipt=await kernelBridge.dshPrompt(address.connection,address.session,text,requestId,attPayload,{takeover,approvalMode:supportsApprovalMode.value?effectiveApprovalMode.value:null,workspace:selected.value?.workspace||history.value?.workspace||null,model:selectedModel.value||null,reasoningEffort:selectedEffort.value||null});
    if(isNotAcceptedReceipt(receipt,address.session,requestId)){
      if(g===generation){
        pending.value=null;persist();
        if(receipt?.reason==='HARNESS_CLAUDE_REMOTE_CONTROL'||receipt?.reason==='HARNESS_REMOTE_CONTROL'){
          const holder=receipt.terminal_holder||{busy:true,remote_control:true,harness:holderHarness.value,mode:holderHarness.value==='agy'?'agy_ide':''};
          terminalHolderOverride.value=holder;takeoverPrompt.value=null;
          notice.value=t((holder.harness||holderHarness.value)==='agy'?'agyIdeProtectedTitle':'claudeRemoteControlTitle');
        }else if(receipt?.reason==='HARNESS_SESSION_BUSY'&&/^(claude-jsonl|codex|agy):/.test(String(address.session||''))){
          const holder=receipt.terminal_holder||{busy:true,remote_control:false,harness:holderHarness.value,mode:holderMode.value};
          terminalHolderOverride.value=holder;takeoverPrompt.value=holder;notice.value='';
        }else{
          notice.value=t('dshNotDispatched');
        }
      }
      if(fromQueue||queuedMessages.value.length>0){
        dshStoppedByUser=true;
        remoteQueuePaused.value=true;
        persistRemoteQueue();
      }
      return false;
    }
    if(receipt?.status!=='accepted'||receipt.session_id!==address.session||receipt.request_id!==requestId)throw Error('DSH_RECEIPT_UNKNOWN');
    if(g===generation){
      takeoverPrompt.value=null;terminalHolderOverride.value={busy:false,remote_control:false,harness:holderHarness.value,mode:''};
      bobHolderOverride.value=null;awaitingReply.value=requestId;replying.value=false;activityChecked=0;pending.value=null;
      if(!fromQueue){
        attachments.value=[];
        if(draft.value.trim()===text||attBlock)draft.value='';
      }
      persist();notice.value=t('dshAccepted');
    }
    return true;
  }catch(e){
    if(g===generation){error.value=fault(e);notice.value=t('dshUncertain');}
    if(fromQueue||queuedMessages.value.length>0){
      dshStoppedByUser=true;
      remoteQueuePaused.value=true;
      persistRemoteQueue();
    }
    return false;
  }finally{
    sending.value=false;if(g===generation&&!busy.value)refresh();
  }
}
watch(()=>props.target, async target=>{if(!target)return;connection.value=target.node.id;await open(target.session)},{immediate:true});
if(typeof onBeforeUnmount==='function')onBeforeUnmount(flushPendingRemoteSteerOnUnmount);
onUnmounted(()=>{flushPendingRemoteSteerOnUnmount();if(typeof document!=='undefined'){document.removeEventListener('pointerdown',handleModelPickerPointerDown,true);document.removeEventListener('keydown',handleModelPickerKeydown);}if(typeof window!=='undefined')window.removeEventListener('bob:remote-title-changed',onRemoteTitleChangedEvent);resetDshStop();stopVoiceInput();chatScroll.dispose();clearTimeout(dshLiveTimer);clearTimeout(nativeTimer);if(globalThis.__bobForceRefreshDsh===forceRefresh)globalThis.__bobForceRefreshDsh=null;clearTimeout(syncPulseTimer);if(typeof globalThis.__bobSetRemoteSyncPhase==='function')globalThis.__bobSetRemoteSyncPhase('');if(rodTimer&&typeof clearInterval==='function')clearInterval(rodTimer);clearTimeout(wheelResetTimer);clearTimeout(artifactTimer);clearTimeout(syncTimer);clearTimeout(copyTimer);artifactQueue=[];fileCache.clear();persist();disposed=true;++generation;clearTimeout(timer)});
</script>
<template>
 <DshFilePreview v-if="preview" :address="preview" @close="closePreview" @quote="onQuoteToPrompt" />
 <div class="dsh-shell" :class="{embedded:!!target}">
 <section class="dsh-sessions" :class="{embedded:!!target}" :aria-label="t('dshTitle')">
  <div ref="reader" class="dsh-reader" tabindex="0" @scroll.passive="onScroll" @touchstart.passive="onReaderTouchStart" @touchmove.passive="onReaderTouchMove" @touchend.passive="onReaderTouchEnd" @touchcancel.passive="onReaderTouchEnd" @wheel.passive="onReaderWheel">
  <div ref="chatContent" data-chat-content>
  <header v-if="!target"><h3>{{ t('dshTitle') }}</h3><select v-model="connection" :disabled="sending" :aria-label="t('dshChooseNode')"><option value="">{{ t('dshChooseNode') }}</option><option v-for="n in nodes" :key="n.id" :value="n.id">{{ n.label || n.name || n.baseUrl || n.url }}</option></select></header>
  <p v-if="!target" class="dsh-note">{{ t('dshSource') }}</p>
  <p v-if="(error || nativeFailureText) && syncStatus!=='offline_cached'" role="alert">{{ error || nativeFailureText }}</p><p v-if="nativeUnresolved" role="status">{{ t('nativeExecutionUnconfirmed') }} <button type="button" @click="dismissNativeUnresolved">{{ t('dshUnlockEdit') }}</button></p><p v-else-if="notice" role="status">{{ notice }}</p>
  <template v-if="connection && !selected">
   <div class="dsh-tools"><input v-model="search" type="search" :placeholder="t('dshSearch')" :aria-label="t('dshSearch')"><button :disabled="busy" @click="load">{{ t('dshRefresh') }}</button></div>
   <p v-if="busy" class="terminal-status-line" role="status"><span class="terminal-rod" aria-hidden="true">[{{ rodFrame }}]</span><span>{{ stripDots(t('dshLoading')) }}</span><span class="terminal-dots" aria-hidden="true"><span>.</span><span>.</span><span>.</span></span></p>
   <details v-for="group in groups" :key="group.name" :open="!!search"><summary>{{ group.name }} · {{ group.items.length }}</summary><div v-for="s in group.items" :key="s.id" class="dsh-session-item"><button class="dsh-session" @click="open(s)"><strong><HarnessIcon :session="s" class="session-card-icon" />{{ s.title }}</strong><small>{{ s.updated_at ? new Date(s.updated_at).toLocaleString() : t('sidebarTimeUnknown') }} · {{ t(s.running?'dshRunning':'dshIdle') }}</small><small v-if="searchMatches.has(s.id)" class="dsh-search-snippet">“{{ searchMatches.get(s.id) }}”</small></button><button type="button" class="dsh-session-archive-btn" :title="t('dshArchiveSession')" :aria-label="t('dshArchiveSession')" @click.stop="toggleArchiveSession(s.id, $event)"><svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="4" width="18" height="4" rx="1"/><path d="M5 8v10a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8"/><path d="M10 12h4"/></svg></button></div></details>
   <p v-if="!busy && !groups.length && !archivedList.length && !testList.length">{{ t('dshEmpty') }}</p>
   <details v-if="testList.length" class="dsh-test-group" :open="!!search"><summary><svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M6 2v7.24a4 4 0 0 0 1.25 2.9l5.5 5.5a2.83 2.83 0 0 1-4 4H7"/><path d="M14 2v4"/><path d="M8.5 2h7"/></svg> {{ t('testAndScratchSessions') }} · {{ testList.length }}</summary><div v-for="s in testList" :key="s.id" class="dsh-session-item test-item"><button class="dsh-session" @click="open(s)"><strong><HarnessIcon :session="s" class="session-card-icon" />{{ s.title }}</strong><small>{{ s.updated_at ? new Date(s.updated_at).toLocaleString() : t('sidebarTimeUnknown') }} · {{ t(s.running?'dshRunning':'dshIdle') }}</small><small v-if="searchMatches.has(s.id)" class="dsh-search-snippet">“{{ searchMatches.get(s.id) }}”</small></button><button type="button" class="dsh-session-archive-btn" :title="t('dshArchiveSession')" :aria-label="t('dshArchiveSession')" @click.stop="toggleArchiveSession(s.id, $event)"><svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="4" width="18" height="4" rx="1"/><path d="M5 8v10a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8"/><path d="M10 12h4"/></svg></button></div></details>
   <details v-if="archivedList.length" class="dsh-archived-group" :open="!!search"><summary>{{ t('dshArchivedSessions') }} · {{ archivedList.length }}</summary><div v-for="s in archivedList" :key="s.id" class="dsh-session-item archived"><button class="dsh-session" @click="open(s)"><strong><HarnessIcon :session="s" class="session-card-icon" />{{ s.title }}</strong><small>{{ s.updated_at ? new Date(s.updated_at).toLocaleString() : t('sidebarTimeUnknown') }} · {{ t(s.running?'dshRunning':'dshIdle') }}</small><small v-if="searchMatches.has(s.id)" class="dsh-search-snippet">“{{ searchMatches.get(s.id) }}”</small></button><button type="button" class="dsh-session-unarchive-btn" :title="t('dshUnarchiveSession')" :aria-label="t('dshUnarchiveSession')" @click.stop="toggleArchiveSession(s.id, $event)">{{ t('dshUnarchiveSession') }}</button></div></details>
  </template>
  <template v-if="selected">
   <div v-if="sessionConfigOpen" class="dsh-session-config-backdrop" @click.self="sessionConfigOpen = false">
    <div class="dsh-session-config-popover" role="dialog" :aria-label="t('sessionConfigTitle')" @keydown.esc="sessionConfigOpen = false">
     <div class="dsh-session-config-head">
      <strong>{{ t('sessionConfigTitle') }}</strong>
      <button type="button" class="dsh-session-config-done" @click="sessionConfigOpen = false">{{ t('sessionConfigDone') }}</button>
     </div>
     <div class="dsh-session-config-row">
      <label class="dsh-session-config-label">{{ t('sessionRenameLabel') }}</label>
      <input
        v-model="customSessionTitle"
        type="text"
        class="dsh-session-config-input"
        :placeholder="selected.title || t('sessionRenamePlaceholder')"
        @change="saveCustomSessionTitle"
        @blur="saveCustomSessionTitle"
        @keydown.enter.prevent="saveCustomSessionTitle(); sessionConfigOpen = false"
      />
     </div>
     <div v-if="supportsApprovalMode" class="dsh-session-config-row">
      <label class="dsh-session-config-label">{{ t('permissionModeLabel') }}</label>
      <CustomSelect
        :model-value="effectiveApprovalMode"
        class="dsh-permission-mode-select dsh-config-select"
        :options="permissionModeOptions"
        :disabled="sending || switchingPermissionMode || history?.execution_enabled===false || selected?.execution_enabled===false || isClaudeRemoteControl"
        :aria-label="t('permissionModeLabel')"
        @update:model-value="onSelectApprovalMode"
      />
     </div>
    </div>
   </div>
   <div class="dsh-tools"><button v-if="!target" :disabled="sending" @click="back">{{ t('dshBack') }}</button><h4 v-if="!target"><HarnessIcon :session="selected" class="topbar-harness-icon" />{{ selected.title }}</h4><small v-else><HarnessIcon :session="selected" class="topbar-harness-icon" />{{ target.node.label || target.node.name }} · {{ agentLabel }}</small><span v-if="isExternalHolderBusy" class="dsh-holder-pill" role="status"><span>{{ t(holderBusyBadgeKey, {pid: activeTerminalHolder?.pid || '?'}) }}</span><button type="button" class="dsh-holder-takeover-btn" @click="takeoverPrompt = activeTerminalHolder">{{ t('claudeTakeoverBtn') }}</button></span><span v-if="isBobBackgroundIdleHeld" class="dsh-bob-holder-pill" role="status"><span>{{ t('bobHolderActiveBadge') }}</span><button type="button" class="dsh-bob-release-btn" :disabled="releasingHolder" @click="handoffToTerminal">{{ t('bobHolderReleaseBtn') }}</button></span><button v-if="supportsTerminalHandoff" type="button" class="dsh-terminal-cmd-btn" :class="{active: handoffCardOpen}" @click="handoffCardOpen = !handoffCardOpen">{{ t('terminalHandoffBtn') }}</button><button v-if="bobAppShell?.startHandoffConversation && !sending" type="button" class="dsh-terminal-cmd-btn dsh-fork-btn" :title="t('forkSessionAria')" :aria-label="t('forkSessionAria')" @click="triggerSessionHandoff"><svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="18" r="3"/><circle cx="6" cy="6" r="3"/><circle cx="18" cy="6" r="3"/><path d="M18 9v2c0 .6-.4 1-1 1H7c-.6 0-1-.4-1-1V9"/><path d="M12 12v3"/></svg><span>{{ t('forkSessionBtn') }}</span></button><button type="button" class="dsh-search-toggle-btn" :class="{active:inSessionSearchOpen}" :title="t('dshSearchInSession')" :aria-label="t('dshSearchInSession')" @click="toggleInSessionSearch"><svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="11" cy="11" r="8"/><path d="m21 21-4.3-4.3"/></svg></button><button v-if="sessionArtifacts.length" type="button" class="dsh-artifacts-toggle-btn" :class="{active: artifactsPanelOpen}" :title="t('artifactsToggleTitle', {count: sessionArtifacts.length})" :aria-label="t('artifactsPanelTitle')" :aria-expanded="artifactsPanelOpen" @click="toggleArtifactsPanel"><svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><polyline points="14 2 14 8 20 8"/></svg><span>{{ t('artifactsPanelTitle') }}</span><small>{{ sessionArtifacts.length }}</small></button><button v-if="sessionVisualAssets.length" type="button" class="dsh-visual-reel-toggle-btn" :class="{active: visualReelOpen}" :title="t('visualAssetsCount', {count: sessionVisualAssets.length})" :aria-label="t('visualAssets')" @click="visualReelOpen = !visualReelOpen"><svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="3" width="18" height="18" rx="2"/><circle cx="8.5" cy="8.5" r="1.5"/><path d="m21 15-5-5L5 21"/></svg><span>{{ sessionVisualAssets.length }}</span></button>
    <span v-if="syncStatus==='offline_cached' && syncStatusLabel" class="dsh-sync-pill" :class="{active:syncStatus==='checking'||syncStatus==='syncing'}" role="status" aria-live="polite"><span v-if="syncStatus==='checking'||syncStatus==='syncing'" class="terminal-rod" aria-hidden="true">[{{ rodFrame }}]</span><span>{{ syncStatusLabel }}</span><span v-if="syncStatus==='checking'||syncStatus==='syncing'" class="terminal-dots" aria-hidden="true"><span>.</span><span>.</span><span>.</span></span></span></div>
   <div v-if="showSessionBloatBanner && !activeArchiveDigest" class="dsh-bloat-banner" role="status" aria-live="polite">
    <span class="dsh-bloat-text">{{ t('sessionBloatNotice', { size: sessionLogSizeLabel }) }}</span>
    <div class="dsh-bloat-actions">
     <button v-if="bobAppShell?.startHandoffConversation" type="button" class="dsh-bloat-handoff-btn" @click="triggerSessionHandoff">{{ t('sessionBloatHandoffBtn') }}</button>
     <button type="button" class="dsh-bloat-dismiss-btn" :aria-label="t('sessionBloatDismiss')" @click="dismissSessionBloatBanner">×</button>
    </div>
   </div>
   <div v-if="archiveConfirmOpen" class="dsh-archive-confirm-card" role="region" :aria-label="t('sessionArchiveConfirmTitle')">
    <div class="dsh-archive-confirm-head">
     <strong>{{ t('sessionArchiveConfirmTitle') }}</strong>
     <button type="button" class="dsh-bloat-dismiss-btn" :disabled="archivingNow" @click="archiveConfirmOpen = false">×</button>
    </div>
    <label class="dsh-archive-check-row">
     <input v-model="archiveAlsoCompact" type="checkbox" :disabled="archivingNow" />
     <span>{{ t('sessionArchiveConfirmCheck') }}</span>
    </label>
    <p class="dsh-archive-hint">{{ t('sessionArchiveConfirmHint') }}</p>
    <p v-if="archiveError" class="dsh-archive-err" role="alert">{{ archiveError }}</p>
    <div class="dsh-archive-confirm-actions">
     <button type="button" class="dsh-takeover-secondary" :disabled="archivingNow" @click="confirmArchiveAndHandoff(false)">{{ t('sessionArchiveJustHandoffBtn') }}</button>
     <button type="button" class="dsh-takeover-primary" :disabled="archivingNow" @click="confirmArchiveAndHandoff(archiveAlsoCompact)">{{ archivingNow ? t('sessionArchiveRunning') : t('sessionArchiveConfirmGoBtn') }}</button>
    </div>
   </div>
   <div v-if="archiveDoneBanner" class="dsh-archive-done-strip" role="status">
    <span>{{ t('sessionArchiveDoneBanner', archiveDoneBanner) }}</span>
    <div class="dsh-bloat-actions">
     <button type="button" class="dsh-bloat-handoff-btn" @click="storageManagerOpen = true">{{ t('sessionArchiveOpenStorageBtn') }}</button>
     <button type="button" class="dsh-bloat-dismiss-btn" @click="archiveDoneBanner = null">×</button>
    </div>
   </div>
   <section v-if="activeArchiveDigest" class="dsh-archive-overview-card" role="region" :aria-label="t('sessionArchiveBadge')">
    <header class="dsh-archive-ov-head">
     <div class="dsh-archive-ov-badges">
      <span class="dsh-archive-pill">{{ t('sessionArchiveBadge') }}</span>
      <span class="dsh-archive-meta-chip">{{ activeArchiveDigest.node_name }} · {{ activeArchiveDigest.harness }}</span>
      <span v-if="activeArchiveDigest.project_name" class="dsh-archive-meta-chip">{{ activeArchiveDigest.project_name }}</span>
      <span class="dsh-archive-meta-chip">{{ activeArchiveDigest.time_span_label }}</span>
     </div>
     <div class="dsh-archive-ov-stats">
      <span>{{ t('sessionArchiveMetaSaved', { before: formatArchiveBytes(activeArchiveDigest.original_size_bytes), after: formatArchiveBytes(activeArchiveDigest.compacted_size_bytes), saved: formatArchiveBytes(activeArchiveDigest.bytes_saved), images: activeArchiveDigest.images_extracted }) }}</span>
      <span class="dsh-archive-mode-tag">{{ activeArchiveDigest.digest_model ? t('sessionArchiveDigestModeLlm', { model: activeArchiveDigest.digest_model }) : t('sessionArchiveDigestModeCode') }}</span>
     </div>
    </header>
    <div class="dsh-archive-ov-body">
     <MessageContent :content="activeArchiveDigest.summary_markdown" />
    </div>
    <div v-if="activeArchiveDigest.artifacts?.length" class="dsh-archive-ov-block">
     <h5 class="dsh-archive-ov-sub">{{ t('sessionArchiveArtifactsTitle', { count: activeArchiveDigest.artifacts.length }) }}</h5>
     <div class="dsh-archive-artifact-chips">
      <button v-for="art in activeArchiveDigest.artifacts" :key="art.path" type="button" class="dsh-archive-art-btn" :title="art.path" @click="openAssetPreview(art.path)">
       <span class="dsh-archive-art-ext">{{ art.ext.toUpperCase() }}</span>
       <span class="dsh-archive-art-name">{{ art.name }}</span>
      </button>
     </div>
    </div>
    <div v-if="activeArchiveDigest.key_images?.length" class="dsh-archive-ov-block">
     <h5 class="dsh-archive-ov-sub">{{ t('sessionArchiveGalleryTitle', { count: activeArchiveDigest.key_images.length }) }}</h5>
     <div class="dsh-archive-gallery-grid">
      <button v-for="img in activeArchiveDigest.key_images" :key="img.file" type="button" class="dsh-archive-thumb-btn" @click="archiveGalleryZoom = img">
       <img :src="archiveMediaUrl(img.file)" :alt="img.file" loading="lazy" />
      </button>
     </div>
    </div>
    <div v-if="bobAppShell?.startHandoffConversation" class="dsh-archive-continue-bar">
     <input v-model="archiveContinueInput" type="text" class="dsh-archive-continue-input" :placeholder="t('sessionArchiveContinuePlaceholder')" @keydown.enter.prevent="continueFromArchiveDigest" />
     <button type="button" class="dsh-takeover-primary" @click="continueFromArchiveDigest">{{ t('sessionArchiveContinueBtn') }}</button>
    </div>
   </section>
   <Teleport to="body">
    <div v-if="archiveGalleryZoom" class="dsh-archive-zoom-backdrop" role="dialog" aria-modal="true" @click.self="archiveGalleryZoom = null">
     <div class="dsh-archive-zoom-shell">
      <img :src="archiveMediaUrl(archiveGalleryZoom.file)" :alt="archiveGalleryZoom.file" class="dsh-archive-zoom-img" />
      <button type="button" class="dsh-takeover-secondary" @click="archiveGalleryZoom = null">{{ t('scheduleClose') }}</button>
     </div>
    </div>
   </Teleport>
   <NodeStorageManagerModal :open="storageManagerOpen" :connection-id="connection || 'local'" :node-name="currentNodeDisplayName" @close="storageManagerOpen = false" />
   <div v-if="visualReelOpen && sessionVisualAssets.length" class="dsh-visual-reel-strip" role="region" :aria-label="t('visualAssets')">
     <div class="visual-reel-header">
       <span class="visual-reel-title"><svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="3" width="18" height="18" rx="2"/><circle cx="8.5" cy="8.5" r="1.5"/><path d="m21 15-5-5L5 21"/></svg>{{ t('visualAssetsCount', {count: sessionVisualAssets.length}) }}</span>
       <button type="button" class="visual-reel-close" :aria-label="t('filePreviewClose')" @click="visualReelOpen = false">✕</button>
     </div>
     <div class="visual-reel-scroll">
       <div
         v-for="asset in sessionVisualAssets"
         :key="asset.path"
         class="visual-reel-card-wrap"
       >
         <button
           type="button"
           class="visual-reel-card"
           :title="asset.path"
           @click="openAssetPreview(asset.path,asset.messageSequence)"
         >
           <div class="visual-reel-thumb-box">
             <span v-if="asset.isHtml" class="reel-type-badge html-badge">HTML</span>
             <span v-else class="reel-type-badge img-badge">{{ asset.ext.toUpperCase() }}</span>
             <svg v-if="asset.isHtml" viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" class="reel-icon" aria-hidden="true"><polyline points="16 18 22 12 16 6"/><polyline points="8 6 2 12 8 18"/></svg>
             <svg v-else viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" class="reel-icon" aria-hidden="true"><rect x="3" y="3" width="18" height="18" rx="2"/><circle cx="8.5" cy="8.5" r="1.5"/><path d="m21 15-5-5L5 21"/></svg>
           </div>
           <span class="visual-reel-name">{{ asset.name }}</span>
         </button>
         <button
           type="button"
           class="reel-card-quote-btn"
           :title="t('quoteFeedbackBtn')"
           :aria-label="t('quoteFeedbackBtn')"
           @click.stop="onQuoteToPrompt({path: asset.path, name: asset.name})"
         >
           <svg viewBox="0 0 24 24" width="11" height="11" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"/></svg>
         </button>
       </div>
     </div>
   </div>
   <div v-if="inSessionSearchOpen" class="dsh-session-search-bar"><input v-model="inSessionSearchQuery" type="search" :placeholder="t('dshSearchMessagesPlaceholder')" :aria-label="t('dshSearchMessagesPlaceholder')"><span v-if="inSessionSearchQuery.trim()" class="dsh-search-count">{{ t('dshSearchMatchCount', {count: filteredDisplayMessages.length}) }}</span><button v-if="inSessionSearchQuery" type="button" class="dsh-search-clear" :aria-label="t('dshSearchClear')" @click="inSessionSearchQuery=''">✕</button></div>
    <div v-if="isRemoteProtected" class="dsh-remote-control-banner" role="status"><strong>{{ t(remoteProtectedTitleKey) }}</strong><p>{{ t(remoteProtectedDescKey, {pid: activeTerminalHolder?.pid || '?'}) }}</p></div>
    <div v-if="handoffCardOpen && cliResumeCommand" class="dsh-handoff-card" role="region" :aria-label="t('terminalHandoffCardTitle')">
     <div class="dsh-handoff-head"><strong>{{ t('terminalHandoffCardTitle') }}</strong><button type="button" class="dsh-handoff-close" :aria-label="t('dshSearchClear')" @click="handoffCardOpen = false"><svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M18 6 6 18"/><path d="m6 6 12 12"/></svg></button></div>
     <p>{{ t('terminalHandoffCardDesc') }}</p>
     <div class="dsh-handoff-cmd-row"><code>{{ cliResumeCommand }}</code><button type="button" class="dsh-takeover-primary" @click="copyCliResumeCommand"><svg v-if="copiedCliCmd" viewBox="0 0 24 24" width="12" height="12" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="20 6 9 17 4 12"/></svg><span>{{ t('copyTerminalCmdBtn') }}</span></button></div>
    </div>
    <div v-if="isInterruptedCliSession" class="dsh-interrupted-banner" role="status">
      <div class="dsh-interrupted-text">
        <strong>{{ t(selected?.cliInterrupted || history?.cli_interrupted ? 'agyCliInterruptedTitle' : 'agyCliCodecResumeTitle') }}</strong>
        <p>{{ t(selected?.cliInterrupted || history?.cli_interrupted ? 'agyCliInterruptedDesc' : 'agyCliCodecResumeDesc') }}</p>
      </div>
      <div class="dsh-interrupted-actions">
        <button type="button" class="dsh-takeover-primary" :disabled="sending || !!pending || (!history && !selected?.resumable)" @click="sendResumePrompt">{{ t('agyResumeNowBtn') }}</button>
        <button type="button" class="dsh-takeover-secondary" :disabled="sending || !!pending" @click="fillResumePrompt">{{ t('agyFillComposerBtn') }}</button>
      </div>
    </div>
   <p class="dsh-note">{{ history?.workspace || t('dshNoWorkspace') }}</p>
   <p v-if="history?.partial || history?.omitted" class="dsh-note">{{ t('dshPartial') }}</p>
   <p v-if="busy && !history" class="terminal-status-line" role="status"><span class="terminal-rod" aria-hidden="true">[{{ rodFrame }}]</span><span>{{ stripDots(t('dshLoading')) }}</span><span class="terminal-dots" aria-hidden="true"><span>.</span><span>.</span><span>.</span></span></p>
   <button v-if="history?.has_more" class="dsh-older" :disabled="loadingOlder || busy" @click="loadOlder"><span v-if="loadingOlder" class="terminal-rod" aria-hidden="true">[{{ rodFrame }}]</span> {{ t(loadingOlder ? 'dshLoading' : 'dshLoadOlder') }}</button>
   <article v-for="(m, idx) in filteredDisplayMessages" :key="m.sequence" :data-sequence="m.sequence" :data-chat-anchor="String(m.sequence)" class="dsh-message" :class="{user:m.role==='user'}"><div class="dsh-message-meta"><small class="dsh-role"><HarnessIcon v-if="m.role!=='user'" :session="selected" class="role-harness-icon" />{{ m.role==='user'?t('dshYou'):agentLabel }}</small><time v-if="formatMessageTime(m.created_at || m.createdAt || m.timestamp)" class="dsh-time">{{ formatMessageTime(m.created_at || m.createdAt || m.timestamp) }}</time><button type="button" class="dsh-copy-btn" @click="copyMessage(m)">{{ t(copiedSeq===m.sequence?'copied':'copyMessage') }}</button></div><MessageContent :message-sequence="m.sequence" :content="m.text" :thinking-steps="m.thinkingSteps || []" :plain="m.role==='user'" :stream="m.role!=='user' && idx===displayMessages.length-1 && m.sequence===streamSeq" /></article>
   <p v-if="dshLiveState && dshLiveState.status!=='live'" class="dsh-notice" role="status">{{ t(dshLiveState.status==='connecting'?'dshLiveConnecting':'dshLiveReconnecting') }}</p>
   <article v-for="m in dshLiveMessages" :key="'dsh-live-'+m.id" :data-chat-anchor="'live-'+m.id" class="dsh-message"><small><HarnessIcon :session="selected" class="role-harness-icon" />{{ agentLabel }}</small><MessageContent :message-sequence="m.sequence" :content="m.text" :stream="m.active" :live-streaming="Boolean(m.active)" /></article>
   <article v-for="m in nativeMessages" :key="m.id" :data-chat-anchor="m.id" class="dsh-message"><small><HarnessIcon :session="selected" class="role-harness-icon" />{{ agentLabel }}</small><MessageContent :message-sequence="m.sequence" :content="m.text" :stream="m.active" :live-streaming="Boolean(m.active)" /></article>
   <p v-if="inSessionSearchQuery.trim() && !filteredDisplayMessages.length" class="dsh-empty-search" role="status">{{ t('dshSearchNoMatches') }}</p>
    <NativeActivity v-for="record in nativeActivities" :key="'activity-'+record.id" :activity="record.activity" :busy-permission="busyPermission" :approval-errors="approvalErrors" @decide="(permission,option)=>decidePermission(record.id,permission,option)"/>
   <div v-if="pullUpDistance > 10" class="pull-up-refresh-hint" :class="{ready: pullUpDistance >= 36}" role="status" aria-live="polite"><span class="terminal-rod" aria-hidden="true">[{{ rodFrame }}]</span><span>{{ t(pullUpDistance >= 36 ? 'releaseToRefresh' : 'pullUpToRefresh') }}</span></div>
  </template>
  </div>
  </div>
  <div v-if="selected && (awayFromLatest || hasNewMessages)" class="dsh-new-msg-bar"><button type="button" class="dsh-new-msg-btn" @click="scrollToBottom" :aria-label="t('chatJumpLatest')" :title="t('chatJumpLatest')"><svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><path d="M12 4v16m-6-6 6 6 6-6"/></svg></button></div>
  <form v-if="selected" class="dsh-compose" @submit.prevent="send()">
   <div v-if="isExternalTerminalWaitingApproval && !isRemoteProtected && !takeoverPrompt" class="dsh-external-waiting-bar" role="status" aria-live="polite">
    <div class="dsh-external-waiting-head">
     <span class="dsh-external-waiting-title">
      <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z"/><line x1="12" y1="8" x2="12" y2="12"/><line x1="12" y1="16" x2="12.01" y2="16"/></svg>
      <strong>{{ t('externalTerminalWaitingTitle', { harness: agentLabel, pid: activeTerminalHolder?.pid || '?' }) }}</strong>
     </span>
     <span v-if="activeTerminalHolder?.tmux_target" class="dsh-tmux-badge">tmux · {{ activeTerminalHolder.tmux_target }}</span>
    </div>
    <p v-if="externalWaitingSummary" class="dsh-external-waiting-detail"><code>{{ externalWaitingSummary }}</code></p>
    <p v-if="externalTerminalError" class="dsh-external-waiting-err" role="alert">{{ externalTerminalError }}</p>
    <template v-if="activeTerminalHolder?.can_remote_confirm && Array.isArray(activeTerminalHolder?.waiting_options) && activeTerminalHolder.waiting_options.length">
     <p class="dsh-external-waiting-desc">{{ t('externalTerminalTmuxDesc') }}</p>
     <div class="dsh-tmux-options">
      <button
       v-for="opt in activeTerminalHolder.waiting_options"
       :key="opt.key"
       type="button"
       class="dsh-tmux-opt-btn"
       :class="{ 'is-primary': opt.index === 0, 'is-danger': /no,\s*cancel|reject|deny|取消|拒绝/i.test(opt.label) }"
       :disabled="externalTerminalBusy || sending"
       @click="sendExternalTerminalChoice(opt.index, false)"
      >
       <span class="dsh-tmux-opt-key">{{ opt.key }}</span>
       <span class="dsh-tmux-opt-label">{{ opt.label }}</span>
      </button>
     </div>
     <div class="dsh-takeover-actions">
      <button type="button" class="dsh-takeover-secondary" :disabled="externalTerminalBusy || sending" @click="takeoverExternalWaitingContinue">{{ t('externalTerminalTakeoverContinueBtn') }}</button>
      <button type="button" class="dsh-takeover-secondary" :disabled="externalTerminalBusy || busy" @click="forceRefresh">{{ t('externalTerminalRefreshBtn') }}</button>
     </div>
    </template>
    <template v-else>
     <p class="dsh-external-waiting-desc">{{ t('externalTerminalWaitingDesc') }}</p>
     <div class="dsh-takeover-actions">
      <button type="button" class="dsh-takeover-primary" :disabled="externalTerminalBusy || sending" @click="takeoverExternalWaitingContinue">{{ t('externalTerminalTakeoverContinueBtn') }}</button>
      <button type="button" class="dsh-takeover-secondary" :disabled="externalTerminalBusy || sending" @click="takeoverExternalWaitingSkip">{{ t('externalTerminalTakeoverSkipBtn') }}</button>
      <button type="button" class="dsh-takeover-secondary" :disabled="externalTerminalBusy || sending" @click="releaseExternalTerminalOnly">{{ t('externalTerminalReleaseOnlyBtn') }}</button>
      <button type="button" class="dsh-takeover-secondary" :disabled="externalTerminalBusy || busy" @click="forceRefresh">{{ t('externalTerminalRefreshBtn') }}</button>
     </div>
    </template>
   </div>
   <div v-if="takeoverPrompt && !isRemoteProtected" class="dsh-takeover-card" @keydown.esc.stop.prevent="cancelTakeover" role="alertdialog" :aria-label="t(activeTakeoverKeys.title)">
    <div class="dsh-takeover-body">
     <strong>{{ t(activeTakeoverKeys.title) }}</strong>
     <p>{{ t(activeTakeoverKeys.desc, {pid: takeoverPrompt?.pid || '?'}) }}</p>
    </div>
    <div class="dsh-takeover-actions">
     <button type="button" class="dsh-takeover-primary" :disabled="sending" @click="confirmTakeoverSend">{{ t('claudeTakeoverSendBtn') }}</button>
     <button type="button" class="dsh-takeover-secondary" :disabled="sending" @click="takeoverPrompt = null">{{ t('claudeKeepBoardBtn') }}</button>
     <button type="button" class="dsh-takeover-secondary" :disabled="sending" @click="cancelTakeover">{{ t('claudeCancelTakeoverBtn') }}</button>
    </div>
   </div>
   <div v-if="pendingPermissionElevation && pendingPermissionElevation.sessionId === selected?.id" class="dsh-takeover-card" @keydown.esc.stop.prevent="cancelPermissionElevation" role="alertdialog" :aria-label="t('permissionElevateConfirmTitle')">
    <div class="dsh-takeover-body">
     <strong>{{ t('permissionElevateConfirmTitle') }}</strong>
     <p>{{ t('permissionElevateConfirmDesc') }}</p>
    </div>
    <div class="dsh-takeover-actions">
     <button type="button" class="dsh-takeover-primary" :disabled="switchingPermissionMode" @click="confirmPermissionElevation">{{ t('permissionElevateConfirmBtn') }}</button>
     <button type="button" class="dsh-takeover-secondary" :disabled="switchingPermissionMode" @click="cancelPermissionElevation">{{ t('permissionElevateCancelBtn') }}</button>
    </div>
   </div>
   <section v-if="pendingNativeApprovals.length" class="dsh-pending-approval-bar" role="region" aria-live="polite">
    <div class="dsh-pending-approval-head">
     <span class="dsh-pending-approval-title-group">
      <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z"/></svg>
      <strong>{{ t('nativeApprovalBannerTitle', { count: pendingNativeApprovals.length }) }}</strong>
     </span>
     <span class="dsh-pending-approval-meta">
      <small class="dsh-pending-ttl">{{ t('nativeApprovalRemainingMin', { minutes: remainingBarMinutes(pendingNativeApprovals[0].approval) }) }}</small>
      <button v-if="approvalNotifyPermission === 'default'" type="button" class="dsh-pending-link-btn" @click="enableApprovalAlerts">{{ t('approvalNotifyEnableShort') }}</button>
      <button type="button" class="dsh-pending-link-btn" @click="scrollToNativeApproval(pendingNativeApprovals[0].approval.permission_id)">{{ t('nativeApprovalJumpCard') }}</button>
     </span>
    </div>
    <p class="dsh-pending-approval-detail">{{ isQuestionApproval(pendingNativeApprovals[0].approval) ? t('nativeQuestionTitle') : (pendingNativeApprovals[0].approval.title || t('nativeApprovalLocal')) }}<span v-if="formatBarApprovalDetail(pendingNativeApprovals[0].approval)"> · {{ formatBarApprovalDetail(pendingNativeApprovals[0].approval) }}</span></p>
    <p v-if="approvalErrors[pendingNativeApprovals[0].approval.permission_id]" class="dsh-pending-approval-err" role="alert">{{ t(approvalErrors[pendingNativeApprovals[0].approval.permission_id]) }}</p>
    <div class="dsh-pending-approval-actions" :class="{ 'is-decision-options': isQuestionApproval(pendingNativeApprovals[0].approval) }">
     <template v-if="isQuestionApproval(pendingNativeApprovals[0].approval) || (pendingNativeApprovals[0].approval.options || []).filter(o => o.kind === 'allow_once').length <= 2">
      <button
       v-for="option in (pendingNativeApprovals[0].approval.options || []).filter(o => o.kind === 'allow_once')"
       :key="'bar-opt-' + option.id"
       type="button"
       class="dsh-takeover-primary"
       :class="{ 'is-recommended': isRecommendedDecisionOption(option) }"
       :disabled="!!busyPermission || approvalErrors[pendingNativeApprovals[0].approval.permission_id] === 'nativeApprovalRevoked'"
       @click="decidePermission(pendingNativeApprovals[0].requestId, pendingNativeApprovals[0].approval.permission_id, option.id)"
      >{{ barApprovalOptionLabel(option) }}</button>
     </template>
     <button
      v-else
      type="button"
      class="dsh-takeover-primary"
      @click="scrollToNativeApproval(pendingNativeApprovals[0].approval.permission_id)"
     >{{ t('nativeApprovalViewChoices') }}</button>
     <button
      type="button"
      class="dsh-takeover-secondary"
      :disabled="!!busyPermission"
      @click="decidePermission(pendingNativeApprovals[0].requestId, pendingNativeApprovals[0].approval.permission_id, null)"
     >{{ t('nativeRejectOnce') }}</button>
    </div>
    <form
     v-if="isQuestionApproval(pendingNativeApprovals[0].approval)"
     class="dsh-decision-custom-row"
     @submit.prevent="submitCustomDecision(pendingNativeApprovals[0].requestId, pendingNativeApprovals[0].approval.permission_id)"
    >
     <input
      v-model="decisionCustomDraft"
      type="text"
      class="dsh-decision-custom-input"
      :placeholder="t('decisionCustomReplyPlaceholder')"
      :disabled="!!busyPermission"
     />
     <button
      type="submit"
      class="dsh-takeover-secondary"
      :disabled="!!busyPermission || !decisionCustomDraft.trim()"
     >{{ t('decisionCustomReplySend') }}</button>
    </form>
   </section>
   <section v-if="dshQuestions.length" class="dsh-question-notice" aria-live="polite">
    <div class="dsh-question-top">
     <strong>{{ t(dshQuestionBlocking ? 'dshQuestionWaiting' : 'dshQuestionOpen') }}</strong>
     <a v-if="dshQuestionSource" :href="dshQuestionSource" target="_blank" rel="noopener noreferrer">{{ t('dshQuestionOpenSource') }}</a>
    </div>
    <p>{{ dshQuestions.every(canAnswerDshRequest) ? t('dshQuestionReplyInlineHint') : t('dshQuestionReplyInSource') }}</p>
    <div v-for="request in dshQuestions" :key="request.call_id" class="dsh-question-card">
     <template v-if="canAnswerDshRequest(request)">
      <div v-for="(item,qIdx) in request.questions" :key="item.id || qIdx" class="dsh-question-item">
       <div class="dsh-question-item-head">
        <span v-if="item.header" class="dsh-question-header">{{ item.header }}</span>
        <span v-if="item.multi_select" class="dsh-question-badge">{{ t('dshQuestionMultiSelect') }}</span>
       </div>
       <p class="dsh-question-prompt">{{ item.question }}</p>
       <details v-if="item.detail" class="dsh-question-detail">
        <summary>{{ t('dshQuestionDetailToggle') }}</summary>
        <pre class="dsh-question-detail-body">{{ item.detail }}</pre>
       </details>
       <div v-if="item.options?.length" class="dsh-question-options">
        <button v-for="(option,optIdx) in item.options" :key="optIdx" type="button" class="dsh-question-option" :class="{ selected: isDshOptionSelected(request.call_id, item.id, option.label) }" :aria-pressed="isDshOptionSelected(request.call_id, item.id, option.label)" :disabled="!!dshQuestionBusy[request.call_id]" @click="toggleDshOption(request, item, option.label)">
         <span class="dsh-question-option-label">{{ option.label }}</span>
         <small v-if="option.description" class="dsh-question-option-desc">{{ option.description }}</small>
        </button>
       </div>
       <textarea rows="2" class="dsh-question-custom" :value="getDshAnswerDraft(request.call_id, item.id).custom" :placeholder="item.options?.length ? t('dshQuestionCustomOptional') : t('dshQuestionCustomRequired')" :disabled="!!dshQuestionBusy[request.call_id]" @input="setDshCustomAnswer(request, item, $event.target.value)" @keydown.ctrl.enter.prevent="submitDshQuestion(request)" @keydown.meta.enter.prevent="submitDshQuestion(request)" />
      </div>
      <p v-if="dshQuestionErrors[request.call_id]" class="dsh-question-error" role="alert">{{ dshQuestionErrors[request.call_id] }}</p>
      <div class="dsh-question-actions">
       <button type="button" class="dsh-question-submit" :disabled="!canSubmitDshQuestion(request)" @click="submitDshQuestion(request)">{{ t(dshQuestionBusy[request.call_id] ? 'dshQuestionSubmitting' : 'dshQuestionSubmit') }}</button>
      </div>
     </template>
     <details v-else open>
      <summary>{{ t('dshQuestionDetails') }}</summary>
      <div v-for="(item,index) in request.questions" :key="index">
       <p>{{ item.question }}</p>
       <ul v-if="item.options?.length"><li v-for="(option,optIndex) in item.options" :key="optIndex">{{ option.label }} <small v-if="option.description">{{ option.description }}</small></li></ul>
      </div>
     </details>
    </div>
   </section>
   <p v-if="activityLabel && !dshQuestionBlocking && !dshStop" class="dsh-activity" role="status" aria-live="polite"><span class="terminal-rod" aria-hidden="true">[{{ rodFrame }}]</span> <span>{{activityLabel}}</span><span class="terminal-dots" aria-hidden="true"><span>.</span><span>.</span><span>.</span></span></p>
   <div v-if="syncStatus==='offline_cached' && syncStatusLabel" class="dsh-offline-strip" role="status" aria-live="polite">
    <span>{{ syncStatusLabel }}</span>
   </div>
   <div v-if="queuedMessages.length || remotePendingSteer" class="dsh-queue-bar" role="region" :aria-label="t('chatQueueRegionAria')">
    <div class="dsh-queue-header">
     <div class="dsh-queue-meta">
      <span class="dsh-queue-badge" :class="{ paused: remoteQueuePaused && !remotePendingSteer }">
       {{
        remotePendingSteer
         ? t('chatQueueSteeringBadge')
         : remoteQueuePaused
          ? t('chatQueuePausedCount', { count: queuedMessages.length })
          : t('chatQueuePendingCount', { count: queuedMessages.length })
       }}
      </span>
      <span v-if="remotePendingSteer" class="dsh-queue-preview">{{ remotePendingSteer.text }}</span>
     </div>
     <div v-if="queuedMessages.length" class="dsh-queue-actions">
      <button v-if="remoteQueuePaused && !isRemoteBusy" type="button" class="dsh-queue-btn primary" @click="resumeRemoteQueue">{{ t('chatQueueResumeAll') }}</button>
      <button type="button" class="dsh-queue-btn" @click="clearRemoteQueue">{{ t('chatQueueClear') }}</button>
     </div>
    </div>
    <ul v-if="queuedMessages.length" class="dsh-queue-list">
     <li v-for="item in queuedMessages" :key="item.id" class="dsh-queue-item">
      <template v-if="editingRemoteQueueId === item.id">
       <input v-model="editingRemoteQueueText" type="text" class="dsh-queue-edit-input" :aria-label="t('chatQueueEditInputAria')" @keydown.enter.prevent="saveEditRemoteQueuedItem(item.id)" @keydown.esc.prevent="cancelEditRemoteQueuedItem" />
       <div class="dsh-queue-item-actions">
        <button type="button" class="dsh-queue-btn primary" @click="saveEditRemoteQueuedItem(item.id)">{{ t('chatQueueSaveEdit') }}</button>
        <button type="button" class="dsh-queue-btn" @click="cancelEditRemoteQueuedItem">{{ t('chatQueueCancelEdit') }}</button>
       </div>
      </template>
      <template v-else>
       <span class="dsh-queue-item-text" :title="item.text">{{ item.text }}</span>
       <div class="dsh-queue-item-actions">
        <button v-if="isRemoteBusy" type="button" class="dsh-queue-btn primary" :disabled="Boolean(remotePendingSteer)" @click="steerRemoteQueuedMessage(item.id)">{{ t('chatQueueSteerNow') }}</button>
        <button v-else type="button" class="dsh-queue-btn primary" @click="sendRemoteQueuedItemNow(item.id)">{{ t('chatQueueSendItemNow') }}</button>
        <button type="button" class="dsh-queue-btn" @click="startEditRemoteQueuedItem(item)">{{ t('chatQueueEdit') }}</button>
        <button type="button" class="dsh-queue-btn danger" @click="removeRemoteQueuedItem(item.id)">{{ t('chatQueueDelete') }}</button>
       </div>
      </template>
     </li>
    </ul>
    <p class="dsh-queue-disclaimer">{{ t('chatQueueSteerDisclaimer') }}</p>
   </div>
   <div class="dsh-compose-box">
    <div v-if="modelPickerOpen && (supportsModelOverride || supportsEffortOverride)" ref="modelPickerRef" class="dsh-model-popover" role="dialog" :aria-label="t('sessionModelPickerAria')" @click.stop>
     <div class="dsh-model-popover-head">
      <strong>{{ t('sessionModelLabel') }}</strong>
      <button type="button" class="dsh-model-popover-close" :aria-label="t('sessionConfigDone')" @click="modelPickerOpen = false">{{ t('sessionConfigDone') }}</button>
     </div>
     <div v-if="supportsModelOverride" class="dsh-model-popover-list" role="listbox" :aria-label="t('sessionModelLabel')">
      <button
        v-for="opt in modelOptions"
        :key="opt.value || '__default__'"
        type="button"
        class="dsh-model-popover-item"
        :class="{ selected: selectedModel === opt.value }"
        role="option"
        :aria-selected="selectedModel === opt.value"
        @click="onSelectSessionModel(opt.value); if (!supportsEffortOverride) modelPickerOpen = false;"
      >
       <span>{{ opt.label }}</span>
       <svg v-if="selectedModel === opt.value" viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M20 6 9 17l-5-5"/></svg>
      </button>
     </div>
     <div v-if="supportsEffortOverride" class="dsh-model-popover-effort">
      <span class="dsh-model-popover-effort-label">{{ t('sessionEffortLabel') }}</span>
      <div class="dsh-effort-pills" role="radiogroup" :aria-label="t('sessionEffortLabel')">
       <button
        v-for="opt in effortOptions"
        :key="opt.value || '__default_effort__'"
        type="button"
        class="dsh-effort-pill"
        :class="{ selected: selectedEffort === opt.value }"
        role="radio"
        :aria-checked="selectedEffort === opt.value"
        @click="onSelectSessionEffort(opt.value)"
       >{{ opt.label }}</button>
      </div>
     </div>
    </div>
    <p v-if="history?.execution_enabled===false || selected?.execution_enabled===false" role="status">{{t('toolPolicyDisabled')}}</p>
    <textarea ref="composerInput" v-model="draft" :disabled="history?.execution_enabled===false || selected?.execution_enabled===false || isClaudeRemoteControl" :placeholder="t(isClaudeRemoteControl ? 'claudeRemoteControlTitle' : 'dshPrompt')" :aria-label="t('dshPrompt')" rows="2" @keydown="onComposeKeydown" @paste="onComposerPaste" @dragover.prevent @drop.prevent="onComposerDrop"></textarea>
    <div v-if="uploadProgressSummary.activeCount > 0" class="composer-upload-bar" role="status" aria-live="polite">
     <span class="composer-upload-label">{{ t('attachmentUploadSummary', { count: uploadProgressSummary.activeCount, total: uploadProgressSummary.totalCount, pct: uploadProgressSummary.pct }) }}</span>
     <div class="composer-upload-track"><div class="composer-upload-fill" :style="{ width: uploadProgressSummary.pct + '%' }"></div></div>
    </div>
    <div v-if="attachments.length" class="composer-attachments"><span v-for="att in attachments" :key="att.id" class="composer-attachment-chip"><img v-if="(att.thumbUrl || att.base64) && att.type?.startsWith('image/')" :src="att.thumbUrl || ('data:' + att.type + ';base64,' + att.base64)" alt="" class="chip-thumb" /><span class="chip-file-name">{{ att.name }}</span><span v-if="att.status==='preparing'" class="chip-upload-status">{{ t('attachmentPreparing') }}</span><span v-else-if="att.status==='uploading'" class="chip-upload-status">{{ t('attachmentUploading', { pct: att.progress || 0 }) }}</span><span v-else-if="att.status==='staged'" class="chip-upload-status staged">{{ t('attachmentStaged') }}</span><span v-else-if="att.status==='ready'" class="chip-upload-status staged">{{ t('attachmentReady') }}</span><template v-else-if="att.status==='error'"><span class="chip-upload-status error" :title="att.errorReason || t('attachmentUploadFailed')">{{ t('attachmentUploadFailed') }}</span><button type="button" class="chip-retry-btn" @click="retryAttachmentUpload(att)">{{ t('attachmentRetry') }}</button></template><span v-if="att.status==='preparing' || att.status==='uploading'" class="chip-progress-track"><span class="chip-progress-fill" :style="{ width: (att.progress || 0) + '%' }"></span></span><button type="button" class="chip-remove-btn" :aria-label="t('removeAttachment')" @click="removeAttachment(att.id)">×</button></span></div>
    <div class="dsh-compose-toolbar">
     <div class="dsh-compose-left-tools">
      <input ref="fileInput" type="file" multiple class="visually-hidden" @change="onFilesSelected" />
      <button type="button" class="composer-tool-btn" :disabled="history?.execution_enabled===false || selected?.execution_enabled===false || isClaudeRemoteControl" :title="t('attachFileBtn')" :aria-label="t('attachFileBtn')" @click="openFilePicker"><svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m21.44 11.05-9.19 9.19a6 6 0 0 1-8.49-8.49l8.57-8.57A4 4 0 1 1 18 8.84l-8.59 8.57a2 2 0 0 1-2.83-2.83l8.49-8.48"/></svg></button>
      <button type="button" class="composer-tool-btn voice-btn" :class="{recording:isListening}" :disabled="history?.execution_enabled===false || selected?.execution_enabled===false || isClaudeRemoteControl" :title="t(isListening ? 'voiceInputListening' : 'voiceInputBtn')" :aria-label="t(isListening ? 'voiceInputListening' : 'voiceInputBtn')" @click="toggleVoiceInput"><svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 2a3 3 0 0 0-3 3v7a3 3 0 0 0 6 0V5a3 3 0 0 0-3-3Z"/><path d="M19 10v2a7 7 0 0 1-14 0v-2"/><line x1="12" y1="19" x2="12" y2="22"/></svg></button>
      <button
        v-if="supportsModelOverride || supportsEffortOverride"
        ref="modelPillRef"
        type="button"
        class="composer-model-pill dsh-composer-model-pill"
        :disabled="sending || history?.execution_enabled===false || selected?.execution_enabled===false || isClaudeRemoteControl"
        :aria-label="t('sessionModelPickerAria')"
        :aria-expanded="modelPickerOpen"
        @click.stop="modelPickerOpen = !modelPickerOpen"
      >
       <HarnessIcon :session="selected" class="pill-logo" />
       <span class="pill-model-name">{{ composerModelPillLabel }}</span>
       <svg class="inline-svg-xs" viewBox="0 0 24 24" aria-hidden="true"><path d="m6 9 6 6 6-6" /></svg>
      </button>
     </div>
     <div class="composer-right-actions">
      <button v-if="canStopDsh" type="button" class="composer-stop-btn" :disabled="!!dshStop || sending" @click="stopDsh">{{ t(dshStop ? 'dshStopChecking' : 'dshStop') }}</button>
      <button v-else-if="cancellableRequest" type="button" class="composer-stop-btn" :disabled="cancelBusy || cancelRequest===cancellableRequest" @click="cancelNative">{{ t(cancelRequest===cancellableRequest?'nativeCancelPending':'nativeCancel') }}</button>
      <button type="submit" class="composer-submit-btn" :title="sendDisabledReason || t('send')" :disabled="attachmentsUploading || history?.execution_enabled===false || selected?.execution_enabled===false || isClaudeRemoteControl || !!pending || nativeUnresolved || dshQuestionBlocking || (!draft.trim() && !attachments.length) || !isSessionResumable">{{ t(sending?'dshSending':'send') }}</button>
     </div>
    </div>
   </div>
   <p v-if="sendDisabledReason && !pending && (draft.trim() || attachments.length) && !sending" class="dsh-send-blocked-hint" role="status">{{ sendDisabledReason }} <button v-if="nativeUnresolved" type="button" @click="dismissNativeUnresolved">{{ t('dshUnlockEdit') }}</button></p>
   <p v-if="pending && !sending" role="status">{{ t('dshUncertain') }} <button type="button" @click="checkReceipt">{{ t('dshCheckReceipt') }}</button> <button type="button" @click="dismissPending">{{ t('dshUnlockEdit') }}</button></p>
  </form>
 </section>
 <SessionArtifactsPanel
   :artifacts="sessionArtifacts"
   :open="artifactsPanelOpen"
   @close="setArtifactsPanelOpen(false)"
   @preview-file="({ path, messageSequence }) => openAssetPreview(path, messageSequence)"
   @jump-message="jumpToArtifactMessage"
   @quote-file="onQuoteToPrompt"
   @review-html="onReviewHtmlArtifact"
 />
 </div>
</template>
<style scoped>
.dsh-question-notice{max-height:46vh;overflow:auto;padding:12px 14px;border:1px solid var(--accent-primary);border-radius:var(--radius-card);background:var(--bg-secondary);overflow-wrap:anywhere;display:flex;flex-direction:column;gap:8px}
.dsh-sessions.embedded .dsh-question-notice{width:min(100%, 46rem);margin:0 auto;box-sizing:border-box}
.dsh-question-notice p{margin:0;color:var(--text-secondary);font-size:.82rem}.dsh-question-notice details{margin-top:0}.dsh-question-notice ul{margin:4px 0;padding-inline-start:1.5rem}
.dsh-question-top{display:flex;align-items:center;justify-content:space-between;gap:8px;flex-wrap:wrap}
.dsh-question-top strong{font-size:.9rem;color:var(--text-primary)}
.dsh-question-card{padding-top:8px;border-top:1px solid var(--border-color);display:flex;flex-direction:column;gap:8px}
.dsh-question-item{display:flex;flex-direction:column;gap:6px}
.dsh-question-item-head{display:flex;align-items:center;gap:6px;flex-wrap:wrap}
.dsh-question-header,.dsh-question-badge{font-size:.72rem;padding:1px 7px;border-radius:999px;border:1px solid var(--border-color);background:var(--bg-primary);color:var(--text-secondary)}
.dsh-question-badge{border-color:var(--accent-primary);color:var(--accent-primary)}
.dsh-question-notice .dsh-question-prompt{color:var(--text-primary);font-size:.88rem;font-weight:500;line-height:1.45}
.dsh-question-detail{margin-top:2px;font-size:.8rem}
.dsh-question-detail summary{padding:2px 0;color:var(--text-secondary)}
.dsh-question-detail-body{margin:4px 0 0;padding:8px 10px;border-radius:var(--radius-btn);border:1px solid var(--border-color);background:var(--bg-primary);color:var(--text-primary);white-space:pre-wrap;font-size:.78rem}
.dsh-question-options{display:flex;flex-direction:column;gap:6px}
.dsh-question-option{display:flex;flex-direction:column;align-items:flex-start;text-align:left;gap:2px;width:100%;padding:8px 10px;border-radius:var(--radius-btn);border:1px solid var(--border-color);background:var(--bg-primary);color:var(--text-primary);cursor:pointer;transition:border-color .15s ease,background-color .15s ease}
.dsh-question-option:hover:not(:disabled){border-color:var(--accent-primary)}
.dsh-question-option.selected{border-color:var(--accent-primary);background:color-mix(in srgb, var(--accent-primary) 12%, var(--bg-primary))}
.dsh-question-option-label{font-size:.85rem;font-weight:600;color:var(--text-primary)}
.dsh-question-option-desc{font-size:.76rem;color:var(--text-secondary)}
.dsh-question-custom{width:100%;box-sizing:border-box;min-height:2.4rem;resize:vertical;padding:6px 10px;font-size:.84rem;border:1px solid var(--border-color);border-radius:var(--radius-btn);background:var(--bg-primary);color:var(--text-primary)}
.dsh-question-custom:focus{outline:none;border-color:var(--accent-primary)}
.dsh-question-notice .dsh-question-error{color:var(--color-error);font-size:.8rem}
.dsh-question-actions{display:flex;justify-content:flex-end;gap:8px}
.dsh-question-submit{padding:6px 14px;border-radius:var(--radius-btn);border:1px solid var(--accent-primary);background:var(--accent-primary);color:var(--bg-primary);font-size:.82rem;font-weight:600;cursor:pointer}
.dsh-question-submit:disabled{opacity:.45;cursor:not-allowed}

.dsh-sessions{min-width:0;max-width:100%;padding:16px;border:1px solid var(--border-color);border-radius:var(--radius-modal);background:var(--bg-primary)}
.dsh-sessions.embedded{border:0;border-radius:0;padding:0;flex:1;min-height:0;overflow:hidden;display:flex;flex-direction:column;width:100%}
.dsh-sessions.embedded .dsh-reader{min-height:0;flex:1;overflow-y:auto;overflow-x:hidden;scrollbar-gutter:stable;overflow-anchor:none;padding:12px 8px;overscroll-behavior:contain}
.dsh-sessions.embedded .dsh-reader [data-chat-content]{width:min(100%, 46rem);margin:0 auto;padding:0 8px;box-sizing:border-box}
.dsh-sessions.embedded .dsh-compose{width:100%;align-items:center;background:var(--bg-primary);border-top:1px solid var(--border-color)}
.dsh-sessions.embedded .dsh-compose-box{width:min(100%, 46rem);margin:0 auto;box-sizing:border-box}
.dsh-sessions.embedded .dsh-new-msg-bar{max-width:46rem;margin:0 auto}.dsh-reader{min-height:0;flex:1;overflow-y:auto;overflow-x:hidden;scrollbar-gutter:stable;overflow-anchor:none;padding:12px;overscroll-behavior:contain}.dsh-compose{flex-shrink:0;padding:8px 12px 10px;background:var(--bg-primary);border-top:1px solid var(--border-color);display:flex;flex-direction:column;gap:6px}.dsh-compose-box{border:1px solid var(--border-color);border-radius:var(--radius-card);padding:7px 10px;background:var(--bg-secondary);display:flex;flex-direction:column;gap:6px;transition:border-color .15s ease}.dsh-compose-box:focus-within{border-color:var(--accent-primary)}.dsh-compose-box textarea{width:100%;border:0;outline:none;background:transparent;padding:2px;resize:none;field-sizing:content;min-height:2.6rem;max-height:min(34dvh,15rem);line-height:1.45;overflow-y:auto}.dsh-compose-toolbar{display:flex;align-items:center;justify-content:space-between;gap:8px}.dsh-compose-left-tools{display:flex;align-items:center;gap:6px;min-width:0;flex:1;flex-wrap:wrap}.dsh-older{display:block;margin:8px auto;background:transparent;border:0;color:var(--text-secondary)}header,.dsh-tools{display:flex;align-items:center;gap:8px;flex-wrap:wrap}h3,h4{margin:0;overflow-wrap:anywhere}select,input,textarea{min-width:0;max-width:100%;color:var(--text-primary);background:var(--bg-secondary);border:1px solid var(--border-color);border-radius:8px;padding:8px}select,input{flex:1}button{max-width:100%;white-space:normal}details{margin-top:10px}summary{overflow-wrap:anywhere;cursor:pointer;padding:8px 0}.dsh-note,small{color:var(--text-secondary);overflow-wrap:anywhere}.dsh-sync-pill{display:inline-flex;align-items:center;gap:5px;font-size:.75rem;padding:2px 8px;border-radius:999px;background:var(--bg-primary);color:var(--text-secondary);border:1px solid var(--border-color)}.dsh-tools .dsh-sync-pill{margin-left:auto}.dsh-sync-pill.active{color:var(--accent-primary);border-color:var(--accent-primary)}.dsh-session{display:flex;flex-direction:column;text-align:left;width:100%;gap:5px;margin-top:5px;padding:10px}.dsh-session strong{overflow-wrap:anywhere}.dsh-message{min-width:0;margin-top:20px;overflow-wrap:anywhere}.dsh-message-meta{display:flex;align-items:center;gap:8px;margin-bottom:6px;flex-wrap:wrap}.dsh-message.user{background:var(--bg-secondary);border-radius:var(--radius-card);padding:14px 16px;width:fit-content;max-width:88%;margin-left:auto}.dsh-message.user .dsh-message-meta{justify-content:flex-end}.dsh-message:not(.user){padding:4px 2px}.dsh-time{font-size:.75rem;color:var(--text-secondary)}.dsh-copy-btn{padding:2px 8px;font-size:.75rem;border-radius:6px;border:1px solid var(--border-color);background:var(--bg-secondary);color:var(--text-secondary);cursor:pointer}@media(hover:hover) and (pointer:fine){.dsh-copy-btn{opacity:0;transition:opacity .15s ease}.dsh-message:hover .dsh-copy-btn,.dsh-copy-btn:focus-visible{opacity:1}}.dsh-new-msg-bar{height:0;position:relative;z-index:2;display:flex;justify-content:flex-end;padding:0 20px;background:transparent;transform:translateY(-46px)}.dsh-new-msg-btn{display:grid;place-items:center;width:36px;height:36px;padding:6px;border-radius:999px;border:1px solid var(--border-color);background:var(--bg-secondary);color:var(--accent-primary);font-size:.82rem;cursor:pointer}.dsh-activity{margin:0;display:flex;align-items:center;gap:6px;color:var(--text-secondary);font-size:.82rem}.dsh-compose p{width:100%;margin:0}
.dsh-holder-pill{display:inline-flex;align-items:center;gap:6px;font-size:.75rem;padding:2px 8px;border-radius:999px;background:var(--bg-secondary);color:var(--text-primary);border:1px solid var(--accent-primary)}
.dsh-holder-takeover-btn{padding:1px 7px;border-radius:999px;border:0;background:var(--accent-primary);color:var(--bg-primary);font-size:.72rem;font-weight:600;cursor:pointer}
.dsh-remote-control-banner{margin:8px 0;padding:10px 12px;border-radius:var(--radius-card);border:1px solid var(--accent-primary);background:var(--bg-secondary);display:flex;flex-direction:column;gap:4px}
.dsh-remote-control-banner strong{font-size:.84rem;color:var(--accent-primary)}.dsh-remote-control-banner p{margin:0;font-size:.8rem;color:var(--text-secondary)}
.dsh-bob-holder-pill{display:inline-flex;align-items:center;gap:6px;font-size:.75rem;padding:2px 8px;border-radius:999px;background:var(--bg-secondary);color:var(--text-primary);border:1px solid var(--border-color)}
.dsh-bob-release-btn,.dsh-terminal-cmd-btn{padding:1px 7px;border-radius:999px;border:1px solid var(--border-color);background:var(--bg-primary);color:var(--text-primary);font-size:.72rem;font-weight:600;cursor:pointer}
.dsh-terminal-cmd-btn.active{border-color:var(--accent-primary);color:var(--accent-primary)}
.dsh-handoff-card{margin:8px 0;padding:10px 12px;border-radius:var(--radius-card);border:1px solid var(--border-color);background:var(--bg-secondary);display:flex;flex-direction:column;gap:6px}
.dsh-handoff-head{display:flex;align-items:center;justify-content:space-between;gap:8px}
.dsh-handoff-head strong{font-size:.84rem;color:var(--text-primary)}
.dsh-handoff-card p{margin:0;font-size:.78rem;color:var(--text-secondary)}
.dsh-handoff-close{border:0;background:transparent;color:var(--text-secondary);cursor:pointer;display:inline-flex;align-items:center;padding:2px}
.dsh-handoff-cmd-row{display:flex;align-items:center;gap:8px;flex-wrap:wrap}
.dsh-handoff-cmd-row code{flex:1;min-width:180px;padding:6px 8px;border-radius:var(--radius-btn);background:var(--bg-primary);color:var(--text-primary);border:1px solid var(--border-color);font-size:.76rem;overflow-x:auto;white-space:nowrap}
.dsh-handoff-cmd-row button{display:inline-flex;align-items:center;gap:4px}
.dsh-interrupted-banner{margin:8px 0;padding:10px 12px;border-radius:var(--radius-card);border:1px solid var(--color-warning);background:color-mix(in srgb, var(--color-warning) 10%, var(--bg-secondary));display:flex;flex-direction:column;gap:8px}
.dsh-interrupted-text strong{display:block;font-size:.84rem;color:var(--text-primary);margin-bottom:2px}
.dsh-interrupted-text p{margin:0;font-size:.8rem;color:var(--text-secondary);line-height:1.4}
.dsh-interrupted-actions{display:flex;gap:8px;flex-wrap:wrap}
.dsh-takeover-card{padding:10px 12px;border-radius:var(--radius-card);border:1px solid var(--accent-primary);background:var(--bg-secondary);display:flex;flex-direction:column;gap:8px}
.dsh-external-waiting-bar{width:100%;box-sizing:border-box;padding:10px 12px;border-radius:var(--radius-card);border:1px solid var(--color-warning);background:color-mix(in srgb, var(--color-warning) 10%, var(--bg-secondary));display:flex;flex-direction:column;gap:6px}
.dsh-sessions.embedded .dsh-external-waiting-bar{width:min(100%, 46rem);margin:0 auto}
.dsh-external-waiting-head{display:flex;align-items:center;justify-content:space-between;gap:8px}
.dsh-external-waiting-title{display:inline-flex;align-items:center;gap:6px;font-size:.86rem;color:var(--text-primary)}
.dsh-external-waiting-title svg{color:var(--color-warning);flex-shrink:0}
.dsh-external-waiting-detail{margin:0}
.dsh-external-waiting-detail code{display:block;padding:5px 8px;border-radius:var(--radius-btn);background:var(--bg-primary);border:1px solid var(--border-color);color:var(--text-primary);font-size:.76rem;white-space:pre-wrap;overflow-wrap:anywhere}
.dsh-external-waiting-desc{margin:0;font-size:.79rem;color:var(--text-secondary);line-height:1.45}
.dsh-takeover-body strong{display:block;font-size:.85rem;color:var(--text-primary);margin-bottom:2px}.dsh-takeover-body p{margin:0;font-size:.8rem;color:var(--text-secondary)}
.dsh-takeover-actions{display:flex;gap:8px;flex-wrap:wrap}
.dsh-takeover-primary,.dsh-takeover-secondary{padding:5px 12px;border-radius:var(--radius-btn);font-size:.78rem;font-weight:600;cursor:pointer;border:1px solid var(--border-color)}
.dsh-takeover-primary{background:var(--accent-primary);color:var(--bg-primary);border-color:var(--accent-primary)}
.dsh-takeover-secondary{background:var(--bg-primary);color:var(--text-secondary)}
.dsh-permission-mode-select.custom-select-wrapper{flex:0 0 auto;width:auto;min-width:0}
.dsh-permission-mode-select :deep(.custom-select-trigger){min-height:1.8rem;height:1.8rem;padding:0 8px;font-size:.76rem;border-radius:var(--radius-btn);background:var(--bg-primary);color:var(--text-secondary);border:1px solid var(--border-color);gap:4px}
.dsh-permission-mode-select :deep(.custom-select-trigger:hover:not(.disabled)){color:var(--text-primary);border-color:var(--accent-primary)}
.dsh-permission-mode-select :deep(.custom-select-chevron){width:.75rem;height:.75rem}
.dsh-session-item{display:flex;align-items:center;gap:6px;width:100%;margin-top:5px;position:relative}.dsh-session-item .dsh-session{flex:1;min-width:0;margin-top:0}.dsh-session-archive-btn{flex-shrink:0;padding:6px;border-radius:6px;border:1px solid var(--border-color);background:var(--bg-secondary);color:var(--text-secondary);cursor:pointer;opacity:0.6;transition:opacity .15s ease}.dsh-session-item:hover .dsh-session-archive-btn,.dsh-session-archive-btn:focus-visible{opacity:1}.dsh-session-unarchive-btn{flex-shrink:0;padding:4px 8px;font-size:.75rem;border-radius:6px;border:1px solid var(--border-color);background:var(--bg-secondary);color:var(--text-secondary);cursor:pointer}.dsh-test-group{margin-top:14px;border-top:1px dashed var(--border-color);padding-top:8px}.dsh-test-group summary{color:var(--text-secondary);cursor:pointer;display:inline-flex;align-items:center;gap:6px}.dsh-test-group summary svg{color:var(--accent-primary)}.dsh-archived-group{margin-top:16px;border-top:1px dashed var(--border-color);padding-top:8px}.dsh-archived-group summary{color:var(--text-secondary)}.composer-tool-btn.voice-btn.recording{color:var(--color-error);animation:pulse-mic 1.2s infinite ease-in-out}@keyframes pulse-mic{0%,100%{opacity:1;transform:scale(1)}50%{opacity:0.5;transform:scale(1.15)}}.dsh-search-snippet{display:block;margin-top:2px;font-style:italic;color:var(--accent-primary);overflow:hidden;text-overflow:ellipsis;white-space:nowrap}.dsh-search-toggle-btn{padding:4px 8px;border-radius:6px;border:1px solid var(--border-color);background:var(--bg-secondary);color:var(--text-secondary);cursor:pointer;display:inline-flex;align-items:center}.dsh-search-toggle-btn.active{color:var(--accent-primary);border-color:var(--accent-primary)}.dsh-session-search-bar{display:flex;align-items:center;gap:8px;padding:6px 0;width:100%}.dsh-session-search-bar input{flex:1;padding:6px 10px;font-size:.85rem}.dsh-search-count{font-size:.78rem;color:var(--accent-primary);white-space:nowrap}.dsh-search-clear{background:transparent;border:0;color:var(--text-secondary);cursor:pointer;padding:4px 8px;font-size:1rem}.dsh-empty-search{padding:16px;text-align:center;color:var(--text-secondary);font-size:.85rem}.composer-attachment-chip .chip-thumb{width:22px;height:22px;object-fit:cover;border-radius:4px;flex-shrink:0}
.dsh-pending-approval-bar{width:100%;box-sizing:border-box;padding:10px 12px;border-radius:var(--radius-card);border:1px solid var(--accent-primary);background:var(--bg-secondary);display:flex;flex-direction:column;gap:6px}
.dsh-sessions.embedded .dsh-pending-approval-bar{width:min(100%, 46rem);margin:0 auto}
.dsh-pending-approval-head{display:flex;align-items:center;justify-content:space-between;gap:8px;flex-wrap:wrap}
.dsh-pending-approval-title-group{display:inline-flex;align-items:center;gap:6px;color:var(--text-primary);font-size:.86rem}
.dsh-pending-approval-title-group svg{color:var(--accent-primary);flex-shrink:0}
.dsh-pending-approval-meta{display:inline-flex;align-items:center;gap:6px;flex-wrap:wrap}
.dsh-pending-ttl{padding:1px 7px;border-radius:999px;border:1px solid var(--border-color);background:var(--bg-primary);color:var(--text-secondary);font-size:.72rem}
.dsh-pending-link-btn{padding:1px 8px;border-radius:999px;border:1px solid var(--border-color);background:var(--bg-primary);color:var(--accent-primary);font-size:.72rem;font-weight:600;cursor:pointer}
.dsh-pending-approval-detail{margin:0;font-size:.8rem;color:var(--text-secondary);overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.dsh-pending-approval-err{margin:0;font-size:.78rem;color:var(--color-error)}
.dsh-pending-approval-actions{display:flex;align-items:center;gap:8px;flex-wrap:wrap}
.dsh-pending-approval-actions .dsh-takeover-primary:disabled,.dsh-pending-approval-actions .dsh-takeover-secondary:disabled{opacity:.48;cursor:not-allowed}

.dsh-sessions.embedded{position:relative}
.dsh-session-config-backdrop{position:absolute;inset:0;z-index:20;background:color-mix(in srgb, var(--bg-root) 45%, transparent);display:flex;align-items:flex-start;justify-content:center;padding:8px 12px}
.dsh-session-config-popover{width:min(100%, 26rem);background:var(--bg-primary);border:1px solid var(--border-color);border-radius:var(--radius-modal);padding:12px 14px;box-shadow:var(--shadow-lg);display:flex;flex-direction:column;gap:10px}
.dsh-session-config-head{display:flex;align-items:center;justify-content:space-between;gap:8px;padding-bottom:6px;border-bottom:1px solid var(--border-color)}
.dsh-session-config-head strong{font-size:var(--text-sm);color:var(--text-primary)}
.dsh-session-config-done{border:0;background:transparent;color:var(--accent-primary);font-size:var(--text-xs);font-weight:600;cursor:pointer;padding:2px 6px;min-height:0}
.dsh-session-config-row{display:flex;align-items:center;justify-content:space-between;gap:10px}
.dsh-session-config-label{font-size:var(--text-xs);color:var(--text-secondary);white-space:nowrap;flex-shrink:0}
.dsh-session-config-input{flex:1;min-width:0;padding:5px 8px;font-size:var(--text-xs);border-radius:var(--radius-btn);border:1px solid var(--border-color);background:var(--bg-secondary);color:var(--text-primary)}
.dsh-session-config-input:focus{outline:none;border-color:var(--accent-primary)}
.dsh-config-select.custom-select-wrapper{flex:1;min-width:0;max-width:16rem}
.dsh-config-select :deep(.custom-select-trigger){width:100%;justify-content:space-between;min-height:1.95rem;height:1.95rem;padding:0 9px;font-size:var(--text-xs)}

.dsh-compose-box{position:relative}
.dsh-composer-model-pill{max-width:14rem;cursor:pointer}
.dsh-composer-model-pill:disabled{opacity:.5;cursor:not-allowed}
.dsh-model-popover{position:absolute;bottom:calc(100% + 0.5rem);left:0;z-index:45;width:min(100%, 24rem);max-height:min(24rem, 56vh);display:flex;flex-direction:column;border:1px solid var(--line);border-radius:var(--radius-lg);background:var(--bg-primary);box-shadow:0 -6px 24px var(--shadow-heavy);overflow:hidden}
.dsh-model-popover-head{display:flex;align-items:center;justify-content:space-between;gap:8px;padding:8px 12px;border-bottom:1px solid var(--line);flex-shrink:0}
.dsh-model-popover-head strong{font-size:var(--text-xs);color:var(--text-primary)}
.dsh-model-popover-close{border:0;background:transparent;color:var(--accent-primary);font-size:var(--text-xs);font-weight:600;cursor:pointer;padding:2px 6px;min-height:0}
.dsh-model-popover-list{display:flex;flex-direction:column;gap:2px;padding:6px;overflow-y:auto;max-height:14rem}
.dsh-model-popover-item{display:flex;align-items:center;justify-content:space-between;gap:8px;width:100%;text-align:left;padding:7px 10px;border:0;border-radius:var(--radius-sm);background:transparent;color:var(--text-primary);font-size:var(--text-xs);cursor:pointer;min-height:0}
.dsh-model-popover-item:hover,.dsh-model-popover-item:focus-visible{background:var(--bg-secondary)}
.dsh-model-popover-item.selected{background:color-mix(in srgb, var(--accent-primary) 12%, transparent);color:var(--accent-primary);font-weight:600}
.dsh-model-popover-effort{padding:8px 12px 10px;border-top:1px solid var(--line);display:flex;flex-direction:column;gap:6px;flex-shrink:0}
.dsh-model-popover-effort-label{font-size:var(--text-2xs);color:var(--text-secondary)}
.dsh-effort-pills{display:flex;flex-wrap:wrap;gap:6px}
.dsh-effort-pill{padding:4px 10px;min-height:1.7rem;border-radius:var(--radius-pill);border:1px solid var(--border-color);background:var(--bg-secondary);color:var(--text-primary);font-size:var(--text-2xs);cursor:pointer}
.dsh-effort-pill.selected{border-color:var(--accent-primary);background:color-mix(in srgb, var(--accent-primary) 14%, transparent);color:var(--accent-primary);font-weight:600}
.dsh-offline-strip{width:min(100%, 46rem);margin:0 auto;padding:4px 10px;border-radius:var(--radius-sm);background:var(--bg-secondary);border:1px solid var(--border-color);color:var(--warning-text);font-size:var(--text-2xs);display:flex;align-items:center;justify-content:space-between;box-sizing:border-box}
.dsh-bloat-banner{width:min(100%, 46rem);margin:4px auto 0;padding:6px 10px;border-radius:var(--radius-sm);background:color-mix(in srgb, var(--color-warning) 10%, var(--bg-secondary));border:1px solid color-mix(in srgb, var(--color-warning) 35%, var(--border-color));color:var(--text-primary);font-size:var(--text-2xs);display:flex;align-items:center;justify-content:space-between;gap:8px;flex-wrap:wrap;box-sizing:border-box}
.dsh-bloat-text{flex:1;min-width:12rem;line-height:1.4;color:var(--text-secondary)}
.dsh-bloat-actions{display:inline-flex;align-items:center;gap:6px;flex-shrink:0}
.dsh-bloat-handoff-btn{min-height:1.65rem;padding:2px 9px;border-radius:var(--radius-sm);border:1px solid var(--accent-primary);background:color-mix(in srgb, var(--accent-primary) 12%, var(--bg-primary));color:var(--accent-primary);font-size:var(--text-2xs);font-weight:600;cursor:pointer;white-space:nowrap}
.dsh-bloat-dismiss-btn{border:0;background:transparent;color:var(--text-tertiary);font-size:var(--text-sm);line-height:1;padding:0 4px;min-height:0;cursor:pointer}
.dsh-archive-confirm-card,.dsh-archive-done-strip,.dsh-archive-overview-card{width:min(100%,46rem);margin:8px auto 0;padding:12px 14px;border-radius:var(--radius-card);border:1px solid var(--border-color);background:var(--bg-secondary);box-sizing:border-box}
.dsh-archive-confirm-head{display:flex;align-items:center;justify-content:space-between;gap:8px;margin-bottom:8px;color:var(--text-primary);font-size:var(--text-sm)}
.dsh-archive-check-row{display:flex;align-items:flex-start;gap:8px;font-size:var(--text-xs);color:var(--text-primary);cursor:pointer}
.dsh-archive-hint{margin:6px 0 0;font-size:var(--text-2xs);color:var(--text-tertiary);line-height:1.45}
.dsh-archive-err{margin:6px 0 0;font-size:var(--text-2xs);color:var(--error-text)}
.dsh-archive-confirm-actions{margin-top:10px;display:flex;justify-content:flex-end;gap:8px;flex-wrap:wrap}
.dsh-archive-done-strip{display:flex;align-items:center;justify-content:space-between;gap:8px;flex-wrap:wrap;font-size:var(--text-xs);color:var(--success-text);border-color:color-mix(in srgb,var(--color-success) 35%,var(--border-color));background:color-mix(in srgb,var(--color-success) 10%,var(--bg-secondary))}
.dsh-archive-ov-head{display:flex;flex-direction:column;gap:6px;padding-bottom:10px;border-bottom:1px solid var(--line)}
.dsh-archive-ov-badges{display:flex;flex-wrap:wrap;align-items:center;gap:6px}
.dsh-archive-pill{padding:2px 8px;border-radius:var(--radius-pill);background:color-mix(in srgb,var(--accent-primary) 14%,transparent);color:var(--accent-primary);font-size:var(--text-2xs);font-weight:700}
.dsh-archive-meta-chip{padding:2px 8px;border-radius:var(--radius-pill);border:1px solid var(--border-color);background:var(--bg-primary);color:var(--text-secondary);font-size:var(--text-2xs)}
.dsh-archive-ov-stats{display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:6px;font-size:var(--text-2xs);color:var(--text-tertiary)}
.dsh-archive-mode-tag{color:var(--text-secondary);font-weight:600}
.dsh-archive-ov-body{margin-top:10px;font-size:var(--text-sm)}
.dsh-archive-ov-block{margin-top:12px;padding-top:10px;border-top:1px solid var(--line)}
.dsh-archive-ov-sub{margin:0 0 8px;font-size:var(--text-xs);color:var(--text-secondary);font-weight:600}
.dsh-archive-artifact-chips{display:flex;flex-wrap:wrap;gap:6px}
.dsh-archive-art-btn{display:inline-flex;align-items:center;gap:6px;max-width:100%;padding:4px 9px;border-radius:var(--radius-sm);border:1px solid var(--border-color);background:var(--bg-primary);color:var(--text-primary);font-size:var(--text-2xs);cursor:pointer}
.dsh-archive-art-btn:hover{border-color:var(--accent-primary);color:var(--accent-primary)}
.dsh-archive-art-ext{font-weight:700;color:var(--accent-primary)}
.dsh-archive-art-name{overflow:hidden;text-overflow:ellipsis;white-space:nowrap;max-width:14rem}
.dsh-archive-gallery-grid{display:grid;grid-template-columns:repeat(auto-fill,minmax(88px,1fr));gap:8px}
.dsh-archive-thumb-btn{padding:0;border:1px solid var(--border-color);border-radius:var(--radius-sm);overflow:hidden;aspect-ratio:4/3;background:var(--bg-primary);cursor:pointer}
.dsh-archive-thumb-btn img{width:100%;height:100%;object-fit:cover;display:block}
.dsh-archive-continue-bar{margin-top:12px;padding-top:10px;border-top:1px solid var(--line);display:flex;gap:8px;align-items:center;flex-wrap:wrap}
.dsh-archive-continue-input{flex:1;min-width:12rem;padding:7px 10px;border-radius:var(--radius-sm);border:1px solid var(--border-color);background:var(--bg-primary);color:var(--text-primary);font-size:var(--text-xs)}
.dsh-archive-zoom-backdrop{position:fixed;inset:0;z-index:120;display:flex;align-items:center;justify-content:center;padding:1rem;background:color-mix(in srgb,var(--bg-root) 78%,transparent);backdrop-filter:blur(10px)}
.dsh-archive-zoom-shell{max-width:min(92vw,960px);max-height:90dvh;display:flex;flex-direction:column;align-items:center;gap:10px}
.dsh-archive-zoom-img{max-width:100%;max-height:80dvh;border-radius:12px;border:1px solid var(--line);box-shadow:var(--shadow-lg)}

.composer-attachments{display:flex;flex-wrap:wrap;gap:6px}
.composer-attachment-chip{display:inline-flex;align-items:center;gap:6px;max-width:100%;padding:4px 8px;border-radius:999px;border:1px solid var(--border-color);background:var(--bg-primary);font-size:var(--text-xs);color:var(--text-primary)}
.chip-file-name{max-width:9rem;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.chip-upload-status{white-space:nowrap;flex-shrink:0;font-size:var(--text-2xs);color:var(--text-secondary)}
.chip-upload-status.staged{color:var(--success-text)}
.chip-upload-status.error{color:var(--error-text)}
.chip-progress-track{width:34px;height:4px;border-radius:var(--radius-pill);background:var(--bg-tertiary);overflow:hidden;flex-shrink:0}
.chip-progress-fill{display:block;height:100%;background:var(--accent-primary);transition:width .15s ease}
.composer-upload-bar{display:flex;align-items:center;gap:8px;padding:4px 8px;border-radius:var(--radius-sm);border:1px solid var(--border-color);background:var(--bg-primary);font-size:var(--text-2xs);color:var(--text-secondary)}
.composer-upload-label{white-space:nowrap;flex-shrink:0}
.composer-upload-track{flex:1;min-width:60px;height:5px;border-radius:var(--radius-pill);background:var(--bg-tertiary);overflow:hidden}
.composer-upload-fill{height:100%;border-radius:var(--radius-pill);background:var(--accent-primary);transition:width .15s ease}
.dsh-queue-bar{width:min(100%,46rem);margin:0 auto 4px;box-sizing:border-box;display:flex;flex-direction:column;gap:6px;padding:7px 10px;border-radius:var(--radius-sm);border:1px solid color-mix(in srgb,var(--accent-primary) 35%,var(--border-color));background:color-mix(in srgb,var(--accent-primary) 8%,var(--bg-secondary));font-size:var(--text-xs)}
.dsh-queue-header{display:flex;align-items:center;justify-content:space-between;gap:8px}
.dsh-queue-meta{display:flex;align-items:center;gap:6px;min-width:0;flex:1}
.dsh-queue-badge{flex-shrink:0;padding:1px 7px;border-radius:var(--radius-pill);background:var(--accent-primary);color:var(--bg-primary);font-size:var(--text-2xs);font-weight:600}
.dsh-queue-badge.paused{background:color-mix(in srgb,var(--color-warning) 20%,var(--bg-primary));color:var(--text-primary);border:1px solid color-mix(in srgb,var(--color-warning) 55%,var(--border-color))}
.dsh-queue-preview{min-width:0;flex:1;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;color:var(--text-primary)}
.dsh-queue-actions,.dsh-queue-item-actions{display:inline-flex;align-items:center;gap:4px;flex-shrink:0}
.dsh-queue-list{list-style:none;margin:0;padding:0;display:flex;flex-direction:column;gap:4px;max-height:9rem;overflow-y:auto}
.dsh-queue-item{display:flex;align-items:center;justify-content:space-between;gap:8px;padding:4px 7px;border-radius:var(--radius-sm);border:1px solid var(--border-color);background:var(--bg-primary)}
.dsh-queue-item-text{min-width:0;flex:1;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;color:var(--text-primary);font-size:var(--text-xs)}
.dsh-queue-edit-input{min-width:0;flex:1;padding:3px 6px;border-radius:var(--radius-sm);border:1px solid var(--accent-primary);background:var(--bg-secondary);color:var(--text-primary);font-size:var(--text-xs)}
.dsh-queue-btn{min-height:1.5rem;padding:2px 8px;border-radius:var(--radius-sm);border:1px solid var(--border-color);background:var(--bg-primary);color:var(--text-secondary);font-size:var(--text-2xs);font-weight:600;cursor:pointer}
.dsh-queue-btn:disabled{opacity:.5;cursor:not-allowed}
.dsh-queue-btn.primary{background:var(--accent-primary);border-color:var(--accent-primary);color:var(--bg-primary)}
.dsh-queue-btn.danger:hover{border-color:var(--color-error);color:var(--color-error)}
.dsh-queue-disclaimer{margin:0;font-size:var(--text-2xs);line-height:1.4;color:var(--text-tertiary)}
.composer-right-actions{display:inline-flex;align-items:center;gap:6px;margin-left:auto;flex-shrink:0}
.composer-stop-btn{flex-shrink:0;height:1.85rem;min-height:1.85rem;padding:0.3rem 0.7rem;border-radius:var(--radius-md);border:1px solid var(--color-error);background:color-mix(in srgb,var(--color-error) 10%,var(--bg-secondary));color:var(--error-text);font-size:var(--text-xs);font-weight:600;cursor:pointer}
.composer-stop-btn:disabled{opacity:.5;cursor:not-allowed}
.chip-retry-btn{white-space:nowrap;flex-shrink:0;padding:2px 8px;min-height:0;border-radius:999px;border:1px solid var(--border-color);background:var(--bg-secondary);color:var(--accent-primary);font-size:var(--text-2xs);font-weight:600;cursor:pointer}
.chip-remove-btn{white-space:nowrap;flex-shrink:0;border:0;background:transparent;color:var(--text-secondary);cursor:pointer;padding:0 4px;min-height:0;font-size:var(--text-sm);line-height:1}
.dsh-tmux-badge{margin-left:auto;padding:1px 7px;border-radius:var(--radius-pill);background:var(--accent-soft);color:var(--accent-primary);font-size:var(--text-2xs);font-weight:600;white-space:nowrap}
.dsh-external-waiting-err{margin:0;font-size:var(--text-xs);color:var(--error-text,var(--color-error))}
.dsh-tmux-options{display:flex;flex-direction:column;gap:6px;margin:2px 0 4px}
.dsh-tmux-opt-btn{display:flex;align-items:flex-start;gap:8px;width:100%;text-align:left;padding:7px 10px;border-radius:var(--radius-sm);border:1px solid var(--border-color);background:var(--bg-primary);color:var(--text-primary);font-size:var(--text-xs);line-height:1.45;cursor:pointer;transition:border-color .15s ease,background .15s ease}
.dsh-tmux-opt-btn:hover:not(:disabled){border-color:var(--accent-primary);background:color-mix(in srgb,var(--accent-primary) 8%,var(--bg-primary))}
.dsh-tmux-opt-btn.is-primary{border-color:color-mix(in srgb,var(--accent-primary) 55%,var(--border-color));background:color-mix(in srgb,var(--accent-primary) 10%,var(--bg-primary))}
.dsh-tmux-opt-btn.is-danger:hover:not(:disabled){border-color:var(--color-error);color:var(--error-text,var(--color-error))}
.dsh-tmux-opt-btn:disabled{opacity:.55;cursor:not-allowed}
.dsh-tmux-opt-key{display:inline-flex;align-items:center;justify-content:center;min-width:1.25rem;height:1.25rem;border-radius:var(--radius-sm);background:var(--bg-tertiary);color:var(--text-secondary);font-size:var(--text-2xs);font-weight:700;flex-shrink:0}
.dsh-tmux-opt-btn.is-primary .dsh-tmux-opt-key{background:var(--accent-primary);color:var(--bg-primary)}
.dsh-tmux-opt-label{flex:1;min-width:0;word-break:break-word}

@media (max-width: 768px){
 .dsh-queue-bar{width:100%;border-radius:0;border-left:0;border-right:0;margin:0;padding:6px 12px}
 .dsh-sessions.embedded .dsh-reader{scrollbar-gutter:auto;scrollbar-width:none;padding:10px 10px}
 .dsh-sessions.embedded .dsh-reader::-webkit-scrollbar{width:0;height:0}
 .dsh-sessions.embedded .dsh-reader [data-chat-content]{width:100%;padding:0}
 .dsh-sessions.embedded .dsh-compose{padding:0;gap:0;background:var(--bg-primary)}
 .dsh-sessions.embedded .dsh-compose-box{width:100%;margin:0;border:0;border-radius:0;padding:8px 12px;background:var(--bg-primary)}
 .dsh-offline-strip{width:100%;border-radius:0;border-left:0;border-right:0;border-top:0;padding:4px 12px}
 .dsh-session-config-backdrop{padding:6px 8px}
 .dsh-session-config-popover{width:100%}
}
</style>
