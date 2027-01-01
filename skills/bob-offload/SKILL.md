---
name: bob-offload
version: 2.0.0
description: Unified stateless cluster compute & GPU offload CLI for Bob nodes — dispatch hardware-GPU WebGL verification, Blender Cycles/OptiX rendering & GLB export, Godot 4.x scene screenshots & FPS profiling, and Google Colab GPU batch jobs through Bob Home without OneDrive sync or hardcoded node credentials.
---

# Bob Unified Cluster Compute & GPU Offload (`bob-offload` v2.0.0)

Use `bob-offload` from **any** Bob work node (`VPS3`, `VPS2`, `X1T`, `X1C`, etc.) whenever a task needs real hardware GPU rendering, 3D modeling/export, game engine verification, or heavy batch compute. Never rely on slow CPU software renderers (SwiftShader / llvmpipe) for final FPS or visual verification, and never use legacy OneDrive asset syncing.

## Unified Commands

### 1. Check live cluster GPU, Blender, Godot, and Colab readiness
```bash
bob-offload status
```
Auto-discovers online nodes, GPUs, installed Blender/Godot versions (even outside default SSH `PATH`), and recommended targets (`webgl`, `blender`, `godot`, `batch`).

### 2. WebGL hardware-GPU verification (screenshots + MP4 + FPS)
```bash
bob-offload webgl \
  --project urban_commons \
  --view "lunch:#mode=lunch:16" \
  --view "operations:#mode=operations:0" \
  --out ./previews/webgl
```

### 3. Blender GPU render, Python build script, or GLB export (replaces legacy `blender-gpu-worker`)
```bash
# Render .blend frame(s) with automatic Cycles OptiX/CUDA GPU activation
bob-offload blender \
  --project urban_commons \
  --blend assets/chair.blend \
  --frames 1 --samples 64 --width 1280 --height 720 \
  --out ./.local/blender-out

# Run a Blender Python script on GPU node (writes deliverables into os.environ["BOB_OUT_DIR"])
bob-offload blender \
  --project urban_commons \
  --mode script \
  --script ./scripts/build_and_render.py \
  --out ./.local/blender-out

# Export .glb from a .blend file
bob-offload blender \
  --project urban_commons \
  --mode export_glb \
  --blend assets/chair.blend \
  --export-name chair.glb \
  --out ./.local/blender-out
```

### 4. Godot 4.x scene run, viewport screenshots, and FPS profiling
```bash
# Run built-in FPS + viewport screenshot probe (auto-detects project.godot or godot/project.godot)
bob-offload godot \
  --project urban_commons \
  --scene res://scenes/main.tscn \
  --warmup-frames 20 --sample-frames 60 --captures 2 \
  --out ./.local/godot-out

# Run a custom project GDScript (writes PNG/JSON deliverables into OS.get_environment("BOB_OUT_DIR"))
bob-offload godot \
  --project urban_commons \
  --script res://tools/verify_scene.gd \
  --out ./.local/godot-out
```

### 5. Google Colab GPU batch job (auto per-session teardown)
```bash
bob-offload colab --script ./train.py --gpu T4 --output-path /content/out.png --out ./colab-out
```

## Security & Operational Guarantees
- **Explicit worker authorization & sanitized environment**: Paired nodes only execute remote Blender/Godot worker jobs when explicitly enabled via `<data_dir>/compute_worker_policy.json` (or `BOB_ALLOW_PAIRED_COMPUTE_WORKERS=1`); worker subprocesses run with a cleared, strictly allowlisted environment (no API keys or auth tokens inherited).
- **Stateless & secret-filtered**: Workspaces are transferred via ephemeral 32-hex nonce-guarded gzip bundles using a best-effort denylist that excludes `.git/`, dotfiles, `.env*`, `.ssh/`, `secrets/`, credential/token/private-key files, and SQLite databases/sidecars (keep sensitive secrets outside project workspaces). Worker temp directories are wiped and verified (`cleaned_up=true`) after every run.
- **Honest hardware reporting**: `is_hardware_gpu`, `fps_valid`, and `visual_verified` are computed from actual verified execution (`CYCLES` + active GPU device, or Godot `RenderingServer.frame_post_draw` captures & real video adapter), never inflated on CPU/headless fallbacks or export-only tasks.
- **Single Source of Truth**: This skill is centrally versioned in `bob-agent-next/skills/bob-offload/SKILL.md` and synchronized across all Bob nodes via `scripts/sync-bob-skills.py`.
