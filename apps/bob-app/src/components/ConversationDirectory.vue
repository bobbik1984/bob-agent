<script setup>
import {computed,ref,watch,onUnmounted} from 'vue';
import {isRecentProject} from '../recent-projects.mjs';
import HarnessIcon from './HarnessIcon.vue';
import {useI18n} from 'vue-i18n';
import {readingCache,readingKey,singleFlight} from '../reading-cache.mjs';
import {kernelBridge} from '../native-bridge.mjs';
import {nodeLabel as label,directoryGroups,extractFilterOptions,groupIconKind,countRyWorkSessions,TEST_ARCHIVE_PROJECT_ID} from '../conversation-directory.mjs';
import {checkPath,pathState} from '../path-health.mjs';
import {deviceGroups,deviceFilterKeys} from '../device-paths.mjs';
const recentClock=ref(Date.now());
const recentTimer=setInterval(()=>{recentClock.value=Date.now()},10000);
onUnmounted(()=>clearInterval(recentTimer));
const props=defineProps({nodes:Array,catalog:Object,search:String,mode:String,syncRevision:Number,creationRevision:Number,deleteLocal:Function,renameLocal:Function});
const emit=defineEmits(['select-local','select-remote','create-in-project']);
const {t}=useI18n();
const remote=ref([]), failures=ref([]), loading=ref(false), settledCount=ref(0), totalCount=ref(0), rodIndex=ref(0);let generation=0, rodTimer=null;
const rodFrames=['|','/','─','\\'];
const rodFrame=computed(()=>rodFrames[rodIndex.value%rodFrames.length]);
watch(loading,val=>{if(typeof setInterval!=='function')return;if(val&&!rodTimer){rodTimer=setInterval(()=>{rodIndex.value=(rodIndex.value+1)%rodFrames.length;},120);}else if(!val&&rodTimer){clearInterval(rodTimer);rodTimer=null;}},{immediate:true});
const associations=ref({links:[]}), associationError=ref(''), linking=ref(false), linksAvailable=ref(false);
const pinnedUids=ref((()=>{try{return typeof localStorage!=='undefined'?JSON.parse(localStorage.getItem('bob-pinned-sessions')||'[]'):[]}catch{return []}})());
function isPinned(uid){return pinnedUids.value.includes(uid);}
function togglePin(uid){const next=isPinned(uid)?pinnedUids.value.filter(x=>x!==uid):[uid,...pinnedUids.value];pinnedUids.value=next;try{if(typeof localStorage!=='undefined')localStorage.setItem('bob-pinned-sessions',JSON.stringify(next));}catch{}}
const savedFilters=(()=>{try{return typeof localStorage!=='undefined'?JSON.parse(localStorage.getItem('bob-directory-filters')||'{}'):{}}catch{return {}}})();
const filterOpen=ref(Boolean(savedFilters.filterOpen));
const selectedNodes=ref(Array.isArray(savedFilters.selectedNodes)?savedFilters.selectedNodes:[]);
const selectedHarnesses=ref(Array.isArray(savedFilters.selectedHarnesses)?savedFilters.selectedHarnesses:[]);
const selectedTopic=ref(typeof savedFilters.selectedTopic==='string'?savedFilters.selectedTopic:'all');
const sortBy=ref(typeof savedFilters.sortBy==='string'?savedFilters.sortBy:'time_desc');
const showRyWorkSessions=ref(Boolean(savedFilters.showRyWorkSessions));
function saveFilters(){try{if(typeof localStorage!=='undefined')localStorage.setItem('bob-directory-filters',JSON.stringify({filterOpen:filterOpen.value,selectedNodes:selectedNodes.value,selectedHarnesses:selectedHarnesses.value,selectedTopic:selectedTopic.value,sortBy:sortBy.value,showRyWorkSessions:showRyWorkSessions.value}));}catch{}}
watch([filterOpen,selectedNodes,selectedHarnesses,selectedTopic,sortBy,showRyWorkSessions],saveFilters,{deep:true});
function toggleNodeFilter(key){selectedNodes.value=selectedNodes.value.includes(key)?selectedNodes.value.filter(x=>x!==key):[...selectedNodes.value,key];}
function toggleHarnessFilter(key){selectedHarnesses.value=selectedHarnesses.value.includes(key)?selectedHarnesses.value.filter(x=>x!==key):[...selectedHarnesses.value,key];}
function resetFilters(){selectedNodes.value=[];selectedHarnesses.value=[];selectedTopic.value='all';sortBy.value='time_desc';showRyWorkSessions.value=false;}
const hasConnectedNodes=computed(()=>Array.isArray(props.nodes)&&props.nodes.some(n=>n&&n.enabled!==false));
const effectiveSortBy=computed(()=>!hasConnectedNodes.value&&sortBy.value==='node_asc'?'time_desc':sortBy.value);
const activeFilterCount=computed(()=>((hasConnectedNodes.value&&selectedNodes.value.length>0)?1:0)+(selectedHarnesses.value.length>0?1:0)+(selectedTopic.value&&selectedTopic.value!=='all'?1:0)+(effectiveSortBy.value&&effectiveSortBy.value!=='time_desc'?1:0)+(showRyWorkSessions.value?1:0));
const cachedNodes=new Map();
const harness=s=>s.harness||(s.source_kind==='claude_native'?'claude':'dsh');
const association=s=>associations.value.links.find(l=>l.connection_id===s.node?.id&&l.harness===harness(s)&&l.session_id===s.id);
let linkRead = 0;
let linksFlight;
function loadLinks() {
 if (linksFlight) return linksFlight;
 const read = ++linkRead;
 linksFlight = Promise.resolve().then(() => kernelBridge.projectLinks()).then(next => {
  if (read !== linkRead || linking.value) return;
  if (JSON.stringify(next) !== JSON.stringify(associations.value)) associations.value = next;
  linksAvailable.value = next.writable !== false;
 }).catch(() => { /* Keep the last good view when the refresh fails. */ }).finally(() => {
  if (read === linkRead) linksFlight = undefined;
 });
 return linksFlight;
}
async function setProject(s,event){linkRead++;linksFlight=undefined;linking.value=true;associationError.value='';try{
 associations.value=await kernelBridge.projectLinkSet({connectionId:s.node.id,harness:harness(s),sessionId:s.id,projectId:event.target.value||null,expectedVersion:association(s)?.version||0});
 }catch{associationError.value=t('projectLinkConflict');linking.value=false;await loadLinks();}finally{linking.value=false;}}
