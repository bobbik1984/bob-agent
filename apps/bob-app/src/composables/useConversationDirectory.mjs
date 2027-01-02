import {computed,ref,watch,onUnmounted} from 'vue';
import {isRecentProject} from '../recent-projects.mjs';
import {useI18n} from 'vue-i18n';
import {readingCache,readingKey,singleFlight} from '../reading-cache.mjs';
import {kernelBridge} from '../native-bridge.mjs';
import {nodeLabel as label,projectDirectorySnapshot,activeProjects,directoryAssociation,TEST_ARCHIVE_PROJECT_ID} from '../conversation-directory.mjs';
import {checkPath,pathState} from '../path-health.mjs';
import {deviceGroups,deviceFilterKeys} from '../device-paths.mjs';

export function useConversationDirectory(props) {
  const recentClock=ref(Date.now());
  const recentTimer=setInterval(()=>{recentClock.value=Date.now()},10000);
  onUnmounted(()=>clearInterval(recentTimer));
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
  const association=session=>directoryAssociation(associations.value.links,session);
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
  const liveOverrides = ref({});
  function onSessionLiveState(event) {
   const detail = event?.detail;
   if (!detail?.connectionId || !detail?.sessionId) return;
   const uid = `${detail.connectionId}:${detail.sessionId}`;
   const st = String(detail.state || '').trim();
   const prev = liveOverrides.value[uid];
   if (prev?.state === st && prev?.reason === String(detail.reason || '')) return;
   const next = { ...liveOverrides.value };
   if (st === 'running' || st === 'waiting' || st === 'error' || st === 'idle') {
    next[uid] = { state: st, reason: String(detail.reason || ''), at: Date.now() };
   } else {
    delete next[uid];
   }
   liveOverrides.value = next;
  }
  if (typeof window !== 'undefined') {
   window.addEventListener('bob:remote-title-changed', onRemoteTitleChanged);
   window.addEventListener('bob:session-live-state', onSessionLiveState);
  }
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
  let silentInFlight=false;
  async function silentRefresh(){
   if(silentInFlight||loading.value)return;
   if(typeof document!=='undefined'&&document.visibilityState==='hidden')return;
   const nodes=(props.nodes||[]).filter(n=>n.enabled!==false);
   if(!nodes.length)return;
   silentInFlight=true;
   const g=generation;
   try{
    await Promise.all(nodes.map(async n=>{
     const k=listKey(n), revision=readingCache.revision();
     try{
      const rows=await singleFlight(k,()=>checkPath(n,kernelBridge));
      if(!Array.isArray(rows)||g!==generation)return;
      cachedNodes.set(k,rows);
      display(nodes);
      await readingCache.put(k,rows,undefined,revision);
     }catch{}
    }));
   }finally{silentInFlight=false;}
  }
  const livePollTimer=typeof setInterval==='function'?setInterval(()=>{void silentRefresh();},15000):null;
  watch(()=>JSON.stringify((props.nodes||[]).map(n=>[n.id,n.deviceId,n.enabled,n.baseUrl])),()=>{selectedNodes.value=deviceFilterKeys(selectedNodes.value,props.nodes||[]);return refresh()},{immediate:true});
  watch(()=>props.creationRevision,()=>refresh());
  onUnmounted(()=>{if(rodTimer&&typeof clearInterval==='function')clearInterval(rodTimer);if(livePollTimer&&typeof clearInterval==='function')clearInterval(livePollTimer);if(typeof window!=='undefined'){window.removeEventListener('bob:remote-title-changed',onRemoteTitleChanged);window.removeEventListener('bob:session-live-state',onSessionLiveState);}generation++});
  const activeCatalogProjects = computed(() => activeProjects(props.catalog));
  const selectableProjectValue=s=>{const pid=association(s)?.project_id||s.project_id||'';if(pid===TEST_ARCHIVE_PROJECT_ID)return TEST_ARCHIVE_PROJECT_ID;return activeCatalogProjects.value.some(p=>p.id===pid)?pid:'';};
  async function renameRemote(session, clean) {
    const cid = session.node?.id || '';
    const sid = session.id || '';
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
  }
  const snapshot = computed(() => projectDirectorySnapshot({
    catalog: props.catalog, search: props.search, mode: props.mode, translate: t,
    associations: associations.value, remote: remote.value, remoteTitles: remoteTitles.value,
    pinnedUids: pinnedUids.value,
    recentIds: activeFilterCount.value ? [] : activeCatalogProjects.value.map(project => project.id)
      .filter(id => isRecentProject(id, Math.max(recentClock.value, Date.now()))),
    filters: { selectedNodes: hasConnectedNodes.value ? selectedNodes.value : [],
      selectedHarnesses: selectedHarnesses.value, selectedTopic: selectedTopic.value,
      sortBy: effectiveSortBy.value, showRyWorkSessions: showRyWorkSessions.value },
  }));
  const rows = computed(() => snapshot.value.rows);
  const groups = computed(() => snapshot.value.groups);
  const legacy = computed(() => snapshot.value.legacy);
  const filterOptions = computed(() => snapshot.value.filterOptions);
  const ryWorkCount = computed(() => snapshot.value.ryWorkCount);
  return {
    filterOpen, selectedNodes, selectedHarnesses, selectedTopic, sortBy, showRyWorkSessions,
    toggleNodeFilter, toggleHarnessFilter, resetFilters, hasConnectedNodes, activeFilterCount,
    filterOptions, refresh, failures, loading, settledCount, totalCount, rodFrame, ryWorkCount,
    associationError, linksAvailable, linking, setProject, selectableProjectValue, activeCatalogProjects,
    isPinned, togglePin, groups, legacy, renameRemote,
    rows, remote, liveOverrides,
  };
}
