# Baseline Snapshot Before `BOB-D-019` (2026-12-05)

> 目的：在推进移动端「独立主脑（Standalone） / 远端中枢（Remote Home）」模式切换（`BOB-D-019` / `WP-H1`）前，固定并核验当前全系统版本基线与回滚锚点。

---

## 1. `bob-agent-next` 主干基线与回滚锚点

- **代码基线提交**：`803d6ea`（基于 `9d3748c` 合并纳入已有未提交改动：`ActionCard.vue`、`useJarvisHome.mjs`、`en-US.json`、`zh-CN.json`、`crates/bob-node/src/jarvis.rs`、`crates/bob-node/src/orchestration.rs`、`crates/bob-runtime/src/native_harness.rs`）
- **Annotated Git Tag（回滚锚点）**：**`v1.0.2-pre-d019`**
- **前端包版本**（`apps/bob-app/package.json`）：`1.0.2`
- **VPS2 线上 `bob-online` 服务**：`bob-online.service`（`/opt/bob-online/target/release/bob-node`，文件时间 `2026-12-05 09:47 UTC`，大小 `18,705,216` bytes）
- **回滚命令**（如 `BOB-D-019` 实施期间需回到切换前状态）：
  ```bash
  git checkout v1.0.2-pre-d019
  ```

### 本轮基线验证实测结果（Windows 离线环境，2026-12-05）

| 检查范围 | 命令 | 实测结果 | 备注 |
|---|---|---|---|
| **前端单测** | `node --test apps/bob-app/tests/*.test.mjs` | **281/281 通过**（0 失败） | 含 Jarvis 主屏、虚拟浏览器、设计规范校验 |
| **`bob-runtime`** | `cargo test --offline -p bob-runtime -- --test-threads=1` | **204/204 通过**（0 失败） | 含 `native_harness.rs`、`orchestrator.rs`、`tool_bus` |
| **`bob-node`** | `cargo test --offline -p bob-node -- --test-threads=1` | **62/62 通过**（0 失败） | 含 `jarvis.rs`、`orchestration.rs` |
| **`bob-kernel`** | `cargo test --offline -p bob-kernel -- --test-threads=1` | **127 通过，0 失败，1 忽略**（21 个测试单元） | `tests/process_recovery.rs` 含 1 项条件跳过（`1/2 passed`） |
| **`bob-transport`** | `cargo test --offline -p bob-transport -- --test-threads=1` | **24/24 通过**（`lib` 7/7 + `tests/tls.rs` 17/17） | — |
| **`bob-browser`** | `cargo test --offline --workspace -- --test-threads=1` | **30 通过，1 失败** | 未改动文件 `crates/bob-browser/src/launcher.rs:644` 存在既有 Windows `#[cfg(unix)]` 断言遗漏（创建 `SingletonLock` 在 `#[cfg(unix)]` 内，校验断言在其外），保留原样未改以保证标签纯净 |

---

## 2. 联动生态与三端定位快照（2026-12-05 用户确认）

| 入口 / 仓库 | 宿主机 | 角色定位 | 当前状态与代码基线 |
|---|---|---|---|
| **`bob-online.bobbik.org`**<br>(`bob-agent-next`) | **VPS2** (`Hostinger`) | 作者个人主力工作环境、唯一工作主脑（Remote Home）与跨节点调度中枢 | 代码锚点 `v1.0.2-pre-d019`（`803d6ea`）；已配置 `gcloud`（服务账号 `vps2-admin@vm-machine-515112.iam.gserviceaccount.com`）及 `colab-compute` MCP（隔离用户 OAuth `~/.config/colab-mcp/adc.json`，实测 `SUBSCRIPTION_TIER_PRO_PLUS`，可用 `H100`/`A100`/`G4`/`L4`/`T4` GPU 及 `TPU V5E1`/`V6E1`） |
| **`ry.bobbik.org`**<br>(`bob-bot/prototype/`) | **VPS3** (`Contabo`) | 作者与家人共享的日常办公与事务跟进入口 | Git 基线 `4466103` 之上的工作区版本（已落地跨来源跟进 P0–P2、`browser.mjs` 启动超时与 `deploy-vps3.ps1` 部署加固，已发布并实测上线） |
| **`bot.bobbik.org`**<br>(`bob-bot/gateway/`) | **GCP** (`e2-micro`, `us-west1-b`) | 最简轻量生活网关 / 备用入口 | Go 单二进制 `0.4.0-life.6` |
