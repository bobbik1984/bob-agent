import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import {
  buildTicketDraftFromScan,
  classifyScannedCode,
  hasExplicitClockTime,
  mergeScannedFlightTicket,
  normalizeCapturedPhotoPayload,
  parseIataBcbp,
  parseLocalDateTimeMs,
  resolveJulianDayDate,
} from '../src/ticket-barcode.mjs';
import { shouldRouteCommandToRemoteHome } from '../src/home-mode.mjs';
import { useQuickNote } from '../src/composables/useQuickNote.mjs';

test('parseIataBcbp parses standard IATA Resolution 792 boarding pass with seat and Julian date', () => {
  // Exact fixture mirrored from crates/bob-runtime/src/barcode.rs
  const raw = 'M1HE/WEI              EABCDEF SZXTSNMF 8366 363Y014A0042 100';
  const refDate = new Date(2026, 11, 20); // Dec 20, 2026
  const parsed = parseIataBcbp(raw, refDate);
  assert.ok(parsed);
  assert.equal(parsed.passengerName, 'HE/WEI');
  assert.equal(parsed.pnr, 'ABCDEF');
  assert.equal(parsed.origin, 'SZX');
  assert.equal(parsed.destination, 'TSN');
  assert.equal(parsed.carrier, 'MF');
  assert.equal(parsed.flightNumber, '8366');
  assert.equal(parsed.flightCode, 'MF8366');
  assert.equal(parsed.cabinCode, 'Y');
  assert.equal(parsed.seat, '14A');
  assert.equal(parsed.dateStr, '2026-12-29');
  assert.equal(parsed.raw, raw);
});

test('resolveJulianDayDate resolves cross-year Julian day cleanly', () => {
  // Scanning a Jan 3 flight on Dec 28 -> resolves to next year
  const dec28 = new Date(2026, 11, 28);
  assert.equal(resolveJulianDayDate('003', dec28)?.dateStr, '2027-01-03');
  // Scanning a Dec 30 flight on Jan 2 -> resolves to previous year
  const jan2 = new Date(2027, 0, 2);
  assert.equal(resolveJulianDayDate('364', jan2)?.dateStr, '2026-12-30');
  assert.equal(resolveJulianDayDate('999', dec28), null);
});

test('classifyScannedCode classifies pairing URIs, IATA BCBP, URLs, and plain text accurately', () => {
  const pairing = classifyScannedCode('bob://pair?u=https%3A%2F%2Fexample.org&i=abc123&c=tok123');
  assert.equal(pairing.kind, 'pairing');

  const bp = classifyScannedCode(
    'M1ZHANG/SAN           EXYZ123 PEKSHACA 0183 005C003F0012 100',
    new Date(2027, 0, 2),
  );
  assert.equal(bp.kind, 'boarding_pass');
  assert.equal(bp.bcbp.flightCode, 'CA183');
  assert.equal(bp.bcbp.seat, '3F');
  assert.equal(bp.bcbp.dateStr, '2027-01-05');

  const url = classifyScannedCode('https://example.org/checkin?id=42');
  assert.equal(url.kind, 'url');
  assert.equal(url.url, 'https://example.org/checkin?id=42');

  const plain = classifyScannedCode('PICKUP-92841');
  assert.equal(plain.kind, 'text');
  assert.equal(plain.text, 'PICKUP-92841');
});

