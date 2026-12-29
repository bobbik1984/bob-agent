# Bob — Current Stage（1.0.2 施工与交接合同）

> **当前基线（2026-12-29）**：分支 `main` / `1.0.2`，最新主干提交 `84d96ba`（在 `a877bb2` 之上已合入登机牌 Wallet 扫码布局 `7e1a002`、流式会话归档压缩与节点存储管家 `0060124`、原生 Grok CLI 适配与探测超时容错 `a0d60e7`/`84d96ba`；此前已合入 `WP-J1`～`WP-J6`、`WP-E1`、`BOB-D-017`～`023`、`WP-U1` 离线候选、Phase 1–4 复验能力与 `BP6` 审计）。
> **当前唯一近期产品开发主线（`BOB-D-025`）**：回归“先把第一个用户的真实日常服务好”，正式确立 **`WP-P1`（个人信息获得、检索与使用，继承 `WP-U1` 既有实现与验收记录）**，**延后外部用户招募与 4 周商业化对照试验（§2.7 Phase 3）**；已有线上维护、安全修复与独立专业工具（`bob-pilot` / `ai-forum` / `bob-bot` 原型与网关）按各自边界推进，不另建第二套个人助理主脑。**`BOB-D-024` 与 [GENOME.md](GENOME.md) (`v0.3 candidate`) 仍严守「必须通过 `0.1` + 基因图谱完整复现 `Phenotype-001` 方晋升 `accepted`」门禁**（详见 [复现盲测审计](evidence/2026-12-18-genome-phenotype001-repro-test.md) 与 [演化计划](wiki/chief-of-staff-evolution.md)）。
> 2026-10-31 至 2026-11-17 逐日历史流水、发布哈希与回退细节已完整归档至 [历史阶段归档（2026-10-31～2026-11-17）](evidence/2026-11-17-historical-stage-archive-oct31-nov15.md) 与 [2026-10-29 历史归档](evidence/2026-10-29-historical-stage-log.md)。

---

## 1. 当前基线与已交付版图（截至 2026-12-15，代码基线 `c76355f`）

