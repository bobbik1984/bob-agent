#!/usr/bin/env python3
"""
Thin, zero-dependency CLI for invoking Bob's stateless cluster compute & GPU offload
(`cluster_compute_status`, `webgl_verify`, `colab_batch`) from any coding node
(e.g. Linux dev server, laptop, or CI worker) via the paired Bob Home hub.

Security model:
- Zero credentials or GPU-node passwords stored on dev nodes.
- All execution flows through Bob Home's hardened `app_cluster_compute_status` /
  `app_offload_run` / `app_offload_media` RPCs with nonce-guarded read-only previews,
  process-tree cleanup, and per-session Colab teardown.
"""

from __future__ import annotations

import argparse
import base64
import json
import os
import pathlib
import subprocess
import sys
import urllib.error
import urllib.request

MAX_COLAB_SCRIPT_BYTES = 100 * 1024


def load_config() -> dict:
    cfg_path = pathlib.Path(
        os.environ.get("BOB_OFFLOAD_CONFIG")
        or (pathlib.Path.home() / ".config" / "bob-offload" / "config.json")
    )
    if cfg_path.is_file():
        try:
            return json.loads(cfg_path.read_text(encoding="utf-8"))
        except Exception:
            return {}
    return {}


def call_hub_rpc(cfg: dict, cmd: str, payload: dict, timeout: int = 380) -> dict:
    hub_ssh = os.environ.get("BOB_HUB_SSH") or cfg.get("hub_ssh") or ""
    hub_ssh_via = os.environ.get("BOB_HUB_SSH_VIA") or cfg.get("hub_ssh_via") or ""
    hub_url = os.environ.get("BOB_HUB_URL") or cfg.get("hub_url") or ""
    hub_local_port = int(cfg.get("hub_local_port") or 53020)
    hub_auth = os.environ.get("BOB_HUB_AUTH") or cfg.get("hub_auth") or ""

    if hub_ssh:
        # Authenticated SSH transport to Hub loopback listener (no public password needed)
        inner = (
            "import json, sys, urllib.request, urllib.error\n"
            f"url = 'http://127.0.0.1:{hub_local_port}/api/rpc/{cmd}'\n"
            "data = sys.stdin.buffer.read()\n"
            "headers = {'Content-Type': 'application/json', 'Authorization': 'Basic Ym9iLW9mZmxvYWQ6c3NoLWxvb3BiYWNr'}\n"
            "req = urllib.request.Request(url, data=data, headers=headers, method='POST')\n"
            "try:\n"
            f"    with urllib.request.urlopen(req, timeout={timeout}) as r:\n"
            "        sys.stdout.write(r.read().decode('utf-8'))\n"
            "except urllib.error.HTTPError as e:\n"
            "    sys.stdout.write(e.read().decode('utf-8', errors='replace'))\n"
            "    sys.exit(1)\n"
        )
        b64 = base64.b64encode(inner.encode("utf-8")).decode("ascii")
        if hub_ssh_via:
            inner_quoted = f'python3 -X utf8 -c "import base64; exec(base64.b64decode(\\"{b64}\\").decode())"'
            ssh_cmd = [
                "ssh", "-o", "BatchMode=yes", "-o", "ConnectTimeout=15", hub_ssh_via,
                f"ssh -o BatchMode=yes -o ConnectTimeout=15 {hub_ssh} '{inner_quoted}'",
            ]
        else:
            remote_py = f"python3 -X utf8 -c \"import base64; exec(base64.b64decode('{b64}').decode())\""
            ssh_cmd = [
                "ssh", "-o", "BatchMode=yes", "-o", "ConnectTimeout=15", hub_ssh,
                remote_py,
            ]
        proc = subprocess.run(
            ssh_cmd,
            input=json.dumps(payload).encode("utf-8"),
            capture_output=True,
            timeout=timeout + 20,
        )
        out = proc.stdout.decode("utf-8", errors="replace").strip()
        if not out:
            err = proc.stderr.decode("utf-8", errors="replace").strip()
            raise RuntimeError(f"HUB_SSH_EMPTY_RESPONSE (exit={proc.returncode}): {err}")
        parsed = json.loads(out)
        if proc.returncode != 0 or not parsed.get("ok"):
            raise RuntimeError(json.dumps(parsed, ensure_ascii=False))
        return parsed.get("result", parsed)

    if hub_url:
        url = f"{hub_url.rstrip('/')}/api/rpc/{cmd}"
        headers = {"Content-Type": "application/json"}
        if hub_auth:
            headers["Authorization"] = hub_auth
        req = urllib.request.Request(
            url,
            data=json.dumps(payload).encode("utf-8"),
            headers=headers,
            method="POST",
        )
        try:
            with urllib.request.urlopen(req, timeout=timeout) as r:
                parsed = json.loads(r.read().decode("utf-8"))
        except urllib.error.HTTPError as e:
            body = e.read().decode("utf-8", errors="replace")
            raise RuntimeError(f"HTTP_{e.code}: {body}")
        if not parsed.get("ok"):
            raise RuntimeError(json.dumps(parsed, ensure_ascii=False))
        return parsed.get("result", parsed)

    raise RuntimeError(
        "No Bob Hub configured. Set BOB_HUB_SSH / BOB_HUB_URL or ~/.config/bob-offload/config.json"
    )


