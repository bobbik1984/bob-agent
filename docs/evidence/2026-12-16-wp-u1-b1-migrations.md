# WP-U1-B1 · 私有库增量迁移与资源版本操作日志

2026-12-16 · Windows · rustc 1.95.0 · cargo 1.95.0 · 输入基线 `1ef4f12` · 对应[工作包](../CURRENT_STAGE.md#wp-u1)、[契约](../wiki/file-intake.md)与 [F4-U3/U4](../FEATURES.md#f4-unsorted)。

## 交付内容

- **冻结 `0001.sql`**（未修改一字节）并新增 [0002.sql](../../crates/bob-kernel/migrations/file_intake/0002.sql)（`intake_migrations`、`resources`、不可变 `resource_versions`、`version_replicas`、追加式 `intake_decisions`）与 [0003.sql](../../crates/bob-kernel/migrations/file_intake/0003.sql)（`intake_items` 不可变触发器、预落盘 `action_journal`、项目隔离 `triage_rules` 部分唯一索引）。
- 拆分实现 [file_intake.rs](../../crates/bob-kernel/src/file_intake.rs)、[migrations.rs](../../crates/bob-kernel/src/file_intake/migrations.rs) 与 [types.rs](../../crates/bob-kernel/src/file_intake/types.rs)：
  - `open_file_intake` 先对既有库执行只读预检，再在 `Immediate` 事务内校验与迁移，开启 `PRAGMA foreign_keys=ON`、`PRAGMA recursive_triggers=ON` 与 `PRAGMA busy_timeout=5000`，并用内存标准 DDL 对比（`verify_schema_invariants`）校验表、列、约束、排序规则、索引与触发器。
  - 兼容升级真实 `legacy v1` 库至 `v3` 并刷新链式校验和使旧客户端拒开；遇到未来版本（`PRAGMA user_version > 3` 或 `intake_migrations.version > 3`）时只读拒绝且不修改库文件字节。
  - 严格校验 `Exact` 副本与 `resource_versions.content_sha256` 一致、`Revoked` 终态与单调新鲜核验时间戳、`action_journal` 按意图强制状态机及不可变证据、`intake_decisions` 完整传递血缘与 `journal_id`、`undo_*` 仅补偿匹配且已提交动作、以及普通库与各导出通道零泄漏。

## 本地验证结果

所有测试均在临时目录与合成数据中离线运行，未改动真实用户库或生产环境：

| 验证命令 | 观察结果 |
| --- | --- |
| `rustfmt --edition 2021 --check crates\bob-kernel\src\file_intake.rs crates\bob-kernel\src\file_intake\types.rs crates\bob-kernel\src\file_intake\migrations.rs crates\bob-kernel\tests\file_intake.rs` | 通过（exit code 0） |
| `cargo test --locked --offline -p bob-kernel -- --test-threads=1` | 各套件汇总 141 通过，0 失败，1 忽略（子进程夹具 `child_dispatch_fixture`）；其中 [file_intake.rs](../../crates/bob-kernel/tests/file_intake.rs) 10 通过，0 失败 |
| `cargo test --locked --offline -p bob-runtime --lib inbox_triage::` | 7 通过，0 失败，204 过滤 |
| `cargo test --locked --offline -p bob-node --lib inbox_triage::file_intake_tests` | 1 通过，0 失败，67 过滤 |

## 独立评审闭环（Codex CLI `gpt-6.3-astra`）

- 以 `--sandbox read-only --effort high --ephemeral` 执行独立对抗式 Code Review（session `01a27f33-2f82-7012-a95a-474d6a0c1731`），检出 0 P0、5 P1、4 P2。
- 全部 9 项建议均已完成修复并通过上表二次回归复验：内存标准 DDL 全结构校验与更新行数校验、既有库只读预检与事务内复核、`Exact` 副本哈希一致校验、`action_journal` 意图状态机与证据不可覆盖、完整血缘链/项目一致/`journal_id`/撤回补偿校验、`PRAGMA recursive_triggers=ON` 与 `0003.sql` 补齐 `intake_items` 不可变触发器、副本 `Revoked` 终态与新鲜度约束、`triage_rules` 分项目唯一索引，以及 SQL 层制表符/换行/NUL 约束与测试加固。

## 未验范围与回退边界

- **尚未实施与验证**：`U1-B2` 真实文件流式分块复制、SHA-256 计算、取消与中断清理；`U1-B3` 桌面 Tauri 原生拖放/粘贴与批量确认 UI（并与 `attachment-upload.mjs` 入口分流）；`U1-B4` 受管目录 OS 原生无覆盖原子移动（`MoveFileExW` / `RENAME_NOREPLACE`）与磁盘占用显示；`U1-C` 中文短词检索、定位打开、崩溃自动对账与撤销；`U1-D` 断网无密钥完整试用验收与生产环境部署。
- **回退边界**：`0001.sql` 与普通业务库（`Store`/`LocalApp`）迁移、通用同步和归档导出均未改动；回退本提交仅需回滚本地私有库新增迁移与模块代码，严禁以恢复旧普通库替代私有库对账。
