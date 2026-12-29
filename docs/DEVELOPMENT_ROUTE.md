# Bob — Development Route

> 长期阶段与退出门（Exit Gate）。当前基线与活跃施工项唯一见 [CURRENT_STAGE](CURRENT_STAGE.md)。阶段编号 `BP#` 不复用前身项目的 Phase 编号；里程碑不代表工期承诺，实测证据与回退贯穿每个阶段。

## 阶段总览（`BP0` → `BP7`）

```mermaid
flowchart LR
    BP0["BP0 真相与保护"] --> BP1["BP1 架构定案"]
    BP1 --> BP2["BP2 骨架与契约"]
    BP2 --> BP3["BP3 个人环境 MVP"]
    BP3 --> BP4["BP4 Work 与 Harness"]
    BP4 --> BP5["BP5 迁移与旧系统退役"]
    BP3 --> BP6["BP6 开源通用化"]
    BP5 --> BP6
    BP6 --> BP7["BP7 iOS 与扩展"]
```

| 阶段 | 目标 | 核心退出门（Exit Gate） | 当前状态 |
|---|---|---|---|
| **BP0 真相与保护** | 盘点前身项目并固定备份 | 旧仓库 refs、未提交改动与 worktree 均有校验副本，列出 `unknown` | **已完成** |
| **BP1 架构定案** | 确定单内核语义、所有权、连接与威胁模型 | `BOB-D-005` / `D-006`、实体对齐与 `WP-03` 威胁模型通过审阅 | **已完成** |
| **BP2 骨架与契约** | `bob-kernel` / `bob-transport` / Tauri 壳与契约测试 | 桌面/Android 骨架、Schema 一致性与外置编译隔离就位 | **已完成** |
| **BP3 个人环境 MVP** | 任一实例独立 BYOK 对话/捕获 + 手机与 PC 接续 | F1、F2、F3、F4 本地闭环与核心断线/重复防线验证；部分真机终验持续推进 | **核心上线，真机收尾** |
| **BP4 Work 与 Harness** | 事项晋升 Work；项目胶囊 + 多 Harness 接入 + 跨节点互借与多参谋长总线 | F5/F6、`BOB-D-010/013/017`：胶囊注入、多工具发现/续聊/取消/策略隔离与主权审批闭环 | **主力已上线，长尾矩阵收尾** |
| **BP5 迁移与旧系统退役** | 旧 App `0.9.x` 与旧 Online 数据迁移、旧入口逐项退役 | 迁移可读回可回退、旧版只读可查、获用户退役确认 | **仅只读导入，待退役确认** |
| **BP6 开源通用化** | 第三方可安装、配置并安全升级 | `LICENSE` 与依赖审计、彻底去个人化（`BOB-D-007`）、默认连接、安装器与升级保留数据 | **规划中（`WP-E3` 前置对齐）** |
| **BP7 iOS 与扩展** | iOS 形态稳定化与扩展协议第二实现 | 主屏幕 PWA + APNs 推送稳定，按真实需求评估原生包与窄接口第二实现 | **PWA 路线已立，按需推进** |

---

## `S0` → `S4` 与过渡期整合基线

- **核心底座已收敛（2026-10-31 首版上线，见 [S0–S4 验证报告](evidence/2026-10-31-s0-s4-bob-online-verification.md)）**：完成凭据脱敏与先验后合并（`S0`）、原位升级 Work 与退避轮询（`S1`）、Online 兼容续聊与审阅（`S2`）、`bob-runtime` / `bob-node` 单一内核托管同一 Vue 3 前端（`S3/S4`）。
- **不变的整合原则**：旧 App 的个人助理与旧 Online 的开发治理合入同一纯 Rust 内核；过渡期只读导入旧平台记录，严禁双写。独立原型实验室 `bob-bot` 按 `BOB-D-015` 保持分库独立演进，仅迁移已验证成熟的产品模式。

---

## `BOB-D-015` 统一收敛里程碑：`WP-J1` → `WP-J6`（已交付底座）

依据 [DECISIONS](DECISIONS.md) `BOB-D-015`，评价优先面向不同层级的完整使用闭环，已交付 6 个垂直工作包：

