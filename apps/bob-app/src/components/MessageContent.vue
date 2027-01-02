<script>
import { defineComponent, h, inject, ref, watch, onUnmounted } from 'vue';
import { useI18n } from 'vue-i18n';
import DshArtifactLink from './DshArtifactLink.vue';
import { parseMessageMarkdown, inlineMarkdown, extractGdriveFileId } from '../message-markdown.mjs';
import { getBobNodeSessionToken, isBobNodeRuntime } from '../http-bridge.mjs';
import {
  extractThinkingAndBody,
  parseMessageSegments,
  summarizeProcessSteps,
  TERMINAL_ROD_FRAMES,
} from '../thinking-process.mjs';
import {
  isImageMediaReference,
  sanitizeShareableMediaUrl,
  shouldCollapseUserMessage,
  shouldUsePhotoStack,
} from '../mobile-ux-helpers.mjs';

export default defineComponent({
  props: {
    content: { type: String, default: '' },
    plain: Boolean,
    messageSequence: { type: Number, default: null },
    thinkingSteps: { type: Array, default: () => [] },
    stream: { type: Boolean, default: false },
    liveStreaming: { type: Boolean, default: false },
  },
  setup(props) {
    const { t, locale } = useI18n();
    const openFile = inject('dshOpenFile', null);
    const openMediaLightbox = inject('openMediaLightbox', null);
    const isBrowser = typeof window !== 'undefined';
    const userExpanded = ref(false);
    watch(
      () => [props.content, props.plain],
      () => {
        userExpanded.value = false;
      },
    );

    const visibleLen = ref(props.stream && isBrowser ? 0 : Infinity);
    const rodIdx = ref(0);
    let streamTimer = null;

    function stopTimer() {
      if (streamTimer !== null) {
        clearInterval(streamTimer);
        streamTimer = null;
      }
    }

    function startStream(targetLen, reset = false) {
      if (!isBrowser || !props.stream || props.plain || targetLen <= 0) {
        stopTimer();
        visibleLen.value = Infinity;
        return;
      }
      if (reset || !Number.isFinite(visibleLen.value)) {
        visibleLen.value = Math.min(6, targetLen);
      }
      if (visibleLen.value >= targetLen) {
        stopTimer();
        visibleLen.value = Infinity;
        return;
      }
      if (streamTimer !== null) return;
      let tick = 0;
      streamTimer = setInterval(() => {
        tick += 1;
        if (tick % 4 === 0) {
          rodIdx.value = (rodIdx.value + 1) % TERMINAL_ROD_FRAMES.length;
        }
        const parsed = extractThinkingAndBody(props.content, props.thinkingSteps);
        const fullLen = parsed.body.length;
        if (!Number.isFinite(visibleLen.value) || visibleLen.value >= fullLen) {
          stopTimer();
          visibleLen.value = Infinity;
          return;
        }
        const remaining = fullLen - visibleLen.value;
        const step = Math.max(2, Math.min(18, Math.ceil(remaining / 32)));
        const next = visibleLen.value + step;
        if (next >= fullLen) {
          visibleLen.value = Infinity;
          stopTimer();
        } else {
          visibleLen.value = next;
        }
      }, 24);
    }

    function finishStream() {
      stopTimer();
      visibleLen.value = Infinity;
    }

    watch(
      () => [props.content, props.stream],
      ([newContent, newStream], [oldContent, oldStream] = []) => {
        if (!newStream || props.plain || !isBrowser) {
          finishStream();
          return;
        }
        const parsed = extractThinkingAndBody(newContent, props.thinkingSteps);
        const prevParsed =
          oldContent !== undefined ? extractThinkingAndBody(oldContent, props.thinkingSteps) : { body: '' };
        const reset = !oldStream || !prevParsed.body || !parsed.body.startsWith(prevParsed.body.slice(0, 16));
        if (reset) {
          startStream(parsed.body.length, true);
        } else if (parsed.body.length > prevParsed.body.length) {
          if (!Number.isFinite(visibleLen.value)) {
            visibleLen.value = prevParsed.body.length;
          }
          startStream(parsed.body.length, false);
        }
      },
      { immediate: true },
    );

    onUnmounted(stopTimer);

    function buildGdriveRelayUrls(fileId) {
      if (!isBrowser || !fileId) return null;
      const token = getBobNodeSessionToken();
      let origin = '';
      if (isBobNodeRuntime()) {
        origin = window.location.origin;
      } else {
        try {
          const saved = localStorage.getItem('bob_web_host_url') || localStorage.getItem('bob_online_base_url') || '';
          if (/^https?:\/\//i.test(saved)) origin = saved.replace(/\/+$/, '');
        } catch {}
      }
      if (!origin && isBobNodeRuntime()) origin = '';
      if (!isBobNodeRuntime() && !origin) return null;
      const baseQs = `id=${encodeURIComponent(fileId)}`;
      const qs = baseQs + (token ? `&token=${encodeURIComponent(token)}` : '');
      return {
        thumb: `${origin}/api/gdrive/thumb?${qs}`,
        stream: `${origin}/api/gdrive/stream?${qs}`,
        download: `${origin}/api/gdrive/stream?${qs}&download=1`,
        authThumb: `${origin}/api/gdrive/thumb?${baseQs}`,
        authStream: `${origin}/api/gdrive/stream?${baseQs}`,
      };
    }

    function renderGdriveCard(fileId, label, fallbackHref, gallery = null, isImageHint = false, streaming = false) {
      const urls = buildGdriveRelayUrls(fileId);
      if (!urls) {
        return h(
          'a',
          { href: fallbackHref, target: '_blank', rel: 'noopener noreferrer', referrerpolicy: 'no-referrer' },
          label || fallbackHref,
        );
      }
      const displayTitle = label && label !== fallbackHref ? label : `Google Drive · ${fileId.slice(0, 8)}`;
      const confirmedImage = Boolean(isImageHint || isImageMediaReference(fallbackHref, label));
      const mediaEntry = confirmedImage
        ? {
            id: fileId,
            title: displayTitle,
            fetchThumbUrl: urls.authThumb,
            fetchSrcUrl: urls.authStream,
            shareUrl: sanitizeShareableMediaUrl(fallbackHref),
          }
        : null;
      let entryIdx = 0;
      if (confirmedImage && Array.isArray(gallery)) {
        entryIdx = gallery.length;
        gallery.push(mediaEntry);
      }
      const onOpenLightbox =
        confirmedImage && !streaming && openMediaLightbox
          ? ev => {
              ev.preventDefault();
              openMediaLightbox(Array.isArray(gallery) && gallery.length ? gallery : [mediaEntry], entryIdx);
            }
          : undefined;
      return h('span', { class: 'gdrive-media-card' }, [
        h(
          'a',
          {
            class: 'gdrive-thumb-wrap',
            href: urls.stream,
            target: '_blank',
            rel: 'noopener noreferrer',
            title: t('gdrivePreviewOriginal'),
            onClick: onOpenLightbox,
          },
          [
            h('img', {
              class: 'gdrive-thumb-img',
              src: urls.thumb,
              alt: displayTitle,
              loading: 'lazy',
              onError: ev => {
                const wrap = ev?.target?.parentElement;
                if (wrap) wrap.style.display = 'none';
              },
            }),
          ],
        ),
        h('span', { class: 'gdrive-card-bar' }, [
          h('span', { class: 'gdrive-card-meta' }, [
            h('span', { class: 'gdrive-card-title', title: displayTitle }, displayTitle),
            h('span', { class: 'gdrive-card-sub' }, t('gdriveRelaySub')),
          ]),
          h('span', { class: 'gdrive-card-actions' }, [
            h(
              'a',
              {
                class: 'gdrive-card-btn',
                href: urls.stream,
                target: '_blank',
                rel: 'noopener noreferrer',
                onClick: onOpenLightbox,
              },
              t('gdrivePreviewOriginal'),
            ),
            h(
              'a',
              {
                class: 'gdrive-card-btn primary',
                href: urls.download,
                target: '_blank',
                rel: 'noopener noreferrer',
              },
              t('gdriveDownloadOriginal'),
            ),
          ]),
        ]),
      ]);
    }

    function renderPhotoStackSummary(gallery) {
      if (!shouldUsePhotoStack(gallery) || !openMediaLightbox) return null;
      const layerCount = Math.min(3, gallery.length);
      const layers = [];
      for (let rev = layerCount - 1; rev >= 0; rev -= 1) {
        layers.push(
          h('span', { class: 'photo-stack-layer photo-stack-placeholder', 'data-layer': String(rev) }, [
            rev === 0
              ? h(
                  'svg',
                  {
                    viewBox: '0 0 24 24',
                    width: '18',
                    height: '18',
                    fill: 'none',
                    stroke: 'currentColor',
                    'stroke-width': '1.8',
                    'stroke-linecap': 'round',
                    'stroke-linejoin': 'round',
                    'aria-hidden': 'true',
                  },
                  [
                    h('rect', { x: '3', y: '5', width: '18', height: '14', rx: '2' }),
                    h('circle', { cx: '8.5', cy: '10', r: '1.5' }),
                    h('path', { d: 'm21 16-5-5-4 4-2-2-5 5' }),
                  ],
                )
              : null,
          ]),
        );
      }
      return h(
        'button',
        {
          type: 'button',
          class: 'photo-stack-deck',
          onClick: () => openMediaLightbox(gallery, 0),
        },
        [
          h('span', { class: 'photo-stack-cards', 'aria-hidden': 'true' }, layers),
          h('span', { class: 'photo-stack-caption' }, [
            h('strong', t('photoStackCountLabel', { count: gallery.length })),
            h('small', t('photoStackTapHint')),
          ]),
        ],
      );
    }

    function nodePlainText(node) {
      if (typeof node === 'string') return node;
      if (!node) return '';
      if (node.label) return String(node.label);
      if (Array.isArray(node.children)) return node.children.map(nodePlainText).join('');
      return '';
    }

    function detectHeadingTone(text) {
      if (/\bP[01]\b|高优先|紧急/i.test(text)) return 'p1';
      if (/进行中|已在待办/i.test(text)) return 'ok';
      if (/逾期|未录入|阻塞/i.test(text)) return 'warn';
      if (/\bP2\b|待开始|已排期/i.test(text)) return 'neutral';
      return null;
    }

    function detectRowTone(rowText, sectionTone) {
      const hasTodo = /TODO-\d{8}-\d{2,4}|\bP[0-3]\b|进行中|待开始|已排期|逾期|未录入|\u2705|\u274c/i.test(rowText);
      if (!hasTodo) return null;
      if (/\bP[01]\b|高优先/i.test(rowText) || sectionTone === 'p1') return 'p1';
      if (/进行中|已在待办|\u2705/i.test(rowText)) return 'ok';
      if (/已逾期|逾期|未录入|\u274c/i.test(rowText)) return 'warn';
      if (sectionTone === 'ok' || sectionTone === 'warn') return sectionTone;
      return 'neutral';
    }

    function renderTextWithPrio(str, inListOrTable) {
      if (!inListOrTable || typeof str !== 'string') return str;
      const m = /^(\s*)\[(P[0-3])(?:(\s*[·•]\s*[^\]]+))?\]\s*(.*)$/i.exec(str);
      if (m) {
        const prio = m[2].toUpperCase();
        const extra = m[3] || '';
        const isP1 = prio === 'P0' || prio === 'P1';
        return [
          h('span', { class: `md-tone-dot ${isP1 ? 'tone-p1' : 'tone-neutral'}`, 'aria-hidden': 'true' }),
          h('span', { class: `md-prio-tag ${isP1 ? 'prio-p1' : 'prio-p2'}` }, `${prio}${extra}`),
          m[4],
        ];
      }
      return str;
    }

    function renderNode(node, ctx = {}) {
      if (typeof node === 'string') return renderTextWithPrio(node, Boolean(ctx.inListOrTable));
      if (node.tag === 'reference' || node.tag === 'image-reference') {
        const label = node.label || node.url;
        if (node.href) {
          const gdriveId = extractGdriveFileId(node.href);
          if (gdriveId) {
            return renderGdriveCard(
              gdriveId,
              node.label || '',
              node.href,
              ctx.gallery || null,
              node.tag === 'image-reference',
              Boolean(ctx.streaming),
            );
          }
          return h(
            'a',
            { href: node.href, target: '_blank', rel: 'noopener noreferrer', referrerpolicy: 'no-referrer' },
            node.tag === 'image-reference' ? t('messageImageLink', { name: label }) : label,
          );
        }
        if (openFile) return h(DshArtifactLink, { path: node.url, label, messageSequence: props.messageSequence });
        return h('span', { class: 'message-file-reference', title: node.url }, [
          label,
          ' ',
          h('small', t('messageFileUnavailable')),
          ' ',
          h('code', node.url),
        ]);
      }
      if (node.tag === 'strong' && ctx.inListOrTable) {
        const txt = nodePlainText(node).trim();
        if (/^(?:原标)?截止|^已逾期|^逾期|^未录入/.test(txt)) {
          return h('strong', { class: 'md-tone-warn-text' }, node.children?.map(c => renderNode(c, ctx)));
        }
        if (/^已在待办|^进行中/.test(txt)) {
          return h('strong', { class: 'md-tone-ok-text' }, node.children?.map(c => renderNode(c, ctx)));
        }
      }
      if (node.tag === 'table-wrap') {
        const tableNode = node.children?.[0];
        if (tableNode && tableNode.tag === 'table') {
          const thead = tableNode.children?.find(c => c.tag === 'thead');
          const tbody = tableNode.children?.find(c => c.tag === 'tbody');
          const renderedThead = thead ? renderNode(thead, ctx) : null;
          const renderedTbody = tbody
            ? h(
                'tbody',
                null,
                (tbody.children || []).map(tr => {
                  const rowText = nodePlainText(tr);
                  const tone = detectRowTone(rowText, ctx.sectionTone);
                  const tds = (tr.children || []).map((td, colIdx) => {
                    const cellChildren = (td.children || []).map(c => renderNode(c, { ...ctx, inListOrTable: true }));
                    if (colIdx === 0 && tone) {
                      const firstTxt = nodePlainText(td).trim();
                      const wrapNowrap = /^TODO-\d{8}-\d{2,4}$/i.test(firstTxt);
                      return h(
                        'td',
                        null,
                        wrapNowrap
                          ? [h('span', { class: 'md-todo-cell' }, [h('span', { class: `md-tone-dot tone-${tone}`, 'aria-hidden': 'true' }), ...cellChildren])]
                          : [h('span', { class: `md-tone-dot tone-${tone}`, 'aria-hidden': 'true' }), ...cellChildren],
                      );
                    }
                    return h('td', null, cellChildren);
                  });
                  return h('tr', null, tds);
                }),
              )
            : null;
          return h(
            'div',
            { class: 'message-table-scroll', tabindex: 0, role: 'region', 'aria-label': t('messageTable') },
            [h('table', null, [renderedThead, renderedTbody].filter(Boolean))],
          );
        }
        return h(
          'div',
          { class: 'message-table-scroll', tabindex: 0, role: 'region', 'aria-label': t('messageTable') },
          node.children.map(c => renderNode(c, ctx)),
        );
      }
      if (node.tag === 'pre')
        return h('pre', { tabindex: 0, 'aria-label': t('messageCode') }, node.children.map(c => renderNode(c, ctx)));
      const childCtx = node.tag === 'li' ? { ...ctx, inListOrTable: true } : ctx;
      return h(
        node.tag,
        node.start === undefined ? null : { start: node.start },
        node.children?.map(c => renderNode(c, childCtx)),
      );
    }

    function renderMarkdownBlocks(blocks, gallery = null, streaming = false) {
      let sectionTone = null;
      return blocks.map(block => {
        const isBoldSectionLine =
          block.tag === 'p' &&
          Array.isArray(block.children) &&
          block.children.length === 1 &&
          typeof block.children[0] === 'object' &&
          block.children[0]?.tag === 'strong';
        if (/^h[1-6]$/.test(block.tag) || isBoldSectionLine) {
          const detected = detectHeadingTone(nodePlainText(block));
          if (/^h[1-6]$/.test(block.tag) || detected) {
            sectionTone = detected;
          }
          const renderedChildren = (block.children || []).map(c => renderNode(c, { sectionTone, gallery, streaming }));
          if (detected) {
            return h(block.tag, null, [h('span', { class: `md-tone-dot tone-${detected}`, 'aria-hidden': 'true' }), ...renderedChildren]);
          }
          return h(block.tag, null, renderedChildren);
        }
        return renderNode(block, { sectionTone, gallery, streaming });
      });
    }

    function collapseDetailsFromFooter(event) {
      const details = event?.currentTarget?.closest?.('details');
      if (!details) return;
      details.open = false;
      const rect = details.getBoundingClientRect?.();
      if (rect && rect.top < 0) {
        details.scrollIntoView?.({ behavior: 'smooth', block: 'nearest' });
      }
    }

    function renderCollapseFooter(labelKey = 'activityLogCollapseProcessBtn') {
      return h('div', { class: 'thinking-process-footer' }, [
        h(
          'button',
          {
            type: 'button',
            class: 'thinking-process-footer-btn',
            onClick: collapseDetailsFromFooter,
          },
          [
            h(
              'svg',
              {
                viewBox: '0 0 24 24',
                width: '13',
                height: '13',
                fill: 'none',
                stroke: 'currentColor',
                'stroke-width': '2',
                'stroke-linecap': 'round',
                'stroke-linejoin': 'round',
                'aria-hidden': 'true',
              },
              [h('path', { d: 'm18 15-6-6-6 6' })],
            ),
            h('span', t(labelKey)),
          ],
        ),
      ]);
    }

    function renderAuditBox(lines, keyIdx) {
      return h('details', { key: `audit-${keyIdx}`, class: 'thinking-process-box audit-checklist-box' }, [
        h('summary', { class: 'thinking-process-summary' }, [
          h('svg', { class: 'thinking-process-icon audit-icon', viewBox: '0 0 24 24', width: '13', height: '13', fill: 'none', stroke: 'currentColor', 'stroke-width': '2', 'stroke-linecap': 'round', 'stroke-linejoin': 'round', 'aria-hidden': 'true' }, [
          h('path', { d: 'M9 11l3 3L22 4' }),
          h('path', { d: 'M21 12v7a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h11' }),
        ]),
          h('span', { class: 'thinking-process-title' }, t('auditLogSummary', { count: lines.length })),
          h('span', { class: 'thinking-process-collapse-cue' }, t('activityLogCollapseBtn')),
        ]),
        h(
          'pre',
          { class: 'audit-checklist-pre', tabindex: 0, 'aria-label': t('auditLogSummary', { count: lines.length }) },
          [h('code', lines.join('\n'))],
        ),
        renderCollapseFooter(),
      ]);
    }

    function renderExecutionProcess(processSegments, keyIdx, openByDefault) {
      const allSteps = processSegments.filter(s => s.kind === 'steps').flatMap(s => s.steps);
      const naturalSummary = summarizeProcessSteps(allSteps, locale?.value || 'zh-CN', t);
      const label = naturalSummary || t('processExecutionSteps', { count: allSteps.length || processSegments.length });

      const items = [];
      for (let j = 0; j < processSegments.length; j += 1) {
        const p = processSegments[j];
        if (p.kind === 'steps') {
          items.push(
            h(
              'ul',
              { key: `p-steps-${j}`, class: 'thinking-process-list' },
              p.steps.map((st, sIdx) =>
                h('li', { key: sIdx, class: 'thinking-process-item' }, inlineMarkdown(st).map(renderNode)),
              ),
            ),
          );
        } else if (p.kind === 'text' && p.text) {
          items.push(
            h('p', { key: `p-text-${j}`, class: 'execution-scratchpad-text' }, p.text),
          );
        } else if (p.kind === 'audit' && p.lines) {
          items.push(renderAuditBox(p.lines, `p-${j}`));
        }
      }

      return h('details', { key: `proc-${keyIdx}`, class: 'thinking-process-box execution-process-box', open: openByDefault }, [
        h('summary', { class: 'thinking-process-summary' }, [
          h('span', { class: 'thinking-process-icon', 'aria-hidden': 'true' }, '⚙'),
          h('span', { class: 'thinking-process-title' }, label),
          h('span', { class: 'thinking-process-collapse-cue' }, t('activityLogCollapseBtn')),
        ]),
        h('div', { class: 'thinking-process-timeline' }, items),
        renderCollapseFooter(),
      ]);
    }

    function renderStepsBox(steps, openByDefault, keyIdx) {
      const naturalSummary = summarizeProcessSteps(steps, locale?.value || 'zh-CN', t);
      const label = naturalSummary || t('thinkingProcessCount', { count: steps.length });
      return h('details', { key: `steps-${keyIdx}`, class: 'thinking-process-box', open: openByDefault }, [
        h('summary', { class: 'thinking-process-summary' }, [
          h('span', { class: 'thinking-process-icon', 'aria-hidden': 'true' }, '⚙'),
          h('span', { class: 'thinking-process-title' }, label),
          h('span', { class: 'thinking-process-collapse-cue' }, t('activityLogCollapseBtn')),
        ]),
        h(
          'ul',
          { class: 'thinking-process-list' },
          steps.map((st, idx) =>
            h('li', { key: idx, class: 'thinking-process-item' }, inlineMarkdown(st).map(renderNode)),
          ),
        ),
        renderCollapseFooter(),
      ]);
    }

    return () => {
      if (props.plain) {
        if (!shouldCollapseUserMessage(props.content)) {
          return h('div', { class: 'message-body' }, props.content);
        }
        return h('div', { class: 'message-body user-collapsible-body' }, [
          h('div', { class: userExpanded.value ? 'user-msg-expanded' : 'user-msg-clamped' }, props.content),
          h(
            'button',
            {
              type: 'button',
              class: 'user-msg-expand-btn',
              'aria-expanded': userExpanded.value,
              onClick: () => {
                userExpanded.value = !userExpanded.value;
              },
            },
            t(userExpanded.value ? 'collapseMessageBtn' : 'expandMessageBtn'),
          ),
        ]);
      }

      const messageGallery = [];

      const segments = parseMessageSegments(props.content, props.thinkingSteps);
      const textSegments = segments.filter(s => s.kind === 'text');
      const totalBodyLen = textSegments.reduce(
        (acc, seg, idx) => acc + seg.text.length + (idx > 0 ? 2 : 0),
        0,
      );
      const hasAnyText = textSegments.length > 0;
      const activelyStreaming =
        isBrowser && props.stream && Number.isFinite(visibleLen.value) && visibleLen.value < totalBodyLen;
      const suppressLightbox = Boolean(activelyStreaming || props.liveStreaming);

      const children = [];

      if (activelyStreaming) {
        const rod = TERMINAL_ROD_FRAMES[rodIdx.value % TERMINAL_ROD_FRAMES.length];
        children.push(
          h('div', { class: 'streaming-output-bar', role: 'status', 'aria-live': 'polite' }, [
            h('span', { class: 'terminal-rod', 'aria-hidden': 'true' }, `[\u2060${rod}\u2060]`),
            h('span', { class: 'streaming-output-label' }, String(t('streamingOutputStatus')).replace(/\s*(?:…|\.{2,})\s*$/, '')),
            h('span', { class: 'terminal-dots', 'aria-hidden': 'true' }, [
              h('span', '.'),
              h('span', '.'),
              h('span', '.'),
            ]),
            h(
              'button',
              { type: 'button', class: 'streaming-skip-btn', onClick: finishStream },
              t('streamingSkipBtn'),
            ),
          ]),
        );
      }

      let rem = activelyStreaming ? visibleLen.value : Infinity;
      let cursorPlaced = false;

      const textIndices = [];
      const stepsIndices = [];
      for (let i = 0; i < segments.length; i += 1) {
        if (segments[i].kind === 'text') textIndices.push(i);
        else if (segments[i].kind === 'steps') stepsIndices.push(i);
      }
      const lastTextIdx = textIndices.length > 0 ? textIndices[textIndices.length - 1] : -1;
      const isMultiStepRun =
        stepsIndices.length > 1 || (stepsIndices.length === 1 && textIndices.length > 1 && stepsIndices[0] < lastTextIdx);

      if (isMultiStepRun && lastTextIdx > 0) {
        const processSegments = segments.slice(0, lastTextIdx);
        children.push(renderExecutionProcess(processSegments, 'main', false));
        for (let i = lastTextIdx; i < segments.length; i += 1) {
          const seg = segments[i];
          if (seg.kind === 'steps') {
            if (activelyStreaming && rem <= 0 && cursorPlaced) break;
            children.push(renderStepsBox(seg.steps, false, i));
          } else if (seg.kind === 'audit') {
            children.push(renderAuditBox(seg.lines, i));
          } else if (seg.kind === 'text' && seg.text) {
            if (activelyStreaming && rem <= 0) break;
            const shown =
              activelyStreaming && rem < seg.text.length ? seg.text.slice(0, Math.max(1, rem)) : seg.text;
            rem -= seg.text.length + 2;
            const mdNodes = renderMarkdownBlocks(parseMessageMarkdown(shown), messageGallery, suppressLightbox);
            if (activelyStreaming && !cursorPlaced && rem <= 0) {
              mdNodes.push(h('span', { class: 'streaming-cursor', 'aria-hidden': 'true' }, '▋'));
              cursorPlaced = true;
            }
            children.push(h('div', { key: `text-${i}`, class: 'message-markdown-content' }, mdNodes));
          }
        }
      } else {
        for (let i = 0; i < segments.length; i += 1) {
          const seg = segments[i];
          if (seg.kind === 'steps') {
            if (activelyStreaming && rem <= 0 && cursorPlaced) break;
            children.push(renderStepsBox(seg.steps, !hasAnyText && i === segments.length - 1, i));
          } else if (seg.kind === 'audit') {
            children.push(renderAuditBox(seg.lines, i));
          } else if (seg.kind === 'text' && seg.text) {
            if (activelyStreaming && rem <= 0) break;
            const shown =
              activelyStreaming && rem < seg.text.length ? seg.text.slice(0, Math.max(1, rem)) : seg.text;
            rem -= seg.text.length + 2;
            const mdNodes = renderMarkdownBlocks(parseMessageMarkdown(shown), messageGallery, suppressLightbox);
            if (activelyStreaming && !cursorPlaced && rem <= 0) {
              mdNodes.push(h('span', { class: 'streaming-cursor', 'aria-hidden': 'true' }, '▋'));
              cursorPlaced = true;
            }
            children.push(h('div', { key: `text-${i}`, class: 'message-markdown-content' }, mdNodes));
          }
        }
      }

      const stackDeck = !suppressLightbox ? renderPhotoStackSummary(messageGallery) : null;
      if (stackDeck) children.push(stackDeck);

      return h('div', { class: 'message-body message-markdown' }, children);
    };
  },
});
</script>