const remoteTitles=ref({});
let titleRead = 0;
function loadRemoteTitles() {
 if (typeof kernelBridge.remoteSessionTitles !== 'function') return Promise.resolve();
 const read = ++titleRead;
 return Promise.resolve().then(() => kernelBridge.remoteSessionTitles()).then(next => {
  if (read !== titleRead) return;
  const map = next?.titles && typeof next.titles === 'object' ? next.titles : {};
  if (JSON.stringify(map) !== JSON.stringify(remoteTitles.value)) remoteTitles.value = map;
 }).catch(() => {});
}
function onRemoteTitleChanged(event) {
 const detail = event?.detail;
 if (!detail?.connectionId || !detail?.sessionId) return;
 const key = `${detail.connectionId}::${detail.sessionId}`;
 const next = { ...remoteTitles.value };
 const clean = String(detail.title || '').trim();
 if (clean) next[key] = clean;
 else delete next[key];
 remoteTitles.value = next;
}
if (typeof window !== 'undefined') window.addEventListener('bob:remote-title-changed', onRemoteTitleChanged);
watch([()=>props.catalog,()=>props.syncRevision],()=>{loadLinks();void loadRemoteTitles();});
const listKey=n=>readingKey(n.id,'directory',n.baseUrl||n.url||'');
const display=nodes=>{const labels=new Map(deviceGroups(nodes).map(g=>[g.id,g.label]));const seenUids=new Set();const next=[];for(const n of nodes){for(const s of (cachedNodes.get(listKey(n))||[])){const uid=`${n.id}:${s.id}`;if(seenUids.has(uid))continue;seenUids.add(uid);next.push({...s,node:{...n,label:labels.get(n.deviceId||n.id)},remote:true,directoryStale:s.directoryStale||pathState(n)!=='readable',uid});}}if(JSON.stringify(next)!==JSON.stringify(remote.value))remote.value=next;};
async function refresh(){const g=++generation;loading.value=true;const nodes=(props.nodes||[]).filter(n=>n.enabled!==false);
 totalCount.value=nodes.length;settledCount.value=0;
 failures.value=failures.value.filter(f=>nodes.some(n=>n.id===f.id&&(n.baseUrl||n.url)===f.url));
 const linksReady = loadLinks();
 void loadRemoteTitles();
 await Promise.all(nodes.map(async n=>{const k=listKey(n);if(!cachedNodes.has(k)){const rows=await readingCache.get(k);if(Array.isArray(rows))cachedNodes.set(k,rows)}}));
 await linksReady;
 if(g!==generation)return;display(nodes);
 if(!nodes.length){loading.value=false;return;}
 const failedMap=new Map(failures.value.map(f=>[f.id,f]));
 const syncFailures=()=>{failures.value=nodes.map(n=>failedMap.get(n.id)).filter(Boolean);};
 await Promise.all(nodes.map(async n=>{
  const k=listKey(n), revision=readingCache.revision();
  try{
   const rows=await singleFlight(k,()=>checkPath(n,kernelBridge));
   if(!Array.isArray(rows))throw Error('DSH_INVALID_LIST');
   if(g!==generation)return;
   cachedNodes.set(k,rows);
   failedMap.delete(n.id);
   syncFailures();
   display(nodes);
   await readingCache.put(k,rows,undefined,revision);
  }catch{
   if(g!==generation)return;
   failedMap.set(n.id,{id:n.id,name:label(n),url:n.baseUrl||n.url,cached:Boolean(cachedNodes.get(k)?.length)});
   syncFailures();
   display(nodes);
  }finally{
   if(g===generation)settledCount.value+=1;
  }
 }));
 if(g!==generation)return;loading.value=false;}
