# Bob — 架构基因图谱（`GENOME.md` · `v0.3 candidate`）

> 状态：**`candidate`（已完成首轮 `Phenotype-001` 独立盲测压审并将 `v0.2` 缺口补齐至契约级 `v0.3`；但 `0.1` 源码基座尚存在未交付前置能力，尚未完成洁净环境实机 `R01–R10` 全绿复现前，严禁晋升为 `accepted`）**。
> 阅读对象：**人类主理人与一切受权协助 Bob 发育、部署、校验的顶级大模型（GPT / Claude / Gemini / DeepSeek 等）**。
> 核心哲学：**Born ready. Grows with you. Always yours.（生而可用，随你生长，永远属于你。）**
>
> **诚实契约边界**：下文定义的引导阶段、身份协议、YAML Schema、状态机与验收证据格式构成**完整目标协议规范**；凡标注或对应 `0.1` 基座尚未实现的部件，具体落地与已验/未验边界唯一以 [复现盲测报告](evidence/2026-12-18-genome-phenotype001-repro-test.md) 与 [CURRENT_STAGE](CURRENT_STAGE.md) 为准。

---

## 00 · Bootstrap & Capability Baseline（空白环境引导协议）

### A. 必须由人类提供的外部前提（`MUST NOT` 由模型臆造）

| 外部输入 | 必需阶段 | 安全来源与原则 |
|---|---|---|
| 官方可信安装产物与完整性校验 | `B00` | 官方发布包校验；禁止来源不明二进制 |
| 首个 Owner 本机确认 | `B01` | 本机交互创世身份 |
| 至少 1 个模型授权（BYOK） | `B02` | 仅存边缘 Vault（无可用模型时允许仅本地历史查阅，绝不私自下载本地大模型替代） |
| 常开云主机授权 / 域名与隧道权 / Mesh 控制权 / 冷存储权 / 云 GPU 预算 / 专有软件许可 | `B03`～`B12` | 仅当 `Phenotype` 需要对应能力时逐项向人类申领，严禁私自申请付费资源 |

### B. 标准幂等引导序（`B00` → `B14`）

每个阶段均声明 `stage_id / depends_on / required_inputs / required_capabilities / human_approval / success_probe / failure_policy / rollback / resume_policy`（失败后遵循 `reconcile_before_retry`，严禁盲目重跑建出重复身份）：

| 阶段 | 动作 | 硬完成条件 |
|---|---|---|
| **B00** | 校验安装产物、系统能力与只读基线 | 环境探针通过 |
| **B01** | 首台设备创世初始化，生成本机密钥并建立 Owner | Owner 身份与安全模式恢复入口成立 |
| **B02** | 无云节点 Standalone 自检（区分联网 BYOK / 断网只读 / 安全模式） | `R01` 通过 |
| **B03** | 创建唯一权威 `Home Hub`（生成 `home_id` + `home_epoch`）并与 Owner 双向确认绑定 | Owner ↔ Home 可信注册成立 |
| **B04** | 部署反代、出站控制面隧道与四路径鉴权分流 | `R02` 通过 |
| **B05** | 在独立控制入口引导 Mesh 控制面并生成节点加入策略 | 独立 Mesh 控制与数据面可达 |
| **B06** | 逐台配对桌面、副脑、执行云节点与本地 GPU 节点，签发 `node_role` | `device_id + node_role` 入库且AUDIT可查 |
| **B07** | 配置双路径健康探测并注入断代理故障演练 | `R03` 通过 |
| **B08** | 移动端确认 `Standalone → Remote Home` 与零密钥归档导入对账 | `R04` 通过 |
| **B09** | 初始化 Home `ModelHub` 动态目录、弹性多脑策略与额度独立采集 | `R05` 通过 |
| **B10** | 挂载本地/远端原生 CLI 适配器，验证五动作与 L1/L3 权限交集 | `R06` 通过 |
| **B11** | 建立热数据白名单同步与冷存储内容哈希 Manifest 管线 | `R08` 通过 |
| **B12** | 注册本地 GPU 队列与云端按需 GPU 生命周期及孤儿回收器 | `R07` 通过 |
| **B13** | 启用云浏览器 390px 接管握手与 `/api/bot/v1/mcp` 外部参谋门禁 | `R09` 通过 |
| **B14** | 沙箱微应用试跑、内核模拟升级与 `Phenotype` 幂等重放检验 | `R10` 通过 |