| 能力域 / 阶段 | 已交付能力与验证范围 | 权威回执与未验边界 |
|---|---|---|
| **BP0–BP3 / S0–S4 统一内核与常开节点** | `bob-kernel` + `bob-transport` + `bob-runtime` + `bob-node` 单一 Rust 内核；SQLite 迁移 `0001`–`0014`、Outbox 懒式发送/对账、Web 与 Tauri 桌面/Android 共用前端；常开 `bob-online` 服务部署及只读幂等导入 | [S0–S4 验证报告](evidence/2026-10-31-s0-s4-bob-online-verification.md)；跨公网真机重连与旧系统 BP5 退役仍待确认 |
| **BOB-D-015（`WP-J1`～`WP-J6`）Jarvis 主助理与自扩展** | `BobNativeHarness` SSE 流式 ReAct + `$10`/月上限 + `BobToolBus`；水滴 `<JarvisOrb />` + `<JarvisWidgetGrid />`；无 Node 3 分钟试用沙箱小组件（5 版回退）；Routine/待批草稿/五阶段做梦/晨报/VAPID Web Push；`bob-browser` CDP `<VirtualBrowserModal />`；PC 获准目录工具与 `V1→V2` `<ArtifactRevisionReview />` | [WP-J1～WP-J6 验证回执](evidence/2026-11-11-wp-j1-j6-jarvis-convergence-verification.md)；常驻节点真实办公站点接管与真机终验并入 `WP-E1` |
| **WP-E1 本地底座（`WP-E1.1`～`E1.6`）** | `Resident Clerk + Async Worker` 快慢双模分流 + `StepLedger`；10 家模型预设对齐；CSPRNG 6 位初始配对码（已有网关外部认证节点保留原密码直登）；UTC+8 ISO 日期解析与防三年偏移门禁；同会话有界续聊、CAS `schedule_update`、失败幂等回告与个人事务自动刷新 | [WP-E1 验证回执](evidence/2026-11-14-wp-e1-systemic-evolution-verification.md)、[主助理连续性证据](evidence/2026-11-17-main-agent-continuity.md)；浏览器视觉细节与真机 APK 用户验收待执行 |
| **WP-E1-M 长期记忆与多问题覆盖** | 近期 24 条消息窗口、带来源/作用域（`conversation`/`project`/`global`）持久记忆、CAS 纠正与事务内遗忘边界、16 条新消息阶段摘要游标、相关历史自动召回、逐问题持久化清单与受限补核对、审批期间遗忘失效；258 项回归与 Gemini/DeepSeek 真实对话验证通过 | [长期连续性证据](evidence/2026-11-17-assistant-memory.md)；本轮未打包 APK，浏览器/手机用户终验、离线副本同步、专门编辑 UI 与逐行增量索引待补 |
| **BOB-D-017（`WP-C1`）去 `X1C` 远程底座与多参谋长总线** | `~/work` 七分区与 `chief_briefing.py` 跨节点脱敏态势聚合（无 `X1C` 在线依赖）；`chief_service.rs` 扩展 `bob_briefing` / `bob_order_submit` / `bob_orders` 并入 Jarvis `pending_approval` 统一审批；`bob-node qr` 紧凑终端二维码、Android 可选生物安全锁、独立语义日期待办、日历三天视图/拖动改期、L3 工人会话默认 `full_auto` + 灾难命令硬拦截 | 已合入主干并通过后端单测与线上回读；手机端待办/日历与外部消费端全流程复验待补 |
| **正式项目 SSOT 与 `/opt/*` 后台隔离（`7978e2e`）** | `project_registry.rs` 对接 `project_registry.yaml` SSOT（区分 `bob-agent` 与独立原型库 `bob-bot`）；禁止 AI 自动创建非正式桶；收集箱下拉过滤 `proj-default` 与非正式项目并新增「+ 手动输入新项目...」；过滤 `/opt/*` 非 Bob 启动后台进程（`bob_project: false`，如 `Quant Bot`）；测试会话归入 `__bob_test_archive__`，探索/历史导入默认折叠 | 189 项 `bob-runtime`、6 项 `agy_index_probe`、270 项前端单测全绿并已发布；手机端零对话/归档同步待随下次发包复验 |
| **BOB-D-018 单一主窗口统筹调度闭环（2026-11-20）** | `bob-runtime::orchestrator` 确定性建项原语（`node_bootstrap_workspace` / `app_node_bootstrap_workspace`，防目录时序悖论）+ `OrchestrationStore` 持久化账本 + `evaluate_round_outcome` 停止控制律（DoD 硬停、`plan`/`release` 阶段门、L1 审阅、L2 有界自动纠错与连续 2 轮同错 `HaltedNoProgress` 熔断）+ 子节点成果自动提取（`extract_child_artifacts`）+ GPU 自动发现（`/api/node/v1/info` `nvidia-smi` + `platform_overview` `node_inventory.md` 只读投影）；`bob-node::orchestration` 真实跨节点派发 + 后台监听 + Web Push 唤醒；`bob-node::inbox_triage` Step 4 每日 21:00 定时起草与确认写回 `todo.md`（含离线 `waiting_for_pc` 队列）；前端 `<ActionCard />` 可编辑追派意见、子节点交付物/图片预览与主窗在途条 | `bob-runtime` 199 项、`bob-node` 61 项、前端 273 项单测全绿；真实跨节点 L1/L2 实景验收与真机 Push 终验待执行 |
| **`WP-H1`（`BOB-D-019`）、待办/收集箱改版与 `BOB-D-020`（`0725ffb`）** | 移动端 `Standalone` / `Remote Home` 显式切换与零密钥归档导出导入 + 离线 Outbox（`2d83346`）；待办高可读优先级分桶与通用外部投影原位写回（`b538455` / `8c44e0a`）；收集箱紧凑改版与写回 `todo.md`（`307bc80`）；未分组本机对话归入「未分组」目录（`1be83dc`）；移除右上角 Copilot 额度检查（`22c601d`）；`BOB-D-020` 对话优先跟进减噪、自然消解与可撤核销闭环（`0725ffb`） | 已部署至 VPS2 `bob-online`（`MainPID 2034938`，HTTP 回读已验证）并产出签名 APK `dist-release/Bob-1.0.2-0725ffb.apk`；Android 真机端到端验收待执行 |
| **模型 SSOT、交互三件套、全端会话改名与原型工作区过滤（`4478744`～`c76355f`）** | 统一精简模型目录 SSOT 接入与历史冗余收敛（`4478744`）；新建任务丝滑体验、首轮模型权限透传与待确认占位气泡修复（`3313c8e`）；Remote Home ModelHub 实时同步、Android 原生目录热更新、主对话/远程会话「停止按钮 + 中途队列条 + 附件进度条」三件套、`bob-node --set-provider-key` 零明文入库 CLI（`57ccf09`）；全端同步会话改名（主对话 SQLite 标题更新 + 远端会话 `session_titles.json` 覆盖，不破坏项目/历史关联）及默认过滤隐藏原型工作区（`/bob-bot/data/workspace`）会话开关（`c76355f`）；`BOB-D-021` PM 视角与 Agent 托管 Git 边界确立 | `57ccf09` 已同步 OpenAI Vault（`0600`）并发布 GitHub Release `v1.0.2-57ccf09`（`dist-release/Bob-1.0.2-57ccf09.apk`）；`c76355f` 已通过 `bob-runtime` 210 / `bob-node` 67 / 前端 310 项单测及 VPS2 `bob-online` 部署（`localHttpReadback: passed`）；`c76355f` 新 APK 待 CI 产出与 Android 真机一并复测 |

> **核心结论（2026-11-17 线上基线约束）**：L3 节点工人会话（DSH/Codex/Claude/AGY）在主力节点默认使用 `full_auto`（仅硬拦截删根/格式化/强推/删表等灾难命令与 `AskUserQuestion`），与 **L1/L2 个人与办公 `Action Gates`（高危网页、外部 MCP 写入、无人值守 Routine `Draft`、参谋长 `ChiefOrder`、消费端人工批准）严格隔离**，绝不因 L3 编程自治而放开个人副作用门禁。

---

## 2. 当前活跃工作包与待补验收缺口（Active Work Packages & Open Gates）

