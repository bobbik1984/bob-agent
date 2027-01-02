import importlib.util
import json
import os
import sqlite3
import tempfile
import time
from pathlib import Path

PROBE_PATH = Path(__file__).resolve().parent.parent / "src" / "agy_index_probe.py"
spec = importlib.util.spec_from_file_location("agy_index_probe", str(PROBE_PATH))
probe = importlib.util.module_from_spec(spec)
spec.loader.exec_module(probe)


def _touch_old(path: Path, age_secs: float = 10.0) -> None:
    ts = time.time() - age_secs
    os.utime(path, (ts, ts))


def run_tests():
    with tempfile.TemporaryDirectory() as td:
        root = Path(td)

        # 1. AGY presence/*.lock detection + SQLite has_waiting_steps + cli-*.log confirmation parsing
        cid = "11111111-2222-3333-4444-555555555555"
        cli_dir = root / ".gemini" / "antigravity-cli"
        (cli_dir / "presence").mkdir(parents=True)
        (cli_dir / "log").mkdir(parents=True)
        lock_file = cli_dir / "presence" / f"{cid}.lock"
        lock_file.write_text("", encoding="utf-8")

        db_path = cli_dir / "conversation_summaries.db"
        con = sqlite3.connect(db_path)
        con.execute(
            "CREATE TABLE conversation_summaries (conversation_id TEXT PRIMARY KEY, status TEXT, has_waiting_steps INTEGER, step_count INTEGER)"
        )
        con.execute(
            "INSERT INTO conversation_summaries VALUES (?, ?, ?, ?)",
            (cid, "CASCADE_RUN_STATUS_RUNNING", 1, 45),
        )
        con.commit()
        con.close()

        log_path = cli_dir / "log" / "cli-20270102_100206.log"
        log_path.write_text(
            "\n".join(
                [
                    'I0102 10:06:27.447 876 tool_confirmation_manager.go:301] Surfacing tool confirmation: "Bash" at step 38',
                    f"I0102 10:08:08.586 181 input_loop.go:1659] Responding to tool confirmation: convID={cid}, stepIdx=38, approved=true",
                    'I0102 10:08:34.033 876 tool_confirmation_manager.go:301] Surfacing tool confirmation: "Bash" at step 44',
                ]
            ),
            encoding="utf-8",
        )

        # _classify_agy_process must match presence/<cid>.lock even when adir points to desktop antigravity dir
        hit = probe._classify_agy_process(
            42424,
            ["agy"],
            [str(lock_file), str(log_path)],
            cid,
            str(root / ".gemini" / "antigravity"),
        )
        assert hit is not None and hit["busy"] is True and hit["mode"] == "agy_terminal"

        # _inspect_agy_waiting_state combines DB has_waiting_steps=1 + unanswered step 44 Bash log
        waiting = probe._inspect_agy_waiting_state(cid, [str(lock_file), str(log_path)], str(cli_dir))
        assert waiting["waiting_approval"] is True
        assert waiting["waiting_tool"] == "Bash"
        assert waiting["waiting_step"] == 44

        # Once step 44 is answered in log, _parse_agy_log_waiting clears pending
        log_path.write_text(
            log_path.read_text(encoding="utf-8")
            + f"\nI0102 10:15:00.001 181 input_loop.go:1659] Responding to tool confirmation: convID={cid}, stepIdx=44, approved=true\n",
            encoding="utf-8",
        )
        assert probe._parse_agy_log_waiting(str(log_path), cid) == {}

        # 2. Codex JSONL unanswered tool call vs completed tool call
        codex_jl = root / "rollout-test.jsonl"
        codex_jl.write_text(
            "\n".join(
                [
                    json.dumps(
                        {
                            "type": "response_item",
                            "payload": {
                                "type": "function_call",
                                "call_id": "call_1",
                                "name": "exec_command",
                                "arguments": json.dumps({"cmd": "git push origin main"}),
                            },
                        }
                    )
                ]
            )
            + "\n",
            encoding="utf-8",
        )
        _touch_old(codex_jl, 10.0)
        c_wait = probe._detect_jsonl_pending_tool(str(codex_jl), "codex", min_idle_secs=4.0)
        assert c_wait["waiting_approval"] is True
        assert c_wait["waiting_tool"] == "exec_command"
        assert "git push origin main" in c_wait["waiting_detail"]

        # After output arrives, waiting clears
        with open(codex_jl, "a", encoding="utf-8") as fh:
            fh.write(
                json.dumps(
                    {
                        "type": "response_item",
                        "payload": {"type": "function_call_output", "call_id": "call_1", "output": "ok"},
                    }
                )
                + "\n"
            )
        _touch_old(codex_jl, 10.0)
        assert probe._detect_jsonl_pending_tool(str(codex_jl), "codex", min_idle_secs=4.0) == {}

        # 3. Claude JSONL unanswered tool_use vs tool_result
        claude_jl = root / "claude-sess.jsonl"
        claude_jl.write_text(
            json.dumps(
                {
                    "type": "assistant",
                    "message": {
                        "content": [
                            {
                                "type": "tool_use",
                                "id": "tu_1",
                                "name": "Bash",
                                "input": {"command": "pytest -q"},
                            }
                        ]
                    },
                }
            )
            + "\n",
            encoding="utf-8",
        )
        _touch_old(claude_jl, 10.0)
        cl_wait = probe._detect_jsonl_pending_tool(str(claude_jl), "claude", min_idle_secs=4.0)
        assert cl_wait["waiting_approval"] is True
        assert cl_wait["waiting_tool"] == "Bash"
        assert cl_wait["waiting_detail"] == "pytest -q"

        # 4. Grok CLI JSONL unanswered tool_call vs tool_result
        grok_jl = root / "chat_history.jsonl"
        grok_jl.write_text(
            json.dumps(
                {
                    "type": "assistant",
                    "tool_calls": [
                        {
                            "id": "gk_1",
                            "function": {
                                "name": "run_shell",
                                "arguments": json.dumps({"command": "npm test"}),
                            },
                        }
                    ],
                }
            )
            + "\n",
            encoding="utf-8",
        )
        _touch_old(grok_jl, 10.0)
        gk_wait = probe._detect_jsonl_pending_tool(str(grok_jl), "grok", min_idle_secs=4.0)
        assert gk_wait["waiting_approval"] is True
        assert gk_wait["waiting_tool"] == "run_shell"
        assert gk_wait["waiting_detail"] == "npm test"

        # Freshly updated file (< min_idle_secs) must NOT trigger false positive
        _touch_old(grok_jl, 0.5)
        assert probe._detect_jsonl_pending_tool(str(grok_jl), "grok", min_idle_secs=4.0) == {}

        # 5. Grok & Generic CLI process holder detection via mocked process table
        orig_iter = probe._iter_same_uid_procs
        orig_fds = probe._proc_fd_targets
        orig_owned = probe._is_bob_owned_proc
        try:
            probe._is_bob_owned_proc = lambda pid: False
            probe._iter_same_uid_procs = lambda: [
                (22001, ["grok", "--resume", "grok-sess-99"]),
                (22002, ["pi", "--session", "/tmp/pi-sess-77.jsonl"]),
            ]
            probe._proc_fd_targets = lambda pid: []
            _touch_old(grok_jl, 10.0)
            gh = probe._inspect_grok_session_holder("grok-sess-99", "", str(grok_jl))
            assert gh["busy"] is True and gh["pid"] == 22001 and gh["mode"] == "grok_terminal"
            assert gh["waiting_approval"] is True and gh["waiting_tool"] == "run_shell"

            ph = probe._inspect_generic_cli_holder("pi", "pi-sess-77", "")
            assert ph["busy"] is True and ph["pid"] == 22002 and ph["mode"] == "cli_terminal"
        finally:
            probe._iter_same_uid_procs = orig_iter
            probe._proc_fd_targets = orig_fds
            probe._is_bob_owned_proc = orig_owned

        # 6. Headless Linux AGY env preparation + ACP auth error classification
        token_file = cli_dir / "antigravity-oauth-token-unified"
        token_file.write_text("dummy", encoding="utf-8")
        linux_env = probe._prepare_agy_env({"PATH": "/usr/bin", "OPENROUTER_API_KEY": "sk-x"}, home_dir=root, platform="linux")
        assert linux_env.get("AGY_CLI_FORCE_FILE_TOKEN_STORAGE") == "1"
        assert "OPENROUTER_API_KEY" not in linux_env
        win_env = probe._prepare_agy_env({"PATH": "C:\\bin"}, home_dir=root, platform="win32")
        assert "AGY_CLI_FORCE_FILE_TOKEN_STORAGE" not in win_env
        assert probe._classify_acp_rpc_error({"code": -32000, "message": "Authentication required"}) == "HARNESS_AUTH_REQUIRED"
        assert probe._classify_acp_rpc_error({"code": -32603, "message": "other error"}) == "HARNESS_RESUME_REJECTED"

        # 7. _collect_live_session_states surfaces running / waiting / recent error per session
        receipts_db = root / "receipts.sqlite"
        rcon = sqlite3.connect(receipts_db)
        rcon.execute("CREATE TABLE requests (id TEXT PRIMARY KEY, session TEXT NOT NULL, input_hash TEXT NOT NULL, body TEXT NOT NULL)")
        rcon.execute("CREATE TABLE native_permissions (id TEXT PRIMARY KEY, request TEXT NOT NULL, session TEXT NOT NULL, body TEXT NOT NULL)")
        now_ms = int(time.time() * 1000)
        rcon.execute(
            "INSERT INTO requests VALUES (?, ?, ?, ?)",
            ("r-run", "agy:run-1", "h1", json.dumps({"execution_status": "running", "pid": os.getpid(), "started_at": now_ms})),
        )
        rcon.execute(
            "INSERT INTO requests VALUES (?, ?, ?, ?)",
            ("r-wait", "codex:wait-1", "h2", json.dumps({"execution_status": "running", "pid": os.getpid(), "started_at": now_ms})),
        )
        rcon.execute(
            "INSERT INTO native_permissions VALUES (?, ?, ?, ?)",
            ("p-1", "r-wait", "codex:wait-1", json.dumps({"status": "pending", "title": "Bash", "expires_at": now_ms + 600000})),
        )
        rcon.execute(
            "INSERT INTO requests VALUES (?, ?, ?, ?)",
            ("r-err", "agy:err-1", "h3", json.dumps({"execution_status": "error", "error_code": "HARNESS_AUTH_REQUIRED", "ended_at": now_ms - 5000})),
        )
        rcon.commit()
        rcon.close()
        orig_ro = probe._readonly_receipts_conn
        try:
            probe._readonly_receipts_conn = lambda: sqlite3.connect(receipts_db.as_uri() + "?mode=ro", uri=True)
            live = probe._collect_live_session_states()
            assert live["agy:run-1"]["state"] == "running"
            assert live["codex:wait-1"]["state"] == "waiting"
            assert live["agy:err-1"]["state"] == "error"
            assert live["agy:err-1"]["reason"] == "HARNESS_AUTH_REQUIRED"
        finally:
            probe._readonly_receipts_conn = orig_ro

        # 8. tmux interactive permission prompt parser (matches 4-option TUI, ignores regular numbered lists)
        sample_pane = """
Command

Requesting permission for:
  cat local.properties 2>/dev/null || echo "no local.properties"

Run this command?
> 1. Yes, run command
  2. Yes, and always allow in this conversation for commands that start with 'echo'
  3. Yes, and always allow for commands that start with 'echo' (Persist to settings.json)
  4. No, cancel

↑/↓ navigate · tab amend · ctrl+g edit/expand command
esc to cancel
"""
        parsed = probe._parse_tmux_permission_prompt(sample_pane, already_waiting=False)
        assert parsed["waiting_approval"] is True
        assert len(parsed["waiting_options"]) == 4
        assert parsed["waiting_options"][0]["selected"] is True
        assert parsed["waiting_options"][3]["label"] == "No, cancel"
        assert "cat local.properties" in parsed["waiting_command"]

        plain_list = """
Here is the summary of changes:
1. Updated docs
2. Added tests
3. Cleaned styles
"""
        assert probe._parse_tmux_permission_prompt(plain_list, already_waiting=False) == {}

    print("ALL_EXTERNAL_HOLDER_WAITING_TESTS_PASSED")


if __name__ == "__main__":
    run_tests()
