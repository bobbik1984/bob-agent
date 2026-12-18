# Bob — Component Map

会话目录工具标识：`apps/bob-app/src/components/HarnessIcon.vue`统一映射本地`public/logos/`资源，由ConversationDirectory分组/未分组行共用；Pi原始SVG来自官方https://pi.dev/logo.svg，DSH复用deepseek.png。

> 把逻辑组件映射到真实代码。统一项目新源码见本页末段；前身落点仅供只读参考，去留判断（retain、adapt、replace、merge、retire，均为 proposed，在 BP1 去留表获批后才生效）。
> §2–5 的旧项目路径相对于 `<workspace_root>`；本仓库代码路径相对于仓库根。历史观察时间：2026-10-28，旧 App HEAD `a4ff5fd`，旧 Online HEAD `d14a527`，13个tracked修改、111个untracked项（只读采样）。详细表、状态、凭据及测试清单见[WP-01](evidence/2026-10-28-wp01-deep-inventory.md)。

## 1 统一项目（本仓库）

| 逻辑组件 | 落点 | 状态 |
|---|---|---|
| 文档与治理 | `AGENTS.md`、`docs/`、`references/` | 已建立 |
| bob-kernel / bob-transport | `crates/bob-kernel`、`crates/bob-transport` | 已有领域状态机与传输；完整验收见 CURRENT_STAGE |
| Tauri / Vue / 直连 | `apps/bob-app/src-tauri`、`apps/bob-app/src` | Windows/Android 已有实现；工作区增量另验 |
| Online 过渡客户端 | `src/online-client.mjs`、`src/views/WorkView.vue`（均在 apps/bob-app 下） | JS 配对/读取适配；原生认证、缓存与真实服务待闭环 |
| bob-runtime / bob-node / Web bridge | `crates/bob-runtime`、`crates/bob-node`、App bridge | 已建立；各能力及验证边界见 CURRENT_STAGE |
| 原生 Harness 能力探测 | `crates/bob-runtime/src/harness_auth.rs`、`harness_probe.py`、`agy_directory.rs`、`runtime_rpc.rs` | 授权宿主内只读探测已接共用 RPC；VPS3 协议实测，新增工具 UI 流式待接 |
| JSONL 协议回归 | `crates/bob-runtime/tests/test_harness_probe.py` | 请求关联、通知保留、UTF-8、背压、超时、脱敏和空模型检查 |

### 1.1 Jarvis 主助理、记忆连续性、多参谋长与自扩展模块落点（`WP-J1`–`WP-J6` / `WP-E1` / `WP-C1`）

