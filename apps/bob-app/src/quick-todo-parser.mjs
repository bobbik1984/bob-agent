// Pure natural-language quick-todo parser for WP-UX1.
// Zero side effects; adheres strictly to the civil-day vs timed todo contract in todo-calendar.mjs.

const PREFIX_RE = /^(?:\/todo(?:\s+|[:：]\s*)|todo\s*[:：]\s*|(?:记一下|记待办|待办)\s*(?:[:：]|\s)\s*)/i;

function pad2(n) {
  return String(n).padStart(2, '0');
}

export function formatCivilDate(date) {
  return `${date.getFullYear()}-${pad2(date.getMonth() + 1)}-${pad2(date.getDate())}`;
}

export function detectQuickTodoPrefix(rawText) {
  const trimmed = String(rawText || '').trim();
  if (!trimmed) return false;
  const m = PREFIX_RE.exec(trimmed);
  if (!m) return false;
  return trimmed.slice(m[0].length).trim().length > 0;
}

const WEEKDAY_MAP = {
  一: 1,
  二: 2,
  三: 3,
  四: 4,
  五: 5,
  六: 6,
  日: 0,
  天: 0,
};

function resolveWeekday(baseDate, prefix, dayChar) {
  const targetDow = WEEKDAY_MAP[dayChar];
  if (targetDow === undefined) return null;
  const curDow = baseDate.getDay();
  const baseMonOffset = curDow === 0 ? -6 : 1 - curDow;
  const targetMonOffset = targetDow === 0 ? 6 : targetDow - 1;
  const thisWeekMonday = new Date(
    baseDate.getFullYear(),
    baseDate.getMonth(),
    baseDate.getDate() + baseMonOffset,
  );
  if (prefix === '下周' || prefix === '下星期') {
    return new Date(
      thisWeekMonday.getFullYear(),
      thisWeekMonday.getMonth(),
      thisWeekMonday.getDate() + 7 + targetMonOffset,
    );
  }
  if (prefix === '本周' || prefix === '这周') {
    return new Date(
      thisWeekMonday.getFullYear(),
      thisWeekMonday.getMonth(),
      thisWeekMonday.getDate() + targetMonOffset,
    );
  }
  const delta = (targetDow - curDow + 7) % 7;
  return new Date(baseDate.getFullYear(), baseDate.getMonth(), baseDate.getDate() + delta);
}

function validCalendarDate(year, month, day) {
  if (month < 1 || month > 12 || day < 1 || day > 31) return null;
  const d = new Date(year, month - 1, day);
  if (d.getFullYear() !== year || d.getMonth() !== month - 1 || d.getDate() !== day) return null;
  return d;
}

function removeSpan(str, index, len) {
  return `${str.slice(0, index)} ${str.slice(index + len)}`;
}