watch(()=>JSON.stringify((props.nodes||[]).map(n=>[n.id,n.deviceId,n.enabled,n.baseUrl])),()=>{selectedNodes.value=deviceFilterKeys(selectedNodes.value,props.nodes||[]);return refresh()},{immediate:true});
watch(()=>props.creationRevision,()=>refresh());
onUnmounted(()=>{if(rodTimer&&typeof clearInterval==='function')clearInterval(rodTimer);if(typeof window!=='undefined')window.removeEventListener('bob:remote-title-changed',onRemoteTitleChanged);generation++});
const activeCatalogProjects=computed(()=>{
 const imported=new Set(props.catalog?.imported_project_ids||[]);
 return (props.catalog?.projects||[]).filter(p=>p?.id&&p.status!=='archived'&&p.id!=='proj-default'&&!p.id.startsWith('__bob_')&&p.source_kind!=='legacy_import'&&!imported.has(p.id));
});
const selectableProjectValue=s=>{const pid=association(s)?.project_id||s.project_id||'';if(pid===TEST_ARCHIVE_PROJECT_ID)return TEST_ARCHIVE_PROJECT_ID;return activeCatalogProjects.value.some(p=>p.id===pid)?pid:'';};
const stamp=s=>{const raw=s.updated_at;const n=Number(raw);return Number.isFinite(n)?(n<1e12?n*1000:n):(Date.parse(raw)||0)};
const rows=computed(()=>{
 const projects=props.catalog?.projects||[], imported=new Set(props.catalog?.imported_project_ids||[]);
 const activeProjMap=new Map(activeCatalogProjects.value.map(p=>[p.id,p]));
 const isLegacyConv=s=>{const rawP=projects.find(p=>p.id===s.project_id);return /^(conv-task[_-]|conv-direct-task:)/.test(String(s.id||''))||imported.has(s.project_id)||rawP?.source_kind==='legacy_import';};
 const isTestBucket=title=>/(test|tmp|scratch|probe|测试|探针|临时|实验|冒烟|验收)/i.test(String(title||''));
 const defaultSid=props.catalog?.default_session_id;
 const local=(props.catalog?.conversations||[]).filter(s=>!s.id.startsWith('assistant:')&&(!defaultSid||s.id!==defaultSid||s.message_count>0)).map(s=>{const p=activeProjMap.get(s.project_id);const isTestArch=s.project_id===TEST_ARCHIVE_PROJECT_ID||isTestBucket(projects.find(x=>x.id===s.project_id)?.title);return {...s,title:s.id.startsWith('assistant:')?t('defaultAssistant'):s.title,uid:s.id,project:isTestArch?t('testAndScratchSessions'):p?.title,project_id:isTestArch?TEST_ARCHIVE_PROJECT_ID:(p?s.project_id:null),project_owner:(p||isTestArch)?associations.value.owner_instance:undefined,legacy:isLegacyConv(s),device:(props.catalog?.device_groups||[]).find(g=>g.conversations?.some(c=>c.id===s.id))?.label||t('sidebarLocal')}});
 const q=(props.search||'').trim().toLocaleLowerCase();
 const linkedRemote=remote.value.map(s=>{const customTitle=String(remoteTitles.value[`${s.node.id}::${s.id}`]||'').trim();const withTitle=customTitle?{...s,rawTitle:s.rawTitle||s.title,title:customTitle,customTitle}:s;const a=association(s);if(!a?.project_id)return withTitle;if(a.project_id===TEST_ARCHIVE_PROJECT_ID||isTestBucket(a.project_title))return {...withTitle,project_id:TEST_ARCHIVE_PROJECT_ID,project:t('testAndScratchSessions'),project_owner:a.owner_instance};const matched=activeProjMap.get(a.project_id);if(matched)return {...withTitle,project_id:matched.id,project:matched.title,project_owner:a.owner_instance};return withTitle;});
 return [...local,...linkedRemote].filter(s=>!q||[s.title,s.rawTitle,s.project,s.workspace,s.toolLabel,s.harness,s.remote?label(s.node):s.device].join(' ').toLocaleLowerCase().includes(q)).sort((a,b)=>stamp(b)-stamp(a)||a.uid.localeCompare(b.uid));});
const ryWorkCount=computed(()=>countRyWorkSessions(rows.value,pinnedUids.value));
const filterOptions=computed(()=>extractFilterOptions(rows.value,{projects:activeCatalogProjects.value,ownerInstance:associations.value?.owner_instance||'local',showRyWorkSessions:showRyWorkSessions.value}));
const groups=computed(()=>{
 const groups=directoryGroups(rows.value,props.mode,pinnedUids.value,{selectedNodes:hasConnectedNodes.value?selectedNodes.value:[],selectedHarnesses:selectedHarnesses.value,selectedTopic:selectedTopic.value,sortBy:effectiveSortBy.value,projects:activeCatalogProjects.value,ownerInstance:associations.value?.owner_instance||'local',showRyWorkSessions:showRyWorkSessions.value});
 if(props.mode!=='project')return groups;
 const projectIds=new Set();
 for(const group of groups){
  const member=group.items[0];
  if(!group.isTestGroup&&!group.isUnassignedGroup&&!group.isUngroupedGroup&&member?.project_owner&&member?.project_id&&member.project_id!==TEST_ARCHIVE_PROJECT_ID){
   group.projectId=member.project_id;
   projectIds.add(group.projectId);
  }
 }
 const query=(props.search||'').trim().toLocaleLowerCase();
 if(!activeFilterCount.value){
  for(const project of activeCatalogProjects.value){
   if(isRecentProject(project.id,Math.max(recentClock.value,Date.now()))&&!projectIds.has(project.id)&&!rows.value.some(row=>row.project_id===project.id)
       && project.title.toLocaleLowerCase().includes(query)){
    groups.push({key:'empty-project:'+project.id,name:project.title,fullName:project.title,items:[],projectId:project.id});
   }
  }
 }
 return groups;
});
const legacy=computed(()=>rows.value.filter(s=>s.legacy));
const deleteDialog = ref(null);
const deleting = ref(null);
const deleteBusy = ref(false);
const deleteError = ref(false);
const renameDialog = ref(null);
const renaming = ref(null);
const renameDraft = ref('');
const renameBusy = ref(false);
const renameError = ref(false);

