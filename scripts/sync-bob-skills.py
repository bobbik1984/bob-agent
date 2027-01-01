#!/usr/bin/env python3
"""
Unified cross-node skill & CLI synchronizer and drift checker for Bob work nodes.

Single Source of Truth (SSOT):
  - skills/bob-offload/SKILL.md
  - scripts/bob-offload.py

Capabilities:
  --check  : Read-only SHA-256 parity, launcher & executable-bit audit across local + remote nodes.
  --apply  : Atomically installs/updates CLI + SKILL.md across local, POSIX SSH, and Windows SSH
             nodes (normalizing LF so hashes match byte-for-byte on Windows and Linux) without
             overwriting each node's local `~/.config/bob-offload/config.json`.
"""

from __future__ import annotations

import argparse
import base64
import hashlib
import json
import os
import pathlib
import re
import secrets
import subprocess
import sys

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent
CANONICAL_SKILL = REPO_ROOT / "skills" / "bob-offload" / "SKILL.md"
CANONICAL_CLI = REPO_ROOT / "scripts" / "bob-offload.py"
WINDOWS_CMD_LAUNCHER = '@echo off\r\npython -X utf8 "%~dp0bob-offload.py" %*\r\n'.encode("utf-8")
SAFE_SSH_TARGET_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._@:-]{0,127}$")
SSH_OPTS = [
    "-o", "BatchMode=yes",
    "-o", "ConnectTimeout=10",
    "-o", "ServerAliveInterval=10",
    "-o", "ServerAliveCountMax=3",
]


def lf_bytes(path: pathlib.Path) -> bytes:
    return path.read_text(encoding="utf-8").replace("\r\n", "\n").encode("utf-8")


