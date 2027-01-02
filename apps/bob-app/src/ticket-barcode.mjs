// Pure-JS offline IATA Resolution 792 BCBP boarding-pass parser & general scanned-code classifier.
// Mirrors crates/bob-runtime/src/barcode.rs::parse_bcbp so Android native scan, Web camera scan,
// and Rust desktop/node decoding produce consistent, offline-ready tickets without saving images.

import { extractPairingCode } from './qr-image-decoder.mjs';

const SUPPORTED_IMAGE_MIMES = new Set(['image/jpeg', 'image/png', 'image/webp']);

const IATA_AIRLINES = {
  ZH: '深圳航空',
  CA: '中国国航',
  MU: '东方航空',
  CZ: '南方航空',
  MF: '厦门航空',
  HU: '海南航空',
  '3U': '四川航空',
  HO: '吉祥航空',
  '9C': '春秋航空',
  FM: '上海航空',
  SC: '山东航空',
  GS: '天津航空',
  KN: '中国联航',
  EU: '成都航空',
  TV: '西藏航空',
  KY: '昆明航空',
  JD: '首都航空',
  PN: '西部航空',
  GJ: '长龙航空',
  CX: '国泰航空',
  HX: '香港航空',
  BR: '长荣航空',
  CI: '中华航空',
  JL: '日本航空',
  NH: '全日空',
  KE: '大韩航空',
  OZ: '韩亚航空',
  SQ: '新加坡航空',
  TG: '泰国国际航空',
  UA: '美联航',
  DL: '达美航空',
  AA: '美国航空',
  LH: '汉莎航空',
  AF: '法国航空',
  BA: '英国航空',
  EK: '阿联酋航空',
  QR: '卡塔尔航空',
};

const IATA_AIRPORTS = {
  PEK: '北京首都',
  PKX: '北京大兴',
  SZX: '深圳宝安',
  PVG: '上海浦东',
  SHA: '上海虹桥',
  CAN: '广州白云',
  CTU: '成都双流',
  TFU: '成都天府',
  HGH: '杭州萧山',
  CKG: '重庆江北',
  XIY: '西安咸阳',
  TSN: '天津滨海',
  NKG: '南京禄口',
  WUH: '武汉天河',
  CSX: '长沙黄花',
  KMG: '昆明长水',
  XMN: '厦门高崎',
  TAO: '青岛胶东',
  DLC: '大连周水子',
  HRB: '哈尔滨太平',
  SHE: '沈阳桃仙',
  SYX: '三亚凤凰',
  HAK: '海口美兰',
  CGO: '郑州新郑',
  TNA: '济南遥墙',
  FOC: '福州长乐',
  URC: '乌鲁木齐地窝堡',
  NNG: '南宁吴圩',
  KWE: '贵阳龙洞堡',
  TYN: '太原武宿',
  HFE: '合肥新桥',
  KHN: '南昌昌北',
  WNZ: '温州龙湾',
  NGB: '宁波栎社',
  ZUH: '珠海金湾',
  HKG: '香港国际',
  MFM: '澳门国际',
  TPE: '台北桃园',
  TSA: '台北松山',
  NRT: '东京成田',
  HND: '东京羽田',
  KIX: '大阪关西',
  ICN: '首尔仁川',
  GMP: '首尔金浦',
  SIN: '新加坡樟宜',
  BKK: '曼谷素万那普',
  KUL: '吉隆坡国际',
  SYD: '悉尼金斯福德',
  MEL: '墨尔本国际',
  LAX: '洛杉矶国际',
  SFO: '旧金山国际',
  JFK: '纽约肯尼迪',
  LHR: '伦敦希思罗',
  CDG: '巴黎戴高乐',
  FRA: '法兰克福国际',
  DXB: '迪拜国际',
};

function stripEdgeLineBreaks(raw) {
  return String(raw ?? '').replace(/^[\r\n]+|[\r\n]+$/g, '');
}

function isLeapYear(year) {
  return (year % 4 === 0 && year % 100 !== 0) || year % 400 === 0;
}

/**
 * Returns true only when a date/time string contains an explicit clock component (HH:MM).
 * Prevents date-only strings like "2027-01-03" from displaying fabricated 00:00 or 08:00 times.
 */