```mermaid
flowchart LR
    WPJ1["WP-J1 异步底座与<br/>BobNativeHarness 流式主脑"] --> WPJ2["WP-J2 Siri 彩色球 +<br/>手机桌面小组件主界面"]
    WPJ2 --> WPJ3["WP-J3 沙箱 iframe<br/>无 Node 3 分钟试用自改造"]
    WPJ3 --> WPJ4["WP-J4 时间调度 / Routine /<br/>做梦晨报与多端推送（L1）"]
    WPJ4 --> WPJ5["WP-J5 bob-browser CDP 与<br/>手机虚拟窗口接力"]
    WPJ5 --> WPJ6["WP-J6 我的电脑工作台与<br/>V1→V2 批注对照（L2/L3）"]
```

| 工作包 | 层级目标与交付内容 | 状态与依据 |
|---|---|---|
| **WP-J1** | `bob-node` 升级 `tokio + axum`；纯 Rust `BobNativeHarness` + `Bob Tool Bus` + `$10`/月花费上限 | **代码与门禁已交付**（[验证回执](evidence/2026-11-11-wp-j1-j6-jarvis-convergence-verification.md)） |
| **WP-J2** | Jarvis 单一交流窗口：流体水滴 `<JarvisOrb />` + `<JarvisWidgetGrid />` + L1/L2/L3 渐进降噪 | **代码与线上已交付**；手机端真机验收待合流复核 |
| **WP-J3** | 无凭据 `<iframe sandbox>` 小组件 + 持久化 3 分钟试用（保留/撤销与 5 版自动回退） | **代码与门禁已交付**；真模型体验打磨并入 `WP-E1.4` |
| **WP-J4** | 统一时间对象、Routine 试运行与 `Draft`、五阶段做梦 + 晨报 + 四档主动关心、Web Push / Android / 微信桥 | **代码与门禁已交付**；真实终端推送与日常连续验收持续跟踪 |
| **WP-J5** | `bob-browser` crate（CDP 无障碍树 + iframe/Shadow DOM）+ `<VirtualBrowserModal />` 接管 | **本地 CDP 通过**；常驻节点 3～5 办公站点 390px 接管并入 `WP-E1.1` |
| **WP-J6** | 桌面端挂载同源主脑与授权目录 Tool、`V1→V2` 批注对照修改、单 VPS 部署脚本 | **代码与门禁已交付**；多端端到端实景闭环持续演进 |

---

## `BOB-D-017` 远程优先与可插拔多参谋长总线：`WP-C1`（2026-11-16）

依据 [DECISIONS](DECISIONS.md) `BOB-D-017`：
- **去 `X1C` 单点依赖（Peer-Terminal Model）**：各常驻与桌面设备平等挂载 `~/work/common/`（Syncthing SSOT，含 `project_registry.yaml` 与 `chief_briefing.py`）与独立 `~/work/code/*` Git 仓库；
- **多参谋长平权协作与零锁定退订**：`bob-online` 主助理、外部 `grok_bot` / `meta_muse` 等无状态参谋长通过 `/api/bot/v1/mcp` 共用 `bob_briefing` → `bob_order_submit` → `bob-online` 唯一主权审批卡（`pending_approval`） → `bob_orders` 回执流转；撤销任一外部席位 `revoked: true` 即刻下线，历史指令与成果回执零丢失。

---

## `BOB-D-016` 系统性进化路线：`WP-E1` → `WP-E4`（当前主航道）

在已交付底座之上，按以下 4 个波次推动“白领日常丝滑可用、三路径 90 秒开箱、开放零 Node 扩展生态”：

```mermaid
flowchart LR
    WPE1["WP-E1 实景闭环与<br/>快慢双模 + 记忆连续性"] --> WPE2["WP-E2 白领办公文档与<br/>高频 IM 触达"]
    WPE2 --> WPE3["WP-E3 预编译镜像与<br/>三路径傻瓜安装"]
    WPE3 --> WPE4["WP-E4 MCP 客户端与<br/>QuickJS 插件生态"]
```

