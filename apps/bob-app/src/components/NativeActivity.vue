<script setup>
import {computed,onMounted,onUnmounted,ref} from 'vue';
import {partitionNativeActivity} from '../native-activity.mjs';
import {useI18n} from 'vue-i18n';
const props=defineProps({activity:{type:Object,required:true},busyPermission:{type:String,default:''},approvalErrors:{type:Object,default:()=>({})}});
const emit=defineEmits(['decide']);
const {t}=useI18n();
const nowMs=ref(Date.now());
const recordDetailsRef=ref(null);
const expandedLogIds=ref(new Set());
let tickTimer=null;
onMounted(()=>{tickTimer=setInterval(()=>{nowMs.value=Date.now();},15000);});
onUnmounted(()=>{if(tickTimer)clearInterval(tickTimer);});
const partitioned=computed(()=>partitionNativeActivity(props.activity,nowMs.value));
const stateKey=s=>({running:'nativeToolRunning',completed:'nativeToolCompleted',error:'nativeToolFailed',queued:'nativeApprovalQueued',approved:'nativeApprovalApproved',denied:'nativeApprovalDenied',pending:'nativeApprovalPending',cleared:'nativeApprovalCleared',unconfirmed:'nativeStateUnconfirmed'}[s]||'nativeStateUnconfirmed');
function isLongLogLabel(label){
 const text=String(label||'');
 return text.length>110 || text.includes('\n');
}
function isLogExpanded(id){
 return expandedLogIds.value.has(String(id));
}
function toggleLogExpand(id,label){
 if(!isLongLogLabel(label))return;
 const key=String(id);
 const next=new Set(expandedLogIds.value);
 if(next.has(key))next.delete(key);
 else next.add(key);
 expandedLogIds.value=next;
}
function collapseRecord(){
 const el=recordDetailsRef.value;
 if(!el)return;
 el.open=false;
 const rect=el.getBoundingClientRect?.();
 if(rect && rect.top < 0){
  el.scrollIntoView?.({behavior:'smooth',block:'nearest'});
 }
}
function formatApprovalDetail(approval) {
  const raw = String(approval?.detail || '').trim();
  if (!raw) return '';
  try {
    const parsed = JSON.parse(raw);
    if (approval?.title === 'AskUserQuestion' && Array.isArray(parsed?.questions) && parsed.questions.length > 0) {
      return parsed.questions.map(q => String(q?.question || q?.header || '').trim()).filter(Boolean).join('\n');
    }
    if (typeof parsed?.message === 'string' && parsed.message.trim()) {
      const msg = parsed.message.trim();
      const summary = typeof parsed?.summary === 'string' ? parsed.summary.trim() : '';
      const url = typeof parsed?.url === 'string' ? parsed.url.trim() : '';
      return [msg, summary, url].filter(Boolean).join('\n');
    }
    if (typeof parsed?.command === 'string' && parsed.command.trim()) {
      return parsed.command.trim();
    }
    if (typeof parsed?.file_path === 'string' && parsed.file_path.trim()) {
      return parsed.file_path.trim();
    }
    if (typeof parsed?.filePath === 'string' && parsed.filePath.trim()) {
      return parsed.filePath.trim();
    }
  } catch {}
  return raw;
}
function approvalTitleText(approval) {
  if (approval?.title === 'AskUserQuestion') return t('nativeQuestionTitle');
  if (approval?.title) return approval.title;
  return t(['denied','approved','queued'].includes(approval?.status)?'nativeApprovalLocal':'nativeApprovalSource');
}
function remainingMinutes(approval) {
  const leftMs = Number(approval?.expires_at || 0) - nowMs.value;
  return Math.max(1, Math.ceil(leftMs / 60000));
}
function optionButtonLabel(option) {
  const id = String(option?.id || '').trim();
  const label = String(option?.label || '').trim();
  if (id === 'allow_session' || label === 'allow_session') {
    return t('nativeApproveSession');
  }
  if (id === 'allow_once' && (!label || label === 'allow_once' || label === 'Allow once')) {
    return t('nativeApproveOnce');
  }
  if (label && label !== 'allow_once' && label !== 'reject_once') {
    return label;
  }
  return t('nativeApproveOnce');
}
</script>
<template>
 <div v-if="partitioned.logCount > 0 || partitioned.actionableApprovals.length > 0" class="native-activity-bundle">
  <details ref="recordDetailsRef" v-if="partitioned.logCount > 0" class="native-activity-record">
   <summary class="native-activity-summary">
    <span class="native-activity-summary-left">
     <svg class="native-activity-chevron" viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m9 6 6 6-6 6"/></svg>
     <span>{{ t('nativeActivityRecords', {count: partitioned.logCount}) }}</span>
    </span>
    <span class="native-activity-collapse-cue">{{ t('activityLogCollapseBtn') }}</span>
   </summary>
   <div class="native-activity-scroll">
    <p v-if="activity.partial" class="activity-note">{{ t('nativeActivityPartial') }}</p>
    <ul class="native-activity-list">
     <li
      v-for="item in partitioned.logItems"
      :key="'item-'+item.id"
      class="native-activity-item"
      :class="{'is-expandable': isLongLogLabel(item.label), 'is-expanded': isLogExpanded(item.id)}"
      @click="toggleLogExpand(item.id, item.label)"
     >
      <span class="activity-item-label" :class="{'is-clamped': isLongLogLabel(item.label) && !isLogExpanded(item.id)}">{{ item.label }}</span>
      <small>{{ t(stateKey(item.status)) }}</small>
     </li>
     <li v-for="approval in partitioned.historyApprovals" :key="'history-approval-'+approval.id" class="approval-history-row">
      <div class="approval-history-head"><span class="approval-title">{{ approvalTitleText(approval) }}</span><small>{{ t(stateKey(approval.status)) }}</small></div>
      <pre v-if="approval.detail">{{ formatApprovalDetail(approval) }}</pre>
     </li>
    </ul>
   </div>
   <div class="native-activity-footer">
    <button type="button" class="native-activity-footer-btn" @click="collapseRecord">
     <svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m18 15-6-6-6 6"/></svg>
     <span>{{ t('activityLogCollapseRecordBtn') }}</span>
    </button>
   </div>
  </details>
  <div v-for="approval in partitioned.actionableApprovals" :key="'pending-approval-'+approval.id" :data-native-approval-id="approval.permission_id" class="native-approval-standalone-card" role="region" aria-live="polite">
   <div class="approval-standalone-head">
    <span class="approval-standalone-title-wrap">
     <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z"/></svg>
     <span class="approval-title">{{ approvalTitleText(approval) }}</span>
    </span>
    <span class="approval-standalone-badges">
     <small class="approval-ttl-pill">{{ t('nativeApprovalRemainingMin', {minutes: remainingMinutes(approval)}) }}</small>
     <small>{{ t(stateKey(approval.status)) }}</small>
    </span>
   </div>
   <pre v-if="approval.detail">{{ formatApprovalDetail(approval) }}</pre>
   <p v-if="approvalErrors[approval.permission_id]" class="activity-note" role="alert">{{ t(approvalErrors[approval.permission_id]) }}</p>
   <div class="approval-actions">
    <button v-for="option in (approval.options||[]).filter(o=>o.kind==='allow_once')" :key="option.id" type="button" class="approval-btn-allow" :disabled="!!busyPermission || approvalErrors[approval.permission_id]==='nativeApprovalRevoked'" @click="emit('decide',approval.permission_id,option.id)">{{ optionButtonLabel(option) }}</button>
    <button type="button" class="approval-btn-reject" :disabled="!!busyPermission" @click="emit('decide',approval.permission_id,null)">{{ t('nativeRejectOnce') }}</button>
   </div>
  </div>
 </div>