test('buildTicketDraftFromScan produces auto-saveable BCBP payload and pre-filled generic ticket with qrPayload', () => {
  const bpRaw = 'M1DOE/JANE            EKL9876 PVGHNDJL 0080 010Y022K0018 100';
  const bpDraft = buildTicketDraftFromScan(bpRaw, new Date(2027, 0, 2));
  assert.equal(bpDraft.kind, 'boarding_pass');
  assert.equal(bpDraft.autoSaveable, true);
  assert.equal(bpDraft.payload.category, 'flight');
  assert.equal(bpDraft.payload.title, 'JL80 PVG - HND');
  // BCBP has date only — never fabricate a midnight timed calendar block
  assert.equal(bpDraft.payload.startAt, null);
  assert.equal(bpDraft.payload.ticketMeta.origin, '上海浦东 (PVG)');
  assert.equal(bpDraft.payload.ticketMeta.destination, '东京羽田 (HND)');
  assert.equal(bpDraft.payload.ticketMeta.airline, '日本航空');
  assert.equal(bpDraft.payload.ticketMeta.coach, '经济舱 Y');
  assert.equal(bpDraft.payload.ticketMeta.seat, '22K');
  assert.equal(bpDraft.payload.ticketMeta.booking_id, 'KL9876');
  assert.equal(bpDraft.payload.ticketMeta.checkin_advice, '值机序号 18');
  assert.equal(bpDraft.payload.ticketMeta.qr_payload, bpRaw);
  assert.equal(bpDraft.payload.ticketMeta.media_id, null);

  const generic = buildTicketDraftFromScan('G101-A82719');
  assert.equal(generic.kind, 'generic_ticket');
  assert.equal(generic.autoSaveable, false);
  assert.equal(generic.formPrefill.category, 'train');
  assert.equal(generic.formPrefill.number, 'G101');
  assert.equal(generic.formPrefill.pickupCode, 'G101-A82719');
  assert.equal(generic.formPrefill.qrPayload, 'G101-A82719');

  const urlTicket = buildTicketDraftFromScan('https://tickets.example.org/pass/9918');
  assert.equal(urlTicket.kind, 'generic_ticket');
  assert.equal(urlTicket.formPrefill.title, 'tickets.example.org');
  assert.equal(urlTicket.formPrefill.pickupCode, '');
  assert.equal(urlTicket.formPrefill.qrPayload, 'https://tickets.example.org/pass/9918');
});

test('normalizeCapturedPhotoPayload accepts valid camera JPEG/PNG/WebP payloads and rejects invalid ones', () => {
  assert.deepEqual(
    normalizeCapturedPhotoPayload({ status: 'ok', mime: 'image/jpeg', base64: 'AAAA' }),
    { mime: 'image/jpeg', base64: 'AAAA' },
  );
  assert.equal(normalizeCapturedPhotoPayload({ status: 'ok', mime: 'image/gif', base64: 'AAAA' }), null);
  assert.equal(normalizeCapturedPhotoPayload({ status: 'ok', mime: 'image/jpeg', base64: '' }), null);
  assert.equal(normalizeCapturedPhotoPayload(null), null);
});

test('home-mode keeps app_scan_code, app_take_photo, app_recognize_speech, and app_open_external_url local on device', () => {
  assert.equal(shouldRouteCommandToRemoteHome('app_scan_code'), false);
  assert.equal(shouldRouteCommandToRemoteHome('app_take_photo'), false);
  assert.equal(shouldRouteCommandToRemoteHome('app_recognize_speech'), false);
  assert.equal(shouldRouteCommandToRemoteHome('app_open_external_url'), false);
  assert.equal(shouldRouteCommandToRemoteHome('app_scan_pairing_code'), false);
  assert.equal(shouldRouteCommandToRemoteHome('app_ticket_upsert'), true);
});

test('useQuickNote triggerQuickScan decodes without saving any image and supports direct boarding-pass wallet save', async () => {
  const bcbpRaw = 'M1HE/WEI              EABCDEF SZXTSNMF 8366 363Y014A0042 100';
  const savedTickets = [];
  let mediaUploads = 0;

  const qn = useQuickNote({
    t: k => k,
    available: true,
    kernelBridge: {
      scanCode: async () => ({ code: bcbpRaw, format: 'QR_CODE' }),
      captureMediaPut: async () => {
        mediaUploads += 1;
        return { id: 'should-not-happen' };
      },
    },
    handleSaveTicket: async payload => {
      savedTickets.push(payload);
      return true;
    },
    clientState: {},
    saveClientState() {},
    loadPersonalOps: async () => {},
    reload: async () => {},
  });

  await qn.triggerQuickScan();
  assert.equal(mediaUploads, 0, 'Scanning must NEVER upload or store an image');
  assert.equal(qn.quickNoteMediaId.value, '');
  assert.equal(qn.quickNoteScanResult.value?.kind, 'boarding_pass');
  assert.equal(qn.quickNoteScanResult.value?.bcbp?.flightCode, 'MF8366');

  await qn.saveQuickScanAsTicket();
  assert.equal(savedTickets.length, 1);
  assert.equal(savedTickets[0].ticketMeta.qr_payload, bcbpRaw);
  assert.equal(savedTickets[0].ticketMeta.media_id, null);
  assert.equal(qn.quickNoteScanResult.value?.savedTicket, true);

  // SCAN_UNSUPPORTED falls back to Web QrScanModal
  const qnWeb = useQuickNote({
    t: k => k,
    available: true,
    kernelBridge: {
      scanCode: async () => {
        throw new Error('SCAN_UNSUPPORTED');
      },
    },
    clientState: {},
    saveClientState() {},
    loadPersonalOps: async () => {},
    reload: async () => {},
  });
  await qnWeb.triggerQuickScan();
  assert.equal(qnWeb.quickNoteScanModalOpen.value, true);
  assert.equal(qnWeb.quickNoteImageError.value, '');
});