const canRename = s => Boolean(s && !s.legacy && (s.remote || (typeof props.renameLocal === 'function' && !String(s.id || '').startsWith('assistant:'))));

function confirmRename(session) {
  renaming.value = session;
  renameDraft.value = session?.customTitle || session?.title || '';
  renameError.value = false;
  renameDialog.value?.showModal?.();
}

async function submitRename() {
  if (!renaming.value || renameBusy.value) return;
  const clean = renameDraft.value.trim();
  if (!renaming.value.remote && !clean) return;
  renameBusy.value = true;
  renameError.value = false;
  try {
    if (renaming.value.remote) {
      const cid = renaming.value.node?.id || '';
      const sid = renaming.value.id || '';
      const res = await kernelBridge.setRemoteSessionTitle(cid, sid, clean);
      if (res?.titles && typeof res.titles === 'object') {
        remoteTitles.value = res.titles;
      }
      if (typeof window !== 'undefined') {
        window.dispatchEvent(new CustomEvent('bob:remote-title-changed', { detail: { connectionId: cid, sessionId: sid, title: clean } }));
      }
      try {
        if (typeof localStorage !== 'undefined' && cid && sid) {
          const storageKey = `bob.sessionTitle:${cid}:${sid}`;
          if (clean) localStorage.setItem(storageKey, clean);
          else localStorage.removeItem(storageKey);
        }
      } catch {}
    } else {
      await props.renameLocal(renaming.value.id, clean);
    }
    renameDialog.value?.close?.();
  } catch {
    renameError.value = true;
  } finally {
    renameBusy.value = false;
  }
}

function confirmDelete(session) {
  deleting.value = session;
  deleteError.value = false;
  deleteDialog.value.showModal();
}