| 阶段工作包 | 核心目标 | 退出门（Exit Gate） |
|---|---|---|
| **WP-E1 实景闭环、快慢双模、开箱与记忆连续性** | 本地已交付：`Resident Clerk + Async Worker`、`OnboardingWizard`、UTC+8 ISO 日期守卫、`WP-E1-M` 长期记忆/阶段摘要/历史召回/逐问题覆盖、`project_registry.yaml` SSOT 与 `/opt` 后台隔离。剩余线上门禁：常驻节点 Chromium 390px 真实办公站点接管、`WP-E1.4` 商业 LLM 小组件试用调优与 Android 真机终验 | 至少 3 个真实办公站点接管+Cookie 重启保活+Routine 复跑实测通过；主助理连续性与长期记忆在桌面/手机端获得用户视觉与真机终验 |
| **WP-E2 白领办公文档深度处理与高频 IM 触达** | `BobNativeHarness` 内置纯 Rust 解析与生成 **`.pdf` / `.xlsx` / `.docx` / `.csv`** 并直通 `V1→V2` 批注审阅；落地标准化 `ChannelAdapter`（飞书 / Telegram / 微信桥增强） | 任意办公文件解析与格式化产出可下载、可批注产出 V2；IM 触发任务与 `Draft`/接管链接闭环通过 |
| **WP-E3 零门槛三路径部署与桌面扫码直连** | CI 发布含 Chromium 与 `fonts-noto-cjk` 的多架构预编译镜像与静态二进制；90 秒一键交互引导脚本与 1Panel/CasaOS/NAS 模板；桌面托盘首次 3 步向导与手机扫码直连 | 空白轻量服务器 90 秒零编译启动 HTTPS 节点；Windows 桌面端零配置文件完成 Key + 授权目录 + 手机扫码 |
| **WP-E4 MCP 连接器客户端与 QuickJS 插件体系** | 纯 Rust MCP Streamable HTTP 客户端 + OAuth 2.1 令牌保险箱（写操作默认 `SideEffect`）；内嵌 `rquickjs`（16MB/500ms）执行 `.bobpkg` 微应用，界面统一为「能力目录」 | 成功连接至少 2 个外部 OAuth/HTTPS MCP 服务；`rquickjs` 小组件运行稳定且超时/错误 3 分钟自动回退；全程零外部 Node.js 依赖 |

---

## 文件收件演进（BOB-D-022）

