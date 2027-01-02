// Pure-JS offline IATA Resolution 792 BCBP boarding-pass parser & general scanned-code classifier.
// Mirrors crates/bob-runtime/src/barcode.rs::parse_bcbp so Android native scan, Web camera scan,
// and Rust desktop/node decoding produce consistent, offline-ready tickets without saving images.

import { extractPairingCode } from './qr-image-decoder.mjs';

const SUPPORTED_IMAGE_MIMES = new Set(['image/jpeg', 'image/png', 'image/webp']);

function stripEdgeLineBreaks(raw) {
  return String(raw ?? '').replace(/^[\r\n]+|[\r\n]+$/g, '');
}

function isLeapYear(year) {
  return (year % 4 === 0 && year % 100 !== 0) || year % 400 === 0;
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

  return {
    raw: text,
    passengerName,
    pnr,
    origin,
    destination,
    carrier,
    flightNumber,
    flightCode,
    julianDay,
    dateStr: resolvedDate?.dateStr || '',
    startAtMs: resolvedDate?.startAtMs || null,
    cabinCode,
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
    if (bcbp.pnr) summaryParts.push(bcbp.pnr);

    const id = `ticket-scan-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`;
    return {
      kind: 'boarding_pass',
      autoSaveable: true,
      bcbp,
      payload: {
        id,
        title,
        category: 'flight',
        startAt: bcbp.startAtMs || null,
        endAt: null,
        notesSummary: summaryParts.join(' · '),
        ticketMeta: {
          category: 'flight',
          origin: bcbp.origin,
          destination: bcbp.destination,
          venue: null,
          number: bcbp.flightCode || null,
          airline: bcbp.carrier || null,
          start_time: bcbp.dateStr || null,
          end_time: null,
          seat: bcbp.seat || null,
          coach: bcbp.cabinCode || null,
          gate: null,
          passenger: bcbp.passengerName || null,
          pickup_code: null,
          booking_id: bcbp.pnr || null,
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