async function deleteConversation() {
  if (!deleting.value || deleteBusy.value) return;
  const { id, uid } = deleting.value;
  deleteBusy.value = true;
  deleteError.value = false;
  try {
    await props.deleteLocal(id);
    if (isPinned(uid)) togglePin(uid);
    deleteDialog.value?.close();
  } catch {
    deleteError.value = true;
  } finally {
    deleteBusy.value = false;
  }
}
function select(s){emit(s.remote?'select-remote':'select-local',s.remote?{node:s.node,session:s}:s.id)}
const date=s=>stamp(s)?new Date(stamp(s)).toLocaleDateString():t('sidebarTimeUnknown');
const toolLabel=s=>s.remote?(s.toolLabel||s.tool_label||(s.harness==='claude'||s.source_kind==='claude_native'?t('claudeAgent'):'')):'';
</script>
<template>
 <section class="directory" :aria-label="t('conversations')">
  <div class="directory-status">
   <div class="directory-filter-bar">
    <button type="button" class="directory-filter-toggle" :class="{active:filterOpen||activeFilterCount>0}" :aria-expanded="filterOpen" @click="filterOpen=!filterOpen">
     <svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><path d="M4 6h16M7 12h10M10 18h4"/></svg>
     <span>{{t('filterToggleBtn')}}</span>
     <small v-if="activeFilterCount>0" class="filter-count-badge">{{activeFilterCount}}</small>
    </button>
    <button v-if="activeFilterCount>0" type="button" class="directory-filter-reset" @click="resetFilters">{{t('filterResetBtn')}}</button>
   </div>
   <div v-if="hasConnectedNodes" class="directory-refresh-bar">
    <span v-if="loading" class="terminal-status-line" role="status"><span class="terminal-rod" aria-hidden="true">[{{rodFrame}}]</span><span>{{t('dshLoading')}}</span><small v-if="totalCount>1" class="directory-progress-count">{{settledCount}}/{{totalCount}}</small><span class="terminal-dots" aria-hidden="true"><span>.</span><span>.</span><span>.</span></span></span>
    <button type="button" :disabled="loading" @click="refresh">{{t('dshRefresh')}}</button>
   </div>
  </div>
  <div v-if="filterOpen" class="directory-filter-panel">
   <div v-if="hasConnectedNodes && filterOptions.nodes.length>1" class="filter-group">
    <span class="filter-label">{{t('filterNodesLabel')}}</span>
    <div class="filter-chips">
     <button type="button" class="filter-chip" :class="{active:selectedNodes.length===0}" @click="selectedNodes=[]">{{t('filterAllOption')}}</button>
     <button v-for="n in filterOptions.nodes" :key="n.key" type="button" class="filter-chip" :class="{active:selectedNodes.includes(n.key)}" @click="toggleNodeFilter(n.key)">{{n.label}} <small>{{n.count}}</small></button>
    </div>
   </div>
   <div v-if="filterOptions.harnesses.length>1" class="filter-group">
    <span class="filter-label">{{t('filterHarnessesLabel')}}</span>
    <div class="filter-chips">
     <button type="button" class="filter-chip" :class="{active:selectedHarnesses.length===0}" @click="selectedHarnesses=[]">{{t('filterAllOption')}}</button>
     <button v-for="h in filterOptions.harnesses" :key="h.key" type="button" class="filter-chip" :class="{active:selectedHarnesses.includes(h.key)}" @click="toggleHarnessFilter(h.key)">{{h.label}} <small>{{h.count}}</small></button>
    </div>
   </div>
   <div class="filter-select-grid">
    <label class="filter-select-field">
     <span>{{t('filterTopicLabel')}}</span>
     <select v-model="selectedTopic" :aria-label="t('filterTopicLabel')">
      <option value="all">{{t('filterTopicAll')}}</option>
      <option value="pinned">{{t('filterTopicPinned')}}</option>
      <option value="unlinked">{{t('filterTopicUnlinked')}}</option>
      <option v-for="tp in filterOptions.topics" :key="tp.key" :value="tp.key">{{tp.label}} ({{tp.count}})</option>
     </select>
    </label>
    <label class="filter-select-field">
     <span>{{t('filterSortLabel')}}</span>
     <select v-model="sortBy" :aria-label="t('filterSortLabel')">
      <option value="time_desc">{{t('filterSortTimeDesc')}}</option>
      <option value="time_asc">{{t('filterSortTimeAsc')}}</option>
      <option value="title_asc">{{t('filterSortTitleAsc')}}</option>
      <option v-if="hasConnectedNodes" value="node_asc">{{t('filterSortNodeAsc')}}</option>
      <option value="topic_asc">{{t('filterSortTopicAsc')}}</option>
     </select>
    </label>
   </div>
   <div v-if="ryWorkCount > 0 || showRyWorkSessions" class="filter-group">
    <div class="filter-chips">
     <button type="button" class="filter-chip" :class="{active:showRyWorkSessions}" @click="showRyWorkSessions=!showRyWorkSessions">{{t('filterShowRyWorkSessions',{count:ryWorkCount})}}</button>
    </div>
   </div>
  </div>
  <p v-for="failure in failures" :key="failure.id" role="status">{{t('directoryPathFailed',{name:failure.name,url:failure.url})}} <span v-if="failure.cached">{{t('directoryCacheRetained')}}</span></p>
  <p v-if="associationError" role="alert">{{associationError}}</p>
  <template v-for="group in groups" :key="group.key">
   <details v-if="group.isTestGroup || group.isUnassignedGroup || group.isUngroupedGroup" class="directory-test-group" :open="!!search || (group.isUngroupedGroup && activeFilterCount > 0)"><summary :title="group.fullName"><span class="directory-heading test-heading"><svg aria-hidden="true" viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="18" height="4" rx="1"/><path d="M5 8v10a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8"/><path d="M10 12h4"/></svg><span>{{group.isTestGroup ? t('testAndScratchSessions') : group.isUngroupedGroup ? t('ungroupedConversations') : t('unassignedExplorations')}}</span><small>{{group.items.length}}</small></span></summary>
    <div class="directory-children">
    <button v-if="group.projectId" type="button" class="project-create-session" @click="emit('create-in-project',group.projectId)">+ {{t('newConversation')}}</button>
    <div v-for="s in group.items" :key="s.uid" class="directory-item-wrap"><div class="directory-row-bar"><button class="directory-row" @click="select(s)"><span>{{s.title}}</span><small><template v-if="s.remote || hasConnectedNodes"><span class="node-tag-pill">{{s.remote?label(s.node):s.device}}</span><span v-if="s.remote && (props.nodes||[]).filter(n=>(n.deviceId||n.id)===(s.node.deviceId||s.node.id)).length>1"> · {{s.node.baseUrl||s.node.url}}</span><template v-if="toolLabel(s)"> · <HarnessIcon :class="{'tool-disabled':s.execution_enabled===false}" :title="s.execution_enabled===false?t('toolPolicyDisabled'):undefined" :session="s" :label="toolLabel(s)" /></template> · </template>{{date(s)}}<template v-if="s.directoryStale"></template></small></button><button v-if="canRename(s)" type="button" class="directory-rename-btn" :title="t('renameSessionAction')" :aria-label="t('renameSessionLabel', { title: s.title })" @click.stop="confirmRename(s)"><svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 20h9"/><path d="M16.5 3.5a2.121 2.121 0 1 1 3 3L7 19l-4 1 1-4Z"/></svg></button><button type="button" class="directory-pin-btn" :class="{pinned:isPinned(s.uid)}" :aria-label="t(isPinned(s.uid)?'unpinSessionLabel':'pinSessionLabel')" :title="t(isPinned(s.uid)?'unpinSessionLabel':'pinSessionLabel')" @click.stop="togglePin(s.uid)"><svg viewBox="0 0 24 24" width="13" height="13" aria-hidden="true"><path d="M12 2l3.09 6.26L22 9.27l-5 4.87 1.18 6.88L12 17.77l-6.18 3.25L7 14.14 2 9.27l6.91-1.01L12 2z" :fill="isPinned(s.uid)?'currentColor':'none'" stroke="currentColor" stroke-width="1.8"/></svg></button>
    <button v-if="!s.remote && s.can_delete" type="button" class="directory-delete-btn"
      :disabled="s.has_running_execution"
      :title="t(s.has_running_execution ? 'localConversationDeleteBusy' : 'localConversationDelete')"
      :aria-label="t('localConversationDeleteLabel', { title: s.title })" @click="confirmDelete(s)">
     <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M3 6h18M8 6V4h8v2M6 6l1 14h10l1-14M10 10v6m4-6v6"/></svg>
    </button></div>
    <select v-if="s.remote && linksAvailable" class="project-link-select" :aria-label="t('projectLinkLabel')" :disabled="linking" :value="selectableProjectValue(s)" @change="setProject(s,$event)"><option value="">{{t('projectLinkNone')}}</option><option :value="TEST_ARCHIVE_PROJECT_ID">{{t('testAndScratchSessions')}}</option><option v-for="p in activeCatalogProjects" :key="p.id" :value="p.id">{{p.title}}</option></select></div>
    </div>
   </details>
   <details v-else-if="group.name" :open="!!search || mode==='device' || mode==='smart' || activeFilterCount>0"><summary :title="group.fullName"><span class="directory-heading"><svg v-if="groupIconKind(group, mode)==='project'" aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7z"/></svg><svg v-else-if="groupIconKind(group, mode)==='phone'" aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><rect x="6" y="2" width="12" height="20" rx="2.5"/><path d="M10 18h4"/></svg><svg v-else-if="groupIconKind(group, mode)==='cloud'" aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="M6.5 19h11a4.5 4.5 0 0 0 .7-8.95A5.5 5.5 0 0 0 7.4 8.5 4 4 0 0 0 6.5 19Z"/></svg><svg v-else aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5"><rect x="3" y="4" width="18" height="13" rx="2"/><path d="M8 21h8M12 17v4"/></svg><span>{{group.name}}</span><small>{{group.items.length}}</small></span></summary>
    <div class="directory-children">
    <button v-if="group.projectId" type="button" class="project-create-session" @click="emit('create-in-project',group.projectId)">+ {{t('newConversation')}}</button>
    <div v-for="s in group.items" :key="s.uid" class="directory-item-wrap"><div class="directory-row-bar"><button class="directory-row" @click="select(s)"><span>{{s.title}}</span><small><template v-if="s.remote || hasConnectedNodes"><span class="node-tag-pill">{{s.remote?label(s.node):s.device}}</span><span v-if="s.remote && (props.nodes||[]).filter(n=>(n.deviceId||n.id)===(s.node.deviceId||s.node.id)).length>1"> · {{s.node.baseUrl||s.node.url}}</span><template v-if="toolLabel(s)"> · <HarnessIcon :class="{'tool-disabled':s.execution_enabled===false}" :title="s.execution_enabled===false?t('toolPolicyDisabled'):undefined" :session="s" :label="toolLabel(s)" /></template> · </template>{{date(s)}}<template v-if="s.directoryStale"></template></small></button><button v-if="canRename(s)" type="button" class="directory-rename-btn" :title="t('renameSessionAction')" :aria-label="t('renameSessionLabel', { title: s.title })" @click.stop="confirmRename(s)"><svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 20h9"/><path d="M16.5 3.5a2.121 2.121 0 1 1 3 3L7 19l-4 1 1-4Z"/></svg></button><button type="button" class="directory-pin-btn" :class="{pinned:isPinned(s.uid)}" :aria-label="t(isPinned(s.uid)?'unpinSessionLabel':'pinSessionLabel')" :title="t(isPinned(s.uid)?'unpinSessionLabel':'pinSessionLabel')" @click.stop="togglePin(s.uid)"><svg viewBox="0 0 24 24" width="13" height="13" aria-hidden="true"><path d="M12 2l3.09 6.26L22 9.27l-5 4.87 1.18 6.88L12 17.77l-6.18 3.25L7 14.14 2 9.27l6.91-1.01L12 2z" :fill="isPinned(s.uid)?'currentColor':'none'" stroke="currentColor" stroke-width="1.8"/></svg></button>
    <button v-if="!s.remote && s.can_delete" type="button" class="directory-delete-btn"
      :disabled="s.has_running_execution"
      :title="t(s.has_running_execution ? 'localConversationDeleteBusy' : 'localConversationDelete')"
      :aria-label="t('localConversationDeleteLabel', { title: s.title })" @click="confirmDelete(s)">
     <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M3 6h18M8 6V4h8v2M6 6l1 14h10l1-14M10 10v6m4-6v6"/></svg>
    </button></div>
    <select v-if="s.remote && linksAvailable" class="project-link-select" :aria-label="t('projectLinkLabel')" :disabled="linking" :value="selectableProjectValue(s)" @change="setProject(s,$event)"><option value="">{{t('projectLinkNone')}}</option><option :value="TEST_ARCHIVE_PROJECT_ID">{{t('testAndScratchSessions')}}</option><option v-for="p in activeCatalogProjects" :key="p.id" :value="p.id">{{p.title}}</option></select></div>
    </div>
   </details>
   <template v-else><div v-for="s in group.items" :key="s.uid" class="directory-item-wrap"><div class="directory-row-bar"><button class="directory-row" @click="select(s)"><span>{{s.title}}</span><small><template v-if="s.remote || hasConnectedNodes">{{s.remote?label(s.node):s.device}}<span v-if="s.remote && (props.nodes||[]).filter(n=>(n.deviceId||n.id)===(s.node.deviceId||s.node.id)).length>1"> · {{s.node.baseUrl||s.node.url}}</span><template v-if="toolLabel(s)"> · <HarnessIcon :class="{'tool-disabled':s.execution_enabled===false}" :title="s.execution_enabled===false?t('toolPolicyDisabled'):undefined" :session="s" :label="toolLabel(s)" /></template> · </template>{{date(s)}}<template v-if="s.directoryStale"></template></small></button><button v-if="canRename(s)" type="button" class="directory-rename-btn" :title="t('renameSessionAction')" :aria-label="t('renameSessionLabel', { title: s.title })" @click.stop="confirmRename(s)"><svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 20h9"/><path d="M16.5 3.5a2.121 2.121 0 1 1 3 3L7 19l-4 1 1-4Z"/></svg></button><button type="button" class="directory-pin-btn" :class="{pinned:isPinned(s.uid)}" :aria-label="t(isPinned(s.uid)?'unpinSessionLabel':'pinSessionLabel')" :title="t(isPinned(s.uid)?'unpinSessionLabel':'pinSessionLabel')" @click.stop="togglePin(s.uid)"><svg viewBox="0 0 24 24" width="13" height="13" aria-hidden="true"><path d="M12 2l3.09 6.26L22 9.27l-5 4.87 1.18 6.88L12 17.77l-6.18 3.25L7 14.14 2 9.27l6.91-1.01L12 2z" :fill="isPinned(s.uid)?'currentColor':'none'" stroke="currentColor" stroke-width="1.8"/></svg></button>
    <button v-if="!s.remote && s.can_delete" type="button" class="directory-delete-btn"
      :disabled="s.has_running_execution"
      :title="t(s.has_running_execution ? 'localConversationDeleteBusy' : 'localConversationDelete')"
      :aria-label="t('localConversationDeleteLabel', { title: s.title })" @click="confirmDelete(s)">
     <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M3 6h18M8 6V4h8v2M6 6l1 14h10l1-14M10 10v6m4-6v6"/></svg>
    </button></div>
    <select v-if="s.remote && linksAvailable" class="project-link-select" :aria-label="t('projectLinkLabel')" :disabled="linking" :value="selectableProjectValue(s)" @change="setProject(s,$event)"><option value="">{{t('projectLinkNone')}}</option><option :value="TEST_ARCHIVE_PROJECT_ID">{{t('testAndScratchSessions')}}</option><option v-for="p in activeCatalogProjects" :key="p.id" :value="p.id">{{p.title}}</option></select></div></template>
  </template>
  <details v-if="legacy.length" :open="!!search"><summary>{{t('sidebarLegacy',{count:legacy.length})}}</summary><button v-for="s in legacy" :key="s.uid" class="directory-row" @click="select(s)"><span>{{s.title}}</span><small>{{t('sidebarImported')}} · {{date(s)}}<template v-if="s.directoryStale"></template></small></button></details>
  <dialog ref="deleteDialog" class="directory-delete-dialog" :aria-label="t('localConversationDelete')"
    @cancel="deleteBusy && $event.preventDefault()" @close="deleting = null">
   <form @submit.prevent="deleteConversation">
    <h3>{{ t('localConversationDelete') }}</h3>
    <p>{{ t('localConversationDeleteConfirm', { title: deleting?.title || '' }) }}</p>
    <p v-if="deleteError" role="alert">{{ t('localConversationDeleteFailed') }}</p>
    <div class="directory-delete-actions">
     <button type="button" autofocus :disabled="deleteBusy" @click="deleteDialog.close()">{{ t('cancelAction') }}</button>
     <button type="submit" class="directory-delete-confirm" :disabled="deleteBusy">{{ t('localConversationDeleteAction') }}</button>
    </div>
   </form>
  </dialog>
  <dialog ref="renameDialog" class="directory-delete-dialog directory-rename-dialog" :aria-label="t('renameSessionTitle')"
    @cancel="renameBusy && $event.preventDefault()" @close="renaming = null">
   <form @submit.prevent="submitRename">
    <h3>{{ t('renameSessionTitle') }}</h3>
    <p class="directory-rename-hint">{{ t('renameSessionHint') }}<template v-if="renaming?.remote"> {{ t('renameSessionResetHint') }}</template></p>
    <input v-model="renameDraft" type="text" maxlength="256" class="directory-rename-input" :placeholder="renaming?.rawTitle || renaming?.title || t('sessionRenamePlaceholder')" :disabled="renameBusy" autofocus />
    <p v-if="renameError" role="alert">{{ t('renameSessionFailed') }}</p>
    <div class="directory-delete-actions">
     <button type="button" :disabled="renameBusy" @click="renameDialog.close()">{{ t('cancelAction') }}</button>
     <button type="submit" :disabled="renameBusy || (!renaming?.remote && !renameDraft.trim())">{{ t('renameSessionSave') }}</button>
    </div>
   </form>
  </dialog>
 </section>