export function hasExplicitClockTime(str) {
  return /(?:^|[ T])\d{1,2}:\d{2}(?::\d{2})?/.test(String(str || '').trim());
}

/**
 * Parses date-only (`YYYY-MM-DD`) and local datetime (`YYYY-MM-DD HH:MM` / `YYYY-MM-DDTHH:MM`)
 * in the user's LOCAL timezone rather than UTC (fixing `Date.parse("YYYY-MM-DD")` -> UTC+8 08:00).
 */
export function parseLocalDateTimeMs(str) {
  const s = String(str || '').trim();
  if (!s) return 0;
  const dateOnly = /^(\d{4})-(\d{1,2})-(\d{1,2})$/.exec(s);
  if (dateOnly) {
    const dt = new Date(
      Number(dateOnly[1]),
      Number(dateOnly[2]) - 1,
      Number(dateOnly[3]),
      0,
      0,
      0,
      0,
    );
    return Number.isFinite(dt.getTime()) ? dt.getTime() : 0;
  }
  const localDt = /^(\d{4})-(\d{1,2})-(\d{1,2})[ T](\d{1,2}):(\d{2})(?::(\d{2}))?$/.exec(s);
  if (localDt) {
    const dt = new Date(
      Number(localDt[1]),
      Number(localDt[2]) - 1,
      Number(localDt[3]),
      Number(localDt[4]),
      Number(localDt[5]),
      Number(localDt[6] || 0),
      0,
    );
    return Number.isFinite(dt.getTime()) ? dt.getTime() : 0;
  }
  const ms = Date.parse(s.replace(' ', 'T'));
  return Number.isFinite(ms) ? ms : 0;
}

export function formatIataAirport(code) {
  const c = String(code || '').trim().toUpperCase();
  if (!c) return '';
  const name = IATA_AIRPORTS[c];
  return name ? `${name} (${c})` : c;
}

export function formatIataAirline(code) {
  const c = String(code || '').trim().toUpperCase();
  if (!c) return '';
  return IATA_AIRLINES[c] || c;
}

export function formatIataCabin(code) {
  const c = String(code || '').trim().toUpperCase();
  if (!c) return '';
  if (c === 'F' || c === 'A') return `头等舱 ${c}`;
  if (c === 'C' || c === 'J' || c === 'D' || c === 'I' || c === 'Z') return `公务舱 ${c}`;
  if (c === 'W' || c === 'P') return `超级经济舱 ${c}`;
  if (/^[YBKMHLQVGSTNEUXOR]$/.test(c)) return `经济舱 ${c}`;
  return c;
}

/**
 * Resolve a 1..366 Julian day-of-year to the nearest calendar date relative to `now`.
 * Uses local calendar date (no time component) so boarding passes across Dec/Jan resolve cleanly.
 */
export function resolveJulianDayDate(julianDay, now = new Date()) {
  const dayNum = Number.parseInt(String(julianDay || '').trim(), 10);
  if (!Number.isFinite(dayNum) || dayNum < 1 || dayNum > 366) {
    return null;
  }
  const ref = now instanceof Date && Number.isFinite(now.getTime()) ? now : new Date();
  const refMid = new Date(ref.getFullYear(), ref.getMonth(), ref.getDate()).getTime();

  let bestDate = null;
  let bestDiff = Infinity;
  for (const offset of [-1, 0, 1]) {
    const year = ref.getFullYear() + offset;
    const maxDay = isLeapYear(year) ? 366 : 365;
    if (dayNum > maxDay) continue;
    const candidate = new Date(year, 0, dayNum);
    const diff = Math.abs(candidate.getTime() - refMid);
    if (diff < bestDiff) {
      bestDiff = diff;
      bestDate = candidate;
    }
  }
  if (!bestDate) return null;
  const yyyy = bestDate.getFullYear();
  const mm = String(bestDate.getMonth() + 1).padStart(2, '0');
  const dd = String(bestDate.getDate()).padStart(2, '0');
  return {
    dateStr: `${yyyy}-${mm}-${dd}`,
    startAtMs: bestDate.getTime(),
  };
}

function normalizeSeat(rawSeat) {
  const cleaned = String(rawSeat || '').trim().toUpperCase();
  if (!cleaned) return '';
  const m = /^0+([1-9]\d*[A-Z]?)$/.exec(cleaned);
  return m ? m[1] : cleaned;
}

