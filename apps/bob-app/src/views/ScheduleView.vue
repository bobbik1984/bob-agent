<script setup>
import { computed, nextTick, onMounted, onUnmounted, reactive, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import CustomSelect from '../components/CustomSelect.vue';
import {
  formatRelativeTodoDate,
  resolveTodoAnchorDate,
  todoPrioritySections,
} from '../todo-archive.mjs';
import { calendarEntries, entryDay } from '../todo-calendar.mjs';
import { calendarPatch, timedDayLayout } from '../calendar-gesture.mjs';
import { computeQuickSchedulePatch, resolveCalendarSwipeStep } from '../mobile-ux-helpers.mjs';
import TicketWalletPanel from '../components/TicketWalletPanel.vue';

const props = defineProps({
  saveItem: { type: Function, default: null },
  schedules: {
    type: Array,
    default: () => [],
  },
  notes: {
    type: Array,
    default: () => [],
  },
  recognizingTicket: {
    type: Boolean,
    default: false,
  },
  projects: {
    type: Array,
    default: () => [],
  },
  onlineProjects: {
    type: Array,
    default: () => [],
  },
  busy: {
    type: Boolean,
    default: false,
  },
});

const emit = defineEmits([
  'create-schedule',
  'update-status',
  'delete-schedule',
  'open-project-todo',
  'promote-todo-project',
  'save-ticket',
  'delete-ticket',
  'recognize-ticket-file',
]);

const { t } = useI18n();
const SCHEDULE_SUBTAB_KEY = 'bob_schedule_subtab';
function loadInitialSubtab() {
  try {
    const saved = globalThis.localStorage?.getItem(SCHEDULE_SUBTAB_KEY);
    if (saved === 'timeline' || saved === 'todo' || saved === 'cron') return saved;
  } catch {}
  return 'todo';
}
const activeSubtab = ref(loadInitialSubtab()); // 'timeline' | 'todo' | 'cron'
watch(activeSubtab, next => {
  try {
    globalThis.localStorage?.setItem(SCHEDULE_SUBTAB_KEY, next);
  } catch {}
});
const todoSearchQuery = ref('');
const todoSourceFilter = ref('__all__'); // '__all__' | '__personal__' | 'ext:<label>'
const showCreateForm = ref(false);
const mobileEditorMoreOpen = ref(false);
const editor = ref(null), editingItem = ref(null), saving = ref(false), saveError = ref('');

function applyQuickScheduleDate(mode) {
  const patch = computeQuickSchedulePatch({
    kind: draft.kind,
    preset: mode,
    dueDate: draft.dueDate,
    deadline: draft.deadline,
    now: new Date(),
  });
  Object.assign(draft, patch);
}
let returnFocus = null;
const timelineViewMode = ref('grid'); // 'grid' | 'list'
const weekOffset = ref(0);
const compactCalendar = ref(globalThis.matchMedia?.('(max-width: 640px)').matches ?? false);
const dayCount = computed(() => compactCalendar.value ? 3 : 7);
let calendarMedia;
function calendarViewportChanged(e) {
  cancelGesture();
  resetCalendarSwipeState();
  compactCalendar.value = e.matches;
  weekOffset.value = 0;
}
const selectedProjectFilter = ref('__all__');

const scheduleKindOptions = computed(() => [
  { value: 'event', label: t('scheduleKindEvent') },
  { value: 'todo', label: t('scheduleKindTodo') },
]);

const allAvailableProjects = computed(() => {
  const map = new Map();
  for (const p of props.projects || []) {
    if (p && p.id) {
      map.set(p.id, {
        id: p.id,
        title: p.title || p.name || p.id,
        source: 'local',
      });
    }
  }
  for (const op of props.onlineProjects || []) {
    if (op && op.id && !map.has(op.id)) {
      map.set(op.id, {
        id: op.id,
        title: `${op.title || op.name || op.id} (Cloud)`,
        source: 'online',
      });
    }
  }
  return Array.from(map.values());
});

const activeTodoItems = computed(() =>
  todoItems.value.filter(
    i => i.status !== 'completed' && i.status !== 'cancelled' && i.status !== 'canceled',
  ),
);

const unassignedTodoCount = computed(() =>
  activeTodoItems.value.filter(i => !i.project_id).length,
);

const activeProjectsWithTodos = computed(() => {
  const counts = new Map();
  for (const item of activeTodoItems.value) {
    if (item.project_id) {
      counts.set(item.project_id, (counts.get(item.project_id) || 0) + 1);
    }
  }
  const result = [];
  for (const [id, count] of counts.entries()) {
    const p = allAvailableProjects.value.find(proj => proj.id === id);
    result.push({
      id,
      title: p ? p.title : id,
      count,
    });
  }
  return result;
});

const projectSelectOptions = computed(() => [
  { value: '', label: t('todoNoProject') },
  ...allAvailableProjects.value.map(p => ({
    value: p.id,
    label: p.title,
  })),
]);

const draft = reactive({
  title: '',
  kind: 'event', // 'event' | 'todo'
  projectId: '',
  dueDate: '',
  deadline: '',
  startDateOnly: false, dueDateOnly: false,
  notes: '',
});

const inboxDraft = reactive({
  content: '',
  projectId: '',
});

const timelineItems = computed(() =>
  (props.schedules || []).filter(item => calendarEntries(item).length),
);

const todoItems = computed(() =>
  (props.schedules || []).filter(item => item.kind !== 'event'),
);

const activePersonalTodoCount = computed(() =>
  activeTodoItems.value.filter(i => !isExternalTodo(i)).length,
);

const activeExternalSources = computed(() => {
  const counts = new Map();
  for (const item of activeTodoItems.value) {
    if (!isExternalTodo(item)) continue;
    const label = String(item.source_label || item.project_id || 'External').trim();
    counts.set(label, (counts.get(label) || 0) + 1);
  }
  return Array.from(counts.entries()).map(([label, count]) => ({
    key: `ext:${label}`,
    label,
    count,
  }));
});

const filteredTodoItems = computed(() => {
  let list = todoItems.value;
  if (todoSourceFilter.value === '__personal__') {
    list = list.filter(item => !isExternalTodo(item));
  } else if (todoSourceFilter.value.startsWith('ext:')) {
    const wantLabel = todoSourceFilter.value.slice(4);
    list = list.filter(
      item =>
        isExternalTodo(item) &&
        String(item.source_label || item.project_id || 'External').trim() === wantLabel,
    );
  }
  if (selectedProjectFilter.value === '__unassigned__') {
    list = list.filter(item => !item.project_id);
  } else if (selectedProjectFilter.value !== '__all__') {
    list = list.filter(item => item.project_id === selectedProjectFilter.value);
  }
  const q = todoSearchQuery.value.trim().toLowerCase();
  if (q) {
    list = list.filter(item => {
      const hay = [
        item.title,
        item.notes,
        item.project_id,
        item.source_label,
        item.location,
        item.counterparty,
      ]
        .filter(Boolean)
        .join(' ')
        .toLowerCase();
      return hay.includes(q);
    });
  }
  return list;
});

const todoDisplaySections = computed(() => todoPrioritySections(filteredTodoItems.value));

const filteredItems = computed(() => {
  if (activeSubtab.value === 'timeline') return timelineItems.value;
  if (activeSubtab.value === 'todo') return filteredTodoItems.value;
  return [];
});

// Smart Week Calendar calculation
// If weekOffset === 0 and today's week has no events, anchor the initial week to the nearest scheduled event
// so canonical fixture events (like '跨平台架构评审会议') and upcoming events are immediately visible on the grid.
function getMondayOf(dateMs) {
  const d = new Date(Number(dateMs) || Date.now());
  const day = d.getDay();
  const diff = d.getDate() - day + (day === 0 ? -6 : 1);
  const mon = new Date(d);
  mon.setDate(diff);
  mon.setHours(0, 0, 0, 0);
  return mon;
}

const baseAnchorMonday = computed(() => getMondayOf(Date.now()));

const activeMonday = computed(() => {
  const mon = compactCalendar.value ? new Date() : new Date(baseAnchorMonday.value);
  mon.setHours(0,0,0,0);
  mon.setDate(mon.getDate() + weekOffset.value * dayCount.value);
  return mon;
});

const dayLabelKeys = ['dayMon', 'dayTue', 'dayWed', 'dayThu', 'dayFri', 'daySat', 'daySun'];

function buildDaysForOffset(offsetValue) {
  const mon = compactCalendar.value ? new Date() : new Date(baseAnchorMonday.value);
  mon.setHours(0, 0, 0, 0);
  mon.setDate(mon.getDate() + offsetValue * dayCount.value);
  const todayStr = new Date().toDateString();
  const days = [];
  for (let i = 0; i < dayCount.value; i += 1) {
    const d = new Date(mon);
    d.setDate(mon.getDate() + i);
    const yyyy = d.getFullYear();
    const mm = String(d.getMonth() + 1).padStart(2, '0');
    const dd = String(d.getDate()).padStart(2, '0');
    days.push({
      index: i,
      labelKey: dayLabelKeys[(d.getDay() + 6) % 7],
      dateNum: d.getDate(),
      monthNum: d.getMonth() + 1,
      dateStr: `${yyyy}-${mm}-${dd}`,
      isToday: d.toDateString() === todayStr,
      startMs: d.getTime(),
      endMs: new Date(d.getFullYear(), d.getMonth(), d.getDate() + 1).getTime(),
    });
  }
  return days;
}

const weekDays = computed(() => buildDaysForOffset(weekOffset.value));

const calendarPanes = computed(() => [
  { rel: -1, role: 'prev', key: `p-${weekOffset.value - 1}`, days: buildDaysForOffset(weekOffset.value - 1) },
  { rel: 0, role: 'current', key: `p-${weekOffset.value}`, days: weekDays.value },
  { rel: 1, role: 'next', key: `p-${weekOffset.value + 1}`, days: buildDaysForOffset(weekOffset.value + 1) },
]);

const weekRangeLabel = computed(() => {
  const days = weekDays.value;
  if (!days.length) return '';
  const first = new Date(days[0].startMs);
  const last = new Date(days[days.length-1].startMs);
  const y1 = first.getFullYear();
  const m1 = first.getMonth() + 1;
  const d1 = first.getDate();
  const m2 = last.getMonth() + 1;
  const d2 = last.getDate();
  return `${y1}/${String(m1).padStart(2, '0')}/${String(d1).padStart(2, '0')} - ${String(m2).padStart(2, '0')}/${String(d2).padStart(2, '0')}`;
});

// Always render full 24 hours (00:00 - 23:00) so the timeline is complete without top/bottom gaps
const visibleHours = computed(() => Array.from({ length: 24 }, (_, i) => i));

const nowMinutes = ref(new Date().getHours() * 60 + new Date().getMinutes());
let nowTimer = null;
const currentTimeTopPercent = computed(() => (nowMinutes.value / (24 * 60)) * 100);

const gesture = ref(null), calendarSaving=ref(false), calendarError=ref('');
let pointerDrag=null, suppressClickUntil=0;
const calendarViewportRef = ref(null);
const calendarSwipeDragPx = ref(0);
const calendarSwipeTargetStep = ref(0); // -1 (prev), 0 (center), 1 (next)
const calendarSwipeAnimating = ref(false);
let calendarSwipeTimer = null;
let calendarTouchState = null;

function resetCalendarSwipeState() {
  if (calendarSwipeTimer) {
    clearTimeout(calendarSwipeTimer);
    calendarSwipeTimer = null;
  }
  calendarTouchState = null;
  calendarSwipeAnimating.value = false;
  calendarSwipeTargetStep.value = 0;
  calendarSwipeDragPx.value = 0;
}

function stepCalendarPeriod(delta) {
  resetCalendarSwipeState();
  weekOffset.value += delta;
}

function jumpCalendarToday() {
  resetCalendarSwipeState();
  weekOffset.value = 0;
  nextTick(() => scrollToCurrentTime(true));
}

const isCalendarSwiping = computed(
  () => calendarSwipeDragPx.value !== 0 || calendarSwipeAnimating.value,
);

function onCalendarTouchStart(event) {
  if (pointerDrag || gesture.value || calendarSaving.value || calendarSwipeAnimating.value) return;
  if (!event.touches || event.touches.length !== 1) {
    if (calendarTouchState) onCalendarTouchCancel();
    return;
  }
  const target = event.target;
  if (
    target?.closest?.('.calendar-event-block, .todo-calendar-marker, .calendar-resize-handle, button, input, select, textarea')
  ) {
    return;
  }
  const touch = event.touches[0];
  const vpWidth = calendarViewportRef.value?.clientWidth || 300;
  calendarTouchState = {
    touchId: touch.identifier,
    startX: touch.clientX,
    startY: touch.clientY,
    lastX: touch.clientX,
    lastY: touch.clientY,
    startTime: Date.now(),
    viewportWidth: vpWidth,
    lockedAxis: null,
  };
  calendarSwipeTargetStep.value = 0;
  calendarSwipeDragPx.value = 0;
}

function onCalendarTouchMove(event) {
  const st = calendarTouchState;
  if (!st || pointerDrag || gesture.value) return;
  if (!event.touches || event.touches.length !== 1) {
    onCalendarTouchCancel();
    return;
  }
  const touch = Array.from(event.touches).find(item => item.identifier === st.touchId);
  if (!touch) {
    onCalendarTouchCancel();
    return;
  }
  st.lastX = touch.clientX;
  st.lastY = touch.clientY;
  const dx = st.lastX - st.startX;
  const dy = st.lastY - st.startY;
  if (!st.lockedAxis) {
    if (Math.abs(dx) < 8 && Math.abs(dy) < 8) return;
    st.lockedAxis = Math.abs(dx) >= Math.abs(dy) * 1.15 ? 'x' : 'y';
  }
  if (st.lockedAxis === 'x') {
    if (event.cancelable) event.preventDefault();
    const limit = Math.max(120, st.viewportWidth);
    calendarSwipeDragPx.value = Math.max(-limit, Math.min(limit, dx));
  }
}

function onCalendarTouchEnd(event) {
  const st = calendarTouchState;
  if (!st) return;
  const changed = event?.changedTouches ? Array.from(event.changedTouches) : [];
  if (changed.length && !changed.some(item => item.identifier === st.touchId)) {
    return;
  }
  calendarTouchState = null;
  if (pointerDrag || gesture.value || st.lockedAxis !== 'x') {
    calendarSwipeDragPx.value = 0;
    return;
  }
  if (event?.touches && event.touches.length > 0) {
    onCalendarTouchCancel();
    return;
  }
  const step = resolveCalendarSwipeStep({
    dx: st.lastX - st.startX,
    dy: st.lastY - st.startY,
    durationMs: Date.now() - st.startTime,
    viewportWidth: st.viewportWidth,
    axisRatio: 1.15,
  });
  suppressClickUntil = Date.now() + 320;
  calendarSwipeAnimating.value = true;
  calendarSwipeDragPx.value = 0;
  calendarSwipeTargetStep.value = step;
  if (calendarSwipeTimer) clearTimeout(calendarSwipeTimer);
  calendarSwipeTimer = setTimeout(() => {
    calendarSwipeTimer = null;
    calendarSwipeAnimating.value = false;
    calendarSwipeTargetStep.value = 0;
    calendarSwipeDragPx.value = 0;
    if (step !== 0) {
      weekOffset.value += step;
    }
  }, 225);
}

function onCalendarTouchCancel() {
  if (calendarTouchState?.lockedAxis === 'x') {
    calendarTouchState = null;
    calendarSwipeAnimating.value = true;
    calendarSwipeDragPx.value = 0;
    calendarSwipeTargetStep.value = 0;
    if (calendarSwipeTimer) clearTimeout(calendarSwipeTimer);
    calendarSwipeTimer = setTimeout(() => {
      calendarSwipeTimer = null;
      calendarSwipeAnimating.value = false;
    }, 220);
  } else {
    calendarTouchState = null;
    calendarSwipeDragPx.value = 0;
  }
}

const calendarSwipeTrackStyle = computed(() => {
  if (calendarSwipeAnimating.value) {
    const pct = calendarSwipeTargetStep.value === 1
      ? '-66.666667%'
      : calendarSwipeTargetStep.value === -1
        ? '0%'
        : '-33.333333%';
    return {
      transform: `translate3d(${pct}, 0, 0)`,
      transition: 'transform 220ms cubic-bezier(0.22, 1, 0.36, 1)',
    };
  }
  if (calendarSwipeDragPx.value !== 0) {
    return {
      transform: `translate3d(calc(-33.333333% + ${calendarSwipeDragPx.value}px), 0, 0)`,
      transition: 'none',
    };
  }
  return {
    transform: 'translate3d(-33.333333%, 0, 0)',
    transition: 'none',
  };
});
const entries = computed(() => timelineItems.value.flatMap(item=>{
  const patch=gesture.value?.patch;
  if(patch?.id===item.id)item={...item,start_at:patch.startAt,end_at:patch.endAt,timing:patch.timing};
  if(item.start_at && item.end_at && !item.timing?.start_date && !item.timing?.due_date)
    return [{...item,key:item.id,at:Number(item.start_at),until:Number(item.end_at),boundary:item.kind==='event'?'event':'range',original:item}];
  return calendarEntries(item);
}));
function timedItems(day){return timedDayLayout(entries.value,day.startMs,day.endMs);}
function blockStyle(ev){return {top:`${ev.top}%`,height:`${ev.height}%`,left:`calc(${ev.lane/ev.lanes*100}% + 2px)`,width:`calc(${100/ev.lanes}% - 4px)`};}
function eventDescription(ev){return `${ev.title} · ${boundaryLabel(ev)} · ${ev.date || formatDue(ev.at)}${ev.until?' – '+formatDue(ev.until):''}`;}
function eventClick(ev){if(Date.now()>suppressClickUntil && !calendarSaving.value)openEditor(ev);}
let touchHoldTimer = null;
function clearTouchHoldTimer(){
  if(touchHoldTimer){clearTimeout(touchHoldTimer);touchHoldTimer=null;}
}
function startGesture(e,ev,mode='move'){
  if(e.button!==0 || calendarSaving.value || props.busy)return;
  calendarError.value='';
  clearTouchHoldTimer();
  const isTouch = e.pointerType === 'touch';
  const grid = gridBodyRef.value;
  if(!grid)return;
  const columns=[...grid.querySelectorAll('.days-columns-grid[data-pane="current"] .day-column')];
  const column=columns.find(c=>c.dataset.date===entryDay(ev)) || e.currentTarget?.closest?.('.day-column');
  const originIndex=columns.indexOf(column);
  // On touchscreens, wait for a deliberate long-press (320ms) before entering drag mode so normal
  // taps always open the event editor and vertical finger swipes scroll the calendar smoothly.
  // Never call setPointerCapture eagerly on pointerdown: Android WebView can swallow click events.
  pointerDrag={
    ev,
    mode,
    x:e.clientX,
    y:e.clientY,
    originIndex,
    columns,
    scroll:grid.scrollTop,
    moved:false,
    armed:!isTouch,
    isTouch,
    pointer:e.pointerId,
    target:e.currentTarget,
  };
  if(isTouch){
    touchHoldTimer=setTimeout(()=>{
      touchHoldTimer=null;
      const d=pointerDrag;
      if(!d || d.pointer!==e.pointerId || d.moved)return;
      d.armed=true;
      d.moved=true;
      try{d.target?.setPointerCapture?.(d.pointer);}catch{}
      try{globalThis.navigator?.vibrate?.(12);}catch{}
      try{gesture.value={patch:calendarPatch(d.ev,d.mode,0,0),valid:true};}catch{gesture.value={valid:false};}
    },320);
  }
}
function moveGesture(e){
  const d=pointerDrag;if(!d || e.pointerId!==d.pointer)return;
  const dist=Math.hypot(e.clientX-d.x,e.clientY-d.y);
  if(!d.armed){
    // Finger moved before long-press armed: abort drag intent and let native scroll/tap proceed.
    if(dist>=12){clearTouchHoldTimer();pointerDrag=null;}
    return;
  }
  if(!d.moved && dist<(d.isTouch?14:6))return;
  if(!d.moved){
    d.moved=true;
    try{d.target?.setPointerCapture?.(d.pointer);}catch{}
  }
  if(e.cancelable)e.preventDefault();
  const grid=gridBodyRef.value,rect=grid.getBoundingClientRect();
  if(!d.ev.date){if(e.clientY<rect.top+28)grid.scrollTop-=14;else if(e.clientY>rect.bottom-28)grid.scrollTop+=14;}
  const index=d.columns.findIndex(c=>{const b=c.getBoundingClientRect();return e.clientX>=b.left && e.clientX<=b.right;});
  if(index<0)return;
  const minutes=d.ev.date?0:Math.round(((e.clientY-d.y+grid.scrollTop-d.scroll)/d.columns[0].offsetHeight*1440)/15)*15;
  try{gesture.value={patch:calendarPatch(d.ev,d.mode,index-d.originIndex,minutes),valid:true};}
  catch{gesture.value={valid:false};}
}
function cancelGesture(){
  clearTouchHoldTimer();
  const wasDragging = Boolean(pointerDrag?.moved || gesture.value);
  pointerDrag=null;gesture.value=null;
  if(wasDragging)suppressClickUntil=Date.now()+300;
}
async function finishGesture(e){
  const d=pointerDrag;if(!d || e.pointerId!==d.pointer)return;
  clearTouchHoldTimer();
  pointerDrag=null;if(!d.moved)return;
  suppressClickUntil=Date.now()+400;
  if(!gesture.value?.valid){calendarError.value=t('scheduleInvalidDates');gesture.value=null;return;}
  const patch=gesture.value.patch;calendarSaving.value=true;
  try{if(!props.saveItem)throw new Error('UNAVAILABLE');await props.saveItem(patch);}
  catch{calendarError.value=t('scheduleSaveFailed');}
  finally{calendarSaving.value=false;gesture.value=null;}
}
function gestureKey(e){if(e.key==='Escape' && pointerDrag)cancelGesture();}
function allDayItems(day) {return entries.value.filter(ev=>ev.date===day.dateStr);}
function boundaryLabel(ev) {return t(ev.boundary==='due'?'todoDueLabel':ev.boundary==='start'?'todoStartLabel':'scheduleKindEvent');}
function dateValue(item,boundary) {return item.timing?.[`${boundary}_date`] || formatDue(boundary==='start'?item.start_at:item.end_at);}
function changePrecision(boundary) {
  const field=boundary==='start'?'dueDate':'deadline';
  const dateOnly=boundary==='start'?draft.startDateOnly:draft.dueDateOnly;
  if(dateOnly) draft[field]=draft[field].slice(0,10);
  else if(draft[field] && draft[field].length===10) draft[field]='';
}

async function openEditor(item = null, date = '') {
  item = item?.original || item;
  editingItem.value = item; saveError.value = '';
  mobileEditorMoreOpen.value = false;
  returnFocus = document.activeElement;
  const asLocal = ms => ms ? new Date(Number(ms) - new Date(Number(ms)).getTimezoneOffset()*60000).toISOString().slice(0,16) : '';
  Object.assign(draft, {title:item?.title || '',kind:item?.kind || (activeSubtab.value === 'todo' ? 'todo':'event'),projectId:item?.project_id || '',dueDate:item ? (item.timing?.start_date || asLocal(item.start_at)) : date,deadline:item?.timing?.due_date || asLocal(item?.end_at),startDateOnly:!!item?.timing?.start_date,dueDateOnly:!!item?.timing?.due_date,notes:item?.notes || ''});
  showCreateForm.value = true;
  await nextTick();
  if (editor.value && !editor.value.open) editor.value.showModal();
}
function closeEditor() {
  if (saving.value) return;
  editor.value?.close(); showCreateForm.value = false; returnFocus?.focus?.();
}
function handleSlotClick(dayObj, hour) {
  if (Date.now() <= suppressClickUntil || calendarSaving.value) return;
  openEditor(null, `${dayObj.dateStr}T${String(hour).padStart(2,'0')}:00`);
}

function getProjectName(projectId) {
  if (!projectId) return '';
  const found = allAvailableProjects.value.find(p => p.id === projectId);
  return found ? found.title : projectId;
}

watch(
  () => draft.kind,
  nextKind => {
    if (nextKind === 'event') {
      draft.startDateOnly = false;
      draft.dueDateOnly = false;
      if (draft.dueDate && draft.dueDate.length === 10) draft.dueDate = `${draft.dueDate}T09:00`;
      if (draft.deadline && draft.deadline.length === 10) draft.deadline = '';
    }
  },
);

function switchSubtab(tab) {
  activeSubtab.value = tab;
  if (tab === 'timeline') draft.kind = 'event';
  else if (tab === 'todo') draft.kind = 'todo';
}

async function submitNewSchedule() {
  if (saving.value || !draft.title.trim()) return;
  const startAt = draft.dueDate && !(draft.kind==='todo' && draft.startDateOnly) ? Date.parse(draft.dueDate) : null;
  const endAt = draft.deadline && !draft.dueDateOnly ? Date.parse(draft.deadline) : null;
  const invalidDateOnlyRange =
    draft.kind === 'todo' &&
    draft.startDateOnly &&
    draft.dueDateOnly &&
    Boolean(draft.dueDate) &&
    Boolean(draft.deadline) &&
    draft.deadline < draft.dueDate;
  if ((startAt !== null && !Number.isFinite(startAt)) || (endAt !== null && !Number.isFinite(endAt))
      || (draft.kind === 'event' && startAt === null) || (startAt !== null && endAt !== null && endAt < startAt)
      || invalidDateOnlyRange) {
    saveError.value = t('scheduleInvalidDates'); return;
  }
  saving.value = true; saveError.value = '';
  try {
    if (!props.saveItem) throw new Error('UNAVAILABLE');
    await props.saveItem({id:editingItem.value?.id || `sched-${crypto.randomUUID()}`,
      expectedVersion:editingItem.value?.version ?? null,title:draft.title.trim(),kind:draft.kind,
      projectId:draft.projectId || null,startAt,endAt,notes:draft.notes.trim(),
      timing:draft.kind==='todo' ? {...(editingItem.value?.timing || {}),
        start_date:draft.startDateOnly && draft.dueDate ? draft.dueDate : null,
        due_date:draft.dueDateOnly && draft.deadline ? draft.deadline : null} : {}});
    saving.value = false; closeEditor();
  } catch { saveError.value = t('scheduleSaveFailed'); }
  finally { saving.value = false; }
}

function submitInboxCapture() {
  const raw = inboxDraft.content.trim();
  if (!raw) return;
  const lines = raw.split(/\r?\n/);
  const title = lines[0].trim();
  const notes = lines.slice(1).join('\n').trim();
  emit('create-schedule', {
    id: `sched-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
    title,
    kind: 'todo',
    projectId: inboxDraft.projectId || null,
    startAt: null,
    notes,
  });
  inboxDraft.content = '';
}

function handleInboxKeydown(event) {
  if ((event.ctrlKey || event.metaKey) && event.key === 'Enter') {
    event.preventDefault();
    submitInboxCapture();
  }
}

function formatDue(ms) {
  if (!ms) return '';
  try {
    return new Date(Number(ms)).toLocaleString([], {
      month: 'short',
      day: 'numeric',
      hour: '2-digit',
      minute: '2-digit',
    });
  } catch {
    return '';
  }
}

function formatHour(h) {
  return `${String(h).padStart(2, '0')}:00`;
}

function isCompleted(item) {
  return item?.status === 'completed';
}

function isCancelled(item) {
  return item?.status === 'cancelled' || item?.status === 'canceled';
}

function isExternalTodo(item) {
  return String(item?.id || '').startsWith('ext:');
}

function safeExternalUrl(raw) {
  const s = String(raw || '').trim();
  return /^https?:\/\/[^\s]+$/i.test(s) ? s : '';
}

function isTodoHighPriority(item) {
  return String(item?.priority || '').trim().toUpperCase() === 'P1';
}

function isTodoInProgress(item) {
  return item?.status === 'in_progress' || item?.status === '进行中';
}

function hasTodoAnchor(item) {
  return Boolean(resolveTodoAnchorDate(item));
}

function todoRelativeInfo(item) {
  return formatRelativeTodoDate(item);
}

function todoRelativeLabel(item) {
  const rel = todoRelativeInfo(item);
  if (!rel.bucket) return '';
  let base = '';
  if (rel.bucket === 'overdue') {
    base = t('todoDateOverdueDays', { days: Math.max(1, Math.abs(rel.daysDiff || 1)) });
  } else if (rel.bucket === 'today') {
    base = t('todoDateToday');
  } else if (rel.bucket === 'tomorrow') {
    base = t('todoDateTomorrow');
  } else {
    base = rel.shortDate;
  }
  return rel.timeText ? `${base} ${rel.timeText}` : base;
}

function todoMetaLine(item) {
  if (!item || typeof item !== 'object') return '';
  const parts = [];
  if (item.location) parts.push(String(item.location).trim());
  if (item.counterparty) parts.push(String(item.counterparty).trim());
  if (!item.project_id && item.source_label) parts.push(String(item.source_label).trim());
  return parts.filter(Boolean).join(' · ');
}

function todoSectionTitle(key) {
  return {
    overdue: 'todoSectionOverdue',
    today: 'todoSectionToday',
    upcoming: 'todoSectionUpcoming',
    focus: 'todoSectionFocus',
    backlog: 'todoSectionBacklog',
    archived: 'todoSectionArchived',
  }[key] || 'scheduleTabTodo';
}

async function pinTodoToday(item) {
  if (!props.saveItem || !item?.id || saving.value) return;
  const now = new Date();
  const todayStr = `${now.getFullYear()}-${String(now.getMonth() + 1).padStart(2, '0')}-${String(now.getDate()).padStart(2, '0')}`;
  try {
    await props.saveItem({
      id: item.id,
      expectedVersion: item.version ?? null,
      title: item.title,
      kind: item.kind || 'todo',
      projectId: item.project_id || null,
      startAt: item.start_at ?? null,
      endAt: null,
      notes: item.notes || '',
      timing: {
        ...(item.timing || {}),
        due_date: todayStr,
      },
    });
  } catch {}
}

function toggleCompleted(item) {
  const nextStatus = isCompleted(item) ? 'scheduled' : 'completed';
  emit('update-status', { id: item.id, status: nextStatus });
}

function cancelItem(item) {
  emit('update-status', { id: item.id, status: 'cancelled' });
}

function deleteItem(item) {
  if (!item?.id) return;
  emit('delete-schedule', item.id);
  if (editingItem.value?.id === item.id) {
    closeEditor();
  }
}

const ticketCount = computed(() =>
  (props.notes || []).filter(n =>
    (n.tags || []).some(tag => tag === 'ticket' || String(tag).startsWith('ticket:'))
  ).length,
);

const gridBodyRef = ref(null);

function scrollToCurrentTime(smooth = false) {
  const container = gridBodyRef.value;
  if (!container) return;
  const days = weekDays.value;
  const hasToday = days.some(d => d.isToday);
  let targetHour = Math.max(0, new Date().getHours() - 2);

  if (!hasToday && days.length) {
    const weekStart = days[0].startMs;
    const weekEnd = days[days.length-1].endMs;
    const weekEvents = timelineItems.value
      .map(ev => Number(ev.start_at || ev.due_at_ms || 0))
      .filter(ts => ts >= weekStart && ts < weekEnd)
      .sort((a, b) => a - b);
    if (weekEvents.length > 0) {
      const firstEventHour = new Date(weekEvents[0]).getHours();
      targetHour = Math.max(0, firstEventHour - 4);
    } else {
      targetHour = 8;
    }
  }

  const slotEl = container.querySelector('.days-columns-grid[data-pane="current"] .hour-slot-cell');
  const slotHeight = slotEl ? slotEl.offsetHeight : 49.6;
  const maxScroll = Math.max(0, container.scrollHeight - container.clientHeight);
  const scrollY = Math.min(maxScroll, Math.max(0, targetHour * slotHeight));
  try {
    container.scrollTo({ top: scrollY, behavior: smooth ? 'smooth' : 'auto' });
  } catch {
    container.scrollTop = scrollY;
  }
}

onMounted(() => {
  calendarMedia=window.matchMedia('(max-width: 640px)');
  calendarMedia.addEventListener('change',calendarViewportChanged);
  window.addEventListener('pointermove',moveGesture,{passive:false});
  window.addEventListener('pointerup',finishGesture);
  window.addEventListener('pointercancel',cancelGesture);
  window.addEventListener('keydown',gestureKey);
  nowTimer = setInterval(() => {
    const d = new Date();
    nowMinutes.value = d.getHours() * 60 + d.getMinutes();
  }, 60000);
  setTimeout(() => scrollToCurrentTime(false), 80);
});

onUnmounted(() => {
  calendarMedia?.removeEventListener('change',calendarViewportChanged);
  clearTouchHoldTimer();
  if (nowTimer) clearInterval(nowTimer);
  if (calendarSwipeTimer) clearTimeout(calendarSwipeTimer);
  window.removeEventListener('pointermove',moveGesture);window.removeEventListener('pointerup',finishGesture);window.removeEventListener('pointercancel',cancelGesture);window.removeEventListener('keydown',gestureKey);
});

watch([activeSubtab, timelineViewMode, compactCalendar], () => {
  if (activeSubtab.value === 'timeline' && timelineViewMode.value === 'grid') {
    setTimeout(() => scrollToCurrentTime(false), 60);
  }
});
</script>

<template>
  <section
    class="primary-view schedule-view"
    :class="{ 'is-timeline-subtab': activeSubtab === 'timeline' }"
    :aria-label="t('scheduleViewTitle')"
  >
    <header class="view-subtab-bar">
      <div class="view-subtabs" role="tablist">
        <button
          type="button"
          class="view-subtab-btn"
          :class="{ active: activeSubtab === 'timeline' }"
          @click="switchSubtab('timeline')"
        >
          <svg class="inline-svg" viewBox="0 0 24 24" aria-hidden="true">
            <rect x="3" y="4" width="18" height="18" rx="2" />
            <path d="M16 2v4M8 2v4M3 10h18" />
          </svg>
          <span>{{ t(compactCalendar ? 'scheduleTabThreeDays' : 'scheduleTabTimeline') }}</span>
          <span class="subtab-count">{{ timelineItems.length }}</span>
        </button>
        <button
          type="button"
          class="view-subtab-btn"
          :class="{ active: activeSubtab === 'todo' }"
          @click="switchSubtab('todo')"
        >
          <svg class="inline-svg" viewBox="0 0 24 24" aria-hidden="true">
            <rect x="3" y="3" width="18" height="18" rx="2" />
            <path d="m9 12 2 2 4-4" />
          </svg>
          <span>{{ t('scheduleTabTodo') }}</span>
          <span class="subtab-count">{{ activeTodoItems.length }}</span>
        </button>
        <button
          type="button"
          class="view-subtab-btn"
          :class="{ active: activeSubtab === 'cron' }"
          @click="switchSubtab('cron')"
        >
          <svg class="inline-svg" viewBox="0 0 24 24" aria-hidden="true">
            <circle cx="12" cy="12" r="9" />
            <path d="M12 7v5l3 3" />
          </svg>
          <span>{{ t('scheduleTabCron') }}</span>
        </button>
        </div>

      <button
        type="button"
        class="compact-add-btn"
        :class="{ active: showCreateForm }"
        :style="{ visibility: activeSubtab === 'cron' ? 'hidden' : 'visible' }"
        @click="openEditor()"
      >
        + {{ t('scheduleToggleNewBtn') }}
      </button>
    </header>

    <div class="view-content-body">
      <!-- Collapsible Quick Schedule / Event Form -->
      <dialog ref="editor" class="schedule-editor" aria-labelledby="schedule-editor-title" @cancel.prevent="closeEditor" @click="event => { if (event.target === editor) closeEditor(); }">
      <form v-if="showCreateForm"
        class="quick-schedule-form hub-card"
        @submit.prevent="submitNewSchedule"
      >
        <div class="mobile-sheet-handle" aria-hidden="true"></div>
        <header class="schedule-editor-header">
          <h3 id="schedule-editor-title">{{ t(editingItem ? 'scheduleEditTitle' : 'scheduleToggleNewBtn') }}</h3>
          <div class="schedule-editor-header-actions">
            <button v-if="editingItem && !isExternalTodo(editingItem)" type="button" class="mini-ghost-btn schedule-delete-btn" :disabled="saving" @click="deleteItem(editingItem)">{{ t('scheduleDeleteBtn') }}</button>
            <button type="button" class="mini-ghost-btn" :disabled="saving" @click="closeEditor">{{ t('scheduleClose') }}</button>
          </div>
        </header>
        <p v-if="saveError" class="schedule-editor-error" role="alert">{{ saveError }}</p>
        <p v-if="editingItem?.timing?.inference_note" class="schedule-time-context">{{ editingItem.timing.inference_note }}</p>
        <fieldset :disabled="saving" class="schedule-editor-fields">
          <div class="schedule-editor-body">
            <input
              v-model="draft.title"
              type="text"
              class="schedule-title-input"
              :placeholder="t('scheduleNewTitlePlaceholder')"
              :aria-label="t('scheduleNewTitlePlaceholder')"
              autofocus
              required
            />
            <div class="schedule-quick-date-row">
              <button type="button" class="schedule-quick-pill" @click="applyQuickScheduleDate('today')">{{ t('todoDateToday') }}</button>
              <button type="button" class="schedule-quick-pill" @click="applyQuickScheduleDate('tomorrow')">{{ t('todoDateTomorrow') }}</button>
              <button type="button" class="schedule-quick-pill" @click="applyQuickScheduleDate('week')">{{ t('scheduleQuickThisWeek') }}</button>
              <button v-if="draft.kind === 'todo'" type="button" class="schedule-quick-pill" @click="applyQuickScheduleDate('none')">{{ t('scheduleQuickNoDate') }}</button>
            </div>
            <div v-if="draft.kind === 'event'" class="schedule-editor-time-group">
              <div class="schedule-time-label-row">
                <span class="schedule-field-label">{{ t('scheduleDueLabel') }}</span>
              </div>
              <input v-model="draft.dueDate" type="datetime-local" class="schedule-date-input" required :aria-label="t('scheduleDueLabel')" />
            </div>
            <button
              v-if="compactCalendar && !editingItem"
              type="button"
              class="schedule-more-fields-toggle"
              :aria-expanded="mobileEditorMoreOpen"
              @click="mobileEditorMoreOpen = !mobileEditorMoreOpen"
            >
              <span>{{ t(mobileEditorMoreOpen ? 'scheduleHideMoreOptions' : 'scheduleShowMoreOptions') }}</span>
            </button>
            <div v-show="!compactCalendar || !!editingItem || mobileEditorMoreOpen" class="schedule-secondary-fields">
            <div class="schedule-editor-two-col">
              <CustomSelect
                v-model="draft.kind"
                :disabled="!!editingItem"
                :options="scheduleKindOptions"
                class="schedule-kind-select"
              />
              <CustomSelect
                v-model="draft.projectId"
                :disabled="!!editingItem && draft.kind !== 'todo'"
                :options="projectSelectOptions"
                class="schedule-project-select"
              />
            </div>
            <div v-if="draft.kind === 'todo'" class="schedule-editor-time-group">
              <div class="schedule-time-label-row">
                <span class="schedule-field-label">{{ t('todoStartOptional') }}</span>
                <label class="schedule-inline-check">
                  <input type="checkbox" v-model="draft.startDateOnly" @change="changePrecision('start')" />
                  <span>{{ t('todoStartDateOnly') }}</span>
                </label>
              </div>
              <input v-model="draft.dueDate" :type="draft.startDateOnly ? 'date' : 'datetime-local'" class="schedule-date-input" :aria-label="t('todoStartOptional')" />
            </div>
            <div class="schedule-editor-time-group">
              <div class="schedule-time-label-row">
                <span class="schedule-field-label">{{ t(draft.kind==='todo'?'todoDueOptional':'calendarEndOptional') }}</span>
                <label v-if="draft.kind === 'todo'" class="schedule-inline-check">
                  <input type="checkbox" v-model="draft.dueDateOnly" @change="changePrecision('due')" />
                  <span>{{ t('todoDueDateOnly') }}</span>
                </label>
              </div>
              <input v-model="draft.deadline" :type="draft.dueDateOnly ? 'date' : 'datetime-local'" class="schedule-date-input" :aria-label="t(draft.kind==='todo'?'todoDueOptional':'calendarEndOptional')" />
            </div>
            <textarea
              v-model="draft.notes"
              rows="3"
              class="schedule-notes-input"
              :placeholder="t('scheduleNotesPlaceholder')"
              :aria-label="t('scheduleNotesPlaceholder')"
            ></textarea>
            </div>
            <button
              type="submit"
              class="primary-action-btn schedule-editor-submit"
              :disabled="busy || saving || !draft.title.trim()"
            >
              {{ t(editingItem ? 'scheduleSaveChanges' : 'scheduleAddBtn') }}
            </button>
            <div v-if="editingItem" class="schedule-editor-footer-actions">
              <button
                type="button"
                class="mini-ghost-btn"
                :disabled="saving"
                @click="toggleCompleted(editingItem); closeEditor()"
              >
                {{ isCompleted(editingItem) ? t('scheduleReopenBtn') : t('scheduleMarkDoneBtn') }}
              </button>
              <button
                v-if="editingItem.kind !== 'event' && !editingItem.project_id"
                type="button"
                class="mini-ghost-btn"
                :disabled="saving"
                @click="emit('promote-todo-project', editingItem); closeEditor()"
              >
                {{ t('todoPromoteToProjectBtn') }}
              </button>
              <button
                v-if="!isCancelled(editingItem)"
                type="button"
                class="mini-ghost-btn"
                :disabled="saving"
                @click="cancelItem(editingItem); closeEditor()"
              >
                {{ t('scheduleCancelBtn') }}
              </button>
            </div>
          </div>
        </fieldset>
      </form>
      </dialog>

      <!-- SUBTAB 1: WEEK TIMELINE & CALENDAR GRID VIEW -->
      <template v-if="activeSubtab === 'timeline'">
        <section class="week-calendar-card hub-card">
          <div class="week-calendar-toolbar">
            <strong class="week-range-label" :title="weekRangeLabel"><span class="week-range-full">{{ weekRangeLabel }}</span><span class="week-range-short">{{ weekRangeLabel.slice(5).replaceAll('/', '.') }}</span></strong>
            <div class="week-nav-btns">
              <button type="button" class="calendar-icon-btn" :title="t(compactCalendar ? 'calendarPrevThreeDays' : 'calendarPrevWeek')" :aria-label="t(compactCalendar ? 'calendarPrevThreeDays' : 'calendarPrevWeek')" @click="stepCalendarPeriod(-1)"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="m14 6-6 6 6 6" /></svg></button>
              <button type="button" class="calendar-icon-btn" :class="{ active: weekOffset === 0 }" :title="t(compactCalendar ? 'calendarToday' : 'calendarThisWeek')" :aria-label="t(compactCalendar ? 'calendarToday' : 'calendarThisWeek')" @click="jumpCalendarToday()"><svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="7"/></svg></button>
              <button type="button" class="calendar-icon-btn" :title="t(compactCalendar ? 'calendarNextThreeDays' : 'calendarNextWeek')" :aria-label="t(compactCalendar ? 'calendarNextThreeDays' : 'calendarNextWeek')" @click="stepCalendarPeriod(1)"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="m10 6 6 6-6 6" /></svg></button>
            </div>
            <div class="week-calendar-mode-btns">
              <button type="button" class="calendar-icon-btn" :class="{ active: timelineViewMode === 'grid' }" :aria-pressed="timelineViewMode === 'grid'" :title="t(compactCalendar ? 'calendarThreeDayGrid' : 'calendarViewGrid')" :aria-label="t(compactCalendar ? 'calendarThreeDayGrid' : 'calendarViewGrid')" @click="timelineViewMode = 'grid'"><svg viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="5" width="18" height="16" rx="2"/><path d="M7 3v4m10-4v4M3 11h18m-12 0v10m6-10v10"/></svg></button>
              <button type="button" class="calendar-icon-btn" :class="{ active: timelineViewMode === 'list' }" :aria-pressed="timelineViewMode === 'list'" :title="t('calendarViewList')" :aria-label="t('calendarViewList')" @click="timelineViewMode = 'list'"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M9 6h12M9 12h12M9 18h12M3 6h1m-1 6h1m-1 6h1"/></svg></button>
            </div>
          </div>

          <p v-if="calendarError" role="alert">{{ calendarError }}</p>
          <p v-if="calendarSaving" class="calendar-saving-status" role="status">{{ t('calendarSaving') }}</p>
          <!-- Synchronized 3-Pane Calendar Grid (Date Header + All-Day Row + 24h Grid track finger 1:1) -->
          <div
            v-if="timelineViewMode === 'grid'"
            class="week-calendar-grid-wrapper"
            :style="{ '--calendar-days': dayCount }"
            @touchstart.passive="onCalendarTouchStart"
            @touchmove="onCalendarTouchMove"
            @touchend.passive="onCalendarTouchEnd"
            @touchcancel.passive="onCalendarTouchCancel"
          >
            <div class="week-grid-header">
              <div class="time-col-corner"></div>
              <div class="calendar-pane-viewport">
                <div class="calendar-pane-track" :style="calendarSwipeTrackStyle">
                  <div
                    v-for="pane in calendarPanes"
                    :key="`hdr-${pane.key}`"
                    class="calendar-pane week-grid-header-days"
                    :aria-hidden="pane.rel !== 0 ? 'true' : undefined"
                  >
                    <div
                      v-for="day in pane.days"
                      :key="day.dateStr"
                      class="day-col-header"
                      :class="{ today: day.isToday }"
                    >
                      <span class="day-name">{{ t(day.labelKey) }}</span>
                      <span class="day-num">{{ day.dateNum }}</span>
                    </div>
                  </div>
                </div>
              </div>
            </div>

            <div class="todo-all-day-row">
              <span class="todo-all-day-label">{{ t('todoAllDay') }}</span>
              <div class="calendar-pane-viewport">
                <div class="calendar-pane-track" :style="calendarSwipeTrackStyle">
                  <div
                    v-for="pane in calendarPanes"
                    :key="`all-${pane.key}`"
                    class="calendar-pane todo-all-day-days"
                    :class="{ 'is-idle-neighbor': pane.rel !== 0 && !isCalendarSwiping }"
                    :aria-hidden="pane.rel !== 0 ? 'true' : undefined"
                  >
                    <div v-for="day in pane.days" :key="day.dateStr" class="todo-all-day-cell">
                      <button
                        v-for="ev in allDayItems(day)"
                        :key="ev.key"
                        type="button"
                        class="todo-calendar-marker"
                        :class="{ done: isCompleted(ev) }"
                        :tabindex="pane.rel === 0 ? 0 : -1"
                        @pointerdown.stop="pane.rel === 0 && startGesture($event, ev)"
                        @click="pane.rel === 0 && eventClick(ev)"
                        :title="eventDescription(ev)"
                        :aria-label="eventDescription(ev)"
                      >
                        <strong>{{ ev.title }}</strong>
                      </button>
                    </div>
                  </div>
                </div>
              </div>
            </div>
            <div class="week-grid-body" ref="gridBodyRef">
              <div class="time-axis-col">
                <div v-for="h in visibleHours" :key="h" class="time-axis-cell">
                  <span :aria-label="`${formatHour(h)}–${h === 23 ? '24:00' : formatHour(h + 1)}`">{{ h }}</span>
                </div>
              </div>

              <div class="calendar-pane-viewport" ref="calendarViewportRef">
                <div class="calendar-pane-track" :style="calendarSwipeTrackStyle">
                  <div
                    v-for="pane in calendarPanes"
                    :key="`grid-${pane.key}`"
                    class="calendar-pane days-columns-grid"
                    :data-pane="pane.role"
                    :aria-hidden="pane.rel !== 0 ? 'true' : undefined"
                  >
                    <div
                      v-for="day in pane.days"
                      :key="day.dateStr"
                      class="day-column"
                      :data-date="day.dateStr"
                      :class="{ today: day.isToday }"
                    >
                      <div
                        v-if="day.isToday"
                        class="current-time-line"
                        :style="{ top: `${currentTimeTopPercent}%` }"
                      >
                        <span class="current-time-dot"></span>
                      </div>
                      <div
                        v-for="h in visibleHours"
                        :key="h"
                        class="hour-slot-cell"
                        :title="pane.rel === 0 ? t('calendarSlotAddTitle') : undefined"
                        @click="pane.rel === 0 && handleSlotClick(day, h)"
                      >
                      </div>
                      <div
                        v-for="ev in timedItems(day)"
                        :key="ev.key"
                        class="calendar-event-block timed-event"
                        :class="{ done: isCompleted(ev), cancelled: ev.status === 'cancelled', dragging: pane.rel === 0 && gesture?.patch?.id === ev.id }"
                        :style="blockStyle(ev)"
                        role="button"
                        :tabindex="pane.rel === 0 ? 0 : -1"
                        :title="eventDescription(ev)"
                        :aria-label="eventDescription(ev)"
                        @pointerdown.stop="pane.rel === 0 && startGesture($event, ev)"
                        @click.stop="pane.rel === 0 && eventClick(ev)"
                        @keydown.enter.stop="pane.rel === 0 && eventClick(ev)"
                        @keydown.space.prevent.stop="pane.rel === 0 && eventClick(ev)"
                      >
                        <strong class="calendar-event-title">{{ ev.title }}</strong>
                        <span
                          v-if="pane.rel === 0 && (ev.boundary === 'event' || ev.boundary === 'range') && !ev.clipStart"
                          class="calendar-resize-handle resize-start"
                          role="button"
                          tabindex="0"
                          :aria-label="t('calendarResizeStart')"
                          :title="t('calendarResizeStart')"
                          @pointerdown.stop="startGesture($event, ev, 'start')"
                          @click.stop="pane.rel === 0 && eventClick(ev)"
                          @keydown.enter.stop="openEditor(ev)"
                        ></span>
                        <span
                          v-if="pane.rel === 0 && (ev.boundary === 'event' || ev.boundary === 'range') && !ev.clipEnd"
                          class="calendar-resize-handle resize-end"
                          role="button"
                          tabindex="0"
                          :aria-label="t('calendarResizeEnd')"
                          :title="t('calendarResizeEnd')"
                          @pointerdown.stop="startGesture($event, ev, 'end')"
                          @click.stop="pane.rel === 0 && eventClick(ev)"
                          @keydown.enter.stop="openEditor(ev)"
                        ></span>
                      </div>
                    </div>
                  </div>
                </div>
              </div>
            </div>
          </div>

          <!-- Scheduled Events Summary List (Rendered inside .week-calendar-card for zero layout shift) -->
          <div v-else class="week-calendar-list-wrapper">
            <div v-if="!timelineItems.length" class="view-empty-card">
              <p>{{ t('scheduleEmptyHint') }}</p>
            </div>
            <div v-else class="schedule-items-list">
              <article
                v-for="item in timelineItems"
                :key="item.id"
                class="schedule-item-card hub-card"
                :class="{ done: isCompleted(item), cancelled: item.status === 'cancelled' }"
              >
                <div class="schedule-item-main">
                  <button
                    type="button"
                    class="schedule-check-btn"
                    :class="{ checked: isCompleted(item) }"
                    :aria-label="isCompleted(item) ? t('scheduleReopenBtn') : t('scheduleMarkDoneBtn')"
                    @click="toggleCompleted(item)"
                  >
                    <svg v-if="isCompleted(item)" class="check-svg" viewBox="0 0 24 24" aria-hidden="true">
                      <path d="M20 6 9 17l-5-5" />
                    </svg>
                  </button>
                  <div class="schedule-item-text">
                    <div class="schedule-item-title-row">
                      <button type="button" class="schedule-detail-link" @click="openEditor(item)">{{ item.title }}</button>
                      <span v-if="item.project_id" class="project-bound-badge">
                        {{ getProjectName(item.project_id) }}
                      </span>
                      <span class="schedule-kind-badge">
                        {{ t(item.kind === 'todo' ? 'scheduleKindTodo' : 'scheduleKindEvent') }}
                      </span>
                      <span class="schedule-status-badge" :class="item.status">
                        {{
                          t(
                            isCompleted(item)
                              ? 'scheduleStatusCompleted'
                              : item.status === 'cancelled'
                                ? 'scheduleStatusCancelled'
                                : 'scheduleStatusScheduled',
                          )
                        }}
                      </span>
                    </div>
                    <p v-if="item.notes" class="schedule-item-notes">{{ item.notes }}</p>
                    <span v-if="dateValue(item, 'start') || dateValue(item, 'due')" class="schedule-item-due">
                      <svg class="inline-svg-xs" viewBox="0 0 24 24" aria-hidden="true">
                        <circle cx="12" cy="12" r="9" />
                        <path d="M12 7v5l3 2" />
                      </svg>
                      {{ dateValue(item, 'start') }} {{ dateValue(item, 'due') ? t('todoDueLabel') + ': ' + dateValue(item, 'due') : '' }}
                    </span>
                  </div>
                </div>
                <div class="schedule-item-actions">
                  <button
                    v-if="item.project_id"
                    type="button"
                    class="mini-ghost-btn"
                    @click="emit('open-project-todo', item)"
                  >
                    {{ t('todoOpenInProjectBtn') }}
                  </button>
                  <button type="button" class="mini-ghost-btn" @click="toggleCompleted(item)">
                    {{ isCompleted(item) ? t('scheduleReopenBtn') : t('scheduleMarkDoneBtn') }}
                  </button>
                  <button
                    v-if="item.status !== 'cancelled'"
                    type="button"
                    class="mini-ghost-btn"
                    @click="cancelItem(item)"
                  >
                    {{ t('scheduleCancelBtn') }}
                  </button>
                </div>
              </article>
            </div>
          </div>
        </section>
      </template>

      <!-- SUBTAB 2: HIGH-READABILITY PRIORITY TODO LIST -->
      <template v-else-if="activeSubtab === 'todo'">
        <div class="todo-toolbar-compact">
          <div class="todo-search-wrap">
            <input
              v-model="todoSearchQuery"
              type="search"
              class="todo-search-input"
              :placeholder="t('todoSearchPlaceholder')"
              :aria-label="t('todoSearchPlaceholder')"
            />
            <button
              v-if="todoSearchQuery"
              type="button"
              class="todo-search-clear"
              :aria-label="t('close')"
              @click="todoSearchQuery = ''"
            >
              ×
            </button>
          </div>
          <div v-if="activeExternalSources.length > 0" class="todo-source-pills" role="tablist">
            <button
              type="button"
              class="node-status-chip"
              :class="{ active: todoSourceFilter === '__all__' }"
              @click="todoSourceFilter = '__all__'"
            >
              {{ t('todoFilterAll') }} ({{ activeTodoItems.length }})
            </button>
            <button
              type="button"
              class="node-status-chip"
              :class="{ active: todoSourceFilter === '__personal__' }"
              @click="todoSourceFilter = '__personal__'"
            >
              {{ t('todoSourceDaily') }} ({{ activePersonalTodoCount }})
            </button>
            <button
              v-for="src in activeExternalSources"
              :key="src.key"
              type="button"
              class="node-status-chip"
              :class="{ active: todoSourceFilter === src.key }"
              @click="todoSourceFilter = src.key"
            >
              {{ src.label }} ({{ src.count }})
            </button>
          </div>
        </div>

        <div v-if="(activeProjectsWithTodos.length + (unassignedTodoCount > 0 ? 1 : 0)) > 1" class="todo-project-filter-bar">
          <button
            type="button"
            class="node-status-chip"
            :class="{ active: selectedProjectFilter === '__all__' }"
            @click="selectedProjectFilter = '__all__'"
          >
            {{ t('todoFilterAll') }} ({{ activeTodoItems.length }})
          </button>
          <button
            v-if="unassignedTodoCount > 0"
            type="button"
            class="node-status-chip"
            :class="{ active: selectedProjectFilter === '__unassigned__' }"
            @click="selectedProjectFilter = '__unassigned__'"
          >
            {{ t('todoFilterPersonal') }} ({{ unassignedTodoCount }})
          </button>
          <button
            v-for="proj in activeProjectsWithTodos"
            :key="proj.id"
            type="button"
            class="node-status-chip"
            :class="{ active: selectedProjectFilter === proj.id }"
            @click="selectedProjectFilter = proj.id"
          >
            {{ proj.title }} ({{ proj.count }})
          </button>
        </div>

        <div v-if="!filteredTodoItems.length" class="view-empty-card hub-card">
          <p>{{ t('scheduleEmptyTodo') }}</p>
        </div>

        <template v-for="section in todoDisplaySections" :key="section.key">
          <section
            v-if="section.count && !section.collapsed"
            class="todo-bucket-section"
            :class="`is-${section.key}`"
          >
            <header class="todo-bucket-header">
              <h4 class="todo-bucket-title">{{ t(todoSectionTitle(section.key)) }}</h4>
              <span class="subtab-count">{{ section.count }}</span>
            </header>
            <div class="todo-group-list">
              <article
                v-for="item in section.groups[0]?.items || []"
                :key="item.id"
                class="todo-compact-row"
                :class="{ done: isCompleted(item), cancelled: isCancelled(item) }"
              >
                <button
                  type="button"
                  class="schedule-check-btn"
                  :class="{ checked: isCompleted(item) }"
                  :aria-label="isCompleted(item) ? t('scheduleReopenBtn') : t('scheduleMarkDoneBtn')"
                  @click="toggleCompleted(item)"
                >
                  <svg v-if="isCompleted(item)" class="check-svg" viewBox="0 0 24 24" aria-hidden="true">
                    <path d="M20 6 9 17l-5-5" />
                  </svg>
                </button>
                <div class="todo-row-body">
                  <div class="todo-row-head">
                    <button type="button" class="todo-row-title" @click="openEditor(item)">{{ item.title }}</button>
                    <span v-if="isTodoHighPriority(item)" class="todo-priority-pill">P1</span>
                    <span v-if="isTodoInProgress(item)" class="todo-progress-pill">{{ t('todoStatusInProgress') }}</span>
                  </div>
                  <div
                    v-if="todoRelativeLabel(item) || item.project_id || item.source_label || todoMetaLine(item) || item.notes"
                    class="todo-row-meta"
                  >
                    <span
                      v-if="todoRelativeLabel(item)"
                      class="todo-meta-date"
                      :class="`is-${todoRelativeInfo(item).bucket}`"
                    >
                      {{ todoRelativeLabel(item) }}
                    </span>
                    <span v-if="item.source_label || item.project_id" class="todo-meta-chip">
                      {{ item.source_label || getProjectName(item.project_id) }}
                    </span>
                    <span v-if="todoMetaLine(item)" class="todo-meta-context">{{ todoMetaLine(item) }}</span>
                    <span v-if="item.notes" class="todo-meta-note">{{ item.notes }}</span>
                  </div>
                </div>
                <div class="todo-row-trailing">
                  <button
                    v-if="saveItem && !hasTodoAnchor(item)"
                    type="button"
                    class="todo-pin-btn"
                    @click="pinTodoToday(item)"
                  >
                    {{ t('todoPinTodayBtn') }}
                  </button>
                  <a
                    v-if="safeExternalUrl(item.external_url)"
                    :href="safeExternalUrl(item.external_url)"
                    target="_blank"
                    rel="noopener noreferrer"
                    class="todo-link-btn"
                  >
                    {{ t('todoOpenExternalBtn') }}
                  </a>
                  <button
                    v-else-if="item.project_id"
                    type="button"
                    class="todo-link-btn"
                    @click="emit('open-project-todo', item)"
                  >
                    {{ t('todoOpenInProjectBtn') }}
                  </button>
                </div>
              </article>
            </div>
          </section>

          <details
            v-else-if="section.count && section.collapsed"
            class="todo-section todo-collapsible-bucket"
            :class="{ 'todo-completed-archive': section.archived }"
          >
            <summary>
              {{ t(todoSectionTitle(section.key)) }}
              <span class="subtab-count">{{ section.count }}</span>
            </summary>

            <div v-if="!section.archived" class="todo-group-list">
              <article
                v-for="item in section.groups[0]?.items || []"
                :key="item.id"
                class="todo-compact-row"
              >
                <button
                  type="button"
                  class="schedule-check-btn"
                  :class="{ checked: isCompleted(item) }"
                  :aria-label="t('scheduleMarkDoneBtn')"
                  @click="toggleCompleted(item)"
                ></button>
                <div class="todo-row-body">
                  <div class="todo-row-head">
                    <button type="button" class="todo-row-title" @click="openEditor(item)">{{ item.title }}</button>
                  </div>
                  <div
                    v-if="item.project_id || item.source_label || todoMetaLine(item) || item.notes"
                    class="todo-row-meta"
                  >
                    <span v-if="item.source_label || item.project_id" class="todo-meta-chip">
                      {{ item.source_label || getProjectName(item.project_id) }}
                    </span>
                    <span v-if="todoMetaLine(item)" class="todo-meta-context">{{ todoMetaLine(item) }}</span>
                    <span v-if="item.notes" class="todo-meta-note">{{ item.notes }}</span>
                  </div>
                </div>
                <div class="todo-row-trailing">
                  <button
                    v-if="saveItem"
                    type="button"
                    class="todo-pin-btn"
                    @click="pinTodoToday(item)"
                  >
                    {{ t('todoPinTodayBtn') }}
                  </button>
                  <a
                    v-if="safeExternalUrl(item.external_url)"
                    :href="safeExternalUrl(item.external_url)"
                    target="_blank"
                    rel="noopener noreferrer"
                    class="todo-link-btn"
                  >
                    {{ t('todoOpenExternalBtn') }}
                  </a>
                </div>
              </article>
            </div>

            <details
              v-else
              v-for="group in section.groups"
              :key="group.key"
              class="todo-year-group"
            >
              <summary>
                {{
                  group.key === 'cancelled'
                    ? t('todoGroupCancelled')
                    : group.key === 'unknown'
                      ? t('todoUnknownYear')
                      : group.key
                }}
                <span class="subtab-count">{{ group.items.length }}</span>
              </summary>
              <div class="todo-group-list">
                <article
                  v-for="item in group.items"
                  :key="item.id"
                  class="todo-compact-row"
                  :class="{ done: isCompleted(item), cancelled: isCancelled(item) }"
                >
                  <button
                    type="button"
                    class="schedule-check-btn"
                    :class="{ checked: isCompleted(item) }"
                    :aria-label="isCompleted(item) ? t('scheduleReopenBtn') : t('scheduleMarkDoneBtn')"
                    @click="toggleCompleted(item)"
                  >
                    <svg v-if="isCompleted(item)" class="check-svg" viewBox="0 0 24 24" aria-hidden="true">
                      <path d="M20 6 9 17l-5-5" />
                    </svg>
                  </button>
                  <div class="todo-row-body">
                    <div class="todo-row-head">
                      <button type="button" class="todo-row-title" @click="openEditor(item)">{{ item.title }}</button>
                    </div>
                    <div
                      v-if="todoRelativeLabel(item) || item.project_id || item.notes"
                      class="todo-row-meta"
                    >
                      <span v-if="todoRelativeLabel(item)" class="todo-meta-context">{{ todoRelativeLabel(item) }}</span>
                      <span v-if="item.project_id" class="todo-meta-chip">{{ getProjectName(item.project_id) }}</span>
                      <span v-if="item.notes" class="todo-meta-note">{{ item.notes }}</span>
                    </div>
                  </div>
                </article>
              </div>
            </details>
          </details>
        </template>
      </template>

      <!-- SUBTAB 3: CRON & DAILY ROUTINES -->
      <template v-else>
        <section class="hub-card cron-card">
          <div class="hub-card-header">
            <div class="hub-card-title-group">
              <h3>{{ t('dailyRoutineCardTitle') }}</h3>
              <span class="hub-count-pill">@daily_startup</span>
            </div>
          </div>
          <p class="view-card-desc">{{ t('scheduleCronHint') }}</p>
          <div class="routine-tag-box">
            <code>@daily_startup</code>
            <span>{{ t('dailyRoutineTagHint') }}</span>
          </div>
        </section>
      </template>
    </div>
    <button
      v-if="activeSubtab !== 'cron'"
      type="button"
      class="mobile-view-fab"
      :aria-label="t('scheduleToggleNewBtn')"
      :title="t('scheduleToggleNewBtn')"
      @click="mobileEditorMoreOpen = false; openEditor()"
    >
      <svg viewBox="0 0 24 24" width="22" height="22" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" aria-hidden="true">
        <path d="M12 5v14M5 12h14" />
      </svg>
    </button>
  </section>
</template>

<style scoped>
.schedule-editor-footer-actions { display: flex; flex-wrap: wrap; gap: 0.4rem; margin-top: 0.35rem; }
.todo-bucket-section { display: grid; gap: 0.35rem; margin-bottom: 0.75rem; }
.todo-bucket-header { display: flex; align-items: center; gap: 0.45rem; padding: 0 0.15rem; }
.todo-bucket-title { margin: 0; font-size: var(--text-xs); font-weight: 600; color: var(--text-secondary); letter-spacing: 0.02em; }
.todo-bucket-section.is-overdue .todo-bucket-title { color: var(--error-text); }
.todo-bucket-section.is-today .todo-bucket-title { color: var(--accent-primary); }
.todo-group-list { background: var(--bg-primary); border: 1px solid var(--line); border-radius: var(--radius-card); overflow: hidden; }
.todo-compact-row { display: flex; align-items: flex-start; gap: 0.6rem; padding: 0.58rem 0.75rem; border-bottom: 1px solid var(--line); transition: background 0.14s ease; }
.todo-compact-row:last-child { border-bottom: 0; }
.todo-compact-row:hover { background: var(--bg-secondary); }
.todo-compact-row.done, .todo-compact-row.cancelled { opacity: 0.65; }
.todo-compact-row.done .todo-row-title { text-decoration: line-through; }
.todo-row-body { flex: 1; min-width: 0; display: grid; gap: 0.2rem; }
.todo-row-head { display: flex; align-items: baseline; gap: 0.4rem; flex-wrap: wrap; }
.todo-row-title { background: transparent; border: 0; padding: 0; margin: 0; text-align: left; font: inherit; font-size: var(--text-sm); font-weight: 500; color: var(--text-primary); cursor: pointer; overflow-wrap: anywhere; }
.todo-row-title:hover { color: var(--accent-primary); }
.todo-priority-pill { font-size: var(--text-2xs); font-weight: 600; padding: 0.04rem 0.36rem; border-radius: var(--radius-pill); background: var(--error-soft); color: var(--error-text); }
.todo-progress-pill { font-size: var(--text-2xs); font-weight: 600; padding: 0.04rem 0.36rem; border-radius: var(--radius-pill); background: var(--accent-soft); color: var(--accent-primary); }
.todo-row-meta { display: flex; align-items: center; gap: 0.4rem; flex-wrap: wrap; font-size: var(--text-xs); color: var(--text-secondary); min-width: 0; }
.todo-meta-date { font-weight: 500; }
.todo-meta-date.is-overdue { color: var(--error-text); }
.todo-meta-date.is-today { color: var(--accent-primary); }
.todo-meta-chip { font-size: var(--text-2xs); padding: 0.04rem 0.38rem; border-radius: var(--radius-pill); border: 1px solid var(--line); color: var(--text-secondary); background: var(--bg-secondary); }
.todo-meta-context { color: var(--text-secondary); }
.todo-meta-note { color: var(--text-tertiary); overflow: hidden; display: -webkit-box; -webkit-line-clamp: 1; -webkit-box-orient: vertical; min-width: 0; flex: 1 1 8rem; }
.todo-row-trailing { display: flex; align-items: center; gap: 0.35rem; flex-shrink: 0; }
.todo-pin-btn, .todo-link-btn { display: inline-flex; align-items: center; text-decoration: none; background: transparent; border: 1px solid var(--line); border-radius: var(--radius-btn); padding: 0.16rem 0.45rem; font-size: var(--text-2xs); color: var(--text-secondary); cursor: pointer; }
.todo-pin-btn:hover, .todo-link-btn:hover { color: var(--accent-primary); border-color: var(--accent-primary); background: var(--accent-soft); }
.todo-collapsible-bucket { margin-top: 0.6rem; }
.todo-collapsible-bucket > summary { cursor: pointer; padding: 0.5rem 0.15rem; color: var(--text-secondary); font-size: var(--text-xs); font-weight: 600; }
.todo-collapsible-bucket > .todo-group-list { margin-top: 0.3rem; }
.todo-completed-archive { margin-top: var(--space-4, 16px); }
.todo-completed-archive summary { cursor: pointer; padding: 10px 0; color: var(--text-secondary); font-weight: 600; }
.todo-completed-archive > .todo-year-group { margin-inline-start: 16px; }
.todo-completed-archive summary:focus-visible { outline: 2px solid var(--accent-primary); outline-offset: 2px; }

.todo-all-day-row {display:flex;align-items:flex-start;border-bottom:1px solid var(--line);flex-shrink:0;max-height:min(10rem,28dvh);overflow-y:auto;scrollbar-gutter:stable;}
.todo-all-day-row > .todo-all-day-label {width:2.4rem;flex-shrink:0;align-self:stretch;font-size:.7rem;color:var(--text-secondary);padding:4px;border-right:1px solid var(--line);box-sizing:border-box;}
.todo-all-day-row .calendar-pane-track {align-items:flex-start;}
.todo-all-day-days {display:grid;grid-template-columns:repeat(var(--calendar-days),minmax(0,1fr));}
.todo-all-day-days.is-idle-neighbor {height:0;overflow:hidden;pointer-events:none;}
.todo-all-day-cell {min-width:0;padding:3px;border-right:1px solid var(--line);}
.calendar-pane-viewport {flex:1;min-width:0;overflow-x:clip;overflow-y:visible;position:relative;}
.calendar-pane-track {display:flex;width:300%;will-change:transform;}
.calendar-pane {flex:0 0 calc(100% / 3);width:calc(100% / 3);min-width:0;box-sizing:border-box;}
.todo-calendar-marker {display:block;width:100%;text-align:left;overflow-wrap:anywhere;font-size:.75rem;padding:4px;margin-bottom:3px;background:var(--bg-secondary);color:var(--text-primary);border:1px solid var(--accent-primary);border-radius:var(--radius-btn);}
.todo-calendar-marker small,.schedule-time-context {color:var(--text-secondary);}
.todo-calendar-marker.done {opacity:.6;}
.week-calendar-card {position:relative;}
.calendar-saving-status {position:absolute;top:0;left:50%;transform:translateX(-50%);z-index:10;background:var(--bg-primary);color:var(--text-secondary);padding:3px 8px;border-radius:var(--radius-sm);font-size:.75rem;}
/* Time is encoded by position; titles are always the primary content. */
.timed-event {position:absolute;z-index:6;min-height:2rem;padding:7px 5px;cursor:pointer;touch-action:none;user-select:none;box-sizing:border-box;background:var(--bg-secondary);border-color:var(--accent-primary);border-radius:4px;}
.timed-event .calendar-event-title {white-space:normal;overflow-wrap:anywhere;font-size:.8rem;line-height:1.25;font-weight:600;display:-webkit-box;-webkit-line-clamp:3;-webkit-box-orient:vertical;}
.timed-event.dragging {z-index:8;opacity:.8;cursor:grabbing;touch-action:none;}
.calendar-resize-handle {position:absolute;left:0;right:0;height:8px;cursor:ns-resize;touch-action:none;}
.resize-start {top:0;}.resize-end {bottom:0;}
.calendar-resize-handle:hover,.calendar-resize-handle:focus-visible {background:var(--accent-soft);outline:1px solid var(--accent-primary);}
.todo-calendar-marker {touch-action:none;cursor:pointer;border-radius:4px;}
@media (pointer: coarse), (max-width: 768px) {
  .timed-event, .todo-calendar-marker, .calendar-resize-handle { touch-action: pan-y; }
}
.todo-calendar-marker strong {font-weight:600;display:-webkit-box;-webkit-line-clamp:3;-webkit-box-orient:vertical;overflow:hidden;}
/* Identical axes, track sizing and scrollbar reservations across all three bands. */
.week-grid-header,.week-grid-body,.todo-all-day-row {overflow-y:auto;overflow-x:hidden;scrollbar-gutter:stable;scrollbar-width:thin;box-sizing:border-box;}
.week-grid-header::-webkit-scrollbar,.week-grid-body::-webkit-scrollbar,.todo-all-day-row::-webkit-scrollbar {display:block;width:6px;}
.week-grid-header::-webkit-scrollbar-thumb,.week-grid-body::-webkit-scrollbar-thumb,.todo-all-day-row::-webkit-scrollbar-thumb {background:var(--text-tertiary);border-radius:3px;}
.week-grid-header-days,.days-columns-grid {grid-template-columns:repeat(var(--calendar-days),minmax(0,1fr));}
.time-col-corner,.time-axis-col {width:2.4rem;box-sizing:border-box;}
.todo-all-day-cell:last-child {border-right:0;}
</style>