| 逻辑组件 | 落点 | 关键职责与状态 |
|---|---|---|
| 运行时安全护栏 | `crates/bob-runtime/src/{budget.rs, net_guard.rs, tool_tracker.rs}` | 月度花费上限（默认 `$10`、80% 预警/100% 拦截）、SSRF 公网守卫、死循环工具调用熔断器 |
| Tool Bus、快慢主脑与预设 | `crates/bob-runtime/src/{tool_bus.rs, native_harness.rs, model_presets.rs, worker_ledger.rs, runtime_rpc.rs}` | 分级 `Action Gates`（含 UTC+8 ISO 日期防偏移校验）、`Resident Clerk + Async Worker`、`StepLedger` 与 10 家服务商预设 |
| 长期记忆、摘要与多问题覆盖 | `crates/bob-kernel/src/assistant_context.rs`、`crates/bob-runtime/src/assistant_context.rs`、`crates/bob-kernel/src/personal_ops.rs` | 有来源/作用域持久记忆、CAS 纠正与事务遗忘失效边界、16 条阶段摘要游标、逐问题持久化清单与受限补核对 |
| 正式项目 SSOT 与测试归档哨兵 | `crates/bob-runtime/src/project_registry.rs`、`crates/bob-kernel/src/{catalog.rs, project_links.rs}`、`apps/bob-app/src/conversation-directory.mjs` | 解析 `project_registry.yaml`（分离 `bob-agent` / `bob-bot`、排除 `bob_project: false`）、`/opt/*` 运行态过滤与 `__bob_test_archive__` 归档哨兵 |
| 自扩展、Routine、成长与本机工具 | `crates/bob-runtime/src/{features.rs, routines.rs, growth.rs, host_tools.rs, inbox_triage.rs}` | 无 Node 功能包/3 分钟试用 5 版回退/Skill/MCP 注册表、Routine 试运行与 `Draft`、五阶段做梦/晨报/四档主动关心、PC 获准目录工具与收集箱分拣 |
| 全文知识检索 | `crates/bob-kernel/src/kb_search.rs` | SQLite FTS5 全文检索（笔记/记忆/决定/归档会话）与源 `revision` 复用 |
| 纯 Rust CDP 浏览器引擎 | `crates/bob-browser/src/*`、`crates/bob-node/src/browser_ws.rs` | 精简 AXTree 穿透 iframe/Shadow DOM、密码/验证码零入模拦截、`/api/ws/browser-takeover` 双向 WebSocket 与 CSWSH `Origin` 防护 |
| 网关、开箱、推送、额度与多参谋长总线 | `crates/bob-node/src/{jarvis.rs, onboarding.rs, push_channels.rs, quota_sync.rs, chief_service.rs, bot_access.rs, todo_service.rs, project_service.rs}` | `/api/jarvis/v1/stream` 逐字 SSE、CSPRNG 6 位开箱配对、VAPID Web Push / 微信桥、周额度自动打点、`/api/bot/v1/mcp` 无状态多参谋长平权派单与待办 CAS |
| 原生多 Harness 探测、权限预设与策略 | `crates/bob-runtime/src/{harness_auth.rs, agy_directory.rs, agy_index_probe.py, tool_inventory.rs, tool_policy.rs}` | 五动作统一探测与持久接口、L3 会话 `read_only` / `workspace_auto` / `full_auto` + 灾难命令硬拦截、跨节点工具启停策略与 `bob-node qr` 紧凑二维码 |
| 客户端安全锁与 Jarvis / 收集箱 UI | `apps/bob-app/src/components/{JarvisOrb.vue, ActionCard.vue, JarvisWidgetGrid.vue, FeatureWidgetFrame.vue, FeatureTrialBanner.vue, VirtualBrowserModal.vue, SiteSessionVault.vue, ArtifactRevisionReview.vue, MobileSecurityGate.vue}`、`apps/bob-app/src/views/InboxView.vue`、`apps/bob-app/src-tauri/src/security_lock.rs` | 流体水滴球、结构化审批卡、小组件网格、3 分钟沙箱试用、虚拟浏览器接管、`V1→V2` 批注对照、Android 可选生物安全锁、收集箱手动建项与推送通知（[approval-notifications.mjs](../apps/bob-app/src/approval-notifications.mjs)） |
| 单 VPS 部署模板 | `deploy/{Dockerfile, docker-compose.yml, Caddyfile.example}`、`scripts/deploy-vps-oneclick.sh` | 含 `fonts-noto-cjk` 与 Chromium 容器模板（`WP-E3` 将升级为多架构预编译镜像与交互式向导） |

## 2 旧 App（`bob-agent/`，Tauri v2 + Vue 3，0.9.30）

| 能力 | 主要落点 | 初判 |
|---|---|---|
| 设计系统、视图、i18n | `src/`（views、components、locales），`design_principles.md`，`design_system.html` | retain（ONL-D-003 已认定其为 Canonical UI） |
| Bridge 适配层 | `src/tauri-bridge.js` | adapt |
| LLM 引擎、Provider、工具循环 | `src-tauri/src/llm.rs`、`tools.rs` | adapt（Provider 注册改为配置驱动） |
| Persistent Work Core | `src-tauri/src/work_core/`（`repository.rs`、`project_links.rs`、`decision_change.rs`） | adapt（并入 bob-kernel，与 Online 的语义对齐） |
| Goal Runtime、Complexity Router | `src-tauri/src/goal_runtime/`、`complexity_router.rs` | retain 或 adapt |
| 捕获、笔记、知识库、知识图谱 | `capture.rs`、`capture_router.rs`、`notebook.rs`、`kb_indexer.rs`、`kb_extractor.rs`、`kg.rs` | retain（个人事务域） |
| 日程与待办 | `calendar.rs`、`scheduler.rs` | retain |
| Dream、记忆、演化 | `dream.rs`、`evolution.rs`、`assistant_context.rs` | retain，需评估 |
| PC↔Android 同步与设备信任 | `sync_engine.rs`（530KB）、`device_trust.rs`（324KB）、`sync_protocol.rs`、`sync_diagnostics.rs` | **replace/adapt建议**：双向LWW/冲突副本→Home事件与intent；work_*/goal_*未同步；不整文件迁入 |
| HTTP API | `http_api.rs`（285KB） | 待评估 |
| 中继（生产实例在 VPS3） | `relay/`（权威源码）；`bob-relay.js`、`src-tauri/src/bin/bob-relay.rs` 为遗留实现 | adapt（改为可替换的 Connection Provider） |
| 远程 Agent（DSH）与 Core 客户端 | `src-tauri/src/remote_agent/`（`dsh.rs`、`live.rs`、`core.rs`） | adapt（变成 Harness runner 或契约客户端） |
| 设备凭据保护 | `src-tauri/plugins/tauri-plugin-device-vault`；`keychain.rs`（已停用） | adapt：Remote Agent用DPAPI/Android vault；LLM Key仍明文；crypto设备PIN方案不是OS保护，Linux vault尚缺 |
| 微信网关 | `src-tauri/src/wechat/` | 待定（开源合规） |
| 其他：Web Drop、PPTX 导出、Daily Brief、MCP、Doctor、llama sidecar | `web-drop/`、`exports/pptx.rs`、`daily_brief/`、`plugins.rs`、`doctor.rs`、`sidecar.rs` | 逐项评估 |
| 旧交换契约（UDES） | `docs/contracts/bob_cloud_agent_interchange.yaml` | retire（已被 ONL core-client-contract-v1 取代） |