---

## 01 · Identity & Non-Goals（物种身份与绝对非目标）

1. **物种定义**：Bob 是**个人主权认知与执行操作系统**——对外保留单一熟悉的交流入口，对内以 `0.1` 不可自毁胚胎起步，依托本基因图谱调动全球多高智大脑与个人算力设备，长成可追溯、可迁移、可复现的专属智能组织。
2. **第 1 天独立成立三种状态**：
   - *无云、联网 + BYOK*：完整运行本地对话、记忆、日程、待办、收集箱、文件收件；
   - *无云、无互联网*：支持本地数据读写、历史查阅、离线意图记录（`unknown/pending` 诚实标注）；
   - *最小安全模式*：脱离一切外围器官独立启动，支持历史查阅、撤销授权与一键回退上一可用快照。
3. **绝对非目标（`MUST NOT`）**：不做多租户 SaaS；不硬编码个人域名/IP/主机路径；不依赖外部 Node.js 运行时；不允许 LLM 修改保护自己的仲裁代码或绕过人类门禁。

---

## 02 · Anatomy（脑干 / 软骨 / 可塑组织三层解剖）

**第一性原则：改动者不能改动裁判（The mutator MUST NOT mutate the referee）。**

- **脑干（Brainstem，严格锁死）**：身份与所有权、`Outbox`、`bob-kernel` 账本/CAS/意图态、系统级凭据 `Vault`、`bob-transport` 传输、预算/SSRF/权限交集仲裁内核、全局变更事务与死人开关自动回滚、最小安全模式启动、审计日志与签名升级通道。LLM 仅只读契约或经能力句柄调用，仅上游发布或人审升级。
- **软骨（Cartilage，版本化兼容契约）**：`bob-node` RPC/SSE/WS 接口、表型解析/重放接口（`Phenotype Engine`）、器官注册协议、只读探针 Schema、跨节点任务/回执信封、`/api/bot/v1/mcp` 总线。
- **可塑组织（Plastic Tissue，完全松绑）**：微应用小组件、多脑调度策略、Mesh/隧道/反代配方、CLI 适配器配置、冷热同步剧本与行业 `Playbook`（3D/地产/研发/投研）。

---

## 03 · Perception（受控只读环境探针协议）

**硬规则：`Capability discovered ≠ Capability authorized`（发现能力永不自动授予使用权），探测结果须带有效期。**

大模型在读写环境前，必须调用或生成符合如下 Schema 的标准化只读探针记录（严禁扫描全盘文档树或提取明文凭据）：

```yaml
schema_version: 1
device_id: "<opaque-device-id>"
observed_at: "<UTC-timestamp>"
ttl_seconds: 300
capabilities:
  gpu: { status: available|unavailable|unknown|degraded|forbidden, vram_mib: 16384 }
  renderer: { status: unknown, reason: "executable_not_verified" }
  mesh: { status: unavailable, reason: "enrollment_required" }
  harness: { status: available, logged_in: false }
permissions:
  gpu_execution: false
  filesystem_write: false
  paid_resource_creation: false
```

---

## 04 · Trust Lifecycle & Client Topology（信任建立、主脑切换与零密钥归档）

### 04.1 Owner / Home / Worker 信任建立协议

- 核心身份对象：`owner_id`、`device_id`、`home_id`、`home_epoch`（Home 主权代次，防止旧 Home 重新夺权）、`node_role`（`home | worker | client`，**Worker 自报 `home` 无效，必须由 Owner 签发**）、`key_id`、`credential_ref`、`path_id`。
- **首次配对 9 步最小握手**：新设备本机生成身份密钥 → Owner 发起限时 6 位配对码（限错误次数、防重放，**仅作引导材料，不作长期信任**） → 新设备提交公钥与随机挑战 → 验证可信指纹/通道 → Owner 显式确认设备身份与 `node_role` → Home 签发限定作用域设备授权 → 双向完成持有密钥证明 → 写审计 → 一次性引导材料立即失效。
- **吊销与轮换**：私钥永不跨端传输；设备失窃或凭证过期支持单机吊销，吊销后即刻拒绝对应 Token/证书与备选路径访问。

### 04.2 移动端主脑切换状态机与零密钥归档（`Standalone ↔ Remote Home`）

