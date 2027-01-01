import importlib.util
import json
import os
import tempfile
from pathlib import Path

PROBE_PATH = Path(__file__).resolve().parent.parent / "src" / "agy_index_probe.py"
spec = importlib.util.spec_from_file_location("agy_index_probe", str(PROBE_PATH))
probe = importlib.util.module_from_spec(spec)
spec.loader.exec_module(probe)


def run_tests():
    with tempfile.TemporaryDirectory() as td:
        orig_stream_db = probe._stream_db
        orig_alive = probe._permission_owner_alive
        orig_pid_alive = probe._pid_alive
        orig_cmdline = probe._pid_has_cmdline_tokens
        test_db_path = Path(td) / "receipts.sqlite"

        def _isolated_db():
            db = probe.sqlite3.connect(test_db_path, timeout=10)
            db.execute(
                "CREATE TABLE IF NOT EXISTS requests (id TEXT PRIMARY KEY, session TEXT NOT NULL, input_hash TEXT NOT NULL, body TEXT NOT NULL)"
            )
            db.execute(
                "CREATE TABLE IF NOT EXISTS events (sequence INTEGER PRIMARY KEY AUTOINCREMENT, request TEXT NOT NULL, session TEXT NOT NULL, kind TEXT NOT NULL, payload TEXT NOT NULL, at INTEGER NOT NULL)"
            )
            probe._journal_schema(db)
            probe._permission_schema(db)
            db.commit()
            return db

        probe._stream_db = _isolated_db
        probe._permission_owner_alive = lambda rec, sid: True
        probe._pid_alive = lambda pid: True
        probe._pid_has_cmdline_tokens = lambda pid, tokens: True
        try:
            assert probe._is_codex_user_input_method("item/tool/requestUserInput")
            assert not probe._is_codex_user_input_method("mcp/elicitation")
            assert probe._is_codex_elicitation_method("mcp/elicitation")
            assert probe._is_codex_elicitation_method("mcpServer/elicitation/request")
            assert not probe._is_codex_user_input_method("item/commandExecution/requestApproval")
            assert not probe._is_codex_elicitation_method("item/commandExecution/requestApproval")

            frame = {
                "id": 77,
                "method": "item/tool/requestUserInput",
                "params": {
                    "threadId": "thr-1",
                    "turnId": "turn-1",
                    "questions": [
                        {
                            "id": "deploy_env",
                            "header": "发布环境",
                            "question": "先发到哪个环境验证？",
                            "isOther": True,
                            "options": [
                                {"label": "先发测试环境（推荐）", "description": "零风险回归验证"},
                                {"label": "直接上生产", "description": "立即对外生效"},
                            ],
                        }
                    ],
                },
            }
            norm = probe._normalize_codex_user_input("thr-1", frame)
            assert norm["protocol"] == "codex"
            assert norm["allow_custom"] is True
            assert norm["params"]["toolCall"]["title"] == "AskUserQuestion"
            assert len(norm["params"]["options"]) == 3

            cfg = {"session_id": "codex:thr-1", "request_id": "req-1"}
            with probe.closing(probe._stream_db()) as db, db:
                rec = {
                    "request_id": "req-1",
                    "session_id": "codex:thr-1",
                    "execution_status": "running",
                    "pid": os.getpid(),
                    "native_session_id": "thr-1",
                }
                db.execute(
                    "INSERT INTO requests(id, session, input_hash, body) VALUES(?,?,?,?)",
                    ("req-1", "codex:thr-1", "hash-1", json.dumps(rec)),
                )

            # 1. Option selection roundtrip
            assert probe._open_native_permission(cfg, norm, 1) is True
            with probe.closing(probe._stream_db()) as db:
                pid = db.execute("SELECT id FROM native_permissions").fetchone()[0]

            res = probe.submit_native_permission(
                {"sessionId": "codex:thr-1", "requestId": "req-1", "permissionId": pid, "optionId": "answer_0"}
            )
            assert res["status"] == "queued"

            sent = []

            class FakePipe:
                def send(self, msg):
                    sent.append(msg)

            probe._flush_native_permissions(cfg, FakePipe())
            assert len(sent) == 1
            assert sent[0] == {
                "id": 77,
                "result": {"answers": {"deploy_env": {"answers": ["先发测试环境（推荐）"]}}},
            }

            # 2. Custom free-text reply roundtrip
            frame2 = dict(frame, id=78)
            norm2 = probe._normalize_codex_user_input("thr-1", frame2)
            assert probe._open_native_permission(cfg, norm2, 2) is True
            with probe.closing(probe._stream_db()) as db:
                pid2 = db.execute("SELECT id FROM native_permissions WHERE id!=?", (pid,)).fetchone()[0]
            probe.submit_native_permission(
                {
                    "sessionId": "codex:thr-1",
                    "requestId": "req-1",
                    "permissionId": pid2,
                    "optionId": "custom:先在本地跑完单测再决定",
                }
            )
            probe._flush_native_permissions(cfg, FakePipe())
            assert sent[1] == {
                "id": 78,
                "result": {"answers": {"deploy_env": {"answers": ["先在本地跑完单测再决定"]}}},
            }

            # 3. Decline / cancel returns clean empty answers object
            frame3 = dict(frame, id=79)
            norm3 = probe._normalize_codex_user_input("thr-1", frame3)
            assert probe._open_native_permission(cfg, norm3, 3) is True
            with probe.closing(probe._stream_db()) as db:
                pid3 = db.execute(
                    "SELECT id FROM native_permissions WHERE id NOT IN (?,?)", (pid, pid2)
                ).fetchone()[0]
            probe.submit_native_permission(
                {"sessionId": "codex:thr-1", "requestId": "req-1", "permissionId": pid3, "optionId": None}
            )
            probe._flush_native_permissions(cfg, FakePipe())
            assert sent[2] == {"id": 79, "result": {"answers": {}}}

            # 4. MCP tool call elicitation (e.g., GitHub connector github.update_file)
            mcp_frame = {
                "id": 90,
                "method": "mcpServer/elicitation/request",
                "params": {
                    "threadId": "thr-1",
                    "turnId": "turn-1",
                    "serverName": "codex_apps",
                    "mode": "form",
                    "message": 'Allow GitHub to run tool "github.update_file"?',
                    "requestedSchema": {"type": "object", "properties": {}},
                    "_meta": {
                        "codex_approval_kind": "mcp_tool_call",
                        "persist": ["session", "always"],
                        "tool_name": "github.update_file",
                        "connector_name": "GitHub",
                        "tool_annotations": {
                            "readOnlyHint": False,
                            "destructiveHint": True,
                            "openWorldHint": True,
                        },
                        "tool_params": {
                            "repository_full_name": "bobbik1984/star-tracker",
                            "branch": "main",
                            "path": ".github/workflows/android.yml",
                            "content": "x" * 24000,  # Large payload must NOT truncate allow_once buttons
                        },
                    },
                },
            }
            assert probe._is_codex_mcp_tool_approval(mcp_frame)
            assert not probe._is_catastrophic_mcp_tool_call(mcp_frame)
            # Auto-accepted in full_auto, NOT auto-accepted in workspace_auto/interactive
            assert probe._should_auto_accept_codex_elicitation("full_auto", mcp_frame) is True
            assert probe._should_auto_accept_codex_elicitation("workspace_auto", mcp_frame) is False
            assert probe._should_auto_accept_codex_elicitation("interactive", mcp_frame) is False

            # Read-only MCP tool IS auto-accepted in workspace_auto
            ro_frame = json.loads(json.dumps(mcp_frame))
            ro_frame["params"]["_meta"]["tool_name"] = "github.get_file"
            ro_frame["params"]["_meta"]["tool_annotations"] = {"readOnlyHint": True, "destructiveHint": False}
            assert probe._should_auto_accept_codex_elicitation("workspace_auto", ro_frame) is True

            # Catastrophic MCP tool (delete_repository) is NEVER auto-accepted even in full_auto
            cat_frame = json.loads(json.dumps(mcp_frame))
            cat_frame["id"] = 91
            cat_frame["params"]["_meta"]["tool_name"] = "github.delete_repository"
            assert probe._is_catastrophic_mcp_tool_call(cat_frame) is True
            assert probe._should_auto_accept_codex_elicitation("full_auto", cat_frame) is False
            cat_norm = probe._normalize_codex_elicitation("thr-1", cat_frame)
            assert [o["optionId"] for o in cat_norm["params"]["options"]] == ["allow_once", "reject_once"]

            # Normalized interactive MCP approval has BOTH allow_once + allow_session + reject_once
            mcp_norm = probe._normalize_codex_elicitation("thr-1", mcp_frame)
            assert [o["optionId"] for o in mcp_norm["params"]["options"]] == [
                "allow_once",
                "allow_session",
                "reject_once",
            ]
            assert len(json.dumps(mcp_norm["params"]["toolCall"], ensure_ascii=False)) < 2048
            assert probe._open_native_permission(cfg, mcp_norm, 4) is True
            with probe.closing(probe._stream_db()) as db:
                pid4 = db.execute("SELECT id FROM native_permissions ORDER BY rowid DESC LIMIT 1").fetchone()[0]
                row_body = json.loads(
                    db.execute("SELECT body FROM native_permissions WHERE id=?", (pid4,)).fetchone()[0]
                )
                assert any(o["id"] == "allow_once" and o["kind"] == "allow_once" for o in row_body["options"])
                assert any(o["id"] == "allow_session" and o["kind"] == "allow_once" for o in row_body["options"])

            # Approving with allow_session emits official McpServerElicitationRequestResponse with _meta.persist
            probe.submit_native_permission(
                {"sessionId": "codex:thr-1", "requestId": "req-1", "permissionId": pid4, "optionId": "allow_session"}
            )
            probe._flush_native_permissions(cfg, FakePipe())
            assert sent[3] == {
                "id": 90,
                "result": {"action": "accept", "content": {}, "_meta": {"persist": "session"}},
            }

            # Declining an MCP elicitation emits {"action": "decline"}
            mcp_frame_dec = dict(mcp_frame, id=92)
            assert probe._open_native_permission(cfg, probe._normalize_codex_elicitation("thr-1", mcp_frame_dec), 5) is True
            with probe.closing(probe._stream_db()) as db:
                pid5 = db.execute("SELECT id FROM native_permissions ORDER BY rowid DESC LIMIT 1").fetchone()[0]
            probe.submit_native_permission(
                {"sessionId": "codex:thr-1", "requestId": "req-1", "permissionId": pid5, "optionId": None}
            )
            probe._flush_native_permissions(cfg, FakePipe())
            assert sent[4] == {"id": 92, "result": {"action": "decline"}}
        finally:
            probe._stream_db = orig_stream_db
            probe._permission_owner_alive = orig_alive
            probe._pid_alive = orig_pid_alive
            probe._pid_has_cmdline_tokens = orig_cmdline

    print("ALL_CODEX_USER_INPUT_TESTS_PASSED")


if __name__ == "__main__":
    run_tests()
