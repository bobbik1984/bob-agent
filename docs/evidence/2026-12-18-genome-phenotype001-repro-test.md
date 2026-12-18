# `GENOME.md` × `Phenotype-001` 独立盲测复现压力审计记录（2026-12-18）

> 状态：**审计完成 · 已将文档级缺口修补至 `GENOME.md v0.3 candidate`；当前基座尚未满足全项实机复现条件，基因图谱保持 `candidate` 直到 `0.1` 补齐前置代码并通过空白环境 `R01–R10` 全绿验收**。

## 1. 盲测条件与隔离基线

- **执行模型**：`OpenAI Codex v0.177.3`（`gpt-6.3-astra`，`reasoning effort: high`），运行于隔离空工作目录 `/tmp`（禁止一切宿主文件与环境探测）。
- **输入边界（严格脱敏盲测）**：仅提供 `docs/GENOME.md (v0.2)`、`docs/wiki/phenotype-001-reference.md` 与 `docs/COMPONENT_MAP.md` §1 摘要；**零注入**任何私人集群清单、域名、IP 或历史聊天记录。
- **核心检验问题**：将纯净 `0.1` 胚胎交由从未见过作者环境的顶级大模型，仅靠 `GENOME.md` 能否在空白设备群上无歧义重现 `Phenotype-001` 并通过 `R01–R10`？

---

## 2. `v0.2 candidate` 盲测总评与逐项结论

| 评价维度 | `v0.2` 盲测结果 | 备注 |
|---|---:|---|
| 架构愿景与安全原则完整度 | `90 / 100`、`85 / 100` | 方向、三层解剖与不变量定义扎实 |
| 工程契约与空白引导明确度 | `35 / 100`、`25 / 100` | 缺引导序、信任握手、任务信封与表型 Schema |
| 自动化复现验收能力 | `20 / 100` | 仅靠原理文本无法自动证明复现一致 |
| **`R01–R10` 逐项基线分布** | **`0 PASS` / `4 PARTIAL` / `6 FAIL`** | 说明光有好思路，10 个模型仍会造出 10 套互不兼容的实现 |

| 编号 | 盲测结论 | 暴露出的关键阻断点 | 归类与本轮处置 |
|---|---|---|---|
| **R01** 单机独立成立 | `FAIL` | BYOK 与无网语义未分清；缺最小安全模式启动证明 | **文档+代码**：`GENOME §01` 已拆分 3 态并补充 `R01.a–d`；安全模式启动入口待 `0.1` 实现 |
| **R02** Home 与公网三分流 | `PARTIAL` | 缺 Owner 创世、TLS 终止后客户端身份边界、次云节点暴露范围 | **文档为主+代码**：`GENOME §00/§04.1/§05.2` 已补四路径矩阵与默认拒绝；端到端鉴权待复验 |
| **R03** Mesh 与断代理生存 | `FAIL` | 控制面引导自举循环；路径状态与 `request_id` 重试未打通 | **文档+代码**：`GENOME §05.1/§05.3` 已补控制面独立入口与状态机；跨路径对账机待 `P0` 实现 |
| **R04** 移动主脑切换 | `FAIL` | 原生认证与迁移状态机未闭环；缺归档白名单与 iOS 验证口径 | **代码为主+文档**：`GENOME §04.2` 已锁定 8 态迁移与白名单；原生认证/Outbox 对账与 PWA 待闭环 |
| **R05** ModelHub 与多脑编排 | `FAIL` | 缺动态目录 Schema、三方权威划分、1/2 模型映射与质证结构 | **代码+文档**：`GENOME §06` 已锁定目录字段、三权威与质证产出结构；分发/校准引擎待 `P1` 实现 |
| **R06** Harness 与权限隔离 | `PARTIAL` | 缺适配器统一能力矩阵；缺 L3 `full_auto` 不透传 L1/L2 的交集公式 | **文档+回归**：`GENOME §07.2` 已补能力矩阵与 6 因子交集公式；需补越权负向回归 |
| **R07** 异构 GPU 与云资源回收 | `FAIL` | 云端 GPU 创建后控制面崩溃易产生持续计费的“孤儿主机” | **代码核心缺口**：`GENOME §07.3` 已定义预留/生命周期；需 `P1` 资源账本与孤儿回收守护 |
| **R08** 冷热同步与 SSOT | `PARTIAL` | 缺热同步禁入清单（SQLite/Vault）、工程 Manifest 与安全修剪门禁 | **文档+守卫**：`GENOME §08` 已补分层表、Manifest 与 5 合 1 修剪硬门禁；执行守卫待补 |
| **R09** 云浏览器与参谋门禁 | `PARTIAL` | 缺 3 端接管状态机、全通道防泄漏边界与外部参谋最小拒绝集 | **文档+验证**：`GENOME §09` 已锁定接管 8 态与 MCP 拒绝集；需补跨节点接管与负向回归 |
| **R10** 自生长与表型保留升级 | `FAIL` | 缺可执行 `Phenotype` Schema、升级兼容事务与 30 天凋亡规则 | **代码核心缺口**：`GENOME §10.1` + `phenotype-001-reference` 已冻结 `bob.phenotype/v1`；需建 `Phenotype Engine` |