function normalizeFlightNumber(rawNum) {
  const cleaned = String(rawNum || '').trim().toUpperCase();
  if (!cleaned) return '';
  const m = /^0+([1-9]\d*[A-Z]?)$/.exec(cleaned);
  return m ? m[1] : cleaned;
}

function extractConditionalTicketNumber(rawText) {
  if (rawText.length <= 60) return '';
  const cond = rawText.slice(60);
  // IATA Resolution 792 structured conditional section:
  // '>' + version (1 char) + uniqueLen (2 hex) + uniqueData + legCondLen (2 hex) + 3-digit airline numeric + 10-digit serial (+ optional selectee digit '0'/'1'/'3').
  const gtIdx = cond.indexOf('>');
  if (gtIdx >= 0 && cond.length >= gtIdx + 4) {
    const uniqueHex = cond.slice(gtIdx + 2, gtIdx + 4);
    if (/^[0-9A-Fa-f]{2}$/.test(uniqueHex)) {
      const legOffset = gtIdx + 4 + Number.parseInt(uniqueHex, 16);
      if (cond.length >= legOffset + 15) {
        const legHex = cond.slice(legOffset, legOffset + 2);
        if (/^[0-9A-Fa-f]{2}$/.test(legHex) && Number.parseInt(legHex, 16) >= 13) {
          const candidate = cond.slice(legOffset + 2, legOffset + 15);
          if (/^\d{13}$/.test(candidate)) {
            return candidate;
          }
        }
      }
    }
  }
  // Fallback: 13-digit e-ticket optionally followed directly by IATA selectee indicator (0/1/3).
  const m = /(?:^|\D)(\d{13})(?:[013](?=\D|$)|\D|$)/.exec(cond);
  return m ? m[1] : '';
}

/**
 * Parses standard IATA Resolution 792 Bar Coded Boarding Pass (BCBP) strings.
 */
export function parseIataBcbp(raw, now = new Date()) {
  const text = stripEdgeLineBreaks(raw);
  if (text.length < 58 || text[0] !== 'M') {
    return null;
  }
  const slice = (start, len) => text.slice(start, start + len).trim();
  const origin = slice(30, 3);
  const destination = slice(33, 3);
  if (!/^[A-Z]{3}$/.test(origin) || !/^[A-Z]{3}$/.test(destination)) {
    return null;
  }
  const passengerName = slice(2, 20);
  const pnr = slice(23, 7);
  const carrier = slice(36, 3);
  const flightNumber = normalizeFlightNumber(slice(39, 5));
  const flightCode = carrier && flightNumber ? `${carrier}${flightNumber}` : flightNumber || carrier;
  const julianDay = slice(44, 3);
  const resolvedDate = resolveJulianDayDate(julianDay, now);
  const cabinCode = slice(47, 1);
  const seat = normalizeSeat(slice(48, 4));
  const sequenceNumber = normalizeFlightNumber(slice(52, 5));
  const ticketNumber = extractConditionalTicketNumber(text);

  return {
    raw: text,
    passengerName,
    pnr,
    ticketNumber,
    sequenceNumber,
    origin,
    destination,
    originDisplay: formatIataAirport(origin),
    destinationDisplay: formatIataAirport(destination),
    carrier,
    airlineName: formatIataAirline(carrier),
    flightNumber,
    flightCode,
    julianDay,
    dateStr: resolvedDate?.dateStr || '',
    startAtMs: resolvedDate?.startAtMs || null,
    cabinCode,
    cabinDisplay: formatIataCabin(cabinCode),
    seat,
  };
}

/**
 * Classifies any scanned QR / barcode payload for Floating Quick Action & Ticket Wallet.
 */
export function classifyScannedCode(raw, now = new Date()) {
  const preserved = stripEdgeLineBreaks(raw);
  const trimmed = preserved.trim();
  if (!trimmed) return null;

  const pairingUri = extractPairingCode(trimmed);
  if (pairingUri) {
    return { kind: 'pairing', raw: trimmed, value: pairingUri };
  }

  const bcbp = parseIataBcbp(preserved, now);
  if (bcbp) {
    return { kind: 'boarding_pass', raw: bcbp.raw, bcbp };
  }

  if (/^https?:\/\/\S+$/i.test(trimmed)) {
    return { kind: 'url', raw: trimmed, url: trimmed };
  }

  return { kind: 'text', raw: trimmed, text: trimmed };
}

