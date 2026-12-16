# WP-U1 · Unsorted 离线文件安全归档、检索恢复与桌面面板（离线候选验收）

2026-12-16 · Windows · rustc 1.95.0 · cargo 1.95.0 · 输入基线 `1ed5bc6` · 对应 [工作包](../CURRENT_STAGE.md#wp-u1)、[契约](../wiki/file-intake.md) 与 [F4-U1～U4](../FEATURES.md#f4-unsorted)。

## 交付内容

- **冻结前置契约与孤立边界**：[0001.sql](../../crates/bob-kernel/migrations/file_intake/0001.sql)、[0002.sql](../../crates/bob-kernel/migrations/file_intake/0002.sql)、[0003.sql](../../crates/bob-kernel/migrations/file_intake/0003.sql) 与聊天附件链路（[DshSessions.vue](../../apps/bob-app/src/components/DshSessions.vue)、[attachment-upload.mjs](../../apps/bob-app/src/attachment-upload.mjs)）零改动。新增增量迁移 [0004.sql](../../crates/bob-kernel/migrations/file_intake/0004.sql)（`CURRENT_SCHEMA_VERSION = 4`），建立专用检索辅助表 `file_search_docs` 与崩溃恢复意图快照表 `action_execution_intents`。
- **`U1-B2 / U1-B4` 本机安全文件操作（[fs_ops.rs](../../crates/bob-kernel/src/file_intake/fs_ops.rs)）**：
  - 实现受管目录校验与云同步/重解析点拦截（拒收 `OneDrive*`、Google Drive / `My Drive`、`Dropbox`、`iCloudDrive`、`Syncthing` 同步根、环境变量指定根与占位符/联接目录；对规范化或目录读取失败统一 fail-closed）。
  - 实现 `CopyArchive` 流式分块复制（256 KiB 分块、进度回调、即时取消及防覆盖暂存清理 `OwnedStagingGuard`）、完整重算 SHA-256 核验与同卷空间检查；Windows 下采用独占句柄打开（`share_mode(0)` + `GENERIC_READ | DELETE`）并通过 `SetFileInformationByHandle`（`FileDispositionInfo` / `FileRenameInfo`, `replace_if_exists = 0`）完成句柄绑定无覆盖删档与重命名，从根本上闭合检验后路径调包窗口；Linux 下固定父目录描述符（`O_DIRECTORY | O_NOFOLLOW` + 属主与非全域可写/非粘滞位校验）并在 `SYS_RENAMEAT2(..., RENAME_NOREPLACE)` / `unlinkat` 前对 `openat(O_NOFOLLOW)` 命名文件二次核验 inode；非 Linux/macOS Unix 目标默认 fail-closed。
  - 实现同卷受管 `Unsorted` 快速移动 `fast_move_archive_file` / `fast_move_archive_file_cancellable`、`intake_item`（批次/来源/大小/摘要）防掉包绑定，以及三项本机磁盘占用统计（`compute_disk_usage` 按物理局部 `Exact` 副本真实字节去重汇总）。
- **`U1-C` 私有中文检索、崩溃对账与冲突安全撤销（[search_and_undo.rs](../../crates/bob-kernel/src/file_intake/search_and_undo.rs)、[file_intake.rs](../../crates/bob-kernel/src/file_intake.rs)）**：
  - 中文多词与有界版本号（`R07` 不误中 `R070`、支持无扩展名小数版本如 `report_V1.2`）组合检索，仅按 `version_id` 独立绑定真实收件来源，严格限制在已授权 `authorized_projects` 内；两阶段项目/用户分拣规则与冲突类别抑制。
  - `reconcile_incomplete_actions` 分阶段处理重启遗留动作：`Planned` 绝不删文件；`Staging`/`Verifying` 仅在根路径、命名规则与句柄身份均核验属实后清理暂存，否则转 `ConflictPaused`；`Committing` 按正向与撤回意图（强制核验 `FastMoveArchive` / `UndoMoveArchive` 持久化的 `source_mtime_token` 与 SHA-256）完成幂等补齐或安全暂停。
  - 事务级禁止对已完成或进行中动作重复补偿及已撤销副本重进（保留 `conflict_paused` 后的显式恢复重试），并暴露跨重启持久撤销摘要 `list_recent_undoable_actions`（含机主本机无归属归档）与搜索结果关联 `archive_action_id`。
- **`U1-B3 / U1-D` 桌面 Unsorted 收件入口与离线回归（[file_intake_commands.rs](../../apps/bob-app/src-tauri/src/file_intake_commands.rs)、[FileIntakePanel.vue](../../apps/bob-app/src/components/FileIntakePanel.vue)、[file-intake-controller.mjs](../../apps/bob-app/src/file-intake-controller.mjs)）**：
  - 通过 [InboxView.vue](../../apps/bob-app/src/views/InboxView.vue) 顶部显式模式切换接入，[home-mode.mjs](../../apps/bob-app/src/home-mode.mjs) 与 [kernel-bridge.mjs](../../apps/bob-app/src/kernel-bridge.mjs) 锁定全部 10 个 `app_file_intake_*` 命令仅在本机执行、绝不转发 Remote Home。
  - Tauri 命令层提供原子协调互斥与取消守卫（`IntakeCoordinatorState`、`BatchCancelGuard`、`ReconcileGuard`）、全量后台线程池执行（`spawn_blocking`）、非归档活跃项目目录交集鉴权、`undo_blocking` 保留 `conflict_paused` 细粒度原因码。
  - 前端控制器支持单调进度序号/字节过滤、清除推断版本标签保持 `null`、项目改派与部分提交后动态重算项目/批内同内容与同名冲突（含改名不绕过规范文件名冲突）、按 `failure_code` 分派备用路径输入或不可恢复提示，以及同步更新 [zh-CN.json](../../apps/bob-app/src/locales/zh-CN.json) / [en-US.json](../../apps/bob-app/src/locales/en-US.json) 全量词条（遵循 CSS Variables 与零装饰 emoji 约束）。

## 本地离线验证结果（最终代码修改后复跑）

所有测试均在临时目录与合成数据中离线运行，未改动真实用户库、配置、项目注册表或服务地图：

| 验证命令 | 观察结果 |
| --- | --- |
| `rustfmt --edition 2021 --check`（7 个受改 `.rs` 文件） | 通过（exit code 0） |
| `cargo test --locked --offline -p bob-kernel -- --test-threads=1` | 汇总 `143` 通过、`0` 失败、`1` 忽略（既有子进程夹具 `child_dispatch_fixture`）；其中 `lib.rs` 单元测试 `16/16` 通过（含 5 项 Codex 专项回归），[file_intake.rs 集成测试](../../crates/bob-kernel/tests/file_intake.rs) `17/17` 通过 |
| `cargo test --locked --offline -p bob-runtime --lib inbox_triage::` | `7` 通过、`0` 失败、`204` 过滤 |
| `cargo test --locked --offline -p bob-node --lib inbox_triage::file_intake_tests` | `1` 通过、`0` 失败、`67` 过滤 |
| `cargo check --offline --manifest-path apps/bob-app/src-tauri/Cargo.toml` | 通过（exit code 0），受改文件 `0` warnings |
| `node --test apps/bob-app/tests/*.test.mjs` | `320` 通过、`0` 失败；其中 [file-intake-controller.test.mjs](../../apps/bob-app/tests/file-intake-controller.test.mjs) `7` 通过、`0` 失败 |

## 独立对抗式评审闭环（Codex CLI `gpt-6.3-astra`）

- 围绕内核、Tauri 协调层与前端交互共执行 5 轮 `--sandbox read-only` 独立复核（分别覆盖内核与桌面端 Round 1–4 及最终闭环复核 Round 5）。
- 累计排查并修复的重点问题包括：
  - 句柄绑定的暂存删除与重命名防调包（Windows 使用 `SetFileInformationByHandle` `FileDispositionInfo` / `FileRenameInfo`；Linux 修复稳定版编译、`dir_fd` 固定与 `renameat2` 前源校验）；
  - `FastMoveArchive` / `UndoMoveArchive` 强制校验与持久化 `source_mtime_token`；
  - `intake_item`（批次、大小、`file://` 来源、SHA-256）防提交前篡改绑定及 `fast_move` 取消传播；
  - 事务内统一拦截重复补偿（包含省略 `replica_id` 推进、已撤销副本及 `ConflictPaused` 复起竞争），保留合法 `conflict_paused` 重试；
  - 桌面端批/对账互斥、高 DPI 拖放命中、单调进度序号、清除版本标签、部分提交后剩余项去重刷新、重分派清理旧版本重复 ID、规范文件名冲突、无归属归档跨重启持久撤销与撤销冲突分派。
- **跨平台系统语义边界说明**：Windows 下 `SetFileInformationByHandle` 在持有的独占句柄上直接完成删档与无覆盖重命名；POSIX/Linux 因内核不提供跨目录句柄删档/重命名系统调用，通过 `O_DIRECTORY | O_NOFOLLOW` 固定父目录描述符、校验证实属主与非全域可写/非粘滞位，并在 `unlinkat` / `renameat2(RENAME_NOREPLACE)` 前通过 `openat(O_NOFOLLOW)` 二次比对 inode 与后验校验尽量压缩窗口。

## 未验范围与下一步（进入试用前明确保留）

- **交互式桌面 WebView 实机冒烟未运行**：本次通过了 Tauri `cargo check` 与控制器/模板单元测试，尚未启动桌面图形窗口执行真实鼠标拖拽、OS 原生文件打开（`ShellExecuteW`）及高 DPI 多屏点击手测。
- **Linux / macOS 运行时未在本机运行**：仅完成本机 Windows Rust 测试运行与条件编译静态复核。
- **两周真实个人试用尚未开始**：`U1-D` 当前交付的是断网无密钥个人试用候选，真实准确率、误判率与打断次数统计需在后续两周实际使用中记录，再决定是否开放外部存储接入。
