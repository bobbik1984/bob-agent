from collections import deque
from contextlib import closing
from datetime import datetime
from urllib.parse import unquote
import hashlib, json, os, re, shutil, signal, sqlite3, subprocess, sys, time, uuid
from pathlib import Path

def _uri_to_path(uri):
    if not isinstance(uri, str) or not uri:
        return ''
    p = unquote(uri.removeprefix('file://')) if uri.startswith('file://') else uri
    if os.name == 'nt' and len(p) >= 3 and p[0] == '/' and p[2] == ':' and p[1].isalpha():
        p = p[1:]
    return p


def _augment_user_path(env=None):
    target = env if env is not None else os.environ.copy()
    home = Path.home()
    prefixes = [
        str(home / '.local/bin'),
        str(home / '.npm-global/bin'),
        str(home / '.cargo/bin'),
        str(home / '.grok/bin'),
    ]
    if os.name == 'nt':
        prefixes.extend([
            str(home / 'AppData/Local/Programs/OpenAI/Codex/bin'),
            str(home / 'AppData/Roaming/npm'),
        ])
    nvm_versions = home / '.nvm/versions/node'
    try:
        if nvm_versions.is_dir():
            for bin_dir in sorted(nvm_versions.glob('*/bin'), reverse=True):
                if bin_dir.is_dir():
                    prefixes.append(str(bin_dir))
    except OSError:
        pass
    existing = target.get('PATH', '')
    target['PATH'] = os.pathsep.join(prefixes) + (os.pathsep + existing if existing else '')
    return target

def _readonly_receipts_conn():
    dbp = Path.home() / '.local/share/bob-native/receipts.sqlite'
    if dbp.is_symlink() or not dbp.is_file():
        return None
    try:
        return sqlite3.connect(dbp.as_uri() + '?mode=ro', uri=True, timeout=1)
    except Exception:
        return None


GENERIC_ACP_SPECS = {
    'agy': {'label': 'AGY', 'executables': ('agy',), 'acp_args': ['acp', '--stdio']},
    'copilot': {'label': 'Copilot', 'executables': ('copilot',), 'acp_args': ['--acp', '--stdio']},
    'kimi': {'label': 'Kimi Code', 'executables': ('kimi',), 'acp_args': ['acp']},
    'qoder': {'label': 'Qoder', 'executables': ('qodercli', 'qoder'), 'acp_args': ['--acp']},
    'zcode': {'label': 'ZCode', 'executables': ('zcode', 'codebuddy'), 'acp_args': ['--acp']},
    'workbuddy': {'label': 'WorkBuddy', 'executables': ('workbuddy',), 'acp_args': ['--acp']},
    'goose': {'label': 'Goose', 'executables': ('goose',), 'acp_args': ['acp']},
}
GENERIC_ONLY_ACP_TOOLS = ('kimi', 'qoder', 'zcode', 'workbuddy', 'goose')
ALL_ACP_PREFIXES = tuple(f'{k}:' for k in GENERIC_ACP_SPECS)
ALL_NATIVE_PREFIXES = ('codex:', 'pi:', 'claude-jsonl:') + ALL_ACP_PREFIXES
ALL_APPROVAL_PREFIXES = ('claude-jsonl:', 'codex:') + ALL_ACP_PREFIXES


def _acp_tool_from_sid(sid):
    if not isinstance(sid, str) or ':' not in sid:
        return None
    prefix = sid.split(':', 1)[0]
    return prefix if prefix in GENERIC_ACP_SPECS else None


def _is_acp_session(sid):
    return _acp_tool_from_sid(sid) is not None


def _is_generic_acp_session(sid):
    return _acp_tool_from_sid(sid) in GENERIC_ONLY_ACP_TOOLS


def _resolve_acp_command(tool, env, model_override=None):
    spec = GENERIC_ACP_SPECS.get(tool)
    if not spec:
        return None, None
    exe = None
    for cand in spec['executables']:
        found = shutil.which(cand, path=env.get('PATH', ''))
        if found:
            exe = found
            break
    if not exe:
        return None, None
    cmd = [exe, *spec['acp_args']]
    if tool == 'copilot' and model_override:
        cmd.extend(['--model', model_override])
    return exe, cmd


def _record_acp_session(sid, harness, workspace, title=''):
    if not sid or not harness or not workspace:
        return
    try:
        with closing(_stream_db()) as db, db:
            db.execute(
                'INSERT INTO acp_sessions(session_id, harness, workspace, title, updated_at) VALUES(?,?,?,?,?) '
                'ON CONFLICT(session_id) DO UPDATE SET workspace=excluded.workspace, updated_at=excluded.updated_at, '
                'title=CASE WHEN excluded.title != "" THEN excluded.title ELSE acp_sessions.title END',
                (sid, harness, workspace, (title or '').strip()[:120], _now()),
            )
    except Exception:
        pass


def _lookup_acp_session_meta(sid):
    conn = _readonly_receipts_conn()
    if conn is None:
        return None
    try:
        with closing(conn):
            row = conn.execute(
                'SELECT harness, workspace, title, updated_at FROM acp_sessions WHERE session_id=?',
                (sid,),
            ).fetchone()
            if row:
                return {'harness': row[0], 'workspace': row[1], 'title': row[2], 'updated_at': row[3]}
    except Exception:
        pass
    return None


def discover_generic_acp(harnesses=None, limit=40):
    allow = set(harnesses) if harnesses else set(GENERIC_ONLY_ACP_TOOLS)
    conn = _readonly_receipts_conn()
    if conn is None:
        return []
    out = []
    try:
        with closing(conn):
            rows = conn.execute(
                'SELECT session_id, harness, workspace, title, updated_at FROM acp_sessions ORDER BY updated_at DESC LIMIT ?',
                (limit,),
            ).fetchall()
            for sid, harness, ws, title, uat in rows:
                if harness not in GENERIC_ONLY_ACP_TOOLS or harness not in allow:
                    continue
                raw = sid.split(':', 1)[1] if ':' in sid else sid
                label = GENERIC_ACP_SPECS.get(harness, {}).get('label', harness.upper())
                wn = Path(ws).name if ws else harness
                t_clean = (title or f'{label} session').strip()
                out.append(_mk_row(
                    sid, raw, harness, label, f'{harness}_acp',
                    t_clean, ws or wn, uat or _now(), 1, 'idle', True, t_clean, ''
                ))
    except Exception:
        pass
    return out

def _active_agy_supervisors():
    conn = _readonly_receipts_conn()
    if conn is None:
        return set()
    try:
        with closing(conn) as db:
            tbls = {r[0] for r in db.execute("SELECT name FROM sqlite_master WHERE type='table'").fetchall()}
            if 'agy_supervisors' not in tbls:
                return set()
            rows = db.execute('SELECT session, token, pid FROM agy_supervisors').fetchall()
            return {r[0] for r in rows if _agy_process_owned(r[2], r[1], r[0])}
    except Exception:
        return set()

def _sessions_with_bob_streams():
    conn = _readonly_receipts_conn()
    if conn is None:
        return set()
    try:
        with closing(conn) as db:
            tbls = {r[0] for r in db.execute("SELECT name FROM sqlite_master WHERE type='table'").fetchall()}
            if 'requests' not in tbls:
                return set()
            return {r[0] for r in db.execute('SELECT DISTINCT session FROM requests').fetchall() if r and r[0]}
    except Exception:
        return set()


def _collect_live_session_states():
    """Fast read-only snapshot of per-session live states ('running' | 'waiting' | 'error') from receipts.sqlite."""
    conn = _readonly_receipts_conn()
    if conn is None:
        return {}
    now_ms = _now()
    states = {}
    seen_latest = set()
    prefix_map = {
        'claude': 'claude-jsonl', 'grok': 'grok', 'codex': 'codex', 'agy': 'agy',
        'pi': 'pi', 'copilot': 'copilot', 'kimi': 'kimi', 'qoder': 'qoder',
        'zcode': 'zcode', 'workbuddy': 'workbuddy', 'goose': 'goose',
    }
    try:
        with closing(conn) as db:
            tbls = {r[0] for r in db.execute("SELECT name FROM sqlite_master WHERE type='table'").fetchall()}
            if 'requests' not in tbls:
                return {}
            for sid, raw_body in db.execute('SELECT session, body FROM requests ORDER BY rowid DESC LIMIT 250').fetchall():
                if not sid:
                    continue
                body = _j(raw_body)
                if not isinstance(body, dict):
                    continue
                keys = [sid]
                native_sid = str(body.get('native_session_id') or '').strip()
                setup_harness = str(body.get('setup_harness') or '').strip().lower()
                if native_sid and sid.startswith('setup:') and setup_harness in prefix_map:
                    mapped = f"{prefix_map[setup_harness]}:{native_sid}"
                    if mapped not in keys:
                        keys.append(mapped)
                for k in keys:
                    if k in seen_latest:
                        continue
                    seen_latest.add(k)
                    st = str(body.get('execution_status') or '').strip().lower()
                    pid = body.get('pid')
                    started_at = int(body.get('started_at') or 0)
                    ended_at = int(body.get('ended_at') or started_at or 0)
                    if st in ('accepted', 'running'):
                        alive = bool(pid and _pid_alive(pid))
                        fresh_start = bool(started_at and (now_ms - started_at) < 30_000)
                        if alive or fresh_start:
                            states[k] = {'state': 'running', 'reason': ''}
                    elif st in ('error', 'unknown'):
                        if ended_at and (now_ms - ended_at) < 1_200_000:
                            states[k] = {'state': 'error', 'reason': str(body.get('error_code') or st)}
            if 'native_permissions' in tbls:
                for sid, raw_body in db.execute('SELECT session, body FROM native_permissions').fetchall():
                    if not sid:
                        continue
                    entry = _j(raw_body)
                    if not isinstance(entry, dict):
                        continue
                    if entry.get('status') != 'pending':
                        continue
                    exp = int(entry.get('expires_at') or 0)
                    if exp and now_ms >= exp:
                        continue
                    if states.get(sid, {}).get('state') == 'running':
                        states[sid] = {'state': 'waiting', 'reason': str(entry.get('title') or 'approval')}
    except Exception:
        pass
    return states

MAX_ROWS = 200
REQUIRED = {'conversation_id', 'title', 'workspace_uris', 'last_modified_time', 'step_count', 'status'}
SKIP_TYPES = (
    '"file-history-snapshot"', '"api-request"', '"cost-state"', '"system"',
    '"attachment"', '"bridge-session"', '"permission-mode"', '"atis-latch"',
    '"session-owner"', '"tools-used"', '"mode"'
)
_now = lambda: int(time.time() * 1000)

def _j(s):
    try:
        return json.loads(s)
    except Exception:
        return {}

def _mk_row(rid, sid, h, lbl, kind, title, ws, ts, steps=1, st='completed', res=False, fp='', ls=''):
    return {
        'id': rid, 'nativeSessionId': sid, 'harness': h, 'toolLabel': lbl,
        'sourceKind': kind, 'title': title, 'workspaceUris': [ws], 'updatedAt': ts,
        'stepCount': max(steps, 1), 'nativeStatus': st or 'completed',
        'firstPrompt': (fp or '')[:120], 'lastSnippet': (ls or '')[:120],
        'localHistoryPresent': True, 'historyReadable': True, 'historyReason': None,
        'resumeVerified': res,
    }

def discover(data_dir, limit=100):
    if isinstance(limit, bool) or not isinstance(limit, int) or not 1 <= limit <= MAX_ROWS:
        raise ValueError('AGY_INDEX_LIMIT_INVALID')
    root = Path(data_dir).resolve(strict=True)
    idx = root / 'conversation_summaries.db'
    if idx.is_symlink() or not idx.is_file():
        raise ValueError('AGY_INDEX_UNAVAILABLE')
    with closing(sqlite3.connect(idx.as_uri() + '?mode=ro', uri=True, timeout=2)) as db:
        db.execute('PRAGMA query_only=ON')
        b = [0]
        db.set_progress_handler(lambda: (b.__setitem__(0, b[0] + 1) or b[0] > 2000), 1000)
        cols = {r[1] for r in db.execute('PRAGMA table_info(conversation_summaries)')}
        if not REQUIRED <= cols:
            raise ValueError('AGY_INDEX_SCHEMA_UNSUPPORTED')
        pred = "WHERE COALESCE(parent_conversation_id,'')=''" if 'parent_conversation_id' in cols else ''
        prev_col = "substr(preview,1,240)" if 'preview' in cols else "''"
        wait_col = "COALESCE(has_waiting_steps,0)" if 'has_waiting_steps' in cols else "0"
        rows = db.execute(
            'SELECT conversation_id,substr(title,1,512),substr(workspace_uris,1,16385),'
            'last_modified_time,step_count,status,' + prev_col + ',' + wait_col + ' FROM conversation_summaries ' + pred +
            ' ORDER BY last_modified_time DESC,conversation_id LIMIT ?', (limit + 1,)
        ).fetchall()
    active_sups = _active_agy_supervisors()
    streamed_sids = _sessions_with_bob_streams()
    out = []
    for sid, title, enc, mod, cnt, st, prev, has_wait in rows[:limit]:
        try:
            if str(uuid.UUID(sid)) != sid:
                raise ValueError()
            uris = json.loads(enc) if enc and str(enc).strip() else []
            if not isinstance(uris, list) or len(uris) > 32 or any(not isinstance(u, str) for u in uris):
                raise ValueError()
        except (ValueError, TypeError, AttributeError):
            raise ValueError('AGY_INDEX_ROW_INVALID') from None
        h = root / 'conversations' / (sid + '.db')
        tr_full = root / 'brain' / sid / '.system_generated' / 'logs' / 'transcript_full.jsonl'
        tr_comp = root / 'brain' / sid / '.system_generated' / 'logs' / 'transcript.jsonl'
        has_tr = (tr_full.is_file() and not tr_full.is_symlink()) or (tr_comp.is_file() and not tr_comp.is_symlink())
        loc = has_tr or (h.is_file() and not h.is_symlink() and h.resolve().is_relative_to(root))
        full_sid = f'agy:{sid}'
        has_bob_stream = full_sid in streamed_sids
        readable = bool(has_tr or has_bob_stream)
        st_upper = str(st or '').upper()
        is_db_running = st_upper in ('RUNNING', 'CASCADE_RUN_STATUS_RUNNING')
        ext_live_state = ''
        ext_live_reason = ''
        if (bool(has_wait) or is_db_running) and full_sid not in active_sups:
            holder = _safe_agy_holder(full_sid, str(root))
            if holder.get('waiting_approval'):
                ext_live_state = 'waiting'
                ext_live_reason = str(holder.get('waiting_tool') or 'approval')
            elif holder.get('busy'):
                ext_live_state = 'running'
        cli_interrupted = bool(is_db_running and full_sid not in active_sups and not ext_live_state)
        resumable = bool(has_tr or loc or uris or has_bob_stream)
        prev_clean = _clean(prev) if prev else ''
        eff_title = title if (title and str(title).strip()) else (prev_clean or title)
        fp, ls = prev_clean, ''
        if has_tr:
            tf = tr_full if (tr_full.is_file() and not tr_full.is_symlink()) else tr_comp
            fp_tr, ls_tr = _seek_digest(tf, 'agy')
            fp = fp_tr or fp
            ls = ls_tr or ls
        item_row = {
            'id': full_sid, 'nativeSessionId': sid, 'harness': 'agy', 'toolLabel': 'AGY',
            'title': eff_title, 'workspaceUris': uris,
            'updatedAt': mod, 'stepCount': cnt, 'nativeStatus': st, 'sourceKind': 'agy_index',
            'firstPrompt': (fp or '')[:120], 'lastSnippet': (ls or '')[:120],
            'localHistoryPresent': loc, 'historyReadable': readable,
            'historyReason': None if readable else ('AGY_HISTORY_CODEC_UNSUPPORTED' if loc else 'AGY_HISTORY_NOT_LOCAL'),
            'cliInterrupted': cli_interrupted, 'resumable': resumable,
            'resumeVerified': readable, 'bobInitiated': has_bob_stream,
        }
        if ext_live_state:
            item_row['liveState'] = ext_live_state
            item_row['running'] = (ext_live_state == 'running')
            item_row['waitingApproval'] = (ext_live_state == 'waiting')
            if ext_live_reason:
                item_row['liveError'] = ext_live_reason
        out.append(item_row)
    return {'schemaVersion': 1, 'sessions': out, 'hasMore': len(rows) > limit,
            'authentication': 'unverified', 'source': 'local_readonly_index'}

def _ts(v, fb=0):
    if isinstance(v, (int, float)):
        return int(v * 1000) if 0 < v < 1e11 else int(v)
    if isinstance(v, str) and v.strip():
        try:
            return int(datetime.fromisoformat(v.strip().replace('Z', '+00:00')).timestamp() * 1000)
        except Exception:
            pass
    return fb

def _clean(text, fb=''):
    if not text:
        return fb
    t = re.sub(r'<(?:environment_context|skills_instructions|plugins_instructions)>[\s\S]*?</(?:environment_context|skills_instructions|plugins_instructions)>', ' ', str(text))
    t = re.sub(r'<[^>]+>|END_TIME=\$\(date[^\n]*\n?|DURATION=\$\(\([^\n]*\n?|echo\s+"=== TURN[^\n]*\n?|git status --short\s*', ' ', t)
    for ln in t.splitlines():
        s = ln.strip().lstrip('?#*- ')
        if len(s) >= 3 and not s.startswith(('Project conversation context', 'Current request:', 'Recent messages:', '/', '---', '```')) and s.count('?') <= len(s) * 0.35:
            return s[:110]
    return fb

def _iter_jsonl(f, max_lines=0):
    try:
        with open(f, 'r', encoding='utf-8', errors='replace') as fp:
            for i, ln in enumerate(fp):
                if max_lines and i > max_lines:
                    break
                h = ln[:160]
                if any(k in h for k in SKIP_TYPES):
                    continue
                if len(ln) > 65536 and ('"tool_result"' in ln[:600] or '"base64"' in ln[:1200] or '"type":"user"' in h):
                    continue
                o = _j(ln)
                if isinstance(o, dict) and o:
                    yield i, o
    except OSError:
        return

def _seek_digest(f, harness):
    fp, ls = '', ''
    try:
        sz = f.stat().st_size
        with open(f, 'rb') as fh:
            head_b = fh.read(24576)
            tail_b = b''
            if sz > 24576:
                fh.seek(max(24576, sz - 32768))
                tail_b = fh.read(32768)
        lines = head_b.decode('utf-8', errors='replace').splitlines()
        if tail_b:
            t_lines = tail_b.decode('utf-8', errors='replace').splitlines()
            lines.extend(t_lines[1:] if len(t_lines) > 1 else t_lines)
        for ln in lines:
            if not ln or len(ln) > 65536 or any(k in ln[:160] for k in SKIP_TYPES):
                continue
            o = _j(ln)
            if not isinstance(o, dict) or not o:
                continue
            if harness == 'agy':
                tp = o.get('type')
                if tp == 'USER_INPUT':
                    c = str(o.get('content') or '')
                    m = re.search(r'<USER_REQUEST>\s*([\s\S]*?)\s*</USER_REQUEST>', c)
                    u = _clean(m.group(1) if m else c)
                    if u:
                        fp = fp or u
                        ls = u
                elif tp == 'PLANNER_RESPONSE':
                    a = _clean(o.get('content') or o.get('thinking') or '')
                    if a:
                        ls = a
            elif harness == 'claude':
                if o.get('isMeta') or o.get('isSidechain'):
                    continue
                t = o.get('type')
                msg = o.get('message') if isinstance(o.get('message'), dict) else {}
                c = msg.get('content')
                if t == 'user':
                    u = c if isinstance(c, str) else '\n'.join(b.get('text', '') for b in c if isinstance(b, dict) and b.get('type') == 'text') if isinstance(c, list) else ''
                    if '<command-name>' not in u and '<local-command' not in u:
                        cl = _clean(u)
                        if cl and cl != 'ping':
                            fp = fp or cl
                            ls = cl
                elif t == 'assistant' and isinstance(c, list):
                    a = _clean('\n'.join(b.get('text', '') for b in c if isinstance(b, dict) and b.get('type') == 'text'))
                    if a:
                        ls = a
            elif harness == 'pi':
                if o.get('type') == 'message':
                    m = o.get('message') if isinstance(o.get('message'), dict) else {}
                    txt = _clean('\n'.join(p.get('text', '') for p in (m.get('content') or []) if isinstance(p, dict) and p.get('type') == 'text'))
                    if txt:
                        if m.get('role') == 'user':
                            fp = fp or txt
                        ls = txt
            elif harness == 'codex':
                if o.get('type') == 'response_item':
                    p = o.get('payload') if isinstance(o.get('payload'), dict) else {}
                    c = p.get('content')
                    raw_t = '\n'.join(x.get('text', '') for x in c if isinstance(x, dict)) if isinstance(c, list) else str(c or '')
                    if '<environment_context>' not in raw_t and 'The following is the Codex agent history added since your last approval assessment' not in raw_t:
                        txt = _clean(raw_t)
                        if txt:
                            if p.get('role') == 'user':
                                fp = fp or txt
                            ls = txt
    except OSError:
        pass
    return fp[:110], ls[:110]

def _is_generic_home_dir(path_str):
    if not path_str:
        return True
    norm = str(path_str).rstrip('/\\')
    if not norm:
        return True
    try:
        if norm == str(Path.home()).rstrip('/\\'):
            return True
    except Exception:
        pass
    return bool(re.match(r'^/(?:home|Users)/[^/]+$', norm))

def discover_claude(d, limit=30):
    pr = Path(d) / 'projects' if d else None
    if not pr or not pr.is_dir():
        return []
    out = []
    for f in sorted(pr.glob('*/*.jsonl'), key=lambda p: p.stat().st_mtime, reverse=True)[:limit]:
        if '-tmp-bob-claude-probe' in str(f):
            continue
        sid, ms, title, cwd, cnt = f.stem, int(f.stat().st_mtime * 1000), None, None, 0
        for i, o in _iter_jsonl(f, 250):
            if title and cwd and i > 60:
                break
            if o.get('cwd') and _is_generic_home_dir(cwd):
                cwd = o['cwd']
            t = o.get('type')
            if t == 'ai-title' and o.get('aiTitle'):
                title = _clean(o['aiTitle']) or title
            elif t == 'queue-operation' and o.get('operation') == 'enqueue' and o.get('content') and not title:
                title = _clean(o['content'])
            elif t == 'user' and not o.get('isMeta'):
                c = (o.get('message') or {}).get('content') if isinstance(o.get('message'), dict) else None
                if isinstance(c, str) and '<command-name>' not in c and '<local-command' not in c:
                    cnt += 1
                    title = title or _clean(c)
            elif t == 'assistant':
                cnt += 1
        ws = cwd or str(f.parent.name)
        fp, ls = _seek_digest(f, 'claude')
        out.append(_mk_row(f'claude-jsonl:{sid}', sid, 'claude', 'Claude', 'claude_native',
                           title or fp or f'Claude · {Path(ws).name} ({sid[:8]})', ws, ms, cnt, 'completed', True, fp, ls))
    return out

def _extract_grok_user_text(content):
    raw = ''
    if isinstance(content, str):
        raw = content
    elif isinstance(content, list):
        parts = [str(b.get('text') or '') for b in content if isinstance(b, dict) and b.get('type') == 'text']
        raw = '\n'.join(p for p in parts if p)
    m = re.search(r'<user_query>\s*([\s\S]*?)\s*</user_query>', raw)
    if m:
        return m.group(1).strip()
    if raw.lstrip().startswith(('<user_info>', '<system-reminder>', '<rules>')):
        return ''
    return raw.strip()

def _grok_session_cwd(session_file):
    try:
        enc = session_file.parent.parent.name
        if enc:
            dec = unquote(enc)
            if dec:
                return dec
    except Exception:
        pass
    return ''

def discover_grok(d, limit=30):
    sr = (Path(d) / 'sessions') if d else (Path.home() / '.grok' / 'sessions')
    if not sr.is_dir():
        return []
    out = []
    for f in sorted(sr.glob('*/*/chat_history.jsonl'), key=lambda p: p.stat().st_mtime, reverse=True)[:limit]:
        sid = f.parent.name
        if not re.fullmatch(r'[a-zA-Z0-9-]{8,80}', sid):
            continue
        ws = _grok_session_cwd(f)
        if _is_automated_scratch_cwd(ws):
            continue
        ms = int(f.stat().st_mtime * 1000)
        title, fp, ls, cnt = None, '', '', 0
        for _, o in _iter_jsonl(f, 300):
            t = o.get('type')
            if t == 'user' and 'prompt_index' in o and not o.get('synthetic_reason'):
                utxt = _extract_grok_user_text(o.get('content'))
                if utxt:
                    cnt += 1
                    if not fp:
                        fp = _clean(utxt)
                    if not title:
                        title = _clean(utxt)
            elif t == 'assistant':
                atxt = o.get('content')
                if isinstance(atxt, list):
                    atxt = '\n'.join(str(b.get('text') or '') for b in atxt if isinstance(b, dict) and b.get('type') == 'text')
                if isinstance(atxt, str) and atxt.strip():
                    cnt += 1
                    ls = _clean(atxt)
        if cnt == 0:
            continue
        out.append(_mk_row(f'grok:{sid}', sid, 'grok', 'Grok', 'grok_native',
                           title or fp or f'Grok · {Path(ws).name if ws else sid[:8]}', ws, ms, cnt, 'completed', True, fp, ls))
    return out

def discover_pi(d, limit=30):
    r = Path(d) if d else None
    if not r or not r.is_dir():
        return []
    out = []
    for f in sorted(r.glob('**/*.jsonl'), key=lambda p: p.stat().st_mtime, reverse=True)[:limit]:
        ms, sid, cwd, title, cnt = int(f.stat().st_mtime * 1000), f.stem.split('_')[-1], '', None, 0
        for i, o in _iter_jsonl(f, 250):
            if i > 200 and title and cwd:
                break
            if o.get('type') == 'session':
                sid, cwd = o.get('id') or sid, o.get('cwd') or cwd
            elif o.get('type') == 'message':
                cnt += 1
                m = o.get('message', {})
                if m.get('role') in ('user', 'assistant') and not title:
                    txt = '\n'.join(p.get('text', '') for p in m.get('content', []) if isinstance(p, dict) and p.get('type') == 'text')
                    title = _clean(txt) or title
        wn = Path(cwd).name if cwd else f.parent.name.strip('-')
        fp, ls = _seek_digest(f, 'pi')
        out.append(_mk_row(f'pi:{sid}', sid, 'pi', 'Pi', 'pi_native',
                           title or fp or f'Pi · {wn} ({sid[:8]})', cwd or wn, ms, cnt, 'completed', False, fp, ls))
    return out

def _copilot_workspace_meta(ws_file):
    meta = {}
    try:
        for line in ws_file.read_text(encoding='utf-8', errors='replace').splitlines():
            if ':' not in line:
                continue
            k, v = line.split(':', 1)
            meta[k.strip()] = v.strip().strip('"').strip("'")
    except OSError:
        pass
    return meta

def discover_copilot(d, limit=30):
    sr = (Path(d) / 'session-state') if d else None
    if not sr or not sr.is_dir():
        return []
    out = []
    dirs = [p for p in sr.iterdir() if p.is_dir() and not p.name.startswith('.')]
    for sdir in sorted(dirs, key=lambda p: p.stat().st_mtime, reverse=True)[:limit]:
        ws_file = sdir / 'workspace.yaml'
        ev_file = sdir / 'events.jsonl'
        if not ws_file.is_file() and not ev_file.is_file():
            continue
        meta = _copilot_workspace_meta(ws_file) if ws_file.is_file() else {}
        sid = meta.get('id') or sdir.name
        cwd = meta.get('cwd') or ''
        title = _clean(meta.get('summary') or '')
        ms = _ts(meta.get('updated_at') or meta.get('created_at'), int(sdir.stat().st_mtime * 1000))
        cnt, fp, ls = 0, '', ''
        if ev_file.is_file():
            ms = max(ms, int(ev_file.stat().st_mtime * 1000))
            for _, o in _iter_jsonl(ev_file, 200):
                tp = o.get('type')
                data = o.get('data') if isinstance(o.get('data'), dict) else {}
                if tp == 'user.message':
                    cnt += 1
                    txt = _clean(data.get('content') or '')
                    if txt and not fp:
                        fp = txt
                    if txt and not title:
                        title = txt
                elif tp == 'assistant.message':
                    cnt += 1
                    txt = _clean(data.get('content') or '')
                    if txt:
                        ls = txt
        wn = Path(cwd).name if cwd else 'copilot'
        out.append(_mk_row(f'copilot:{sid}', sid, 'copilot', 'Copilot', 'copilot_native',
                           title or fp or f'Copilot · {wn} ({sid[:8]})', cwd or wn, ms, max(cnt, 1), 'completed', False, fp, ls))
    return out

def _is_automated_scratch_cwd(cwd):
    norm = str(cwd or '').replace('\\', '/').lower()
    if not norm:
        return False
    return '/intake_runs/' in norm or norm.endswith('/intake_runs') or '/verification-workspaces/' in norm or norm.endswith('/verification-workspaces')

def _iter_jsonl_windowed(f, max_tail_bytes=8 * 1024 * 1024, head_bytes=65536):
    try:
        sz = f.stat().st_size
    except OSError:
        return
    if sz <= max_tail_bytes:
        yield from _iter_jsonl(f)
        return
    try:
        with open(f, 'rb') as fp:
            head_raw = fp.read(head_bytes)
            head_lines = head_raw.decode('utf-8', errors='replace').splitlines()
            if sz > head_bytes and head_lines:
                head_lines = head_lines[:-1]
            for i, ln in enumerate(head_lines):
                if i >= 10 and '"session_meta"' not in ln[:160] and '"type":"session"' not in ln[:160] and '"type": "session"' not in ln[:160]:
                    continue
                h = ln[:160]
                if any(k in h for k in SKIP_TYPES):
                    continue
                o = _j(ln)
                if isinstance(o, dict) and o:
                    if i < 10 or o.get('type') in ('session_meta', 'session'):
                        yield i, o
            tail_start = max(head_bytes, sz - max_tail_bytes)
            fp.seek(tail_start)
            fp.readline()  # discard partial line at seek boundary
            idx = 1000000
            for raw_ln in fp:
                ln = raw_ln.decode('utf-8', errors='replace')
                h = ln[:160]
                if any(k in h for k in SKIP_TYPES):
                    continue
                if len(ln) > 65536 and ('"tool_result"' in ln[:600] or '"base64"' in ln[:1200] or '"type":"user"' in h):
                    continue
                o = _j(ln)
                if isinstance(o, dict) and o:
                    yield idx, o
                    idx += 1
    except OSError:
        return

def _is_internal_codex_thread(payload):
    if not isinstance(payload, dict):
        return False
    ts = str(payload.get('thread_source') or '').strip().lower()
    if ts in ('guardian_review', 'subagent', 'review', 'compaction'):
        return True
    src = payload.get('source')
    if isinstance(src, dict) and 'subagent' in src:
        return True
    if isinstance(src, str) and src.strip().lower() in ('guardian_review', 'subagent'):
        return True
    return False

def discover_codex(d, limit=30):
    sr = (Path(d) / 'sessions') if d else None
    if not sr or not sr.is_dir():
        return []
    out, seen_sids = [], set()
    for f in sorted(sr.glob('**/*.jsonl'), key=lambda p: p.stat().st_mtime, reverse=True):
        if len(out) >= limit:
            break
        ms, sid, cwd, guard, ut, at, cnt = int(f.stat().st_mtime * 1000), None, '', False, None, None, 0
        for _, o in _iter_jsonl(f, 120):
            if o.get('type') == 'session_meta':
                p = o.get('payload', {})
                sid, cwd = p.get('id') or p.get('session_id'), p.get('cwd') or ''
                guard = guard or _is_internal_codex_thread(p)
            elif o.get('type') == 'response_item':
                cnt += 1
                p = o.get('payload', {})
                c = p.get('content')
                txt = '\n'.join(x.get('text', '') for x in c if isinstance(x, dict)) if isinstance(c, list) else str(c or '')
                if p.get('role') == 'user' and '<environment_context>' not in txt and 'The following is the Codex agent history added since your last approval assessment' not in txt and not ut:
                    ut = _clean(txt)
                elif p.get('role') == 'assistant' and not at:
                    at = _clean(txt)
        if guard or _is_automated_scratch_cwd(cwd):
            continue
        if not sid:
            m = re.search(r'([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})', f.name)
            sid = m.group(1) if m else f.stem
        if sid in seen_sids:
            continue
        fp, ls = _seek_digest(f, 'codex')
        u_prompt = ut or fp or ''
        if _is_generic_home_dir(cwd) and u_prompt:
            pm = re.search(r'(/(?:home|Users)/[A-Za-z0-9_.-]+/[A-Za-z0-9_./-]+)', u_prompt)
            if pm:
                cwd = pm.group(1).rstrip('.,;:)')
        seen_sids.add(sid)
        wn = Path(cwd).name if cwd else 'codex'
        out.append(_mk_row(f'codex:{sid}', sid, 'codex', 'Codex', 'codex_native',
                           ut or fp or at or f'Codex · {wn}', cwd or str(f.parent), ms, max(cnt, 1), 'completed', False, fp or ut, ls or at))
    return out

def discover_control_plane(dbs, harnesses=None, limit=40):
    if not dbs:
        return []
    allow = set(harnesses or ['dsh', 'pi', 'codex', 'agy'])
    lmap = {'dsh': 'DSH', 'pi': 'Pi', 'codex': 'Codex', 'agy': 'AGY', 'claude': 'Claude', 'copilot': 'Copilot',
            'kimi': 'Kimi Code', 'qoder': 'Qoder', 'zcode': 'ZCode', 'workbuddy': 'WorkBuddy', 'goose': 'Goose'}
    seen, out = set(), []
    for dbp in dbs:
        p = Path(dbp)
        if not p.is_file():
            continue
        try:
            with closing(sqlite3.connect(p.as_uri() + '?mode=ro', uri=True, timeout=2)) as conn:
                conn.execute('PRAGMA query_only=ON')
                rows = conn.execute(
                    "SELECT e.agent_type, t.id, t.title, t.status, t.updated_at, COALESCE(w.path, ''), COALESCE(p.name, '') "
                    "FROM executions e JOIN tasks t ON t.id = e.task_id LEFT JOIN workspaces w ON w.id = e.workspace_id "
                    "LEFT JOIN projects p ON p.id = t.project_id WHERE e.agent_type IN ('dsh','pi','codex','agy','claude') "
                    "AND COALESCE(w.path, '') NOT LIKE '/home/bobbik/%' ORDER BY t.updated_at DESC LIMIT 120"
                ).fetchall()
        except Exception:
            continue
        for at, tid, title, st, uat, wp, pn in rows:
            if at not in allow or (at, tid) in seen or (title and '自动测试，非人工验收' in title):
                continue
            seen.add((at, tid))
            t_clean = (title or pn or tid).strip()
            out.append(_mk_row(f'cp:{at}:{tid}', tid, at, lmap.get(at, at.upper()),
                               f'{at}_control_plane', t_clean, wp or pn or 'vps3', uat, 1, st, False, t_clean, ''))
            if len(out) >= limit:
                break
    return out

def _is_opt_runtime_session(item):
    if not isinstance(item, dict) or item.get('bobInitiated'):
        return False
    for u in (item.get('workspaceUris') or []):
        p = _uri_to_path(str(u or '')).replace('\\', '/').rstrip('/')
        if p == '/opt' or p.startswith('/opt/'):
            return True
    txt = f"{item.get('title') or ''} {item.get('firstPrompt') or ''}"
    if '硅基先知' in txt and '赛马竞技场' in txt:
        return True
    return False

def discover_multi(cfg):
    s = []
    if cfg.get('agyDataDir'):
        try:
            raw_agy = discover(cfg['agyDataDir'], min(MAX_ROWS, int(cfg.get('limit', 120)))).get('sessions', [])
            for item in raw_agy:
                if item.get('stepCount', 0) == 0 and not (item.get('title') or '').strip():
                    continue
                if _is_opt_runtime_session(item):
                    continue
                s.append(item)
                if len(s) >= 45:
                    break
        except Exception:
            pass
    for extra in (
        discover_claude(cfg.get('claudeDataDir')),
        discover_grok(cfg.get('grokDataDir')),
        discover_pi(cfg.get('piDataDir')),
        discover_codex(cfg.get('codexDataDir')),
        discover_copilot(cfg.get('copilotDataDir')),
        discover_generic_acp(cfg.get('harnesses')),
        discover_control_plane(cfg.get('controlPlaneDbs'), cfg.get('harnesses')),
    ):
        s.extend(x for x in extra if not _is_opt_runtime_session(x))
    live_states = _collect_live_session_states()
    if live_states:
        for item in s:
            sid = str(item.get('id') or '').strip()
            if not sid and item.get('nativeSessionId'):
                sid = f"agy:{item['nativeSessionId']}"
            ls_info = live_states.get(sid)
            if not ls_info:
                continue
            st = ls_info.get('state') or ''
            existing = str(item.get('liveState') or '')
            # Live waiting/running from Bob receipts overrides idle/stale; keep external waiting if Bob has no active waiting
            chosen = st if st in ('waiting', 'running') else (existing or st)
            if chosen:
                item['liveState'] = chosen
                item['running'] = (chosen == 'running')
                item['waitingApproval'] = (chosen == 'waiting')
                item['hasError'] = (chosen == 'error')
                if ls_info.get('reason') and chosen in ('error', 'waiting'):
                    item['liveError'] = ls_info['reason']
    return {'schemaVersion': 1, 'sessions': s, 'hasMore': False, 'authentication': 'unverified', 'source': 'local_readonly_index'}

def _tstep(name, d):
    c = ' '.join(str(d or '').split())
    return f'`[Tool: {name}]` {c[:177] + "..." if len(c) > 180 else c}' if c else f'`[Tool: {name}]`'

def _tool_result_step(name, output):
    # Preserve returned evidence, without inferring success from arbitrary text.
    if isinstance(output,list):
        text=' '.join(str(x.get('text') or '') for x in output if isinstance(x,dict))
    elif isinstance(output,dict):
        text=json.dumps(output,ensure_ascii=False)
    else:text=str(output or '')
    text=' '.join(text.split()).replace('`',"'")
    name=' '.join(str(name).split()).replace('`',"'")[:80]
    return f'`[ToolResult: {name}]` '+(text[:597]+'...' if len(text)>600 else text)


def _thk(t, n=200):
    c = ' '.join(str(t or '').split())
    return f"`[Thinking]` {c[:n-3] + '...' if len(c) > n else c}"

def _consolidate(events, limit=60):
    out, cur, cts = [], [], 0
    def flush():
        nonlocal cur, cts
        if not cur:
            return
        chunks, sbuf = [], []
        def flush_steps():
            nonlocal sbuf
            if not sbuf:
                return
            sl = '\n'.join(f'- {s}' for s in sbuf[:40]) + (f'\n- ... (+{len(sbuf) - 40} steps)' if len(sbuf) > 40 else '')
            chunks.append(f'```thinking\n{sl}\n```')
            sbuf = []
        for k, v in cur:
            if k == 'step':
                sbuf.append(v)
            else:
                flush_steps()
                chunks.append(v)
        flush_steps()
        full = '\n\n'.join(chunks).strip()
        if full:
            out.append(('assistant', full, cts))
        cur, cts = [], 0
    for role, text, ts in events:
        txt = (text or '').strip()
        if not txt:
            continue
        if role == 'user':
            flush()
            out.append(('user', txt, ts))
        else:
            cur.append(('step' if role == 'step' else 'text', txt))
            cts = ts or cts
    flush()
    now_ms = _now()
    res = []
    for i, (r, t, ts) in enumerate(out[-limit:], 1):
        full_refs = sorted(_native_file_references({'role': r, 'text': t}))
        clipped = t if len(t) <= 32000 else (t[:12000] + '\n...\n' + t[-19900:])
        res.append({'sequence': i, 'role': r, 'text': clipped, 'timestamp': ts or now_ms, 'file_references': full_refs})
    return res

def _rpath():
    return Path.home() / '.bob_remote_receipts.json'

def _load_r():
    p = _rpath()
    d = _j(p.read_text(encoding='utf-8', errors='replace')) if p.is_file() else {}
    return d if isinstance(d, dict) else {}

def _save_r(d):
    p = _rpath()
    t = p.with_suffix('.tmp')
    try:
        t.write_text(json.dumps(d, ensure_ascii=False), encoding='utf-8')
        t.replace(p)
    except Exception:
        pass

def _pid_alive(pid):
    try:
        p = int(pid or 0)
        if p <= 0:
            return False
        if os.name == 'nt':
            import ctypes
            from ctypes import wintypes
            kernel32 = ctypes.windll.kernel32
            handle = kernel32.OpenProcess(0x1000, False, p)
            if not handle:
                return False
            try:
                code = wintypes.DWORD(0)
                if not kernel32.GetExitCodeProcess(handle, ctypes.byref(code)):
                    return False
                return int(code.value) == 259
            finally:
                kernel32.CloseHandle(handle)
        os.kill(p, 0)
        return True
    except (OSError, ValueError):
        return False


def _pid_has_cmdline_tokens(pid, tokens):
    try:
        p = int(pid or 0)
        if p <= 0 or not _pid_alive(p):
            return False
        if os.name == 'nt':
            parts = _proc_cmdline_parts(p)
            if not parts:
                parts = list(_win_procs_snapshot(force=True).get(p, (0, '', []))[2])
            joined = ' '.join(parts)
            return bool(joined) and all(str(t) in joined for t in tokens)
        proc = Path('/proc') / str(p) / 'cmdline'
        if not proc.exists():
            return False
        raw_cmd = proc.read_bytes()
        return all(str(t).encode('utf-8') in raw_cmd for t in tokens)
    except (OSError, ValueError):
        return False


def _reconcile(sid):
    d, chg, out, now_ms = _load_r(), False, [], _now()
    for r in d.values():
        if not isinstance(r, dict) or r.get('session_id') != sid:
            continue
        if r.get('execution_status') == 'running':
            pid = r.get('pid')
            alive = _pid_alive(pid) if isinstance(pid, int) and pid > 0 else False
            if not alive and now_ms - int(r.get('started_at') or 0) > 2500:
                r['execution_status'], r['ended_at'], chg = 'unknown', now_ms, True
        out.append(r)
    if chg:
        _save_r(d)
    out.sort(key=lambda x: int(x.get('started_at') or 0))
    out.extend(_stream_records(sid))
    return out


def _strip_sandbox_uri(raw_path):
    if not isinstance(raw_path, str) or not raw_path.startswith('sandbox:'):
        return None
    if any(c in raw_path for c in '?#\x00'):
        return None
    if raw_path.startswith('sandbox://') and not raw_path.startswith('sandbox:///'):
        return None
    rest = raw_path[10:] if raw_path.startswith('sandbox:///') else raw_path[8:]
    if not rest:
        return None
    from urllib.parse import unquote
    try:
        decoded = unquote(rest, errors='strict')
    except (ValueError, UnicodeError):
        return None
    if os.name == 'nt' and re.match(r'^/[A-Za-z]:/', decoded):
        decoded = decoded[1:]
    return decoded


def _normalize_preview_path(raw_path):
    if not isinstance(raw_path, str) or not raw_path or len(raw_path) > 1024:
        return None
    if raw_path.startswith('sandbox:'):
        raw_path = _strip_sandbox_uri(raw_path)
        if not raw_path or len(raw_path) > 1024:
            return None
    if any(c in raw_path for c in '%?#\x00'):
        return None
    if os.name == 'nt':
        if raw_path.startswith('\\\\') or raw_path.startswith('//'):
            return None
        normalized = raw_path.replace('\\', '/')
        if re.match(r'^[A-Za-z]:/', normalized):
            if ':' in normalized[2:]:
                return None
            return normalized
        if ':' in normalized:
            return None
        return normalized
    if any(c in raw_path for c in '\\:'):
        return None
    return raw_path


def _native_file_references(message):
    """References observed in native history; never accept a caller's reference list."""
    body=message.get('text','')
    refs=set(re.findall(r'\[Attachment:\s*[^->\]]+->\s*([^\]]+)\]',body))
    if message.get('role') not in ('assistant','step'):return refs
    refs.update(re.findall(r'!?\[[^\]]*\]\(<?([^\s)>]+)>?(?:\s+[^)]*)?\)',body))
    refs.update(re.findall(r'`([^`\n]+)`',body))
    refs.update(line.strip() for line in body.splitlines())
    # Scan whole tokens, not substrings of URLs or longer filenames. This also
    # recognizes paths inside tool calls such as view_image({path:"/work/a.png"}).
    for token in re.findall(r'[^\s`"\'<>()[\]{},;=]+',body):
        if re.search(r'\.(?:png|jpe?g|webp|gif|svg|avif|mp4|webm|mov|m4v|mp3|wav|ogg|m4a|html?|pdf|docx?|xlsx?|pptx?|csv|tsv|json|ya?ml|md|txt|glb|gltf|zip)$',token,re.I):refs.add(token)
    from urllib.parse import urlsplit, unquote
    normalized=set()
    for reference in tuple(refs):
        if reference.startswith('file:'):
            try:
                uri=urlsplit(reference)
                if uri.scheme=='file' and not uri.netloc and not uri.query and not uri.fragment:
                    decoded=unquote(uri.path,errors='strict')
                    if os.name == 'nt' and re.match(r'^/[A-Za-z]:/', decoded):
                        decoded = decoded[1:]
                    safe_decoded = _normalize_preview_path(decoded)
                    if safe_decoded and (safe_decoded.startswith('/') or (os.name == 'nt' and re.match(r'^[A-Za-z]:/', safe_decoded))):
                        normalized.add(safe_decoded)
            except (ValueError,UnicodeError):pass
            continue
        if reference.startswith('sandbox:'):
            decoded = _strip_sandbox_uri(reference)
            safe_decoded = _normalize_preview_path(decoded) if decoded else None
            if safe_decoded:
                normalized.add(safe_decoded)
            continue
        cleaned=reference.split('#',1)[0]
        cleaned=re.sub(r':\d+(?::\d+)?$','',cleaned)
        safe_cleaned=_normalize_preview_path(cleaned)
        if safe_cleaned:normalized.add(safe_cleaned)
    return normalized

def read_session_page(cfg, sid):
    ev, ws, h, jpath = [], '', 'dsh', ''
    codex_turn_texts = {}
    native_results = []
    native_user_ids = set()
    agy_meta = {}
    cli_interrupted = False
    active_model = None
    active_reasoning_effort = None
    file_size_bytes = 0
    history_windowed = False
    compaction_count = 0
    _TAIL_WINDOW_BYTES = 8 * 1024 * 1024
    def _record_file_stats(fp_path):
        nonlocal file_size_bytes, history_windowed
        try:
            sz = fp_path.stat().st_size
            file_size_bytes = max(file_size_bytes, int(sz))
            if sz > _TAIL_WINDOW_BYTES:
                history_windowed = True
        except OSError:
            pass
    push = lambda r, t, ts=0: ev.append((r, t.strip(), ts)) if (t or '').strip() else None
    if sid.startswith('agy:'):
        h, raw, adir = 'agy', sid.split(':', 1)[1], cfg.get('agyDataDir') or ''
        root = Path(adir) if adir else None
        if root and root.is_dir():
            idx = root / 'conversation_summaries.db'
            if idx.is_file():
                try:
                    with closing(sqlite3.connect(idx.as_uri() + '?mode=ro', uri=True, timeout=2)) as db:
                        cols = {r[1] for r in db.execute('PRAGMA table_info(conversation_summaries)')}
                        prev_col = ', preview' if 'preview' in cols else ''
                        row = db.execute(f'SELECT workspace_uris, title, status{prev_col} FROM conversation_summaries WHERE conversation_id=?', (raw,)).fetchone()
                        if row:
                            uris = _j(row[0]) if row[0] else []
                            if isinstance(uris, list) and uris and isinstance(uris[0], str):
                                ws = _uri_to_path(uris[0])
                            agy_meta = {
                                'title': str(row[1] or '').strip(),
                                'status': str(row[2] or '').strip(),
                                'preview': _clean(row[3]) if len(row) > 3 and row[3] else '',
                            }
                            if str(agy_meta.get('status') or '').upper() == 'RUNNING' and sid not in _active_agy_supervisors():
                                cli_interrupted = True
                except Exception:
                    pass
            tf = root / 'brain' / raw / '.system_generated' / 'logs' / 'transcript_full.jsonl'
            if not tf.is_file():
                tf = root / 'brain' / raw / '.system_generated' / 'logs' / 'transcript.jsonl'
            if tf.is_file():
                _record_file_stats(tf)
                fb = int(tf.stat().st_mtime * 1000)
                for _, o in _iter_jsonl_windowed(tf):
                    ts, tp = _ts(o.get('created_at'), fb), o.get('type')
                    if tp == 'USER_INPUT':
                        c = str(o.get('content') or '')
                        m = re.search(r'<USER_REQUEST>\s*([\s\S]*?)\s*</USER_REQUEST>', c)
                        utxt = (m.group(1) if m else re.sub(r'<ADDITIONAL_METADATA>[\s\S]*?</ADDITIONAL_METADATA>', '', c)).strip()
                        if utxt:
                            push('user', utxt, ts)
                    elif tp == 'PLANNER_RESPONSE':
                        th = str(o.get('thinking') or '').strip()
                        if th:
                            push('step', _thk(th), ts)
                        for tc in o.get('tool_calls') or []:
                            if isinstance(tc, dict) and tc.get('name'):
                                a = tc.get('args') if isinstance(tc.get('args'), dict) else tc.get('arguments') if isinstance(tc.get('arguments'), dict) else {}
                                d = a.get('CommandLine') or a.get('Path') or a.get('query') or a.get('Prompt') or tc.get('args') or ''
                                push('step', _tstep(tc['name'], d), ts)
                        ct = str(o.get('content') or '').strip()
                        if ct:
                            push('assistant', ct, ts)
    elif sid.startswith('copilot:'):
        h, raw, cpdir = 'copilot', sid.split(':', 1)[1], cfg.get('copilotDataDir') or str(Path.home() / '.copilot')
        sdir = (Path(cpdir) / 'session-state' / raw) if cpdir else None
        if sdir and sdir.is_dir():
            ws_file = sdir / 'workspace.yaml'
            if ws_file.is_file():
                ws = _copilot_workspace_meta(ws_file).get('cwd') or ws
            ev_file = sdir / 'events.jsonl'
            if ev_file.is_file():
                _record_file_stats(ev_file)
                fb = int(ev_file.stat().st_mtime * 1000)
                for _, o in _iter_jsonl_windowed(ev_file):
                    ts, tp = _ts(o.get('timestamp'), fb), o.get('type')
                    data = o.get('data') if isinstance(o.get('data'), dict) else {}
                    if tp == 'user.message':
                        push('user', str(data.get('content') or ''), ts)
                    elif tp == 'assistant.message':
                        push('assistant', str(data.get('content') or ''), ts)
                    elif tp == 'tool.execution_start' and data.get('toolName'):
                        push('step', _tstep(data['toolName'], data.get('arguments') or ''), ts)
    elif _is_generic_acp_session(sid):
        h, raw = sid.split(':', 1)
        meta = _lookup_acp_session_meta(sid)
        if meta and meta.get('workspace'):
            ws = meta['workspace']
        elif isinstance(cfg.get('workspace'), str) and cfg['workspace'].strip():
            ws = cfg['workspace'].strip()
        conn = _readonly_receipts_conn()
        if conn is not None:
            try:
                with closing(conn):
                    for (raw_body,) in conn.execute("SELECT body FROM requests WHERE session LIKE 'setup:%'").fetchall():
                        rec = _j(raw_body)
                        if rec.get('setup_harness') == h and rec.get('native_session_id') == raw:
                            if not ws and rec.get('setup_workspace'):
                                ws = rec['setup_workspace']
                            ut = (rec.get('text') or '').strip()
                            at = (rec.get('reply_text') or '').strip()
                            sat = int(rec.get('started_at') or _now())
                            if ut:
                                push('user', ut, sat)
                            if at and rec.get('execution_status') in ('completed', 'cancelled', 'error'):
                                push('assistant', at, int(rec.get('ended_at') or sat))
            except Exception:
                pass
    elif sid.startswith('grok:'):
        h, raw, gdir = 'grok', sid.split(':', 1)[1], cfg.get('grokDataDir') or str(Path.home() / '.grok')
        m = list((Path(gdir) / 'sessions').glob(f'*/{raw}/chat_history.jsonl')) if gdir else []
        if m:
            _record_file_stats(m[0])
            ws = _grok_session_cwd(m[0]) or ws
            fb = int(m[0].stat().st_mtime * 1000)
            for _, o in _iter_jsonl_windowed(m[0]):
                ts = _ts(o.get('timestamp') or o.get('timestamp_ms'), fb)
                t = o.get('type')
                if t == 'user' and 'prompt_index' in o and not o.get('synthetic_reason'):
                    utxt = _extract_grok_user_text(o.get('content'))
                    if utxt:
                        push('user', utxt, ts)
                elif t == 'assistant':
                    if o.get('model_id'):
                        active_model = str(o.get('model_id'))
                    if o.get('reasoning_effort'):
                        active_reasoning_effort = str(o.get('reasoning_effort')).lower()
                    for tc in o.get('tool_calls') or []:
                        if isinstance(tc, dict):
                            fn = tc.get('function') if isinstance(tc.get('function'), dict) else tc
                            tname = fn.get('name') or tc.get('name') or ''
                            if tname:
                                push('step', _tstep(tname, fn.get('arguments') or tc.get('input') or ''), ts)
                    c = o.get('content')
                    if isinstance(c, list):
                        for b in c:
                            if not isinstance(b, dict):
                                continue
                            bt = b.get('type')
                            if bt == 'text' and b.get('text'):
                                push('assistant', str(b.get('text')), ts)
                            elif bt == 'tool_use' and b.get('name'):
                                push('step', _tstep(b['name'], b.get('input') or ''), ts)
                    elif isinstance(c, str) and c.strip():
                        push('assistant', c, ts)
                elif t in ('tool_call', 'function_call') and o.get('name'):
                    push('step', _tstep(o['name'], o.get('arguments') or o.get('input') or ''), ts)
                elif t in ('tool_result', 'function_call_output') and o.get('output'):
                    push('step', _tool_result_step(o.get('name') or 'tool', o.get('output')), ts)
    elif sid.startswith('claude-jsonl:'):
        h, raw, cdir = 'claude', sid.split(':', 1)[1], cfg.get('claudeDataDir') or ''
        m = list((Path(cdir) / 'projects').glob(f'*/{raw}.jsonl')) if cdir else []
        if m:
            _record_file_stats(m[0])
            fb = int(m[0].stat().st_mtime * 1000)
            seen_uuids = set()
            skip_ping = False
            for _, o in _iter_jsonl_windowed(m[0]):
                if o.get('cwd') and _is_generic_home_dir(ws):
                    ws = o['cwd']
                if o.get('subtype') == 'compact_boundary':
                    compaction_count += 1
                u = o.get('uuid')
                if u:
                    if u in seen_uuids:
                        continue
                    seen_uuids.add(u)
                if o.get('isMeta') or o.get('isSidechain'):
                    continue
                ts, t = _ts(o.get('timestamp'), fb), o.get('type')
                msg = o.get('message') if isinstance(o.get('message'), dict) else {}
                c = msg.get('content')
                if t == 'user':
                    utxt = c if isinstance(c, str) else '\n'.join(
                        b.get('text', '') for b in c
                        if isinstance(b, dict) and b.get('type') == 'text' and not str(b.get('text', '')).lstrip().startswith('<system-reminder>')
                    ) if isinstance(c, list) else ''
                    utxt = re.sub(r'<system-reminder>[\s\S]*?</system-reminder>', '', utxt).strip()
                    if not utxt:
                        continue
                    if utxt == 'ping':
                        skip_ping = True
                        continue
                    if utxt.startswith('This session is being continued from a previous conversation') or any(
                        x in utxt for x in ('<command-name>', '<local-command', '<task-notification>', '<bash-input>', '<bash-stdout>')
                    ):
                        continue
                    # Equal text is a valid new turn. Duplicate native records
                    # were already removed by UUID above; never merge by content.
                    push('user', utxt, ts)
                    if u:native_user_ids.add(u)
                elif t == 'assistant':
                    m_id = str(msg.get('model') or '').strip()
                    if m_id:
                        active_model = m_id
                    if isinstance(c, list):
                        has_text = any(isinstance(b, dict) and b.get('type') == 'text' and (b.get('text') or '').strip() for b in c)
                        for b in c:
                            if not isinstance(b, dict):
                                continue
                            bt = b.get('type')
                            if bt == 'thinking':
                                th = (b.get('thinking') or '').strip()
                                if not th:
                                    continue
                                if not has_text and len(th) <= 600 and '\n\n' not in th:
                                    push('assistant', th, ts)
                                else:
                                    push('step', _thk(th), ts)
                            elif bt == 'tool_use' and b.get('name'):
                                inp = b.get('input') if isinstance(b.get('input'), dict) else {}
                                push('step', _tstep(b['name'], inp.get('command') or inp.get('file_path') or inp.get('pattern') or inp.get('description') or ''), ts)
                            elif bt == 'text' and b.get('text'):
                                tx = b['text'].strip()
                                if not tx or tx == 'No response requested.':
                                    continue
                                if skip_ping:
                                    skip_ping = False
                                    continue
                                push('assistant', tx, ts)
                    elif isinstance(c, str):
                        tx = c.strip()
                        if tx and tx != 'No response requested.':
                            if skip_ping:
                                skip_ping = False
                            else:
                                push('assistant', tx, ts)
    elif sid.startswith('pi:'):
        h, raw, pdir = 'pi', sid.split(':', 1)[1], cfg.get('piDataDir') or ''
        m = [p for p in Path(pdir).glob('**/*.jsonl') if raw in p.name] if pdir else []
        if m:
            _record_file_stats(m[0])
            fb = int(m[0].stat().st_mtime * 1000)
            for _, o in _iter_jsonl_windowed(m[0]):
                if o.get('type') == 'session':
                    ws = o.get('cwd') or ws
                elif o.get('type') in ('model_change', 'model'):
                    m_id = str(o.get('modelId') or o.get('model') or '').strip()
                    if m_id:
                        active_model = m_id
                elif o.get('type') == 'message':
                    msg = o.get('message', {})
                    m_id = str(msg.get('model') or '').strip()
                    if m_id:
                        active_model = m_id
                    role, ts = msg.get('role'), _ts(msg.get('timestamp') or o.get('timestamp'), fb)
                    if role in ('user', 'assistant'):
                        for b in msg.get('content', []):
                            if not isinstance(b, dict):
                                continue
                            bt = b.get('type')
                            if bt == 'thinking' and b.get('thinking'):
                                push('step', _thk(b['thinking']), ts)
                            elif bt == 'toolCall' and b.get('name'):
                                a = b.get('arguments') if isinstance(b.get('arguments'), dict) else {}
                                push('step', _tstep(b['name'], a.get('command') or a.get('path') or ''), ts)
                            elif bt == 'text' and b.get('text'):
                                push(role, b['text'], ts)
    elif sid.startswith('codex:'):
        h, raw, xdir = 'codex', sid.split(':', 1)[1], cfg.get('codexDataDir') or ''
        m = [p for p in (Path(xdir) / 'sessions').glob('**/*.jsonl') if raw in p.name] if xdir else []
        if m:
            jpath = str(m[0])
            _record_file_stats(m[0])
            fb = int(m[0].stat().st_mtime * 1000)
            current_turn = None
            tool_calls = {}
            for _, o in _iter_jsonl_windowed(m[0]):
                ts = _ts(o.get('timestamp'), fb)
                payload = o.get('payload') or {}
                if o.get('type') == 'compacted' or (o.get('type') == 'event_msg' and payload.get('type') in ('context_compacted', 'compact_boundary')):
                    compaction_count += 1
                if o.get('type') == 'event_msg' and payload.get('type') == 'thread_settings_applied':
                    ts_obj = payload.get('thread_settings') if isinstance(payload.get('thread_settings'), dict) else {}
                    m_id = str(ts_obj.get('model') or '').strip()
                    if m_id:
                        active_model = m_id
                    eff = (
                        ts_obj.get('reasoning_effort')
                        or ts_obj.get('effort')
                        or ((ts_obj.get('collaboration_mode') or {}).get('settings') or {}).get('reasoning_effort')
                    )
                    eff_s = str(eff or '').strip().lower()
                    if eff_s:
                        active_reasoning_effort = eff_s
                if o.get('type') == 'turn_context' or (o.get('type') == 'event_msg' and payload.get('type') == 'task_started'):
                    if o.get('type') == 'turn_context':
                        cw = str(payload.get('cwd') or '').strip()
                        if cw and (not ws or ws == str(Path.home())) and Path(cw).is_dir():
                            ws = cw
                        m_id = str(payload.get('model') or '').strip()
                        if m_id:
                            active_model = m_id
                        eff = (
                            payload.get('effort')
                            or payload.get('reasoning_effort')
                            or ((payload.get('collaboration_mode') or {}).get('settings') or {}).get('reasoning_effort')
                        )
                        eff_s = str(eff or '').strip().lower()
                        if eff_s:
                            active_reasoning_effort = eff_s
                    next_turn = payload.get('turn_id')
                    if next_turn != current_turn:tool_calls.clear()
                    current_turn = next_turn
                    if next_turn and payload.get('type') == 'task_started':
                        native_results = [{'request_id':'external-codex-'+raw+'-'+next_turn,'status':'running','observed_at':ts}]
                elif o.get('type') == 'event_msg' and payload.get('type') in ('task_complete','turn_aborted'):
                    turn_id = payload.get('turn_id') or current_turn
                    if turn_id:
                        failed = bool(payload.get('error'))
                        code = 'HARNESS_STREAM_DISCONNECTED' if 'stream disconnected' in str(payload.get('error','')).lower() else 'HARNESS_TURN_FAILED'
                        native_results = [{'request_id':'external-codex-'+raw+'-'+turn_id,'status':'error' if failed else 'cancelled' if payload.get('type')=='turn_aborted' else 'completed','error_code':code if failed else None,'observed_at':ts}]
                    current_turn = None
                    tool_calls.clear()
                if o.get('type') == 'session_meta':
                    ws = o.get('payload', {}).get('cwd') or ws
                elif o.get('type') == 'response_item':
                    p = o.get('payload', {})
                    if p.get('type') in ('function_call', 'custom_tool_call') and p.get('name'):
                        push('step', _tstep(p['name'], p.get('arguments') or p.get('input') or ''), ts)
                        call_id=p.get('call_id')
                        if current_turn and isinstance(call_id,str) and len(tool_calls)<256:tool_calls[call_id]=p['name']
                    elif p.get('type') in ('function_call_output','custom_tool_call_output'):
                        name=tool_calls.pop(p.get('call_id'),None)
                        if name is not None:push('step',_tool_result_step(name,p.get('output')),ts)
                    elif p.get('role') in ('user', 'assistant'):
                        c = p.get('content')
                        txt = '\n'.join(x.get('text', '') for x in c if isinstance(x, dict)) if isinstance(c, list) else str(c or '')
                        # Harness-injected interruption/control envelopes are not
                        # user chat. Keep ordinary prose, including quoted tags.
                        if p.get('role')=='user' and re.fullmatch(r'\s*<(turn_aborted|codex_internal_context)(?:\s[^>]*)?>[\s\S]*?</\1>\s*',txt):
                            continue
                        if not any(g in txt for g in ('<environment_context>', '<skills_instructions>', '<plugins_instructions>')):
                            push(p['role'], txt, ts)
                            if p['role']=='assistant' and txt.strip() and isinstance(current_turn,str):
                                codex_turn_texts.setdefault(current_turn,[]).append(txt.strip())
    elif sid.startswith('cp:'):
        pts = sid.split(':', 2)
        if len(pts) == 3:
            _, h, tid = pts
            for dbp in cfg.get('controlPlaneDbs') or []:
                p = Path(dbp)
                if not p.is_file():
                    continue
                try:
                    with closing(sqlite3.connect(p.as_uri() + '?mode=ro', uri=True, timeout=2)) as conn:
                        conn.execute('PRAGMA query_only=ON')
                        tr = conn.execute('SELECT title, instruction, status, created_at, updated_at FROM tasks WHERE id=?', (tid,)).fetchone()
                        if not tr:
                            continue
                        title, instr, _, cat, uat = tr
                        wr = conn.execute('SELECT w.path FROM executions e JOIN workspaces w ON w.id=e.workspace_id WHERE e.task_id=? LIMIT 1', (tid,)).fetchone()
                        ws = (wr and wr[0]) or ws
                        push('user', instr or title or tid, cat or uat)
                        tbls = {r[0] for r in conn.execute("SELECT name FROM sqlite_master WHERE type='table'").fetchall()}
                        if 'project_messages' in tbls:
                            for rr, rc, rts in conn.execute('SELECT role, content, created_at FROM project_messages WHERE task_id=? ORDER BY sequence ASC LIMIT 30', (tid,)).fetchall():
                                if rc and rc != instr:
                                    push('user' if rr == 'user' else 'assistant', rc, rts)
                        for eid, at, est, mid, sat, eat in conn.execute('SELECT id, agent_type, status, model_id, started_at, ended_at FROM executions WHERE task_id=? ORDER BY started_at ASC', (tid,)).fetchall():
                            push('step', f"Execution `{eid}` · `{at.upper()}` · `{mid or 'default'}` · `{est}`", sat or uat)
                            sp = [f"**Review ({rs})**: {rn}" for rs, rn in conn.execute('SELECT status, note FROM reviews WHERE execution_id=? ORDER BY created_at ASC', (eid,)).fetchall() if rn]
                            sp.extend(f"**Artifact `{an}` ({atp})**:\n```\n{ac}\n```" for atp, an, ac in conn.execute('SELECT type, name, substr(uri_or_content, 1, 1200) FROM artifacts WHERE execution_id=? LIMIT 5', (eid,)).fetchall())
                            if sp:
                                push('assistant', '\n\n'.join(sp), eat or sat or uat)
                        break
                except Exception:
                    continue
    recs = [] if cfg.get("mode") == "setup" else _reconcile(sid)
    ru = {t for r, t, _ in ev if r == 'user'}
    ra = {t for r, t, _ in ev if r == 'assistant'}
    rec_model = None
    rec_effort = None
    def _split_norm_paras(txt):
        return [re.sub(r'\s+', ' ', p).strip() for p in re.split(r'\n\s*\n', str(txt or '')) if p.strip()]

    def _ordered_para_subseq(needle, haystack):
        if not needle or len(needle) > len(haystack):
            return False
        pos = 0
        for item in needle:
            found = -1
            for i in range(pos, len(haystack)):
                if haystack[i] == item:
                    found = i
                    break
            if found < 0:
                return False
            pos = found + 1
        return True

    def _turn_asst_paras(events, user_text, started_ts, ended_ts):
        user_indices = [i for i, (role, _, _) in enumerate(events) if role == 'user']
        target_u = None
        if user_text:
            matches = [i for i in user_indices if events[i][1] == user_text]
            if matches:
                if started_ts:
                    close = [i for i in matches if events[i][2] and abs(events[i][2] - started_ts) <= 120000]
                    if close:
                        target_u = min(close, key=lambda i: abs(events[i][2] - started_ts))
                elif len(matches) == 1:
                    target_u = matches[0]
        if target_u is None and user_indices:
            ref_ts = started_ts or ended_ts
            if ref_ts:
                prior = [i for i in user_indices if events[i][2] and 0 <= (ref_ts - events[i][2]) <= 120000]
                if prior:
                    target_u = prior[-1]
        if target_u is None:
            return []
        start_i = target_u + 1
        next_users = [i for i in user_indices if i > target_u]
        end_i = next_users[0] if next_users else len(events)
        out_paras = []
        for role, text, _ in events[start_i:end_i]:
            if role == 'assistant' and text:
                out_paras.extend(_split_norm_paras(text))
        return out_paras

    for r in recs:
        rm = str(r.get('model_override') or r.get('model') or '').strip()
        if rm:
            rec_model = rm
        re_eff = str(r.get('reasoning_effort') or '').strip().lower()
        if re_eff:
            rec_effort = re_eff
        if not ws and r.get('setup_workspace'):
            ws = r['setup_workspace']
        ut, at, sat = (r.get('text') or '').strip(), (r.get('reply_text') or '').strip(), int(r.get('started_at') or 0)
        if r.get('execution_status') in ('error', 'not_accepted') and not r.get('native_user_message_id') and not at:
            continue
        anchor=r.get('native_user_message_id') if sid.startswith('claude-jsonl:') else None
        input_present=anchor in native_user_ids if anchor else ut in ru
        if ut and not input_present:
            idx = next((i for i, (_, _, ets) in enumerate(ev) if sat and ets and ets >= sat - 1000), len(ev))
            ev.insert(idx, ('user', ut, sat))
            ru.add(ut)
            if anchor:native_user_ids.add(anchor)
        ended=int(r.get('ended_at') or sat)
        native_parts=codex_turn_texts.get(r.get('native_turn_id')) or []
        at_paras=_split_norm_paras(at)
        native_reply_present=False
        if native_parts and at_paras:
            nat_paras=[]
            for np in native_parts:
                nat_paras.extend(_split_norm_paras(np))
            if '\n\n'.join(native_parts)==at or _ordered_para_subseq(at_paras, nat_paras) or (' '.join(at_paras)==' '.join(nat_paras)):
                native_reply_present=True
        if not native_reply_present and at_paras:
            # Restrict fallback deduplication to the corresponding user-bounded turn using exact ordered paragraphs
            turn_paras=_turn_asst_paras(ev, ut, sat, ended)
            if turn_paras and (_ordered_para_subseq(at_paras, turn_paras) or (' '.join(at_paras)==' '.join(turn_paras))):
                native_reply_present=True
        if at and r.get('execution_status') in ('completed','cancelled','error') and not native_reply_present and not (sid.startswith('claude-jsonl:') and ev and at.startswith('Execution error:')):
            idx=next((i for i,(_,_,ets) in enumerate(ev) if ended and ets and ets>ended),len(ev))
            ev.insert(idx,('assistant',at,ended))
            ra.add(at)
    msgs = _consolidate(ev, 60)
    if not msgs and cfg.get('mode') != 'setup':
        if sid.startswith('agy:') and agy_meta:
            parts = [f"AGY session `{raw}` (`{ws or 'default'}`)"]
            if agy_meta.get('title'):
                parts.append(f"**{agy_meta['title']}**")
            if agy_meta.get('status'):
                parts.append(f"Status: `{agy_meta['status']}`" + (' (CLI detached/interrupted)' if cli_interrupted else ''))
            if agy_meta.get('preview'):
                parts.append(f"> {agy_meta['preview']}")
            if cli_interrupted:
                parts.append('Previous CLI session was interrupted (no live supervisor). Send a message below to resume in background via `agy acp`.')
            msgs = [{'sequence': 1, 'role': 'assistant', 'text': '\n\n'.join(parts), 'timestamp': _now()}]
        else:
            msgs = [{'sequence': 1, 'role': 'assistant', 'text': f'Session `{sid}` loaded (`{ws or "default"}`).', 'timestamp': _now()}]
    for message in msgs:
        merged_refs = set(message.get('file_references') or [])
        merged_refs.update(_native_file_references(message))
        message['file_references'] = sorted(merged_refs)
    if not active_model and rec_model:
        active_model = rec_model
    if not active_reasoning_effort and rec_effort:
        active_reasoning_effort = rec_effort
    bloat_warning = bool(file_size_bytes >= 20 * 1024 * 1024 or compaction_count >= 5)
    out = {'harness': h, 'workspace': ws, 'messages': msgs, 'cli_interrupted': cli_interrupted,
           'active_model': active_model, 'active_reasoning_effort': active_reasoning_effort,
           'file_size_bytes': file_size_bytes, 'history_windowed': history_windowed,
           'compaction_count': compaction_count, 'bloat_warning': bloat_warning,
           'request_results': [{'request_id': r['request_id'], 'status': r.get('execution_status', 'completed'), 'error_code':r.get('error_code'), 'observed_at':r.get('ended_at') or r.get('started_at')} for r in recs if r.get('request_id')] + native_results}
    if cfg.get('mode') == 'page':
        holder = None
        if sid.startswith('claude-jsonl:'):
            c_jpath = ''
            cdir = cfg.get('claudeDataDir') or ''
            if cdir:
                cm = list((Path(cdir) / 'projects').glob(f"*/{sid.split(':', 1)[1]}.jsonl"))
                if cm:
                    c_jpath = str(cm[0])
            holder = _safe_claude_holder(sid, c_jpath)
        elif sid.startswith('codex:'):
            holder = _safe_codex_holder(sid, jpath if sid.startswith('codex:') else '')
        elif sid.startswith('agy:'):
            holder = _safe_agy_holder(sid, cfg.get('agyDataDir') or '')
        elif sid.startswith('grok:'):
            g_jpath = ''
            gdir = cfg.get('grokDataDir') or str(Path.home() / '.grok')
            if gdir:
                gm = list((Path(gdir) / 'sessions').glob(f"*/{sid.split(':', 1)[1]}/chat_history.jsonl"))
                if gm:
                    g_jpath = str(gm[0])
            holder = _safe_grok_holder(sid, gdir, g_jpath)
        elif ':' in sid and sid.split(':', 1)[0] in ('pi', 'copilot', 'kimi', 'qoder', 'zcode', 'workbuddy', 'goose'):
            holder = _safe_generic_cli_holder(sid, jpath)
        if holder is not None:
            out['terminal_holder'] = holder
        if sid.startswith(ALL_APPROVAL_PREFIXES):
            out['bob_holder'] = _inspect_bob_holder(sid)
    return out


def _read_artifact_bytes(root,relative,limit=2*1024*1024):
    if os.name == 'nt':
        root_resolved = Path(root).resolve(strict=True)
        cur = root_resolved
        try:
            for part in relative.parts:
                cur = cur / part
                st = os.lstat(cur)
                if stat.S_ISLNK(st.st_mode) or bool(getattr(st, 'st_file_attributes', 0) & 0x400):
                    raise ValueError('DSH_FILE_PATH_REJECTED')
            target_resolved = cur.resolve(strict=True)
            root_norm = os.path.normcase(str(root_resolved)).rstrip('\\/')
            target_norm = os.path.normcase(str(target_resolved))
            if not target_norm.startswith(root_norm + os.sep):
                raise ValueError('DSH_FILE_OUTSIDE_WORKSPACE')
            with open(target_resolved, 'rb') as stream:
                before = os.fstat(stream.fileno())
                if not stat.S_ISREG(before.st_mode):
                    raise ValueError('DSH_FILE_PATH_REJECTED')
                if before.st_size > limit:
                    raise ValueError('DSH_FILE_TOO_LARGE')
                data = stream.read(limit + 1)
                after = os.fstat(stream.fileno())
                if len(data) != before.st_size or (before.st_mtime_ns, before.st_ctime_ns, before.st_size) != (after.st_mtime_ns, after.st_ctime_ns, after.st_size):
                    raise ValueError('DSH_FILE_CHANGED')
            return data
        except ValueError:
            raise
        except OSError:
            raise ValueError('DSH_FILE_UNAVAILABLE')
    # Open each component without following symlinks. The held directory FDs
    # prevent path swaps between authorization and reading on node hosts.
    if not hasattr(os,'O_NOFOLLOW') or os.open not in os.supports_dir_fd:
        raise ValueError('DSH_PREVIEW_UNAVAILABLE')
    fd=os.open(root,os.O_RDONLY|os.O_DIRECTORY|os.O_NOFOLLOW)
    try:
        for part in relative.parts[:-1]:
            next_fd=os.open(part,os.O_RDONLY|os.O_DIRECTORY|os.O_NOFOLLOW,dir_fd=fd)
            os.close(fd);fd=next_fd
        target=os.open(relative.parts[-1],os.O_RDONLY|os.O_NOFOLLOW|os.O_NONBLOCK,dir_fd=fd)
        with os.fdopen(target,'rb') as stream:
            before=os.fstat(stream.fileno())
            if not stat.S_ISREG(before.st_mode):raise ValueError('DSH_FILE_PATH_REJECTED')
            if before.st_size>limit:raise ValueError('DSH_FILE_TOO_LARGE')
            data=stream.read(limit+1);after=os.fstat(stream.fileno())
            if len(data)!=before.st_size or (before.st_mtime_ns,before.st_ctime_ns,before.st_size)!=(after.st_mtime_ns,after.st_ctime_ns,after.st_size):
                raise ValueError('DSH_FILE_CHANGED')
    except OSError:raise ValueError('DSH_FILE_UNAVAILABLE')
    finally:os.close(fd)
    return data


MAX_PREVIEW_OUTPUT_BYTES = 6 * 1024 * 1024
MAX_HTML_TARGET_BYTES = 2 * 1024 * 1024
MAX_HTML_READ_BYTES = 24 * 1024 * 1024
MAX_IMAGE_READ_BYTES = 16 * 1024 * 1024
MAX_ORIGINAL_READ_BYTES = 16 * 1024 * 1024
MAX_INLINE_MEDIA_BYTES = 16 * 1024 * 1024
MAX_STREAM_ARTIFACT_BYTES = 128 * 1024 * 1024
MAX_HTML_BUNDLE_BUDGET = 4 * 1024 * 1024
DEFAULT_READ_BYTES = 2 * 1024 * 1024

_INLINE_DATA_IMAGE_RE = re.compile(
    r'data:image/(png|jpeg|jpg|webp|bmp|gif);base64,([A-Za-z0-9+/=\r\n]+)',
    re.IGNORECASE,
)


def _compress_html_preview(data, target_bytes=MAX_HTML_TARGET_BYTES, max_bytes=MAX_PREVIEW_OUTPUT_BYTES):
    text = data.decode('utf-8', errors='replace')
    matches = list(_INLINE_DATA_IMAGE_RE.finditer(text))
    if not matches:
        if len(data) <= max_bytes:
            return data, None
        raise ValueError('DSH_FILE_TOO_LARGE')

    candidates = []
    for m in matches:
        clean_b64 = re.sub(r'\s+', '', m.group(2))
        try:
            raw = base64.b64decode(clean_b64, validate=False)
        except Exception:
            continue
        if len(raw) >= 24 * 1024:
            candidates.append((m.start(), m.end(), raw))

    if not candidates:
        if len(data) <= max_bytes:
            return data, None
        raise ValueError('DSH_FILE_TOO_LARGE')

    try:
        import io
        from PIL import Image
    except ImportError:
        if len(data) <= max_bytes:
            return data, None
        raise ValueError('DSH_FILE_TOO_LARGE')

    resample = Image.Resampling.LANCZOS if hasattr(Image, 'Resampling') else Image.LANCZOS
    ladder = ((1280, 82), (1024, 72), (800, 62), (640, 50))
    best_bytes = None
    best_replaced = 0

    for max_dim, quality in ladder:
        parts = []
        pos = 0
        replaced = 0
        for start, end, raw in candidates:
            replacement = None
            try:
                with Image.open(io.BytesIO(raw)) as img:
                    if getattr(img, 'is_animated', False) or getattr(img, 'n_frames', 1) > 1:
                        img = None
                    if img is not None:
                        work = img.copy()
                        work.thumbnail((max_dim, max_dim), resample)
                        if work.mode not in ('RGB', 'RGBA', 'L'):
                            work = work.convert('RGBA' if 'A' in work.getbands() else 'RGB')
                        for fmt, fmt_mime in (('WEBP', 'image/webp'), ('JPEG', 'image/jpeg')):
                            try:
                                target = work.convert('RGB') if fmt == 'JPEG' and work.mode != 'RGB' else work
                                buf = io.BytesIO()
                                save_kw = {'format': fmt, 'quality': quality}
                                if fmt == 'WEBP':
                                    save_kw['method'] = 4
                                else:
                                    save_kw['optimize'] = True
                                target.save(buf, **save_kw)
                                cand = buf.getvalue()
                                if len(cand) < len(raw):
                                    replacement = f'data:{fmt_mime};base64,{base64.b64encode(cand).decode("ascii")}'
                                    break
                            except Exception:
                                continue
            except Exception:
                replacement = None
            if replacement is not None:
                parts.append(text[pos:start])
                parts.append(replacement)
                pos = end
                replaced += 1
        parts.append(text[pos:])
        rebuilt_bytes = ''.join(parts).encode('utf-8')
        if replaced > 0 and (best_bytes is None or len(rebuilt_bytes) < len(best_bytes)):
            best_bytes = rebuilt_bytes
            best_replaced = replaced
        if best_bytes is not None and len(best_bytes) <= target_bytes:
            break

    if best_bytes is not None and best_replaced > 0 and len(best_bytes) < len(data):
        if len(best_bytes) > max_bytes:
            raise ValueError('DSH_FILE_TOO_LARGE')
        return best_bytes, {
            'preview_compressed': True,
            'original_bytes': len(data),
            'compressed_images': best_replaced,
        }

    if len(data) <= max_bytes:
        return data, None
    raise ValueError('DSH_FILE_TOO_LARGE')


_BLOCKED_SECRET_DIRS = frozenset({
    '.git', '.hg', '.svn',
    '.ssh', '.gnupg', '.gpg',
    '.aws', '.azure', '.gcloud', '.kube', '.docker',
    '.npm', '.cargo', '.config',
    '.vault', 'vault', '.secrets', 'secrets', 'private_keys',
})
_BLOCKED_LOCAL_SUBDIRS = frozenset({'share', 'state', 'bin', 'lib', 'etc'})
_BLOCKED_SECRET_FILENAMES = frozenset({
    '.env', '.npmrc', '.netrc', '.pypirc', '.git-credentials', '.htpasswd',
    '.dockercfg', '.pgpass', '.my.cnf', '.aws_credentials',
    'authorized_keys', 'known_hosts',
    'credentials.json', 'secrets.json', 'secrets.yaml', 'secrets.yml',
    'secrets.toml', 'secrets.ini', 'auth.json', 'token.json',
})
_BLOCKED_SECRET_EXTS = frozenset({
    'env', 'pem', 'key', 'p12', 'pfx', 'jks', 'keystore', 'kdbx',
    'ovpn', 'ppk', 'age', 'gpg', 'asc',
    'sqlite', 'sqlite3', 'db', 'ldb', 'wal', 'shm',
})
_IMAGE_MIMES = {
    'png': 'image/png', 'jpg': 'image/jpeg', 'jpeg': 'image/jpeg',
    'webp': 'image/webp', 'gif': 'image/gif', 'svg': 'image/svg+xml',
    'bmp': 'image/bmp', 'avif': 'image/avif', 'ico': 'image/x-icon',
}
_VIDEO_MIMES = {
    'mp4': 'video/mp4', 'webm': 'video/webm', 'mov': 'video/quicktime',
    'm4v': 'video/x-m4v', 'ogv': 'video/ogg',
}
_AUDIO_MIMES = {
    'mp3': 'audio/mpeg', 'wav': 'audio/wav', 'ogg': 'audio/ogg',
    'm4a': 'audio/mp4', 'flac': 'audio/flac', 'aac': 'audio/aac', 'opus': 'audio/opus',
}
_DOCUMENT_MIMES = {
    'pdf': 'application/pdf',
    'docx': 'application/vnd.openxmlformats-officedocument.wordprocessingml.document',
    'xlsx': 'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet',
    'pptx': 'application/vnd.openxmlformats-officedocument.presentationml.presentation',
    'doc': 'application/msword', 'xls': 'application/vnd.ms-excel',
    'ppt': 'application/vnd.ms-powerpoint',
    'odt': 'application/vnd.oasis.opendocument.text',
    'ods': 'application/vnd.oasis.opendocument.spreadsheet',
    'odp': 'application/vnd.oasis.opendocument.presentation',
}
_TEXT_EXTS = frozenset({
    'md', 'markdown', 'txt', 'csv', 'tsv', 'log', 'json', 'jsonl', 'yaml', 'yml',
    'toml', 'ini', 'cfg', 'conf', 'xml', 'gd', 'tscn', 'tres',
    'js', 'mjs', 'cjs', 'ts', 'tsx', 'jsx', 'vue', 'svelte', 'css', 'scss', 'less',
    'py', 'rs', 'go', 'sh', 'bash', 'zsh', 'ps1', 'bat', 'cmd', 'sql',
    'c', 'cpp', 'cc', 'cxx', 'h', 'hpp', 'java', 'kt', 'swift', 'rb', 'php', 'r', 'lua', 'zig',
    'gradle', 'cmake', 'proto', 'graphql', 'gql', 'glsl', 'wgsl', 'frag', 'vert', 'shader',
    'diff', 'patch',
})


def _is_safe_preview_relative(relative):
    parts = relative.parts
    if not parts:
        return False
    last_idx = len(parts) - 1
    for idx, part in enumerate(parts):
        if not part or part in ('.', '..'):
            return False
        low = part.lower()
        if idx < last_idx:
            if low in _BLOCKED_SECRET_DIRS:
                return False
        else:
            if low.startswith('.'):
                return False
            if low in _BLOCKED_SECRET_FILENAMES:
                return False
            if low.startswith(('id_rsa', 'id_ed25519', 'id_ecdsa', 'id_dsa', 'service-account')):
                return False
            if '.env.' in low or low.endswith('.env') or '-sa-' in low and low.endswith('.json'):
                return False
            ext = Path(low).suffix.lstrip('.')
            if ext in _BLOCKED_SECRET_EXTS:
                return False
    if len(parts) >= 2 and parts[0].lower() == '.local' and parts[1].lower() in _BLOCKED_LOCAL_SUBDIRS:
        return False
    return True


def _classify_preview_artifact(ext, sample_bytes=None):
    import mimetypes
    ext = (ext or '').lower().lstrip('.')
    if ext in _IMAGE_MIMES:
        return 'image', _IMAGE_MIMES[ext]
    if ext in _VIDEO_MIMES:
        return 'video', _VIDEO_MIMES[ext]
    if ext in _AUDIO_MIMES:
        return 'audio', _AUDIO_MIMES[ext]
    if ext in ('html', 'htm'):
        return 'html', 'text/html;charset=utf-8'
    if ext in _DOCUMENT_MIMES:
        return 'document', _DOCUMENT_MIMES[ext]
    if ext in _TEXT_EXTS:
        return 'text', 'text/plain;charset=utf-8'
    if sample_bytes is not None and len(sample_bytes) <= DEFAULT_READ_BYTES and b'\x00' not in sample_bytes[:8192]:
        try:
            sample_bytes[:8192].decode('utf-8')
            sample_bytes.decode('utf-8')
            return 'text', 'text/plain;charset=utf-8'
        except UnicodeDecodeError:
            pass
    guessed, _ = mimetypes.guess_type('artifact.' + ext) if ext else (None, None)
    return 'download', guessed or 'application/octet-stream'


def _stat_artifact_safe(root, relative, max_bytes=MAX_STREAM_ARTIFACT_BYTES):
    """Validate symlink-free regular file inside workspace and return (abs_path, stat_result)."""
    if os.name == 'nt':
        root_resolved = Path(root).resolve(strict=True)
        cur = root_resolved
        try:
            for part in relative.parts:
                cur = cur / part
                st = os.lstat(cur)
                if stat.S_ISLNK(st.st_mode) or bool(getattr(st, 'st_file_attributes', 0) & 0x400):
                    raise ValueError('DSH_FILE_PATH_REJECTED')
            target_resolved = cur.resolve(strict=True)
            root_norm = os.path.normcase(str(root_resolved)).rstrip('\\/')
            target_norm = os.path.normcase(str(target_resolved))
            if not target_norm.startswith(root_norm + os.sep):
                raise ValueError('DSH_FILE_OUTSIDE_WORKSPACE')
            st = os.stat(target_resolved)
            if not stat.S_ISREG(st.st_mode):
                raise ValueError('DSH_FILE_PATH_REJECTED')
            if st.st_size > max_bytes:
                raise ValueError('DSH_FILE_TOO_LARGE')
            return str(target_resolved), st
        except ValueError:
            raise
        except FileNotFoundError:
            raise ValueError('DSH_FILE_NOT_FOUND')
        except OSError:
            raise ValueError('DSH_FILE_UNAVAILABLE')
    if not hasattr(os, 'O_NOFOLLOW') or os.open not in os.supports_dir_fd:
        raise ValueError('DSH_PREVIEW_UNAVAILABLE')
    fd = os.open(root, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        for part in relative.parts[:-1]:
            next_fd = os.open(part, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=fd)
            os.close(fd)
            fd = next_fd
        target = os.open(relative.parts[-1], os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=fd)
        try:
            st = os.fstat(target)
        finally:
            os.close(target)
        if not stat.S_ISREG(st.st_mode):
            raise ValueError('DSH_FILE_PATH_REJECTED')
        if st.st_size > max_bytes:
            raise ValueError('DSH_FILE_TOO_LARGE')
        return str((root / relative).resolve(strict=True)), st
    except FileNotFoundError:
        raise ValueError('DSH_FILE_NOT_FOUND')
    except OSError:
        raise ValueError('DSH_FILE_UNAVAILABLE')
    finally:
        os.close(fd)


def _authorize_native_artifact(cfg):
    sid, requested = cfg.get('sessionId', ''), cfg.get('path', '')
    if not re.fullmatch(r'(codex|claude-jsonl|grok|agy|pi|copilot|kimi|qoder|zcode|workbuddy|goose):[A-Za-z0-9_-]{8,128}', sid):
        raise ValueError('DSH_SESSION_NOT_FOUND')
    norm_requested = _normalize_preview_path(requested)
    if not norm_requested:
        raise ValueError('DSH_FILE_PATH_REJECTED')
    page = read_session_page(cfg, sid)
    workspace = page.get('workspace')
    if not workspace or not Path(workspace).is_absolute():
        raise ValueError('DSH_FILE_OUTSIDE_WORKSPACE')
    root = Path(workspace).resolve(strict=True)
    candidate = Path(norm_requested)
    if candidate.is_absolute():
        if os.name == 'nt':
            root_norm = os.path.normcase(str(root)).rstrip('\\/')
            cand_norm = os.path.normcase(str(candidate))
            if not cand_norm.startswith(root_norm + os.sep):
                raise ValueError('DSH_FILE_OUTSIDE_WORKSPACE')
            rel_str = str(candidate)[len(root_norm) + 1:].replace('\\', '/')
            relative = Path(rel_str)
        else:
            try:
                relative = candidate.relative_to(root)
            except ValueError:
                raise ValueError('DSH_FILE_OUTSIDE_WORKSPACE')
    else:
        relative = candidate
    if not _is_safe_preview_relative(relative):
        raise ValueError('DSH_FILE_PATH_REJECTED')
    refs = set()
    for message in page.get('messages', []):
        refs.update(message.get('file_references') or [])
        refs.update(_native_file_references(message))
    if os.name == 'nt':
        norm_refs = {str(r).replace('\\', '/').lower() for r in refs if isinstance(r, str)}
        cand_keys = {
            norm_requested.lower(),
            relative.as_posix().lower(),
            (root / relative).as_posix().lower(),
        }
        if not (norm_refs & cand_keys):
            raise ValueError('DSH_FILE_NOT_REFERENCED')
    else:
        if requested not in refs and norm_requested not in refs and relative.as_posix() not in refs and str(root / relative) not in refs:
            raise ValueError('DSH_FILE_NOT_REFERENCED')
    return sid, requested, root, relative


def resolve_native_file_for_stream(cfg):
    sid, requested, root, relative = _authorize_native_artifact(cfg)
    abs_path, st = _stat_artifact_safe(root, relative, max_bytes=MAX_STREAM_ARTIFACT_BYTES)
    ext = relative.suffix.lower().lstrip('.')
    kind, mime = _classify_preview_artifact(ext)
    etag = hashlib.sha256(f'{abs_path}:{st.st_size}:{st.st_mtime_ns}:{st.st_ctime_ns}'.encode('utf-8')).hexdigest()[:32]
    return {
        'path': requested,
        'resolved_abs_path': abs_path,
        'resolved_path': relative.as_posix(),
        'filename': relative.name,
        'session_id': sid,
        'extension': ext,
        'preview_kind': kind,
        'mime': mime,
        'bytes': int(st.st_size),
        'etag': etag,
    }


def _html_resource_bundle(root,relative,source,budget):
    from html.parser import HTMLParser
    from urllib.parse import urlsplit
    import posixpath
    from io import BytesIO
    class Resources(HTMLParser):
        def __init__(self):super().__init__();self.urls=[]
        def handle_starttag(self,tag,attrs):
            attrs=dict(attrs)
            key='src' if tag in ('img','script') else 'href' if tag=='link' and attrs.get('rel')=='stylesheet' else None
            val=attrs.get(key)
            if val and not str(val).lstrip().lower().startswith('data:') and val not in self.urls:self.urls.append(val)
    parser=Resources();parser.feed(source)
    urls=parser.urls[:48]
    image_exts={'.png','.jpg','.jpeg','.webp'}
    remaining_images=sum(1 for u in urls if Path(urlsplit(u).path).suffix.lower() in image_exts)
    resources=[];omitted=[]
    for url in urls:
        is_img_url=Path(urlsplit(url).path).suffix.lower() in image_exts
        counted_img=False
        try:
            parts=urlsplit(url)
            if parts.scheme or parts.netloc or parts.query or parts.fragment or '%' in url or '\\' in url:
                raise ValueError('DSH_FILE_PATH_REJECTED')
            path=Path(parts.path)
            if path.is_absolute() or not path.parts:raise ValueError('DSH_FILE_PATH_REJECTED')
            child=Path(posixpath.normpath((relative.parent/path).as_posix()))
            if child.is_absolute() or not _is_safe_preview_relative(child):raise ValueError('DSH_FILE_PATH_REJECTED')
            ext=child.suffix.lower();mime={'.png':'image/png','.jpg':'image/jpeg','.jpeg':'image/jpeg','.webp':'image/webp','.css':'text/css','.js':'text/javascript'}.get(ext)
            if not mime:raise ValueError('DSH_FILE_TYPE_UNSUPPORTED')
            raw=_read_artifact_bytes(root,child,16*1024*1024 if mime.startswith('image/') else 256*1024)
            original_hash=hashlib.sha256(raw).hexdigest();thumbnail=False
            if mime.startswith('image/'):
                per_img_cap=max(96*1024,budget//max(1,remaining_images))
                soft_limit=min(budget,per_img_cap)
                if is_img_url:
                    remaining_images=max(0,remaining_images-1)
                    counted_img=True
                try:
                    from PIL import Image
                    resample = Image.Resampling.LANCZOS if hasattr(Image, 'Resampling') else Image.LANCZOS
                    with Image.open(BytesIO(raw)) as im:
                        if im.width*im.height>24000000:raise ValueError('DSH_FILE_TOO_LARGE')
                        best_raw=None
                        for max_dim,q in ((1280,82),(1024,72),(800,62),(640,50)):
                            work=im.copy()
                            work.thumbnail((max_dim,max_dim),resample)
                            out=BytesIO()
                            work.convert('RGB').save(out,format='JPEG',quality=q,optimize=True)
                            cand=out.getvalue()
                            if best_raw is None or len(cand)<len(best_raw):
                                best_raw=cand
                            if len(cand)<=soft_limit:
                                break
                        raw=best_raw;mime='image/jpeg';thumbnail=True
                except ImportError:
                    if len(raw)>256*1024:raise ValueError('DSH_IMAGE_RENDERER_UNAVAILABLE')
            if len(raw)>budget:raise ValueError('DSH_FILE_TOO_LARGE')
            budget-=len(raw)
            resources.append({'url':url,'mime':mime,'data':base64.b64encode(raw).decode('ascii'),'bytes':len(raw),'source_sha256':original_hash,'thumbnail':thumbnail})
        except (ValueError,OSError) as exc:
            if is_img_url and not counted_img and remaining_images>0:
                remaining_images-=1
            omitted.append({'url':url,'code':str(exc) if isinstance(exc,ValueError) and str(exc).startswith('DSH_') else 'DSH_FILE_UNAVAILABLE'})
    omitted.extend({'url':u,'code':'DSH_RESOURCE_LIMIT'} for u in parser.urls[48:])
    return resources,omitted

def _document_preview(data, extension, budget=2*1024*1024):
    """Render a bounded document using local tools; never treat extraction as rendering."""
    import shutil, tempfile
    if not shutil.which('pdfinfo') or not shutil.which('pdftoppm'):
        raise ValueError('DSH_DOCUMENT_RENDERER_UNAVAILABLE')
    with tempfile.TemporaryDirectory(prefix='bob-document-') as tmp:
        work=Path(tmp); source=work/('source.'+extension);source.write_bytes(data)
        if extension!='pdf':
            # Office conversion is opt-in through an installed, operator-managed tool.
            office=shutil.which('libreoffice') or shutil.which('soffice')
            if not office:raise ValueError('DSH_DOCUMENT_RENDERER_UNAVAILABLE')
            sandbox=shutil.which('bwrap')
            if not sandbox:raise ValueError('DSH_DOCUMENT_SANDBOX_UNAVAILABLE')
            # A private profile prevents reuse of another user's running Office process.
            profile=work/'profile'; profile.mkdir()
            (profile/'user').mkdir()
            (profile/'user/registrymodifications.xcu').write_text(
                '<?xml version="1.0" encoding="UTF-8"?><oor:items xmlns:oor="http://openoffice.org/2001/registry">'
                '<item oor:path="/org.openoffice.Office.Common/Security/Scripting"><prop oor:name="MacroSecurityLevel" oor:op="fuse"><value>3</value></prop></item>'
                '<item oor:path="/org.openoffice.Office.Common/Load"><prop oor:name="UpdateLinkMode" oor:op="fuse"><value>0</value></prop></item></oor:items>',encoding='utf-8')
            try:
                isolated=[sandbox,'--unshare-all','--die-with-parent','--new-session','--clearenv','--setenv','PATH','/usr/bin:/bin','--setenv','HOME','/work','--setenv','LANG','C.UTF-8']
                for runtime in ['/usr','/bin','/lib','/lib64','/etc/fonts','/etc/ld.so.cache']:
                    if Path(runtime).exists():isolated+=['--ro-bind',runtime,runtime]
                isolated+=['--proc','/proc','--dev','/dev','--tmpfs','/tmp','--bind',str(work),'/work','--chdir','/work']
                completed=subprocess.run(isolated+[office,'-env:UserInstallation=file:///work/profile','--headless','--nologo','--nodefault','--norestore','--convert-to','pdf','--outdir','/work','/work/'+source.name],cwd=work,stdin=subprocess.DEVNULL,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,timeout=45)
            except subprocess.TimeoutExpired:raise ValueError('DSH_DOCUMENT_RENDER_TIMEOUT')
            source=work/'source.pdf'
            if completed.returncode or not source.is_file():raise ValueError('DSH_DOCUMENT_RENDER_FAILED')
            if source.stat().st_size>16*1024*1024:raise ValueError('DSH_FILE_TOO_LARGE')
        try:
            info=subprocess.run(['pdfinfo',str(source)],stdin=subprocess.DEVNULL,capture_output=True,timeout=10)
            match=re.search(rb'^Pages:\s+(\d+)\s*$',info.stdout,re.M)
            if info.returncode or not match:raise ValueError('DSH_DOCUMENT_RENDER_FAILED')
            count=int(match.group(1))
            if count<1 or count>30:raise ValueError('DSH_DOCUMENT_PAGE_LIMIT')
            rendered=subprocess.run(['pdftoppm','-f','1','-l',str(count),'-scale-to','1280','-jpeg','-jpegopt','quality=80',str(source),str(work/'page')],stdin=subprocess.DEVNULL,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,timeout=40)
            if rendered.returncode:raise ValueError('DSH_DOCUMENT_RENDER_FAILED')
        except subprocess.TimeoutExpired:raise ValueError('DSH_DOCUMENT_RENDER_TIMEOUT')
        pages=[];total=0
        for image in sorted(work.glob('page-*.jpg'),key=lambda path:int(path.stem.split('-')[-1])):
            total+=image.stat().st_size
            if total>budget:raise ValueError('DSH_FILE_TOO_LARGE')
            raw=image.read_bytes()
            pages.append({'number':int(image.stem.split('-')[-1]),'mime':'image/jpeg','data':base64.b64encode(raw).decode('ascii'),'bytes':len(raw)})
        if len(pages)!=count:raise ValueError('DSH_DOCUMENT_RENDER_FAILED')
        return {'pages':pages,'page_count':count,'renderer':'local-pdf-pages-v1'}


def _make_image_preview(data, ext, max_dim=1000, max_bytes=1024 * 1024):
    import io
    try:
        from PIL import Image
        resample = Image.Resampling.LANCZOS if hasattr(Image, 'Resampling') else Image.LANCZOS
        with Image.open(io.BytesIO(data)) as img:
            orig_w, orig_h = img.size
            needs_resize = max(orig_w, orig_h) > max_dim
            needs_compress = len(data) > max_bytes
            if not needs_resize and not needs_compress:
                return data, None
            work = img.copy()
            if needs_resize:
                work.thumbnail((max_dim, max_dim), resample)
            if work.mode not in ('RGB', 'RGBA', 'L'):
                work = work.convert('RGBA' if 'A' in work.getbands() else 'RGB')
            out = None
            mime = 'image/webp'
            for fmt, fmt_mime in (('WEBP', 'image/webp'), ('JPEG', 'image/jpeg')):
                try:
                    target = work.convert('RGB') if fmt == 'JPEG' and work.mode != 'RGB' else work
                    for q in (85, 72, 58, 45, 32):
                        buf = io.BytesIO()
                        save_kw = {'format': fmt, 'quality': q}
                        if fmt == 'WEBP':
                            save_kw['method'] = 4
                        target.save(buf, **save_kw)
                        candidate = buf.getvalue()
                        out = candidate
                        mime = fmt_mime
                        if len(candidate) <= max_bytes:
                            break
                    if out is not None:
                        break
                except Exception:
                    out = None
            if not out or (not needs_resize and len(out) >= len(data)):
                return data, None
            return out, {
                'preview_compressed': True,
                'preview_mime': mime,
                'preview_width': work.size[0],
                'preview_height': work.size[1],
                'original_bytes': len(data),
                'original_width': orig_w,
                'original_height': orig_h,
            }
    except Exception:
        return data, None

def preview_native_file(cfg):
    sid, requested, root, relative = _authorize_native_artifact(cfg)
    ext = relative.suffix.lower().lstrip('.')
    known = cfg.get('known') or {}
    want_original = bool(cfg.get('original') or known.get('original'))
    abs_path, st = _stat_artifact_safe(root, relative, max_bytes=MAX_STREAM_ARTIFACT_BYTES)
    pre_kind, pre_mime = _classify_preview_artifact(ext)
    if want_original:
        byte_limit = MAX_ORIGINAL_READ_BYTES
    elif ext in ('png', 'jpg', 'jpeg', 'webp', 'gif', 'svg', 'bmp', 'avif', 'pdf'):
        byte_limit = MAX_IMAGE_READ_BYTES
    elif ext in ('html', 'htm'):
        byte_limit = MAX_HTML_READ_BYTES
    elif pre_kind in ('video', 'audio', 'download', 'document'):
        byte_limit = MAX_INLINE_MEDIA_BYTES
    else:
        byte_limit = DEFAULT_READ_BYTES

    # Files larger than the inline JSON budget (up to MAX_STREAM_ARTIFACT_BYTES) are served
    # via the authenticated HTTP Range streaming endpoint instead of failing or OOMing base64.
    if st.st_size > byte_limit:
        stream_ver = hashlib.sha256(f'stream:{abs_path}:{st.st_size}:{st.st_mtime_ns}:{st.st_ctime_ns}'.encode('utf-8')).hexdigest()
        return {
            'path': requested,
            'resolved_path': relative.as_posix(),
            'session_id': sid,
            'extension': ext,
            'preview_kind': pre_kind,
            'preview_mime': pre_mime,
            'bytes': int(st.st_size),
            'version': stream_ver,
            'sha256': stream_ver,
            'source': 'current_workspace',
            'stream_only': True,
        }

    data = _read_artifact_bytes(root, relative, limit=byte_limit)
    kind, mime = _classify_preview_artifact(ext, sample_bytes=data)
    digest = hashlib.sha256(data).hexdigest()
    result = {
        'path': requested,
        'resolved_path': relative.as_posix(),
        'session_id': sid,
        'extension': ext,
        'preview_kind': kind,
        'preview_mime': mime,
        'bytes': len(data),
        'version': digest,
        'sha256': digest,
        'source': 'current_workspace',
    }
    if ext in ('png', 'jpg', 'jpeg', 'webp') and not want_original:
        preview_data, preview_meta = _make_image_preview(data, ext)
        if preview_meta:
            result.update(preview_meta)
            result['bytes'] = len(preview_data)
            result['version'] = hashlib.sha256((digest + ':preview-v1').encode()).hexdigest()
            data = preview_data
    if ext in ('html', 'htm') and not want_original:
        if len(data) > MAX_HTML_TARGET_BYTES:
            preview_data, preview_meta = _compress_html_preview(data)
            if preview_meta:
                result.update(preview_meta)
                result['bytes'] = len(preview_data)
                data = preview_data
        if len(data) > MAX_PREVIEW_OUTPUT_BYTES:
            result['stream_only'] = True
            return result
        bundle_budget = min(MAX_HTML_BUNDLE_BUDGET, max(0, MAX_PREVIEW_OUTPUT_BYTES - len(data)))
        resources, omitted = _html_resource_bundle(root, relative, data.decode('utf-8', errors='replace'), bundle_budget)
        result['resources'] = resources
        result['resources_unavailable'] = omitted
        html_tag = ':html-preview-v1' if result.get('preview_compressed') else ''
        result['version'] = hashlib.sha256((digest + html_tag + json.dumps([(x['url'], x['source_sha256']) for x in resources]) + json.dumps(omitted)).encode()).hexdigest()
    if ext in ('pdf', 'docx', 'xlsx', 'pptx', 'doc', 'xls', 'ppt', 'odt', 'ods', 'odp'):
        if ext == 'pdf':
            rendered_version = hashlib.sha256((digest + ':local-pdf-pages-v1').encode()).hexdigest()
            raw_version = hashlib.sha256((digest + ':raw-pdf-v1').encode()).hexdigest()
            if known.get('version') in (rendered_version, raw_version) and known.get('bytes') == len(data):
                result['version'] = known.get('version')
                result['not_modified'] = True
                return result
            try:
                doc_budget = max(2 * 1024 * 1024, MAX_PREVIEW_OUTPUT_BYTES - len(data))
                result['document'] = _document_preview(data, ext, doc_budget)
                result['version'] = rendered_version
            except ValueError as doc_err:
                if str(doc_err) in ('DSH_DOCUMENT_RENDERER_UNAVAILABLE', 'DSH_DOCUMENT_PAGE_LIMIT', 'DSH_FILE_TOO_LARGE'):
                    result['version'] = raw_version
                    result['pdf_native'] = True
                    result['document_fallback'] = str(doc_err)
                else:
                    raise
        else:
            rendered_version = hashlib.sha256((digest + ':local-pdf-pages-v1').encode()).hexdigest()
            raw_version = hashlib.sha256((digest + ':raw-doc-v1').encode()).hexdigest()
            if known.get('version') in (rendered_version, raw_version) and known.get('bytes') == len(data):
                result['version'] = known.get('version')
                result['not_modified'] = True
                return result
            try:
                result['document'] = _document_preview(data, ext, max(2 * 1024 * 1024, MAX_PREVIEW_OUTPUT_BYTES - len(data)))
                result['version'] = rendered_version
            except ValueError as doc_err:
                if str(doc_err) in ('DSH_DOCUMENT_RENDERER_UNAVAILABLE', 'DSH_DOCUMENT_SANDBOX_UNAVAILABLE', 'DSH_DOCUMENT_PAGE_LIMIT', 'DSH_FILE_TOO_LARGE'):
                    result['version'] = raw_version
                    result['preview_kind'] = 'download'
                    result['document_fallback'] = str(doc_err)
                else:
                    raise
    if known.get('version') == result['version'] and known.get('bytes') == len(data):
        result['not_modified'] = True
    else:
        result['data'] = base64.b64encode(data).decode('ascii')
    return result


def inspect_receipt(cfg):
    sid, rid = cfg.get('sessionId', ''), cfg.get('requestId', '')
    for r in _reconcile(sid):
        if r.get('request_id') != rid: continue
        # A local intent record alone is not proof that the remote tool accepted it.
        if 'text' not in r:
            return {'status':'unknown','session_id':sid,'request_id':rid}
        if r['text'] != cfg.get('text'): raise ValueError('HARNESS_REQUEST_CONFLICT')
        if r.get('execution_status') == 'unknown' and sid.startswith('codex:'):
            r = reconcile_codex_turn(r)
        state=r.get('execution_status','unknown')
        return {'status':'not_accepted' if state=='not_accepted' else 'unknown' if state=='unknown' else 'accepted',
                'execution_status':state,'session_id':sid,'request_id':rid}
    return {'status': 'unknown', 'session_id': sid, 'request_id': rid}

"""Native session driver, durable incremental receipts and conservative permissions."""
import hashlib
import uuid
import queue
import signal
import threading


_STREAM_SCHEMA_DONE = set()


def _stream_db():
    root = Path.home() / '.local/share/bob-native'
    root.mkdir(parents=True, exist_ok=True, mode=0o700)
    db_path = root / 'receipts.sqlite'
    db = sqlite3.connect(db_path, timeout=10)
    db.execute('PRAGMA synchronous=NORMAL')
    db.execute('PRAGMA busy_timeout=10000')
    key = str(db_path)
    if key not in _STREAM_SCHEMA_DONE:
        db.execute('PRAGMA journal_mode=WAL')
        db.execute('CREATE TABLE IF NOT EXISTS requests (id TEXT PRIMARY KEY, session TEXT NOT NULL, input_hash TEXT NOT NULL, body TEXT NOT NULL)')
        db.execute('CREATE TABLE IF NOT EXISTS events (sequence INTEGER PRIMARY KEY AUTOINCREMENT, request TEXT NOT NULL, session TEXT NOT NULL, kind TEXT NOT NULL, payload TEXT NOT NULL, at INTEGER NOT NULL)')
        db.execute('CREATE INDEX IF NOT EXISTS events_session ON events(session,sequence)')
        db.execute('CREATE TABLE IF NOT EXISTS acp_sessions (session_id TEXT PRIMARY KEY, harness TEXT NOT NULL, workspace TEXT NOT NULL, title TEXT NOT NULL, updated_at INTEGER NOT NULL)')
        _journal_schema(db)
        db.commit()
        _STREAM_SCHEMA_DONE.add(key)
    return db


def _setup_records_for_native(db, sid):
    if not isinstance(sid, str) or sid.startswith('setup:') or ':' not in sid:
        return []
    prefix, raw = sid.split(':', 1)
    harness = 'claude' if prefix == 'claude-jsonl' else prefix
    out = []
    for _, setup_sid, raw_body in db.execute("SELECT id, session, body FROM requests WHERE session LIKE 'setup:%'").fetchall():
        try:
            body = json.loads(raw_body)
        except Exception:
            continue
        if body.get('setup_harness') == harness and body.get('native_session_id') == raw:
            out.append((setup_sid, body))
    return out


def _reconcile_stream_record(db, target_sid, r):
    saved=db.execute('SELECT body FROM event_snapshots WHERE request=? AND session=?',(r['request_id'],target_sid)).fetchone()
    checkpoint=json.loads(saved[0]) if saved else {}
    if r.get('execution_status')=='unknown' and r.get('claude_wire'):
        recovered_activity={};progress={}
        recovered=_claude_wire_result(r,recovered_activity,progress)
        if not recovered and progress:
            observed=progress.get('text','');previous=r.get('reply_text','')
            address={'session_id':target_sid,'request_id':r['request_id']}
            if observed!=previous and observed.startswith(previous):
                r['reply_text']=observed
                db.execute('UPDATE requests SET body=? WHERE id=?',(json.dumps(r,ensure_ascii=False),r['request_id']))
                _append_event(db,address,'message_snapshot',{'text':observed})
            activity=progress.get('activity')
            if activity:
                activity['approvals']=checkpoint.get('activity',{}).get('approvals',[])
                # The lost controller cannot vouch that a pending tool is still running.
                for item in activity.get('items',[]):
                    if item.get('status')=='running':item['status']='unconfirmed'
                if activity!=checkpoint.get('activity'):
                    _append_event(db,address,'activity_snapshot',{'activity':activity})
        if recovered:
            checkpoint.update(native_terminal=recovered[0],native_terminal_text=recovered[1])
            if recovered_activity:
                recovered_activity['approvals']=checkpoint.get('activity',{}).get('approvals',[])
                _append_event(db,{'session_id':target_sid,'request_id':r['request_id']},'activity_snapshot',{'activity':recovered_activity})
    proven=checkpoint.get('native_terminal')
    if (target_sid.startswith('codex:') or r.get('setup_harness')=='codex') and r.get('execution_status')=='unknown' and r.get('error_code')=='HARNESS_TIMEOUT' and not r.get('turn_start_requested') and not r.get('native_turn_id'):
        r.update(execution_status='not_accepted',reconciliation='timeout_before_turn_start')
        db.execute('UPDATE requests SET body=? WHERE id=?',(json.dumps(r,ensure_ascii=False),r['request_id']))
        _append_event(db,{'session_id':target_sid,'request_id':r['request_id']},'error',{'code':'HARNESS_NOT_ACCEPTED'})
        return
    if r.get('execution_status') == 'unknown' and proven in ('completed','cancelled'):
        text=checkpoint.get('native_terminal_text',checkpoint.get('text',r.get('reply_text','')))
        r.update(execution_status=proven,reply_text=text,ended_at=checkpoint.get('observed_at',_now()),error_code=None)
        db.execute('UPDATE requests SET body=? WHERE id=?',(json.dumps(r,ensure_ascii=False),r['request_id']))
        address={'session_id':target_sid,'request_id':r['request_id']}
        _append_event(db,address,'message_snapshot',{'text':text})
        _append_event(db,address,proven)
        return
    if r.get('execution_status') in ('not_accepted','unknown') and checkpoint.get('status') in ('accepted','running'):
        _append_event(db,{'session_id':target_sid,'request_id':r['request_id']},'error' if r['execution_status']=='not_accepted' else 'unknown',{'code':r.get('error_code') or 'HARNESS_NOT_ACCEPTED'})
        return
    if r.get('execution_status') in ('completed','cancelled','error') and checkpoint.get('status') in ('accepted','running','unknown'):
        address={'session_id':target_sid,'request_id':r['request_id']}
        _append_event(db,address,'message_snapshot',{'text':r.get('reply_text','')})
        _append_event(db,address,r['execution_status'])
        return
    if r.get('execution_status') in ('accepted','running','unknown') and checkpoint.get('status') in ('completed','cancelled','error'):
        r.update(execution_status=checkpoint['status'],reply_text=checkpoint.get('text',''),ended_at=checkpoint.get('observed_at',_now()))
        db.execute('UPDATE requests SET body=? WHERE id=?',(json.dumps(r,ensure_ascii=False),r['request_id']))
        return
    if r.get('execution_status') not in ('accepted','running') or _now()-r.get('started_at',0)<30000:return
    alive=False
    try:
        pid=int(r.get('pid') or 0)
        if pid>0:
            # Existence alone is not ownership (or proof of a live
            # worker on hosts without a readable process command line).
            if r.get('supervisor_token'):
                alive=_agy_process_owned(pid,r['supervisor_token'],target_sid)
            else:
                alive=_pid_has_cmdline_tokens(pid,(r['request_id'],))
    except (OSError,ValueError):pass
    if not alive:
        r.update(execution_status='unknown',error_code='HARNESS_PROCESS_LOST')
        db.execute('UPDATE requests SET body=? WHERE id=?',(json.dumps(r,ensure_ascii=False),r['request_id']))
        db.execute('INSERT INTO events(request,session,kind,payload,at) VALUES(?,?,?,?,?)',(r['request_id'],target_sid,'unknown',json.dumps({'code':'HARNESS_PROCESS_LOST'}),_now()))


def _stream_records(sid):
    with closing(_stream_db()) as db, db:
        db.execute('BEGIN IMMEDIATE')
        _journal_sync(db)
        records=[json.loads(r[0]) for r in db.execute('SELECT body FROM requests WHERE session=?', (sid,))]
        seen_ids={r.get('request_id') for r in records if r.get('request_id')}
        for r in records:
            _reconcile_stream_record(db, sid, r)
        if isinstance(sid, str) and not sid.startswith('setup:'):
            for setup_sid, sr in _setup_records_for_native(db, sid):
                _reconcile_stream_record(db, setup_sid, sr)
                srid = sr.get('request_id')
                if srid and srid not in seen_ids:
                    records.append(sr)
                    seen_ids.add(srid)
        return records


def _stream_update(rid, **fields):
    with closing(_stream_db()) as db, db:
        db.execute('BEGIN IMMEDIATE')
        row = db.execute('SELECT body FROM requests WHERE id=?', (rid,)).fetchone()
        if not row:
            raise ValueError('HARNESS_RECEIPT_MISSING')
        body = json.loads(row[0]); body.update(fields)
        db.execute('UPDATE requests SET body=? WHERE id=?', (json.dumps(body, ensure_ascii=False), rid))
        return body


def _stream_event(cfg, kind, payload=None):
    with closing(_stream_db()) as db,db:
        db.execute('BEGIN IMMEDIATE')
        claude_activity=(kind=='source_event' and (payload or {}).get('source')=='claude-stream-json')
        def current_activity():
            row=db.execute('SELECT body FROM event_snapshots WHERE request=? AND session=?',(cfg['request_id'],cfg['session_id'])).fetchone()
            return json.loads(row[0]).get('activity') if row else None
        previous=current_activity() if claude_activity else None
        _append_event(db,cfg,kind,payload)
        if claude_activity:
            activity=current_activity()
            if activity is not None and activity!=previous:
                _append_event(db,cfg,'activity_snapshot',{'activity':activity})


# Event replay is a bounded transport cache. Requests remain the durable ledger.
EVENT_MAX_ROWS = 20000
EVENT_MAX_BYTES = 16 * 1024 * 1024
EVENT_KEEP_MS = 7 * 24 * 3600 * 1000
SNAPSHOT_MAX_ROWS = 256
SNAPSHOT_MAX_BYTES = 64 * 1024 * 1024
EVENT_PAGE_BYTES = 1536 * 1024

def _journal_schema(db):
    db.execute('CREATE TABLE IF NOT EXISTS event_meta(id INTEGER PRIMARY KEY CHECK(id=1),epoch TEXT NOT NULL,projected INTEGER NOT NULL DEFAULT 0,floor INTEGER NOT NULL DEFAULT 0)')
    db.execute('INSERT OR IGNORE INTO event_meta(id,epoch) VALUES(1,?)',(os.urandom(16).hex(),))
    db.execute('CREATE TABLE IF NOT EXISTS event_snapshots(request TEXT PRIMARY KEY,session TEXT NOT NULL,sequence INTEGER NOT NULL,body TEXT NOT NULL,at INTEGER NOT NULL)')
    db.execute('CREATE INDEX IF NOT EXISTS snapshots_session ON event_snapshots(session,sequence)')
    db.execute('CREATE TABLE IF NOT EXISTS event_size(id INTEGER PRIMARY KEY CHECK(id=1),rows INTEGER NOT NULL,bytes INTEGER NOT NULL)')
    db.execute('INSERT OR IGNORE INTO event_size SELECT 1,COUNT(*),COALESCE(SUM(length(CAST(payload AS BLOB))),0) FROM events')
    db.execute('CREATE TRIGGER IF NOT EXISTS event_size_add AFTER INSERT ON events BEGIN UPDATE event_size SET rows=rows+1,bytes=bytes+length(CAST(NEW.payload AS BLOB)) WHERE id=1; END')
    db.execute('CREATE TRIGGER IF NOT EXISTS event_size_del AFTER DELETE ON events BEGIN UPDATE event_size SET rows=rows-1,bytes=bytes-length(CAST(OLD.payload AS BLOB)) WHERE id=1; END')

def _journal_fold(db, row):
    seq,rid,sid,kind,raw,at=row
    payload=json.loads(raw)
    old=db.execute('SELECT body FROM event_snapshots WHERE request=? AND session=?',(rid,sid)).fetchone()
    body=json.loads(old[0]) if old else {'request_id':rid,'session_id':sid,'text':'','status':'unknown'}
    # A delayed transport frame cannot reopen a confirmed terminal execution.
    if body.get('status') in ('completed','cancelled','error') and kind not in ('message_snapshot','activity_snapshot','recovery_state'):return
    # Preserve official terminal evidence in the bounded snapshot so a worker
    # dying between receipt and projection can be reconciled without replay.
    if kind=='source_event' and payload.get('source')=='claude-stream-json' and sid.startswith('claude-jsonl:'):
        frame=payload.get('frame') or {}
        if frame.get('session_id')==sid.split(':',1)[1]:
            activity=_project_claude_activity(body.get('activity'),frame)
            if activity is not None:body['activity']=activity
        response=frame.get('response') or {}
        if frame.get('type')=='control_response' and response.get('request_id')=='bob-cancel-'+rid and response.get('subtype')=='success':
            body['claude_interrupt_ack']=True
        if frame.get('type')=='result' and frame.get('session_id')==sid.split(':',1)[1]:
            if frame.get('terminal_reason')=='aborted_streaming':
                body['claude_aborted_result']=True
            elif frame.get('subtype')=='success' and not frame.get('is_error'):
                body['native_terminal']='completed'
                if isinstance(frame.get('result'),str):body['native_terminal_text']=frame['result'][:262144]
        if body.get('claude_interrupt_ack') and body.get('claude_aborted_result'):
            body['native_terminal']='cancelled'
    if kind in ('source_event','permission_decision') and payload.get('source')=='agy-acp' and sid.startswith('agy:'):
        params=payload.get('params') or {}
        record=db.execute('SELECT body FROM requests WHERE id=? AND session=?',(rid,sid)).fetchone()
        execution=json.loads(record[0]) if record else {}
        serial=payload.get('acp_request_id')
        bound=type(serial) is int and type(execution.get('acp_request_id')) is int and serial==execution['acp_request_id']
        if bound and params.get('sessionId')==sid.split(':',1)[1]:
            frame={'method':payload.get('method'),'params':params}
            if 'source_request_id' in payload:frame['id']=payload['source_request_id']
            activity=_project_agy_activity(body.get('activity'),frame,payload.get('local_decision'))
            if activity is not None:body['activity']=activity
            update=params.get('update') or {};content=update.get('content') or {}
            if payload.get('method')=='session/update' and update.get('sessionUpdate')=='agent_message_chunk' and content.get('type')=='text' and isinstance(content.get('text'),str):
                body['agy_source_text']=body.get('agy_source_text','')+content['text']
                if len(body['agy_source_text'])>262144:raise ValueError('HARNESS_OUTPUT_LIMIT')
        if bound and payload.get('method')=='session/prompt_result' and payload.get('session_id')==sid:
            terminal={'end_turn':'completed','cancelled':'cancelled'}.get(payload.get('stop_reason'))
            if terminal:
                body['native_terminal']=terminal
                body['native_terminal_text']=body.get('agy_source_text',body.get('text',''))
    if kind=='recovery_state' and type(payload.get('pending')) is bool:body['recovery_pending']=payload['pending']
    if kind=='activity_snapshot':body['activity']=payload.get('activity') or {}
    if kind=='message_snapshot':body['text']=str(payload.get('text') or '')
    elif kind=='text_delta':body['text']+=str(payload.get('text') or '')
    if len(body['text'])>262144:raise ValueError('HARNESS_OUTPUT_LIMIT')
    if kind=='accepted':body['cancel_supported']=payload.get('cancel_supported') is True
    if kind in ('accepted','running','completed','cancelled','error','unknown'):body['status']=kind
    elif kind=='text_delta':body['status']='running'
    if kind=='cancel_requested':body['cancel_pending']=True
    if kind in ('completed','cancelled','error','unknown'):body['cancel_pending']=False
    if (kind in ('completed','cancelled','error','unknown') or body.get('status') in ('completed','cancelled','error')) and body.get('activity'):
        for item in body['activity'].get('items',[]):
            if item.get('status')=='running':item['status']='unconfirmed'
        for approval in body['activity'].get('approvals',[]):
            if approval.get('status') in ('pending','queued'):approval['status']='unconfirmed'
    if payload.get('code'):body['code']=payload['code']
    body.update(sequence=seq,observed_at=at)
    db.execute('INSERT OR REPLACE INTO event_snapshots VALUES(?,?,?,?,?)',(rid,sid,seq,json.dumps(body,ensure_ascii=False),at))

def _journal_sync(db):
    projected=db.execute('SELECT projected FROM event_meta WHERE id=1').fetchone()[0]
    # Also projects events written by an older worker during a rolling upgrade.
    while True:
        rows=db.execute('SELECT sequence,request,session,kind,payload,at FROM events WHERE sequence>? ORDER BY sequence LIMIT 256',(projected,)).fetchall()
        if not rows:break
        for row in rows:_journal_fold(db,row)
        projected=rows[-1][0]
        db.execute('UPDATE event_meta SET projected=? WHERE id=1',(projected,))
    return projected

def _journal_prune(db):
    # Never prune before projecting; a reset must have a replacement baseline.
    cutoff=_now()-EVENT_KEEP_MS
    old=db.execute('SELECT MAX(sequence) FROM events WHERE at<?',(cutoff,)).fetchone()[0] or 0
    count,size=db.execute('SELECT rows,bytes FROM event_size WHERE id=1').fetchone()
    end=old
    if count>EVENT_MAX_ROWS or size>EVENT_MAX_BYTES:
        for seq,n in db.execute('SELECT sequence,length(CAST(payload AS BLOB)) FROM events ORDER BY sequence'):
            if count<=EVENT_MAX_ROWS and size<=EVENT_MAX_BYTES:break
            count-=1;size-=n;end=max(end,seq)
    if end:
        db.execute('DELETE FROM events WHERE sequence<=?',(end,))
        db.execute('UPDATE event_meta SET floor=MAX(floor,?) WHERE id=1',(end,))
    # These snapshots are recoverable projections, never the send/unknown ledger.
    rows=db.execute('SELECT request,at,length(CAST(body AS BLOB)) FROM event_snapshots ORDER BY at DESC,sequence DESC').fetchall()
    count=size=0
    for rid,at,n in rows:
        count+=1;size+=n
        if count>SNAPSHOT_MAX_ROWS or size>SNAPSHOT_MAX_BYTES or at<cutoff:
            db.execute('DELETE FROM event_snapshots WHERE request=?',(rid,))

def _append_event(db,cfg,kind,payload=None):
    raw=json.dumps(payload or {},ensure_ascii=False)
    if len(raw.encode('utf-8'))>1100*1024:raise ValueError('HARNESS_OUTPUT_LIMIT')
    db.execute('INSERT INTO events(request,session,kind,payload,at) VALUES(?,?,?,?,?)',(cfg['request_id'],cfg['session_id'],kind,raw,_now()))
    _journal_sync(db)
    _journal_prune(db)

def _recovery_snapshots(db,sid,extra_sids=()):
    target_sids=[sid,*extra_sids]
    placeholders=','.join('?' for _ in target_sids)
    records={r['request_id']:r for (raw,) in db.execute(f'SELECT body FROM requests WHERE session IN ({placeholders})',target_sids) for r in [json.loads(raw)]}
    snapshots={}
    for (raw,) in db.execute(f'SELECT body FROM event_snapshots WHERE session IN ({placeholders}) ORDER BY sequence DESC',target_sids):
        r=json.loads(raw)
        r['session_id']=sid
        snapshots[r['request_id']]=r
    # An evicted transport snapshot cannot erase a pending/unknown receipt.
    for rid,r in records.items():
        if r.get('execution_status') not in ('accepted','running','unknown'):continue
        if rid not in snapshots:
            snapshots[rid]={'request_id':rid,'session_id':sid,'text':r.get('reply_text',''),'status':r['execution_status'],'observed_at':r.get('ended_at',r.get('started_at',0)),'cancel_supported':r.get('cancel_supported',False),'cancel_pending':bool(r.get('cancel_requested_at'))}
    ordered=sorted(snapshots.values(),key=lambda r:(r.get('status') in ('accepted','running','unknown'),r.get('observed_at',0)),reverse=True)
    result=[];size=0;omitted=False
    for r in ordered:
        n=len(json.dumps(r,ensure_ascii=False).encode('utf-8'))
        if len(result)>=32 or size+n>EVENT_PAGE_BYTES:omitted=True;continue
        result.append(r);size+=n
    return result,omitted

def read_native_events(cfg):
    sid=cfg['sessionId'];after=max(0,int(cfg.get('after') or 0))
    external=touch_external_observer(sid) if cfg.get('observeExternal') else 'history_only'
    _stream_records(sid)
    with closing(_stream_db()) as db,db:
        db.execute('BEGIN IMMEDIATE');head=_journal_sync(db);_journal_prune(db)
        setup_sids=sorted({s for s,_ in _setup_records_for_native(db,sid)}) if isinstance(sid,str) and not sid.startswith('setup:') else []
        target_sids=[sid,*setup_sids]
        epoch,_,floor=db.execute('SELECT epoch,projected,floor FROM event_meta WHERE id=1').fetchone()
        incoming=cfg.get('epoch')
        reset=(incoming is not None and incoming!=epoch) or after<floor or after>head
        if reset:
            snapshots,omitted=_recovery_snapshots(db,sid,setup_sids)
            return {'session_id':sid,'external_live':external,'epoch':epoch,'cursor':head,'reset':True,'reason':'resync_required','history_required':True,'snapshot_incomplete':omitted,'snapshots':snapshots,'events':[],'has_more':False}
        placeholders=','.join('?' for _ in target_sids)
        rows=db.execute(f'SELECT sequence,request,kind,payload,at FROM events WHERE session IN ({placeholders}) AND sequence>? ORDER BY sequence LIMIT 101',(*target_sids,after)).fetchall()
        events=[];size=0
        for n,r,k,p,at in rows[:100]:
            event={'sequence':n,'request_id':r,'session_id':sid,'kind':k,'payload':json.loads(p),'observed_at':at}
            added=len(json.dumps(event,ensure_ascii=False).encode('utf-8'))
            if size+added>EVENT_PAGE_BYTES:break
            events.append(event);size+=added
        more=len(events)<len(rows)
        return {'session_id':sid,'external_live':external,'epoch':epoch,'cursor':events[-1]['sequence'] if more and events else head,'events':events,'has_more':more,'reset':False}



def request_native_cancel(cfg):
    """Only cancel a Bob-owned request, never a process discovered by name."""
    sid, rid = cfg.get('sessionId'), cfg.get('requestId')
    if not sid or not rid: raise ValueError('HARNESS_REQUEST_REQUIRED')
    if rid == '__bob_release_holder__':
        if not sid.startswith(('codex:', 'pi:', 'agy:', 'claude-jsonl:')):
            raise ValueError('HARNESS_CANCEL_UNSUPPORTED')
        _stream_records(sid)
        sup_to_kill = None
        obs_to_kill = None
        with closing(_stream_db()) as db, db:
            db.execute('BEGIN IMMEDIATE')
            _agy_tables(db)
            _observer_table(db)
            for (raw_body,) in db.execute('SELECT body FROM requests WHERE session=?', (sid,)).fetchall():
                if json.loads(raw_body).get('execution_status') in ('accepted', 'running'):
                    return {'session_id': sid, 'request_id': rid, 'status': 'busy', 'released': False, 'reason': 'HARNESS_SESSION_BUSY'}
            if sid.startswith('agy:'):
                sup = db.execute('SELECT token, pid FROM agy_supervisors WHERE session=?', (sid,)).fetchone()
                db.execute('DELETE FROM agy_supervisors WHERE session=?', (sid,))
                if sup and _agy_process_owned(sup[1], sup[0], sid):
                    sup_to_kill = int(sup[1])
            elif sid.startswith('codex:'):
                obs = db.execute('SELECT pid FROM observers WHERE session=?', (sid,)).fetchone()
                db.execute('DELETE FROM observers WHERE session=?', (sid,))
                if obs and obs[0] and _observer_process_owned(obs[0], sid):
                    obs_to_kill = int(obs[0])
        if sup_to_kill:
            try:
                if hasattr(os, 'killpg') and hasattr(os, 'getpgid') and os.getpgid(sup_to_kill) == sup_to_kill:
                    os.killpg(sup_to_kill, signal.SIGTERM)
                else:
                    os.kill(sup_to_kill, signal.SIGTERM)
            except OSError:
                pass
        if obs_to_kill:
            try:
                os.kill(obs_to_kill, signal.SIGTERM)
            except OSError:
                pass
        return {'session_id': sid, 'request_id': rid, 'status': 'released', 'released': True}
    if rid == '__bob_ack_unknown__':
        if not sid.startswith(ALL_NATIVE_PREFIXES):
            raise ValueError('HARNESS_CANCEL_UNSUPPORTED')
        _stream_records(sid)
        cleared = 0
        now_ts = _now()
        with closing(_stream_db()) as db, db:
            db.execute('BEGIN IMMEDIATE')
            for req_id, raw_body in db.execute('SELECT id, body FROM requests WHERE session=?', (sid,)).fetchall():
                record = json.loads(raw_body)
                if record.get('execution_status') == 'unknown':
                    code = record.get('error_code') or 'HARNESS_UNKNOWN_ACKNOWLEDGED'
                    record.update(execution_status='error', error_code=code, acknowledged_at=now_ts, ended_at=record.get('ended_at') or now_ts)
                    db.execute('UPDATE requests SET body=? WHERE id=?', (json.dumps(record, ensure_ascii=False), req_id))
                    db.execute('INSERT INTO events(request,session,kind,payload,at) VALUES(?,?,?,?,?)', (req_id, sid, 'error', json.dumps({'code': code}), now_ts))
                    cleared += 1
        return {'session_id': sid, 'request_id': rid, 'status': 'acknowledged', 'cleared': cleared}
    with closing(_stream_db()) as db, db:
        db.execute('BEGIN IMMEDIATE')
        target_sid=sid
        row=db.execute('SELECT body FROM requests WHERE id=? AND session=?',(rid,sid)).fetchone()
        if not row and isinstance(sid,str) and not sid.startswith('setup:') and ':' in sid:
            prefix,raw=sid.split(':',1)
            harness='claude' if prefix=='claude-jsonl' else prefix
            srow=db.execute("SELECT session,body FROM requests WHERE id=? AND session LIKE 'setup:%'",(rid,)).fetchone()
            if srow:
                cand=json.loads(srow[1])
                if cand.get('setup_harness')==harness and cand.get('native_session_id')==raw:
                    target_sid=srow[0]
                    row=(srow[1],)
        if not row: raise ValueError('HARNESS_RECEIPT_MISSING')
        record=json.loads(row[0]);state=record.get('execution_status')
        if state in ('completed','cancelled','error'):
            return {'session_id':sid,'request_id':rid,'status':state}
        if state not in ('accepted','running'): raise ValueError('HARNESS_CANCEL_UNCONFIRMED')
        if not sid.startswith(('codex:','pi:','agy:','claude-jsonl:')) or not record.get('cancel_supported'): raise ValueError('HARNESS_CANCEL_UNSUPPORTED')
        if not record.get('cancel_requested_at'):
            record['cancel_requested_at']=_now()
            db.execute('UPDATE requests SET body=? WHERE id=?',(json.dumps(record,ensure_ascii=False),rid))
            db.execute('INSERT INTO events(request,session,kind,payload,at) VALUES(?,?,?,?,?)',(rid,target_sid,'cancel_requested','{}',_now()))
    return {'session_id':sid,'request_id':rid,'status':'cancel_requested'}


def cancel_policy_executions(tool):
    # Only Bob-owned receipts; never signal independently started terminals.
    with closing(_stream_db()) as db:
        rows=db.execute('SELECT id,session,body FROM requests').fetchall()
    count=0
    for rid,sid,body in rows:
        record=json.loads(body)
        harness=record.get('setup_harness') or sid.split(':',1)[0]
        if harness=='claude-jsonl':harness='claude'
        if harness!=tool or record.get('execution_status') not in ('accepted','running'):
            continue
        _stream_update(rid,cancel_requested_at=_now(),cancel_reason='TOOL_DISABLED')
        count+=1
    return {'cancel_requested':count}

def _policy_disabled(cfg):
    path = cfg.get('policy_path')
    if not path:
        return False
    tool = cfg.get('new_harness') or cfg.get('session_id','').split(':',1)[0]
    if tool == 'claude-jsonl': tool = 'claude'
    try:
        p = json.loads(Path(path).read_text(encoding='utf-8'))
        return not p.get('devices',{}).get('local',{}).get(tool,p.get('tools',{}).get(tool,True))
    except FileNotFoundError:
        return False
    except Exception:
        return True

def _cancel_requested(rid):
    if _policy_disabled(globals().get('_worker_policy',{})):
        return True
    with closing(_stream_db()) as db:
        row=db.execute('SELECT body FROM requests WHERE id=?',(rid,)).fetchone()
    return bool(row and json.loads(row[0]).get('cancel_requested_at'))


class NativePipe:
    def __init__(self, command, cwd, env):
        self.p = subprocess.Popen(command, cwd=cwd, env=env, stdin=subprocess.PIPE,
            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, start_new_session=True)
        self.q = queue.Queue(maxsize=256)
        self.reader_done = threading.Event()
        self.reader_error = None
        def reader():
            try:
                while True:
                    line = self.p.stdout.readline(64*1024*1024+1)
                    if not line: break
                    if len(line)>64*1024*1024:
                        self.reader_error = 'HARNESS_OUTPUT_LIMIT'
                        raise ValueError('HARNESS_OUTPUT_LIMIT')
                    self.q.put(json.loads(line), timeout=10)
            except Exception:
                pass
            finally:
                try: self.q.put(None, timeout=1)
                except queue.Full: pass
                self.reader_done.set()
        threading.Thread(target=reader, daemon=True).start()

    def send(self, frame):
        self.p.stdin.write((json.dumps(frame, ensure_ascii=False)+'\n').encode('utf-8'))
        self.p.stdin.flush()

    def receive(self, timeout=120):
        try: frame = self.q.get(timeout=timeout)
        except queue.Empty:
            # EOF sentinel may not fit in a full queue; report it after draining.
            if self.reader_done.is_set(): raise ValueError(getattr(self, 'reader_error', None) or 'HARNESS_PROCESS_EXITED') from None
            if timeout <= 0.5: return None
            raise ValueError('HARNESS_TIMEOUT') from None
        if frame is None: raise ValueError(getattr(self, 'reader_error', None) or 'HARNESS_PROCESS_EXITED')
        return frame

    def close(self):
        try: self.p.stdin.close()
        except (OSError, ValueError): pass
        try: self.p.wait(timeout=3)
        except subprocess.TimeoutExpired:
            if hasattr(os, 'killpg'):
                try: os.killpg(self.p.pid, signal.SIGTERM)
                except ProcessLookupError: pass
                try: self.p.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    try: os.killpg(self.p.pid, signal.SIGKILL)
                    except ProcessLookupError: pass
                    try: self.p.wait(timeout=3)
                    except subprocess.TimeoutExpired: pass
            else:
                try: self.p.terminate()
                except OSError: pass
                try: self.p.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    try: self.p.kill()
                    except OSError: pass
                    try: self.p.wait(timeout=3)
                    except subprocess.TimeoutExpired: pass



CLAUDE_WIRE_RELAY = r"""
import sys,json,subprocess,threading,os,sqlite3
from pathlib import Path
cfg=json.loads(sys.argv[1]);limit=8*1024*1024
root=Path(cfg['path']).parent
quota=sqlite3.connect(root/'quota.sqlite',timeout=10)
header=(json.dumps(cfg['identity'])+'\n').encode()
with quota:
    quota.execute('BEGIN IMMEDIATE')
    files=list(root.glob('*.jsonl'))
    if len(files)>=128 or sum(f.stat().st_size for f in files)+len(header)>64*1024*1024:raise ValueError('HARNESS_RECEIPT_CAPACITY')
    fd=os.open(cfg['path'],os.O_WRONLY|os.O_CREAT|os.O_EXCL,0o600)
    log=os.fdopen(fd,'wb',buffering=0);log.write(header)
size=len(header)
def persist(line):
    global size
    with quota:
        quota.execute('BEGIN IMMEDIATE')
        if size+len(line)>limit or sum(f.stat().st_size for f in root.glob('*.jsonl'))+len(line)>64*1024*1024:return False
        log.write(line);size+=len(line)
    return True
child=subprocess.Popen(cfg['command'],stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.DEVNULL)
def input_loop():
    try:
        while True:
            line=sys.stdin.buffer.readline(limit+1)
            if not line or len(line)>limit:break
            child.stdin.write(line);child.stdin.flush()
    except (OSError,ValueError):pass
    finally:
        try:child.stdin.close()
        except (OSError,ValueError):pass
threading.Thread(target=input_loop,daemon=True).start()
forward=True
try:
    while True:
        line=child.stdout.readline(limit+1)
        if not line:break
        if len(line)>limit:break
        if not persist(line):break
        if forward:
            try:sys.stdout.buffer.write(line);sys.stdout.buffer.flush()
            except (BrokenPipeError,OSError):forward=False
finally:
    log.close();quota.close()
    if child.poll() is None:
        child.terminate()
        try:child.wait(timeout=3)
        except subprocess.TimeoutExpired:child.kill();child.wait(timeout=3)
    done=Path(cfg['path']).with_suffix('.done')
    fd=os.open(str(done)+'.next',os.O_WRONLY|os.O_CREAT|os.O_EXCL,0o600)
    with os.fdopen(fd,'w',encoding='utf-8') as f:json.dump(cfg['identity'],f)
    os.replace(str(done)+'.next',done)
"""

def _claude_wire_path(rid):
    return Path.home()/'.local/share/bob-native/claude-wire'/(hashlib.sha256(rid.encode()).hexdigest()+'.jsonl')

def _claude_prune_wire():
    root=_claude_wire_path('').parent
    if not root.is_dir():return 0
    removed=0
    with closing(sqlite3.connect(root/'quota.sqlite',timeout=10)) as quota,quota:
        quota.execute('BEGIN IMMEDIATE')
        records=[]
        with closing(_stream_db()) as db:
            for candidate in list(root.glob('*.jsonl'))[:128]:
                try:
                    if candidate.is_symlink():continue
                    with candidate.open('rb') as f:header=json.loads(f.readline(2049))
                    rid=header.get('request_id')
                    if not isinstance(rid,str) or len(rid)>200 or _claude_wire_path(rid)!=candidate:continue
                    row=db.execute('SELECT body FROM requests WHERE id=?',(rid,)).fetchone()
                    if row:records.append(json.loads(row[0]))
                except (OSError,ValueError,TypeError):continue
        for record in records:
            if not record.get('claude_wire') or record.get('execution_status') not in ('completed','cancelled'):continue
            ended=record.get('ended_at')
            if not isinstance(ended,(int,float)) or _now()-ended<7*24*3600*1000:continue
            path=_claude_wire_path(record['request_id']);done=path.with_suffix('.done')
            try:
                if path.is_symlink() or done.is_symlink() or not path.is_file() or done.stat().st_size>2048:continue
                expected={'session_id':record['session_id'],'request_id':record['request_id'],'user_uuid':record.get('native_user_message_id')}
                if json.loads(done.read_text(encoding='utf-8'))!=expected:continue
                result=_claude_wire_result(record)
                if result!=(record['execution_status'],record.get('reply_text','')):continue
                path.unlink();done.unlink();removed+=1
            except (OSError,ValueError,TypeError):continue
    return removed


def _claude_durable_pipe(command,cwd,env,sid,rid):
    path=_claude_wire_path(rid);path.parent.mkdir(parents=True,exist_ok=True,mode=0o700)
    _claude_prune_wire()
    # Refuse new capture when the bounded spool is full; never delete live work.
    if len(list(path.parent.glob('*.jsonl')))>=128 or sum(f.stat().st_size for f in path.parent.glob('*.jsonl'))>=64*1024*1024:
        raise ValueError('HARNESS_RECEIPT_CAPACITY')
    user_uuid=str(uuid.uuid5(uuid.NAMESPACE_URL,'bob-native:'+sid+':'+rid))
    identity={'session_id':sid,'request_id':rid,'user_uuid':user_uuid}
    _stream_update(rid,native_user_message_id=user_uuid,claude_wire=True)
    return NativePipe([sys.executable,'-u','-c',CLAUDE_WIRE_RELAY,json.dumps({'path':str(path),'identity':identity,'command':command})],cwd,env)

def _project_claude_activity(previous, frame):
    """Project structured tool blocks only; never infer success from prose."""
    message=frame.get('message') or {}
    blocks=message.get('content')
    if frame.get('type') not in ('assistant','user') or not isinstance(blocks,list):return previous
    activity=json.loads(json.dumps(previous or {'items':[],'approvals':[],'partial':False}))
    entries=activity['items']
    for block in blocks:
        if not isinstance(block,dict):continue
        kind=block.get('type')
        identity=block.get('id') if kind=='tool_use' else block.get('tool_use_id')
        if kind not in ('tool_use','tool_result') or not isinstance(identity,str) or not identity or len(identity)>128:continue
        old=next((x for x in entries if x['id']==identity),None)
        if kind=='tool_use':
            if old:continue
            entries.append({'id':identity,'type':'tool','label':str(block.get('name') or 'tool')[:512],'status':'running'})
        else:
            state='error' if block.get('is_error') is True else 'completed'
            if old:old['status']=state
            else:entries.append({'id':identity,'type':'tool','label':'tool','status':state})
        if len(entries)>64:del entries[:-64];activity['partial']=True
    return activity

def _claude_wire_result(record, activity_out=None, progress_out=None):
    if not record.get('claude_wire') or not record.get('native_user_message_id'):return None
    try:
        path=_claude_wire_path(record['request_id'])
        if path.is_symlink() or path.stat().st_size>8*1024*1024:return None
        with path.open('rb') as f:data=f.read(8*1024*1024+1)
        lines=data.splitlines(keepends=True)
        header=json.loads(lines[0]);sid=record['session_id'];rid=record['request_id']
        if header!={'session_id':sid,'request_id':rid,'user_uuid':record['native_user_message_id']}:return None
        text='';ack=False;aborted=False;identity=False;activity=None
        for line in lines[1:]:
            if not line.endswith(b'\n'):break
            frame=json.loads(line);raw=frame.get('session_id')
            if raw is not None:
                if raw!=sid.split(':',1)[1]:return None
                identity=True
            response=frame.get('response') or {}
            if frame.get('type')=='control_response' and response.get('request_id')=='bob-cancel-'+rid:
                ack=response.get('subtype')=='success'
            if identity:
                activity=_project_claude_activity(activity,frame)
                event=frame.get('event') or {};delta=event.get('delta') or {}
                if event.get('type')=='content_block_delta' and delta.get('type')=='text_delta':text+=delta.get('text','')
                if len(text)>262144:return None
                if frame.get('type')=='result':
                    if frame.get('subtype')=='success' and not frame.get('is_error') and isinstance(frame.get('result'),str):
                        if len(frame['result'])>262144:return None
                        if activity_out is not None and activity:activity_out.update(activity)
                        return 'completed',frame['result']
                    aborted=frame.get('terminal_reason')=='aborted_streaming'
            if identity and ack and aborted:
                if activity_out is not None and activity:activity_out.update(activity)
                return 'cancelled',text or record.get('reply_text','')
        # This is observed progress, not a confirmed execution outcome.
        # Publish only after the entire complete-frame prefix passed identity checks.
        if identity and progress_out is not None:
            progress_out.update(text=text,activity=activity)
    except (OSError,ValueError,KeyError,IndexError,TypeError):pass
    return None


def _read_codex_receipt_turn(pipe, raw, turn_id, on_event):
    """Bounded official summaries, then items for only the acknowledged turn.

    Exhaustion or unsupported pagination leaves the receipt unknown. Never fall
    back to a full-history read or infer a result from a neighbouring turn.
    """
    deadline=time.monotonic()+20;request_id=10;cursor=None;seen=set();found=None
    for _ in range(3):
        if time.monotonic()>=deadline:return None
        params={'threadId':raw,'limit':20,'sortDirection':'desc','itemsView':'summary'}
        if cursor:params['cursor']=cursor
        pipe.send({'id':request_id,'method':'thread/turns/list','params':params})
        page=_control_result(pipe,request_id,on_event);request_id+=1
        turns=page.get('data') or []
        if not isinstance(turns,list) or len(turns)>20:return None
        found=next((t for t in turns if t.get('id')==turn_id),None)
        if found:break
        cursor=page.get('nextCursor')
        if not isinstance(cursor,str) or not cursor or cursor in seen:return None
        seen.add(cursor)
    if not found or found.get('status') not in ('completed','failed','interrupted'):return None
    items=[];cursor=None;seen=set();size=0
    for _ in range(16):
        if time.monotonic()>=deadline:return None
        params={'threadId':raw,'turnId':turn_id,'limit':20,'sortDirection':'asc'}
        if cursor:params['cursor']=cursor
        pipe.send({'id':request_id,'method':'thread/items/list','params':params})
        page=_control_result(pipe,request_id,on_event);request_id+=1
        batch=page.get('data') or []
        if not isinstance(batch,list) or len(batch)>20:return None
        size+=len(json.dumps(batch,ensure_ascii=False).encode('utf-8'))
        if size>1048576:return None
        if any(not isinstance(e,dict) or e.get('turnId')!=turn_id or not isinstance(e.get('item'),dict) for e in batch):return None
        items.extend(e['item'] for e in batch);cursor=page.get('nextCursor')
        if not cursor:return dict(found,items=items)
        if not isinstance(cursor,str) or cursor in seen:return None
        seen.add(cursor)
    return None


def reconcile_codex_turn(record):
    """Read an exact acknowledged turn; never resume, prompt, or match by text."""
    raw=record['session_id'].split(':',1)[1]
    turn_id=record.get('native_turn_id')
    if not turn_id or record.get('native_session_id')!=raw: return record
    env=_augment_user_path()
    exe=shutil.which('codex',path=env['PATH'])
    if not exe: return record
    pipe=None
    try:
        pipe=NativePipe([exe,'app-server'],str(Path.home()),env)
        pipe.send({'id':1,'method':'initialize','params':{'clientInfo':{'name':'bob-receipt-reader','version':'1.0.1'},'capabilities':{'experimentalApi':True}}})
        def deny_request(frame):
            if 'id' in frame:
                pipe.send({'id':frame['id'],'error':{'code':-32000,'message':'Receipt inspection is read-only'}})
        _control_result(pipe,1,deny_request)
        pipe.send({'method':'initialized','params':{}})
        pipe.send({'id':2,'method':'thread/read','params':{'threadId':raw,'includeTurns':False}})
        thread=(_control_result(pipe,2,deny_request).get('thread') or {})
        if thread.get('id')!=raw:return record
        turn=_read_codex_receipt_turn(pipe,raw,turn_id,deny_request)
        if turn:
            status=turn.get('status')
            if status not in ('completed','failed','interrupted'):return record
            fold=CodexTurnStream(raw);fold.bind({'turn':{'id':turn_id}})
            for item in turn.get('items') or []:fold.completed_item(item)
            reply='\n\n'.join(t for t in fold.items.values() if t)
            if len(reply)>262144 or (status=='completed' and not reply.strip()):return record
            state={'completed':'completed','failed':'error','interrupted':'cancelled'}[status]
            with closing(_stream_db()) as db, db:
                db.execute('BEGIN IMMEDIATE')
                row=db.execute('SELECT body FROM requests WHERE id=? AND session=?',(record['request_id'],record['session_id'])).fetchone()
                if not row:return record
                current=json.loads(row[0])
                if current.get('execution_status')!='unknown' or current.get('native_turn_id')!=turn_id:return current
                current.update(execution_status=state,reply_text=reply,ended_at=_now(),reconciled_by='codex_bounded_turn_read')
                current.pop('error_code',None)
                if state!='completed':current['error_code']='HARNESS_TURN_'+status.upper()
                db.execute('UPDATE requests SET body=? WHERE id=?',(json.dumps(current,ensure_ascii=False),record['request_id']))
                snapshot=db.execute('SELECT body FROM event_snapshots WHERE request=? AND session=?',(record['request_id'],record['session_id'])).fetchone()
                previous=json.loads(snapshot[0]).get('activity') if snapshot else None
                activity=_activity_from_codex_turn(previous,turn)
                if activity is not None:_append_event(db,record,'activity_snapshot',{'activity':activity})
                for kind,payload in [('message_snapshot',{'text':reply}),(state,{'code':current.get('error_code')})]:
                    _append_event(db,record,kind,payload)
                return current
    except Exception:
        return record
    finally:
        if pipe:pipe.close()
    return record


class CodexTurnStream:
    """Fold only one acknowledged turn; final item text repairs missing deltas."""
    def __init__(self, thread_id):
        self.thread_id = thread_id
        self.turn_id = None
        self.items = {}
        self.completed_items = set()

    def bind(self, result):
        turn_id = (result.get('turn') or {}).get('id')
        if not isinstance(turn_id, str) or not turn_id:
            raise ValueError('HARNESS_IDENTITY_UNCONFIRMED')
        if self.turn_id is not None and self.turn_id != turn_id:
            raise ValueError('HARNESS_IDENTITY_UNCONFIRMED')
        self.turn_id = turn_id

    def completed_item(self, item):
        if item.get('type') != 'agentMessage': return
        item_id, text = item.get('id'), item.get('text')
        if not isinstance(item_id, str) or not item_id or not isinstance(text, str):
            raise ValueError('HARNESS_IDENTITY_UNCONFIRMED')
        self.items[item_id] = text
        self.completed_items.add(item_id)

    def fold(self, method, params):
        if params.get('threadId') != self.thread_id or not self.turn_id:
            return None, False
        turn = params.get('turn') or {}
        turn_id = turn.get('id') if method == 'turn/completed' else params.get('turnId')
        if turn_id != self.turn_id: return None, False
        terminal = False
        if method == 'item/agentMessage/delta':
            item_id, delta = params.get('itemId'), params.get('delta')
            if not isinstance(item_id, str) or not item_id or not isinstance(delta, str):
                raise ValueError('HARNESS_IDENTITY_UNCONFIRMED')
            if item_id not in self.completed_items:
                self.items[item_id] = self.items.get(item_id, '') + delta
        elif method == 'item/completed':
            self.completed_item(params.get('item') or {})
        elif method == 'turn/completed':
            if turn.get('status') != 'completed': raise ValueError('HARNESS_TURN_FAILED')
            # Some versions also return final items here; an empty items array
            # does not invalidate item/completed notifications already received.
            for item in turn.get('items') or []: self.completed_item(item)
            terminal = True
        else:
            return None, False
        text = '\n\n'.join(value for value in self.items.values() if value)
        if len(text) > 262144: raise ValueError('HARNESS_OUTPUT_LIMIT')
        return text, terminal


def _claude_initialize(pipe, raw, text):
    identity='bob-initialize-'+str(uuid.uuid4())
    pipe.send({'type':'control_request','request_id':identity,'request':{'subtype':'initialize','hooks':{}}})
    deadline=time.monotonic()+30
    while time.monotonic()<deadline:
        frame=pipe.receive(.5)
        if frame is None:continue
        response=frame.get('response') or {}
        if frame.get('type')=='control_response' and response.get('request_id')==identity:
            if response.get('subtype')!='success':raise ValueError('HARNESS_INITIALIZE_REJECTED')
            return
    raise ValueError('HARNESS_TIMEOUT')


def _claude_pid_has_remote_control(pid):
    try:
        p=int(pid or 0)
        if p<=0:return False
        raw_cmd=(Path('/proc')/str(p)/'cmdline').read_bytes()
        parts=[seg.decode('utf-8','ignore') for seg in raw_cmd.split(b'\x00') if seg]
        return any(arg in ('--remote-control','--rc','remote-control') or arg.startswith('--remote-control=') for arg in parts)
    except Exception:
        return False


def _compact_tool_arg_preview(raw_args):
    if isinstance(raw_args, str):
        s = raw_args.strip()
        if s.startswith('{'):
            try:
                raw_args = json.loads(s)
            except Exception:
                return s[:200]
        else:
            return s[:200]
    if isinstance(raw_args, dict):
        for k in ('command', 'cmd', 'script', 'file_path', 'path', 'filePath', 'url', 'query', 'repository_full_name'):
            v = raw_args.get(k)
            if isinstance(v, str) and v.strip():
                return v.strip().replace('\n', ' ')[:200]
        try:
            return json.dumps(raw_args, ensure_ascii=False)[:200]
        except Exception:
            return ''
    return ''


def _detect_jsonl_pending_tool(path_str, harness='', min_idle_secs=4.0):
    if not path_str:
        return {}
    p = Path(path_str)
    try:
        st = p.stat()
    except OSError:
        return {}
    if not stat.S_ISREG(st.st_mode) or st.st_size <= 0:
        return {}
    if min_idle_secs > 0 and (time.time() - st.st_mtime) < min_idle_secs:
        return {}
    try:
        with open(p, 'rb') as fh:
            if st.st_size > 32768:
                fh.seek(st.st_size - 32768)
                fh.readline()
            tail = fh.read().decode('utf-8', 'replace')
    except OSError:
        return {}
    pending = {}
    order = []
    explicit_wait = None
    for line in tail.splitlines():
        line = line.strip()
        if not line:
            continue
        try:
            o = json.loads(line)
        except Exception:
            continue
        if not isinstance(o, dict):
            continue
        otype = str(o.get('type') or '')
        payload = o.get('payload') if isinstance(o.get('payload'), dict) else {}
        ptype = str(payload.get('type') or '')
        # Codex JSONL events
        if otype == 'event_msg':
            if ptype in ('exec_approval_request', 'apply_patch_approval_request', 'request_user_input'):
                tool = str(payload.get('tool_name') or ptype)[:80]
                detail = _compact_tool_arg_preview(payload.get('command') or payload.get('message') or payload)
                explicit_wait = (tool, detail)
            elif ptype in ('task_complete', 'turn_aborted', 'agent_message'):
                pending.clear()
                order.clear()
                explicit_wait = None
        elif otype == 'response_item':
            if ptype in ('function_call', 'custom_tool_call'):
                cid = str(payload.get('call_id') or payload.get('id') or len(order))
                tname = str(payload.get('name') or 'tool')[:80]
                detail = _compact_tool_arg_preview(payload.get('arguments') or payload.get('input') or '')
                pending[cid] = (tname, detail)
                order.append(cid)
            elif ptype in ('function_call_output', 'custom_tool_call_output'):
                cid = str(payload.get('call_id') or payload.get('id') or '')
                pending.pop(cid, None)
                explicit_wait = None
            elif ptype == 'message' and payload.get('role') == 'assistant':
                pending.clear()
                order.clear()
                explicit_wait = None
        # Claude JSONL entries
        elif otype == 'assistant':
            msg = o.get('message') if isinstance(o.get('message'), dict) else o
            content = msg.get('content')
            saw_tool = False
            for tc in (msg.get('tool_calls') or []):
                if isinstance(tc, dict):
                    fn = tc.get('function') if isinstance(tc.get('function'), dict) else tc
                    cid = str(tc.get('id') or tc.get('call_id') or len(order))
                    tname = str(fn.get('name') or tc.get('name') or 'tool')[:80]
                    detail = _compact_tool_arg_preview(fn.get('arguments') or tc.get('input') or '')
                    pending[cid] = (tname, detail)
                    order.append(cid)
                    saw_tool = True
            if isinstance(content, list):
                for b in content:
                    if isinstance(b, dict) and b.get('type') == 'tool_use':
                        cid = str(b.get('id') or len(order))
                        tname = str(b.get('name') or 'tool')[:80]
                        detail = _compact_tool_arg_preview(b.get('input') or '')
                        pending[cid] = (tname, detail)
                        order.append(cid)
                        saw_tool = True
            if not saw_tool and ((isinstance(content, str) and content.strip()) or (isinstance(content, list) and any(isinstance(b, dict) and b.get('type') == 'text' and str(b.get('text') or '').strip() for b in content))):
                pending.clear()
                order.clear()
                explicit_wait = None
        elif otype == 'user':
            msg = o.get('message') if isinstance(o.get('message'), dict) else o
            content = msg.get('content')
            if isinstance(content, list):
                for b in content:
                    if isinstance(b, dict) and b.get('type') == 'tool_result':
                        cid = str(b.get('tool_use_id') or b.get('id') or '')
                        pending.pop(cid, None)
                        explicit_wait = None
        # Grok / generic flat JSONL entries
        elif otype in ('tool_call', 'function_call'):
            cid = str(o.get('id') or o.get('call_id') or len(order))
            tname = str(o.get('name') or 'tool')[:80]
            detail = _compact_tool_arg_preview(o.get('arguments') or o.get('input') or '')
            pending[cid] = (tname, detail)
            order.append(cid)
        elif otype in ('tool_result', 'function_call_output'):
            cid = str(o.get('tool_call_id') or o.get('call_id') or o.get('id') or '')
            if cid and cid in pending:
                pending.pop(cid, None)
            elif pending:
                pending.clear()
                order.clear()
            explicit_wait = None
    if explicit_wait is not None:
        return {
            'waiting_approval': True,
            'waiting_tool': explicit_wait[0],
            'waiting_detail': explicit_wait[1],
        }
    for cid in reversed(order):
        if cid in pending:
            tname, detail = pending[cid]
            return {
                'waiting_approval': True,
                'waiting_tool': tname,
                'waiting_detail': detail,
            }
    return {}


def _proc_tty(pid):
    if os.name != 'posix' or not pid:
        return ''
    try:
        p = int(pid)
        if p <= 0:
            return ''
        for fd_name in ('0', '1', '2'):
            try:
                target = os.readlink(f'/proc/{p}/fd/{fd_name}')
                if target.startswith('/dev/pts/') or target.startswith('/dev/tty'):
                    return target
            except OSError:
                continue
    except Exception:
        pass
    return ''


def _parse_tmux_permission_prompt(pane_text, already_waiting=False):
    if not isinstance(pane_text, str) or not pane_text.strip():
        return {}
    lines = pane_text.splitlines()
    tail = lines[-55:]
    opt_re = re.compile(r'^\s*([>❯›●•]?)\s*([1-6])[\.\)]\s+(.+?)\s*$')
    stop_re = re.compile(r'^\s*(?:↑/↓|esc\s+to\s+cancel|tab\s+amend|ctrl\+|enter\s+to|shift\+)', re.I)
    options = []
    first_opt_idx = None
    in_opts = False
    for idx, raw_ln in enumerate(tail):
        ln = raw_ln.rstrip()
        m = opt_re.match(ln)
        if m:
            num = int(m.group(2))
            if not in_opts:
                if num != 1:
                    continue
                in_opts = True
                first_opt_idx = idx
            elif num != len(options) + 1:
                if num == 1:
                    options = []
                    first_opt_idx = idx
                else:
                    break
            options.append({
                'index': num - 1,
                'key': str(num),
                'label': m.group(3).strip(),
                'selected': bool(m.group(1)),
            })
        elif in_opts:
            if not ln.strip() or stop_re.match(ln):
                break
            # Indented continuation line of previous option
            if options and (ln.startswith('   ') or ln.startswith('\t')):
                options[-1]['label'] = (options[-1]['label'] + ' ' + ln.strip())[:220]
            else:
                break
    if len(options) < 2:
        return {}
    tail_joined = '\n'.join(tail[max(0, (first_opt_idx or 0) - 18):]).lower()
    cue_words = (
        'requesting permission', 'run this command', 'do you want to', 'allow', 'approve',
        'yes, run', 'yes, and always', 'no, cancel', 'esc to cancel', 'needs you',
        'permission', 'confirm', 'proceed', 'reject', 'deny', '允许', '拒绝', '确认',
    )
    if not already_waiting and not any(w in tail_joined for w in cue_words):
        return {}
    if not any(o['selected'] for o in options):
        options[0]['selected'] = True
    # Extract compact command / prompt context right above first option
    cmd_lines = []
    if first_opt_idx is not None:
        header_slice = tail[max(0, first_opt_idx - 16):first_opt_idx]
        capture = False
        for hln in header_slice:
            s = hln.strip()
            if not s:
                continue
            low = s.lower()
            if 'requesting permission' in low or low in ('command', 'tool call', 'command:'):
                capture = True
                continue
            if low.startswith(('run this command', 'do you want to', 'allow this', 'proceed')):
                continue
            if capture:
                cmd_lines.append(s)
        if not cmd_lines:
            for hln in header_slice[-5:]:
                s = hln.strip()
                if s and not s.lower().startswith(('run this command', 'do you want to')):
                    cmd_lines.append(s)
    cmd_preview = ' '.join(cmd_lines).strip()[:240]
    return {
        'waiting_approval': True,
        'waiting_options': options[:6],
        'waiting_command': cmd_preview,
    }


def _inspect_tmux_pane_for_pid(pid, already_waiting=False):
    if os.name != 'posix' or not pid:
        return {}
    tty = _proc_tty(pid)
    if not tty:
        return {}
    try:
        lp = subprocess.run(
            ['tmux', 'list-panes', '-a', '-F', '#{pane_id}\t#{pane_tty}\t#{session_name}:#{window_index}.#{pane_index}'],
            stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=2,
        )
        if lp.returncode != 0 or not lp.stdout.strip():
            return {}
        pane_id = ''
        tmux_target = ''
        for row in lp.stdout.splitlines():
            parts = row.split('\t')
            if len(parts) >= 3 and parts[1].strip() == tty:
                pane_id = parts[0].strip()
                tmux_target = parts[2].strip()
                break
        if not pane_id:
            return {}
        out = {'tmux_pane': pane_id, 'tmux_target': tmux_target}
        cap = subprocess.run(
            ['tmux', 'capture-pane', '-p', '-t', pane_id, '-S', '-60'],
            stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=2,
        )
        if cap.returncode == 0 and cap.stdout:
            parsed = _parse_tmux_permission_prompt(cap.stdout, already_waiting=already_waiting)
            if parsed:
                out.update(parsed)
                out['can_remote_confirm'] = bool(parsed.get('waiting_options'))
        return out
    except Exception:
        return {}


def _apply_waiting_metadata(holder, waiting_info):
    if not isinstance(holder, dict) or not holder.get('busy'):
        return holder
    if isinstance(waiting_info, dict) and waiting_info.get('waiting_approval'):
        holder['waiting_approval'] = True
        holder['status'] = 'waiting_approval'
        if waiting_info.get('waiting_tool'):
            holder['waiting_tool'] = str(waiting_info['waiting_tool'])[:80]
        if waiting_info.get('waiting_step') is not None:
            holder['waiting_step'] = int(waiting_info['waiting_step'])
        if waiting_info.get('waiting_detail'):
            holder['waiting_detail'] = str(waiting_info['waiting_detail'])[:240]
    tmux_info = _inspect_tmux_pane_for_pid(holder.get('pid'), already_waiting=bool(holder.get('waiting_approval')))
    if tmux_info:
        if tmux_info.get('tmux_pane'):
            holder['tmux_pane'] = tmux_info['tmux_pane']
            holder['tmux_target'] = tmux_info.get('tmux_target') or ''
        if tmux_info.get('waiting_approval'):
            holder['waiting_approval'] = True
            holder['status'] = 'waiting_approval'
        if tmux_info.get('waiting_options'):
            holder['waiting_options'] = tmux_info['waiting_options']
            holder['can_remote_confirm'] = True
        if tmux_info.get('waiting_command') and not holder.get('waiting_detail'):
            holder['waiting_detail'] = tmux_info['waiting_command'][:240]
    return holder


def _inspect_claude_session_holder(exe, raw, env, jpath=''):
    holder = None
    try:
        result=subprocess.run([exe,'agents','--json'],cwd=str(Path.home()),env=env,
            stdin=subprocess.DEVNULL,capture_output=True,timeout=8)
        if not result.returncode and len(result.stdout)<=1048576:
            rows=json.loads(result.stdout)
            if isinstance(rows,list) and len(rows)<=1024:
                for row in rows:
                    if not isinstance(row,dict) or not isinstance(row.get('sessionId'),str) or not row['sessionId']:
                        continue
                    if row['sessionId']==raw:
                        pid=int(row.get('pid') or 0)
                        remote=_claude_pid_has_remote_control(pid)
                        st_txt=str(row.get('status') or 'idle')[:64]
                        holder={
                            'busy':True,
                            'pid':pid,
                            'name':str(row.get('name') or '')[:200],
                            'kind':str(row.get('kind') or 'interactive')[:64],
                            'status':st_txt,
                            'remote_control':remote,
                            'harness':'claude',
                            'mode':'claude_remote_control' if remote else 'claude_terminal',
                        }
                        if any(tok in st_txt.lower() for tok in ('wait','perm','approv','input','block')):
                            holder['waiting_approval']=True
                            holder['status']='waiting_approval'
                        break
    except Exception:
        pass
    if holder is None:
        for pid, argv in _iter_same_uid_procs():
            if _is_bob_owned_proc(pid):
                continue
            joined = '\0'.join(argv).lower()
            if any(tag in joined for tag in ('native_worker', 'external_observer', 'agy_supervisor', 'stream-json')):
                continue
            b0 = Path(argv[0]).name.lower() if argv else ''
            b1 = Path(argv[1]).name.lower() if len(argv) > 1 else ''
            if b0 not in ('claude', 'claude.exe') and not (b0 in ('node', 'node.exe', 'nodejs') and b1 in ('claude', 'claude.exe')):
                continue
            matched = any(raw in a for a in argv)
            if not matched:
                targets = _proc_fd_targets(pid)
                matched = any((jpath and t == jpath) or raw in t for t in targets)
            if matched:
                remote = _claude_pid_has_remote_control(pid)
                holder = {
                    'busy': True,
                    'pid': int(pid),
                    'name': 'Claude CLI',
                    'kind': 'interactive',
                    'status': 'running',
                    'remote_control': remote,
                    'harness': 'claude',
                    'mode': 'claude_remote_control' if remote else 'claude_terminal',
                }
                break
    if holder is None:
        return {'busy':False,'remote_control':False,'harness':'claude'}
    if not holder.get('remote_control') and not holder.get('waiting_approval') and jpath:
        _apply_waiting_metadata(holder, _detect_jsonl_pending_tool(jpath, 'claude'))
    return holder


def _release_claude_terminal_holder(exe, raw, env):
    holder=_inspect_claude_session_holder(exe,raw,env)
    if not holder.get('busy'):return holder
    if holder.get('remote_control'):raise ValueError('HARNESS_CLAUDE_REMOTE_CONTROL')
    pid=int(holder.get('pid') or 0)
    if pid<=0 or pid==os.getpid():raise ValueError('HARNESS_SESSION_BUSY')
    try:
        proc_dir=Path('/proc')/str(pid)
        if hasattr(os,'getuid') and proc_dir.exists() and proc_dir.stat().st_uid!=os.getuid():
            raise ValueError('HARNESS_SESSION_BUSY')
        parts=_proc_cmdline_parts(pid)
        cmdline=' '.join(parts).lower() if parts else 'claude'
        if 'claude' not in cmdline or 'native_worker' in cmdline:
            raise ValueError('HARNESS_SESSION_BUSY')
        _terminate_external_pid(pid)
    except ValueError:
        raise
    except OSError:
        pass
    deadline=time.monotonic()+3.5
    while time.monotonic()<deadline:
        time.sleep(0.25)
        holder=_inspect_claude_session_holder(exe,raw,env)
        if not holder.get('busy'):return holder
    return holder


def _safe_claude_holder(sid, jpath=''):
    if not isinstance(sid,str) or not sid.startswith('claude-jsonl:'):return None
    raw=sid.split(':',1)[1]
    env=_augment_user_path()
    exe=shutil.which('claude',path=env['PATH']) or 'claude'
    try:
        return _inspect_claude_session_holder(exe,raw,env,jpath)
    except Exception:
        return None


_WIN_PROCS_CACHE = {'at': 0.0, 'rows': {}}


def _win_split_cmdline(cmdline, fallback_name=''):
    if not isinstance(cmdline, str) or not cmdline.strip():
        return [fallback_name] if fallback_name else []
    try:
        import shlex
        parts = shlex.split(cmdline, posix=False)
        cleaned = [p[1:-1] if len(p) >= 2 and p[0] == '"' and p[-1] == '"' else p for p in parts if p]
        return cleaned if cleaned else ([fallback_name] if fallback_name else [])
    except Exception:
        return cmdline.split()


def _win_procs_snapshot(force=False):
    if os.name != 'nt':
        return {}
    now_t = time.monotonic()
    if not force and _WIN_PROCS_CACHE['rows'] and (now_t - _WIN_PROCS_CACHE['at']) < 2.0:
        return _WIN_PROCS_CACHE['rows']
    rows = {}
    try:
        ps_cmd = "Get-CimInstance Win32_Process | Where-Object { $_.Name -match 'codex|claude|agy|antigravity|node|python' } | Select-Object ProcessId,ParentProcessId,Name,CommandLine | ConvertTo-Json -Compress"
        res = subprocess.run(
            ['powershell', '-NoProfile', '-Command', ps_cmd],
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            timeout=4,
        )
        raw_out = (res.stdout or b'').decode('utf-8', 'replace').strip()
        if raw_out:
            parsed = json.loads(raw_out)
            items = parsed if isinstance(parsed, list) else ([parsed] if isinstance(parsed, dict) else [])
            for item in items:
                if not isinstance(item, dict):
                    continue
                try:
                    pid = int(item.get('ProcessId') or 0)
                    ppid = int(item.get('ParentProcessId') or 0)
                except (TypeError, ValueError):
                    continue
                if pid <= 0:
                    continue
                name = str(item.get('Name') or '')
                argv = _win_split_cmdline(item.get('CommandLine') or '', name)
                if argv:
                    rows[pid] = (ppid, name, argv)
    except Exception:
        pass
    _WIN_PROCS_CACHE['at'] = now_t
    _WIN_PROCS_CACHE['rows'] = rows
    return rows


def _win_file_holder_pids(path):
    if os.name != 'nt' or not path:
        return []
    p = Path(path)
    if not p.is_file():
        return []
    try:
        import ctypes
        from ctypes import wintypes
        rstrtmgr = ctypes.WinDLL('rstrtmgr.dll')
        class RM_UNIQUE_PROCESS(ctypes.Structure):
            _fields_ = [('dwProcessId', wintypes.DWORD), ('ProcessStartTime', wintypes.FILETIME)]
        class RM_PROCESS_INFO(ctypes.Structure):
            _fields_ = [
                ('Process', RM_UNIQUE_PROCESS),
                ('strAppName', wintypes.WCHAR * 256),
                ('strServiceShortName', wintypes.WCHAR * 64),
                ('ApplicationType', wintypes.DWORD),
                ('AppStatus', wintypes.ULONG),
                ('TSSessionId', wintypes.DWORD),
                ('bRestartable', wintypes.BOOL),
            ]
        sess = wintypes.DWORD(0)
        key = (wintypes.WCHAR * 64)()
        if rstrtmgr.RmStartSession(ctypes.byref(sess), 0, key) != 0:
            return []
        try:
            fp = ctypes.c_wchar_p(str(p))
            if rstrtmgr.RmRegisterResources(sess, 1, ctypes.byref(fp), 0, None, 0, None) != 0:
                return []
            needed = wintypes.UINT(0)
            count = wintypes.UINT(16)
            procs = (RM_PROCESS_INFO * 16)()
            reasons = wintypes.DWORD(0)
            rc = rstrtmgr.RmGetList(sess, ctypes.byref(needed), ctypes.byref(count), procs, ctypes.byref(reasons))
            if rc != 0:
                return []
            out = []
            for idx in range(min(int(count.value), 16)):
                pid = int(procs[idx].Process.dwProcessId)
                app = str(procs[idx].strAppName or '')
                if pid > 0:
                    out.append((pid, app))
            return out
        finally:
            rstrtmgr.RmEndSession(sess)
    except Exception:
        return []


def _win_file_lock_held(path):
    if os.name != 'nt' or not path:
        return False
    p = Path(path)
    if not p.is_file():
        return False
    try:
        import ctypes
        kernel32 = ctypes.windll.kernel32
        class OVERLAPPED(ctypes.Structure):
            _fields_ = [
                ('Internal', ctypes.c_void_p),
                ('InternalHigh', ctypes.c_void_p),
                ('Offset', ctypes.c_uint32),
                ('OffsetHigh', ctypes.c_uint32),
                ('hEvent', ctypes.c_void_p),
            ]
        h = kernel32.CreateFileW(str(p), 0xC0000000, 7, None, 3, 0x80, None)
        if h in (-1, 0xFFFFFFFFFFFFFFFF):
            err = ctypes.GetLastError()
            return err in (32, 33)
        try:
            ov = OVERLAPPED()
            ok = kernel32.LockFileEx(h, 3, 0, 1, 0, ctypes.byref(ov))
            if ok:
                kernel32.UnlockFileEx(h, 0, 1, 0, ctypes.byref(ov))
                return False
            return ctypes.GetLastError() in (32, 33)
        finally:
            kernel32.CloseHandle(h)
    except Exception:
        return False


def _terminate_external_pid(pid):
    p = int(pid or 0)
    if p <= 0 or p == os.getpid():
        raise ValueError('HARNESS_SESSION_BUSY')
    _WIN_PROCS_CACHE['at'] = 0.0
    if os.name == 'nt':
        try:
            os.kill(p, signal.SIGTERM)
            return
        except OSError:
            pass
        try:
            subprocess.run(
                ['taskkill', '/PID', str(p), '/T', '/F'],
                stdin=subprocess.DEVNULL,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                timeout=4,
            )
        except Exception:
            pass
        return
    os.kill(p, signal.SIGTERM)


def _proc_ppid(pid):
    if os.name == 'nt':
        row = _win_procs_snapshot().get(int(pid))
        return row[0] if row else 0
    try:
        for line in (Path('/proc') / str(int(pid)) / 'status').read_text(encoding='utf-8', errors='replace').splitlines():
            if line.startswith('PPid:'):
                return int(line.split(':', 1)[1].strip() or 0)
    except Exception:
        pass
    return 0


def _proc_cmdline_parts(pid):
    if os.name == 'nt':
        row = _win_procs_snapshot().get(int(pid))
        return list(row[2]) if row else []
    try:
        raw_cmd = (Path('/proc') / str(int(pid)) / 'cmdline').read_bytes()
        return [seg.decode('utf-8', 'ignore') for seg in raw_cmd.split(b'\x00') if seg]
    except Exception:
        return []


def _proc_fd_targets(pid, limit=256):
    targets = []
    try:
        fd_dir = Path('/proc') / str(int(pid)) / 'fd'
        for idx, fd in enumerate(fd_dir.iterdir()):
            if idx >= limit:
                break
            try:
                targets.append(os.readlink(fd))
            except OSError:
                pass
    except OSError:
        pass
    return targets


def _is_bob_owned_proc(pid):
    try:
        p = int(pid or 0)
        if p <= 0 or p == os.getpid():
            return True
        joined = '\0'.join(_proc_cmdline_parts(p)).lower()
        if any(tag in joined for tag in ('agy_supervisor', 'native_worker', 'external_observer', 'bob-receipt-reader')):
            return True
        ppid = _proc_ppid(p)
        if ppid > 1:
            pjoined = '\0'.join(_proc_cmdline_parts(ppid)).lower()
            if any(tag in pjoined for tag in ('agy_supervisor', 'native_worker', 'external_observer')):
                return True
    except Exception:
        pass
    return False


def _iter_same_uid_procs():
    if os.name == 'nt':
        my_pid = os.getpid()
        return [(pid, list(row[2])) for pid, row in _win_procs_snapshot().items() if pid != my_pid and row[2]]
    proc_root = Path('/proc')
    if not proc_root.is_dir():
        return []
    uid = os.getuid() if hasattr(os, 'getuid') else None
    rows = []
    for entry in proc_root.iterdir():
        if not entry.name.isdigit():
            continue
        try:
            if uid is not None and entry.stat().st_uid != uid:
                continue
            pid = int(entry.name)
            if pid == os.getpid():
                continue
            argv = _proc_cmdline_parts(pid)
            if argv:
                rows.append((pid, argv))
        except (OSError, ValueError):
            continue
    return rows


def _observer_process_owned(pid, sid):
    try:
        p = int(pid or 0)
        if p <= 0:
            return False
        if os.name == 'nt':
            joined = ' '.join(_proc_cmdline_parts(p))
            return 'external_observer' in joined and sid in joined
        os.kill(p, 0)
        argv = (Path('/proc') / str(p) / 'cmdline').read_bytes()
        return b'external_observer' in argv and sid.encode('utf-8') in argv
    except (OSError, ValueError):
        return False


def _codex_socket_pid_map():
    if not Path('/proc/net/unix').is_file():
        return {}
    inode_to_pid = {}
    for pid, argv in _iter_same_uid_procs():
        if Path(argv[0]).name != 'codex' or 'app-server' not in argv:
            continue
        for target in _proc_fd_targets(pid):
            if target.startswith('socket:[') and target.endswith(']'):
                inode_to_pid[target[8:-1]] = pid
    out = {}
    if not inode_to_pid:
        return out
    try:
        for line in Path('/proc/net/unix').read_text(encoding='utf-8', errors='replace').splitlines()[1:]:
            parts = line.split()
            if len(parts) > 7 and parts[6] in inode_to_pid and parts[7].startswith('/'):
                out.setdefault(parts[7], inode_to_pid[parts[6]])
    except OSError:
        pass
    return out


def _codex_writer_lock_candidates(raw, jpath=''):
    candidates = []
    seen = set()
    def _add(p):
        s = str(p)
        if s not in seen:
            seen.add(s)
            candidates.append(p)
    if jpath:
        try:
            jp = Path(jpath)
            for parent in jp.parents:
                if (parent / 'thread-writer-locks').is_dir():
                    _add(parent / 'thread-writer-locks' / f'{raw}.lock')
                    break
        except Exception:
            pass
    _add(Path.home() / '.codex' / 'thread-writer-locks' / f'{raw}.lock')
    return candidates


def _inspect_codex_session_holder(raw, jpath=''):
    if not isinstance(raw, str) or not raw:
        return {'busy': False, 'remote_control': False, 'harness': 'codex'}
    pipe = None
    try:
        pipe, thread = _open_loaded_codex(raw)
        if isinstance(thread, dict):
            turns = thread.get('turns') or []
            latest = turns[-1] if turns and isinstance(turns[-1], dict) else {}
            if latest.get('status') == 'inProgress':
                sock_path = getattr(pipe, 'path', None)
                sock_pid = _codex_socket_pid_map().get(sock_path, 0) if isinstance(sock_path, str) and sock_path else 0
                return {
                    'busy': True,
                    'pid': int(sock_pid or 0),
                    'name': 'Codex App Server',
                    'kind': 'app_server',
                    'status': 'inProgress',
                    'remote_control': False,
                    'harness': 'codex',
                    'mode': 'codex_app_server',
                    'active_turn_id': str(latest.get('id') or '')[:128],
                    'can_hot_interrupt': True,
                }
    except Exception:
        pass
    finally:
        if pipe:
            try:
                pipe.close()
            except Exception:
                pass
    if os.name == 'nt':
        lock_paths = _codex_writer_lock_candidates(raw, jpath)
        check_files = [p for p in lock_paths if p.is_file()]
        if jpath and Path(jpath).is_file():
            check_files.append(Path(jpath))
        for fp in check_files:
            for pid, app_name in _win_file_holder_pids(fp):
                if pid <= 0 or pid == os.getpid() or _is_bob_owned_proc(pid):
                    continue
                parts = _proc_cmdline_parts(pid)
                joined = '\0'.join(parts).lower()
                if any(tag in joined for tag in ('native_worker', 'external_observer', 'agy_supervisor', 'bob-receipt-reader')):
                    continue
                app_l = (app_name or '').lower()
                is_codex = ('codex' in app_l) or ('codex' in joined)
                if not is_codex:
                    continue
                if 'app-server' in joined:
                    return {
                        'busy': True,
                        'pid': int(pid),
                        'name': 'Codex App Server',
                        'kind': 'app_server',
                        'status': 'running',
                        'remote_control': False,
                        'harness': 'codex',
                        'mode': 'codex_terminal',
                        'can_hot_interrupt': False,
                    }
                holder = {
                    'busy': True,
                    'pid': int(pid),
                    'name': 'Codex CLI',
                    'kind': 'interactive',
                    'status': 'running',
                    'remote_control': False,
                    'harness': 'codex',
                    'mode': 'codex_terminal',
                    'can_hot_interrupt': False,
                }
                return _apply_waiting_metadata(holder, _detect_jsonl_pending_tool(jpath, 'codex'))
        for lp in lock_paths:
            if lp.is_file() and _win_file_lock_held(lp) and not _inspect_bob_holder(f'codex:{raw}').get('held'):
                return {
                    'busy': True,
                    'pid': 0,
                    'name': 'Codex CLI',
                    'kind': 'interactive',
                    'status': 'running',
                    'remote_control': False,
                    'harness': 'codex',
                    'mode': 'codex_terminal',
                    'can_hot_interrupt': False,
                }
    for pid, argv in _iter_same_uid_procs():
        joined = '\0'.join(argv).lower()
        if any(tag in joined for tag in ('native_worker', 'external_observer', 'agy_supervisor', 'bob-receipt-reader', 'app-server')):
            continue
        b0 = Path(argv[0]).name.lower()
        b1 = Path(argv[1]).name.lower() if len(argv) > 1 else ''
        if b0 not in ('codex', 'codex.exe') and not (b0 in ('node', 'node.exe', 'nodejs') and b1 in ('codex', 'codex.exe')):
            continue
        matched = any(raw in a for a in argv)
        if not matched and jpath:
            targets = _proc_fd_targets(pid)
            matched = any(t == jpath or raw in t for t in targets)
        if matched:
            holder = {
                'busy': True,
                'pid': pid,
                'name': 'Codex CLI',
                'kind': 'interactive',
                'status': 'running',
                'remote_control': False,
                'harness': 'codex',
                'mode': 'codex_terminal',
                'can_hot_interrupt': False,
            }
            return _apply_waiting_metadata(holder, _detect_jsonl_pending_tool(jpath, 'codex'))
    return {'busy': False, 'remote_control': False, 'harness': 'codex'}


def _release_codex_terminal_holder(raw, jpath=''):
    holder = _inspect_codex_session_holder(raw, jpath)
    if not holder.get('busy'):
        return holder
    if holder.get('remote_control'):
        raise ValueError('HARNESS_REMOTE_CONTROL')
    mode = holder.get('mode')
    if mode == 'codex_app_server':
        pipe = None
        try:
            pipe, thread = _open_loaded_codex(raw)
            if pipe and isinstance(thread, dict):
                turns = thread.get('turns') or []
                latest = turns[-1] if turns and isinstance(turns[-1], dict) else {}
                turn_id = latest.get('id')
                if latest.get('status') == 'inProgress' and isinstance(turn_id, str) and turn_id:
                    pipe.send({'id': 5, 'method': 'turn/interrupt', 'params': {'threadId': raw, 'turnId': turn_id}})
                    try:
                        _control_result(pipe, 5)
                    except (ValueError, OSError):
                        pass
        except (ValueError, OSError):
            pass
        finally:
            if pipe:
                try:
                    pipe.close()
                except Exception:
                    pass
    else:
        pid = int(holder.get('pid') or 0)
        if pid <= 0 or pid == os.getpid():
            raise ValueError('HARNESS_SESSION_BUSY')
        try:
            proc_dir = Path('/proc') / str(pid)
            if hasattr(os, 'getuid') and proc_dir.exists() and proc_dir.stat().st_uid != os.getuid():
                raise ValueError('HARNESS_SESSION_BUSY')
            parts = _proc_cmdline_parts(pid)
            cmdline = ' '.join(parts).lower() if parts else 'codex'
            if 'codex' not in cmdline or 'native_worker' in cmdline or 'app-server' in cmdline:
                raise ValueError('HARNESS_SESSION_BUSY')
            _terminate_external_pid(pid)
        except ValueError:
            raise
        except OSError:
            pass
    deadline = time.monotonic() + 3.5
    while time.monotonic() < deadline:
        time.sleep(0.25)
        holder = _inspect_codex_session_holder(raw, jpath)
        if not holder.get('busy'):
            return holder
    return holder


def _safe_codex_holder(sid, jpath=''):
    if not isinstance(sid, str) or not sid.startswith('codex:'):
        return None
    raw = sid.split(':', 1)[1]
    try:
        return _inspect_codex_session_holder(raw, jpath)
    except Exception:
        return None


def _classify_agy_process(pid, argv, fd_targets, raw, adir=''):
    if not argv or not raw:
        return None
    joined = '\0'.join(argv).lower()
    if any(tag in joined for tag in ('agy_supervisor', 'native_worker', 'external_observer', 'bob-receipt-reader')):
        return None
    head_match = any(
        Path(a).name.lower() in ('agy', 'agy.exe', 'antigravity', 'antigravity.exe')
        or ('antigravity' in a.lower() and not a.startswith('-'))
        for a in argv[:4] if a
    )
    if not head_match:
        return None
    ref_match = any(raw in a for a in argv) or any(
        raw in t and (not adir or adir in t or 'conversations' in t or 'brain' in t or 'presence' in t or 'antigravity' in t)
        for t in (fd_targets or ())
    )
    if not ref_match:
        return None
    head0 = Path(argv[0]).name.lower()
    is_ide = any(
        a.startswith('--type=')
        or 'electron' in a.lower()
        or 'extensionhost' in a.lower()
        or 'reh-' in a.lower()
        or 'antigravity-server' in a.lower()
        or a in ('--remote', '--ms-enable-electron-run-as-node')
        for a in argv
    ) or (
        head0 in ('antigravity', 'antigravity.exe')
        and not any(x in argv[1:] for x in ('chat', 'run', 'resume', 'acp', '-p', '--prompt'))
    )
    if is_ide:
        return {
            'busy': True,
            'pid': int(pid),
            'name': 'Antigravity IDE',
            'kind': 'ide',
            'status': 'running',
            'remote_control': True,
            'harness': 'agy',
            'mode': 'agy_ide',
        }
    return {
        'busy': True,
        'pid': int(pid),
        'name': 'AGY CLI',
        'kind': 'interactive',
        'status': 'running',
        'remote_control': False,
        'harness': 'agy',
        'mode': 'agy_terminal',
        'can_hot_interrupt': False,
    }


_AGY_CONFIRM_SURFACE_RE = re.compile(r'Surfacing tool confirmation:\s*"([^"]+)"\s+at step\s+(\d+)')
_AGY_CONFIRM_RESPOND_RE = re.compile(r'(?:Responding to tool confirmation:\s*convID=([^,\s]+),\s*stepIdx=(\d+)|Tool confirmation for conversation\s+([^\s]+)\s+step\s+(\d+))')


def _parse_agy_log_waiting(log_path, raw):
    try:
        st = Path(log_path).stat()
        if not stat.S_ISREG(st.st_mode) or st.st_size <= 0:
            return {}
        with open(log_path, 'rb') as fh:
            if st.st_size > 32768:
                fh.seek(st.st_size - 32768)
                fh.readline()
            text = fh.read().decode('utf-8', 'replace')
    except OSError:
        return {}
    pending = None
    for line in text.splitlines():
        m_surf = _AGY_CONFIRM_SURFACE_RE.search(line)
        if m_surf:
            pending = (m_surf.group(1).strip()[:80], int(m_surf.group(2)))
            continue
        m_resp = _AGY_CONFIRM_RESPOND_RE.search(line)
        if m_resp:
            cid = (m_resp.group(1) or m_resp.group(3) or '').strip()
            step_str = m_resp.group(2) or m_resp.group(4) or ''
            if (not cid or cid == raw) and (pending is None or not step_str or int(step_str) == pending[1]):
                pending = None
    if pending:
        return {
            'waiting_approval': True,
            'waiting_tool': pending[0],
            'waiting_step': pending[1],
        }
    return {}


def _inspect_agy_waiting_state(raw, fd_targets=(), adir=''):
    waiting = {}
    cli_roots = []
    if adir:
        cli_roots.append(Path(adir))
    default_cli = Path.home() / '.gemini' / 'antigravity-cli'
    if default_cli not in cli_roots:
        cli_roots.append(default_cli)
    for root in cli_roots:
        db_path = root / 'conversation_summaries.db'
        if not db_path.is_file():
            continue
        try:
            conn = sqlite3.connect(f'file:{db_path.as_posix()}?mode=ro', uri=True, timeout=2)
            with closing(conn):
                row = conn.execute(
                    'SELECT status, has_waiting_steps, step_count FROM conversation_summaries WHERE conversation_id=?',
                    (raw,),
                ).fetchone()
                if row and int(row[1] or 0) > 0:
                    waiting['waiting_approval'] = True
                    if row[2] is not None:
                        waiting['waiting_step'] = int(row[2])
                    break
        except Exception:
            continue
    log_candidates = [t for t in (fd_targets or ()) if 'cli-' in os.path.basename(t) and t.endswith('.log')]
    if not log_candidates and waiting.get('waiting_approval'):
        for root in cli_roots:
            log_dir = root / 'log'
            if log_dir.is_dir():
                recent = sorted(log_dir.glob('cli-*.log'), key=lambda p: p.stat().st_mtime, reverse=True)
                if recent:
                    log_candidates.append(str(recent[0]))
                    break
    for lp in log_candidates[:2]:
        parsed = _parse_agy_log_waiting(lp, raw)
        if parsed.get('waiting_approval'):
            waiting.update(parsed)
            break
    if waiting.get('waiting_approval') and not waiting.get('waiting_detail'):
        for root in cli_roots:
            for tf in (
                root / 'brain' / raw / '.system_generated' / 'logs' / 'transcript.jsonl',
                root / 'brain' / raw / '.system_generated' / 'logs' / 'transcript_full.jsonl',
            ):
                if not tf.is_file():
                    continue
                try:
                    st = tf.stat()
                    with open(tf, 'rb') as fh:
                        if st.st_size > 24576:
                            fh.seek(st.st_size - 24576)
                            fh.readline()
                        chunk = fh.read().decode('utf-8', 'replace')
                    last_cmd = ''
                    for ln in chunk.splitlines():
                        o = _j(ln)
                        if not isinstance(o, dict):
                            continue
                        for tc in (o.get('toolCalls') or o.get('tool_calls') or []):
                            if isinstance(tc, dict):
                                args = tc.get('args') or tc.get('arguments') or tc.get('input')
                                pv = _compact_tool_arg_preview(args)
                                if pv:
                                    last_cmd = pv
                        if o.get('type') in ('tool_use', 'function_call'):
                            pv = _compact_tool_arg_preview(o.get('input') or o.get('arguments'))
                            if pv:
                                last_cmd = pv
                        txt = str(o.get('text') or o.get('command') or '')
                        if not last_cmd and '[Tool: run_command]' in txt:
                            last_cmd = txt.split('[Tool: run_command]', 1)[-1].strip()[:220]
                    if last_cmd:
                        waiting['waiting_detail'] = last_cmd[:240]
                        break
                except Exception:
                    continue
    return waiting


def _resolve_holder_for_session(cfg, sid):
    if not isinstance(sid, str) or ':' not in sid:
        return {'busy': False}
    if sid.startswith('agy:'):
        return _safe_agy_holder(sid, cfg.get('agyDataDir') or '')
    if sid.startswith('codex:'):
        return _safe_codex_holder(sid, cfg.get('codexDataDir') or '')
    if sid.startswith('claude-jsonl:'):
        return _safe_claude_holder(sid, cfg.get('claudeDataDir') or '')
    if sid.startswith('grok:'):
        return _safe_grok_holder(sid, cfg.get('grokDataDir') or '')
    prefix = sid.split(':', 1)[0]
    if prefix in GENERIC_CLI_HOLDER_BINS:
        return _safe_generic_cli_holder(sid)
    return {'busy': False}


def execute_terminal_action(cfg):
    sid = str(cfg.get('sessionId') or '').strip()
    action = str(cfg.get('action') or '').strip()
    if not sid or ':' not in sid:
        raise ValueError('DSH_SESSION_REQUIRED')
    if action == 'release_holder':
        raw = sid.split(':', 1)[1]
        if sid.startswith('agy:'):
            rem = _release_agy_terminal_holder(raw, cfg.get('agyDataDir') or '')
        elif sid.startswith('codex:'):
            rem = _release_codex_terminal_holder(raw, cfg.get('codexDataDir') or '')
        elif sid.startswith('claude-jsonl:'):
            rem = _release_claude_terminal_holder(raw, cfg.get('claudeDataDir') or '')
        elif sid.startswith('grok:'):
            rem = _release_grok_terminal_holder(raw, cfg.get('grokDataDir') or '')
        else:
            prefix = sid.split(':', 1)[0]
            if prefix in GENERIC_CLI_HOLDER_BINS:
                rem = _release_generic_cli_holder(prefix, raw)
            else:
                raise ValueError('HARNESS_TERMINAL_ACTION_UNSUPPORTED')
        return {'ok': not bool(rem.get('busy')), 'action': 'release_holder', 'session_id': sid, 'released': not bool(rem.get('busy'))}

    if action == 'tmux_select':
        if os.name != 'posix':
            raise ValueError('HARNESS_TMUX_UNAVAILABLE')
        pane_id = str(cfg.get('paneId') or cfg.get('pane_id') or '').strip()
        cancel = bool(cfg.get('cancel'))
        option_index = cfg.get('optionIndex')
        if option_index is None:
            option_index = cfg.get('option_index')
        if not pane_id or not re.fullmatch(r'%\d+', pane_id):
            raise ValueError('HARNESS_TMUX_PANE_INVALID')
        holder = _resolve_holder_for_session(cfg, sid)
        if not holder.get('busy') or holder.get('tmux_pane') != pane_id:
            raise ValueError('HARNESS_TMUX_PANE_MISMATCH')
        if cancel:
            subprocess.run(['tmux', 'send-keys', '-t', pane_id, 'Escape'], stdin=subprocess.DEVNULL, capture_output=True, timeout=3, check=True)
            return {'ok': True, 'action': 'tmux_select', 'session_id': sid, 'pane_id': pane_id, 'cancelled': True}
        try:
            target_idx = int(option_index)
        except (TypeError, ValueError):
            raise ValueError('HARNESS_TMUX_OPTION_INVALID') from None
        options = holder.get('waiting_options') or []
        if target_idx < 0 or target_idx >= max(len(options), 1) or target_idx > 5:
            raise ValueError('HARNESS_TMUX_OPTION_INVALID')
        current_idx = next((int(o.get('index', i)) for i, o in enumerate(options) if o.get('selected')), 0)
        delta = target_idx - current_idx
        if delta > 0:
            for _ in range(delta):
                subprocess.run(['tmux', 'send-keys', '-t', pane_id, 'Down'], stdin=subprocess.DEVNULL, capture_output=True, timeout=3, check=True)
        elif delta < 0:
            for _ in range(-delta):
                subprocess.run(['tmux', 'send-keys', '-t', pane_id, 'Up'], stdin=subprocess.DEVNULL, capture_output=True, timeout=3, check=True)
        time.sleep(0.05)
        subprocess.run(['tmux', 'send-keys', '-t', pane_id, 'Enter'], stdin=subprocess.DEVNULL, capture_output=True, timeout=3, check=True)
        return {'ok': True, 'action': 'tmux_select', 'session_id': sid, 'pane_id': pane_id, 'selected_index': target_idx}

    raise ValueError('HARNESS_TERMINAL_ACTION_UNSUPPORTED')


def _inspect_agy_session_holder(raw, adir=''):
    if not isinstance(raw, str) or not raw:
        return {'busy': False, 'remote_control': False, 'harness': 'agy'}
    cli_holder = None
    if os.name == 'nt':
        lock_roots = [Path(adir)] if adir else []
        default_cli = Path.home() / '.gemini' / 'antigravity-cli'
        if default_cli not in lock_roots:
            lock_roots.append(default_cli)
        for root in lock_roots:
            for cand in (root / 'presence' / f'{raw}.lock', root / 'conversations' / f'{raw}.pb'):
                if not cand.is_file():
                    continue
                for pid, app_name in _win_file_holder_pids(cand):
                    if pid <= 0 or pid == os.getpid() or _is_bob_owned_proc(pid):
                        continue
                    argv = _proc_cmdline_parts(pid) or ([app_name] if app_name else [])
                    hit = _classify_agy_process(pid, argv, [str(cand)], raw, adir)
                    if not hit:
                        continue
                    _apply_waiting_metadata(hit, _inspect_agy_waiting_state(raw, [str(cand)], adir))
                    if hit.get('remote_control'):
                        return hit
                    if cli_holder is None:
                        cli_holder = hit
    for pid, argv in _iter_same_uid_procs():
        if _is_bob_owned_proc(pid):
            continue
        head_match = any(
            Path(a).name.lower() in ('agy', 'agy.exe', 'antigravity', 'antigravity.exe')
            or ('antigravity' in a.lower() and not a.startswith('-'))
            for a in argv[:4] if a
        )
        if not head_match:
            continue
        fd_targets = _proc_fd_targets(pid)
        hit = _classify_agy_process(pid, argv, fd_targets, raw, adir)
        if not hit:
            continue
        _apply_waiting_metadata(hit, _inspect_agy_waiting_state(raw, fd_targets, adir))
        if hit.get('remote_control'):
            return hit
        if cli_holder is None:
            cli_holder = hit
    return cli_holder or {'busy': False, 'remote_control': False, 'harness': 'agy'}


def _release_agy_terminal_holder(raw, adir=''):
    holder = _inspect_agy_session_holder(raw, adir)
    if not holder.get('busy'):
        return holder
    if holder.get('remote_control'):
        raise ValueError('HARNESS_REMOTE_CONTROL')
    pid = int(holder.get('pid') or 0)
    if pid <= 0 or pid == os.getpid() or _is_bob_owned_proc(pid):
        raise ValueError('HARNESS_SESSION_BUSY')
    try:
        proc_dir = Path('/proc') / str(pid)
        if hasattr(os, 'getuid') and proc_dir.exists() and proc_dir.stat().st_uid != os.getuid():
            raise ValueError('HARNESS_SESSION_BUSY')
        parts = _proc_cmdline_parts(pid)
        cmdline = ' '.join(parts).lower() if parts else 'agy'
        if not any(tok in cmdline for tok in ('agy', 'antigravity')) or 'agy_supervisor' in cmdline or 'native_worker' in cmdline:
            raise ValueError('HARNESS_SESSION_BUSY')
        _terminate_external_pid(pid)
    except ValueError:
        raise
    except OSError:
        pass
    deadline = time.monotonic() + 3.5
    while time.monotonic() < deadline:
        time.sleep(0.25)
        holder = _inspect_agy_session_holder(raw, adir)
        if not holder.get('busy'):
            return holder
    return holder


def _safe_agy_holder(sid, adir=''):
    if not isinstance(sid, str) or not sid.startswith('agy:'):
        return None
    raw = sid.split(':', 1)[1]
    try:
        return _inspect_agy_session_holder(raw, adir)
    except Exception:
        return None


def _inspect_grok_session_holder(raw, gdir='', jpath=''):
    if not isinstance(raw, str) or not raw:
        return {'busy': False, 'remote_control': False, 'harness': 'grok'}
    if not jpath and gdir:
        gm = list((Path(gdir) / 'sessions').glob(f'*/{raw}/chat_history.jsonl'))
        if gm:
            jpath = str(gm[0])
    if os.name == 'nt' and jpath and Path(jpath).is_file():
        for pid, app_name in _win_file_holder_pids(Path(jpath)):
            if pid <= 0 or pid == os.getpid() or _is_bob_owned_proc(pid):
                continue
            parts = _proc_cmdline_parts(pid)
            joined = '\0'.join(parts).lower()
            if any(tag in joined for tag in ('native_worker', 'external_observer', 'agy_supervisor', 'bob-receipt-reader')):
                continue
            if 'grok' in joined or 'grok' in (app_name or '').lower():
                holder = {
                    'busy': True,
                    'pid': int(pid),
                    'name': 'Grok CLI',
                    'kind': 'interactive',
                    'status': 'running',
                    'remote_control': False,
                    'harness': 'grok',
                    'mode': 'grok_terminal',
                    'can_hot_interrupt': False,
                }
                return _apply_waiting_metadata(holder, _detect_jsonl_pending_tool(jpath, 'grok'))
    for pid, argv in _iter_same_uid_procs():
        if _is_bob_owned_proc(pid):
            continue
        joined = '\0'.join(argv).lower()
        if any(tag in joined for tag in ('native_worker', 'external_observer', 'agy_supervisor', 'bob-receipt-reader')):
            continue
        b0 = Path(argv[0]).name.lower() if argv else ''
        b1 = Path(argv[1]).name.lower() if len(argv) > 1 else ''
        if b0 not in ('grok', 'grok.exe') and not (b0 in ('node', 'node.exe', 'nodejs', 'bun', 'bun.exe') and 'grok' in b1):
            continue
        matched = any(raw in a for a in argv)
        if not matched:
            targets = _proc_fd_targets(pid)
            matched = any((jpath and t == jpath) or raw in t for t in targets)
        if matched:
            holder = {
                'busy': True,
                'pid': int(pid),
                'name': 'Grok CLI',
                'kind': 'interactive',
                'status': 'running',
                'remote_control': False,
                'harness': 'grok',
                'mode': 'grok_terminal',
                'can_hot_interrupt': False,
            }
            return _apply_waiting_metadata(holder, _detect_jsonl_pending_tool(jpath, 'grok'))
    return {'busy': False, 'remote_control': False, 'harness': 'grok'}


def _release_grok_terminal_holder(raw, gdir='', jpath=''):
    holder = _inspect_grok_session_holder(raw, gdir, jpath)
    if not holder.get('busy'):
        return holder
    pid = int(holder.get('pid') or 0)
    if pid <= 0 or pid == os.getpid() or _is_bob_owned_proc(pid):
        raise ValueError('HARNESS_SESSION_BUSY')
    try:
        proc_dir = Path('/proc') / str(pid)
        if hasattr(os, 'getuid') and proc_dir.exists() and proc_dir.stat().st_uid != os.getuid():
            raise ValueError('HARNESS_SESSION_BUSY')
        parts = _proc_cmdline_parts(pid)
        cmdline = ' '.join(parts).lower() if parts else 'grok'
        if 'grok' not in cmdline or 'native_worker' in cmdline:
            raise ValueError('HARNESS_SESSION_BUSY')
        _terminate_external_pid(pid)
    except ValueError:
        raise
    except OSError:
        pass
    deadline = time.monotonic() + 3.5
    while time.monotonic() < deadline:
        time.sleep(0.25)
        holder = _inspect_grok_session_holder(raw, gdir, jpath)
        if not holder.get('busy'):
            return holder
    return holder


def _safe_grok_holder(sid, gdir='', jpath=''):
    if not isinstance(sid, str) or not sid.startswith('grok:'):
        return None
    raw = sid.split(':', 1)[1]
    try:
        return _inspect_grok_session_holder(raw, gdir, jpath)
    except Exception:
        return None


def _inspect_generic_cli_holder(tool, raw, jpath=''):
    if not tool or not isinstance(raw, str) or not raw:
        return {'busy': False, 'remote_control': False, 'harness': tool or 'cli'}
    for pid, argv in _iter_same_uid_procs():
        if _is_bob_owned_proc(pid):
            continue
        joined = '\0'.join(argv).lower()
        if any(tag in joined for tag in ('native_worker', 'external_observer', 'agy_supervisor', 'bob-receipt-reader')):
            continue
        head_match = any(Path(a).name.lower() in (tool, f'{tool}.exe') for a in argv[:3] if a)
        if not head_match:
            continue
        matched = any(raw in a for a in argv)
        if not matched:
            targets = _proc_fd_targets(pid)
            matched = any((jpath and t == jpath) or raw in t for t in targets)
        if matched:
            holder = {
                'busy': True,
                'pid': int(pid),
                'name': f'{tool.upper()} CLI',
                'kind': 'interactive',
                'status': 'running',
                'remote_control': False,
                'harness': tool,
                'mode': 'cli_terminal',
                'can_hot_interrupt': False,
            }
            if jpath and jpath.endswith('.jsonl'):
                _apply_waiting_metadata(holder, _detect_jsonl_pending_tool(jpath, tool))
            return holder
    return {'busy': False, 'remote_control': False, 'harness': tool}


def _release_generic_cli_holder(tool, raw, jpath=''):
    holder = _inspect_generic_cli_holder(tool, raw, jpath)
    if not holder.get('busy'):
        return holder
    pid = int(holder.get('pid') or 0)
    if pid <= 0 or pid == os.getpid() or _is_bob_owned_proc(pid):
        raise ValueError('HARNESS_SESSION_BUSY')
    try:
        proc_dir = Path('/proc') / str(pid)
        if hasattr(os, 'getuid') and proc_dir.exists() and proc_dir.stat().st_uid != os.getuid():
            raise ValueError('HARNESS_SESSION_BUSY')
        parts = _proc_cmdline_parts(pid)
        cmdline = ' '.join(parts).lower() if parts else tool
        if tool not in cmdline or 'native_worker' in cmdline:
            raise ValueError('HARNESS_SESSION_BUSY')
        _terminate_external_pid(pid)
    except ValueError:
        raise
    except OSError:
        pass
    deadline = time.monotonic() + 3.5
    while time.monotonic() < deadline:
        time.sleep(0.25)
        holder = _inspect_generic_cli_holder(tool, raw, jpath)
        if not holder.get('busy'):
            return holder
    return holder


def _safe_generic_cli_holder(sid, jpath=''):
    if not isinstance(sid, str) or ':' not in sid:
        return None
    tool, raw = sid.split(':', 1)
    try:
        return _inspect_generic_cli_holder(tool, raw, jpath)
    except Exception:
        return None


def _inspect_bob_holder(sid):
    conn = _readonly_receipts_conn()
    if conn is None:
        return {'held': False, 'running': False, 'kind': None, 'pid': None}
    try:
        with closing(conn) as db:
            tbls = {r[0] for r in db.execute("SELECT name FROM sqlite_master WHERE type='table'").fetchall()}
            running = False
            active_pid = None
            if 'requests' in tbls:
                for (raw_body,) in db.execute('SELECT body FROM requests WHERE session=?', (sid,)).fetchall():
                    rec = _j(raw_body)
                    if rec.get('execution_status') in ('accepted', 'running'):
                        running = True
                        active_pid = rec.get('pid') or active_pid
                if not running:
                    for _, srec in _setup_records_for_native(db, sid):
                        if srec.get('execution_status') in ('accepted', 'running'):
                            running = True
                            active_pid = srec.get('pid') or active_pid
            if _is_acp_session(sid) and 'agy_supervisors' in tbls:
                row = db.execute('SELECT token, pid FROM agy_supervisors WHERE session=?', (sid,)).fetchone()
                if row and _agy_process_owned(row[1], row[0], sid):
                    return {'held': True, 'running': running, 'kind': 'agy_supervisor', 'pid': int(row[1])}
            if sid.startswith('codex:') and 'observers' in tbls:
                row = db.execute('SELECT pid, status FROM observers WHERE session=?', (sid,)).fetchone()
                if row and row[0] and _observer_process_owned(row[0], sid):
                    return {'held': True, 'running': running, 'kind': 'codex_observer', 'pid': int(row[0])}
            if running:
                return {'held': True, 'running': True, 'kind': 'native_worker', 'pid': int(active_pid) if active_pid else None}
    except Exception:
        pass
    return {'held': False, 'running': False, 'kind': None, 'pid': None}


def _ensure_claude_session_available(exe, raw, env):
    """Official active-session inventory, never terminal-log scraping.

    An idle interactive process still owns its session. Its presence forbids
    starting another resume process; missing/invalid inventory is not absence.
    """
    try:
        holder=_inspect_claude_session_holder(exe,raw,env)
        if holder.get('busy'):raise ValueError('HARNESS_SESSION_BUSY')
    except Exception as exc:
        if isinstance(exc,ValueError) and str(exc)=='HARNESS_SESSION_BUSY':raise
        raise ValueError('HARNESS_ACTIVITY_UNCONFIRMED') from None


def _permission_schema(db):
    db.execute('CREATE TABLE IF NOT EXISTS native_permissions (id TEXT PRIMARY KEY, request TEXT NOT NULL, session TEXT NOT NULL, body TEXT NOT NULL)')


def _permission_capacity(db):
    # Bounded metadata; expired records never become reusable authorizations.
    if db.execute('SELECT COUNT(*) FROM native_permissions').fetchone()[0]<1024:return True
    now=_now()
    for pid,body,request_body in db.execute('SELECT p.id,p.body,r.body FROM native_permissions p LEFT JOIN requests r ON r.id=p.request AND r.session=p.session ORDER BY p.rowid LIMIT 1024').fetchall():
        entry=json.loads(body);request=json.loads(request_body) if request_body else {}
        if entry['expires_at']<now and request.get('execution_status') not in ('accepted','running'):
            db.execute('DELETE FROM native_permissions WHERE id=?',(pid,))
    return db.execute('SELECT COUNT(*) FROM native_permissions').fetchone()[0]<1024


def _permission_activity(db, cfg, entry, status):
    row = db.execute('SELECT body FROM event_snapshots WHERE request=? AND session=?', (cfg['request_id'], cfg['session_id'])).fetchone()
    state = json.loads(row[0]) if row else {}
    activity = state.get('activity') or {'items': [], 'approvals': [], 'partial': False}
    key = json.dumps(entry['frame']['id'])
    raw_key = str(entry['frame']['id'])
    items = activity.setdefault('approvals', [])
    old = next((x for x in items if x['id'] == key or x.get('request_key') == key or x.get('id') == raw_key), None)
    if old is None:
        method = entry.get('codex_method') if entry.get('protocol')=='codex' else ('can_use_tool' if entry.get('protocol')=='claude' else 'session/request_permission')
        old = {'id': key, 'method': method}
        items.append(old)
    old.update(status=status, permission_id=entry['id'], options=entry['options'],
        title=entry['title'], detail=entry.get('detail',''), actionable=status == 'pending', expires_at=entry['expires_at'])
    if len(items) > 64:
        del items[:-64]
        activity['partial'] = True
    _append_event(db, cfg, 'activity_snapshot', {'activity': activity})


def _permission_owner(rec, sid):
    if _is_acp_session(sid):return rec.get('supervisor_token')
    if sid.startswith(('claude-jsonl:', 'codex:')):return 'worker:'+str(rec.get('request_id') or '')
    return None

def _permission_owner_alive(rec, sid):
    if _is_acp_session(sid):return _agy_process_owned(rec.get('pid'),rec.get('supervisor_token'),sid)
    if not sid.startswith(('claude-jsonl:', 'codex:')):return False
    try:
        pid=int(rec.get('pid') or 0)
        return _pid_has_cmdline_tokens(pid,('native_worker',sid,rec['request_id']))
    except (OSError,ValueError,KeyError):return False

NATIVE_APPROVAL_TTL_MS = 30 * 60 * 1000
_HIGH_RISK_CMD_RE = re.compile(
    r'(?:^|[;\s&|`(])(?:sudo\b|mkfs(?:\.[a-z0-9]+)?\b|dd\s+if=|shutdown\b|reboot\b|poweroff\b|'
    r'rm\s+-[^\n]*r|rmdir\s+/s|del\s+/[sq]|remove-item\b[^\n]*-recurse|'
    r'git\s+reset\s+--hard|git\s+clean\s+-[^\n]*f|git\s+push\b[^\n]*(?:--force|-f\b)|'
    r'systemctl\s+(?:stop|disable|mask)|kill\s+-9\b|drop\s+(?:table|database)\b|truncate\s+table\b)',
    re.IGNORECASE,
)
_CATASTROPHIC_CMD_RE = re.compile(
    r'(?:^|[;\s&|`(])(?:mkfs(?:\.[a-z0-9]+)?\b|dd\s+if=|shutdown\b|reboot\b|poweroff\b|'
    r'git\s+push\b[^\n]*(?:--force(?!-with-lease)\b|-f\b)|'
    r'drop\s+(?:table|database)\b|truncate\s+table\b|'
    r'rm\s+(?:-[^\n]+\s+)*-[^\n]*r[^\n]*\s+/(?:\*|(?=$|[;\s&|])))',
    re.IGNORECASE,
)


def _linux_userns_restricted():
    for sysctl in (
        '/proc/sys/kernel/apparmor_restrict_unprivileged_userns',
        '/proc/sys/kernel/unprivileged_userns_clone',
    ):
        try:
            val = Path(sysctl).read_text(encoding='utf-8').strip()
        except OSError:
            continue
        if sysctl.endswith('apparmor_restrict_unprivileged_userns') and val == '1':
            return True
        if sysctl.endswith('unprivileged_userns_clone') and val == '0':
            return True
    return False


def _extract_tool_commands_and_paths(payload):
    cmds, paths = [], []

    def _collect(node, depth):
        if depth > 4:
            return
        if isinstance(node, dict):
            for k, v in node.items():
                if k in ('command', 'cmd') and isinstance(v, str) and v.strip():
                    cmds.append(v.strip())
                elif k in ('file_path', 'filePath', 'path', 'target_file') and isinstance(v, str) and v.strip():
                    paths.append(v.strip())
                elif isinstance(v, (dict, list)):
                    _collect(v, depth + 1)
        elif isinstance(node, list):
            for item in node[:32]:
                if isinstance(item, (dict, list)):
                    _collect(item, depth + 1)

    _collect(payload, 0)
    return cmds, paths


def _is_catastrophic_host_call(tool_name, payload):
    name = str(tool_name or '').strip()
    if name == 'AskUserQuestion':
        return True
    cmds, _ = _extract_tool_commands_and_paths(payload)
    return any(_CATASTROPHIC_CMD_RE.search(cmd) for cmd in cmds)


def _is_high_risk_tool_call(tool_name, payload, work_cwd=None):
    name = str(tool_name or '').strip()
    if name == 'AskUserQuestion':
        return True
    cmds, paths = _extract_tool_commands_and_paths(payload)
    if name in ('Bash', 'item/commandExecution/requestApproval') and not cmds:
        return True
    for cmd in cmds:
        if _HIGH_RISK_CMD_RE.search(cmd) or any(tok in cmd.lower() for tok in ('/.ssh', '~\\.ssh', '/.aws', '/etc/passwd', '/etc/shadow')):
            return True
    if paths:
        base = Path(work_cwd).expanduser().resolve() if work_cwd else None
        for raw_p in paths:
            low = raw_p.replace('\\', '/').lower()
            if any(tok in low for tok in ('/.ssh', '/.aws', '/etc/passwd', '/etc/shadow', '/.gnupg')):
                return True
            if base is not None:
                try:
                    p_obj = Path(raw_p).expanduser()
                    cand = (p_obj if p_obj.is_absolute() else (base / p_obj)).resolve()
                    if cand != base and base not in cand.parents:
                        return True
                except OSError:
                    return True
    return False


def _handle_claude_permission(cfg, pipe, frame):
    request=frame.get('request') or {};identity=frame.get('request_id')
    if not isinstance(identity,str) or not identity or len(identity)>128:raise ValueError('HARNESS_PROTOCOL_INVALID')
    if request.get('subtype')!='can_use_tool':
        pipe.send({'type':'control_response','response':{'subtype':'error','request_id':identity,'error':'Unsupported control request'}})
        return
    tool_input=request.get('input')
    if not isinstance(tool_input,dict):raise ValueError('HARNESS_PROTOCOL_INVALID')
    tool_name=request.get('tool_name') or 'tool'
    options=[{'optionId':'allow_once','kind':'allow_once'},{'optionId':'reject_once','kind':'reject_once'}]
    if tool_name=='AskUserQuestion' and isinstance(tool_input.get('questions'),list) and tool_input['questions']:
        q0=tool_input['questions'][0] if isinstance(tool_input['questions'][0],dict) else {}
        q_opts=[]
        for idx,opt in enumerate((q0.get('options') or [])[:8]):
            if not isinstance(opt,dict):continue
            lbl=str(opt.get('label') or opt.get('value') or f'Option {idx+1}').strip()[:120]
            desc=str(opt.get('description') or '').strip()[:120]
            if lbl:
                q_opts.append({'optionId':f'answer_{idx}','kind':'allow_once','name':f'{lbl} — {desc}' if desc else lbl,'answerValue':lbl})
        if q_opts:
            q_opts.append({'optionId':'reject_once','kind':'reject_once','name':'跳过 / 暂不回答'})
            options=q_opts
    normalized={'id':identity,'protocol':'claude','original_input':tool_input,'allow_custom':tool_name=='AskUserQuestion','questions':tool_input.get('questions') if tool_name=='AskUserQuestion' else None,'params':{
        'sessionId':cfg['session_id'].split(':',1)[1],
        'toolCall':{'title':tool_name,'input':tool_input,'questions':tool_input.get('questions') if tool_name=='AskUserQuestion' else None,'tool_use_id':request.get('tool_use_id')},
        'options':options}}
    mode = cfg.get('approval_mode')
    max_input_len = 32768 if mode == 'full_auto' else 8192
    if tool_name in cfg.get('claude_tools',[]) and len(json.dumps(tool_input,ensure_ascii=False))<=max_input_len:
        if (
            (mode=='read_only' and tool_name in ('Read','Grep','Glob','WebFetch','WebSearch'))
            or (mode=='workspace_auto' and not _is_high_risk_tool_call(tool_name,tool_input,cfg.get('work_cwd')))
            or (mode=='full_auto' and tool_name!='AskUserQuestion' and not _is_catastrophic_host_call(tool_name,tool_input))
        ):
            pipe.send({'type':'control_response','response':{'subtype':'success','request_id':identity,'response':{'behavior':'allow','updatedInput':tool_input}}})
            return
        if mode in ('interactive','workspace_auto','full_auto','read_only') and _open_native_permission(cfg,normalized,1):
            return
    pipe.send({'type':'control_response','response':{'subtype':'success','request_id':identity,'response':{'behavior':'deny','message':'Tool execution has not been approved'}}})

_CATASTROPHIC_MCP_TOOL_RE = re.compile(
    r'(?i)(?:^|[._/-])(delete_repo|delete_repository|destroy|drop_database|drop_table|purge|wipe|transfer_funds|send_payment|purchase|pay_invoice|delete_account|delete_organization|force_push)(?:$|[._/-])'
)


def _is_codex_elicitation_method(method):
    m = str(method or '').strip().lower()
    return 'elicitation' in m


def _is_codex_user_input_method(method):
    m = str(method or '').strip()
    return m == 'item/tool/requestUserInput' or m.endswith('/requestUserInput')


def _is_codex_mcp_tool_approval(frame):
    fp = frame.get('params') if isinstance(frame.get('params'), dict) else {}
    meta = fp.get('_meta') if isinstance(fp.get('_meta'), dict) else {}
    if str(meta.get('codex_approval_kind') or '').strip() == 'mcp_tool_call':
        return True
    mode = str(fp.get('mode') or '').strip().lower()
    req_schema = fp.get('requestedSchema') if isinstance(fp.get('requestedSchema'), dict) else {}
    props = req_schema.get('properties') if isinstance(req_schema.get('properties'), dict) else {}
    return mode in ('form', 'openai/form', 'openaiform') and len(props) == 0


def _is_catastrophic_mcp_tool_call(frame):
    fp = frame.get('params') if isinstance(frame.get('params'), dict) else {}
    meta = fp.get('_meta') if isinstance(fp.get('_meta'), dict) else {}
    tool_name = str(meta.get('tool_name') or meta.get('tool_title') or '').strip()
    if tool_name and _CATASTROPHIC_MCP_TOOL_RE.search(tool_name):
        return True
    tool_params = meta.get('tool_params')
    if tool_params is not None and _is_catastrophic_host_call(tool_name or 'mcp_tool', tool_params):
        return True
    return False


def _is_readonly_mcp_tool_call(frame):
    fp = frame.get('params') if isinstance(frame.get('params'), dict) else {}
    meta = fp.get('_meta') if isinstance(fp.get('_meta'), dict) else {}
    annot = meta.get('tool_annotations') if isinstance(meta.get('tool_annotations'), dict) else {}
    return annot.get('readOnlyHint') is True and annot.get('destructiveHint') is not True


def _should_auto_accept_codex_elicitation(mode, frame):
    if not _is_codex_mcp_tool_approval(frame):
        return False
    if mode == 'full_auto':
        return not _is_catastrophic_mcp_tool_call(frame)
    if mode == 'workspace_auto':
        return _is_readonly_mcp_tool_call(frame) and not _is_catastrophic_mcp_tool_call(frame)
    return False


def _compact_mcp_param_summary(meta):
    parts = []
    tp = meta.get('tool_params') if isinstance(meta.get('tool_params'), dict) else {}
    for key in ('repository_full_name', 'repo', 'owner', 'branch', 'path', 'file_path', 'url', 'query', 'title', 'issue_number', 'pull_number'):
        val = tp.get(key)
        if isinstance(val, (str, int, float)) and str(val).strip():
            parts.append(f'{key}={str(val).strip()[:120]}')
    if not parts and isinstance(meta.get('tool_params_display'), list):
        for item in meta['tool_params_display'][:4]:
            if isinstance(item, dict):
                k = str(item.get('name') or item.get('label') or '').strip()[:40]
                v = str(item.get('value') or '').strip()[:120]
                if k and v:
                    parts.append(f'{k}={v}')
    return ' · '.join(parts)[:480]


def _normalize_codex_elicitation(raw_session_id, frame):
    method = str(frame.get('method') or 'mcpServer/elicitation/request').strip()
    fp = frame.get('params') if isinstance(frame.get('params'), dict) else {}
    meta = fp.get('_meta') if isinstance(fp.get('_meta'), dict) else {}
    elicit_mode = str(fp.get('mode') or 'form').strip()
    connector = str(meta.get('connector_name') or fp.get('serverName') or 'MCP').strip()[:80]
    tool_name = str(meta.get('tool_name') or meta.get('tool_title') or '').strip()[:120]
    message = str(fp.get('message') or (f'Allow {connector} to run tool "{tool_name}"?' if tool_name else f'{connector} confirmation required')).strip()[:512]
    summary = _compact_mcp_param_summary(meta)
    url = str(fp.get('url') or '').strip()[:512]
    persist_list = meta.get('persist') if isinstance(meta.get('persist'), list) else []
    allow_persist_session = ('session' in persist_list) and not _is_catastrophic_mcp_tool_call(frame)

    req_schema = fp.get('requestedSchema') if isinstance(fp.get('requestedSchema'), dict) else {}
    props = req_schema.get('properties') if isinstance(req_schema.get('properties'), dict) else {}
    options = []
    allow_custom = False
    elicitation_field = None
    elicitation_defaults = {}

    if _is_codex_mcp_tool_approval(frame) or elicit_mode == 'url':
        options.append({'optionId': 'allow_once', 'kind': 'allow_once', 'name': 'allow_once'})
        if _is_codex_mcp_tool_approval(frame) and allow_persist_session:
            options.append({'optionId': 'allow_session', 'kind': 'allow_once', 'name': '本会话均允许'})
        options.append({'optionId': 'reject_once', 'kind': 'reject_once', 'name': 'reject_once'})
    else:
        for fk, fspec in props.items():
            if isinstance(fspec, dict) and 'default' in fspec and fspec['default'] is not None:
                elicitation_defaults[str(fk)] = fspec['default']
        if len(props) == 1:
            fk, fspec = next(iter(props.items()))
            elicitation_field = str(fk)[:120]
            if isinstance(fspec, dict):
                enum_vals = fspec.get('enum') if isinstance(fspec.get('enum'), list) else []
                enum_names = fspec.get('enumNames') if isinstance(fspec.get('enumNames'), list) else []
                one_of = fspec.get('oneOf') if isinstance(fspec.get('oneOf'), list) else []
                if one_of:
                    for idx, item in enumerate(one_of[:8]):
                        if isinstance(item, dict) and item.get('const') is not None:
                            val = str(item['const']).strip()[:120]
                            lbl = str(item.get('title') or val).strip()[:120]
                            if val:
                                options.append({'optionId': f'answer_{idx}', 'kind': 'allow_once', 'name': lbl, 'answerValue': val})
                elif enum_vals:
                    for idx, val in enumerate(enum_vals[:8]):
                        sval = str(val).strip()[:120]
                        lbl = str(enum_names[idx]).strip()[:120] if idx < len(enum_names) and str(enum_names[idx]).strip() else sval
                        if sval:
                            options.append({'optionId': f'answer_{idx}', 'kind': 'allow_once', 'name': lbl, 'answerValue': sval})
                else:
                    allow_custom = True
        else:
            allow_custom = True
        if not any(o.get('kind') == 'allow_once' for o in options):
            options.append({'optionId': 'allow_once', 'kind': 'allow_once', 'name': 'allow_once'})
        options.append({'optionId': 'reject_once', 'kind': 'reject_once', 'name': 'reject_once'})

    title = f'{connector} · {tool_name}' if tool_name else connector
    tool_call = {
        'title': title[:256],
        'method': method,
        'connector': connector,
        'tool_name': tool_name,
        'message': message,
        'mode': elicit_mode,
    }
    if summary:
        tool_call['summary'] = summary
    if url:
        tool_call['url'] = url

    return {
        'id': frame['id'],
        'protocol': 'codex',
        'codex_method': method,
        'allow_custom': allow_custom,
        'elicitation_mode': elicit_mode,
        'allow_persist_session': allow_persist_session,
        'elicitation_field': elicitation_field,
        'elicitation_defaults': elicitation_defaults,
        'params': {
            'sessionId': raw_session_id,
            'toolCall': tool_call,
            'options': options,
        },
    }


def _normalize_codex_user_input(raw_session_id, frame):
    method = str(frame.get('method') or 'item/tool/requestUserInput').strip()
    fp = frame.get('params') if isinstance(frame.get('params'), dict) else {}
    raw_questions = fp.get('questions') if isinstance(fp.get('questions'), list) else []
    questions = []
    for idx, item in enumerate(raw_questions[:6]):
        if not isinstance(item, dict):
            continue
        qid = str(item.get('id') or f'q{idx+1}').strip()[:64]
        qtext = str(item.get('question') or item.get('prompt') or item.get('message') or '').strip()[:512]
        header = str(item.get('header') or '').strip()[:120]
        raw_opts = item.get('options') if isinstance(item.get('options'), list) else []
        norm_opts = []
        for oidx, opt in enumerate(raw_opts[:8]):
            if isinstance(opt, dict):
                lbl = str(opt.get('label') or opt.get('value') or f'Option {oidx+1}').strip()[:120]
                desc = str(opt.get('description') or '').strip()[:180]
            else:
                lbl = str(opt or '').strip()[:120]
                desc = ''
            if lbl:
                norm_opts.append({'label': lbl, 'description': desc})
        if qtext or norm_opts:
            questions.append({
                'id': qid,
                'header': header,
                'question': qtext or header or '需要你的确认',
                'isOther': bool(item.get('isOther', True)),
                'options': norm_opts,
            })
    if not questions:
        fallback_q = str(fp.get('question') or fp.get('prompt') or fp.get('message') or 'Codex 请求你的决策确认').strip()[:512]
        questions.append({'id': 'answer', 'header': '', 'question': fallback_q, 'isOther': True, 'options': []})
    q0 = questions[0]
    options = []
    for idx, opt in enumerate((q0.get('options') or [])[:8]):
        lbl = opt['label']
        desc = opt.get('description') or ''
        options.append({
            'optionId': f'answer_{idx}',
            'kind': 'allow_once',
            'name': f'{lbl} — {desc}' if desc else lbl,
            'answerValue': lbl,
        })
    options.append({'optionId': 'reject_once', 'kind': 'reject_once', 'name': '跳过 / 暂不回答'})
    return {
        'id': frame['id'],
        'protocol': 'codex',
        'codex_method': method,
        'allow_custom': True,
        'questions': questions,
        'params': {
            'sessionId': raw_session_id,
            'toolCall': {
                'title': 'AskUserQuestion',
                'method': method,
                'questions': questions,
                'input': {'questions': questions},
            },
            'options': options,
        },
    }


def _open_native_permission(cfg, frame, serial):
    identity=frame.get('id');params=frame.get('params') or {}
    if isinstance(identity,bool) or not isinstance(identity,(str,int)) or len(str(identity))>128:return False
    if params.get('sessionId') != cfg['session_id'].split(':',1)[1]:return False
    options=[]
    for option in params.get('options') or []:
        if not isinstance(option,dict):continue
        if option.get('kind') not in ('allow_once','reject_once'):continue
        oid=option.get('optionId')
        if isinstance(oid,str) and oid and len(oid)<=128 and not any(x['id']==oid for x in options):
            item={'id':oid,'kind':option['kind'],'label':str(option.get('name') or option['kind'])[:256]}
            if isinstance(option.get('answerValue'),str) and option['answerValue']:
                item['answer_value']=option['answerValue'][:128]
            options.append(item)
    with closing(_stream_db()) as db,db:
        db.execute('BEGIN IMMEDIATE');_permission_schema(db)
        row=db.execute('SELECT body FROM requests WHERE id=? AND session=?',(cfg['request_id'],cfg['session_id'])).fetchone()
        rec=json.loads(row[0]) if row else {}
        if rec.get('execution_status')!='running' or not _permission_owner(rec,cfg['session_id']):return False
        for (body,) in db.execute('SELECT body FROM native_permissions WHERE request=?',(cfg['request_id'],)):
            prior=json.loads(body)
            if prior['serial']==serial and json.dumps(prior['frame']['id'])==json.dumps(identity):return True
        if db.execute('SELECT COUNT(*) FROM native_permissions WHERE request=?',(cfg['request_id'],)).fetchone()[0]>=256:return False
        if not _permission_capacity(db):return False
        tool=params.get('toolCall') if isinstance(params.get('toolCall'),dict) else {}
        detail=json.dumps(tool,ensure_ascii=False)
        if len(detail)>8192:
            options=[x for x in options if x['kind']!='allow_once']
            detail=detail[:8192]+'…'
        entry={'id':str(uuid.uuid4()),'frame':{'id':identity},'serial':serial,'options':options,'title':str(tool.get('title') or '')[:512],'detail':detail,
            'owner':_permission_owner(rec,cfg['session_id']),'pid':rec['pid'],'expires_at':_now()+NATIVE_APPROVAL_TTL_MS,'status':'pending'}
        if frame.get('allow_custom'):
            entry['allow_custom']=True
        if isinstance(frame.get('questions'),list) and frame.get('questions'):
            entry['questions']=frame['questions']
        if frame.get('protocol')=='claude':
            entry.update(protocol='claude',original_input=frame['original_input'])
        elif frame.get('protocol')=='codex':
            entry.update(protocol='codex',codex_method=str(frame.get('codex_method') or 'item/requestApproval')[:256])
            if frame.get('elicitation_mode'):
                entry['elicitation_mode']=str(frame['elicitation_mode'])[:32]
            if frame.get('allow_persist_session'):
                entry['allow_persist_session']=True
            if frame.get('elicitation_field'):
                entry['elicitation_field']=str(frame['elicitation_field'])[:120]
            if isinstance(frame.get('elicitation_defaults'),dict) and frame['elicitation_defaults']:
                entry['elicitation_defaults']=frame['elicitation_defaults']
        db.execute('INSERT INTO native_permissions VALUES(?,?,?,?)',(entry['id'],cfg['request_id'],cfg['session_id'],json.dumps(entry)))
        _permission_activity(db,cfg,entry,'pending')
    return True


def submit_native_permission(cfg):
    sid,rid=cfg.get('sessionId'),cfg.get('requestId');pid=cfg.get('permissionId');choice=cfg.get('optionId')
    if not isinstance(sid,str) or not sid.startswith(ALL_APPROVAL_PREFIXES):raise ValueError('HARNESS_APPROVAL_UNSUPPORTED')
    _stream_records(sid)
    with closing(_stream_db()) as db,db:
        db.execute('BEGIN IMMEDIATE');_permission_schema(db)
        row=db.execute('SELECT body FROM native_permissions WHERE id=? AND request=? AND session=?',(pid,rid,sid)).fetchone()
        if not row:raise ValueError('HARNESS_APPROVAL_NOT_FOUND')
        entry=json.loads(row[0])
        recrow=db.execute('SELECT body FROM requests WHERE id=? AND session=?',(rid,sid)).fetchone()
        rec=json.loads(recrow[0]) if recrow else {}
        if rec.get('execution_status')!='running' or _permission_owner(rec,sid)!=entry['owner'] or rec.get('pid')!=entry['pid'] or not _permission_owner_alive(rec,sid):
            raise ValueError('HARNESS_APPROVAL_EXPIRED')
        if entry['status']!='pending':
            if entry.get('choice')!=choice:raise ValueError('HARNESS_APPROVAL_CONFLICT')
            return {'status':entry['status'],'permission_id':pid}
        if _now()>=entry['expires_at']:raise ValueError('HARNESS_APPROVAL_EXPIRED')
        is_custom_choice = isinstance(choice, str) and choice.startswith('custom:') and bool(choice[7:].strip()) and bool(entry.get('allow_custom'))
        if choice is not None and not is_custom_choice and not any(x['id']==choice for x in entry['options']):raise ValueError('HARNESS_APPROVAL_OPTION_INVALID')
        if sid.startswith('claude-jsonl:') and any(x['id']==choice and x['kind']=='allow_once' for x in entry['options']):
            policy=rec.get('tool_authorization') or {}
            current=cfg.get('claudeTools',[])
            if policy.get('version')!=1 or policy.get('approval_mode') not in ('interactive','workspace_auto','full_auto','read_only') or entry.get('title') not in policy.get('tools',[]) or not isinstance(current,list) or entry.get('title') not in current:
                raise ValueError('HARNESS_TOOL_NOT_GRANTED')
        entry.update(status='queued',choice=choice)
        db.execute('UPDATE native_permissions SET body=? WHERE id=?',(json.dumps(entry),pid))
        _permission_activity(db,{'session_id':sid,'request_id':rid},entry,'queued')
        return {'status':'queued','permission_id':pid}


def _flush_native_permissions(cfg, pipe):
    with closing(_stream_db()) as db,db:
        db.execute('BEGIN IMMEDIATE');_permission_schema(db)
        request=db.execute('SELECT body FROM requests WHERE id=? AND session=?',(cfg['request_id'],cfg['session_id'])).fetchone()
        rec=json.loads(request[0]) if request else {}
        if rec.get('execution_status')!='running':return
        cancelled=bool(rec.get('cancel_requested_at'))
        ready=[]
        for (body,) in db.execute('SELECT body FROM native_permissions WHERE request=? AND session=?',(cfg['request_id'],cfg['session_id'])):
            entry=json.loads(body)
            if entry['status'] in ('pending','queued') and (_now()>=entry['expires_at'] or cancelled):
                entry.update(status='queued',choice=None)
            if entry['status']=='queued':
                entry['status']='dispatching'
                db.execute('UPDATE native_permissions SET body=? WHERE id=?',(json.dumps(entry),entry['id']))
                ready.append(entry)
    # Claim once before writing. A failed or interrupted write is never retried.
    for entry in ready:
        choice=entry.get('choice')
        custom_answer = choice[7:].strip()[:512] if isinstance(choice, str) and choice.startswith('custom:') and choice[7:].strip() else None
        outcome={'outcome':'cancelled'} if choice is None else {'outcome':'selected','optionId':choice}
        selected_opt=next((x for x in entry['options'] if x['id']==choice),None)
        allowed=bool(custom_answer or (selected_opt and selected_opt.get('kind')=='allow_once'))
        if entry.get('protocol')=='claude':
            if allowed:
                updated_input=entry['original_input']
                resolved_val = custom_answer or (selected_opt.get('answer_value') if selected_opt else None)
                if entry.get('title')=='AskUserQuestion' and resolved_val and isinstance(updated_input,dict):
                    updated_input=dict(updated_input)
                    qs=updated_input.get('questions')
                    q_key=(qs[0].get('question') if isinstance(qs,list) and qs and isinstance(qs[0],dict) else None) or 'question'
                    updated_input['answers']={str(q_key):resolved_val}
                answer={'behavior':'allow','updatedInput':updated_input}
            else:
                answer={'behavior':'deny','message':'Tool execution was not approved'}
            pipe.send({'type':'control_response','response':{'subtype':'success','request_id':entry['frame']['id'],'response':answer}})
        elif entry.get('protocol')=='codex':
            if _is_codex_elicitation_method(entry.get('codex_method')):
                if allowed:
                    resp={'action':'accept'}
                    if entry.get('elicitation_mode')!='url':
                        content=dict(entry.get('elicitation_defaults') or {})
                        field_name=entry.get('elicitation_field')
                        resolved_val=custom_answer or (selected_opt.get('answer_value') if selected_opt else None)
                        if field_name and resolved_val is not None:
                            content[field_name]=resolved_val
                        resp['content']=content
                    if choice=='allow_session' and entry.get('allow_persist_session'):
                        resp['_meta']={'persist':'session'}
                    pipe.send({'id':entry['frame']['id'],'result':resp})
                else:
                    pipe.send({'id':entry['frame']['id'],'result':{'action':'cancel' if cancelled else 'decline'}})
            elif _is_codex_user_input_method(entry.get('codex_method')):
                resolved_val = custom_answer or (selected_opt.get('answer_value') if selected_opt else None)
                if allowed and resolved_val:
                    qs = entry.get('questions') if isinstance(entry.get('questions'), list) else []
                    answers = {}
                    for idx, q in enumerate(qs):
                        qid = str((q.get('id') if isinstance(q, dict) else '') or f'q{idx+1}')
                        answers[qid] = {'answers': [resolved_val]}
                    if not answers:
                        answers['answer'] = {'answers': [resolved_val]}
                    pipe.send({'id':entry['frame']['id'],'result':{'answers':answers}})
                else:
                    pipe.send({'id':entry['frame']['id'],'result':{'answers':{}}})
            else:
                decision='accept' if allowed else ('cancel' if cancelled else 'decline')
                pipe.send({'id':entry['frame']['id'],'result':{'decision':decision}})
        else:pipe.send({'jsonrpc':'2.0','id':entry['frame']['id'],'result':{'outcome':outcome}})
        with closing(_stream_db()) as db,db:
            entry['status']='sent'
            db.execute('UPDATE native_permissions SET body=? WHERE id=?',(json.dumps(entry),entry['id']))
            _permission_activity(db,cfg,entry,'approved' if allowed else 'denied')
            _append_event(db,cfg,'permission_decision',{'permission_id':entry['id'],'local_decision':'approved' if allowed else 'denied'})


_PAYG_ENV_KEYS = (
    'OPENROUTER_API_KEY',
    'ANTHROPIC_API_KEY',
    'ANTHROPIC_BASE_URL',
    'OPENAI_API_KEY',
    'OPENAI_BASE_URL',
)


def _strip_payg_env(env):
    if not isinstance(env, dict):
        return env
    cleaned = dict(env)
    for k in _PAYG_ENV_KEYS:
        cleaned.pop(k, None)
    return cleaned


def _prepare_agy_env(env, home_dir=None, platform=None):
    cleaned = _strip_payg_env(env)
    if not isinstance(cleaned, dict):
        return cleaned
    plat = platform if platform is not None else sys.platform
    if plat.startswith('linux') and not str(cleaned.get('AGY_CLI_FORCE_FILE_TOKEN_STORAGE') or '').strip():
        home = Path(home_dir) if home_dir is not None else Path.home()
        cli_dir = home / '.gemini' / 'antigravity-cli'
        if (cli_dir / 'antigravity-oauth-token-unified').is_file() or (cli_dir / 'antigravity-oauth-token').is_file():
            cleaned['AGY_CLI_FORCE_FILE_TOKEN_STORAGE'] = '1'
    return cleaned


def _classify_acp_rpc_error(err_obj):
    if isinstance(err_obj, dict):
        code = err_obj.get('code')
        msg = str(err_obj.get('message') or '').lower()
        if code == -32000 or 'authentication required' in msg or 'not signed in' in msg or 'auth_required' in msg:
            return 'HARNESS_AUTH_REQUIRED'
    elif isinstance(err_obj, str):
        low = err_obj.lower()
        if 'authentication required' in low or 'not signed in' in low or 'auth_required' in low:
            return 'HARNESS_AUTH_REQUIRED'
    return 'HARNESS_RESUME_REJECTED'


class AgyAcpSession:
    """One official connection; load replay is never a new execution event."""
    def __init__(self, exe, raw, cwd, env, acp_cmd=None):
        self.raw, self.serial = raw, 0
        self.current_model_id = None
        self.available_models = []
        cmd = acp_cmd or [exe, 'acp', '--stdio']
        target_name = os.path.basename(str(cmd[0] if cmd else exe)).lower()
        effective_env = _prepare_agy_env(env) if target_name.startswith('agy') else env
        self.pipe = NativePipe(cmd, cwd, effective_env)
        try:
            result = self.control('initialize', {'protocolVersion': 1,
                'clientCapabilities': {}, 'clientInfo': {'name': 'bob-native', 'version': '1.0.1'}})
            if raw is None:
                result = self.control('session/new', {'cwd': cwd, 'mcpServers': []})
                self.raw = validate_new_native_id(result.get('sessionId'))
            else:
                if not result.get('agentCapabilities', {}).get('loadSession'):
                    raise ValueError('HARNESS_NATIVE_RESUME_UNSUPPORTED')
                result = self.control('session/load', {'sessionId': raw, 'cwd': cwd, 'mcpServers': []})
                if result.get('sessionId', raw) != raw:
                    raise ValueError('HARNESS_SESSION_MISMATCH')
            models_info = result.get('models') if isinstance(result, dict) else None
            if isinstance(models_info, dict):
                self.current_model_id = str(models_info.get('currentModelId') or '').strip() or None
                self.available_models = [
                    str(m.get('modelId') or '').strip()
                    for m in (models_info.get('availableModels') or [])
                    if isinstance(m, dict) and str(m.get('modelId') or '').strip()
                ]
        except Exception:
            self.close()
            raise

    def resolve_model_id(self, requested, effort=None):
        req = str(requested or '').strip()
        if not req:
            return None
        if '/' in req:
            raise ValueError('HARNESS_MODEL_UNSUPPORTED')
        avail = self.available_models or []
        if not avail or req in avail:
            return req
        eff = str(effort or '').strip().lower()
        if eff:
            cand = f'{req}-{eff}'
            if cand in avail:
                return cand
        for suffix in ('-high', '-medium', '-low'):
            cand = f'{req}{suffix}'
            if cand in avail:
                return cand
        raise ValueError('HARNESS_MODEL_UNSUPPORTED')

    def set_model(self, requested, effort=None):
        target = self.resolve_model_id(requested, effort)
        if not target or target == self.current_model_id:
            return target or self.current_model_id
        self.control('session/set_model', {'sessionId': self.raw, 'modelId': target})
        self.current_model_id = target
        return target

    def close(self):
        self.pipe.close()

    def request(self, method, params):
        self.serial += 1
        self.pipe.send({'jsonrpc': '2.0', 'id': self.serial, 'method': method, 'params': params})
        return self.serial

    def deny_request(self, frame):
        if 'id' not in frame or not frame.get('method'): return False
        if frame['method'] == 'session/request_permission':
            response = {'result': {'outcome': {'outcome': 'cancelled'}}}
        else:
            response = {'error': {'code': -32601, 'message': 'Client operation not enabled'}}
        self.pipe.send({'jsonrpc': '2.0', 'id': frame['id'], **response})
        return True

    def control(self, method, params):
        wanted = self.request(method, params)
        deadline = time.monotonic() + 180
        while time.monotonic() < deadline:
            frame = self.pipe.receive(.5)
            if frame is None: continue
            if self.deny_request(frame): continue
            # session/load may replay hundreds of updates, including tool calls.
            # Consume these without storing them under the next request ID.
            if frame.get('method'): continue
            if frame.get('id') != wanted: continue
            if 'error' in frame: raise ValueError(_classify_acp_rpc_error(frame.get('error')))
            return frame.get('result') or {}
        raise ValueError('HARNESS_TIMEOUT')

    def prompt(self, cfg):
        rid = cfg['request_id']
        if _cancel_requested(rid):
            _stream_update(rid, execution_status='cancelled', ended_at=_now(), cancel_confirmed_by='not_dispatched')
            _stream_event(cfg, 'cancelled')
            return
        # Persist dispatch intent before writing. A lost response stays unknown;
        # ACP has no proved exact-turn lookup, so never retry the prompt here.
        if str(cfg.get('model_override') or '').strip():
            self.set_model(cfg.get('model_override'), cfg.get('reasoning_effort'))
        running_meta = {
            'execution_status': 'running',
            'pid': os.getpid(),
            'native_session_id': self.raw,
            'turn_start_requested': True,
            'transport': 'agy-acp',
        }
        if self.current_model_id:
            running_meta['effective_model'] = self.current_model_id
        _stream_update(rid, **running_meta)
        _stream_event(cfg, 'running')
        wanted = self.request('session/prompt', {'sessionId': self.raw,
            'prompt': [{'type': 'text', 'text': cfg['text']}]})
        _stream_update(rid, acp_request_id=wanted)
        reply, cancel_sent = '', False
        while True:
            if not cancel_sent and _cancel_requested(rid):
                self.pipe.send({'jsonrpc': '2.0', 'method': 'session/cancel', 'params': {'sessionId': self.raw}})
                cancel_sent = True
                _stream_update(rid, cancel_dispatched_at=_now())
            if cfg.get('approval_mode') in ('interactive', 'workspace_auto', 'full_auto', 'read_only'):
                _flush_native_permissions(cfg, self.pipe)
            frame = self.pipe.receive(.5)
            if frame is None: continue
            params = frame.get('params') or {}
            if frame.get('method'):
                if params.get('sessionId') != self.raw:
                    self.deny_request(frame)
                    continue
                if len(json.dumps(frame, ensure_ascii=False).encode('utf-8')) > 262144:
                    raise ValueError('HARNESS_OUTPUT_LIMIT')
                mode = cfg.get('approval_mode')
                if frame['method'] == 'session/request_permission':
                    if mode in ('interactive', 'workspace_auto', 'full_auto'):
                        tool_call = params.get('toolCall') or {}
                        tool_name = _acp_tool_from_sid(cfg.get('session_id')) or (cfg.get('new_harness') if cfg.get('new_harness') in GENERIC_ACP_SPECS else 'agy')
                        auto_allow = (
                            (mode == 'workspace_auto' and not _is_high_risk_tool_call(tool_name, tool_call, cfg.get('work_cwd')))
                            or (mode == 'full_auto' and not _is_catastrophic_host_call(tool_name, tool_call))
                        )
                        if auto_allow:
                            allow_id = next((o.get('optionId') for o in (params.get('options') or []) if isinstance(o, dict) and o.get('kind') in ('allow_once', 'allow_always') and o.get('optionId')), None)
                            if allow_id:
                                self.pipe.send({'jsonrpc': '2.0', 'id': frame['id'], 'result': {'outcome': {'outcome': 'selected', 'optionId': allow_id}}})
                                _capture_agy_event(cfg, frame, wanted, decision='approved')
                                continue
                        _capture_agy_event(cfg, frame, wanted)
                        if _open_native_permission(cfg, frame, wanted): continue
                    else:
                        _capture_agy_event(cfg, frame, wanted)
                    self.deny_request(frame)
                    _capture_agy_event(cfg, frame, wanted, decision='denied')
                    continue
                _capture_agy_event(cfg, frame, wanted)
                if self.deny_request(frame):
                    continue
                update = params.get('update') or {}
                if frame['method'] == 'session/update' and update.get('sessionUpdate') == 'agent_message_chunk':
                    content = update.get('content') or {}
                    delta = content.get('text', '') if content.get('type') == 'text' else ''
                    if not isinstance(delta, str): raise ValueError('HARNESS_TRANSPORT_FAILED')
                    if delta:
                        reply += delta
                        if len(reply) > 262144: raise ValueError('HARNESS_OUTPUT_LIMIT')
                        _stream_event(cfg, 'text_delta', {'text': delta})
                        _stream_update(rid, reply_text=reply)
                continue
            if frame.get('id') != wanted: continue
            if 'error' in frame: raise ValueError('HARNESS_TURN_FAILED')
            reason = (frame.get('result') or {}).get('stopReason')
            if reason not in ('end_turn', 'cancelled'):
                raise ValueError('HARNESS_OUTPUT_TRUNCATED' if reason in ('max_tokens', 'max_turn_requests') else 'HARNESS_TURN_FAILED')
            state = 'cancelled' if reason == 'cancelled' else 'completed'
            # An authoritative end_turn may contain only tool/permission events.
            # Empty visible text is not an unknown execution or reason to replay.
            _stream_event(cfg, 'source_event', {'source': 'agy-acp', 'method': 'session/prompt_result',
                'acp_request_id': wanted, 'session_id': cfg['session_id'], 'stop_reason': reason})
            _stream_update(rid, execution_status=state, ended_at=_now(),
                cancel_confirmed_by='acp_stop_reason' if state == 'cancelled' else None)
            _stream_event(cfg, state)
            return



def _claude_tool_arguments(cfg):
    # Only the host grant supplies this list. Never accept wildcard/default
    # bundles: each enabled tool must pass the existing one-shot approval path.
    tools=cfg.get('claude_tools',[])
    if not isinstance(tools,list) or len(tools)>32 or any(not isinstance(t,str) or not re.fullmatch(r'[A-Z][A-Za-z0-9_]{0,63}',t) or t=='Default' for t in tools):
        raise ValueError('HARNESS_TOOL_POLICY_INVALID')
    tools=list(dict.fromkeys(tools))
    if cfg.get('approval_mode') not in ('interactive','workspace_auto','full_auto','read_only') or not tools:
        return ['--tools','','--permission-mode','plan']
    return ['--tools',','.join(tools),'--permission-mode','default',
        '--permission-prompt-tool','stdio','--settings',
        json.dumps({'permissions':{'ask':tools}},ensure_ascii=False)]


def _codex_turn_policies(mode, creating=False, userns_restricted=None):
    if userns_restricted is None:
        userns_restricted = _linux_userns_restricted()
    if mode in ('deny', 'read_only', None, '') or (creating and mode not in ('full_auto', 'workspace_auto', 'interactive')):
        return False, 'never', 'read-only', {'type': 'readOnly'}
    if mode == 'full_auto':
        return True, 'on-request', 'danger-full-access', {'type': 'dangerFullAccess'}
    if mode == 'workspace_auto':
        if userns_restricted:
            return True, 'on-request', 'danger-full-access', {'type': 'dangerFullAccess'}
        return True, 'on-request', 'workspace-write', {'type': 'workspaceWrite'}
    if userns_restricted:
        return True, 'untrusted', 'danger-full-access', {'type': 'dangerFullAccess'}
    return True, 'on-request', 'workspace-write', {'type': 'workspaceWrite'}

def validate_new_native_id(raw):
    if not isinstance(raw, str) or not re.fullmatch(r'[a-zA-Z0-9-]{8,80}', raw):
        raise ValueError('HARNESS_IDENTITY_UNCONFIRMED')
    return raw


def _native_worker(cfg):
    global _worker_policy
    _worker_policy = cfg
    sid, rid, text = cfg['session_id'], cfg['request_id'], cfg['text']
    tool, raw = sid.split(':', 1)
    creating = cfg.get('new_harness')
    tool = creating or ('claude' if tool == 'claude-jsonl' else tool)
    env = _augment_user_path()
    exe = (_resolve_acp_command(tool, env)[0] if tool in GENERIC_ACP_SPECS else shutil.which(tool, path=env['PATH'])); pipe = None; grok_prompt_file = None
    reply = ''; terminal = False; identity = False; cancel_sent = False; cancelled = False
    claude_cancel_ack=False;claude_cancel_terminal=False;claude_cancel_deadline=None;soft_cancel_deadline=None
    pending_delta = ''; last_delta_flush = 0.0; last_recorded_frame = None
    def _flush_pending_delta():
        nonlocal pending_delta, last_delta_flush
        if not pending_delta:
            return
        chunk = pending_delta
        pending_delta = ''
        last_delta_flush = time.monotonic()
        _stream_event(cfg, 'text_delta', {'text': chunk})
        _stream_update(rid, reply_text=reply)
    codex_stream = CodexTurnStream(raw)
    pending_frames = deque(); ready_frames = deque(); pending_bytes = 0
    try:
        if _cancel_requested(rid):
            _stream_update(rid,execution_status='cancelled',ended_at=_now(),cancel_confirmed_by='not_dispatched')
            _stream_event(cfg,'cancelled');return
        if not exe: raise ValueError('HARNESS_EXECUTABLE_MISSING')
        cwd = cfg['work_cwd']
        if not Path(cwd).is_dir(): raise ValueError('HARNESS_WORKSPACE_MISSING')
        if tool == 'codex':
            if not creating and cfg.get('takeover') is True:
                _release_codex_terminal_holder(raw, cfg.get('jsonl_path') or '')
            pipe, loaded = _open_loaded_codex(raw) if not creating else (None, None)
            if pipe is not None:
                turns = (loaded or {}).get('turns') or []
                if turns and turns[-1].get('status') == 'inProgress':
                    raise ValueError('HARNESS_SESSION_BUSY')
            else:
                pipe = NativePipe([exe,'app-server'],cwd,env)
                pipe.send({'id':1,'method':'initialize','params':{'clientInfo':{'name':'bob-native','version':'1.0.1'}}})
                init_deadline=time.monotonic()+30
                while True:
                    frame=pipe.receive(timeout=max(1,init_deadline-time.monotonic()))
                    if frame.get('method'):
                        if 'id' in frame:pipe.send({'id':frame['id'],'error':{'code':-32000,'message':'Bob read-only verification denies tool approval'}})
                        if time.monotonic()>=init_deadline:raise ValueError('HARNESS_TIMEOUT')
                        continue
                    if frame.get('id')==1:
                        if 'error' in frame:raise ValueError('HARNESS_INITIALIZE_REJECTED')
                        break
                    if time.monotonic()>=init_deadline:raise ValueError('HARNESS_TIMEOUT')
                pipe.send({'method':'initialized','params':{}})
            codex_interactive, codex_approval_policy, codex_sandbox, codex_sandbox_policy = _codex_turn_policies(
                cfg.get('approval_mode'), bool(creating)
            )
            params = {'cwd':cwd, 'approvalPolicy':codex_approval_policy, 'sandbox':codex_sandbox}
            if cfg.get('model_override'):
                params['model'] = cfg['model_override']
            if not creating:
                params['threadId'] = raw
                params['excludeTurns'] = True
            pipe.send({'id':2, 'method':'thread/start' if creating else 'thread/resume', 'params':params})
        elif tool == 'claude':
            if not creating:
                if cfg.get('takeover') is True:
                    _release_claude_terminal_holder(exe,raw,env)
                _ensure_claude_session_available(exe,raw,env)
            session_flag = '--session-id' if creating else '--resume'
            claude_extra = []
            if cfg.get('model_override'):
                claude_extra.extend(['--model', cfg['model_override']])
            if cfg.get('reasoning_effort') in ('low', 'medium', 'high'):
                claude_extra.extend(['--effort', cfg['reasoning_effort']])
            pipe = _claude_durable_pipe([exe,session_flag,raw,'-p','--input-format','stream-json','--output-format','stream-json','--verbose',
                '--include-partial-messages',*claude_extra]+_claude_tool_arguments(cfg),cwd,env,sid,rid)
            _claude_initialize(pipe,raw,text)
            if _cancel_requested(rid):
                _stream_update(rid,execution_status='cancelled',ended_at=_now(),cancel_confirmed_by='not_dispatched')
                _stream_event(cfg,'cancelled');return
            user_uuid=str(uuid.uuid5(uuid.NAMESPACE_URL,'bob-native:'+sid+':'+rid))
            # Persist the exact input anchor before dispatch; text matching is
            # insufficient when identical prompts occur in the same session.
            _stream_update(rid,native_user_message_id=user_uuid,native_session_id=raw)
            pipe.send({'type':'user','uuid':user_uuid,'session_id':raw,'parent_tool_use_id':None,'message':{'role':'user','content':text}})
        elif tool == 'grok':
            import tempfile as _tf
            tf = _tf.NamedTemporaryFile(mode='w', encoding='utf-8', prefix='bob-grok-prompt-', suffix='.txt', delete=False)
            tf.write(text)
            tf.close()
            grok_prompt_file = tf.name
            gmode = str(cfg.get('approval_mode') or 'full_auto').strip().lower()
            grok_perm = 'bypassPermissions' if gmode == 'full_auto' else ('acceptEdits' if gmode == 'workspace_auto' else ('default' if gmode == 'interactive' else 'plan'))
            grok_cmd = [exe, '--session-id' if creating else '--resume', raw, '-p', '--prompt-file', grok_prompt_file,
                '--output-format', 'stream-json', '--include-partial-messages', '--cwd', cwd, '--permission-mode', grok_perm]
            if cfg.get('model_override'):
                grok_cmd.extend(['--model', cfg['model_override']])
            if cfg.get('reasoning_effort') in ('low', 'medium', 'high', 'xhigh', 'max', 'ultra'):
                grok_cmd.extend(['--reasoning-effort', cfg['reasoning_effort']])
            _stream_update(rid, native_session_id=raw)
            pipe = NativePipe(grok_cmd, cwd, env)
            try:
                pipe.p.stdin.close()
            except Exception:
                pass
        elif tool == 'pi':
            model_args=[]
            profile=Path.home()/'.local/share/bob-native/pi-profile.json'
            if profile.is_file():
                settings=json.loads(profile.read_text(encoding='utf-8'))
                env['PI_CODING_AGENT_DIR']=str(profile.parent/'pi')
                env['BOB_PI_API_KEY']=settings['api_key']
                thinking_mode = cfg.get('reasoning_effort') if cfg.get('reasoning_effort') in ('low', 'medium', 'high') else 'off'
                pi_model = cfg.get('model_override') or settings['model']
                model_args=['--provider',settings['provider'],'--model',pi_model,'--thinking',thinking_mode]
            elif cfg.get('model_override') or cfg.get('reasoning_effort') in ('low', 'medium', 'high'):
                if cfg.get('model_override'):
                    model_args.extend(['--model', cfg['model_override']])
                if cfg.get('reasoning_effort') in ('low', 'medium', 'high'):
                    model_args.extend(['--thinking', cfg['reasoning_effort']])
            session_args = ['--session-dir',cfg['pi_session_dir']] if creating else ['--session',cfg['jsonl_path']]
            pipe = NativePipe([exe,*model_args,'--mode','rpc',*session_args,'--no-tools',
                '--no-extensions','--no-skills','--no-prompt-templates','--no-themes'],cwd,env)
            pipe.send({'id':'identity','type':'get_state'})
        elif tool in GENERIC_ACP_SPECS:
            acp_exe, acp_cmd = _resolve_acp_command(tool, env, cfg.get('model_override'))
            if not acp_exe:
                raise ValueError('HARNESS_EXECUTABLE_MISSING')
            pipe = AgyAcpSession(acp_exe, None if creating else raw, cwd, env, acp_cmd=acp_cmd)
            if creating:
                _stream_update(rid,native_session_id=pipe.raw)
                if tool in GENERIC_ONLY_ACP_TOOLS:
                    _record_acp_session(f'{tool}:{pipe.raw}', tool, cwd, str(cfg.get('text') or ''))
            pipe.prompt(cfg)
            return
        else: raise ValueError('HARNESS_NATIVE_RESUME_UNSUPPORTED')
        _stream_update(rid, execution_status='running', pid=os.getpid())
        _stream_event(cfg,'running')
        startup_deadline = time.monotonic()+180
        while True:
            # A confirmed native turn is supervised until its terminal event.
            # An HTTP/startup timeout must not kill a healthy long-running turn.
            confirmed = identity and (tool != 'codex' or codex_stream.turn_id is not None)
            if not confirmed and time.monotonic() >= startup_deadline:
                raise ValueError('HARNESS_TIMEOUT')
            if claude_cancel_deadline and time.monotonic()>claude_cancel_deadline:raise ValueError('HARNESS_CANCEL_UNCONFIRMED')
            if soft_cancel_deadline and time.monotonic() >= soft_cancel_deadline:
                _flush_pending_delta()
                if pipe:
                    pipe.close()
                    pipe = None
                _stream_update(rid, execution_status='cancelled', ended_at=_now(), native_session_id=raw, cancel_confirmed_by='process_terminated')
                _stream_event(cfg, 'cancelled')
                return
            if not cancel_sent and tool in ('codex','pi','claude','grok') and _cancel_requested(rid):
                if tool == 'grok':
                    cancel_sent = True
                    _stream_update(rid, cancel_dispatched_at=_now())
                    if pipe:
                        pipe.close()
                        pipe = None
                    _flush_pending_delta()
                    _stream_update(rid, execution_status='cancelled', ended_at=_now(), native_session_id=raw, cancel_confirmed_by='process_terminated')
                    _stream_event(cfg, 'cancelled')
                    return
                if identity:
                    if tool=='pi':
                        pipe.send({'id':'bob-cancel','type':'abort'});cancel_sent=True
                    elif tool=='claude':
                        pipe.send({'type':'control_request','request_id':'bob-cancel-'+rid,'request':{'subtype':'interrupt'}});cancel_sent=True
                    elif codex_stream.turn_id:
                        pipe.send({'id':4,'method':'turn/interrupt','params':{'threadId':raw,'turnId':codex_stream.turn_id}});cancel_sent=True
                    if cancel_sent:
                        _stream_update(rid,cancel_dispatched_at=_now())
                        if tool in ('codex','pi') and soft_cancel_deadline is None:
                            soft_cancel_deadline = time.monotonic() + max(1.0, float(os.environ.get('BOB_NATIVE_CANCEL_GRACE_SECS', '8')))
                elif tool in ('codex','pi') and soft_cancel_deadline is None:
                    soft_cancel_deadline = time.monotonic() + max(1.0, float(os.environ.get('BOB_NATIVE_CANCEL_GRACE_SECS', '8')))
            if tool in ('claude','codex') and cfg.get('approval_mode') in ('interactive','workspace_auto','full_auto','read_only'):_flush_native_permissions(cfg,pipe)
            frame, already_answered = ready_frames.popleft() if ready_frames else (pipe.receive(timeout=0.15 if pending_delta else 0.5), False)
            if frame is None:
                _flush_pending_delta()
                continue
            frame_name = str(frame.get('method') or frame.get('event') or frame.get('type') or frame.get('id'))[:100]
            if frame_name != last_recorded_frame:
                last_recorded_frame = frame_name
                _stream_update(rid,last_protocol_frame=frame_name)
            delta = ''; snapshot = None
            if tool == 'codex':
                # Server requests have their own ID namespace. Never treat an
                # approval request numbered 2/3 as our resume/start response.
                if frame.get('method') and 'id' in frame:
                    mode = cfg.get('approval_mode')
                    method_str = str(frame.get('method') or '')
                    codex_interactive = mode in ('interactive', 'workspace_auto', 'full_auto')
                    is_approval_req = method_str.endswith('/requestApproval')
                    is_elicitation_req = _is_codex_elicitation_method(method_str)
                    is_user_input_req = _is_codex_user_input_method(method_str)
                    if not already_answered and codex_interactive and identity and codex_stream.turn_id and is_approval_req:
                        fp = frame.get('params') if isinstance(frame.get('params'), dict) else {}
                        if (mode == 'full_auto' and not _is_catastrophic_host_call(method_str, fp)) or (
                            mode == 'workspace_auto' and not _is_high_risk_tool_call(method_str, fp, cfg.get('work_cwd'))
                        ):
                            pipe.send({'id': frame['id'], 'result': {'decision': 'accept'}})
                            continue
                    if not already_answered and codex_interactive and identity and codex_stream.turn_id and is_elicitation_req:
                        if _should_auto_accept_codex_elicitation(mode, frame):
                            pipe.send({'id': frame['id'], 'result': {'action': 'accept', 'content': {}}})
                            continue
                    if codex_stream.turn_id:
                        _capture_codex_event(sid,raw,frame,'worker:'+rid,rid,codex_stream.turn_id)
                    if not already_answered:
                        if identity and codex_stream.turn_id and is_elicitation_req:
                            if codex_interactive or not _is_codex_mcp_tool_approval(frame):
                                normalized = _normalize_codex_elicitation(raw, frame)
                                if _open_native_permission(cfg, normalized, 1):
                                    continue
                            pipe.send({'id': frame['id'], 'result': {'action': 'decline'}})
                            continue
                        if identity and codex_stream.turn_id and is_user_input_req:
                            normalized = _normalize_codex_user_input(raw, frame)
                            if _open_native_permission(cfg, normalized, 1):
                                continue
                            pipe.send({'id': frame['id'], 'result': {'answers': {}}})
                            continue
                        if codex_interactive and identity and codex_stream.turn_id and is_approval_req:
                            fp = frame.get('params') if isinstance(frame.get('params'), dict) else {}
                            cmd = fp.get('command')
                            fpath = fp.get('filePath') or fp.get('path') or fp.get('reason')
                            title = str(cmd or fpath or frame.get('method') or 'Codex approval')[:512]
                            tool_call = {'title': title, 'method': frame.get('method'), 'params': fp}
                            if cmd: tool_call['command'] = str(cmd)[:1024]
                            if fpath: tool_call['file_path'] = str(fpath)[:1024]
                            normalized = {'id': frame['id'], 'protocol': 'codex', 'codex_method': frame.get('method'),
                                'params': {'sessionId': raw, 'toolCall': tool_call,
                                    'options': [{'optionId': 'allow_once', 'kind': 'allow_once', 'name': 'Allow once'},
                                                {'optionId': 'reject_once', 'kind': 'reject_once', 'name': 'Decline'}]}}
                            if _open_native_permission(cfg, normalized, 1):
                                continue
                            pipe.send({'id': frame['id'], 'result': {'decision': 'decline'}})
                            continue
                        pipe.send({'id':frame['id'],'error':{'code':-32000,'message':'Bob read-only verification denies tool approval'}})
                    params=frame.get('params') or {}
                    if identity and codex_stream.turn_id is None and isinstance(params,dict) and params.get('threadId')==raw:
                        pending_bytes += len(json.dumps(frame).encode('utf-8'))
                        if len(pending_frames)>=1024 or pending_bytes>1048576:
                            raise ValueError('HARNESS_TRANSPORT_FAILED')
                        # Replay only the observation after exact turn binding,
                        # never the response to the server-initiated request.
                        pending_frames.append((frame,True))
                    continue
                if frame.get('id')==2:
                    _stream_update(rid,resume_response_received=True)
                    if 'error' in frame:
                        code = 'HARNESS_SESSION_BUSY' if 'active writer' in str(frame['error']).lower() else 'HARNESS_RESUME_REJECTED'
                        raise ValueError(code)
                    thread = frame.get('result',{}).get('thread',{})
                    if creating:
                        raw = validate_new_native_id(thread.get('id'))
                        codex_stream = CodexTurnStream(raw)
                        _stream_update(rid,native_session_id=raw)
                    elif thread.get('id') != raw:
                        raise ValueError('HARNESS_SESSION_MISMATCH')
                    identity=True
                    if _cancel_requested(rid):
                        _stream_update(rid,execution_status='cancelled',ended_at=_now(),cancel_confirmed_by='not_dispatched')
                        _stream_event(cfg,'cancelled');return
                    _stream_update(rid,native_session_id=raw,turn_start_requested=True)
                    _, turn_approval_policy, _, turn_sandbox_policy = _codex_turn_policies(
                        cfg.get('approval_mode'), bool(creating)
                    )
                    turn_params = {'threadId':raw,'input':[{'type':'text','text':text}],
                        'approvalPolicy':turn_approval_policy,
                        'sandboxPolicy':turn_sandbox_policy}
                    if cfg.get('model_override'):
                        turn_params['model'] = cfg['model_override']
                    if cfg.get('reasoning_effort') in ('low', 'medium', 'high', 'xhigh', 'max', 'ultra'):
                        turn_params['effort'] = cfg['reasoning_effort']
                    pipe.send({'id':3,'method':'turn/start','params':turn_params})
                if frame.get('id')==3:
                    _stream_update(rid,turn_start_response_received=True)
                    if 'error' in frame: raise ValueError('HARNESS_SEND_REJECTED')
                    if not identity: raise ValueError('HARNESS_IDENTITY_UNCONFIRMED')
                    codex_stream.bind(frame.get('result') or {})
                    _stream_update(rid,native_turn_id=codex_stream.turn_id)
                    ready_frames.extend(pending_frames); pending_frames.clear(); pending_bytes=0
                method=frame.get('method',''); p=frame.get('params') or {}
                if method and isinstance(p,dict) and p.get('threadId')==raw:
                    if codex_stream.turn_id is None:
                        if not identity:continue
                        pending_bytes += len(json.dumps(frame).encode('utf-8'))
                        if len(pending_frames)>=1024 or pending_bytes>1048576:
                            raise ValueError('HARNESS_TRANSPORT_FAILED')
                        pending_frames.append((frame,False))
                        continue
                    if not (method.endswith('/delta') or method.endswith('Delta')):
                        _capture_codex_event(sid,raw,frame,'worker:'+rid,rid,codex_stream.turn_id)
                if method in ('item/agentMessage/delta','item/completed','turn/completed'):
                    if p.get('threadId') != raw: continue
                    if method=='turn/completed' and p.get('threadId')==raw and (p.get('turn') or {}).get('id')==codex_stream.turn_id and (p.get('turn') or {}).get('status')=='interrupted':
                        cancelled=True;terminal=True
                    else: snapshot,terminal=codex_stream.fold(method,p)
                    if snapshot is not None and snapshot.startswith(reply):
                        delta=snapshot[len(reply):]
            elif tool == 'claude':
                if frame.get('type')=='control_request':
                    _handle_claude_permission(cfg if identity else dict(cfg,approval_mode='deny'),pipe,frame)
                    continue
                if frame.get('type')=='control_response':
                    response=frame.get('response') or {}
                    if cancel_sent and response.get('request_id')=='bob-cancel-'+rid:
                        _stream_event(cfg,'source_event',{'source':'claude-stream-json','frame':frame})
                        if response.get('subtype')!='success':raise ValueError('HARNESS_CANCEL_UNCONFIRMED')
                        claude_cancel_ack=True
                        if claude_cancel_terminal:cancelled=True;terminal=True;break
                    continue
                returned=frame.get('session_id') or frame.get('conversation_id')
                if returned:
                    if returned!=raw: raise ValueError('HARNESS_SESSION_MISMATCH')
                    identity=True
                # A dedicated pipe is not proof of the resumed conversation.
                # Do not publish content or terminal evidence before identity.
                if not identity: raise ValueError('HARNESS_IDENTITY_UNCONFIRMED')
                if frame.get('type') in ('stream_event','assistant','user','result') or isinstance(frame.get('event'),dict):
                    _stream_event(cfg,'source_event',{'source':'claude-stream-json','frame':frame})
                event=frame.get('event') or {}
                if event.get('type')=='content_block_delta' and event.get('delta',{}).get('type')=='text_delta': delta=event['delta'].get('text','')
                if frame.get('type')=='assistant':
                    content=frame.get('message',{}).get('content',[])
                    snapshot=''.join(b.get('text','') for b in content if b.get('type')=='text')
                if frame.get('type')=='result':
                    if cancel_sent and frame.get('terminal_reason')=='aborted_streaming':
                        claude_cancel_terminal=True
                        if claude_cancel_ack:cancelled=True;terminal=True;break
                        claude_cancel_deadline=time.monotonic()+10
                        continue
                    if frame.get('is_error') or frame.get('subtype') not in (None,'success'): raise ValueError('HARNESS_TURN_FAILED')
                    snapshot=frame.get('result') or snapshot;terminal=True
            elif tool == 'grok':
                returned = frame.get('session_id') or frame.get('conversation_id')
                if returned:
                    if creating:
                        raw = validate_new_native_id(returned)
                        _stream_update(rid, native_session_id=raw)
                    elif returned != raw:
                        raise ValueError('HARNESS_SESSION_MISMATCH')
                    identity = True
                ftype = frame.get('type')
                if ftype in ('system', 'thinking', 'assistant', 'user', 'result'):
                    _stream_event(cfg, 'source_event', {'source': 'grok-stream-json', 'frame': frame})
                if ftype == 'assistant':
                    content = (frame.get('message') or {}).get('content') or []
                    txt = ''.join(b.get('text', '') for b in content if isinstance(b, dict) and b.get('type') == 'text')
                    if 'timestamp_ms' in frame:
                        if txt:
                            delta = txt
                    elif txt:
                        snapshot = txt
                elif ftype == 'result':
                    if frame.get('is_error') or frame.get('subtype') not in (None, 'success'):
                        raise ValueError('HARNESS_TURN_FAILED')
                    snapshot = frame.get('result') or snapshot
                    terminal = True
            else:
                if frame.get('id')=='identity':
                    state=frame.get('data') or {}
                    if frame.get('success') is False: raise ValueError('HARNESS_SESSION_MISMATCH')
                    if creating:
                        raw = validate_new_native_id(state.get('sessionId'))
                        session_file = state.get('sessionFile')
                        if not isinstance(session_file,str) or not Path(session_file).resolve().is_relative_to(Path(cfg['pi_session_dir']).resolve()):
                            raise ValueError('HARNESS_WORKSPACE_MISMATCH')
                        _stream_update(rid,native_session_id=raw)
                    elif state.get('sessionId') != raw:
                        raise ValueError('HARNESS_SESSION_MISMATCH')
                    identity=True
                    if _cancel_requested(rid):
                        _stream_update(rid,execution_status='cancelled',ended_at=_now(),cancel_confirmed_by='not_dispatched')
                        _stream_event(cfg,'cancelled');return
                    pipe.send({'id':'prompt','type':'prompt','message':text})
                if frame.get('id')=='prompt' and frame.get('success') is False: raise ValueError('HARNESS_SEND_REJECTED')
                event=frame.get('assistantMessageEvent') or {}
                if frame.get('type')=='message_update' and event.get('type')=='text_delta': delta=event.get('delta','')
                if frame.get('type')=='agent_settled': terminal=True
                if frame.get('type')=='message_end' and (frame.get('message') or {}).get('role')=='assistant':
                    msg=frame.get('message') or {}
                    if msg.get('stopReason')=='aborted': cancelled=True
                    if msg.get('stopReason')=='error': raise ValueError('HARNESS_TURN_FAILED')
                    if msg.get('stopReason')=='length': raise ValueError('HARNESS_OUTPUT_TRUNCATED')
                    snapshot=''.join(part.get('text','') for part in msg.get('content',[]) if part.get('type')=='text') or None
            if delta:
                reply+=delta
                if len(reply)>262144: raise ValueError('HARNESS_OUTPUT_LIMIT')
                pending_delta += delta
                if terminal or len(pending_delta) >= 256 or (time.monotonic() - last_delta_flush) >= 0.12:
                    _flush_pending_delta()
            elif snapshot!=reply and (snapshot or (tool=='codex' and snapshot is not None)):
                _flush_pending_delta()
                reply=snapshot[:262144]
                _stream_event(cfg,'message_snapshot',{'text':reply})
                _stream_update(rid,reply_text=reply)
            if terminal:
                _flush_pending_delta()
                break
        if not terminal: raise ValueError('HARNESS_TIMEOUT')
        if not identity: raise ValueError('HARNESS_IDENTITY_UNCONFIRMED')
        if not reply.strip() and not cancelled: raise ValueError('HARNESS_EMPTY_REPLY')
        state='cancelled' if cancelled else 'completed'
        _stream_event(cfg,state)
        _stream_update(rid,execution_status=state,ended_at=_now(),native_session_id=raw)
    except Exception as exc:
        code=str(exc) if isinstance(exc,ValueError) and str(exc).startswith('HARNESS_') else 'HARNESS_TRANSPORT_FAILED'
        if cancel_sent and code=='HARNESS_PROCESS_EXITED':
            _stream_event(cfg,'cancelled')
            _stream_update(rid,execution_status='cancelled',ended_at=_now(),native_session_id=raw,cancel_confirmed_by='process_exited_after_cancel')
        elif tool=='codex' and not identity and code=='HARNESS_TIMEOUT':
            _stream_event(cfg,'error',{'code':'HARNESS_NOT_ACCEPTED'})
            _stream_update(rid,execution_status='not_accepted',error_code=code,ended_at=_now())
        else:
            state='unknown' if code in ('HARNESS_TIMEOUT','HARNESS_PROCESS_EXITED','HARNESS_TRANSPORT_FAILED','HARNESS_IDENTITY_UNCONFIRMED','HARNESS_CANCEL_UNCONFIRMED') else 'error'
            _stream_event(cfg,state,{'code':code})
            _stream_update(rid,execution_status=state,error_code=code,ended_at=_now())
    finally:
        if pipe: pipe.close()
        if grok_prompt_file:
            try: os.unlink(grok_prompt_file)
            except OSError: pass


def _agy_tables(db):
    db.execute('CREATE TABLE IF NOT EXISTS agy_supervisors(session TEXT PRIMARY KEY,token TEXT NOT NULL,pid INTEGER NOT NULL,source TEXT NOT NULL)')
    db.execute('CREATE TABLE IF NOT EXISTS agy_queue(request TEXT PRIMARY KEY,cfg TEXT NOT NULL)')


def _agy_process_owned(pid, token, sid):
    try:
        if int(pid) <= 0 or not token: return False
        return _pid_has_cmdline_tokens(int(pid), ('agy_supervisor', token, sid))
    except (OSError, ValueError):
        return False


def _agy_start(cfg, source):
    sid, rid, text = cfg['session_id'], cfg['request_id'], cfg['text']
    digest = hashlib.sha256(text.encode('utf-8')).hexdigest()
    version = hashlib.sha256(source.encode('utf-8')).hexdigest()
    # Reconcile a lost supervisor before allowing a different request. Unknown
    # dispatches remain a session barrier; starting another worker is not recovery.
    _stream_records(sid)
    with closing(_stream_db()) as db, db:
        db.execute('BEGIN IMMEDIATE'); _agy_tables(db)
        old = db.execute('SELECT session,input_hash,body FROM requests WHERE id=?', (rid,)).fetchone()
        if old:
            if old[:2] != (sid, digest): raise ValueError('HARNESS_REQUEST_CONFLICT')
            state = json.loads(old[2]).get('execution_status', 'unknown')
            return {'status': state if state in ('unknown', 'not_accepted') else 'accepted',
                'execution_status': state, 'session_id': sid, 'request_id': rid}
        for row in db.execute('SELECT body FROM requests WHERE session=?', (sid,)):
            if json.loads(row[0]).get('execution_status') in ('accepted', 'running', 'unknown'):
                raise ValueError('HARNESS_SESSION_BUSY')
        supervisor = db.execute('SELECT token,pid,source FROM agy_supervisors WHERE session=?', (sid,)).fetchone()
        alive = supervisor and _agy_process_owned(supervisor[1], supervisor[0], sid)
        if alive and supervisor[2] != version:
            # Durable negative receipt: this request was never queued or sent.
            record = {'request_id': rid, 'session_id': sid, 'text': text,
                'execution_status': 'not_accepted', 'started_at': _now(), 'ended_at': _now(),
                'error_code': 'HARNESS_SUPERVISOR_VERSION_BUSY'}
            db.execute('INSERT INTO requests VALUES(?,?,?,?)', (rid,sid,digest,json.dumps(record,ensure_ascii=False)))
            return {'status': 'not_accepted', 'session_id': sid, 'request_id': rid,
                'reason': 'HARNESS_SUPERVISOR_VERSION_BUSY'}
        if alive:
            token, pid = supervisor[:2]
        else:
            token = uuid.uuid4().hex
            root = Path.home()/'.local/share/bob-native'
            sf = root/(version+'.py')
            if not sf.exists():
                sf.write_text(source, encoding='utf-8'); sf.chmod(0o600)
            command = {'mode': 'agy_supervisor', 'session_id': sid, 'supervisor_token': token}
            # Launch while holding the transaction. The worker waits for commit;
            # a failed launch rolls back both registry and queued request.
            proc = subprocess.Popen([sys.executable, str(sf), json.dumps(command)],
                start_new_session=True, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            pid = proc.pid
            db.execute('INSERT OR REPLACE INTO agy_supervisors VALUES(?,?,?,?)', (sid, token, pid, version))
        record = {'request_id': rid, 'session_id': sid, 'text': text, 'execution_status': 'accepted',
            'started_at': _now(), 'cancel_supported': True, 'pid': pid, 'supervisor_token': token}
        db.execute('INSERT INTO requests VALUES(?,?,?,?)', (rid, sid, digest, json.dumps(record, ensure_ascii=False)))
        db.execute('INSERT INTO agy_queue VALUES(?,?)', (rid, json.dumps(cfg, ensure_ascii=False)))
        _append_event(db, cfg, 'accepted', {'cancel_supported': True})
    return {'status': 'accepted', 'session_id': sid, 'request_id': rid}


def _agy_supervise(command):
    sid, token = command['session_id'], command['supervisor_token']
    session = None; active = None; last_work = time.monotonic(); cwd = None
    try:
        while True:
            with closing(_stream_db()) as db, db:
                db.execute('BEGIN IMMEDIATE'); _agy_tables(db)
                owner = db.execute('SELECT token FROM agy_supervisors WHERE session=?', (sid,)).fetchone()
                if not owner or owner[0] != token: return
                queued = db.execute('SELECT q.request,q.cfg,r.body FROM agy_queue q JOIN requests r ON r.id=q.request WHERE r.session=? ORDER BY q.rowid', (sid,)).fetchall()
                active = None
                for rid, raw_cfg, raw_body in queued:
                    body = json.loads(raw_body)
                    if body.get('execution_status') == 'accepted' and body.get('supervisor_token') == token:
                        active = json.loads(raw_cfg)
                        body.update(execution_status='running', pid=os.getpid())
                        db.execute('UPDATE requests SET body=? WHERE id=?', (json.dumps(body), rid))
                        break
                if active is None and time.monotonic()-last_work > 300:
                    # Close before relinquishing the registry, under the same
                    # transaction, so a new caller cannot lose its queued work.
                    if session: session.close(); session = None
                    db.execute('DELETE FROM agy_supervisors WHERE session=? AND token=?', (sid, token))
                    return
            if active is None:
                time.sleep(.25)
                continue
            if session and cwd != active['work_cwd']:
                raise ValueError('HARNESS_WORKSPACE_MISMATCH')
            if session is None:
                env = _augment_user_path()
                acp_tool = _acp_tool_from_sid(sid) or 'agy'
                exe, acp_cmd = _resolve_acp_command(acp_tool, env, active.get('model_override'))
                if not exe: raise ValueError('HARNESS_EXECUTABLE_MISSING')
                cwd = active['work_cwd']
                session = AgyAcpSession(exe, sid.split(':',1)[1], cwd, env, acp_cmd=acp_cmd)
            session.prompt(active)
            with closing(_stream_db()) as db, db:
                db.execute('DELETE FROM agy_queue WHERE request=?', (active['request_id'],))
            active = None; last_work = time.monotonic()
    except Exception as exc:
        if active:
            code = str(exc) if isinstance(exc, ValueError) and str(exc).startswith('HARNESS_') else 'HARNESS_TRANSPORT_FAILED'
            # Even protocol errors may follow side effects. Keep the barrier
            # unless the original prompt provided a terminal result.
            with closing(_stream_db()) as db, db:
                db.execute('BEGIN IMMEDIATE')
                row = db.execute('SELECT body FROM requests WHERE id=?', (active['request_id'],)).fetchone()
                body = json.loads(row[0]) if row else {}
                if body.get('execution_status') not in ('completed', 'cancelled', 'error'):
                    body.update(execution_status='unknown', error_code=code)
                    db.execute('UPDATE requests SET body=? WHERE id=?', (json.dumps(body), active['request_id']))
                    _append_event(db, active, 'unknown', {'code': code})
    finally:
        if session: session.close()
        with closing(_stream_db()) as db, db:
            _agy_tables(db)
            db.execute('DELETE FROM agy_supervisors WHERE session=? AND token=?', (sid, token))


def _native_start(cfg, source):
    if _is_acp_session(cfg['session_id']): return _agy_start(cfg, source)
    sid,rid,text=cfg['session_id'],cfg['request_id'],cfg['text']
    digest=hashlib.sha256(text.encode('utf-8')).hexdigest()
    # Reconcile the original worker before answering a repeated delivery.
    _stream_records(sid)
    with closing(_stream_db()) as db, db:
        db.execute('BEGIN IMMEDIATE')
        old=db.execute('SELECT session,input_hash,body FROM requests WHERE id=?',(rid,)).fetchone()
        if old:
            if old[:2]!=(sid,digest): raise ValueError('HARNESS_REQUEST_CONFLICT')
            existing=json.loads(old[2])
            if cfg.get('new_harness') and (existing.get('setup_harness') != cfg['new_harness']
                    or existing.get('setup_workspace') != cfg['work_cwd']):
                raise ValueError('HARNESS_REQUEST_CONFLICT')
            state=existing.get('execution_status','unknown')
            return {'status':state if state in ('unknown','not_accepted') else 'accepted',
                    'execution_status':state,'session_id':sid,'request_id':rid}
        for row in db.execute('SELECT body FROM requests WHERE session=?',(sid,)):
            if json.loads(row[0]).get('execution_status') in ('accepted','running','unknown'):
                raise ValueError('HARNESS_SESSION_BUSY')
        if isinstance(sid, str) and not sid.startswith('setup:'):
            for _, sr in _setup_records_for_native(db, sid):
                if sr.get('execution_status') in ('accepted','running','unknown'):
                    raise ValueError('HARNESS_SESSION_BUSY')
        record={'request_id':rid,'session_id':sid,'text':text,'execution_status':'accepted','started_at':_now(),'cancel_supported':sid.startswith(ALL_NATIVE_PREFIXES) or cfg.get('new_harness') in ('codex','claude','pi')}
        if cfg.get('model_override'):
            record['model_override']=cfg['model_override']
        if cfg.get('reasoning_effort'):
            record['reasoning_effort']=cfg['reasoning_effort']
        if cfg.get('new_harness'):
            record.update(setup_harness=cfg['new_harness'],setup_workspace=cfg['work_cwd'])
        if sid.startswith('claude-jsonl:'):
            args=_claude_tool_arguments(cfg)
            record['tool_authorization']={'version':1,'approval_mode':cfg.get('approval_mode','deny'),
                'tools':args[1].split(',') if args[1] else []}
        db.execute('INSERT INTO requests VALUES(?,?,?,?)',(rid,sid,digest,json.dumps(record,ensure_ascii=False)))
    root=Path.home()/'.local/share/bob-native'
    sf=root/(hashlib.sha256(source.encode()).hexdigest()+'.py')
    if not sf.exists(): sf.write_text(source,encoding='utf-8');sf.chmod(0o600)
    _stream_event(cfg,'accepted',{'cancel_supported':record['cancel_supported']})
    proc=subprocess.Popen([sys.executable,str(sf),json.dumps(dict(cfg,mode='native_worker'),ensure_ascii=False)],
        start_new_session=True,stdin=subprocess.DEVNULL,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
    _stream_update(rid,pid=proc.pid)
    return {'status':'accepted','session_id':sid,'request_id':rid}



def setup_native_session(cfg):
    rid, tool, cwd = (cfg.get(key) for key in ('requestId','harness','workspace'))
    if not isinstance(rid, str) or not re.fullmatch(r'setup-[0-9a-f-]{36}', rid):
        raise ValueError('HARNESS_REQUEST_CONFLICT')
    prefixes = {'claude':'claude-jsonl', 'grok':'grok', 'codex':'codex', 'agy':'agy', 'pi':'pi', 'copilot':'copilot',
                'kimi':'kimi', 'qoder':'qoder', 'zcode':'zcode', 'workbuddy':'workbuddy', 'goose':'goose'}
    if tool not in prefixes or not isinstance(cwd,str) or not Path(cwd).is_absolute():
        raise ValueError('HARNESS_WORKSPACE_MISSING')
    sid = 'setup:' + rid.removeprefix('setup-')
    text = cfg.get('text')
    start = cfg.get('action') == 'start'
    with closing(_stream_db()) as db:
        row = db.execute('SELECT session,input_hash,body FROM requests WHERE id=?',(rid,)).fetchone()
    if row is None:
        if not start:
            return {'request_id':rid,'status':'missing'}
        if not isinstance(text,str) or not text.strip() or len(text.encode('utf-8')) > 32000 or not Path(cwd).is_dir():
            raise ValueError('HARNESS_SETUP_INVALID')
        source = globals().get('__BOB_PROBE_SRC__') or Path(__file__).read_text(encoding='utf-8')
        raw_mode = str(cfg.get('approvalMode') or cfg.get('approval_mode') or 'full_auto').strip().lower()
        if raw_mode == 'read_only':
            approval_mode = 'deny'
        elif raw_mode in ('full_auto', 'workspace_auto', 'interactive', 'deny'):
            approval_mode = raw_mode
        else:
            approval_mode = 'full_auto'
        claude_tools = [t for t in (cfg.get('claudeTools') or []) if isinstance(t, str) and t.strip()]
        if tool == 'claude' and approval_mode not in ('deny', 'read_only') and not claude_tools:
            approval_mode = 'deny'
        worker = {'session_id':sid,'request_id':rid,'text':text,'work_cwd':cwd,'project_cwd':cwd,
                  'new_harness':tool,'policy_path':cfg.get('policyPath'),'approval_mode':approval_mode,'claude_tools':claude_tools,
                  'pi_session_dir':cfg.get('piDataDir') or ''}
        model_override = str(cfg.get('model') or cfg.get('model_override') or '').strip()
        if model_override:
            worker['model_override'] = model_override
        reasoning_effort = str(cfg.get('reasoningEffort') or cfg.get('reasoning_effort') or '').strip().lower()
        if reasoning_effort in ('low', 'medium', 'high', 'xhigh', 'max', 'ultra'):
            worker['reasoning_effort'] = reasoning_effort
        if tool == 'pi' and not worker['pi_session_dir']:
            raise ValueError('HARNESS_WORKSPACE_MISSING')
        # Scope is included in the persisted fingerprint before spawning.
        return _native_start(worker, source)
    if row[0] != sid:
        raise ValueError('HARNESS_REQUEST_CONFLICT')
    record = json.loads(row[2])
    if record.get('setup_harness') != tool or record.get('setup_workspace') != cwd:
        raise ValueError('HARNESS_REQUEST_CONFLICT')
    if start and (not isinstance(text,str) or row[1] != hashlib.sha256(text.encode('utf-8')).hexdigest()):
        raise ValueError('HARNESS_REQUEST_CONFLICT')
    records = _stream_records(sid)
    record = next((r for r in records if r.get('request_id') == rid), record)
    status = record.get('execution_status','unknown')
    response = {'request_id':rid,'status':status,'error':record.get('error_code'),
                'reply':str(record.get('reply_text') or '')[:16000]}
    raw_id = record.get('native_session_id')
    valid_raw = raw_id if isinstance(raw_id, str) and re.fullmatch(r'[a-zA-Z0-9-]{8,80}', raw_id) else None
    native_candidate = (prefixes[tool] + ':' + valid_raw) if valid_raw else None
    if status != 'completed':
        if status in ('accepted','running') and native_candidate:
            if tool == 'codex':
                stream_ready = bool(record.get('turn_start_requested'))
            elif tool == 'claude':
                stream_ready = bool(record.get('native_user_message_id'))
            else:
                stream_ready = True
            if stream_ready:
                response.update(session_id=native_candidate, stream_ready=True)
        return response
    raw = validate_new_native_id(record.get('native_session_id'))
    native = prefixes[tool] + ':' + raw
    if tool in GENERIC_ONLY_ACP_TOOLS:
        _record_acp_session(native, tool, cwd, str(record.get('text') or ''))
    page = read_session_page(cfg,native)
    messages = page.get('messages') or []
    if not any(m.get('role') == 'assistant' and m.get('text') for m in messages):
        return dict(response,status='persisting',session_id=native,stream_ready=True)
    if not page.get('workspace') or Path(page['workspace']).resolve() != Path(cwd).resolve():
        return dict(response,status='unknown',error='HARNESS_WORKSPACE_MISMATCH')
    return dict(response,status='ready',session_id=native,stream_ready=True)


def _resolve_codex_work_cwd(rollout_path, workspace_hint=None):
    default_home = str(Path.home())
    pcwd = wcwd = default_home
    for _, o in _iter_jsonl(rollout_path, 30):
        if o.get('type') == 'session_meta' and (o.get('payload') or {}).get('cwd'):
            pcwd = wcwd = o['payload']['cwd']
            break
    try:
        size = rollout_path.stat().st_size
        with open(rollout_path, 'rb') as fh:
            if size > 65536:
                fh.seek(size - 65536)
            tail_text = fh.read().decode('utf-8', errors='replace')
        for raw_line in reversed(tail_text.splitlines()):
            raw_line = raw_line.strip()
            if not raw_line:
                continue
            try:
                o = json.loads(raw_line)
            except Exception:
                continue
            if o.get('type') == 'turn_context':
                cw = (o.get('payload') or {}).get('cwd')
                if isinstance(cw, str) and cw.strip() and Path(cw.strip()).is_dir():
                    wcwd = cw.strip()
                    break
    except OSError:
        pass
    if (
        isinstance(workspace_hint, str)
        and workspace_hint.strip()
        and Path(workspace_hint.strip()).is_dir()
        and (not wcwd or wcwd == default_home)
    ):
        wcwd = workspace_hint.strip()
    return pcwd, wcwd


def prompt_session(cfg):
    policy_path = cfg.get("policyPath")
    model_override = str(cfg.get('model') or '').strip()
    effort_override = str(cfg.get('reasoningEffort') or '').strip().lower()
    sid, text, rid = (cfg.get('sessionId') or '').strip(), (cfg.get('text') or '').strip(), (cfg.get('requestId') or '').strip()
    if not sid or not text or not rid:
        raise ValueError('DSH_REQUEST_REQUIRED')
    if not re.fullmatch(r'[a-z-]+:[a-zA-Z0-9-]{8,80}', sid):
        raise ValueError('HARNESS_SESSION_INVALID')
    d = _load_r()
    if rid in d and d[rid].get('session_id') == sid and (d[rid].get('execution_status') == 'running' or d[rid].get('reply_text')):
        return {'status': 'accepted', 'session_id': sid, 'request_id': rid}
    pcwd = wcwd = str(Path.home())
    jpath = ''; row = None; idx = None
    if sid.startswith('agy:'):
        raw, adir = sid.split(':', 1)[1], cfg.get('agyDataDir') or ''
        idx = (Path(adir) / 'conversation_summaries.db') if adir else None
        found_uri = ''
        if idx and idx.is_file():
            try:
                with closing(sqlite3.connect(idx.as_uri() + '?mode=ro', uri=True, timeout=2)) as db:
                    row = db.execute('SELECT workspace_uris FROM conversation_summaries WHERE conversation_id=?', (raw,)).fetchone()
                    if row and row[0]:
                        uris = _j(row[0])
                        if isinstance(uris, list) and uris and isinstance(uris[0], str):
                            found_uri = _uri_to_path(uris[0])
            except Exception:
                pass
        if found_uri:
            wcwd = pcwd = found_uri
        elif isinstance(cfg.get('workspace'), str) and cfg['workspace'].strip() and Path(cfg['workspace'].strip()).is_dir():
            wcwd = pcwd = cfg['workspace'].strip()
    elif sid.startswith('copilot:'):
        raw, cpdir = sid.split(':', 1)[1], cfg.get('copilotDataDir') or str(Path.home() / '.copilot')
        sdir = (Path(cpdir) / 'session-state' / raw) if cpdir else None
        if sdir and sdir.is_dir():
            jpath = str(sdir / 'workspace.yaml') if (sdir / 'workspace.yaml').is_file() else str(sdir / 'events.jsonl')
            meta = _copilot_workspace_meta(sdir / 'workspace.yaml') if (sdir / 'workspace.yaml').is_file() else {}
            if meta.get('cwd') and Path(meta['cwd']).is_dir():
                wcwd = pcwd = meta['cwd']
        elif isinstance(cfg.get('workspace'), str) and cfg['workspace'].strip() and Path(cfg['workspace'].strip()).is_dir():
            wcwd = pcwd = cfg['workspace'].strip()
    elif _is_generic_acp_session(sid):
        meta = _lookup_acp_session_meta(sid)
        if meta and meta.get('workspace') and Path(meta['workspace']).is_dir():
            wcwd = pcwd = meta['workspace']
        elif isinstance(cfg.get('workspace'), str) and cfg['workspace'].strip() and Path(cfg['workspace'].strip()).is_dir():
            wcwd = pcwd = cfg['workspace'].strip()
    elif sid.startswith('grok:'):
        raw, gdir = sid.split(':', 1)[1], cfg.get('grokDataDir') or str(Path.home() / '.grok')
        m = list((Path(gdir) / 'sessions').glob(f'*/{raw}/chat_history.jsonl')) if gdir else []
        if m:
            jpath = str(m[0])
            gcwd = _grok_session_cwd(m[0])
            if gcwd and Path(gcwd).is_dir():
                wcwd = pcwd = gcwd
    elif sid.startswith('claude-jsonl:'):
        raw, cdir = sid.split(':', 1)[1], cfg.get('claudeDataDir') or ''
        m = list((Path(cdir) / 'projects').glob(f'*/{raw}.jsonl')) if cdir else []
        if m:
            jpath, slug = str(m[0]), m[0].parent.name
            for _, o in _iter_jsonl(m[0], 60):
                cw = o.get('cwd')
                if cw:
                    wcwd = cw
                    if cw.replace('/', '-') == slug:
                        pcwd = cw
    elif sid.startswith('pi:'):
        raw, pdir = sid.split(':', 1)[1], cfg.get('piDataDir') or ''
        m = [p for p in Path(pdir).glob('**/*.jsonl') if raw in p.name] if pdir else []
        if m:
            jpath = str(m[0])
            for _, o in _iter_jsonl(m[0], 30):
                if o.get('type') == 'session' and o.get('cwd'):
                    wcwd = pcwd = o['cwd']
                    break
    elif sid.startswith('codex:'):
        raw, xdir = sid.split(':', 1)[1], cfg.get('codexDataDir') or ''
        m = [p for p in (Path(xdir) / 'sessions').glob('**/*.jsonl') if raw in p.name] if xdir else []
        if m:
            jpath = str(m[0])
            pcwd, wcwd = _resolve_codex_work_cwd(m[0], cfg.get('workspace'))
    elif sid.startswith('cp:'):
        pts = sid.split(':', 2)
        if len(pts) == 3:
            _, _, tid = pts
            for dbp in cfg.get('controlPlaneDbs') or []:
                p = Path(dbp)
                if p.is_file():
                    try:
                        with closing(sqlite3.connect(p.as_uri() + '?mode=ro', uri=True, timeout=2)) as conn:
                            wr = conn.execute('SELECT w.path FROM executions e JOIN workspaces w ON w.id=e.workspace_id WHERE e.task_id=? LIMIT 1', (tid,)).fetchone()
                            if wr and wr[0]:
                                wcwd = pcwd = wr[0]
                                break
                    except Exception:
                        pass
    if sid.startswith('cp:'):
        raise ValueError('HARNESS_NATIVE_BINDING_REQUIRED')
    if not re.fullmatch(r'[a-z-]+:[a-zA-Z0-9-]{8,80}', sid):
        raise ValueError('HARNESS_SESSION_INVALID')
    if not jpath and not _is_acp_session(sid):
        raise ValueError('HARNESS_SESSION_NOT_FOUND')
    if sid.startswith('agy:') and not (idx and idx.is_file() and row):
        raise ValueError('HARNESS_SESSION_NOT_FOUND')
    if not Path(wcwd).is_dir():raise ValueError('HARNESS_WORKSPACE_MISSING')
    raw_mode = cfg.get('approvalMode')
    if raw_mode in ('interactive', 'workspace_auto', 'full_auto', 'read_only', 'deny'):
        approval_mode = raw_mode
    elif raw_mode in (None, ''):
        approval_mode = 'full_auto'
    else:
        approval_mode = 'deny'
    claude_tools=cfg.get('claudeTools',[]) if sid.startswith('claude-jsonl:') else []
    takeover=bool(cfg.get('takeover'))
    _claude_tool_arguments({'approval_mode':approval_mode,'claude_tools':claude_tools})
    if sid.startswith('claude-jsonl:'):
        raw=sid.split(':',1)[1]
        env=_augment_user_path()
        exe=shutil.which('claude',path=env['PATH'])
        if exe:
            try:
                holder=_release_claude_terminal_holder(exe,raw,env) if takeover else _inspect_claude_session_holder(exe,raw,env)
                if holder.get('busy'):
                    reason='HARNESS_CLAUDE_REMOTE_CONTROL' if holder.get('remote_control') else 'HARNESS_SESSION_BUSY'
                    return {'status':'not_accepted','execution_status':'not_accepted','session_id':sid,'request_id':rid,'reason':reason,'terminal_holder':holder}
            except ValueError as exc:
                if str(exc)=='HARNESS_CLAUDE_REMOTE_CONTROL':
                    holder=_safe_claude_holder(sid) or {'busy':True,'remote_control':True}
                    return {'status':'not_accepted','execution_status':'not_accepted','session_id':sid,'request_id':rid,'reason':'HARNESS_CLAUDE_REMOTE_CONTROL','terminal_holder':holder}
    elif sid.startswith('codex:'):
        raw=sid.split(':',1)[1]
        try:
            holder=_release_codex_terminal_holder(raw,jpath) if takeover else _inspect_codex_session_holder(raw,jpath)
            if holder.get('busy'):
                reason='HARNESS_REMOTE_CONTROL' if holder.get('remote_control') else 'HARNESS_SESSION_BUSY'
                return {'status':'not_accepted','execution_status':'not_accepted','session_id':sid,'request_id':rid,'reason':reason,'terminal_holder':holder}
        except ValueError as exc:
            if str(exc)=='HARNESS_REMOTE_CONTROL':
                holder=_safe_codex_holder(sid,jpath) or {'busy':True,'remote_control':True,'harness':'codex'}
                return {'status':'not_accepted','execution_status':'not_accepted','session_id':sid,'request_id':rid,'reason':'HARNESS_REMOTE_CONTROL','terminal_holder':holder}
            if str(exc)=='HARNESS_SESSION_BUSY':
                holder=_safe_codex_holder(sid,jpath) or {'busy':True,'remote_control':False,'harness':'codex'}
                return {'status':'not_accepted','execution_status':'not_accepted','session_id':sid,'request_id':rid,'reason':'HARNESS_SESSION_BUSY','terminal_holder':holder}
    elif sid.startswith('agy:'):
        raw=sid.split(':',1)[1];adir=cfg.get('agyDataDir') or ''
        try:
            holder=_release_agy_terminal_holder(raw,adir) if takeover else _inspect_agy_session_holder(raw,adir)
            if holder.get('busy'):
                reason='HARNESS_REMOTE_CONTROL' if holder.get('remote_control') else 'HARNESS_SESSION_BUSY'
                return {'status':'not_accepted','execution_status':'not_accepted','session_id':sid,'request_id':rid,'reason':reason,'terminal_holder':holder}
        except ValueError as exc:
            if str(exc)=='HARNESS_REMOTE_CONTROL':
                holder=_safe_agy_holder(sid,adir) or {'busy':True,'remote_control':True,'harness':'agy','mode':'agy_ide'}
                return {'status':'not_accepted','execution_status':'not_accepted','session_id':sid,'request_id':rid,'reason':'HARNESS_REMOTE_CONTROL','terminal_holder':holder}
            if str(exc)=='HARNESS_SESSION_BUSY':
                holder=_safe_agy_holder(sid,adir) or {'busy':True,'remote_control':False,'harness':'agy','mode':'agy_terminal'}
                return {'status':'not_accepted','execution_status':'not_accepted','session_id':sid,'request_id':rid,'reason':'HARNESS_SESSION_BUSY','terminal_holder':holder}
    elif sid.startswith('grok:'):
        raw=sid.split(':',1)[1];gdir=cfg.get('grokDataDir') or str(Path.home() / '.grok')
        try:
            holder=_release_grok_terminal_holder(raw,gdir,jpath) if takeover else _inspect_grok_session_holder(raw,gdir,jpath)
            if holder.get('busy'):
                return {'status':'not_accepted','execution_status':'not_accepted','session_id':sid,'request_id':rid,'reason':'HARNESS_SESSION_BUSY','terminal_holder':holder}
        except ValueError:
            holder=_safe_grok_holder(sid,gdir,jpath) or {'busy':True,'remote_control':False,'harness':'grok','mode':'grok_terminal'}
            return {'status':'not_accepted','execution_status':'not_accepted','session_id':sid,'request_id':rid,'reason':'HARNESS_SESSION_BUSY','terminal_holder':holder}
    elif ':' in sid and sid.split(':',1)[0] in ('pi','copilot','kimi','qoder','zcode','workbuddy','goose'):
        tool,raw=sid.split(':',1)
        try:
            holder=_release_generic_cli_holder(tool,raw,jpath) if takeover else _inspect_generic_cli_holder(tool,raw,jpath)
            if holder.get('busy'):
                return {'status':'not_accepted','execution_status':'not_accepted','session_id':sid,'request_id':rid,'reason':'HARNESS_SESSION_BUSY','terminal_holder':holder}
        except ValueError:
            holder=_safe_generic_cli_holder(sid,jpath) or {'busy':True,'remote_control':False,'harness':tool,'mode':'cli_terminal'}
            return {'status':'not_accepted','execution_status':'not_accepted','session_id':sid,'request_id':rid,'reason':'HARNESS_SESSION_BUSY','terminal_holder':holder}
    attachments = cfg.get('attachments') or []
    if isinstance(attachments, list) and attachments:
        att_dir = Path(wcwd) / '.bob_attachments'
        try:
            att_dir.mkdir(parents=True, exist_ok=True)
            for item in attachments[:8]:
                raw_name = (item.get('name') or '').strip()
                b64 = (item.get('base64') or '').strip()
                if not raw_name or not b64:
                    continue
                try:
                    raw_bytes = base64.b64decode(b64)
                except Exception:
                    continue
                if not raw_bytes or len(raw_bytes) > 10 * 1024 * 1024:
                    continue
                base_name = os.path.basename(raw_name.replace('\\', '/'))
                safe_name = ''.join(c if (c.isalnum() or c in '.-_') else '_' for c in base_name).strip('.') or 'attachment.bin'
                target_path = att_dir / safe_name
                try:
                    target_path.write_bytes(raw_bytes)
                    target_path.chmod(0o644)
                except Exception:
                    pass
                target_str = str(target_path).replace('\\', '/')
                prefix = f"[Attachment: {raw_name}"
                new_marker = f"[Attachment: {raw_name} -> {target_str}]"
                if prefix in text:
                    s_idx = text.find(prefix)
                    e_idx = text.find(']', s_idx)
                    if e_idx != -1:
                        text = text[:s_idx] + new_marker + text[e_idx + 1:]
                    else:
                        text = f"{text}\n\n{new_marker}"
                else:
                    text = f"{text}\n\n{new_marker}"
        except Exception:
            pass
    cfg = {'session_id':sid,'request_id':rid,'text':text,'project_cwd':pcwd,'work_cwd':wcwd,'jsonl_path':jpath,'policy_path':policy_path}
    cfg['approval_mode'] = approval_mode
    cfg['claude_tools'] = claude_tools
    if model_override:
        cfg['model_override'] = model_override
    if effort_override in ('low', 'medium', 'high', 'xhigh', 'max', 'ultra'):
        cfg['reasoning_effort'] = effort_override
    if takeover:
        cfg['takeover'] = True
    source = globals().get('__BOB_PROBE_SRC__') or Path(__file__).read_text(encoding='utf-8')
    return _native_start(cfg, source)

# Official external Codex observation. No terminal scraping and no new turn.
import socket
import struct
import base64
import stat


class CodexControlSocket:
    def __init__(self, path):
        st=os.stat(path)
        if st.st_uid!=os.getuid() or not stat.S_ISSOCK(st.st_mode): raise ValueError('HARNESS_CONTROL_NOT_OWNED')
        self.path=path
        self.s=socket.socket(socket.AF_UNIX);self.s.settimeout(5);self.s.connect(path)
        self.buf=b'';self.fragment=b''
        key=base64.b64encode(os.urandom(16)).decode()
        self.s.sendall(('GET / HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: '+key+'\r\nSec-WebSocket-Version: 13\r\n\r\n').encode())
        try:
            while b'\r\n\r\n' not in self.buf:
                part=self.s.recv(4096)
                if not part or len(self.buf)>16384: raise ValueError('HARNESS_CONTROL_HANDSHAKE')
                self.buf+=part
            header,self.buf=self.buf.split(b'\r\n\r\n',1)
            expected=base64.b64encode(hashlib.sha1((key+'258EAFA5-E914-47DA-95CA-C5AB0DC85B11').encode()).digest())
            if not header.startswith(b'HTTP/1.1 101 ') or expected not in header: raise ValueError('HARNESS_CONTROL_HANDSHAKE')
        except Exception:
            self.s.close();raise

    def _send(self, payload, opcode=1):
        mask=os.urandom(4);n=len(payload)
        prefix=bytes([0x80|opcode,0x80|n]) if n<126 else bytes([0x80|opcode,0xfe])+struct.pack('!H',n) if n<65536 else bytes([0x80|opcode,0xff])+struct.pack('!Q',n)
        self.s.sendall(prefix+mask+bytes(x^mask[i%4] for i,x in enumerate(payload)))

    def send(self, frame): self._send(json.dumps(frame).encode('utf-8'))

    def receive(self, timeout=.5):
        deadline=time.monotonic()+timeout
        while time.monotonic()<deadline:
            if len(self.buf)>=2:
                a,b=self.buf[:2];n=b&127;offset=2
                if b&128 or a&0x70: raise ValueError('HARNESS_CONTROL_FRAME')
                if n==126 and len(self.buf)>=4:n=struct.unpack('!H',self.buf[2:4])[0];offset=4
                elif n==127 and len(self.buf)>=10:n=struct.unpack('!Q',self.buf[2:10])[0];offset=10
                elif n>=126:n=None
                if n is not None:
                    if n>64*1024*1024: raise ValueError('HARNESS_OUTPUT_LIMIT')
                    if len(self.buf)>=offset+n:
                        payload,self.buf=self.buf[offset:offset+n],self.buf[offset+n:];op=a&15
                        if op==8: raise ValueError('HARNESS_PROCESS_EXITED')
                        if op==9:self._send(payload,10);continue
                        if op==10:continue
                        if op not in (0,1):raise ValueError('HARNESS_CONTROL_FRAME')
                        self.fragment+=payload
                        if len(self.fragment)>64*1024*1024:raise ValueError('HARNESS_OUTPUT_LIMIT')
                        if not a&128:continue
                        data,self.fragment=self.fragment,b''
                        return json.loads(data)
            self.s.settimeout(max(.01,deadline-time.monotonic()))
            try:part=self.s.recv(65536)
            except socket.timeout:return None
            if not part:raise ValueError('HARNESS_PROCESS_EXITED')
            self.buf+=part
        return None

    def close(self):self.s.close()


def _codex_socket_paths():
    if not hasattr(socket,'AF_UNIX') or not Path('/proc/net/unix').is_file():return []
    inodes=set()
    for proc in Path('/proc').iterdir():
        if not proc.name.isdigit():continue
        try:
            if proc.stat().st_uid!=os.getuid():continue
            argv=(proc/'cmdline').read_bytes().decode('utf-8').split('\0')
            if not argv or Path(argv[0]).name!='codex' or 'app-server' not in argv or '--listen' not in argv:continue
            if not argv[argv.index('--listen')+1].startswith('unix://'):continue
            for fd in (proc/'fd').iterdir():
                try:
                    target=os.readlink(fd)
                    if target.startswith('socket:['):inodes.add(target[8:-1])
                except OSError:pass
        except (OSError,ValueError,IndexError,UnicodeError):continue
    paths=[]
    for line in Path('/proc/net/unix').read_text(encoding='utf-8').splitlines()[1:]:
        parts=line.split()
        if len(parts)>7 and parts[6] in inodes and parts[7].startswith('/') and parts[7] not in paths:paths.append(parts[7])
    return paths[:8]


def _control_result(pipe, request_id, on_event=None):
    deadline=time.monotonic()+8
    while time.monotonic()<deadline:
        frame=pipe.receive(.5)
        # Server-initiated approvals use their own request IDs; an ID match
        # alone is not a response to our read request. Never approve implicitly.
        if frame and 'method' not in frame and frame.get('id')==request_id and ('result' in frame or 'error' in frame):
            if 'error' in frame:raise ValueError('HARNESS_CONTROL_REJECTED')
            return frame.get('result') or {}
        if frame and frame.get('method') and on_event is not None:
            on_event(frame)
    raise ValueError('HARNESS_CONTROL_TIMEOUT')


def _open_loaded_codex(raw, on_event=None):
    for path in _codex_socket_paths():
        pipe=None
        try:
            pipe=CodexControlSocket(path)
            response=lambda request_id: _control_result(pipe,request_id,on_event) if on_event is not None else _control_result(pipe,request_id)
            pipe.send({'id':1,'method':'initialize','params':{'clientInfo':{'name':'bob-external-observer','version':'1.0.1'},'capabilities':{'experimentalApi':True}}})
            response(1);pipe.send({'method':'initialized','params':{}})
            pipe.send({'id':2,'method':'thread/loaded/list','params':{'limit':100}})
            loaded=response(2)
            # Never resume a disk-only thread into a second runtime.
            if raw not in loaded.get('data',[]):pipe.close();continue
            # Attach without downloading the entire long-running thread again.
            # Older servers that cannot provide bounded reads fail honestly.
            pipe.send({'id':3,'method':'thread/resume','params':{'threadId':raw,'excludeTurns':True}})
            result=response(3);thread=result.get('thread') or {}
            if thread.get('id')!=raw:raise ValueError('HARNESS_IDENTITY_UNCONFIRMED')
            pipe.send({'id':4,'method':'thread/turns/list','params':{'threadId':raw,'limit':1,'sortDirection':'desc','itemsView':'full'}})
            latest=response(4)
            thread['turns']=list(reversed(latest.get('data') or []))
            return pipe,thread
        except Exception:
            if pipe:pipe.close()
    return None,None


def _observer_table(db):
    db.execute('CREATE TABLE IF NOT EXISTS observers(session TEXT PRIMARY KEY,pid INTEGER,touched INTEGER,status TEXT)')


def touch_external_observer(sid):
    if not sid.startswith('codex:'):return 'history_only'
    source=globals().get('__BOB_PROBE_SRC__') or Path(__file__).read_text(encoding='utf-8')
    with closing(_stream_db()) as db,db:
        _observer_table(db);db.execute('BEGIN IMMEDIATE')
        row=db.execute('SELECT pid,touched,status FROM observers WHERE session=?',(sid,)).fetchone()
        alive=False
        if row and row[0]:
            alive=_pid_has_cmdline_tokens(int(row[0]),(sid,hashlib.sha256(source.encode()).hexdigest()+'.py'))
        if alive:
            db.execute('UPDATE observers SET touched=? WHERE session=?',(_now(),sid));return row[2]
        if row and row[2]=='unavailable' and _now()-row[1]<30000:return 'unavailable'
        if db.execute("SELECT COUNT(*) FROM observers WHERE touched>? AND status IN ('live','connecting')",(_now()-60000,)).fetchone()[0]>=8:return 'capacity'
        root=Path.home()/'.local/share/bob-native';sf=root/(hashlib.sha256(source.encode()).hexdigest()+'.py')
        if not sf.exists():sf.write_text(source,encoding='utf-8');sf.chmod(0o600)
        p=subprocess.Popen([sys.executable,str(sf),json.dumps({'mode':'external_observer','sessionId':sid})],start_new_session=True,stdin=subprocess.DEVNULL,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
        db.execute('INSERT OR REPLACE INTO observers VALUES(?,?,?,?)',(sid,p.pid,_now(),'connecting'))
    return 'connecting'


def _older_external_turn_statuses(pipe,sid,raw,current,on_event=None):
    prefix='external-codex-'+raw+'-';current_ids={t.get('id') for t in current}
    with closing(_stream_db()) as db:
        saved=[json.loads(r[0]) for r in db.execute('SELECT body FROM event_snapshots WHERE session=?',(sid,))]
    wanted={r['request_id'][len(prefix):] for r in saved if r['request_id'].startswith(prefix) and (r.get('status') in ('accepted','running','unknown') or r.get('recovery_pending') is True)} - current_ids
    if not wanted:return current
    cursor=None;seen=set();found=[]
    for index in range(3):
        params={'threadId':raw,'limit':20,'sortDirection':'desc','itemsView':'summary'}
        if cursor:params['cursor']=cursor
        request_id=100+index
        try:
            pipe.send({'id':request_id,'method':'thread/turns/list','params':params})
            result=_control_result(pipe,request_id,on_event)
        except (ValueError,OSError):break
        data=result.get('data')
        if not isinstance(data,list) or len(data)>20:break
        matches={turn['id']:turn for turn in data if isinstance(turn,dict) and turn.get('id') in wanted}
        full={}
        if matches:
            # Fetch only pages containing an unresolved execution, never replay a
            # prompt. Full items restore missed tool/artifact observations.
            try:
                full_params=dict(params,itemsView='full')
                pipe.send({'id':200+index,'method':'thread/turns/list','params':full_params})
                detail=_control_result(pipe,200+index,on_event)
                detail_rows=detail.get('data')
                if isinstance(detail_rows,list) and len(detail_rows)<=20:
                    for turn in detail_rows:
                        if isinstance(turn,dict) and turn.get('id') in matches and isinstance(turn.get('items'),list):
                            full[turn['id']]=turn
            except (ValueError,OSError):pass
        for tid,turn in matches.items():
            found.append(full.get(tid) or {'id':tid,'status':turn.get('status'),'_status_only':True})
            wanted.remove(tid)
        if not wanted:break
        cursor=result.get('nextCursor')
        if not isinstance(cursor,str) or not cursor or len(cursor)>4096 or cursor in seen:break
        seen.add(cursor)
    # Latest full turn stays last. Summary-only recovery must not erase saved text.
    return list(reversed(found))+current


def _restore_external_checkpoints(sid, raw, turns):
    prefix='external-codex-'+raw+'-'
    known={t.get('id'):t for t in turns}
    latest=(turns[-1].get('id') if turns else None)
    with closing(_stream_db()) as db,db:
        db.execute('BEGIN IMMEDIATE');_journal_sync(db)
        saved=[json.loads(row[0]) for row in db.execute('SELECT body FROM event_snapshots WHERE session=?',(sid,))]
        for checkpoint in saved:
            rid=checkpoint['request_id']
            if not rid.startswith(prefix) or (checkpoint.get('status') not in ('accepted','running','unknown') and checkpoint.get('recovery_pending') is not True):continue
            tid=rid[len(prefix):];turn=known.get(tid);cfg={'session_id':sid,'request_id':rid}
            if tid==latest and turn and turn.get('status')=='inProgress':continue
            terminal={'completed':'completed','interrupted':'cancelled','failed':'error'}.get((turn or {}).get('status'))
            if terminal:
                if not turn.get('_status_only'):
                    text='\n\n'.join(i.get('text','') for i in turn.get('items') or [] if i.get('type')=='agentMessage')
                    _append_event(db,cfg,'message_snapshot',{'text':text})
                    activity=_activity_from_codex_turn(checkpoint.get('activity'),turn)
                    if activity is not None:_append_event(db,cfg,'activity_snapshot',{'activity':activity})
                pending=turn.get('_status_only') is True
                if checkpoint.get('recovery_pending') is not pending:_append_event(db,cfg,'recovery_state',{'pending':pending})
                if checkpoint.get('status')!=terminal:_append_event(db,cfg,terminal)
            elif checkpoint.get('status') not in ('unknown','completed','cancelled','error'):
                _append_event(db,cfg,'unknown',{'code':'HARNESS_EXTERNAL_TURN_UNCONFIRMED'})


def _project_agy_activity(previous, frame, decision=None):
    params = frame.get('params') or {}
    if frame.get('method') == 'session/request_permission':
        identity = frame.get('id')
        if isinstance(identity, bool) or not isinstance(identity, (str, int)) or len(str(identity)) > 128: return None
        activity = json.loads(json.dumps(previous or {'items': [], 'approvals': [], 'partial': False}))
        entries = activity.setdefault('approvals', [])
        key = json.dumps(identity)
        old = next((x for x in entries if x['id'] == key), None)
        if old and old['status'] == 'denied' and decision is None: return None
        tool_call = params.get('toolCall') if isinstance(params.get('toolCall'), dict) else {}
        item = {'id': key, 'item_id': str(tool_call.get('toolCallId') or '')[:128],
            'status': 'approved' if decision == 'approved' else ('denied' if decision == 'denied' else 'pending'), 'method': 'session/request_permission'}
        entries[:] = [x for x in entries if x['id'] != key]
        entries.append(item)
        if len(entries) > 32:
            del entries[:-32]
            activity['partial'] = True
        return activity
    update = params.get('update') or {}
    if frame.get('method') != 'session/update' or not isinstance(update, dict): return None
    if update.get('sessionUpdate') not in ('tool_call', 'tool_call_update'): return None
    identity = update.get('toolCallId')
    if not isinstance(identity, str) or not identity or len(identity) > 128: return None
    activity = json.loads(json.dumps(previous or {'items': [], 'approvals': [], 'partial': False}))
    entries = activity.setdefault('items', [])
    old = next((x for x in entries if x['id'] == identity), None)
    item = dict(old or {'id': identity, 'type': 'tool', 'label': identity, 'status': 'unconfirmed'})
    # ACP updates are patches: omitted title/status must retain prior evidence.
    if isinstance(update.get('title'), str): item['label'] = update['title'][:512]
    if isinstance(update.get('kind'), str): item['type'] = update['kind'][:64]
    state = {'pending': 'running', 'in_progress': 'running', 'completed': 'completed', 'failed': 'error'}.get(update.get('status'))
    if state and not (old and old['status'] in ('completed', 'error') and state == 'running'):
        item['status'] = state
    entries[:] = [x for x in entries if x['id'] != identity]
    entries.append(item)
    if len(entries) > 64:
        del entries[:-64]
        activity['partial'] = True
    return activity


def _capture_agy_event(cfg, frame, request_serial, decision=None):
    if (frame.get('params') or {}).get('sessionId') != cfg['session_id'].split(':', 1)[1]: return False
    payload = {'source': 'agy-acp', 'method': frame['method'], 'params': frame['params'], 'acp_request_id': request_serial}
    if 'id' in frame: payload['source_request_id'] = frame['id']
    with closing(_stream_db()) as db, db:
        db.execute('BEGIN IMMEDIATE')
        old = db.execute('SELECT body FROM event_snapshots WHERE request=? AND session=?', (cfg['request_id'], cfg['session_id'])).fetchone()
        state = json.loads(old[0]) if old else {}
        activity = _project_agy_activity(state.get('activity'), frame, decision)
        if decision is not None: payload['local_decision'] = decision
        _append_event(db, cfg, 'permission_decision' if decision is not None else 'source_event', payload)
        if activity is not None and state.get('status') not in ('completed', 'cancelled', 'error'):
            _append_event(db, cfg, 'activity_snapshot', {'activity': activity})
    return True


def _project_source_activity(previous, payload):
    activity=json.loads(json.dumps(previous or {'items':[],'approvals':[],'partial':False}))
    method=payload.get('method','');params=payload.get('params') or {}
    item=params.get('item') or {}
    if method in ('item/started','item/completed') and isinstance(item,dict):
        identity=item.get('id');kind=item.get('type')
        if not isinstance(identity,str) or not identity or kind in ('agentMessage','reasoning','userMessage'):return None
        if not isinstance(kind,str):return None
        state='running' if method=='item/started' else ('error' if item.get('status') in ('failed','declined') or item.get('exitCode') not in (None,0) else 'completed')
        label=str(item.get('command') or item.get('name') or kind)[:512]
        entries=activity.setdefault('items',[]);old=next((x for x in entries if x['id']==identity),None)
        if old and old['status'] in ('completed','error') and state=='running':return None
        entries[:]=[x for x in entries if x['id']!=identity]
        entries.append({'id':identity[:128],'type':kind[:64],'label':label,'status':state})
        if len(entries)>64:del entries[:-64];activity['partial']=True
    elif method.endswith('/requestApproval') and 'source_request_id' in payload:
        identity=payload['source_request_id']
        if not isinstance(identity,(str,int)) or isinstance(identity,bool):return None
        entries=activity.setdefault('approvals',[])
        entries[:]=[x for x in entries if x['id']!=str(identity)]
        entries.append({'id':str(identity)[:128],'item_id':str(params.get('itemId') or '')[:128],'status':'pending','method':method[:256],'request_key':json.dumps(identity),'observer_id':payload.get('observer_id')})
        if len(entries)>32:del entries[:-32];activity['partial']=True
    else:return None
    return activity


def _resolve_external_approval(sid, raw, frame, observer_id):
    params=frame.get('params') or {};identity=params.get('requestId')
    if not isinstance(identity,(str,int)) or isinstance(identity,bool):return False
    request_key=json.dumps(identity)
    with closing(_stream_db()) as db,db:
        db.execute('BEGIN IMMEDIATE')
        matches=[]
        for rid,body in db.execute('SELECT request,body FROM event_snapshots WHERE session=?',(sid,)):
            state=json.loads(body)
            for approval in state.get('activity',{}).get('approvals',[]):
                if approval.get('request_key')==request_key and approval.get('observer_id')==observer_id and approval.get('status') in ('pending','unconfirmed'):
                    matches.append((rid,state,approval))
        # Never attribute a reply to the newest turn by guesswork or across sockets.
        if len(matches)!=1:return False
        rid,state,approval=matches[0];approval['status']='cleared'
        request={'session_id':sid,'request_id':rid}
        _append_event(db,request,'source_event',{'method':'serverRequest/resolved','params':params,'source':'codex-app-server','observer_id':observer_id})
        _append_event(db,request,'activity_snapshot',{'activity':state['activity']})
    return True


def _capture_external_codex_event(sid, raw, frame, observer_id=None):
    return _capture_codex_event(sid,raw,frame,observer_id)


def _compact_source_event_value(val, depth=0):
    if depth > 8:
        return '[omitted nested]'
    if isinstance(val, str):
        if val.startswith('data:image/') and len(val) > 1024:
            header = val.split(',', 1)[0][:64]
            return f'{header},[omitted {len(val)} chars]'
        if len(val) > 16384:
            return val[:16384] + f'\n...[omitted {len(val) - 16384} chars]'
        return val
    if isinstance(val, list):
        if len(val) > 64:
            return [_compact_source_event_value(x, depth + 1) for x in val[:64]] + [f'[omitted {len(val) - 64} items]']
        return [_compact_source_event_value(x, depth + 1) for x in val]
    if isinstance(val, dict):
        return {k: _compact_source_event_value(v, depth + 1) for k, v in val.items()}
    return val


def _capture_codex_event(sid, raw, frame, observer_id=None, request_id=None, expected_turn=None):
    """Persist source events without replaying snapshot-overlapping text deltas."""
    params=frame.get('params') or {}
    if not isinstance(params,dict) or params.get('threadId')!=raw:return False
    if frame.get('method')=='serverRequest/resolved':return _resolve_external_approval(sid,raw,frame,observer_id)
    turn_id=params.get('turnId') or (params.get('turn') or {}).get('id')
    if not isinstance(turn_id,str) or not turn_id or len(turn_id)>128:return False
    if request_id is not None and (not expected_turn or turn_id!=expected_turn):return False
    method=frame.get('method')
    if not isinstance(method,str) or len(method)>256:return False
    # Source payloads are untrusted and bounded like the event journal itself.
    # For non-agentMessage tool frames (e.g. inline base64 vision images or huge
    # command outputs), compact oversized blobs in the observational copy so
    # multimodal tool calls do not abort healthy Codex turns.
    stored_params = params
    if len(json.dumps(frame,ensure_ascii=False).encode('utf-8'))>262144:
        item = params.get('item') if isinstance(params.get('item'), dict) else {}
        if item.get('type') == 'agentMessage':
            raise ValueError('HARNESS_OUTPUT_LIMIT')
        stored_params = _compact_source_event_value(params)
        if len(json.dumps({'method':method,'params':stored_params},ensure_ascii=False).encode('utf-8'))>262144:
            raise ValueError('HARNESS_OUTPUT_LIMIT')
    request={'session_id':sid,'request_id':request_id or 'external-codex-'+raw+'-'+turn_id}
    payload={'method':method,'params':stored_params,'source':'codex-app-server','observer_id':observer_id}
    if 'id' in frame:payload['source_request_id']=frame['id']
    with closing(_stream_db()) as db,db:
        db.execute('BEGIN IMMEDIATE')
        old=db.execute('SELECT body FROM event_snapshots WHERE request=? AND session=?',(request['request_id'],sid)).fetchone()
        state=json.loads(old[0]) if old else {}
        activity=_project_source_activity(state.get('activity'),payload)
        _append_event(db,request,'source_event',payload)
        if activity is not None and state.get('status') not in ('completed','cancelled','error'):
            _append_event(db,request,'activity_snapshot',{'activity':activity})
    return True


def _activity_from_codex_turn(previous, turn):
    """Recover source-confirmed activity while retaining unresolved approvals."""
    activity=previous;changed=False
    for item in turn.get('items') or []:
        if not isinstance(item,dict):continue
        status=item.get('status')
        if status in ('completed','failed','declined'):method='item/completed'
        elif status=='inProgress':method='item/started'
        elif status is None and turn.get('status')=='completed':method='item/completed'
        else:continue
        projected=_project_source_activity(activity,{'method':method,'params':{'item':item}})
        if projected is not None:activity=projected;changed=True
    return activity if changed else None


def _seed_codex_activity(sid, raw, turn):
    turn_id=turn.get('id')
    if not isinstance(turn_id,str) or not turn_id:return
    request={'session_id':sid,'request_id':'external-codex-'+raw+'-'+turn_id}
    with closing(_stream_db()) as db,db:
        db.execute('BEGIN IMMEDIATE')
        old=db.execute('SELECT body FROM event_snapshots WHERE request=? AND session=?',(request['request_id'],sid)).fetchone()
        state=json.loads(old[0]) if old else {}
        activity=_activity_from_codex_turn(state.get('activity'),turn)
        if activity is not None:_append_event(db,request,'activity_snapshot',{'activity':activity})


def observe_external_codex(cfg):
    sid=cfg['sessionId'];raw=sid.split(':',1)[1];pipe=None;fold=None;turn_id=None;last_text=None
    observer_id=os.urandom(16).hex()
    def status(value):
        with closing(_stream_db()) as db,db:
            _observer_table(db);db.execute('UPDATE observers SET status=? WHERE session=? AND pid=?',(value,sid,os.getpid()))
    def emit(kind,payload=None):
        if turn_id:_stream_event({'session_id':sid,'request_id':'external-codex-'+raw+'-'+turn_id},kind,payload)
    def safe_capture(frame):
        try:_capture_external_codex_event(sid,raw,frame,observer_id)
        except ValueError as exc:
            if str(exc)!='HARNESS_OUTPUT_LIMIT':raise
            fp=frame.get('params') if isinstance(frame.get('params'),dict) else {}
            it=fp.get('item') if isinstance(fp.get('item'),dict) else None
            if it is not None:
                slim={'method':frame.get('method'),'params':{'threadId':fp.get('threadId'),'turnId':fp.get('turnId') or (fp.get('turn') or {}).get('id'),'item':{'id':it.get('id'),'type':it.get('type'),'status':it.get('status'),'exitCode':it.get('exitCode'),'command':str(it.get('command') or '')[:512],'name':str(it.get('name') or '')[:512]}}}
                if 'id' in frame:slim['id']=frame['id']
                try:_capture_external_codex_event(sid,raw,slim,observer_id)
                except ValueError:pass
    try:
        pipe,thread=_open_loaded_codex(raw,safe_capture)
        if not pipe:
            _restore_external_checkpoints(sid,raw,[])
            status('unavailable');return
        recovery_turns=_older_external_turn_statuses(pipe,sid,raw,thread.get('turns') or [],safe_capture)
        _restore_external_checkpoints(sid,raw,recovery_turns)
        status('live')
        for turn in (thread.get('turns') or [])[-1:]:
            turn_id=turn.get('id');fold=CodexTurnStream(raw);fold.bind({'turn':turn})
            for item in turn.get('items') or []:
                if item.get('type')=='agentMessage':
                    fold.items[item['id']]=item.get('text','')
                    if turn.get('status')!='inProgress':fold.completed_items.add(item['id'])
            last_text='\n\n'.join(fold.items.values())
            if len(last_text)>262144:raise ValueError('HARNESS_OUTPUT_LIMIT')
            emit('message_snapshot',{'text':last_text})
            _seed_codex_activity(sid,raw,turn)
            emit('running' if turn.get('status')=='inProgress' else {'completed':'completed','interrupted':'cancelled','failed':'error'}.get(turn.get('status'),'unknown'))
        while True:
            with closing(_stream_db()) as db:
                row=db.execute('SELECT touched FROM observers WHERE session=? AND pid=?',(sid,os.getpid())).fetchone()
            if not row:break
            if _now()-row[0]>60000:
                emit('unknown',{'code':'HARNESS_EXTERNAL_OBSERVER_IDLE'});break
            f=pipe.receive(.5)
            if not f:continue
            method=f.get('method');p=f.get('params') or {}
            safe_capture(f)
            if 'id' in f and method:
                # An observer has no authority to decide approvals or tool calls.
                continue
            if p.get('threadId')!=raw:continue
            if method=='turn/started':
                turn=p.get('turn') or {};turn_id=turn.get('id');fold=CodexTurnStream(raw);fold.bind({'turn':turn});last_text='';emit('running')
            elif fold and method=='turn/completed' and (p.get('turn') or {}).get('id')==turn_id and (p.get('turn') or {}).get('status')!='completed':
                emit('cancelled' if p['turn'].get('status')=='interrupted' else 'error')
            elif fold:
                text,terminal=fold.fold(method,p)
                if text is not None and text!=last_text:
                    if last_text is not None and text.startswith(last_text):emit('text_delta',{'text':text[len(last_text):]})
                    else:emit('message_snapshot',{'text':text})
                    last_text=text
                if terminal:emit('completed')
    except Exception:
        emit('unknown',{'code':'HARNESS_EXTERNAL_STREAM_LOST'});status('reconnecting')
    finally:
        if pipe:pipe.close()


def prune_cold_sessions(cfg):
    import gzip
    codex_dir = Path(cfg.get('codexDataDir') or str(Path.home() / '.codex'))
    claude_dir = Path(cfg.get('claudeDataDir') or str(Path.home() / '.claude'))
    scratch_max_age_days = float(cfg.get('scratchMaxAgeDays', 7))
    cold_age_days = float(cfg.get('coldAgeDays', 30))
    cold_min_bytes = int(cfg.get('coldMinBytes', 20 * 1024 * 1024))
    stale_age_days = float(cfg.get('staleAgeDays', 90))
    stale_min_bytes = int(cfg.get('staleMinBytes', 5 * 1024 * 1024))
    dry_run = bool(cfg.get('dryRun', False))
    now_s = time.time()
    archived_count = 0
    deleted_scratch_count = 0
    skipped_active = 0
    freed_bytes = 0
    archived_files = []

    def _is_busy_holder(h_obj):
        return bool(isinstance(h_obj, dict) and (h_obj.get('busy') or h_obj.get('held') or h_obj.get('running')))

    def _atomic_gzip_and_remove(src_path, dst_gz):
        nonlocal freed_bytes
        dst_gz.parent.mkdir(parents=True, exist_ok=True)
        tmp_gz = dst_gz.with_suffix(dst_gz.suffix + '.tmp')
        try:
            with open(src_path, 'rb') as fin, gzip.open(tmp_gz, 'wb', compresslevel=6) as fout:
                while True:
                    chunk = fin.read(1024 * 1024)
                    if not chunk:
                        break
                    fout.write(chunk)
            with gzip.open(tmp_gz, 'rb') as chk:
                if not chk.read(1):
                    raise ValueError('empty gzip output')
            gz_size = tmp_gz.stat().st_size
            os.replace(tmp_gz, dst_gz)
            orig_size = src_path.stat().st_size
            src_path.unlink()
            freed_bytes += max(0, orig_size - gz_size)
            return orig_size, gz_size
        except Exception:
            try:
                if tmp_gz.exists():
                    tmp_gz.unlink()
            except OSError:
                pass
            raise

    codex_sessions = codex_dir / 'sessions'
    codex_archive = codex_dir / 'sessions_archive'
    if codex_sessions.is_dir():
        for jf in sorted(codex_sessions.rglob('*.jsonl')):
            try:
                st = jf.stat()
            except OSError:
                continue
            age_days = (now_s - st.st_mtime) / 86400.0
            size = st.st_size
            sid = None
            cwd = ''
            try:
                with jf.open('r', encoding='utf-8', errors='replace') as fh:
                    for i, ln in enumerate(fh):
                        if i > 12:
                            break
                        if '"session_meta"' not in ln:
                            continue
                        obj = _j(ln)
                        if obj.get('type') == 'session_meta':
                            p = obj.get('payload') or {}
                            sid = p.get('id') or p.get('session_id')
                            cwd = str(p.get('cwd') or '')
                            break
            except OSError:
                continue
            if not sid:
                m = re.search(r'([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})', jf.name)
                sid = m.group(1) if m else jf.stem
            full_sid = f'codex:{sid}'
            if _is_automated_scratch_cwd(cwd) and age_days >= scratch_max_age_days:
                if _is_busy_holder(_safe_codex_holder(full_sid, str(jf))) or _is_busy_holder(_inspect_bob_holder(full_sid)):
                    skipped_active += 1
                    continue
                if not dry_run:
                    try:
                        jf.unlink()
                    except OSError:
                        continue
                deleted_scratch_count += 1
                freed_bytes += size
                if len(archived_files) < 50:
                    archived_files.append({'kind': 'scratch_deleted', 'path': str(jf), 'bytes': size, 'age_days': round(age_days, 1)})
                continue
            should_archive = (age_days >= cold_age_days and size >= cold_min_bytes) or (age_days >= stale_age_days and size >= stale_min_bytes)
            if not should_archive:
                continue
            if _is_busy_holder(_safe_codex_holder(full_sid, str(jf))) or _is_busy_holder(_inspect_bob_holder(full_sid)):
                skipped_active += 1
                continue
            rel = jf.relative_to(codex_sessions)
            dst_gz = codex_archive / (str(rel) + '.gz')
            if dry_run:
                archived_count += 1
                if len(archived_files) < 50:
                    archived_files.append({'kind': 'codex_archive', 'path': str(jf), 'dst': str(dst_gz), 'bytes': size, 'age_days': round(age_days, 1)})
            else:
                try:
                    orig_sz, gz_sz = _atomic_gzip_and_remove(jf, dst_gz)
                    archived_count += 1
                    if len(archived_files) < 50:
                        archived_files.append({'kind': 'codex_archive', 'path': str(jf), 'dst': str(dst_gz), 'bytes': orig_sz, 'gz_bytes': gz_sz, 'age_days': round(age_days, 1)})
                except Exception:
                    continue

    claude_projects = claude_dir / 'projects'
    claude_archive = claude_dir / 'projects_archive'
    if claude_projects.is_dir():
        for jf in sorted(claude_projects.rglob('*.jsonl')):
            try:
                st = jf.stat()
            except OSError:
                continue
            age_days = (now_s - st.st_mtime) / 86400.0
            size = st.st_size
            should_archive = (age_days >= cold_age_days and size >= cold_min_bytes) or (age_days >= stale_age_days and size >= stale_min_bytes)
            if not should_archive:
                continue
            full_sid = f'claude-jsonl:{jf.stem}'
            if _is_busy_holder(_safe_claude_holder(full_sid)) or _is_busy_holder(_inspect_bob_holder(full_sid)):
                skipped_active += 1
                continue
            rel = jf.relative_to(claude_projects)
            dst_gz = claude_archive / (str(rel) + '.gz')
            if dry_run:
                archived_count += 1
                if len(archived_files) < 50:
                    archived_files.append({'kind': 'claude_archive', 'path': str(jf), 'dst': str(dst_gz), 'bytes': size, 'age_days': round(age_days, 1)})
            else:
                try:
                    orig_sz, gz_sz = _atomic_gzip_and_remove(jf, dst_gz)
                    archived_count += 1
                    if len(archived_files) < 50:
                        archived_files.append({'kind': 'claude_archive', 'path': str(jf), 'dst': str(dst_gz), 'bytes': orig_sz, 'gz_bytes': gz_sz, 'age_days': round(age_days, 1)})
                except Exception:
                    continue

    return {
        'dry_run': dry_run,
        'archived_count': archived_count,
        'deleted_scratch_count': deleted_scratch_count,
        'skipped_active': skipped_active,
        'freed_bytes': freed_bytes,
        'archived_files': archived_files,
    }


if __name__ == '__main__':
    try:
        a1 = sys.argv[1] if len(sys.argv) > 1 else ''
        if a1.startswith('{'):
            cfg = json.loads(a1)
            m = cfg.get('mode', 'list')
            if m == 'page':
                print(json.dumps(read_session_page(cfg, cfg.get('sessionId', '')), ensure_ascii=False))
            elif m == 'prune_cold_sessions':
                print(json.dumps(prune_cold_sessions(cfg), ensure_ascii=False))
            elif m == 'policy_cancel':
                print(json.dumps(cancel_policy_executions(cfg.get('tool'))))
            elif m == 'setup':
                try: print(json.dumps(setup_native_session(cfg),ensure_ascii=False))
                except ValueError as exc:
                    code=str(exc)
                    print(json.dumps({'error':code if re.fullmatch(r'HARNESS_[A-Z_]+',code) else 'HARNESS_SETUP_UNCONFIRMED'}))
            elif m == 'prompt':
                print(json.dumps(prompt_session(cfg), ensure_ascii=False))
            elif m == 'preview':
                try:print(json.dumps(preview_native_file(cfg), ensure_ascii=False))
                except (ValueError,OSError) as exc:
                    code=str(exc) if isinstance(exc,ValueError) and re.fullmatch(r'DSH_[A-Z_]+',str(exc)) else 'DSH_PREVIEW_UNAVAILABLE'
                    print(json.dumps({'error':code}))
            elif m == 'preview_resolve':
                try:print(json.dumps(resolve_native_file_for_stream(cfg), ensure_ascii=False))
                except (ValueError,OSError) as exc:
                    code=str(exc) if isinstance(exc,ValueError) and re.fullmatch(r'DSH_[A-Z_]+',str(exc)) else 'DSH_PREVIEW_UNAVAILABLE'
                    print(json.dumps({'error':code}))
            elif m == 'receipt':
                print(json.dumps(inspect_receipt(cfg), ensure_ascii=False))
            elif m == 'agy_supervisor':
                _agy_supervise(cfg)
            elif m == 'native_worker':
                _native_worker(cfg)
            elif m == 'external_observer':
                observe_external_codex(cfg)
            elif m == 'cancel':
                print(json.dumps(request_native_cancel(cfg), ensure_ascii=False))
            elif m == 'permission':
                try: print(json.dumps(submit_native_permission(cfg), ensure_ascii=False))
                except ValueError as exc: print(json.dumps({'error': str(exc)}))
            elif m == 'terminal_action':
                try: print(json.dumps(execute_terminal_action(cfg), ensure_ascii=False))
                except (ValueError, subprocess.SubprocessError) as exc:
                    code = str(exc) if isinstance(exc, ValueError) and re.fullmatch(r'(?:HARNESS|DSH)_[A-Z_]+', str(exc)) else 'HARNESS_TERMINAL_ACTION_FAILED'
                    print(json.dumps({'error': code}))
            elif m == 'events':
                print(json.dumps(read_native_events(cfg), ensure_ascii=False))
            else:
                print(json.dumps(discover_multi(cfg), ensure_ascii=False))
        else:
            print(json.dumps(discover(a1, int(sys.argv[2]) if len(sys.argv[2:]) else 100), ensure_ascii=False))
    except (ValueError, OSError, sqlite3.Error, IndexError):
        print(json.dumps({'error': 'AGY_INDEX_READ_FAILED'}))
        sys.exit(1)