## 3 旧 Online（`cloud-agent/`，pnpm monorepo，Node/TS）

| 能力 | 主要落点 | 初判 |
|---|---|---|
| 协议类型 | `packages/shared/` | 作为契约参考，进入新 schema |
| Core：State Store、Task/Execution/Artifact/Verification/Review | `packages/server/src/` | 语义移植到 bob-kernel（BOB-D-005） |
| Runtime 与 Harness 适配（DSH、AGY、Codex、pi） | `packages/server/src/runtime/`（本轮按正式入口只读核对，冲突副本不迁入） | 过渡期作为 runner 复用（进程边界） |
| 节点原生会话 | `packages/server/src/routes/node-work.ts`、`runtime/dsh-web-session.ts` | 参考协议/UI；内存回执不承担新Outbox可靠性 |
| WebUI（Studio、NodeWork、Review、Dual-Diff） | `packages/ui/src/` | merge：治理视图并入统一 UI |
| 部署与发布脚本 | `deploy/`（工作树状态以本次Evidence为准） | 参考；不进入统一项目 |
| Lab、实验 | `packages/server/src/lab/` | 待评估（含个人主机引用） |

## 4 其他相关

| 项 | 落点 | 说明 |
|---|---|---|
| 独立 relay 目录 | `bob-relay/`（不是 Git 仓库） | 与旧 App 的 `relay/` 关系待核 |
| 搬移的 worktree | 工作区规定的外置 worktree 缓存目录下的 `cloud-agent-r06d-r05e` | 2707 项未提交改动，含 `.ssot-staging/b4*`；**禁止 prune** |

## 5 WP-01 → WP-02 的复用边界

- 保留语义：Goal/Milestone分组、唯一Task、Execution尝试、不可变成果父版、检查与人审、请求幂等、签名/吊销及进程归属。
- 必须适配：旧App的rpc_staged_outbox为接收配置暂存；write_mobile_outbox是JSON写命令；旧Online四条governed路径是AGY/Pi/DSH/Codex，Generic API仍是旧PTY路径。
- 必须重写：Home/Replica同步、跨认证会话的持久请求回执、单飞预热与Outbox、统一领域写入入口。不能迁入磁盘失败退回内存或吞SQL错误的“成功”路径。
- 代码迁入尚未获文件级批准；本表不是搬迁许可。该段为WP-01时点记录；当前运行实现见下方BP2落点，Schema检查不替代产品验收。

## 历史源码落点（2026-10-28 至 29，非当前完成度）

以下带日期条目保留历史验证范围；当前以§1、§6及 CURRENT_STAGE 为准。

### 1.0.1 新写源码落点（2026-10-28）

- `Cargo.toml`、`crates/bob-kernel/`：持久消息/Outbox、迁移、预热纯状态机；Windows离线内核9项测试通过；Unix/真实Provider未验证。
- `apps/bob-app/src/send-controller.mjs`：输入框本地保存确认控制器；注入bridge，尚无Tauri/Provider接线。
- `apps/bob-app/tests/send-controller.test.mjs`：6项本地模拟bridge测试，不证明真实内核IPC或网络。

## BP2运行链路（2026-10-29）