</template>
<style scoped>
.native-activity-bundle{margin-block:10px;display:flex;flex-direction:column;gap:10px}
.native-activity-record{border:1px solid var(--border-color);border-radius:10px;background:var(--bg-secondary);overflow:hidden}
.native-activity-summary{display:flex;align-items:center;justify-content:space-between;gap:10px;padding:10px 14px;cursor:pointer;color:var(--text-secondary);font-size:.86rem;font-weight:500;list-style:none;user-select:none}
.native-activity-summary::-webkit-details-marker{display:none}
.native-activity-summary-left{display:inline-flex;align-items:center;gap:6px;min-width:0}
.native-activity-chevron{flex-shrink:0;color:var(--text-tertiary);transition:transform .16s ease}
.native-activity-record[open] .native-activity-summary{position:sticky;top:0;z-index:2;background:var(--bg-secondary);color:var(--text-primary);border-bottom:1px solid var(--border-color)}
.native-activity-record[open] .native-activity-chevron{transform:rotate(90deg);color:var(--text-secondary)}
.native-activity-collapse-cue{display:none;font-size:.75rem;font-weight:600;color:var(--accent-primary);padding:2px 8px;border-radius:999px;background:var(--accent-soft,var(--bg-tertiary));flex-shrink:0}
.native-activity-record[open] .native-activity-collapse-cue{display:inline-flex;align-items:center}
.native-activity-scroll{max-height:min(46dvh,360px);overflow-y:auto;overscroll-behavior:contain;scrollbar-gutter:stable;padding:4px 14px 8px}
.native-activity-list{list-style:none;padding:0;margin:4px 0 0}
.native-activity-item{display:flex;gap:12px;justify-content:space-between;align-items:flex-start;padding:7px 4px;border-bottom:1px solid color-mix(in srgb,var(--border-color) 55%,transparent);border-radius:6px}
.native-activity-item:last-child{border-bottom:0}
.native-activity-item.is-expandable{cursor:pointer}
.native-activity-item.is-expandable:hover{background:color-mix(in srgb,var(--bg-tertiary) 65%,transparent)}
.activity-item-label{min-width:0;overflow-wrap:anywhere;font-size:.82rem;line-height:1.45;color:var(--text-primary)}
.activity-item-label.is-clamped{display:-webkit-box;-webkit-box-orient:vertical;-webkit-line-clamp:2;overflow:hidden}
small,.activity-note{color:var(--text-secondary)}
small{flex-shrink:0;white-space:nowrap;font-size:.76rem}
.activity-note{margin:6px 0 4px;font-size:.78rem}
.native-activity-footer{border-top:1px solid var(--border-color);background:var(--bg-secondary)}
.native-activity-footer-btn{width:100%;display:inline-flex;align-items:center;justify-content:center;gap:5px;padding:8px 12px;border:0;background:transparent;color:var(--text-secondary);font:inherit;font-size:.78rem;font-weight:600;cursor:pointer;transition:background .14s ease,color .14s ease}
.native-activity-footer-btn:hover{background:var(--bg-tertiary);color:var(--text-primary)}
.approval-history-row{display:block;border-top:1px solid var(--border-color);padding-top:10px;margin-top:6px}
.approval-history-head,.approval-standalone-head{display:flex;gap:10px;justify-content:space-between;align-items:center;flex-wrap:wrap}
.approval-history-row pre,.native-approval-standalone-card pre{white-space:pre-wrap;overflow-wrap:anywhere;font-size:.82rem;color:var(--text-primary);margin:8px 0 0;padding:8px 10px;background:var(--bg-secondary);border:1px solid var(--border-color);border-radius:6px;max-height:12rem;overflow:auto}
.native-approval-standalone-card{border:1px solid var(--accent-primary);border-radius:10px;padding:12px 14px;background:var(--bg-primary);display:flex;flex-direction:column}
.approval-standalone-title-wrap{display:inline-flex;align-items:center;gap:6px;min-width:0}
.approval-standalone-title-wrap svg{color:var(--accent-primary);flex-shrink:0}
.approval-title{font-weight:600;color:var(--text-primary);overflow-wrap:anywhere}
.approval-standalone-badges{display:inline-flex;align-items:center;gap:8px}
.approval-ttl-pill{padding:2px 8px;border-radius:999px;border:1px solid var(--border-color);background:var(--bg-secondary);color:var(--text-secondary);font-size:.74rem}
.approval-actions{margin-top:10px;display:flex;flex-wrap:wrap;gap:8px}
.approval-btn-allow,.approval-btn-reject{padding:6px 12px;border-radius:999px;font-size:.8rem;font-weight:600;cursor:pointer;border:1px solid var(--border-color);transition:opacity .15s}
.approval-btn-allow{background:var(--accent-primary);color:var(--bg-primary);border-color:var(--accent-primary)}
.approval-btn-reject{background:var(--bg-secondary);color:var(--text-secondary)}
.approval-btn-allow:disabled,.approval-btn-reject:disabled{opacity:.5;cursor:not-allowed}
</style>