- 确定性状态机：`standalone → home_discovered → home_verified → user_confirmed → export_prepared → importing → reconciling → remote_home_active`（失败路径：`migration_failed → rollback → standalone`）。
- **零密钥归档白名单**：仅迁移「对话/消息、待办/日程、收集箱、带来源记忆、授权业务附件、墓碑/版本」；**严格禁止迁移**「Provider Key、设备私钥、OAuth Token、Cookie/浏览器 Profile、旧授权令牌、未批权限」；并内置正文/附件秘密文本扫描拦截。
- **离线 Outbox 最小契约**：每条写入带 `intent_id / object_id / base_revision / sequence / payload_digest / state`；`401/403` 永不静默重试或假称成功；同一业务对象任意时刻保持单权威写入者。

### 04.3 自然对话分流原则（把握 × 猜错代价）

- 在途任务执行期间，主对话入口严禁全局锁内阻塞或无条件劫持输入；
- 对话分流遵循 **「把握 × 猜错代价」** 三态分寸：无关新话题就地直接回答；高把握且可逆低代价的明确续接在锁外异步入队并轻声回响告知（附一键撤回/纠偏）；模棱两可短句或不可逆高影响动作必须先向人类确认半句。

---

## 05 · Network, Reverse Proxy & Home-Router Resilience（四平面组网与反代协议）

### 05.1 四网络平面隔离

1. **公网访问平面**：手机/Web/授权外部参谋（仅白名单路由）；
2. **Mesh 控制平面**：设备入网、身份签发与网络策略（独立引导入口，解决首机尚未入网的引导闭环）；
3. **Mesh 数据平面**：节点间 RPC/Worker 传输（**加入 Mesh ≠ 获得业务或目录写权**）；
4. **外部服务出站平面**：模型/存储/云 GPU/外部平台（按节点能力与代理策略分流）。

### 05.2 反向代理全量路径鉴权矩阵（默认拒绝一切未声明路径）

| 路径类别 | 浏览器 Basic Auth | 终端/调用方认证 | 公网允许 |
|---|---|---|---|
| Web UI | 必须 | 会话凭据 | 是 |
| 客户端 RPC / Jarvis SSE / 浏览器接管 WS | 不拦截 | 必须校验设备 Token + 证书/短时授权（`tunnel` 终结 TLS 时禁轻信未鉴权转发头，须校验设备端凭据与指纹绑定） | 是 |
| 外部参谋 MCP（`/api/bot/v1/mcp`） | 不拦截 | 独立可撤销 `Scoped Bot Token` | 是 |
| 首次配对引导入口 | 专用限流策略 | 限时配对码 + 挑战验证 | 严格受限 |
| 内部管理员 RPC / Mesh 私有管理端口 | 不适用 | 禁止通过公网反代暴露 | **否（仅回环/Mesh）** |

### 05.3 双路径状态机与家庭断代理生存

- **状态隔离**：`PathState`（`unknown | healthy | degraded | unreachable | auth_failed`）与 `DeviceState`（`online | degraded | offline | untrusted`）分离聚合——只要至少一条有效业务路径健康，设备保持在线或退化在线；`auth_failed` 绝不通过换路径绕过。
- **断代理期望**：切断家庭海外代理 VPN 后，**Mesh 控制面、Mesh 节点数据、家庭 GPU 节点注册、国内直连模型、Home 控制信号必须全部保持可达/在线**；需要海外代理的模型明确降级或自动转交具备直连能力的常驻云节点，不盲目重派已在途的未知执行。

---

## 06 · Cognitive Council & ModelHub SSOT（弹性多脑契约与目录热同步）

1. **目录与三方权威分离**：
   - `Home ModelHub` 持有脱敏活跃目录（`catalog_revision / model_ref / provider_ref / upstream_model_id / capabilities / eligible_roles / pricing_ref / status`）；
   - 各执行节点本地 `Vault` 独立持有真实密钥与节点可用布尔位（Home 有 Key 不推导出家庭 GPU 有该 Key）；
   - 经授权的任务账本记录真实实绩与花费（成功率、样本量、返工率、人工纠正率）。