- `crates/bob-kernel/src/wake.rs`：运行时共享Future、订阅代际和自动休眠；`prewarm.rs`保留纯状态模型，实际运行只由WakeCoordinator管理连接。
- `src/inbox.rs`（同crate）：Home原子消息/回执与受控停止请求。
- `src/dispatch.rs`、`src/deadline.rs`（同crate）：持久领取与结果提交、有界异步等待，无跨await数据库借用。
- `tests/wake.rs`、`tests/inbox.rs`、`tests/dispatch.rs`：10+8+7项运行回归。实际网络/Tauri adapter仍未接。

## App IPC源码落点（2026-10-29）

- `crates/bob-kernel/src/app.rs`、`migrations/0002.sql`：LocalApp、本机身份与默认会话，2项Rust测试通过。
- `apps/bob-app/src/App.vue`、`src/kernel-bridge.mjs`、`src/native-bridge.mjs`：Vue输入/状态和真实Tauri invoke映射；9项Node控制器/bridge检查，非原生窗口证据。
- `apps/bob-app/src-tauri/`：独立Tauri构建单元，避免内核离线回归意外解析GUI依赖；与根Workspace共用bob-kernel路径依赖，不是第二业务内核。已通过外置原生编译和开发进程启动；窗口交互待验。

## 本机受管执行落点（2026-10-29）

- crates/bob-kernel/src/local_execution.rs：同一Task/Execution/lease与回复事务、停止请求、可信退出恢复；不创建第二任务系统。
- apps/bob-app/src-tauri/src/runner.rs：门控Worker、Windows Job进程归属、取消/超时与子进程退出。
- apps/bob-app/src-tauri/src/lib.rs：app_execute/app_cancel/app_executions及持久完成回执恢复；前端不能提交伪造结果。
- apps/bob-app/src/execution-controller.mjs、App.vue：发送接线、单飞轮询、停止按钮和真实回复来源显示。
- apps/bob-app/src-tauri/tests/fixtures/fake_cli.rs：操作系统进程故障验证专用，不是模型。
- 当前检查与未验边界统一见[CURRENT_STAGE](CURRENT_STAGE.md)和[shell证据](evidence/2026-10-29-bp2-shell.md)。

## Home传输与权限落点

- `crates/bob-kernel/src/home_auth.rs`、`migrations/0003.sql`：可信本地授权管理、精确会话授权及每次业务操作校验；不负责配对或签发凭据。
- `crates/bob-transport/`：标准双向TLS、实际观测身份、有界帧与Home接收适配；测试证书仅位于测试代码。
- `apps/bob-app/src-tauri/src/device_vault.rs`：Windows DPAPI原生凭据槽，其他平台明确不可用。
- `apps/bob-app/src/App.vue`：输入框旁固定停止入口，与消息行复用同一取消命令。


## 6 旧 App（0.9.30）与旧 Online（cloud-agent）能力逐项继承与验收对照表（2026-10-30）

> 规则：所有旧版能力必须明确对应 `F1`–`F7`、当前 `1.0.1` 真实状态、新源码落点与视作“已完成继承”的退出验收门，严禁以“保留/待评估”静默遗漏，也不得用“内核状态机单测通过”冒充端到端继承完成。