def sha12(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()[:12]


def validate_ssh_target(value: str, field: str) -> str:
    cleaned = (value or "").strip()
    if not cleaned or not SAFE_SSH_TARGET_RE.match(cleaned):
        raise ValueError(f"Invalid SSH {field}: {value!r}")
    return cleaned


def atomic_write_bytes(path: pathlib.Path, data: bytes, executable: bool = False) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name(f".{path.name}.{os.getpid()}.{secrets.token_hex(4)}.tmp")
    try:
        with open(tmp, "wb") as fh:
            fh.write(data)
            fh.flush()
            os.fsync(fh.fileno())
        if executable and os.name != "nt":
            os.chmod(tmp, 0o755)
        os.replace(tmp, path)
    finally:
        if tmp.exists():
            try:
                tmp.unlink()
            except OSError:
                pass


def load_targets(config_path: pathlib.Path | None) -> list[dict]:
    if config_path and config_path.is_file():
        return json.loads(config_path.read_text(encoding="utf-8"))
    env_json = os.environ.get("BOB_SKILL_SYNC_TARGETS", "").strip()
    if env_json:
        return json.loads(env_json)
    return [{"name": "local", "kind": "local"}]


def sync_local(skill_bytes: bytes, cli_bytes: bytes, apply: bool, shared_skills_dir: str = "") -> dict:
    home = pathlib.Path.home()
    codex_skill = home / ".codex" / "skills" / "bob-offload" / "SKILL.md"
    gemini_dir = home / ".gemini" / "config" / "skills"
    gemini_skill = gemini_dir / "bob-offload" / "SKILL.md"
    local_bin = home / ".local" / "bin"
    cli_py = local_bin / ("bob-offload.py" if os.name == "nt" else "bob-offload")
    cli_cmd = local_bin / "bob-offload.cmd"

    targets = [codex_skill]
    if gemini_dir.is_dir():
        targets.append(gemini_skill)
    if shared_skills_dir:
        sp = pathlib.Path(shared_skills_dir)
        if sp.is_dir():
            targets.append(sp / "bob-offload" / "SKILL.md")

    if apply:
        atomic_write_bytes(cli_py, cli_bytes, executable=(os.name != "nt"))
        if os.name == "nt":
            atomic_write_bytes(cli_cmd, WINDOWS_CMD_LAUNCHER, executable=False)
        for t in targets:
            atomic_write_bytes(t, skill_bytes, executable=False)

    def cur_hash(p: pathlib.Path) -> str:
        if not p.is_file():
            return "MISSING"
        return sha12(p.read_bytes().replace(b"\r\n", b"\n"))

    exp_skill = sha12(skill_bytes)
    exp_cli = sha12(cli_bytes)
    exp_cmd = sha12(WINDOWS_CMD_LAUNCHER.replace(b"\r\n", b"\n"))
    skill_states = {str(t): cur_hash(t) for t in targets}
    cli_hash = cur_hash(cli_py)
    if os.name == "nt":
        launcher_hash = cur_hash(cli_cmd)
        launcher_ok = launcher_hash == exp_cmd
    else:
        launcher_hash = "posix-exec"
        launcher_ok = cli_py.is_file() and bool(os.stat(cli_py).st_mode & 0o111)

    in_sync = (
        cli_hash == exp_cli
        and launcher_ok
        and all(h == exp_skill for h in skill_states.values())
    )
    return {
        "node": "local",
        "os": "windows" if os.name == "nt" else "posix",
        "reachable": True,
        "in_sync": in_sync,
        "cli_hash": cli_hash,
        "expected_cli": exp_cli,
        "launcher_ok": launcher_ok,
        "launcher_hash": launcher_hash,
        "skill_hashes": skill_states,
        "expected_skill": exp_skill,
    }


def build_ssh_base_cmd(node: dict) -> list[str]:
    ssh_target = validate_ssh_target(node.get("ssh", ""), "target")
    via = (node.get("via") or "").strip()
    cmd = ["ssh", *SSH_OPTS]
    if via:
        cmd.extend(["-J", validate_ssh_target(via, "via")])
    cmd.append(ssh_target)
    return cmd


def sync_posix_ssh(node: dict, skill_bytes: bytes, cli_bytes: bytes, apply: bool) -> dict:
    name = node["name"]
    exp_skill = sha12(skill_bytes)
    exp_cli = sha12(cli_bytes)
    try:
        ssh_cmd = build_ssh_base_cmd(node)
    except ValueError as exc:
        return {"node": name, "os": "posix", "reachable": False, "in_sync": False, "error": str(exc)}

    payload = json.dumps({
        "apply": apply,
        "skill_b64": base64.b64encode(skill_bytes).decode("ascii"),
        "cli_b64": base64.b64encode(cli_bytes).decode("ascii"),
    }).encode("utf-8")

    remote_script = r"""
import base64, hashlib, json, os, pathlib, secrets, sys
req = json.loads(sys.stdin.buffer.read().decode("utf-8"))
skill = base64.b64decode(req["skill_b64"])
cli = base64.b64decode(req["cli_b64"])
home = pathlib.Path.home()
cli_path = home / ".local" / "bin" / "bob-offload"
targets = [home / ".codex" / "skills" / "bob-offload" / "SKILL.md"]
gem = home / ".gemini" / "config" / "skills"
if gem.is_dir():
    targets.append(gem / "bob-offload" / "SKILL.md")
def write_atomic(p, data, exe=False):
    p.parent.mkdir(parents=True, exist_ok=True)
    tmp = p.with_name(f".{p.name}.{os.getpid()}.{secrets.token_hex(4)}.tmp")
    with open(tmp, "wb") as fh:
        fh.write(data)
        fh.flush()
        os.fsync(fh.fileno())
    if exe:
        os.chmod(tmp, 0o755)
    os.replace(tmp, p)
if req["apply"]:
    write_atomic(cli_path, cli, exe=True)
    for t in targets:
        write_atomic(t, skill, exe=False)
def h(p):
    if not p.is_file():
        return "MISSING"
    return hashlib.sha256(p.read_bytes().replace(b"\r\n", b"\n")).hexdigest()[:12]
cli_exec = cli_path.is_file() and bool(os.stat(cli_path).st_mode & 0o111)
print(json.dumps({
    "cli_hash": h(cli_path),
    "cli_executable": cli_exec,
    "skill_hashes": {str(t): h(t) for t in targets},
}))
"""
    b64_py = base64.b64encode(remote_script.encode("utf-8")).decode("ascii")
    cmd = [*ssh_cmd, f"python3 -X utf8 -c \"import base64; exec(base64.b64decode('{b64_py}').decode())\""]

    try:
        proc = subprocess.run(cmd, input=payload, capture_output=True, timeout=35)
    except Exception as exc:
        return {"node": name, "os": "posix", "reachable": False, "in_sync": False, "error": str(exc)}
    if proc.returncode != 0:
        return {
            "node": name,
            "os": "posix",
            "reachable": False,
            "in_sync": False,
            "error": proc.stderr.decode("utf-8", "replace").strip()[:200],
        }
    res = json.loads(proc.stdout.decode("utf-8"))
    launcher_ok = bool(res.get("cli_executable"))
    in_sync = (
        res["cli_hash"] == exp_cli
        and launcher_ok
        and all(v == exp_skill for v in res["skill_hashes"].values())
    )
    return {
        "node": name,
        "os": "posix",
        "reachable": True,
        "in_sync": in_sync,
        "cli_hash": res["cli_hash"],
        "expected_cli": exp_cli,
        "launcher_ok": launcher_ok,
        "skill_hashes": res["skill_hashes"],
        "expected_skill": exp_skill,
    }


def sync_windows_ssh(node: dict, skill_bytes: bytes, cli_bytes: bytes, apply: bool) -> dict:
    name = node["name"]
    exp_skill = sha12(skill_bytes)
    exp_cli = sha12(cli_bytes)
    exp_cmd = sha12(WINDOWS_CMD_LAUNCHER.replace(b"\r\n", b"\n"))
    try:
        ssh_cmd = build_ssh_base_cmd(node)
    except ValueError as exc:
        return {"node": name, "os": "windows", "reachable": False, "in_sync": False, "error": str(exc)}

    payload = json.dumps({
        "apply": apply,
        "skill_b64": base64.b64encode(skill_bytes).decode("ascii"),
        "cli_b64": base64.b64encode(cli_bytes).decode("ascii"),
        "cmd_b64": base64.b64encode(WINDOWS_CMD_LAUNCHER).decode("ascii"),
    }).encode("utf-8")

    ps_script = r"""
$ErrorActionPreference = 'Stop'
$raw = [Console]::In.ReadToEnd()
$req = $raw | ConvertFrom-Json
$skill = [Convert]::FromBase64String($req.skill_b64)
$cli = [Convert]::FromBase64String($req.cli_b64)
$cmdBytes = [Convert]::FromBase64String($req.cmd_b64)
$homeDir = $env:USERPROFILE
$binDir = Join-Path $homeDir '.local\bin'
$cliPath = Join-Path $binDir 'bob-offload.py'
$cmdPath = Join-Path $binDir 'bob-offload.cmd'
$targets = @((Join-Path $homeDir '.codex\skills\bob-offload\SKILL.md'))
$gemDir = Join-Path $homeDir '.gemini\config\skills'
if (Test-Path -LiteralPath $gemDir -PathType Container) {
  $targets += (Join-Path $gemDir 'bob-offload\SKILL.md')
}
function Write-Atomic([string]$path, [byte[]]$bytes) {
  $dir = Split-Path -Parent $path
  New-Item -ItemType Directory -Force -Path $dir | Out-Null
  $tmp = "$path.$PID.$([Guid]::NewGuid().ToString('N').Substring(0,8)).tmp"
  [System.IO.File]::WriteAllBytes($tmp, $bytes)
  Move-Item -LiteralPath $tmp -Destination $path -Force
}
if ($req.apply) {
  Write-Atomic $cliPath $cli
  Write-Atomic $cmdPath $cmdBytes
  foreach ($t in $targets) { Write-Atomic $t $skill }
}
function Get-Sha12([string]$path) {
  if (-not (Test-Path -LiteralPath $path -PathType Leaf)) { return 'MISSING' }
  $b = [System.IO.File]::ReadAllBytes($path)
  $s = [System.Text.Encoding]::UTF8.GetString($b).Replace("`r`n", "`n")
  $norm = [System.Text.Encoding]::UTF8.GetBytes($s)
  $sha = [System.Security.Cryptography.SHA256]::Create()
  try {
    $hash = $sha.ComputeHash($norm)
    return ([BitConverter]::ToString($hash).Replace('-', '').ToLowerInvariant()).Substring(0, 12)
  } finally { $sha.Dispose() }
}
$skillMap = @{}
foreach ($t in $targets) { $skillMap[$t] = Get-Sha12 $t }
@{
  cli_hash = Get-Sha12 $cliPath
  launcher_hash = Get-Sha12 $cmdPath
  skill_hashes = $skillMap
} | ConvertTo-Json -Depth 4 -Compress
"""
    enc = base64.b64encode(ps_script.encode("utf-16le")).decode("ascii")
    cmd = [*ssh_cmd, "powershell", "-NoProfile", "-NonInteractive", "-EncodedCommand", enc]

    try:
        proc = subprocess.run(cmd, input=payload, capture_output=True, timeout=45)
    except Exception as exc:
        return {"node": name, "os": "windows", "reachable": False, "in_sync": False, "error": str(exc)}
    if proc.returncode != 0:
        return {
            "node": name,
            "os": "windows",
            "reachable": False,
            "in_sync": False,
            "error": proc.stderr.decode("utf-8", "replace").strip()[:200],
        }
    res = json.loads(proc.stdout.decode("utf-8").strip())
    launcher_ok = res.get("launcher_hash") == exp_cmd
    in_sync = (
        res["cli_hash"] == exp_cli
        and launcher_ok
        and all(v == exp_skill for v in res["skill_hashes"].values())
    )
    return {
        "node": name,
        "os": "windows",
        "reachable": True,
        "in_sync": in_sync,
        "cli_hash": res["cli_hash"],
        "expected_cli": exp_cli,
        "launcher_ok": launcher_ok,
        "launcher_hash": res.get("launcher_hash"),
        "skill_hashes": res["skill_hashes"],
        "expected_skill": exp_skill,
    }


def main() -> int:
    ap = argparse.ArgumentParser(description="Unified Bob skill & bob-offload CLI synchronizer")
    mode = ap.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true", help="Read-only SHA-256 drift check")
    mode.add_argument("--apply", action="store_true", help="Atomically sync skill & CLI to all targets")
    ap.add_argument("--targets-json", default="", help="Optional JSON file listing targets")
    ap.add_argument("--shared-skills-dir", default="", help="Optional local shared skills directory (e.g. Assistant/common/knowledge/skills)")
    args = ap.parse_args()

    skill_bytes = lf_bytes(CANONICAL_SKILL)
    cli_bytes = lf_bytes(CANONICAL_CLI)
    targets = load_targets(pathlib.Path(args.targets_json) if args.targets_json else None)

    results = []
    for node in targets:
        if node.get("kind") == "local":
            results.append(sync_local(skill_bytes, cli_bytes, args.apply, args.shared_skills_dir))
        else:
            remote_os = (node.get("os") or "posix").strip().lower()
            if remote_os in ("posix", "linux", "macos", "darwin"):
                results.append(sync_posix_ssh(node, skill_bytes, cli_bytes, args.apply))
            elif remote_os in ("windows", "win32", "nt"):
                results.append(sync_windows_ssh(node, skill_bytes, cli_bytes, args.apply))
            else:
                results.append({
                    "node": node.get("name", "unknown"),
                    "os": remote_os,
                    "reachable": False,
                    "in_sync": False,
                    "error": f"unsupported remote os: {remote_os}",
                })

    print(json.dumps({
        "mode": "apply" if args.apply else "check",
        "canonical_skill_sha12": sha12(skill_bytes),
        "canonical_cli_sha12": sha12(cli_bytes),
        "results": results,
    }, indent=2, ensure_ascii=False))
    return 0 if all(r.get("in_sync") for r in results) else 1


if __name__ == "__main__":
    raise SystemExit(main())