### 2.1 `WP-E1` 线上实景闭环与移动端用户终验
1. **`WP-E1.1` 常驻节点无头浏览器实装与真实办公站点接管**：
   - 在已集成 `fonts-noto-cjk` 与 `0700` `--user-data-dir` 的常驻节点上，选取 3～5 个真实办公/内容站点（测试账号），跑通“自动浏览 → 撞登录/滑块/验证码 → 手机 390px `<VirtualBrowserModal />` 接管 → 重启服务 Cookie 保活 → 一键存为 Routine 复跑”，并将脱敏记录落盘 `docs/evidence/`。
2. **`WP-E1.4` 对话现场生成小组件实测调优**：
   - 用真实商业 LLM 跑通至少 2 个实用白领小组件（如每日待办焦点卡、报价/汇率换算卡）的“生成 → 首帧无闪烁展示 → 3 分钟内二次微调 → 保留及超时/重启回退”全流程实测记录。
3. **浏览器视觉与 Android 真机用户终验（多包待合流复核）**：
   - 核验主助理连续性（`WP-E1`）、长期记忆（`WP-E1-M`）、水滴首页与移动键盘空态缩放、已完成待办按年折叠、日历拖动改期与手机三天视图（可并入最新签名包 `dist-release/Bob-1.0.2-57ccf09.apk` / GitHub Release `v1.0.2-57ccf09` 或 `c76355f` CI 包一并复测）；顺带复核离线副本同步与零对话项目跨端归档。

### 2.2 `BP4-06/07` 设备多路径归并、多 Harness 监管与工具策略扩展验收
- **外部独立 CLI 实时旁观与全事件恢复**（详见 [原生会话流证据](evidence/2026-11-05-native-session-stream.md)）：
  - 已有 `DSH` 实时生成重启恢复、`Pi` 取消确认与 `Codex` 常驻 `app-server` 内存只读旁观；待补独立 `Claude` / `AGY` / `Codex TUI` 外部进程实时订阅（须确认官方持久接口，禁止凭据提取或刮屏）、`DSH` 待问答交互全链路、`Codex` 缺轮次 `unknown` 权威核对及完整多工具故障矩阵。
- **`BP4-07-TP4` 工具启用策略扩展实测**（已通过三节点停用/重启/重启用与历史只读保留，详见 [ARCHITECTURE](ARCHITECTURE.md)）：
  - 剩余扩展场景：真实审批等待中途停用工具、在途长任务取消确认、离线节点断网恢复同步、移动端设置开关验收。
- **单节点工具兼容与额度观测缺口**：
  - `X1T` Claude 官方 `statusLine` `rate_limits` 实时回调观测与持续展示验证；
  - 跨 Harness 工作区成果实际渲染（HTML 资源包 / 复杂 PDF / Office；其中 Office 依赖安装按用户指示暂缓）与不可变 `ArtifactVersion` 历史快照；
  - 各节点既有外部工具限制跟踪：`VPS3` AGY 已升级至 `1.5.30` / Codex `0.177.3`（原生支持 `agy acp` 与 `-p stream-json`，待补实景 ACP 端到端验证）、`X1T` Codex 已通过 `npmmirror` 升级至 `0.177.4`（内建 `model/list` 含 `gpt-6.3-astra`，`models_cache.json` 待直连连通后自动刷新）、`VPS3` DSH 尚未接线、`VPS2` Pi 模型未配置、`X1T` Claude 官方账号限制。
- **设备多路径归并收尾**（见 [统一节点入口证据](evidence/2026-11-04-unified-node-entry.md)）：
  - 保留统一节点主路径与 Tailscale 备选路径分开健康探测，禁止换路径自动重发未知执行；旧专用入口在能力与关联迁移核对后再停用。

### 2.3 独立运维通道
- GitHub Actions 托管工作流 `.github/workflows/bob-operations.yml` 与 `scripts/bootstrap-bob-operations.py` 已就位；若后续需要从外部纯云端 runner 免人工 SSH 运维，由所有者一次性执行 bootstrap 写入 `BOB_DEPLOY_SSH_CONFIG` Secret 并跑通 `inspect` 回执。
- 当前日常开发与部署遵循 `~/work/common/AGENTS.md` 对等节点准则：常驻节点（`VPS2` / `VPS3` / `X1T`）持有各自独立 Git 仓库与边缘授权，可经获准运维通道直接完成构建、备份与发布。

### 2.4 单一收集箱与每日幕僚长分拣（`BOB-D-014`）
- 内核 `0011`/`0012`（`capture_triage` / `triage_batches`）、`bob-runtime::inbox_triage`、`InboxView.vue` 五栏导航与「+ 手动输入新项目...」已就位；剩余待落地 **Step 4**（每日定时触发、确认后自动写入常驻/PC 工作区 `todo.md` 含离线 `Waiting for PC` 队列、知识笔记「展开这个想法」、旧 Dashboard `#inbox` 30 天转发衔接）。
- 施工前待用户最终拍板的 4 项默认值（已列于 `todo.md`）：① 每日分拣默认 `21:00`（连续多日未处理合并为单卡）；② V1 严格 `100%` 人工点击确认；③ V1 先文字 + 图片，语音捕获后置；④ 旧 `#inbox` 过渡保留 `30` 天。