test('useQuickNote triggerQuickCamera uses native takePhoto on Android and falls back cleanly on Web', async () => {
  const uploaded = [];
  const qn = useQuickNote({
    t: k => k,
    available: true,
    kernelBridge: {
      takePhoto: async () => ({ status: 'ok', mime: 'image/jpeg', base64: 'ZmFrZWpwZWc=' }),
      captureMediaPut: async (mime, base64) => {
        uploaded.push({ mime, base64 });
        return { id: 'media-cam-1' };
      },
    },
    clientState: {},
    saveClientState() {},
    loadPersonalOps: async () => {},
    reload: async () => {},
  });

  await qn.triggerQuickCamera();
  assert.equal(uploaded.length, 1);
  assert.deepEqual(uploaded[0], { mime: 'image/jpeg', base64: 'ZmFrZWpwZWc=' });
  assert.equal(qn.quickNoteMediaId.value, 'media-cam-1');
  assert.equal(qn.quickNoteImage.value, 'data:image/jpeg;base64,ZmFrZWpwZWc=');

  // CAMERA_UNSUPPORTED falls back to HTML camera input click
  let htmlCameraClicks = 0;
  const qnWeb = useQuickNote({
    t: k => k,
    available: true,
    kernelBridge: {
      takePhoto: async () => {
        throw new Error('CAMERA_UNSUPPORTED');
      },
    },
    clientState: {},
    saveClientState() {},
    loadPersonalOps: async () => {},
    reload: async () => {},
  });
  qnWeb.quickNoteCameraRef.value = { click: () => { htmlCameraClicks += 1; } };
  await qnWeb.triggerQuickCamera();
  assert.equal(htmlCameraClicks, 1);
  assert.equal(qnWeb.quickNoteImageError.value, '');
});

test('TicketWalletPanel & QuickNoteOverlay expose honest Scan, Camera, and Gallery flows', () => {
  const ticketSrc = fs.readFileSync(new URL('../src/components/TicketWalletPanel.vue', import.meta.url), 'utf8');
  assert.ok(ticketSrc.includes('ref="cameraInputRef"'), 'TicketWalletPanel must provide dedicated camera input fallback');
  assert.ok(
    ticketSrc.indexOf('ref="cameraInputRef"') < ticketSrc.indexOf('class="ticket-wallet-toolbar'),
    'cameraInputRef must stay outside hidden mobile toolbar',
  );
  for (const key of ['ticketScanQrBtn', 'ticketCameraRecognizeBtn', 'ticketGalleryRecognizeBtn', 'ticketManualCreateBtn']) {
    assert.ok(ticketSrc.includes(key), `TicketWalletPanel missing ${key}`);
  }
  assert.ok(ticketSrc.includes('mode="ticket"'), 'TicketWalletPanel must open QrScanModal in ticket mode');
  assert.ok(ticketSrc.includes('form.qrPayload'), 'TicketWalletPanel form must preserve qrPayload');

  const qnSrc = fs.readFileSync(new URL('../src/components/QuickNoteOverlay.vue', import.meta.url), 'utf8');
  assert.ok(qnSrc.includes('triggerQuickScan'), 'QuickNoteOverlay must wire live Scan tile');
  assert.ok(qnSrc.includes('triggerQuickCamera'), 'QuickNoteOverlay must wire real Camera trigger');
  assert.ok(qnSrc.includes('mode="general"'), 'QuickNoteOverlay must open QrScanModal in general mode');
  assert.ok(qnSrc.includes('quickScanNoImageStored'), 'QuickNoteOverlay scan result must confirm no photo saved');
  assert.ok(qnSrc.includes('connectQuickScanPairing'), 'QuickNoteOverlay must offer direct pairing on scanned pairing QR');
  assert.ok(qnSrc.includes('sendQuickScanToBob'), 'QuickNoteOverlay must offer one-tap handoff to Bob for URLs and generic ticket codes');
});