| 旧版能力模块 | 旧版代码来源 | 对应功能树 | 去留裁决 | 当前 `1.0.1` 落点 | 当前真实状态 | 视作“完成继承”的验收门（Exit Gate） |
|---|---|---|---|---|---|---|
| **独立 BYOK 直接模型对话（无需配对/服务器）** | 旧 App `src-tauri/src/llm.rs` | **F1 基础助理** | `adapt`（API Key 改存系统安全存储，支持显式模型选择与连通测试） | `crates/bob-kernel/src/direct_provider.rs`、`migrations/0006.sql`、`apps/bob-app/src-tauri/src/direct_llm.rs`、`App.vue` 设置与对话入口 | **本轮落地内核与原生直连链路**（区别于本地 CLI 与本机权重推理） | Windows 与 Android 在未配对 Home、无 VPS 下配置 API Key 完成两轮连续对话、流式/取消/错误可见、重开保留；已配对手机在 Home 离线时直连对话并在重连后幂等汇入 Home |
| **本机模型权重推理（Llama sidecar）** | 旧 App `src-tauri/src/sidecar.rs` | **F1 扩展 Provider** | `evaluate`（作为独立本地权重 Provider，不与 API 直连混同） | 待独立 Provider 插件评估 | 未迁入（不阻塞 F1 API 直连） | 独立声明本地模型权重文件、硬件内存门槛与进程生命周期，不以 API 直连冒充 |
| **多项目/多会话目录、草稿 CAS 与双视图分组** | 旧 App `src/views/ChatView.vue` + 旧 Online `projects` | **F1 / F2 连续性** | `merge`（统一 Project / Conversation / ViewState） | `crates/bob-kernel/src/catalog.rs`、`migrations/0005.sql`、`App.vue` | **内核/IPC/浏览器已验，Pixel 已验 A/B 会话草稿切换** | 跨重启保留各会话历史、草稿、阅读锚点与“按项目/按执行设备”分组 |
| **PC ↔ Android 配对、双向 TLS 与离线发件箱** | 旧 App `sync_engine.rs`、`device_trust.rs`、`outbox.rs` | **F2 跨设备连续** | `replace`（改为 Home 主权威 + 单飞预热 + `intent_outbox`） | `crates/bob-kernel/src/outbox.rs`、`wake.rs`、`inbox.rs`、`replica.rs`、`crates/bob-transport/` | **私网 Pixel 扫码与真实回复已验**；离线直连汇合本轮落地；公网中继待验 | 私网与异地公网断线重连、未知回执先对账不重发、已配对手机离线直连模型后重连无冲突汇入 Home |
| **闪念捕获（Capture）与捕获路由** | 旧 App `capture.rs`、`capture_router.rs` | **F1 / F3 个人事务域** | `retain & adapt`（统一落盘 `captures` 表，断网先本地保存） | `crates/bob-kernel/migrations/0001.sql` (`captures`)、`src/personal_ops.rs` | **本轮落地内核 CRUD 与归属**；捕获 UI 已有接线，实际操作与跨端验收待补 | 离线/在线快速捕获文本与来源引用，支持转化为待办/笔记/记忆，从旧 `bob.db` 可无损读回 |
| **日程与待办（Calendar / Todo / Task）** | 旧 App `calendar.rs`、`scheduler.rs`、`work_core/` | **F3 个人事务域** | `retain & merge`（Task 统一权威，日程关联 `schedule_items`） | `crates/bob-kernel/migrations/0001.sql` (`tasks`)、`0006.sql` (`schedule_items`)、`src/personal_ops.rs` | **本轮落地内核日程/待办状态机与回归**；ScheduleView 已接 event/todo，Pixel IPC 创建/完成/重开有证据，提醒未验 | 待办与日程同一权威存储，支持起止时间、提醒时间与完成状态流转，旧库记录可迁入读回 |
| **Markdown 笔记与决定记录（Notebook / Decision）** | 旧 App `notebook.rs`、`work_core/decision_change.rs` | **F3 个人事务域** | `retain`（保留理由、备选、证据与重审条件） | `crates/bob-kernel/migrations/0001.sql` (`decisions`)、`0006.sql` (`notes`)、`src/personal_ops.rs` | **本轮落地内核笔记/决定持久化与版本递增**；KnowledgeView 已有笔记/决定入口，完整字段与真实表单验收待补 | 笔记支持 Markdown 正文与标签检索；决定记录支持 `proposed -> accepted -> superseded` 链式追溯 |
| **长期记忆与上下文提取（Memory / Dream / Context）** | 旧 App `dream.rs`、`evolution.rs`、`assistant_context.rs` | **F3 个人事务域** | `retain & adapt`（每条记忆必须绑定 `source_capture_id` 或 `source_message_id`） | `crates/bob-kernel/migrations/0001.sql` (`memories`)、`src/personal_ops.rs` | **本轮落地内核记忆提议/激活/更替（supersede）**；自动蒸馏管线待接 | 记忆变更可追溯至源消息/捕获、支持用户显式遗忘（`forgotten`）与版本更替，不静默污染提示词 |
| **知识库索引与知识图谱（KB / KG）** | 旧 App `kb_indexer.rs`、`kb_extractor.rs`、`kg.rs` | **F1 / F3 检索域** | `evaluate & adapt`（派生索引不进主同步流，源文档归属 Home/Workspace） | 待 BP3/BP4 检索切片接入 | 规划中（未宣称已完成） | 本地 FTS/图谱索引可从权威笔记与归档对话重建，损坏可重算，不阻塞基础聊天 |
| **附件与图片输入（Attachments / Media）** | 旧 App 对话附件与系统文件选择 | **F1 / F4 文件与多模态** | `retain`（按平台权限附加图片/文件引用与 SHA256） | `captures` / `messages.content_json` 附件引用契约 | 待接平台文件选择器与多模态上传 | 聊天支持附图/文件并校核平台权限与大小限制 |
| **手机让 PC 处理文件（远程只读浏览与批准导出）** | 旧 App `@pc` 指令 + 新增 F4 沙箱 | **F4 远程文件处理** | `replace`（受控工作区范围 + 明确执行位置） | `crates/bob-kernel/src/local_execution.rs`、`workspace_handoff.rs` | 已验受控临时目录只读 Codex；获准真实工作区浏览/导出待验收 | 手机选择获准工作区→读取指定文档→查看总结→人工批准导出，PC 离线明确显示等待 |
| **Work 治理闭环（Task / Execution / Artifact / Verification / Review）** | 旧 Online `packages/server/src/db/`、`routes/` | **F5 Work 与 Harness** | `merge`（语义迁入 `bob-kernel`） | `crates/bob-kernel/migrations/0001.sql`、`local_execution.rs`、`online_provider.rs` | 内核 DDL 与执行状态机已就绪；Artifact 版本对比与 Review UI 待接 | V1→V2 成果版本链、自动检查与人工 Review 门禁在统一 UI 跑通 |
| **多 Harness 进程边界接入（Codex / AGY / DSH / Pi）** | 旧 Online `packages/server/src/runtime/` + 旧 App `remote_agent/` | **F5 / F6 常开节点** | `adapt`（过渡期通过 Online Provider 接入，最终统一 Runner IPC） | `apps/bob-app/src-tauri/src/runner.rs`（Codex）、`crates/bob-kernel/src/online_provider.rs` | 本机与 Home 只读 Codex 已真机验证；Online 兼容契约已单测，真实 Online 端点待联调 | 各 Harness 单独列出 `resume`/`cancel`/`events` 真实证据；过渡期接通生产 Online，BP5 完成数据迁移后旧服务退役 |