---

## 3. 本轮已完成修复（文档契约层面：`GENOME v0.2` → `v0.3 candidate`）

已立刻将盲测发现的 **12 项文档与协议盲区**补全至 [GENOME.md](../GENOME.md) 与 [phenotype-001-reference.md](../wiki/phenotype-001-reference.md)：
1. 新增 `§00 Bootstrap Protocol`（`B00`–`B14` 幂等引导 DAG + 必须由人输入的外部前置列表）；
2. 新增 `§03.1` 标准化环境只读探针 YAML Schema 与 `Capability discovered ≠ Capability authorized`；
3. 新增 `§04.1` Owner/Home/Worker 9 步信任握手与 `home_epoch` 防止旧主权夺权；
4. 新增 `§04.2` `Standalone ↔ Remote Home` 状态机、零密钥归档白名单与 `intent_outbox` 字段；
5. 补全 `§05` 四平面网络边界、反代五类路径鉴权矩阵、`PathState`/`DeviceState` 聚合及断代理检查矩阵；
6. 补全 `§06` ModelHub 三方权威分离、单/多模型退化规则与背靠背质证最小输出结构；
7. 补全 `§07` 跨节点任务/回执信封、`有效权限 = 六层交集` 公式与云端 GPU 8 态回收生命周期；
8. 补全 `§08` 冷热数据禁用清单、工程级 Manifest 与“五条件全满方可修剪”门禁；
9. 补全 `§09` 浏览器接管 8 态、全通道敏感隔离范围与外部参谋 MCP `scopes/deny` 列表；
10. 补全 `§10.1–§10.2` `bob.phenotype/v1` 机器可读 Schema、四层敏感剥离表、幂等重放规则与标准化验收证据格式，并在 `phenotype-001-reference.md` 补全全部 12 项遗漏断言（`R01.a`～`R10.c`）。

---

## 4. 晋升 `accepted` 之前必须在 `0.1` 源码补齐的真实前置（不能靠写文档绕过）

依据本次盲测，仅完善文档无法让 `Phenotype-001` 自动落地；从 `candidate` 真正晋升为合格可复现蓝图，必须按 **`G0` → `G7`** 在 `bob-agent-next` 源码完成以下决定性工程：
1. **最优先 4 项基干（`G0–G3` / `P0–P1`）**：
   - `Bootstrap + 可信设备注册/吊销引擎`（含 `home_epoch` 与 9 步握手，串联既有 `onboarding.rs`）；
   - `跨节点任务信封与持久化副作用对账账本`（含 `revision` CAS、`Dispatching` 意图态与解除 `jarvis.rs:932` 锁内抢占）；
   - `最小安全模式 + 全局变更事务`（脱离外围扩展独立启动与失败回滚）；
   - `Phenotype Engine`（`Parse / Validate / Discover / Plan / Approve / Apply / Verify / Rollback / Export`）与 `bob.phenotype/v1` 解析执行器。
2. **表型完整闭环套件（`G4–G7` / `P1–P2`）**：
   - `ModelHub 动态目录分发与多脑质证状态机`、`Mobile 模式切换与 Native Auth 闭环`、`云 GPU 资源账本与孤儿回收守护`、`冷热 Manifest 防错删守卫`，以及覆盖 13 类故障注入的 **`R01–R10` 独立复现验证套件**（严禁以 `BLOCKED`/`NOT_RUN` 替代实测）。