def download_artifacts(cfg: dict, manifest: dict, out_dir: pathlib.Path) -> list[str]:
    out_dir.mkdir(parents=True, exist_ok=True)
    run_id = manifest["run_id"]
    (out_dir / "manifest.json").write_text(
        json.dumps(manifest, indent=2, ensure_ascii=False) + "\n",
        encoding="utf-8",
    )
    saved: list[str] = [str(out_dir / "manifest.json")]
    for art in manifest.get("artifacts", []):
        fname = art.get("filename")
        if not fname:
            continue
        res = call_hub_rpc(
            cfg,
            "app_offload_media",
            {"run_id": run_id, "filename": fname},
            timeout=90,
        )
        raw = base64.b64decode(res["base64"])
        dest = out_dir / fname
        dest.write_bytes(raw)
        saved.append(str(dest))
    return saved


def parse_view_arg(spec: str) -> dict:
    # Format: name[:hash_or_query[:capture_frames]]
    parts = spec.split(":")
    name = (parts[0] or "default").strip()
    hq = parts[1].strip() if len(parts) > 1 else ""
    frames = int(parts[2]) if len(parts) > 2 and parts[2].strip() else 0
    return {
        "name": name,
        "hash_or_query": hq,
        "warmup_ms": 2500,
        "sample_ms": 3000,
        "capture_screenshot": True,
        "capture_frames": frames,
    }


def cmd_status(cfg: dict, args: argparse.Namespace) -> int:
    res = call_hub_rpc(cfg, "app_cluster_compute_status", {}, timeout=30)
    if args.json:
        print(json.dumps(res, indent=2, ensure_ascii=False))
        return 0
    print("Bob Cluster Compute Nodes:")
    for n in res.get("nodes", []):
        gpus = ", ".join(f"{g['name']} ({g['vram_mb']} MiB)" for g in (n.get("gpus") or [])) or "CPU only"
        st = "ONLINE" if n.get("online") else "OFFLINE"
        print(f"  - {n.get('label')} [{st}, {n.get('latency_ms')}ms]: {gpus}")
    colab = res.get("colab") or {}
    print(f"  - Colab GPU CLI: {'AVAILABLE' if colab.get('available') else 'UNAVAILABLE'}")
    rec = res.get("recommended") or {}
    print(f"Recommended: webgl_gpu={rec.get('webgl_gpu_node')} | batch_gpu={rec.get('batch_gpu_node')}")
    return 0


def cmd_webgl(cfg: dict, args: argparse.Namespace) -> int:
    source_node = args.source_node or cfg.get("default_source_node") or "local"
    payload: dict = {
        "job_type": "webgl_verify",
        "target_connection_id": args.target,
        "allow_fallback": not args.no_fallback,
        "entry_path": args.entry,
        "width": args.width,
        "height": args.height,
        "sync": True,
    }
    if args.project:
        payload["project"] = args.project
    if args.workspace:
        payload["source_connection_id"] = source_node
        payload["source_workspace"] = str(pathlib.Path(args.workspace).resolve())
    elif not args.project:
        payload["source_connection_id"] = source_node
        payload["source_workspace"] = str(pathlib.Path.cwd().resolve())
    if args.view:
        payload["views"] = [parse_view_arg(v) for v in args.view]

    res = call_hub_rpc(cfg, "app_offload_run", payload, timeout=380)
    manifest = res["manifest"]
    saved = []
    if args.out:
        saved = download_artifacts(cfg, manifest, pathlib.Path(args.out))

    if args.json:
        print(json.dumps({"manifest": manifest, "saved_files": saved}, indent=2, ensure_ascii=False))
    else:
        print(
            f"Run {manifest['run_id']}: status={manifest['status']} gpu={manifest.get('gpu_used')} "
            f"hw_gpu={manifest.get('is_hardware_gpu')} fps_valid={manifest.get('fps_valid')} "
            f"cleaned_up={manifest.get('cleaned_up')}"
        )
        for v in (manifest.get("metrics") or {}).get("views", []):
            print(
                f"  VIEW {v['name']}: ready={v.get('ready_state')} fps={v.get('fps')} "
                f"low1%={v.get('low_1pct_fps')} errors={v.get('error_count')} verified={v.get('verified')}"
            )
        if saved:
            print("Downloaded artifacts:")
            for p in saved:
                print(f"  - {p}")
    return 0 if manifest.get("status") in ("completed", "completed_fallback") else 1