### F1/F3 图片捕获增量落点

| 职责 | 当前源码 |
|---|---|
| 原件、哈希、关联与事务 | `crates/bob-kernel/src/capture_media.rs`、`migrations/0008.sql` |
| 视觉角色与多协议图像载荷 | `crates/bob-runtime/src/vision.rs` |
| Node/Tauri 图片接口与识别宿主 | `crates/bob-node/src/lib.rs`、`apps/bob-app/src-tauri/src/lib.rs` / `direct_llm.rs` |
| 捕获编辑、项目关联与草稿 | `apps/bob-app/src/App.vue`、`kernel-bridge.mjs` |
| 已保存原图回看 | `apps/bob-app/src/components/CaptureImage.vue`、`views/KnowledgeView.vue` |
| 实际浏览器验证 | `apps/bob-app/tests/photo-capture-browser.py`（仅隔离节点，本机模拟视觉服务） |

F2/F5：`crates/bob-runtime/src/dsh_session.rs`负责原生身份/历史投影，`dsh_transport.rs`负责认证、目录、分页、文件读取及发送回执；`dsh_live.rs`负责官方 assistantStream 持续订阅、有界临时正文与重连基线替换，经 `app_dsh_live` 接入共用聊天视图（非完整持久事件账本）；Node/Tauri共用运行时。`ConversationDirectory.vue`与`DshSessions.vue`统一目录和原会话。`reading-cache.mjs`承载可淘汰的IndexedDB阅读缓存，`persistent-preview-cache.mjs`负责版本核对、原文件和缩略图缓存；它们不是任务或发送账本。网页/手机实际验收版本见CURRENT_STAGE，历史导入不冒充原生目录。

### 共用消息阅读

`apps/bob-app/src/components/MessageContent.vue` 与 `message-markdown.mjs`：App助手消息和Work Online历史的安全Markdown子集阅读。`tests/message-markdown.test.mjs` 覆盖结构、链接拒绝、代码与长文保留；远端附件传输不由此组件实现。


## BP4-04 项目上下文与任务卡

- `crates/bob-runtime/src/project_context.rs`：有界胶囊及来源身份；`workspace_context.rs`：显式工作区源提取、持久版本及派发前复核。
- `crates/bob-node/src/context_capsule.rs`：宿主 grant 读取、context RPC、固定任务卡装配与 5 秒变化刷新；`lib.rs` 与 `assistant.rs` 的实际发送入口调用该模块。
- `apps/bob-app/src/components/ProjectContextPane.vue` 与 `kernel-bridge.mjs`：网页来源和任务卡读回；Android 宿主 context RPC 仍未接通，不等同手机可扫描远端工作区。
- 同一用户原文沿既有派发回执处理，任务卡引用不是另一套执行状态；验收范围唯一见 [CURRENT_STAGE](CURRENT_STAGE.md)。