2. **弹性角色分配与背靠背质证规则**：
   - 仅 `1` 模型可用：分角色自审，结果必须诚实标注 `non_independent_review`；
   - `2+` 真正异构模型（非同一上游套壳）：启用三层角色（战略/专业/巡检），一脑可兼多岗；高代价/不可逆动作自动执行「主脑独立推演 ↔ 异构反方独立质疑（隔离彼此中间结论）→ 证据核验 → 仲裁或提交 `Attention`（输出 `opinions[] + agreement + resolution + total_cost`）」；关键能力缺失时严禁静默降级至不具备能力的模型。
3. **订阅额度独立后台采集**：只读缓存，超 `15` 分钟自动标记 `stale`，零凭据提取与零刷模型消耗。

---

## 07 · Cross-Node Execution, Harnesses & Compute Scheduling（跨节点一致性与算力调度）

### 07.1 统一跨节点任务与回执信封（支撑 Check-Before-Retry）

- 每次跨节点派发携带统一信封：`request_id`（发起方生成、全局唯一）、`owner_id`、`origin_device_id`、`operation`、`payload_ref`、`payload_digest`（相同 ID 不同摘要必拒）、`effect_class`（`ReadOnly | WorkspaceMutating | ExternalSideEffect`）、`idempotency_key`、`authorization`（`approval_ref + policy_revision`）、`budget`、`deadline`。
- 状态机包含：`created → pending_approval → queued → leased → running → succeeded | failed | cancelled`，并保留冲突态 `unknown | reconciling | awaiting_human_resolution`。Worker 端持久化幂等去重；网络超时先对账，**不可幂等副作用在无法证明未执行前冻结交人裁定**。

### 07.2 Harness 能力矩阵与权限逐跳交集公式

- 每个原生 CLI 适配器公开统一能力矩阵（支持 `discover / check_auth / recover_auth / guide_login / verify / cancel` 与 `persistent_session / single_writer / permission_profiles`），明确哪些必须人工登录（`user_action_required`），严禁绕过官方认证。
- **跨层调用有效权限硬公式（每次跨工具/跨节点/跨层调用重算）**：
  ```text
  有效权限 = 机主授权 ∩ 当前节点权限 ∩ 会话权限 ∩ 工具声明权限 ∩ 被调用目标策略 ∩ 当前审批范围
  ```
  据此物理保证：**拥有 `full_auto` 的 L3 编程会话绝不会穿透 L1/L2 `Action Gates`、外部 MCP 写入或支付门禁**。

### 07.3 本地 GPU + 云端按需 GPU 生命周期与孤儿回收

- 云端按需 GPU 独立于模型 Token 预算守卫，严格走 **`requested → budget_reserved → provisioning → ready → running → verifying → releasing → released`**。
- 创建实例之前先写预算预留，实例 ID 未落盘即崩溃则依赖“按逻辑 `job_id` 向云端标签检索 + 独立定时孤儿回收守护 + 供应商侧最大运行 TTL 兜底”；释放失败绝不允许标为任务正常完结。

### 07.4 私人助理职业操守与信息披露交集公式（与 `07.2` 对称的脑干红线）

> **核心信条**：Bob 具备优秀私人助理的职业素养——尊重私人空间、清楚授权边界、能解释信息出处与盲区，且始终接受用户监督、纠正与撤销。边界由脑干架构强制执行，**不能只写在提示词里**。

1. **六条职业准则**：**知情**（用户清楚 Bob 在获取什么） · **同意**（未经授权不进入私人领域） · **最小必要**（只取当前职责所需） · **目的限定**（为某项任务获得的信息不擅自挪作他用） · **保密隔离**（私人生活、家庭事务、商业项目与对外交付严格隔离） · **可撤销与技术诚实**（撤销后立即停止采集、召回、缓存与待执行重试，并如实区分本地已抹除与已发第三方云端 API 无法跨网追回）。
2. **三个“不等于”与防绕过铁律**：
   - `查看一次 ≠ 永久记住` · `允许保存 ≠ 任何场合可用` · `允许本机处理 ≠ 允许上传服务器、调云端模型或交外部 Agent`。
   - **私人通信默认禁入**：微信等私人通信未经知情与专项授权禁止读取；严禁经截屏目录、系统通知、剪贴板、无障碍界面树或外围 Agent 绕过。来源无法可靠确认时，禁止“先读取图像或正文再做隐私分类”。
