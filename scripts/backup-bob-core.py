#!/usr/bin/env python3
"""
Online WAL-safe core-data backup for a Bob Home node (`bob-online` / `bob-node`).

Backs up ONLY the core brain state (SQLite databases via online `sqlite3.backup()`,
encrypted `vault/`, and core config/ledger JSON files) — excluding bulky caches and
regenerable artifacts. Verifies SQLite integrity + archive SHA-256 before and after
off-box transfer, enforces 0600 permissions, and retains rolling snapshots.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import shutil
import sqlite3
import subprocess
import sys
import tarfile
import tempfile
import time
from pathlib import Path

SQLITE_CORE_FILES = (
    "kernel.sqlite",
    "oauth_mcp.sqlite",
)

CORE_JSON_FILES = (
    "model_hub_state.json",
    "model_providers.json",
    "orchestration_runs.json",
    "external_todos.json",
    "routines_store.json",
    "routine_drafts.json",
    "proactivity.json",
    "push_store.json",
    "skills_store.json",
    "tool_policy.json",
    "budget.json",
    "host_workspaces.json",
    "device_harnesses.json",
    "plugins_state.json",
    "session_titles.json",
    "bot-grants.json",
    "online_work_store.json",
)

CORE_DIRS = (
    "vault",
)


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(65536), b""):
            h.update(chunk)
    return h.hexdigest()


def backup_sqlite_online(src: Path, dst: Path) -> str:
    """Performs an online WAL-safe SQLite backup and verifies PRAGMA integrity_check."""
    src_conn = sqlite3.connect(f"file:{src}?mode=ro", uri=True, timeout=30.0)
    dst_conn = sqlite3.connect(str(dst))
    try:
        src_conn.backup(dst_conn)
    finally:
        src_conn.close()
        dst_conn.close()

    chk_conn = sqlite3.connect(str(dst))
    try:
        row = chk_conn.execute("PRAGMA integrity_check").fetchone()
        res = str(row[0]) if row else "unknown"
        if res.lower() != "ok":
            raise RuntimeError(f"SQLite integrity_check failed for {src.name}: {res}")
        return res
    finally:
        chk_conn.close()


def create_core_archive(data_dir: Path, out_dir: Path, prefix: str) -> tuple[Path, str, dict]:
    out_dir.mkdir(parents=True, exist_ok=True)
    ts = time.strftime("%Y%m%d-%H%M%S", time.gmtime())
    archive_path = out_dir / f"{prefix}-{ts}.tar.gz"
    tmp_archive = out_dir / f".{prefix}-{ts}.tar.gz.tmp"

    manifest_files: list[dict] = []
    with tempfile.TemporaryDirectory(prefix="bob-core-bak-") as stage_raw:
        stage = Path(stage_raw)

        for db_name in SQLITE_CORE_FILES:
            src = data_dir / db_name
            if not src.is_file():
                continue
            dst = stage / db_name
            integrity = backup_sqlite_online(src, dst)
            manifest_files.append({
                "path": db_name,
                "kind": "sqlite_online_backup",
                "size_bytes": dst.stat().st_size,
                "sha256": sha256_file(dst),
                "integrity": integrity,
            })

        for fname in CORE_JSON_FILES:
            src = data_dir / fname
            if not src.is_file():
                continue
            dst = stage / fname
            shutil.copy2(src, dst)
            manifest_files.append({
                "path": fname,
                "kind": "config_json",
                "size_bytes": dst.stat().st_size,
                "sha256": sha256_file(dst),
            })

        for dname in CORE_DIRS:
            src_dir = data_dir / dname
            if not src_dir.is_dir():
                continue
            dst_dir = stage / dname
            shutil.copytree(src_dir, dst_dir, symlinks=False)
            for p in sorted(dst_dir.rglob("*")):
                if p.is_file():
                    rel = p.relative_to(stage).as_posix()
                    manifest_files.append({
                        "path": rel,
                        "kind": "secret_vault_file",
                        "size_bytes": p.stat().st_size,
                        "sha256": sha256_file(p),
                    })

        manifest = {
            "created_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
            "source_data_dir": str(data_dir),
            "file_count": len(manifest_files),
            "files": manifest_files,
        }
        (stage / "backup_manifest.json").write_text(
            json.dumps(manifest, indent=2, ensure_ascii=False) + "\n",
            encoding="utf-8",
        )

        with tarfile.open(tmp_archive, "w:gz") as tf:
            for item in sorted(stage.iterdir()):
                tf.add(item, arcname=item.name)

    os.chmod(tmp_archive, 0o600)
    os.replace(tmp_archive, archive_path)
    digest = sha256_file(archive_path)
    return archive_path, digest, manifest


def prune_local(out_dir: Path, prefix: str, keep: int) -> None:
    files = sorted(out_dir.glob(f"{prefix}-*.tar.gz"))
    for old in files[:-keep] if keep > 0 else files:
        try:
            old.unlink()
        except OSError:
            pass


def push_remote_ssh(
    archive_path: Path,
    digest: str,
    remote_host: str,
    remote_dir: str,
    prefix: str,
    keep: int,
) -> None:
    remote_tmp = f"{remote_dir.rstrip('/')}/.{archive_path.name}.tmp"
    remote_final = f"{remote_dir.rstrip('/')}/{archive_path.name}"
    subprocess.run(
        ["ssh", "-n", "-o", "BatchMode=yes", "-o", "ConnectTimeout=15", remote_host,
         f"mkdir -p '{remote_dir}' && chmod 0700 '{remote_dir}'"],
        check=True,
    )
    subprocess.run(
        ["scp", "-o", "BatchMode=yes", "-o", "ConnectTimeout=15",
         str(archive_path), f"{remote_host}:{remote_tmp}"],
        check=True,
    )
    verify_cmd = (
        f"set -e; "
        f"chmod 0600 '{remote_tmp}'; "
        f"GOT=$(sha256sum '{remote_tmp}' | awk '{{print $1}}'); "
        f"if [ \"$GOT\" != '{digest}' ]; then rm -f '{remote_tmp}'; echo 'SHA_MISMATCH' >&2; exit 2; fi; "
        f"mv -f '{remote_tmp}' '{remote_final}'; "
        f"ls -1 '{remote_dir.rstrip('/')}'/{prefix}-*.tar.gz 2>/dev/null | sort | head -n -{keep} | xargs -r rm -f"
    )
    subprocess.run(
        ["ssh", "-n", "-o", "BatchMode=yes", "-o", "ConnectTimeout=15", remote_host, verify_cmd],
        check=True,
    )


def main() -> int:
    ap = argparse.ArgumentParser(description="WAL-safe Bob core-data backup")
    ap.add_argument("--data-dir", required=True, help="Path to Bob Home data directory")
    ap.add_argument("--local-dir", required=True, help="Local staging/retention directory")
    ap.add_argument("--prefix", default="bob-core", help="Archive filename prefix")
    ap.add_argument("--keep-local", type=int, default=3, help="Number of local archives to retain")
    ap.add_argument("--remote-ssh", default="", help="Optional SSH target host (e.g. vps3)")
    ap.add_argument("--remote-dir", default="", help="Remote backup directory on SSH target")
    ap.add_argument("--keep-remote", type=int, default=14, help="Number of remote archives to retain")
    args = ap.parse_args()

    data_dir = Path(args.data_dir)
    if not data_dir.is_dir():
        print(f"ERROR: data-dir not found: {data_dir}", file=sys.stderr)
        return 2

    archive_path, digest, manifest = create_core_archive(
        data_dir, Path(args.local_dir), args.prefix
    )
    prune_local(Path(args.local_dir), args.prefix, args.keep_local)

    if args.remote_ssh and args.remote_dir:
        push_remote_ssh(
            archive_path,
            digest,
            args.remote_ssh,
            args.remote_dir,
            args.prefix,
            args.keep_remote,
        )

    print(
        json.dumps(
            {
                "ok": True,
                "archive": archive_path.name,
                "size_bytes": archive_path.stat().st_size,
                "sha256": digest,
                "file_count": manifest["file_count"],
                "remote": f"{args.remote_ssh}:{args.remote_dir}" if args.remote_ssh else None,
            },
            ensure_ascii=False,
        )
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