在 F4 下渐进交付，保留 WP-E2 至 WP-E4 的既有依赖。首轮以[本机离线验收](CURRENT_STAGE.md#wp-u1)为界，不依赖云端或模型。候选通过后单独进行两周真实试用，以找回准确性、操作负担和文件安全决定是否扩大范围。

下一步先验证一个获准存储目标的单向投递、核验、撤权和断开原路径后的独立目录恢复，再开放手机端获准清单、版本批注与可追溯交付记录。用第二个存储端验证可替换性，再开放受限规则包、外部工具和行业扩展。任一扩展卸载后本机收件与查找仍应可用。

---

## 个人秘书信息闭环主线：`WP-P1`（BOB-D-025 · 继承 `WP-U1`，近期最高优先级）

依据 [DECISIONS](DECISIONS.md#bob-d-025) 与新版 [PROJECT_VISION](PROJECT_VISION.md)，近期开发以**“先把第一个用户的真实日常服务好”**为唯一驱动，暂缓外部招募与四周商业对照扩张，以 **`WP-P1`（继承 `WP-U1` 既有实现与验收记录）** 串联「低阻力信息获得 → 分域授权与统一检索 → 四类真实日常场景闭环」：

| 阶段工作包 | 核心目标 | 退出门（Exit Gate） |
|---|---|---|
| **WP-P1.0** | 愿景归并、职业操守写入与主线收敛 | 权威文档（Vision / Genome / Architecture / Route / Current Stage / Todo / Decisions）完成统一归并，保留既有验收与 `GENOME candidate` 门禁 |
| **WP-P1.1** | 完成既有 `U1-D` 桌面交互冒烟与本人真实试用 | 以商业项目报价/修订稿与设计参考图素材跑通 `WP-U1`，记录收件摩擦、找回准确度与信任边界问题清单 |
| **WP-P1.2** | 分域隔离、Pre-LLM 统一授权检索与出处/撤销闭环 | 坚守 `BOB-D-022` 隔离，补齐非记忆文档作用域过滤与 Top-K `readers` 优化，检索结果可追溯原件并在撤权后阻断调用/缓存/重试 |
| **WP-P1.3** | 持续委托收件与指定工作目录增量整理 | 对显式授权目录与收集来源按约定增量纳管新版本，回答“看到哪些、漏了哪几天、为何未更新” |
| **WP-P1.4** | Android 低阻力信息入口（系统分享 + 专属收藏 + 授权日历） | 复用现有 `bob-app` 前端与轻量原生 Kotlin 插件，支持跨应用分享直投且绝不通过盲扫截屏绕过私人通信默认禁入 |
| **WP-P1.5** | 模糊视觉线索检索与业务版本关联 | 在获准云/本地策略下支持凭模糊外观描述找回设计参考图，并串联同品牌/同项目多版报价修订与确认态 |
| **WP-P1.6** | 四个真实日常场景端到端验收 | 设计参考找回对比、品牌免租条件版本核对与内外隔离起草、行程票据与盲区诚实提示、跨设备 PDF/Excel 差异核对四场景全部跑通 |

待 `WP-P1` 跑通“收得省事、找得回来、用得放心”后，再按实际使用痛点推进手机原生执行（Android Pilot）、主动跟进及 `WP-E2`～`WP-E4` / `BOB-D-024` 后续波次。

## 长尾退出门约束摘要（`BP4` / 外部工具 / 收集箱）

- **单设备多 Harness 入口（`BP4-06/07`）**：设备身份与多访问路径（公网 / Tailscale）分离探测，遵循 [BOB-D-013](DECISIONS.md) 原生持久接口优先策略；工具启停策略与历史只读严格分离，未收到节点回执不标全部停用。
- **单一收集箱与每日分拣（`BOB-D-014`）**：`Capture -> Inbox -> Daily Review Card` 确认后才落盘项目 `todo.md` / 日程 / 笔记，离线 PC 工作区诚实展示 `Waiting for PC`。
- **完整日常历史变更记录**：2026-10-31 至 2026-11-15 细粒度阶段演进已归档至 [历史阶段归档](evidence/2026-11-17-historical-stage-archive-oct31-nov15.md)，用户可见版本变更见 [CHANGELOG](CHANGELOG.md)。

---

## 幕僚长与自进化演进轨道：`BOB-D-024` + `GENOME`（`P0` → `P4`）

在既有 `WP-J1`–`J6` / `BP4` / `WP-E1` 底座之上，以 **`0.1` 不可自毁胚胎 + [GENOME.md](GENOME.md) 基因图谱** 为候选主轴，经双模型评审及 [`Phenotype-001` 独立盲测审计](evidence/2026-12-18-genome-phenotype001-repro-test.md)（`v0.2` 盲测 `0 PASS / 4 PARTIAL / 6 FAIL` → 已修补契约至 `v0.3 candidate`）收口，须先在 `0.1` 源码补齐 `G0–G7` 前置基础设施并通过 `R01–R10` 洁净复现，方可转正基础愿景（详细设计见 [wiki/chief-of-staff-evolution.md](wiki/chief-of-staff-evolution.md) 与 [参考表型 `Phenotype-001`](wiki/phenotype-001-reference.md)）：

| 阶段 | 核心改造域 | 核心退出门（Exit Gate） |
|---|---|---|
| **P0 · 脑干加固与可靠执行（地基）** | 持久化防清库/`revision` CAS/`Dispatching` 意图态、解除 `jarvis.rs:932` 锁内 IO 与主对话误截流、双轴恢复与 `Check-Before-Retry`、三类确定性 `VerificationSpec` 与 `VerificationUnproven`、外部工单单向隔离 | 重启/并发轮询零丢更新与零重派；后台任务期主对话自由问答不被误塞；无客观证据绝不虚报 `dod_satisfied`；外部自动化待办不再污染个人日历 |
| **P1 · 弹性多脑编排与风险主窗** | 1 模型切分 ↔ 2+ 模型异构三层参谋部（含实绩档案）、显式目标续接、风险优先全局胶囊、Webhook 进 Vault 与动态静默通知闭环（Discord 可选解耦） | 胶囊一眼定位临期/待决定/待核实事项；仅在逼近最晚安全介入时间或真需决策时打扰；多脑无需繁琐手动切换 |
| **P2 · `GENOME` 落地、表型自生长与持续跟进** | 迁出膨胀型历史步骤后落盘基础设施只读探针、表型意图叠加层（Anti-Fork-Hell）、痛点驱动生长/30 天凋亡引擎，以及 Watchlist 策略与接入边界声明 | 上游胚胎升级可重放用户表型零冲突重构；基建配方不暴露端口/凭据且支持安全模式一秒回退；Watchlist 跟踪至结案或超时 |
| **P3 · 持续世界模型与负空间巡逻（Goals）** | 目标/承诺/依赖图、巡逻“没人负责的负空间”风险预警、可覆盖的优先级解释与附带异议/不确定项的决策包 | 提前识别真实影响目标的遗漏/延误/图纸冲突并给出可核验依据 |
| **P4 · 主理人判例法与跨年组织复利** | 显式偏好管理＋「当时认知/理由/预期/现实」判例沉淀与一键撤销；上游 CI 跑通多模型读取 `GENOME.md` 从零发育参考表型（含 `Phenotype-001` 可复现验证） | 同类事项随信任自动流转、决策误差持续收敛；任何强 LLM 凭基因图谱即可复现完整肌体 |