test('useQuickNote smart scan routes pairing QR directly, hands off URL/text to Bob, and uses native Android speech', async () => {
  const connected = [];
  const sent = [];
  let openedAssistant = 0;

  const qn = useQuickNote({
    t: (k, vars) => (vars ? `${k}:${JSON.stringify(vars)}` : k),
    available: true,
    kernelBridge: {
      nodeConnect: async args => {
        connected.push(args);
        return { ok: true };
      },
      recognizeSpeech: async () => ({ status: 'ok', text: '明天上午九点开会' }),
    },
    openAssistant: async () => {
      openedAssistant += 1;
    },
    send: async opts => {
      sent.push(opts);
      return true;
    },
    clientState: {},
    saveClientState() {},
    loadPersonalOps: async () => {},
    reload: async () => {},
  });

  // 1. Pairing QR -> direct nodeConnect
  qn.applyQuickScanCode('bob://pair?u=https%3A%2F%2Fexample.org&i=id1&c=code1');
  assert.equal(qn.quickNoteScanResult.value?.kind, 'pairing');
  await qn.connectQuickScanPairing();
  assert.equal(connected.length, 1);
  assert.equal(connected[0].qrCode, 'bob://pair?u=https%3A%2F%2Fexample.org&i=id1&c=code1');
  assert.equal(qn.quickNoteScanResult.value?.paired, true);

  // 2. URL -> hand off to Bob without losing draft
  qn.quickNoteOpen.value = true;
  qn.applyQuickScanCode('https://example.org/article/42');
  await qn.sendQuickScanToBob();
  assert.equal(openedAssistant, 1);
  assert.equal(sent.length, 1);
  assert.ok(sent[0].directText.includes('https://example.org/article/42'));
  assert.equal(qn.quickNoteOpen.value, false);

  // 3. Generic ticket code -> hand off to Bob
  qn.applyQuickScanCode('TICKET-XY9988');
  await qn.sendQuickScanToBob();
  assert.equal(openedAssistant, 2);
  assert.equal(sent.length, 2);
  assert.ok(sent[1].directText.includes('TICKET-XY9988'));

  // 4. Native Android speech appends directly to quickNoteText
  qn.toggleQuickNoteVoice();
  await new Promise(r => setTimeout(r, 10));
  assert.equal(qn.quickNoteText.value, '明天上午九点开会');
});