3. **信息入模与对外披露交集公式（每次检索组装上下文、跨设备传输、调外部工具或起草对外文稿前在 Pre-LLM 层重算）**：
   ```text
   可入模/可披露信息 = 来源授权 ∩ 存储域隔离边界 ∩ 委托保留模式(单次/收藏/持续) ∩ 当前任务用途与交付受众 ∩ 目标信任域(本机/BYOK云端/外部Agent)
   ```
   据此物理保证：**未授权或超密级资料（如私有文件库未定级原件、内部谈判底线、私人通信）绝不在模型可见范围内出现，事后靠模型“不说出来”不构成合规隔离**。

---

## 08 · Data Stratification, Manifest & Safe Pruning（冷热分层与安全修剪）

| 数据类别 | 载体 | 同步与冲突规则 |
|---|---|---|
| 技能、项目注册表、脱敏注册表、跨项目契约 | 热同步目录 | **仅限白名单**；按单写入者/预期版本号裁决，不以文件同步替代业务事务 |
| 正式代码仓库 | Git | 按项目授权分支/提交推进 |
| SQLite 运行时库 / WAL / 凭据 Vault / 浏览器 Profile | 本地独立卷 | **绝对禁止进入热同步目录** |
| 3D 工程源包、贴图、视频、高清渲染产出 | 冷存储管线 | **工程级 Manifest**（`asset_id / revision / files[] / dependencies[] / verified_at`）内容哈希增量同步 |

- **自动修剪硬条件（缺一不可）**：`远端全量 Manifest 核验通过 AND 保留周期已满 AND 无在途引用 AND 清单可恢复 AND 显式删除授权有效`；空白新节点、远端空目录或索引损坏时**绝对禁止传播批量删除**。

---

## 09 · Virtual Browser Takeover & External Chief Bus（云浏览器接管与参谋总线）

1. **浏览器接管状态机与零入模覆盖面**：
   - `ai_controlled → sensitive_boundary_detected → ai_suspended → takeover_offered → human_authenticated → human_controlled → human_released → sanitized_resume`。
   - 接管短时令牌绑定 Owner + 设备 + 实例；严格单控制者锁；人类接管掉线维持挂起不自动恢复敏感操作；敏感期内截图、AXTree、键盘事件、剪贴板、调试日志与录屏通道**全链路隔离出模型上下文**。
2. **外部参谋与日常试验田权限集**：
   - `/api/bot/v1/mcp` 严格 `scopes: [briefing.read_redacted, order.submit]`，`deny: [order.approve, node.execute, credentials.read, policy.modify, browser.takeover]`；服务端强制锁死 `status = pending_approval`，无视调用方任何提权声明。
   - **“内部副本可逆自动干 + 对外发布与关单人来定”边界**：对于获准列为日常试验田的外部工单（如 3D 模型日常修模），允许在受隔离副本工作区自动执行、自愈恢复并产出前后对比证据；正式上线覆盖与原平台业务关单权始终留给人类与原平台。

---

## 10 · Immunity, Phenotype Schema & Reproducibility Evidence（免疫、表型模式与验收证据）

### 10.1 `bob.phenotype/v1` 四层剥离与幂等重放

表型声明严格按敏感度拆分为 4 层——① **Reference Phenotype（可公开：抽象角色、能力、目标、R01–R10 规则）** / ② **Private Bindings（私有：域名、硬件地址、存储锚点）** / ③ **Runtime State（当前运行态）** / ④ **Local Vault（绝不进入表型文件的私钥/Key）**。

`Phenotype Engine`（`Parse → Validate → Discover → Plan → Approve → Apply → Verify → Rollback → Reconcile → Export`）必须保证**幂等重放**：同一声明连续应用两次，不重复建节点、不重复购云资源、不重置已授权限、不重放历史任务。

### 10.2 标准化验收证据格式（`R01–R10` + 子断言）

每项验收产出结构化证据（`test_id / run_id / versions / setup / fault_injection / assertions / result: PASS|FAIL|BLOCKED|NOT_RUN / evidence_refs`），明确 **`BLOCKED` 与 `NOT_RUN` 绝不折算为 `PASS`**。

仅当干净 `0.1` 胚胎依据本基因图谱完整通过 [Phenotype-001 全套验收（`R01–R10` 含子断言）](wiki/phenotype-001-reference.md) 与 [复现盲测清单](evidence/2026-12-18-genome-phenotype001-repro-test.md) 所列全部前置实机门禁后，本图谱方晋升为 `accepted`。
