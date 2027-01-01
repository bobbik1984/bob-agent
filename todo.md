# todo — 需求池（仅保留未完成与待补尾缺口）

> **记录准则**（遵循工作区《项目开发与文档统一标准》§3.7）：
> 1. **已完成项** 一律归档至 [docs/archive_done.md](docs/archive_done.md)，不在本文件堆积战报；
> 2. **已获得的能力与验收标准** 统一登记于 [docs/FEATURES.md](docs/FEATURES.md)；
> 3. **当前排期施工步骤** 唯一维护于 [docs/CURRENT_STAGE.md](docs/CURRENT_STAGE.md)；本文件仅保留**尚未解决的需求、缺陷与部分完成项（`[/]`）的剩余缺口**。

---

## 〇、当前唯一产品主线：`WP-P1` 个人信息获得、检索与使用（继承 `WP-U1`，`BOB-D-025`）

> 详情与退出门唯一见 [CURRENT_STAGE §2.8](docs/CURRENT_STAGE.md#wp-p1) 与 [BOB-D-025](docs/DECISIONS.md#bob-d-025)；以下复用既有 `WP-U1` 实现与验收记录，不重复立项：

- [/] **`WP-P1.1` 完成既有 `U1-D` 桌面交互冒烟与本人真实试用**：以商业项目报价/修订文件与设计参考图素材跑通 `WP-U1` 离线候选，记录操作负担、找回准确度、错版与权限缺口（不绕过 `U1-D` 试用直接重构收件系统）。
- [/] **`WP-P1.2` 分域隔离与最小统一授权联邦检索**：离线核心实现、跨端复制删 note 保底归属、Worker 作用域收口、对外草稿密级过滤与 Top-K 原子 `readers` 均已通过 3 轮 Codex 复审与回归（`APPROVE COMMIT`）；剩余实景联调并入 `WP-P1.6`。
- [/] **`WP-P1.3` 持续委托收件与指定工作目录增量整理**：离线核心实现（`file-intake` v5、嵌套同步盘与祖先链重验、到点过期/撤销排搜、单日覆盖与截断盲区报告）已通过 Codex 复审（`APPROVE COMMIT`）与 `standing_watch` 9/9 + `file_intake` 17/17 回归；待并入 `WP-P1.6` 实机验收。
- [/] **`WP-P1.4` Android 低阻力信息入口**：Phase 1（`ShareIntakePlugin.kt` 系统分享接收 + 本地隔离不可同步存根 + 纯内存一次性分享底栏）离线回归与 Codex 复审全绿；待真机 APK 实测及专属收藏/授权日历扩展。
- [/] **`WP-P1.5` 模糊视觉线索检索与业务版本关联**：离线核心实现（独立视觉线索表零进 `kb_fts`、云视觉与受限双闸、零跨项目 BM25 侧信道、复合时长/日历防误算与 `ExternalDraft` 底线/前驱脱敏）已通过 Codex 复审（`APPROVE COMMIT`）与 `visual_and_version_index` 8/8 回归；待并入 `WP-P1.6` 实机验收。
- [/] **对话队列 / 立即介入（Steer）/ 停止暂停队列交互升级（对齐 `ry`/`bot`）**：主对话与远端会话全套交互（忙碌排队、逐条独立「立即介入（Steer）」中断续接、停止暂停队列、逐条「现在发送 / 编辑 / 删除」、诚实技术限制披露与 `P0-5` 隔离）已通过 Codex 复审（`APPROVE COMMIT`）与前端 369/369 回归；待真机/线上实测。
- [ ] **`WP-P1.6` 四个真实日常场景端到端验收**：验证设计门头参考图找回对比、品牌免租条件溯源与内外隔离起草、行程票据区分与日历盲区诚实提示、以及手机收 PDF 交电脑比对 Excel 差异四条完整链路。

---

## 一、`WP-E1` 线上实景闭环与桌面 / 手机用户终验

- [/] **`WP-E1.1` 常驻节点无头浏览器真实办公站点接管验收**：在常驻节点（含 `fonts-noto-cjk` 与 `0700` `--user-data-dir`）选取 3～5 个真实办公站点（测试账号），跑通自动浏览 → 手机 390px `<VirtualBrowserModal />` 接管 → 重启 Cookie 保活 → Routine 复跑并落盘证据。
- [/] **`WP-E1.4` 对话现场生成小组件真实商业 LLM 调优**：用真实商业模型完成 ≥2 个白领实用小组件“生成 → 无闪烁首帧 → 3 分钟内微调 → 保留及超时/重启回退”全流程实测录屏/日志。
- [ ] **主助理连续性与长期记忆用户终验（`WP-E1` / `WP-E1-M`）**：桌面/手机浏览器视觉与真机终验；后续演进补充独立离线副本记忆元数据同步、来源/作用域专门编辑 UI、FTS5 逐行增量索引、跨项目语义检索与长期 Worker 逐子问题结果自动对账（见 [CURRENT_STAGE §1–§2.1](docs/CURRENT_STAGE.md)）。
- [/] **Android 新版覆盖安装与真机终验（等待用户连机通知）**：安装 `dist-release/Bob-1.0.2-57ccf09.apk`（GitHub Release `v1.0.2-57ccf09`，或待 `c76355f` CI 包就绪后一并安装）后的真机复核——状态栏安全区、手势返回栈、水滴与手机键盘高度缩放、三天日历触控拖动、已完成待办按年折叠、零对话项目/测试归档跨端同步、新建任务丝滑流、Remote Home 模型目录同步与 OpenAI Key 状态联动、对话队列/停止/进度条三件套、全端会话改名与 `ry` 工作会话过滤、真实 BYOK 断网/重开（`RV-11`），以及连接卡片/按消息定位的文件预览（详见 [CURRENT_STAGE §2.1](docs/CURRENT_STAGE.md)）。

---

## 二、`BP4` 设备入口、多 Harness 监管与策略扩展矩阵

- [/] **`[WP-H1]` 移动端「独立主脑 / 远端 Home 中枢」显式切换（`BOB-D-019`，前基线标签 `v1.0.2-pre-d019`）**：
  - `[x]` `WP-H1.1`：已完成整端 `Standalone` / `Remote Home` 模式开关、`node_role: "home"` 探测确认提示、`app_remote_home_rpc` 安全代理与 `native-bridge.mjs` 核心 RPC 路由；
  - `[x]` `WP-H1.2`：已完成零密钥幂等本地归档导出/导入（`bob-kernel::archive` + `app_home_archive_import`）及 Tauri Remote Home 模式下 Jarvis 流式对话代理（`app_remote_home_stream` + `useJarvisHome.mjs`）；
  - `[x]` `WP-H1.3`（代码与网关路由）：已完成断网本地 `remote-home-outbox.mjs` 缓存与重连/手动 FIFO 幂等上送，以及 VPS2 Caddy `/api/jarvis/v1/*` Bearer 放行规则与线上 `401` 探活验证；
  - `[/]` `WP-H1` 收尾门禁：VPS2 `bob-online`（`c76355f` 已上线，`MainPID 4137960`）与签名 APK（`57ccf09`，`dist-release/Bob-1.0.2-57ccf09.apk` / GitHub Release `v1.0.2-57ccf09`）已发布，剩余 **Android 真机端到端验收**。
- [/] **`BP4-06` 外部独立 CLI 实时旁观与多工具全事件故障矩阵**：补齐独立 `Claude` / `AGY` / `Codex TUI` 外部进程实时订阅（须确认官方持久接口，禁提取凭据/刮屏）、`DSH` 待问答交互全链路、`Codex` 缺轮次 `unknown` 权威核对与整机掉电故障恢复矩阵（详见 [CURRENT_STAGE §2.2](docs/CURRENT_STAGE.md)）。
- [/] **统一决策卡闭环（Codex `requestUserInput` + Claude `AskUserQuestion` + DSH 提问）**：已完成 `crates/bob-runtime/src/agy_index_probe.py` 对 `codex app-server` `item/tool/requestUserInput` 与新建会话首轮放行的捕获与 `answers` 回传（含 `custom:` 自由补充答案及 `test_codex_user_input.py` 单测通过），并在 `DshSessions.vue` 将多选项与自定义补充收口至悬浮决策卡；剩余：在真实运行中的 Codex 远端会话里触发 `requestUserInput` 并联动手机 Web Push 实机复测。
- [/] **`BP4-07-TP4` 工具启停策略扩展验证与单节点工具限制**：真实审批等待中途停用工具、长任务取消确认、离线节点断网恢复同步与移动端设置开关；跟踪处理 `VPS3` AGY `1.5.10` ACP 实景验证 / `DSH` 服务接线 / `VPS2` Pi 模型配置与远端无效目录错误穿透。
- [ ] **`X1T` Claude 官方 `statusLine` `rate_limits` 真实持续显示**：等待并验收真实 `rate_limits` 回调写入持续额度菜单。
- [/] **`BP4-01/02/03` 跨设备工作区交接与成果渲染补全**：真实跨节点文件/dirty 素材交接与跨实例关联同步；`Codex`/`Claude`/`AGY` 原会话文件链接映射（已完成 `sandbox:` URI 规范化、CSV 表格预览与原生 PDF 降级渲染）与复杂 Office（依赖暂缓）实际渲染及不可变 `ArtifactVersion` 历史快照。
- [/] **统一成果存储、冷热分层与配额水位线「打包拷走」闭环（2026-12-27，见 [ARCHITECTURE](docs/ARCHITECTURE.md)）**：
  - `[x]` Step 1（展示层与安全预览对齐）：Google Drive 中转 `.html`/`.csv`/`.md`/`.json` 已支持沙箱隔离内联打开（`CSP: sandbox allow-scripts allow-forms allow-popups`，无 `allow-same-origin`），对话内 Google Drive 卡片视觉已与方案 B 暗色/亮色中性体系及本地图片卡统一；
  - `[ ]` Step 2（可插拔 `storage_relay` + `rclone` 通用适配器）：将 `gdrive_relay.rs` 抽象为统一 `storage_relay`（默认 `local`，可选挂载宿主机 `rclone` remote / `gdrive-sa` / `s3-r2`）并在「设置 → 存储」提供按需开关与连通性检测；
  - `[ ]` Step 3（双阈值水位线预警 + 零落盘流式 `.zip` 打包拷走与冷热自动回退）：落地预设配额（`85%`/`100%`）与宿主机磁盘警戒线（`>85%` / `<5 GB`）巡检、主助理方案 B 清理提醒卡、零落盘流式打包下载 + 两步确认释放、`released_local` 缩略图残影态，以及已配云盘节点的“校验远端归档 → 释放本地副本 → 点击流式回拉”冷热闭环。
- [/] **`BP4-04/05` 主对话任务草案卡前端挂载**：在主对话 UI 补齐 Observe/Ticket 草案确认卡与低置信度（`< 0.90`）复核提示交互。
- [ ] **主助理自然语言代建会话与设备元数据增强**：主助理自由文本直建指定设备工具会话（与侧栏表单复用同一校验）；设备标识补齐可靠友好名、硬件类型与最后观测时间，区分连接 Home 与执行节点。
- [ ] **普通用户跨工作节点“零 SSH / 零手工配 Tailscale”极简配对接入断层（2027-01-01 新增）**：当前线上 Bob Home 二维码已打通手机 APK 扫码直连，但把其它电脑 / 工作节点（PC / Mac / Linux 服务器）挂载到 Bob Home 仍依赖手工 SSH 与 Tailscale 配置；需补齐面向普通用户的桌面/CLI 一键配对码或扫码入网向导（含中继/内网穿透引导、自动注册节点能力与算力标签），消除从“手机连 Home”到“挂载多台工作节点”的体验断层。

---

## 三、个人事务、收集箱（`BOB-D-014`）与多参谋长外部消费端

- [/] **单一收集箱与每日幕僚长分拣 Step 4 闭环（`BOB-D-014`）**：落地每日定时分拣触发、确认后自动写入常驻/PC 项目 `todo.md`（离线 PC 显示 `Waiting for PC`）、知识笔记「展开这个想法」一键进对话，以及旧 Dashboard `#inbox` 重定向；待确认 4 项默认值（`21:00` 合并未处理 / V1 100% 人工确认 / 先文字图片后语音 / 旧入口保留 30 天）。
- [/] **零摩擦「随手一甩」智能归类（链接 / 想法 / 待办免手动分类）**：已完成主对话无前缀实时分流（`quick-todo-parser.mjs::classifyUniversalDrop` + `usePersonalOps.mjs` + `useChatSession.mjs` + `PrimaryChatPane.vue` 轻回执条支持「转待办 / 转灵感 / 写入知识 / 改为对话 / 撤销」且不误劫持普通提问）、纯 Rust 多源链接解析与 Quick Triage RPC（`crates/bob-node/src/link_triage.rs` 支持 YouTube oEmbed、微信公众号防抓降级、GitHub 与通用网页 + Flash LLM 增强，附单测全绿）；剩余：真机/浏览器粘贴真实微信公众号与 YouTube 链接联调复测及手机系统分享直传。
- [/] **外部 Bot（`grok_bot` / `meta_muse`）消费端全闭环验收（`BOB-D-017`）**：消费端真实接入验证语义待办修改及 `bob_briefing`/`bob_order_submit`/`bob_orders` 派单回执、配对手机端读回，以及后续按需评估账号管理 UI 与待办完成/删除接口（严禁开放节点执行）。
- [ ] **跨端体验补齐项（`RV-13` / `RV-14` / `RV-15` / `RV-19` / `RV-21` / `XP-02`）**：闪念项目选择搜索框、`capture_media` 原图跨 Home 同步、Windows Toast / Android 到期提醒通知、`conversations`/`messages` FTS5 全文检索与对话内拍照传附件、`App.vue` 宽屏持续模块化，以及用纯 Rust `rustls` 客户端替换桌面端 `curl` 子进程。

---

## 四、`BOB-D-016` 后续进化波次（`WP-E2` → `WP-E4`）

- [ ] **`[WP-E2]` 白领办公文档深度处理与高频 IM 触达**：`BobNativeHarness` 内置纯 Rust 解析与生成 **`.pdf` / `.xlsx` / `.docx` / `.csv`** 并直通 `V1→V2` 批注审阅；落地标准化 `ChannelAdapter`（飞书 / Telegram / 官方微信桥增强）。
- [ ] **`[WP-E3]` 三路径零门槛安装体系与桌面扫码直连**：CI 发布含 Chromium 与中文字体的多架构镜像与静态二进制，升级 90 秒单行交互引导脚本与 1Panel / CasaOS / NAS 模板；完善桌面端托盘首次启动 3 步向导与对手机扫码直连。
- [ ] **`[WP-E4]` MCP 连接器客户端与 `QuickJS` 插件扩展体系**：`bob-runtime` 实现纯 Rust MCP Streamable HTTP + OAuth 2.1 客户端（写操作默认 `SideEffect`）；将 `FeatureStore` 升级至内嵌 `rquickjs`（`16MB` / `500ms` 沙箱）并以「能力目录」统一呈现，保持零 Node.js 必经依赖。

---

## 五、开源通用化（`BP6`）与前身项目待办备忘

- [ ] **`BP6` 开源发行与去个人化收尾**：选定 `LICENSE`、依赖许可证审计与 Git 历史 secrets 扫描；彻底核查去个人化配置注入（`BOB-D-007`）、跨设备凭据迁移（若在 `BP6` 立项）威胁模型，以及 `0.9.x`（`bob.db`）旧库迁移、无服务器 Android 后台提醒边界与费用可见性面板；明确是否需要 Google Drive 只读文档镜像。
- [ ] **前身项目文档清理备忘（回原仓库执行，不在本仓库直接修改）**：
  - 旧 Online 统一提案 §2 中“worktree 注册项可 prune”改为“禁止 prune（含 2707 项已备份未提交改动）”；
  - 旧 Online `ONL-D-005` 仍写 VPS3 为 Core，需标明已过期；
  - 旧 App `docs/contracts/bob_cloud_agent_interchange.yaml` 标为 `superseded`。

---

## 六、待用户拍板：PM 视角体验升级（借鉴 T3 Code）与多节点运维减负（候选清单）

- [ ] **A1 · Inbox-Zero 三态任务列表（「待拍板 / 推进中 / 已结案 Settle」）**：借鉴 T3 Sidebar V2，将活跃任务卡片置顶，结案项目一键沉入折叠区，避免 100+ 历史项目平铺干扰注意力（`BOB-D-021`）。
- [ ] **A2 · 交付验收摘要卡（PM 版 Diff 转译）**：将远端节点返回的修改记录转译为「做了哪几件事 + 实测是否通过 + 成果预览链接 + 一键批准/打回」首屏卡片，代码 Diff 与命令流水收进二层详情。
- [ ] **A3 · 右侧轻量「随手追问副窗」（Side-Chat + Bring back）**：审阅大任务时在不污染主上下文的前提下旁开副窗追问细节，有结论后再一键带回主线。
- [ ] **A4 · `Cmd+K` 全局快速跳转与同屏常驻成果预览**：支持快捷键一键直达任意项目/会话/待办，并把网页、图表与文件预览固定在对话旁。
- [ ] **B1 · 多节点 CLI 版本巡检与一键审批升级**：基于现有 `tool_inventory` 版本观测，增加主 Agent 定期对比与确认后并发升级各节点（`VPS2` / `VPS3` / `X1T` / 按需纳入 `X1C` 与 GPU 节点）CLI 及模型缓存的能力，并收口各端工具只装主力 1–2 个。
- [ ] **B2 · `bob-node` 标准 MCP 适配入口（可选外部控制面）**：借鉴 `t3-mcp`，在 `bob-node` 之上提供薄封装 MCP Server，允许受权外部 AI 客户端标准调用节点状态与会话控制（`WP-E4` 前置可选）。

---

## 七、个人主权 OS、基因图谱与可靠执行演进计划（`BOB-D-024` + `GENOME`）

> 架构基因图谱见 [docs/GENOME.md](docs/GENOME.md)，详细改造路线与交叉评审吸收见 [docs/wiki/chief-of-staff-evolution.md](docs/wiki/chief-of-staff-evolution.md) 与 [交叉评审记录](docs/evidence/2026-12-18-bob-d024-cross-review.md)。

- [ ] **`BOB-D-024 / P0` · 不可自毁脑干加固、引导信任与可靠执行（含 `G0–G1` 复现基石）**：先修 `load_store`/`PushStore` 静默清库、补 `sync_all`/`revision` CAS/`Dispatching` 意图态与 `delegation_id` 投影关联；补齐统一 Bootstrap/设备吊销与 `home_epoch`、脱离外围插件的最小安全模式入口与 `bob.phenotype/v1` `Phenotype Engine`；将解除 `jarvis.rs:932` 锁内 IO 与主对话误截流提前至 P0；改造 `orchestration.rs:870` 双轴恢复与副作用 Check-Before-Retry；收紧 `orchestration.rs:656` 为 `request_id` 绑定与三类确定性 `VerificationSpec`；单向隔离外部 3D 平台待办（含清理既有遗留 `TODO-20261216-01`）。
- [ ] **`BOB-D-024 / P1` · 弹性多脑编排、显式续接与风险胶囊**：按 1 模型切分 ↔ 2+ 异构参谋部自动编排并积累实绩档案；支持胶囊/卡片显式跨任务续接；将 `PrimaryChatPane.vue:168` 扩展为风险优先全局胶囊；在 `PushStore`（Webhook 进 Vault）上跑通按“最晚安全介入时间”触达（Discord 渠道可选解耦）。
- [ ] **`BOB-D-024 / P2–P4` · `GENOME` 自生长、负空间巡逻与组织复利**：迁出膨胀步骤并落地表型叠加层（Anti-Fork-Hell）与 30 天凋亡修剪 + Watchlist（`P2`）→ 持续世界模型与负空间巡逻（`P3`）→ 主理人判例法与多模型读取 `GENOME.md` 复现参考表型 `Phenotype-001`（`P4`）。

---

## 八、首月聚焦验证与产品策略调整（2026-12-26 L3 辩论收敛；2026-12-29 按 `BOB-D-025` 延后外部招募）

> 来源：结合三档辩论与代码核对收敛的聚焦方案，详见 [product-positioning-and-gtm-study.md](docs/wiki/product-positioning-and-gtm-study.md)。**2026-12-29 更新（`BOB-D-025`）**：已完成的单页 HTML 返修复验台与规则导出能力保留在主干可用；**外部 5–10 人招募与 4 周商业化对照试验延后**，近期唯一产品主线收敛为上文 **`WP-P1`（先服务好第一位真实用户）**。

- [/] **版本验收契约闭环与单稿防造假修复**：修复 `WorkView.vue` 单稿捏造重复 `V1/V2`、`ArtifactRevisionReview.vue` 看旧稿误批新稿、`useOnlineWorkNode.mjs` / `kernel-bridge.mjs` / `direct_llm.rs` / `bob-node` 透传丢失 `versionId`/`verdict`/`note`/`annotations` 及字段名不匹配问题；后端硬拒绝缺失 `verdict`（`400`）与过期版本（`409 STALE_VERSION_MISMATCH`）并返回 `published: false` 验收回执（剩余：真实客户端/服务端对客 HTML 联调复测）。
- [/] **首月 MVP · 单页 HTML 跨 Agent 返修复验闭环**：已完成纯 Rust 跨 Agent HTML 语义复验引擎（`crates/bob-node/src/html_review_guard.rs`）与前端沙箱预览工作台（`HtmlDeliveryReviewPanel.vue` 挂载于 `WorkView.vue`），已通过 5 类核心边界场景自动化单测——① 已确认区重排移位不误报（`relocated_ok`）、② 已撤下旧文案复现告警并附原话出处（`violation`）、③ 页内多个相似控件请求人工点选澄清（`needs_clarification`）、④ 新旧客户确认冲突提示（`rule_conflict`）、⑤ 旧标签页 V2 与 V3 并存禁止误批且严格区分验收与发布（`published: false`）；剩余：带真实客户脱敏页面完成端到端交互试用。
- [/] **项目级已确认规则（个人判例）结构化管理与可导出契约**：已完成按项目持久化规则库（`data/review_rules/<project>.json` + `app_html_review_rule_*` 6 项 RPC），强制默认仅当前任务生效、推广至项目须显式勾选确认，支持启用/停用/删除及一键导出完整 JSON（`bob.review-rules/v1`）/ Markdown 与脱敏空白模板；剩余：与竞品对照试验中验证外部工具读取导出规则的一致性。
- [/] **60 秒真实流程演示与 4 周配对对照试验（5–10 名对客开发者/工作室主理人）**：已完成 Phase 3 自动化对照基准工具（`scripts/html-review-ab-benchmark.py` 在线 5/5 场景实跑留痕 `docs/evidence/2026-12-27-phase3-ab-baseline.json` 及可导出竞品规则对照包 `docs/evidence/ab-trial-kit/`）与 4 周外部对照试验手册/60 秒录屏分镜（`docs/wiki/phase3-ab-trial-playbook.md`）；剩余人工门禁：录屏 60 秒真实流程演示、招募 5–10 名外部用户完成 4 周真实配对对照（以完全相同的可导出旧记录对比 Bob 与原工具，按改判条件决策）。
- [/] **对外口径清洗、品牌检索核查与开源发版前置（`BP6`）**：已完成开源去个人化与密钥自动审计（`scripts/bp6-open-source-audit.py` → `docs/evidence/2026-12-27-bp6-audit.md`，0 真实密钥泄漏、清除前端占位域名与探针个人路径）、核实 `IBM Bob` 商业同名冲突（`ibm.com/products/ai-coding-agent`）、发布透明隐私与数据流说明（`docs/wiki/privacy-and-data-flow.md`）、修复损坏的 `deploy/Dockerfile` / `deploy/docker-compose.yml` / `deploy/Caddyfile.example` 并补齐 `deploy/1panel/docker-compose.yml` 与 90 秒 Linux 安装脚本 `scripts/install-bob-node.sh`、并在复验工作台内置 3 套脱敏通用规则模板；剩余人工拍板：最终主品牌名与副标题、根目录 `LICENSE` 选择（推荐 `Apache-2.0`）。
- [/] **Agent 友好零门槛安装与手机双兼容扫码直连（2026-12-27 新增最小入口）**：
  - `[x]` **最小可用入口（直接服务 Phase 3 试用）**：已在 `crates/bob-node/src/main.rs` 补齐只读自检 `bob-node doctor --json` 与自注册 `bob-node onboard --json`（自动登记当前项目与安装 Agent）；在 `node_pairing.rs`、`qr-image-decoder.mjs` 与 `http-bridge.mjs` 补齐 **Web + App 双兼容 `#pair=` / `#setup=` 链接**（手机自带相机扫直接进网页且自动从地址栏抹除令牌，Bob App 扫同一二维码直接绑定）；新增 `AGENT_INSTALL.md` 与 `README.md` 顶部入口（用户只需对 WorkBuddy / DSH / Codex / Claude 说「帮我装一下这个 + 链接」）；新增 `.github/workflows/release-bob-node.yml`（预编译 Linux 单二进制压缩包 + GHCR Docker 镜像）。
  - `[ ]` **延后至 Phase 3 实人验证过关后再做（严守首月聚焦纪律）**：网页内嵌托管 `cloudflared` 守护进程启停、3 屏图形化首次引导向导动画与各云市场/面板商店正式上架。
- [ ] **暂缓扩张项（待首月复验达标后再启）**：多平台云市场一键铺设（1Panel / Zeabur / Railway）、OpenClaw 2C2G/4G 共存实测教程、更大范围远程控制与泛用长期记忆扩张。