### 节点统一认证与连接入口

- `crates/bob-node/src/node_access.rs`：节点身份、机主验证、一次性邀请、持久设备凭证及撤销。
- `apps/bob-app/src/NodeConnect.vue` / `node-connection.mjs`：地址探测、密码验证、Vault 保存与手机邀请；由 HomeConnection 接入。
- `crates/bob-runtime/src/node_pairing.rs`：兼容扫码兑换、禁止新节点隐式密钥同步与不确定发送重放。
- `crates/bob-runtime/src/dsh_transport.rs`：仅字面回环地址允许本机 HTTP/WS；远端保持 TLS。

### BP4-06 原会话增量候选

- `crates/bob-runtime/src/agy_index_probe.py`：原 ID 续聊驱动、目标端 JSONL 管道、私有 SQLite 请求/事件与未知执行核对；`agy_directory.rs` 依据宿主授权路由。
- `crates/bob-node/src/lib.rs` / `apps/bob-app/src/kernel-bridge.mjs`：共用 app_native_events 游标读取；`components/DshSessions.vue` 展示原会话正文、处理中及真实增量。不是 SSE 或已完成的 Tauri 手机接线。
- `crates/bob-runtime/tests/test_native_stream.py`：幂等、同会话竞争、恢复失败拒绝新建、死进程未知、AGY 格式、Pi 截断、角色隔离与 `workspace_auto`/`full_auto` 权限回归。实际节点/浏览器范围见 [CURRENT_STAGE §2.2](CURRENT_STAGE.md)。

### 外部 Bot 受限入口

- `crates/bob-node/src/bot_access.rs`：MCP认证接入、工具声明、结果封装及审计；不再承载关联业务规则。
- `crates/bob-node/src/project_service.rs`：传输无关的受限项目操作与字段白名单；调用既有内核查询及授权写入。
- `crates/bob-kernel/src/project_links.rs`：机主与Scoped调用共用关联保存事务，统一Owner/版本CAS及原项目范围检查。当前源码候选，未编译验收。
- `scripts/provision-bot-account.py`：本机机主初始化受限账号，专用凭证写私密文件，只保存摘要；不访问网络、不覆写已有账号。

### WP-E1-M 主助理长期连续性

- `crates/bob-kernel/src/assistant_context.rs`：记忆作用域/来源、读取依赖、纠正遗忘边界、历史召回、阶段摘要、逐问题清单；测试在 `crates/bob-kernel/tests/assistant_context.rs`。
- `crates/bob-runtime/src/assistant_context.rs`：绑定真实请求的记忆和历史工具、逐项回答及收尾覆盖；`native_harness.rs` 组装上下文、限制补核对工具并检查审批恢复边界。
- `personal_ops.rs` 复用既有记忆列表/遗忘操作；`kb_search.rs` 按源 revision 复用索引。节点沿既有主助理入口接入，不新增外部 Bot 记忆权限。

### WP-UX1 主助理首屏极简入口与自然语言直录待办

- `apps/bob-app/src/assistant-home-entry.mjs`：冷启动默认主助理入口决策（保留 1 键恢复目标）、桌面端双侧栏焦点收敛开关判定、今日/未完成待办计数（仅计 `kind === 'todo'`）。
- `apps/bob-app/src/quick-todo-parser.mjs`：零副作用自然语言直录待办解析（显式前缀识别、常用中英文日期/时刻提取、严格遵循 `todo-calendar.mjs` 日历契约、ASCII 词边界匹配活跃项目）。
- `apps/bob-app/src/composables/usePersonalOps.mjs` · `useChatSession.mjs` · `useModelHub.mjs`：主助理一键恢复（`resumeLastWorkSession`）、`captureQuickTodoFromComposer` / `undoQuickTodoFromComposer`（显式前缀无条件消费 + `draftMutationEpoch` 草稿竞态与防复活持久化）及 `send({ directText })` 起步提示隔离。
- `apps/bob-app/src/App.vue` · `components/PrimaryChatPane.vue`：主助理桌面工作区侧栏默认折叠与顶栏切换、恢复横幅、底部「记待办」按钮（带附件禁用）与即时撤销回执、静默待办统计及起步芯片。

### WP-UX2 无边框桌面外壳、统一目录与项目弹层（BOB-D-023）