/**
 * Builds either an auto-saveable IATA boarding-pass ticket payload or a pre-filled generic ticket draft.
 * Always preserves the exact raw barcode string in `qr_payload` / `qrPayload` without storing any image.
 * Note: IATA BCBP encodes flight DATE only (never departure clock time), so `startAt` stays `null`
 * until the user or Vision OCR supplies an explicit clock time (preventing fake 00:00/08:00 events).
 */
export function buildTicketDraftFromScan(raw, now = new Date()) {
  const preserved = stripEdgeLineBreaks(raw);
  const trimmed = preserved.trim();
  if (!trimmed) return null;

  const bcbp = parseIataBcbp(preserved, now);
  if (bcbp) {
    const title = [bcbp.flightCode, `${bcbp.origin} - ${bcbp.destination}`].filter(Boolean).join(' ');
    const summaryParts = [];
    if (bcbp.flightCode) summaryParts.push(bcbp.flightCode);
    if (bcbp.seat) summaryParts.push(bcbp.seat);
    if (bcbp.sequenceNumber) summaryParts.push(`#${bcbp.sequenceNumber}`);
    if (bcbp.pnr || bcbp.ticketNumber) summaryParts.push(bcbp.pnr || bcbp.ticketNumber);

    const id = `ticket-scan-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`;
    return {
      kind: 'boarding_pass',
      autoSaveable: true,
      bcbp,
      payload: {
        id,
        title,
        category: 'flight',
        // BCBP contains no clock time — do not fabricate a midnight timed calendar block.
        startAt: null,
        endAt: null,
        notesSummary: summaryParts.join(' · '),
        ticketMeta: {
          category: 'flight',
          date: bcbp.dateStr || null,
          origin: bcbp.originDisplay || bcbp.origin,
          destination: bcbp.destinationDisplay || bcbp.destination,
          venue: null,
          number: bcbp.flightCode || null,
          airline: bcbp.airlineName || bcbp.carrier || null,
          start_time: bcbp.dateStr || null,
          end_time: null,
          seat: bcbp.seat || null,
          coach: bcbp.cabinDisplay || bcbp.cabinCode || null,
          gate: null,
          passenger: bcbp.passengerName || null,
          pickup_code: null,
          booking_id: bcbp.pnr || bcbp.ticketNumber || null,
          checkin_advice: bcbp.sequenceNumber ? `值机序号 ${bcbp.sequenceNumber}` : null,
          qr_payload: bcbp.raw,
          media_id: null,
        },
      },
    };
  }

  const isUrl = /^https?:\/\/\S+$/i.test(trimmed);
  const isShortCode = !isUrl && trimmed.length <= 32 && !/\s/.test(trimmed);
  const trainNoMatch = trimmed.match(/\b([GDCZTK]\d{1,4})\b/);
  const flightNoMatch = trimmed.match(/\b([A-Z]{2}\d{3,4})\b/);

  let category = 'general';
  let number = '';
  if (trainNoMatch) {
    category = 'train';
    number = trainNoMatch[1];
  } else if (flightNoMatch) {
    category = 'flight';
    number = flightNoMatch[1];
  }

  let title = '';
  if (number) {
    title = number;
  } else if (isUrl) {
    try {
      const u = new URL(trimmed);
      title = u.hostname;
    } catch {
      title = trimmed.slice(0, 48);
    }
  } else if (isShortCode) {
    title = trimmed;
  }

  return {
    kind: 'generic_ticket',
    autoSaveable: false,
    raw: trimmed,
    formPrefill: {
      category,
      title,
      number,
      pickupCode: isShortCode ? trimmed : '',
      bookingId: '',
      qrPayload: trimmed,
    },
  };
}

function normalizeFlightKey(code) {
  return String(code || '').replace(/\s+/g, '').toUpperCase();
}

function extractDatePrefix(str) {
  const m = /^(\d{4}-\d{2}-\d{2})/.exec(String(str || '').trim());
  return m ? m[1] : '';
}