test('BCBP conditional e-ticket, local date-only parsing (no fake 08:00), and same-flight merge', () => {
  // Synthetic domestic boarding pass structure: blank PNR, check-in seq 0111, conditional 13-digit e-ticket
  const raw = 'M1TEST/USER           E       PEKSZXZH 9108 003Q018E0111 12B>1030MM0E47900001112220NI3****************2';
  const ref = new Date(2027, 0, 2, 22, 30, 0);
  const parsed = parseIataBcbp(raw, ref);
  assert.ok(parsed);
  assert.equal(parsed.flightCode, 'ZH9108');
  assert.equal(parsed.dateStr, '2027-01-03');
  assert.equal(parsed.seat, '18E');
  assert.equal(parsed.sequenceNumber, '111');
  assert.equal(parsed.ticketNumber, '4790000111222');
  assert.equal(parsed.airlineName, '深圳航空');
  assert.equal(parsed.originDisplay, '北京首都 (PEK)');
  assert.equal(parsed.destinationDisplay, '深圳宝安 (SZX)');
  assert.equal(parsed.cabinDisplay, '经济舱 Q');

  const draft = buildTicketDraftFromScan(raw, ref);
  assert.equal(draft.payload.startAt, null, 'date-only BCBP must not fabricate a timed calendar event');
  assert.equal(draft.payload.ticketMeta.booking_id, '4790000111222');
  assert.equal(draft.payload.ticketMeta.start_time, '2027-01-03');

  // Local date-only parsing must land on local midnight (hour 0), NEVER UTC 00:00 -> UTC+8 08:00
  assert.equal(hasExplicitClockTime('2027-01-03'), false);
  assert.equal(hasExplicitClockTime('2027-01-03 18:30'), true);
  const localMid = new Date(parseLocalDateTimeMs('2027-01-03'));
  assert.equal(localMid.getFullYear(), 2027);
  assert.equal(localMid.getMonth(), 0);
  assert.equal(localMid.getDate(), 3);
  assert.equal(localMid.getHours(), 0);
  assert.equal(localMid.getMinutes(), 0);

  // Merge scan into existing undated ZH9108 ticket instead of duplicating card
  const existingUndated = [
    {
      id: 'ticket-existing-1',
      title: '北京首都机场 → 深圳宝安机场',
      category: 'flight',
      startAtMs: 0,
      endAtMs: 0,
      hasStartClock: false,
      meta: {
        number: 'ZH9108',
        origin: '北京首都机场',
        destination: '深圳宝安机场',
        seat: '38F',
        coach: '经济舱',
        passenger: '*三',
      },
    },
  ];
  const merged1 = mergeScannedFlightTicket(existingUndated, draft.payload, ref.getTime());
  assert.equal(merged1.merged, true);
  assert.equal(merged1.payload.id, 'ticket-existing-1');
  assert.equal(merged1.payload.ticketMeta.seat, '18E');
  assert.equal(merged1.payload.ticketMeta.qr_payload, raw);
  assert.equal(merged1.payload.ticketMeta.date, '2027-01-03');
  assert.equal(merged1.payload.ticketMeta.booking_id, '4790000111222');
  assert.equal(merged1.payload.startAt, null);

  // Merge scan into existing TIMED ZH9108 ticket -> preserves 18:30-22:00 clock times & calendar bounds!
  const startMs = parseLocalDateTimeMs('2027-01-03 18:30');
  const endMs = parseLocalDateTimeMs('2027-01-03 22:00');
  const existingTimed = [
    {
      id: 'ticket-existing-timed',
      title: 'ZH9108 北京首都 - 深圳宝安',
      category: 'flight',
      startAtMs: startMs,
      endAtMs: endMs,
      hasStartClock: true,
      meta: {
        number: 'ZH9108',
        origin: '北京首都T3 (PEK)',
        destination: '深圳宝安T3 (SZX)',
        start_time: '2027-01-03 18:30',
        end_time: '2027-01-03 22:00',
        seat: '38F',
      },
    },
  ];
  const merged2 = mergeScannedFlightTicket(existingTimed, draft.payload, ref.getTime());
  assert.equal(merged2.merged, true);
  assert.equal(merged2.payload.id, 'ticket-existing-timed');
  assert.equal(merged2.payload.startAt, startMs);
  assert.equal(merged2.payload.endAt, endMs);
  assert.equal(merged2.payload.ticketMeta.start_time, '2027-01-03 18:30');
  assert.equal(merged2.payload.ticketMeta.end_time, '2027-01-03 22:00');
  assert.equal(merged2.payload.ticketMeta.seat, '18E');
  assert.equal(merged2.payload.ticketMeta.origin, '北京首都T3 (PEK)');

  // Verify TicketWalletPanel uses hasStartClock, parseLocalDateTimeMs, and mergeScannedFlightTicket
  const ticketSrc = fs.readFileSync(new URL('../src/components/TicketWalletPanel.vue', import.meta.url), 'utf8');
  assert.ok(ticketSrc.includes('hasStartClock'));
  assert.ok(ticketSrc.includes('parseLocalDateTimeMs'));
  assert.ok(ticketSrc.includes('mergeScannedFlightTicket'));
  assert.ok(ticketSrc.includes('ticketCountdownToday'));
  assert.ok(ticketSrc.includes('ticketCountdownTomorrow'));
  assert.ok(ticketSrc.includes('ticketScanMergedBanner'));
});