def cmd_colab(cfg: dict, args: argparse.Namespace) -> int:
    script_path = pathlib.Path(args.script)
    raw = script_path.read_bytes()
    if len(raw) > MAX_COLAB_SCRIPT_BYTES:
        raise RuntimeError(f"Script exceeds {MAX_COLAB_SCRIPT_BYTES} bytes thin-script limit")
    payload = {
        "job_type": "colab_batch",
        "gpu_tier": args.gpu,
        "high_mem": not args.standard_mem,
        "script_content": raw.decode("utf-8"),
        "output_paths": args.output_path or [],
        "sync": True,
    }
    res = call_hub_rpc(cfg, "app_offload_run", payload, timeout=380)
    manifest = res["manifest"]
    saved = []
    if args.out:
        saved = download_artifacts(cfg, manifest, pathlib.Path(args.out))
    if args.json:
        print(json.dumps({"manifest": manifest, "saved_files": saved}, indent=2, ensure_ascii=False))
    else:
        print(
            f"Colab run {manifest['run_id']}: status={manifest['status']} gpu={manifest.get('gpu_used')} "
            f"cleaned_up={manifest.get('cleaned_up')}"
        )
        if saved:
            for p in saved:
                print(f"  - {p}")
    return 0 if manifest.get("status") == "completed" else 1


def main() -> int:
    cfg = load_config()
    ap = argparse.ArgumentParser(prog="bob-offload", description="Bob stateless cluster GPU/Colab offload CLI")
    ap.add_argument("--json", action="store_true", help="Emit JSON output")
    sub = ap.add_subparsers(dest="cmd", required=True)

    p_st = sub.add_parser("status", help="Show live cluster GPU/Colab readiness")
    p_st.set_defaults(func=cmd_status)

    p_gl = sub.add_parser("webgl", help="Run stateless hardware-GPU WebGL verification & capture screenshots/MP4")
    p_gl.add_argument("--project", default="", help="Project name or ID (auto-resolves node & preview dir)")
    p_gl.add_argument("--workspace", default="", help="Local authorized static workspace dir to preview")
    p_gl.add_argument("--source-node", default="", help="Source node label or ID (default from config)")
    p_gl.add_argument("--target", default="auto", help="Target GPU node ('auto' or node label/ID)")
    p_gl.add_argument("--entry", default="index.html", help="Entry HTML file")
    p_gl.add_argument("--width", type=int, default=1280)
    p_gl.add_argument("--height", type=int, default=720)
    p_gl.add_argument("--view", action="append", default=[], help="View spec 'name[:hash[:frames]]' (repeatable)")
    p_gl.add_argument("--no-fallback", action="store_true", help="Fail instead of CPU fallback if GPU offline")
    p_gl.add_argument("--out", default="", help="Download rendered PNGs, MP4, and manifest.json to this directory")
    p_gl.set_defaults(func=cmd_webgl)

    p_cb = sub.add_parser("colab", help="Run a <=100KB Python batch job on Google Colab GPU with auto teardown")
    p_cb.add_argument("--script", required=True, help="Local Python script path (<=100KB)")
    p_cb.add_argument("--gpu", default="T4", choices=["T4", "L4", "A100", "G4", "H100", "CPU"])
    p_cb.add_argument("--standard-mem", action="store_true")
    p_cb.add_argument("--output-path", action="append", default=[], help="Remote /content/... file to fetch")
    p_cb.add_argument("--out", default="", help="Download output files to this directory")
    p_cb.set_defaults(func=cmd_colab)

    args = ap.parse_args()
    try:
        return args.func(cfg, args)
    except Exception as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