- `apps/bob-app/src-tauri/tauri.conf.json` · `capabilities/default.json` · `src/lib.rs`：启用桌面 `decorations: false` + `shadow: true`（保留默认原生 `dragDropEnabled`）及窗口控制权限，新增 `app_conversation_move` Tauri 命令。
- `crates/bob-kernel/src/catalog.rs` · `crates/bob-node/src/lib.rs`：新增 `move_conversation_to_project` 与 RPC `"app_conversation_move"`，事务内更新会话所属项目并拒绝对 `assistant:*` 或非法目标 ID 操作。
- `apps/bob-app/src/desktop-window-controls.mjs` · `components/DesktopWindowControls.vue` · `components/DesktopWelcomeOverlay.vue`：桌面端自绘三键与顶栏拖拽（模块级引用计数维护 `is-desktop-frameless`）及严格核验保存确认的 2 步桌面欢迎流。
- `apps/bob-app/src/navigation-ia.mjs` → `App.vue` 双端五栏；`components/NavigationDrawer.vue` → `ConversationDirectory.vue` → `composables/useConversationDirectory.mjs` 与 `conversation-directory.mjs` 共用目录投影。`views/WorkView.vue` 提供项目详情、指针拖拽/下拉改绑及设置嵌入。门禁：`apps/bob-app/tests/ia-and-orphan-gate.test.mjs`。

<a id="file-intake-map"></a>

## 文件收件相关的既有代码（BOB-D-022）

| 现有职责 | 入口 | 接入时的边界 |
| --- | --- | --- |
| 私有文件收件内核 | [内核](../crates/bob-kernel/src/file_intake.rs)（[类型](../crates/bob-kernel/src/file_intake/types.rs) · [迁移](../crates/bob-kernel/src/file_intake/migrations.rs) · [本地文件操作](../crates/bob-kernel/src/file_intake/fs_ops.rs) · [检索与撤销](../crates/bob-kernel/src/file_intake/search_and_undo.rs)） · 独立 SQL（[0001](../crates/bob-kernel/migrations/file_intake/0001.sql) · [0002](../crates/bob-kernel/migrations/file_intake/0002.sql) · [0003](../crates/bob-kernel/migrations/file_intake/0003.sql) · [0004](../crates/bob-kernel/migrations/file_intake/0004.sql)） · [内核测试](../crates/bob-kernel/tests/file_intake.rs) · [节点测试](../crates/bob-node/src/inbox_triage/file_intake_tests.rs) | 仅显式打开私有元数据库；绝不调用裸 `std::fs::rename`；不得加入普通库迁移、通用收集或自动导出 |
| 桌面 Unsorted 入口 | [Tauri 命令](../apps/bob-app/src-tauri/src/file_intake_commands.rs) · [主模块注册](../apps/bob-app/src-tauri/src/lib.rs) · [Unsorted 面板](../apps/bob-app/src/components/FileIntakePanel.vue) · [前端控制器](../apps/bob-app/src/file-intake-controller.mjs) · [桥接](../apps/bob-app/src/kernel-bridge.mjs) · [Home 路由](../apps/bob-app/src/home-mode.mjs) · [控制器测试](../apps/bob-app/tests/file-intake-controller.test.mjs) | 严格仅本机执行（绝不走 Remote Home），显式入口切换进入，不改动也不自动触发聊天 `attachment-upload.mjs` |
| 普通收集箱与分拣 | [InboxView](../apps/bob-app/src/views/InboxView.vue) · [运行时](../crates/bob-runtime/src/inbox_triage.rs) · [节点](../crates/bob-node/src/inbox_triage.rs) | 可复用导航与模式切换，禁止把私有条目转成普通 Spark |
| 通用检索与设备导出 | [kb_search](../crates/bob-kernel/src/kb_search.rs) · [personal_ops](../crates/bob-kernel/src/personal_ops.rs) · [归档导出](../crates/bob-kernel/src/archive.rs) | 检查索引重建、标签提取、两处同步包与本机迁移归档出口 |
| 图片和任务成果 | [capture_media](../crates/bob-kernel/src/capture_media.rs) · [0001 成果约束](../crates/bob-kernel/migrations/0001.sql) | 图片附件有独立上限，已有任务版本按身份引用 |
| 回执和项目目录 | [outbox](../crates/bob-kernel/src/outbox.rs) · [project_registry](../crates/bob-runtime/src/project_registry.rs) | 复用未知结果对账原则，先核对目录来源 |

以上是现有接入点。新增文件实体的约束见[文件契约](wiki/file-intake.md)，未声明存在对应生产表。