### 2.5 `WP-H1` 移动端「独立主脑 / 远端 Home 中枢」显式切换（`BOB-D-019`）与 `BOB-D-020` 减噪收尾
- **基线回滚锚点**：`v1.0.2-pre-d019`（提交 `803d6ea`，详见 [基线快照证据](evidence/2026-12-05-baseline-before-bob-d019.md)）。
- **进展与待实施范围（`57ccf09` 已发布 VPS2 与 GitHub Release `v1.0.2-57ccf09`，`c76355f` 已上线 VPS2，待 Android 真机终验）**：
  - `[x]` `WP-H1.1`（`2d83346`）：已完成服务端 `/api/client/v1/capabilities` `node_role: "home"` 通告、`bob-app` Tauri 安全代理 `app_remote_home_rpc`（凭据严格不出 Keystore/Vault，按白名单拦截本机敏感命令）、整端 `Standalone` vs `Remote Home` 切换状态机与 Home 角色探测确认卡片（Worker 节点不触发）以及双语校验；
  - `[x]` `WP-H1.2`（`2d83346`）：已完成 `bob-kernel::archive` 零密钥导出（仅 `schedules`/`notes`/`captures`/`conversations`）与带来源幂等导入、`bob-node` `app_home_archive_import` 接口、Tauri `app_local_archive_export` / `app_remote_home_import_archive` / `app_remote_home_stream` SSE 代理、`useJarvisHome.mjs` 远端流式回放与回退、及 `HomeConnection.vue` 一键导入与统计回显；
  - `[x]` `WP-H1.3`（`2d83346` 代码与网关路由）：已实现 `remote-home-outbox.mjs` 断网本地队列与幂等 FIFO 恢复同步（仅拦截网络超时/502–504，绝不缓存 401/403/400 或密钥）、`native-bridge.mjs` / `useChatSession.mjs` / `HomeConnection.vue` 离线暂存与手动/联网重连补传，以及 VPS2 Caddy `/api/jarvis/v1/*` Bearer 鉴权放行与线上 `401` 实测；
  - `[x]` **待办/收集箱改版、未分组目录与额度精简（`b538455` / `8c44e0a` / `307bc80` / `1be83dc` / `22c601d`）**：已合入待办高可读优先级分桶与紧凑行视图（`b538455`）、通用外部待办投影与原位写回 `external_todos.rs`（`8c44e0a`）、收集箱紧凑 UI 对齐与 Inbox-to-Todo 写回（`307bc80`）、未分组本机对话归入「未分组」目录与树形缩进（`1be83dc`），以及移除右上角 GitHub Copilot 订阅额度检查（`22c601d`）；
  - `[x]` **`BOB-D-020` 对话优先跟进减噪与自然消解（`0725ffb`）**：已完成 `bob-runtime::followup_lifecycle` + `tool_bus`（`followup_dismiss` 工具与 `AutoDismissed` 状态）+ `native_harness`（每轮自动消解已跟进/取消的软建议卡、明确收尾时乐观核销唯一未完成待办，绝不误伤高危 Action Gate 与会议）+ `assistant` / `inbox_triage` 提示词区隔 + `bob-node::jarvis` `card_status_changed` 流式事件 + `bob-app` `ActionCard.vue` / `useJarvisHome.mjs` 撤销待办支持；
  - `[/]` **发布与真机终验**：基线 `57ccf09`（含 `WP-H1`、`BOB-D-020`、模型目录 SSOT 同步、对话队列/停止/上传进度条与 OpenAI Vault `0600` 入库）已发布签名 APK `dist-release/Bob-1.0.2-57ccf09.apk`（`38,307,488` bytes，SHA-256 `278324edc7800a4f84fbfa14ba2db988795b9bc848d2b9df18a3344a08bbb7e4`）及 GitHub Release `v1.0.2-57ccf09`；增量 `c76355f`（全端同步会话改名 + `ry` 工作会话默认过滤）已上线 VPS2 `bob-online`（`MainPID 4137960`，HTTP 回读 `200`/`401` 已验证）并触发 GitHub Actions CI；剩余 **Android 真机端到端验收**（含新建任务丝滑流、Remote Home 模型同步、交互三件套与改名过滤）待设备安装实测。

<a id="wp-u1"></a>

### 2.6 WP-U1 · Unsorted 离线收件与找回（BOB-D-022）

