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
            assert probe._is_codex_user_input_method("mcp/elicitation")
            assert not probe._is_codex_user_input_method("item/commandExecution/requestApproval")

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
        finally:
            probe._stream_db = orig_stream_db
            probe._permission_owner_alive = orig_alive
            probe._pid_alive = orig_pid_alive
            probe._pid_has_cmdline_tokens = orig_cmdline

    print("ALL_CODEX_USER_INPUT_TESTS_PASSED")


if __name__ == "__main__":
    run_tests()