function escapeRegExp(s) {
  return s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

export function parseNaturalTodo(rawText, { now = new Date(), projects = [] } = {}) {
  const trimmed = String(rawText || '').trim();
  if (!trimmed) return null;

  const prefixMatch = PREFIX_RE.exec(trimmed);
  const strippedRaw = (prefixMatch ? trimmed.slice(prefixMatch[0].length) : trimmed).trim();
  if (!strippedRaw) return null;

  let working = strippedRaw;
  const today = new Date(now.getFullYear(), now.getMonth(), now.getDate());
  let parsedDate = null;

  // 1. Date extraction (explicit ISO -> explicit M月D日 -> relative -> weekday)
  const isoMatch = /(?:^|[\s,，])(\d{4})[-/](\d{1,2})[-/](\d{1,2})(?=$|[\s,，])/.exec(working);
  if (isoMatch) {
    const candidate = validCalendarDate(Number(isoMatch[1]), Number(isoMatch[2]), Number(isoMatch[3]));
    if (candidate) {
      parsedDate = candidate;
      working = removeSpan(working, isoMatch.index, isoMatch[0].length);
    }
  }

  if (!parsedDate) {
    const mdMatch = /(\d{1,2})月(\d{1,2})[日号]/.exec(working);
    if (mdMatch) {
      const m = Number(mdMatch[1]);
      const d = Number(mdMatch[2]);
      let candidate = validCalendarDate(today.getFullYear(), m, d);
      if (candidate && candidate.getTime() < today.getTime()) {
        candidate = validCalendarDate(today.getFullYear() + 1, m, d) || candidate;
      }
      if (candidate) {
        parsedDate = candidate;
        working = removeSpan(working, mdMatch.index, mdMatch[0].length);
      }
    }
  }

  if (!parsedDate) {
    const relCnMatch = /(大后天|后天|明天|明日|今天|今日)/.exec(working);
    if (relCnMatch) {
      const offsets = { 今天: 0, 今日: 0, 明天: 1, 明日: 1, 后天: 2, 大后天: 3 };
      const add = offsets[relCnMatch[1]] ?? 0;
      parsedDate = new Date(today.getFullYear(), today.getMonth(), today.getDate() + add);
      working = removeSpan(working, relCnMatch.index, relCnMatch[0].length);
    }
  }

  if (!parsedDate) {
    const relEnMatch = /\b(today|tomorrow)\b/i.exec(working);
    if (relEnMatch) {
      const add = relEnMatch[1].toLowerCase() === 'tomorrow' ? 1 : 0;
      parsedDate = new Date(today.getFullYear(), today.getMonth(), today.getDate() + add);
      working = removeSpan(working, relEnMatch.index, relEnMatch[0].length);
    }
  }

  if (!parsedDate) {
    const wkMatch = /(下星期|下周|这周|本周|星期|周)([一二三四五六日天])/.exec(working);
    if (wkMatch) {
      const candidate = resolveWeekday(today, wkMatch[1], wkMatch[2]);
      if (candidate) {
        parsedDate = candidate;
        working = removeSpan(working, wkMatch.index, wkMatch[0].length);
      }
    }
  }

  // 2. Time extraction (Chinese 点/半/分 or HH:MM)
  let parsedTime = null;
  const cnTimeMatch = /(上午|早上|早|中午|下午|晚上|晚)?\s*(\d{1,2})\s*点(?:\s*(半)|(\d{1,2})\s*分?)?/.exec(working);
  if (cnTimeMatch) {
    const period = cnTimeMatch[1] || '';
    let hour = Number(cnTimeMatch[2]);
    const minute = cnTimeMatch[3] ? 30 : cnTimeMatch[4] ? Number(cnTimeMatch[4]) : 0;
    if ((period === '下午' || period === '晚上' || period === '晚') && hour >= 1 && hour <= 11) {
      hour += 12;
    } else if (period === '中午' && hour >= 1 && hour <= 5) {
      hour += 12;
    }
    if (hour >= 0 && hour <= 23 && minute >= 0 && minute <= 59) {
      parsedTime = { hour, minute };
      working = removeSpan(working, cnTimeMatch.index, cnTimeMatch[0].length);
    }
  }

  if (!parsedTime) {
    const colonTimeMatch = /(^|[\s,，\u4e00-\u9fff])(上午|早上|中午|下午|晚上)?\s*(\d{1,2}):(\d{2})(?=$|[^0-9:.])/.exec(working);
    if (colonTimeMatch) {
      const lead = colonTimeMatch[1] || '';
      const period = colonTimeMatch[2] || '';
      let hour = Number(colonTimeMatch[3]);
      const minute = Number(colonTimeMatch[4]);
      if ((period === '下午' || period === '晚上') && hour >= 1 && hour <= 11) {
        hour += 12;
      } else if (period === '中午' && hour >= 1 && hour <= 5) {
        hour += 12;
      }
      if (hour >= 0 && hour <= 23 && minute >= 0 && minute <= 59) {
        parsedTime = { hour, minute };
        working = removeSpan(
          working,
          colonTimeMatch.index + lead.length,
          colonTimeMatch[0].length - lead.length,
        );
      }
    }
  }

  // 3. Unambiguous active project matching
  const activeProjects = (projects || []).filter(
    p =>
      p?.id &&
      p.title &&
      p.status !== 'archived' &&
      p.id !== 'proj-default' &&
      !String(p.id).startsWith('__bob_') &&
      !String(p.id).startsWith('assistant:'),
  );
  const workingLow = working.toLocaleLowerCase();
  const matchedProjects = [];
  for (const p of activeProjects) {
    const title = String(p.title).trim();
    if (!title) continue;
    const escaped = escapeRegExp(title);
    const isAsciiTitle = /^[\x20-\x7E]+$/.test(title);
    const matched = isAsciiTitle
      ? new RegExp(`(?<![A-Za-z0-9_])${escaped}(?![A-Za-z0-9_])`, 'i').test(working)
      : workingLow.includes(title.toLocaleLowerCase());
    if (matched) {
      matchedProjects.push({ id: p.id, title });
    }
  }
  let projectId = null;
  let projectTitle = null;
  if (matchedProjects.length === 1) {
    projectId = matchedProjects[0].id;
    projectTitle = matchedProjects[0].title;
    const hashTagRe = new RegExp(`#${escapeRegExp(projectTitle)}(?=\\s|$|[,，。；;])`, 'i');
    working = working.replace(hashTagRe, ' ');
  }

  // 4. Title cleanup
  let cleanTitle = working
    .replace(/\s+/g, ' ')
    .replace(/^[,，、:：\-\s]+|[,，、:：\-\s]+$/g, '')
    .trim();
  if (!cleanTitle) {
    cleanTitle = strippedRaw;
  }

  // 5. Civil-day vs timed todo schedule payload
  let endAt = null;
  let timing = {};
  let dateLabel = null;
  if (parsedTime) {
    const d = parsedDate || today;
    endAt = new Date(
      d.getFullYear(),
      d.getMonth(),
      d.getDate(),
      parsedTime.hour,
      parsedTime.minute,
      0,
      0,
    ).getTime();
    dateLabel = `${formatCivilDate(d)} ${pad2(parsedTime.hour)}:${pad2(parsedTime.minute)}`;
  } else if (parsedDate) {
    const civil = formatCivilDate(parsedDate);
    timing = { due_date: civil };
    dateLabel = civil;
  }

  return {
    title: cleanTitle,
    projectId,
    projectTitle,
    kind: 'todo',
    startAt: null,
    endAt,
    timing,
    dateLabel,
    rawText: trimmed,
  };
}

const IDEA_PREFIX_RE = /^(?:\/idea(?:\s+|[:：]\s*)|idea\s*[:：]\s*|(?:开发灵感|产品灵感|灵感|想法|随想)\s*(?:[:：]|\s)\s*)/i;
const URL_RE = /https?:\/\/[^\s<>()]+/i;
const QUESTION_LEAD_RE = /^(?:为什么|怎么|如何|什么是|帮我分析|帮我写|帮我查|帮我改|帮我看看|请帮我|对比一下|解释一下|请问|能不能|可以吗|有没有|是不是|how\s+|why\s+|what\s+|explain\s+|can you\s+|could you\s+|please\s+(?:explain|compare|check|debug))/i;
const REMINDER_CUE_RE = /(?:提醒我|别忘了|不要忘|千万别忘|记得要?|待会要|回头要|下班前要?|remind me to|don't forget to|remember to)/i;
const IDEA_CUE_RE = /(?:有个想法|突然想到|想到一个|一个灵感|开发灵感|产品灵感|以后可以|后面可以加|之后可以加|下次可以试试|可以给.{1,16}(?:加|做|升级))/i;
const LINK_ACTION_RE = /(?:待办|提醒|参考这个给|照这个|加上|实现|修复|做一下|研究并|todo|implement|build)/i;
const LINK_IDEA_RE = /(?:灵感|想法|参考|思路|架构|方案|idea|github\.com)/i;

function matchSingleProject(text, projects = []) {
  const activeProjects = (projects || []).filter(
    p =>
      p?.id &&
      p.title &&
      p.status !== 'archived' &&
      p.id !== 'proj-default' &&
      !String(p.id).startsWith('__bob_') &&
      !String(p.id).startsWith('assistant:'),
  );
  const low = String(text || '').toLocaleLowerCase();
  const matched = [];
  for (const p of activeProjects) {
    const title = String(p.title).trim();
    if (!title) continue;
    const escaped = escapeRegExp(title);
    const isAscii = /^[\x20-\x7E]+$/.test(title);
    const hit = isAscii
      ? new RegExp(`(?<![A-Za-z0-9_])${escaped}(?![A-Za-z0-9_])`, 'i').test(text)
      : low.includes(title.toLocaleLowerCase());
    if (hit) matched.push({ id: p.id, title });
  }
  return matched.length === 1 ? matched[0] : { id: null, title: null };
}

/**
 * Zero-friction universal drop classifier for the main composer.
 * Never hijacks normal questions, multi-paragraph essays, or explicit chat requests.
 */
export function classifyUniversalDrop(rawText, { now = new Date(), projects = [] } = {}) {
  const trimmed = String(rawText || '').trim();
  if (!trimmed) return { intent: 'chat', rawText: '' };

  // 1. Explicit todo prefix always wins
  if (detectQuickTodoPrefix(trimmed)) {
    const todo = parseNaturalTodo(trimmed, { now, projects });
    if (todo) return { intent: 'todo', confidence: 'explicit', todo, rawText: trimmed };
  }

  // 2. Explicit idea prefix always wins
  const ideaPrefix = IDEA_PREFIX_RE.exec(trimmed);
  if (ideaPrefix) {
    const body = trimmed.slice(ideaPrefix[0].length).trim();
    if (body) {
      const proj = matchSingleProject(body, projects);
      return {
        intent: 'idea',
        confidence: 'explicit',
        title: body.length > 64 ? `${body.slice(0, 64)}…` : body,
        body,
        projectId: proj.id,
        projectTitle: proj.title,
        rawText: trimmed,
      };
    }
  }

  // 3. Dropped URL (news, WeChat article, YouTube, GitHub, blog) with optional short note
  const urlMatch = URL_RE.exec(trimmed);
  if (urlMatch) {
    const url = urlMatch[0].replace(/[),.;，。！？）】》]+$/, '');
    const note = trimmed.replace(urlMatch[0], '').trim();
    const isQuestionAboutLink =
      note.length > 0 &&
      (/[?？]$/.test(note) || QUESTION_LEAD_RE.test(note) || note.length > 180);
    if (!isQuestionAboutLink) {
      const proj = matchSingleProject(`${note} ${url}`, projects);
      const suggestedKind = LINK_ACTION_RE.test(note)
        ? 'todo'
        : LINK_IDEA_RE.test(`${note} ${url}`)
          ? 'idea'
          : 'read_later';
      return {
        intent: 'link',
        confidence: 'high',
        url,
        note,
        suggestedKind,
        projectId: proj.id,
        projectTitle: proj.title,
        rawText: trimmed,
      };
    }
    return { intent: 'chat', rawText: trimmed };
  }

  // 4. Guardrail: never hijack normal questions, discussions, or long multi-line prompts
  if (
    /[?？]$/.test(trimmed) ||
    QUESTION_LEAD_RE.test(trimmed) ||
    trimmed.includes('\n') ||
    trimmed.length > 140
  ) {
    return { intent: 'chat', rawText: trimmed };
  }

  // 5. Prefix-free natural idea / inspiration
  if (IDEA_CUE_RE.test(trimmed)) {
    const cleaned = trimmed
      .replace(/^(?:我?有个想法|突然想到|想到一个|一个灵感|开发灵感|产品灵感)[,，:：\s]*/i, '')
      .trim() || trimmed;
    const proj = matchSingleProject(cleaned, projects);
    return {
      intent: 'idea',
      confidence: 'high',
      title: cleaned.length > 64 ? `${cleaned.slice(0, 64)}…` : cleaned,
      body: cleaned,
      projectId: proj.id,
      projectTitle: proj.title,
      rawText: trimmed,
    };
  }

  // 6. Prefix-free high-confidence todo / reminder (explicit reminder verb OR date/time + short action)
  const hasReminderCue = REMINDER_CUE_RE.test(trimmed);
  const candidateTodo = parseNaturalTodo(trimmed, { now, projects });
  const hasExplicitWhen = Boolean(candidateTodo?.dateLabel);
  if (candidateTodo && (hasReminderCue || (hasExplicitWhen && trimmed.length <= 64))) {
    const cleanedTitle = candidateTodo.title
      .replace(/^(?:请)?(?:提醒我|别忘了|不要忘|千万别忘|记得要?|remind me to|don't forget to|remember to)\s*/i, '')
      .trim() || candidateTodo.title;
    return {
      intent: 'todo',
      confidence: 'high',
      todo: { ...candidateTodo, title: cleanedTitle },
      rawText: trimmed,
    };
  }

  return { intent: 'chat', rawText: trimmed };
}
