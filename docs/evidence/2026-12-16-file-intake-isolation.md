# WP-U1-A · 私有收件隔离回归

2026-12-16 · Windows · rustc 1.95.0 · cargo 1.95.0 · 输入基线 `a77912d` 与本次 Rust/SQL 变更。对应[工作包](../CURRENT_STAGE.md#wp-u1)和 [F4-U3](../FEATURES.md#f4-unsorted)。

## 已检查

仅使用临时目录和合成元数据，测试结束自动回收。没有读取真实图纸或用户数据库。缓存审计 `write_performed: false`，Cargo 中间产物在仓库外。

| 操作 | 结果 |
| --- | --- |
| `cargo test --locked --offline -p bob-kernel --quiet -- --test-threads=1` | 各套件汇总 136 通过，0 失败，1 个子进程夹具由恢复测试单独调用。含 5 个文件收件测试 |
| `cargo test --locked --offline -p bob-node --lib inbox_triage::file_intake_tests` | 1 通过，0 失败，67 过滤。构建依赖 bob-browser 报两条既有 pid 未使用警告 |
| `cargo test --locked --offline -p bob-runtime --lib inbox_triage::` | 7 通过，0 失败，204 过滤 |
| `rustfmt --check --edition 2021` | 三个新 Rust 文件通过 |

节点和运行时的实际测试输出摘要如下。

```text
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 67 filtered out; finished in 0.14s
test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 204 filtered out; finished in 0.00s
```

## 可复验的行为

- [内核测试](../../crates/bob-kernel/tests/file_intake.rs) 同批使用三个独立 ID，覆盖相同 SHA-256 不同来源和同名不同摘要。关闭重开后保留原条目。原请求重放不重复插入，复用 ID 改摘要或改项目失败。项目冲突不自动绑定，手选与未选可分别持久化。
- 普通应用单独启动不生成私有文件。不同所有者、既有无关表、损坏的迁移校验值、非法元数据和包含上级跳转的目录被拒绝。错误显示与调试文本不回显测试标记。
- 普通库独立连接观察到收件前后 `PRAGMA data_version` 不变。使用普通文字和图片作阳性对照。普通收集、图片关联、FTS、实体关系、自动记忆上下文、两种同步导出和本机归档均未发现私有标记。通用索引覆盖已有索引和普通图片写入后的重建。
- [节点测试](../../crates/bob-node/src/inbox_triage/file_intake_tests.rs) 只存在文件条目时，真实草案入口返回 empty，已实施检查返回 0，无凭据访问。混入普通收件后，使用实际提示构造函数和注入的假模型，分别触发三次候选调用。普通文本出现，文件 ID、批次、文件名、来源、路径、项目和摘要均未出现。没有调用真实模型或读取项目工作区作为证据。

## 未验范围与回退

F4-U3 的元数据路径通过本机测试。未验证桌面拖入、真实文件内容、OCR、系统日志采集、生产目录的同步属性、跨平台文件操作、真机同步或线上服务。哈希由合成样本提供。U1-B 接入后应以真实临时文件重跑隔离用例，并核对目录、源对象、摘要和日志。注册表合并与门户修正单独跟踪。

回退时撤回本次代码及配套状态更新，保留 BOB-D-022 契约。没有普通库迁移或生产数据回滚步骤。保留可能存在的私有库，禁止通过恢复旧普通库来撤销收件。