**2026-12-16 · `WP-U1`（`U1-A`～`U1-D`）已完成内核、Tauri 命令、桌面 Unsorted 面板、5 轮 Codex 只读复核及全量离线回归，交付断网无密钥个人试用候选（交互式桌面 UI 冒烟与两周真实试用待现场运行）。** [只读盘点及模拟查询](evidence/2026-12-16-file-intake-baseline.md) · [U1-A 隔离证据](evidence/2026-12-16-file-intake-isolation.md) · [U1-B1 迁移与日志证据](evidence/2026-12-16-wp-u1-b1-migrations.md) · [WP-U1 离线候选验收证据](evidence/2026-12-16-wp-u1-offline-acceptance.md)。文件收件与 §2.4 文字分拣分流，不更改其默认值或开放外部动作。[契约](wiki/file-intake.md) · [验收集](FEATURES.md#f4-unsorted) · [代码地图](COMPONENT_MAP.md#file-intake-map)

| 工作项 | 目标和依赖 | 必须交付的验证 |
| --- | --- | --- |
| U1-A · 第 1–2 天 | `[x]` 已在独立临时库验证收件、重试、归属冲突和手选。未接入普通库自动迁移 | F4-U3 元数据路径通过 |
| U1-B · 第 3–5 天 | `[x]` 已冻结 `0001.sql` 并完成 `0002.sql`～`0003.sql` 迁移、`fs_ops.rs` 流式分块复制与 SHA-256 核验、取消与清理、Windows/Linux 无覆盖原子移动（含句柄/目录级防调包加固）及 `FileIntakePanel.vue` 桌面独立入口与三项占用提示 | `file_intake` 全套与前端测试通过 |
| U1-C · 第 6–8 天 | `[x]` 已完成 `0004.sql`、`search_and_undo.rs` 中文多词与有界版本检索、项目隔离与两阶段规则、重启崩溃对账（含 `FastMove`/`UndoMove` `mtime` 校验）及事务级互斥持久撤销 | F4-U1/U2/U4 离线回归与 5 轮 Codex 复核通过 |
| U1-D · 第 9–10 天 | `[/]` **离线试用候选已交付，待桌面 UI 实机冒烟与两周真实试用**：无网、无密钥、无云账号下全量 Rust + Tauri + JS 校验全绿 | 仅余交互式窗口点击/拖拽实测及两周真实使用记录 |

**范围与停止条件**　仅本机、用户选取的文件与受管目标。不得扫描整盘、开启后台全盘监听、外部识别、云同步、自动清源、生产部署或迁移真实库。沿用项目授权门槛。发现越权、错发状态、覆盖、源变化或者无法对账，立即停止相关写入，保留可恢复副本与操作记录。

**回滚与退出**　停用文件入口和相关写入，保持普通收集箱可用。按操作记录逐笔核对，不用旧库覆盖当前数据。验收和两周试用证据分别登记。试用记录每批打断次数、修正比例、查找耗时、错版及误传情况。未取得证据前不进入外部存储阶段。

### 2.7 本体高频体验打磨与首月 HTML 返修复验 MVP（2026-12-27）

> 依据 [产品聚焦定位与首月验证策略](wiki/product-positioning-and-gtm-study.md) 与四阶段推进路线，**Phase 1（本体高频摩擦清零）** 与 **Phase 2（单页 HTML 返修复验 MVP + 可导出判例规则库）** 的核心工程实现与自动化回归已于 2026-12-27 落地，进入真机/线上实测及 Phase 3 外部配对对照验证：

| 阶段 | 已交付工程能力 | 自动化验证 | 剩余实测 / 人工门禁 |
| --- | --- | --- | --- |
| **Phase 1a · 无前缀随手一甩** | `quick-todo-parser.mjs::classifyUniversalDrop` + `usePersonalOps.mjs` + `useChatSession.mjs` + `PrimaryChatPane.vue`：主对话直接发自然语言待办/灵感无需点「待办」或加前缀，底部回执条支持「转待办 / 转灵感 / 写入知识 / 改为对话 / 撤销」，严守不劫持普通提问 | `universal-drop-triage.test.mjs` 全绿 | 真实日常对话连续使用 3 天核查误判率 |
| **Phase 1b · 多源链接自动速筛** | `crates/bob-node/src/link_triage.rs`（`app_link_triage` 锁外 I/O）：支持 YouTube oEmbed + 时长、微信公众号防抓降级（诚实报 `blocked` 不编造）、GitHub 与通用网页正文抽取 + Flash LLM 增强，自动落盘并展示 Quick Triage 要点 | `link_triage::tests` 全绿 | 真实公网微信文章与 YouTube 链接联调复测 |
| **Phase 1c · 统一决策卡闭环** | `crates/bob-runtime/src/agy_index_probe.py` 补齐 Codex `item/tool/requestUserInput` 捕获、新建会话首轮放行、`answers` 与 `custom:` 自由补充回传；`DshSessions.vue` 悬浮卡展示完整选项、推荐项标亮与自由补充输入框 | `test_codex_user_input.py` 全绿 + `py_compile` 通过 | 真实 Codex 会话触发 `requestUserInput` 联动推送复测 |
| **Phase 2 · 版本验收契约 + HTML 返修复验台** | `d50184f` / `eee2d9f` 修通单稿防造假 V1/V2、看旧稿禁批及 `409 STALE_VERSION_MISMATCH` / `published: false` 回执；新增 `crates/bob-node/src/html_review_guard.rs`（5 类边界场景检查 + 可导出 JSON/Markdown 规则库，默认仅当前任务生效）与 `HtmlDeliveryReviewPanel.vue`（沙箱双栏预览 + 4 组一键示例 + 3 套脱敏空白规则模板 + 自定义上传） | `html_review_guard::tests` + `artifact-review-contract.test.mjs` + `bob_node_rpc_and_client_v1_end_to_end_closed_loop` + `ia-and-orphan-gate` 全绿；VPS2 线上实测 `LIVE_HTML_VERIFY` 通过 | 进入 **Phase 3** 外部实人验证 |
| **Phase 3 · 同数据 A/B 基准工具与 4 周试用套件** | 新增可复现基准脚本 `scripts/html-review-ab-benchmark.py`、4 周外部对照试验手册与 60 秒实录分镜 `docs/wiki/phase3-ab-trial-playbook.md`；导出可供竞品读取的等量规则包 `docs/evidence/ab-trial-kit/`（`exported_rules.json` / `.md` / `blank_template.md`） | VPS2 线上实跑 `5/5` 场景全绿（[2026-12-27 机器基线](evidence/2026-12-27-phase3-ab-baseline.json)，严格区分机器基线与外部实人数据） | **已按 `BOB-D-025` 延后**：保留代码与基准套件，暂缓 5–10 人外部招募与 4 周对照试验，优先推进 `WP-P1` 本人日常验证 |
| **Phase 4 · `BP6` 开源审计、隐私透明与零门槛部署** | 新增 `scripts/bp6-open-source-audit.py` 并落盘 [BP6 审计报告](evidence/2026-12-27-bp6-audit.md)（核实 0 真实密钥泄漏、`IBM Bob` 商业同名冲突并清理个人路径/占位域名）；发布 [隐私与数据流说明](wiki/privacy-and-data-flow.md)；修复原本含行号损坏的 `deploy/Dockerfile`、`deploy/docker-compose.yml` 与 `deploy/Caddyfile.example`，新增 `deploy/1panel/docker-compose.yml` 与 90 秒 Linux 安装脚本 `scripts/install-bob-node.sh`；内置 3 套脱敏通用复验模板 | 前端 9/9 单测 + `vite build` 全绿；`bp6-open-source-audit.py` 扫描完成 | 创始人拍板最终对外品牌名/副标题与根目录 `LICENSE`（建议 `Apache-2.0`），并在独立干净 Linux 机实测一键安装 |
| **外部平台待办合流与可选插件中心（`347c5da`～`b8ba54c`）** | `crates/bob-runtime/src/external_todos.rs` + `tool_bus.rs` 打通关联外部平台（如「万象龙华」）待办合流查询与原位写回；`ScheduleView.vue` 新增搜索与来源筛选；新增 `crates/bob-node/src/plugins.rs` 可选插件中心与 `AI Forum` 一键安装开关（订阅优先 + 加密保险箱 BYOK/API 显式授权）、主对话「深度评审」弹窗及 Remote Home APK 代理放行；修复设置栏路由、重复用户卡片挂载与冗余文本输出 | VPS2 线上实测 58 条待办（日常 5 + 外部 53）核对通过、`AI Forum` 开关一键安装通过；前端单测全绿 | 如对外开放外部用户一键拉取，须将 `ai-forum` GitHub 仓库由 Private 切为 Public；APK 随下一轮发包统一覆盖 |
| **Agent 友好安装与双兼容扫码（`367de4d`）** | `bob-node doctor --json` / `onboard --json` CLI、Web+App 双兼容 `#pair=`/`#setup=` 扫码与自动回填、`AGENT_INSTALL.md` 与 `.github/workflows/release-bob-node.yml` 预编译发布流 | `dual-qr-pairing.test.mjs` 与 X1C/VPS2 CLI 实测通过 | 干净外部 Linux 机端到端安装实测 |
| **跨节点成果预览修复、方案 B 视觉升级与统一存储契约（`d585a6c`～`a877bb2`）** | 前后端双端安全剥离 `sandbox:` URI、补齐 `.csv`/`.tsv` 表格预览与无 `poppler` 节点原生 PDF 降级预览（同步升级 VPS3 `bob-node-access` 至 `d585a6c`）；`gdrive_relay.rs` 对 `.html` 启用同源隔离 `CSP: sandbox` 内联打开；全局对话与 `ActionCard` / Markdown 表格列表 / 附件条 / Google Drive 卡片升级为方案 B 线性工作台风格（统一 `54rem` 对齐、不换行等宽 `TODO` 编号、语义 Color Code 点）；在 [ARCHITECTURE.md](ARCHITECTURE.md) 确立统一存储驱动、冷热分层与双阈值配额「打包拷走」契约 | 前端 54/54、Linux `test_native_preview.py` 18/18、`gdrive_relay` 单测全绿；VPS3 真实 PDF/CSV/PNG 与 VPS2 线上实测通过 | 后续按 `todo.md` 落地 `storage_relay`（`rclone` 适配器）与双阈值水位线流式 `.zip` 打包拷走闭环 |

<a id="wp-p1"></a>

### 2.8 WP-P1 · 个人信息获得、检索与使用（当前唯一近期产品开发主线 · 继承 WP-U1，BOB-D-025）

> 依据 [BOB-D-025](DECISIONS.md#bob-d-025)、[PROJECT_VISION](PROJECT_VISION.md) 与 [分域统一检索架构](ARCHITECTURE.md#federated-retrieval-privacy)，本工作包继承 [WP-U1](#wp-u1) 既有独立私有文件库实现与离线验收记录，**严禁推倒 `WP-U1` 或将私有文件数据回灌通用 `kb_fts`**。按「每完成一步即可真用」的顺序逐段推进：

| 工作包 | 目标与范围 | 当前状态与交付门槛 |
| --- | --- | --- |
| **WP-P1.0** | 愿景归并、私人秘书操守写入 `GENOME` 与主线收敛 | `[x]` **2026-12-29 已完成权威文档归并**（`PROJECT_VISION` / `GENOME` / `ARCHITECTURE` / `DEVELOPMENT_ROUTE` / `CURRENT_STAGE` / `DECISIONS` / `todo` / `LLM_WIKI`），不改写历史验收记录 |
| **WP-P1.1** | 完成既有 `U1-D` 桌面交互冒烟与本人真实试用（商业项目报价/修订文件 + 本地设计参考图素材） | `[/]` **等待本人桌面实测**：先用现有 `WP-U1` 桌面离线候选验证「收进去省事吗 / 找回来准吗 / 边界值得信任吗」，产出真实摩擦与缺口清单 |
| **WP-P1.2** | 建立最小统一授权与联邦检索能力（坚守 `BOB-D-022` 分域存储；补齐通用库非记忆文档项目/密级过滤；优化 `assistant_memory_readers` 为 Top-K 原子登记；检索可溯源且撤权阻断调用/缓存/重试） | `[/]` **离线代码与 3 轮 Codex 审查全绿**（`federated_retrieval` 13/13、`assistant_context` 7/7、`bob-runtime` 33/33，获 `APPROVE COMMIT`）；剩余真机/实景终验并入 `P1.6` |
| **WP-P1.3** | 持续委托收件与指定工作目录增量整理（授权范围内自动整理新增与版本，可回答看到了哪些、漏了哪几天） | `[/]` **离线代码与 Codex 复审全绿（`APPROVE COMMIT`）**：`file-intake` v5 迁移、`standing_watch` 9/9（祖先链与嵌套同步盘阻断、到点过期事务重验、撤销即排除检索、第 2 天未变核验与截断诚实盲区）、`file_intake` 17/17；待并入 `P1.6` 实机验收 |
| **WP-P1.4** | Android 低阻力信息入口（复用 `bob-app` + 轻量原生 Kotlin 插件：系统分享直投、专属截图收藏入口、授权系统日历；严禁盲扫截屏绕过私人通信禁入） | `[/]` **Phase 1 系统分享接收壳 + 本地隔离存根 + 纯内存一次性分享底栏离线全绿**（Rust 8/8、前端 355/355、staging 7/7，获 Codex `APPROVE COMMIT`）；待真机 APK 打包实测及后续专属收藏/日历补齐 |
| **WP-P1.5** | 模糊视觉线索检索与业务版本关联（按授权策略对设计参考图做视觉线索索引，并串联品牌条件/报价多版与确认态） | `[/]` **离线代码与 Codex 复审全绿（`APPROVE COMMIT`）**：`visual_and_version_index` 8/8（独立视觉表零进 `kb_fts`、云视觉与受限记录双闸、零跨项目 BM25 侧信道、日历日期防误算与复合时长归一、跨“三个月/90天”检索与 `ExternalDraft` 底线及前驱 ID 脱敏）；待并入 `P1.6` 实机验收 |
| **对话队列 / 立即介入（Steer）** | 对齐 `ry`/`bot`：忙碌排队、每条排队消息独立「立即介入（Steer）」中断续接、停止暂停队列、空闲逐条「现在发送 / 编辑 / 删除」与诚实技术限制披露 | `[/]` **主对话与远端会话离线代码及 Codex 复审全绿（`APPROVE COMMIT`）**：`chat-queue-steer` 14/14、全量前端 369/369（含跨会话暂停持久化、防草稿串会话、失败合并队列、卸载前恢复未发 Steer 与 `P0-5` 一次性分享隔离）；待线上/桌面交互实测 |
| **WP-P1.6** | 四类真实日常场景端到端验收（设计参考找回对比 / 品牌免租条件核对与内外隔离起草 / 行程票据与盲区诚实提示 / 跨设备 PDF 与 Excel 差异核对） | `[ ]` **下一波次（Wave 3）合龙终验** |

**护栏与禁止项**：未完成 `WP-P1.1` 本人试用清单前，不启动大规模底层存储重构；私人通信（微信等）默认禁入，不得经截图、通知、剪贴板或读屏绕过；`WP-P1` 与独立隐私脱敏/线上运维重启事项严格解耦，互不捆绑执行。

---

## 3. 后续系统性进化波次（`WP-UX1` → `BOB-D-016`：`WP-E2` → `WP-E3` → `WP-E4`）

0. **`WP-UX1` · 主 Agent 首屏极简入口与自然语言直录待办**（**已完成离线代码实现与 326 项前端测试，待实机交互试用**：[离线验收证据](evidence/2026-12-17-wp-ux1-assistant-home-entry.md)）：
   - 将打开 Bob 后的默认首屏收拢为直接面向主助理的自然语言交互入口（靠近极简助手直达体验），桌面端主助理默认折叠左侧目录（顶栏可切换），支持一句自然语言/想法即时落盘为待办及一键撤销。
   - 不与 `WP-U1` 私有文件数据库自动耦合；独立完成 Codex 只读审查闭环，桌面/移动端 WebView 点击体感待与 `WP-U1` 合并试用。
   - **WP-UX2**：[历史离线证据](evidence/2026-12-17-wp-ux2-desktop-shell-and-projects.md)。保留无边框窗口、两步欢迎流和项目拖拽改绑，导航由 BOB-D-023 取代。
   - **Wave 1B/1C（BOB-D-023，2026-12-18）**：双端五栏、统一目录、只读标题与项目详情弹层；清理孤儿模块。验收：`ia-and-orphan-gate.test.mjs` 校验导航、混合目录隔离及入口可达性，另跑前端回归和构建；不含部署、真机或用户验收。
   - **会话生命周期与定期历史清理（2026-12-19）**：已完成 `read_session_page` 尾窗分片（`64 KB` 头 + `8 MB` 尾）、`thread_settings_applied` 与膨胀元信息透传、前端 `.dsh-bloat-banner` + 一键交接开新会话、自动化临时目录（`/intake_runs/`、`/verification-workspaces/`）屏蔽与 7 天回收，以及 `bob-node` 每 24h 无损 `gzip` 冷日志归档（详见 [架构文档](ARCHITECTURE.md)）。
1. **`WP-E2` 白领办公文档深度处理与高频 IM 触达**（依赖 `WP-E1` 稳定）：
   - `crates/bob-runtime/src/doc_tools.rs`：纯 Rust 解析 **`.pdf` / `.xlsx` / `.docx` / `.csv`** 并生成格式化 `.xlsx` / `.md` / HTML 报告（零外部 Office/Python/Node 依赖），结果入 `ArtifactVersion` 直通 `<ArtifactRevisionReview />` 做 `V1→V2` 批注修订。
   - `crates/bob-node/src/channels/`：基于 `Source / Trigger / Thread / Outbox` 幂等模型落地标准化 **`ChannelAdapter`**（飞书 / Telegram / 官方微信桥增强），IM 内严禁明文收发网站密码或验证码。
2. **`WP-E3` 三路径零门槛安装体系与桌面扫码直连**（依赖 `WP-E1.3`）：
   - **路径 A（桌面零服务器直装端）**：`apps/bob-app/src-tauri` 系统托盘常驻 + 首次启动 3 步向导 + 屏幕二维码直连手机（`bob-transport` 双向 TLS）。
   - **路径 B（90 秒预编译云端向导）**：CI 工作流 `.github/workflows/release-bob-node.yml` 发布含 `Chromium` + `fonts-noto-cjk` 的多架构镜像与静态二进制；升级 `scripts/deploy-vps-oneclick.sh` 与 **1Panel / CasaOS / NAS** Compose 模板，更新 `USER_GUIDE.md` 图文安装教程。
3. **`WP-E4` MCP 连接器客户端与 `QuickJS` 插件沙箱**（依赖 `WP-E1` + `WP-E3`）：
   - `crates/bob-runtime/src/mcp_client.rs`：纯 Rust MCP Streamable HTTP 客户端 + OAuth 2.1 令牌保险箱（桌面可选 `stdio`），外部写工具默认标为 `SideEffect`（交互弹审批卡、Routine 落为 `SavedActionDraft`）。
   - `crates/bob-runtime/src/features.rs` 沙箱升级：内嵌纯 Rust **`rquickjs`（`QuickJS`）** 隔离沙箱（16MB 内存 / 500ms CPU 硬上限、零文件系统/环境变量/子进程权限、公网请求唯一穿透 `net_guard`，保留 3 分钟试用与 5 版本自动回退）。
   - **统一消费者级「能力目录」**：整合 MCP 连接器、`QuickJS` 小组件与 Skill/Routine 模板。

---

## 4. 施工护栏、验证门禁与回退规约

1. **红线约束**：产品源码与常规文档严禁硬编码个人域名、IP 或宿主绝对路径（示例域名使用 `bob.example.com`）；文件 I/O 一律 UTF-8（禁止 PowerShell 原生文本管道改写含中文文件）；前端严禁硬编码色彩值（仅用 CSS Variables）、严禁装饰性 emoji，可见文案必须同步更新 `zh-CN.json` 与 `en-US.json`。
2. **授权与重型操作防火墙**：依赖安装、大型 Rust/Tauri 打包发布、生产数据库/服务重启、凭据新建/轮换、对外发送真实商业模型或网络请求，必须获得针对具体对象的明确授权；同一受控仓库保持单一有效写入者，与独立原型库 `bob-bot` 分界操作。
3. **验证与回退**：每次交付必须在 `docs/evidence/` 保留真实命令输出、输入版本、运行环境与**未验范围**；服务发布前须做一致性数据库备份与静默回滚锚点（回退仅恢复程序与静态资源，严禁以旧数据库覆写新记录）。常用离线验证入口：
   - Rust 全工作区：`cargo test --offline --workspace`（Windows 下若触发 `worker_ledger` 文件锁争用可加 `--test-threads=1`）
   - Tauri 壳校验：`cargo check --offline --manifest-path apps/bob-app/src-tauri/Cargo.toml`
   - 前端单测：`node --test apps/bob-app/tests/*.test.mjs`
   - 原生目录探针单测：`python3 crates/bob-runtime/tests/test_agy_index_probe.py`