</template>
<style scoped>
.tool-disabled{filter:grayscale(1);opacity:.45}

.project-create-session{margin-block:4px;padding:4px 8px;font-size:12px}.project-link-select{max-width:100%;width:100%;margin-top:2px;min-height:24px;padding:2px 6px;font-size:11px;color:var(--text-secondary);background:var(--bg-primary)}.directory{min-width:0;max-width:100%}.directory-status{display:flex;justify-content:space-between;align-items:center;gap:8px;flex-wrap:wrap}.directory-filter-bar,.directory-refresh-bar{display:inline-flex;align-items:center;gap:6px}.directory-filter-toggle{display:inline-flex;align-items:center;gap:5px;padding:4px 9px;font-size:12px;color:var(--text-secondary);background:var(--bg-primary)}.directory-filter-toggle.active{color:var(--text-primary);border-color:var(--accent-primary)}.filter-count-badge{display:inline-flex;align-items:center;justify-content:center;min-width:16px;height:16px;padding:0 4px;border-radius:999px;font-size:10px;font-weight:600;color:var(--bg-primary);background:var(--accent-primary)}.directory-filter-reset{padding:4px 8px;font-size:11px;color:var(--text-secondary);background:transparent}.directory-filter-panel{margin-top:8px;padding:10px;border-radius:10px;background:var(--bg-secondary);display:flex;flex-direction:column;gap:8px}.filter-group{display:flex;flex-direction:column;gap:4px}.filter-label{font-size:11px;font-weight:600;color:var(--text-secondary)}.filter-chips{display:flex;flex-wrap:wrap;gap:5px}.filter-chip{padding:3px 8px;min-height:24px;border-radius:999px;font-size:11px;color:var(--text-secondary);background:var(--bg-primary)}.filter-chip.active{color:var(--text-primary);border-color:var(--accent-primary);font-weight:600}.filter-select-grid{display:grid;grid-template-columns:1fr 1fr;gap:6px}.filter-select-field{display:flex;flex-direction:column;gap:3px;min-width:0}.filter-select-field span{font-size:11px;font-weight:600;color:var(--text-secondary)}.filter-select-field select{width:100%;min-height:28px;padding:3px 6px;font-size:11px;color:var(--text-primary);background:var(--bg-primary)}.directory details{margin-top:10px}.directory summary{cursor:pointer;padding:8px 0;color:var(--text-secondary)}.directory-heading{display:inline-flex;align-items:center;gap:6px;max-width:calc(100% - 20px);vertical-align:middle;min-width:0;font-weight:600;color:var(--text-primary)}.directory-heading>span{min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}.directory-heading svg{width:16px;height:16px;flex-shrink:0;color:var(--text-secondary)}.directory-heading small{flex-shrink:0;font-weight:400}.directory-children{margin-inline-start:8px;padding-inline-start:14px;padding-bottom:8px;border-inline-start:1px solid var(--border-color);min-width:0}.directory details+ .directory-row{margin-top:10px}.directory-item-wrap{margin-top:4px}.directory-row-bar{display:flex;align-items:stretch;gap:4px;min-width:0}.directory-row{display:flex;flex:1;flex-direction:column;align-items:flex-start;min-width:0;gap:3px;padding:8px 10px;text-align:left;background:var(--bg-primary);color:var(--text-primary)}.directory-row span{max-width:100%;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}.node-tag-pill{display:inline-block;padding:1px 5px;border-radius:4px;font-size:10px;font-weight:600;background:var(--bg-secondary);color:var(--text-secondary);margin-right:2px}.directory-test-group summary{opacity:0.8}.directory-test-group summary:hover{opacity:1}.directory-rename-btn{flex:0 0 28px;width:28px;min-height:28px;padding:0;display:inline-flex;align-items:center;justify-content:center;color:var(--text-secondary);background:var(--bg-primary)}.directory-rename-btn:hover{color:var(--accent-primary);border-color:var(--accent-primary)}.directory-pin-btn{flex:0 0 28px;width:28px;min-height:28px;padding:0;display:inline-flex;align-items:center;justify-content:center;color:var(--text-secondary);background:var(--bg-primary)}.directory-pin-btn.pinned{color:var(--accent-primary);border-color:var(--accent-primary)}
.directory-rename-dialog form{display:flex;flex-direction:column;gap:10px}
.directory-rename-hint{margin:0;font-size:12px;color:var(--text-secondary);line-height:1.45}
.directory-rename-input{width:100%;box-sizing:border-box;min-height:36px;padding:6px 10px;border:1px solid var(--border-color);border-radius:8px;background:var(--bg-secondary);color:var(--text-primary);font-size:13px}.directory-row small{max-width:100%;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;display:inline-flex;align-items:center;gap:2px}.directory small{font-size:11px;color:var(--text-secondary);overflow-wrap:anywhere}.directory p{overflow-wrap:anywhere}
.directory-delete-btn {
  flex: 0 0 32px;
  padding: 0;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  color: var(--text-secondary);
  background: var(--bg-primary);
}
.directory-delete-btn:hover:not(:disabled), .directory-delete-confirm {
  color: var(--color-error);
}
.directory-delete-dialog {
  width: min(24rem, calc(100vw - 2rem));
  box-sizing: border-box;
  padding: 1rem;
  border: 1px solid var(--border-color);
  border-radius: 10px;
  background: var(--bg-primary);
  color: var(--text-primary);
}
.directory-delete-dialog h3 { margin: 0; }
.directory-delete-actions { display: flex; justify-content: flex-end; gap: 8px; }

/* Metadata shares one cross axis instead of mixing image and text baselines. */
.directory-row > small {
 display:flex;
 align-items:center;
 gap:4px;
 min-width:0;
 max-width:100%;
 min-height:18px;
 line-height:18px;
}
.directory-row > small .node-tag-pill {
 display:inline-flex;
 align-items:center;
 flex-shrink:0;
 margin:0;
 padding:0 5px;
 line-height:18px;
}
.directory-row > small :deep(.harness-icon) {
 display:block;
 flex:0 0 16px;
 width:16px;
 height:16px;
 margin:0;
}
</style>