/**
 * Merges a freshly scanned flight BCBP payload into an existing matching flight ticket
 * (same normalized flight number, non-expired, and same date or previously undated)
 * so scanning a check-in boarding pass updates seat/QR/date instead of duplicating cards.
 */
export function mergeScannedFlightTicket(existingTickets, scanPayload, nowMs = Date.now()) {
  if (!scanPayload || scanPayload.category !== 'flight') {
    return { payload: scanPayload, merged: false };
  }
  const scanMeta = scanPayload.ticketMeta || {};
  const scanFlight = normalizeFlightKey(scanMeta.number);
  if (!scanFlight) {
    return { payload: scanPayload, merged: false };
  }
  const scanDate = extractDatePrefix(scanMeta.date || scanMeta.start_time);
  const cutoffMs = nowMs - 24 * 3600 * 1000;

  const match = (existingTickets || []).find(item => {
    if (!item || item.category !== 'flight') return false;
    if (normalizeFlightKey(item.meta?.number) !== scanFlight) return false;
    if (item.startAtMs && item.startAtMs < cutoffMs) return false;
    const existingDate = extractDatePrefix(item.meta?.start_time || item.meta?.date);
    if (scanDate && existingDate && scanDate !== existingDate) return false;
    return true;
  });

  if (!match) {
    return { payload: scanPayload, merged: false };
  }

  const exMeta = match.meta || {};
  const exHasClock = Boolean(match.hasStartClock || hasExplicitClockTime(exMeta.start_time));
  const mergedStartTime = exHasClock
    ? exMeta.start_time
    : (scanMeta.start_time || exMeta.start_time || null);
  const mergedEndTime = exMeta.end_time || scanMeta.end_time || null;
  const mergedStartAt = exHasClock && match.startAtMs ? match.startAtMs : null;
  const mergedEndAt = exHasClock && match.endAtMs ? match.endAtMs : null;

  const pickStation = (existingVal, scannedVal) => {
    const e = String(existingVal || '').trim();
    const s = String(scannedVal || '').trim();
    if (!e) return s || null;
    // Prefer station string that carries an IATA code like "北京首都 (PEK)"
    if (/[（(][A-Z]{3}[)）]/.test(e)) return e;
    if (s && /[（(][A-Z]{3}[)）]/.test(s)) return s;
    return e || s || null;
  };

  return {
    merged: true,
    payload: {
      ...scanPayload,
      id: match.id,
      title: match.title || scanPayload.title,
      startAt: mergedStartAt,
      endAt: mergedEndAt,
      ticketMeta: {
        ...exMeta,
        ...scanMeta,
        category: 'flight',
        date: scanMeta.date || extractDatePrefix(mergedStartTime) || null,
        origin: pickStation(exMeta.origin, scanMeta.origin),
        destination: pickStation(exMeta.destination, scanMeta.destination),
        airline: exMeta.airline || scanMeta.airline || null,
        start_time: mergedStartTime,
        end_time: mergedEndTime,
        seat: scanMeta.seat || exMeta.seat || null,
        coach: scanMeta.coach || exMeta.coach || null,
        gate: exMeta.gate || scanMeta.gate || null,
        passenger: exMeta.passenger && !exMeta.passenger.includes('*')
          ? exMeta.passenger
          : (scanMeta.passenger || exMeta.passenger || null),
        booking_id: scanMeta.booking_id || exMeta.booking_id || null,
        pickup_code: exMeta.pickup_code || scanMeta.pickup_code || null,
        checkin_advice: scanMeta.checkin_advice || exMeta.checkin_advice || null,
        qr_payload: scanMeta.qr_payload || exMeta.qr_payload || null,
        media_id: exMeta.media_id || scanMeta.media_id || null,
      },
    },
  };
}

/**
 * Validates and normalizes the `{ mime, base64 }` result returned by native Android `app_take_photo`.
 */
export function normalizeCapturedPhotoPayload(payload) {
  if (!payload || typeof payload !== 'object') return null;
  const mime = String(payload.mime || '').trim().toLowerCase();
  const base64 = String(payload.base64 || '').trim();
  if (!SUPPORTED_IMAGE_MIMES.has(mime) || !base64) return null;
  return { mime, base64 };
}
