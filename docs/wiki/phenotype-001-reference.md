# Reference Phenotype 001（`Phenotype-001`）：个人超级多节点算力军团脱敏规格与复现门禁

> 用途：将项目创始人当前长期运转的满配个人环境抽象为**可机器解析的 `bob.phenotype/v1` 声明 + 不可省略的 `R01–R10` 验收子断言**，作为检验 `0.1` 胚胎 + [GENOME.md](../GENOME.md) 能否真正“凭基因图谱复现完整肌体”的黄金检验集。
> 约束：本文仅保留 `Reference Phenotype` 层（抽象角色、能力、拓扑策略与验收门禁）；真实域名、设备私钥、IP、账号与目录挂载全部隔离在用户私有 `Private Bindings` 与 `Local Vault` 层。

---

## 一、`Phenotype-001` 机器可执行参考声明（`bob.phenotype/v1`）

```yaml
api_version: bob.phenotype/v1
kind: Phenotype

metadata:
  id: phenotype-001
  revision: 2
  genome_version: "0.3"
  minimum_kernel_version: "0.1"

spec:
  ownership:
    mode: single_owner
    authoritative_home: home-primary

  nodes:
    - id: mobile
      role: client
      capabilities: [standalone, remote_home, human_approval, browser_takeover_ui, web_push_or_apns]

    - id: desktop-primary
      role: worker
      capabilities: [desktop_ui, code_execution, file_intake, feature_sandbox]

    - id: desktop-secondary
      role: worker
      capabilities: [native_harness, peer_code_execution]

    - id: home-primary
      role: home
      capabilities: [modelhub, mesh_control, chief_bus, scheduler, cold_hot_control]

    - id: execution-cloud
      role: worker
      capabilities: [headless_browser_cjk, document_processing, cold_sync_worker]

    - id: gpu-local
      role: worker
      capabilities: [gpu, rendering, proprietary_format_conversion, offline_queue]

  ephemeral_pools:
    - id: gpu-cloud
      capability: gpu
      approval: required
      release_policy: always
      orphan_reconcile: true

  network:
    public_ingress: outbound_tunnel_with_split_auth
    private_overlay: wireguard_mesh
    home_router_resilience: proxy_independent_control_plane
    path_policy: reconcile_before_failover

  storage:
    hot_sync: allowlist_only
    cold_sync: content_addressed_manifest
    credential_sync: forbidden
    runtime_isolation: project_registry_ssot

  cognition:
    catalog_authority: home-primary
    minimum_models: 1
    multi_brain_threshold: 2
    independent_review: risk_based
    quota_collection: background_readonly_stale_15m

  security:
    default_access: deny
    l3_auto_scope: authorized_code_sessions_only
    l1_l2_human_gate: strict
    external_orders: pending_approval_locked

  extensions:
    - playbook-real-estate-coordination
    - playbook-3d-asset-pipeline
    - playbook-software-delivery-and-ops
    - virtual-browser-takeover
    - external-chief-mcp-bus
    - feature-sandbox-3min-trial

  acceptance:
    required: [R01, R02, R03, R04, R05, R06, R07, R08, R09, R10]
```

---

## 二、蓝图合格复现验收门禁（`R01–R10` 含子断言，填补盲测覆盖缺口）

> 注：`BLOCKED` 与 `NOT_RUN` 均不折算为 `PASS`。仅当以下 10 大项（及其子断言）在干净环境从零引导 + 故障注入下取得完整脱敏实测证据，方可视作通过复现验收。

| 编号 | 复现检查项 | 不可省略的客观子断言（含故障注入与负向验证） |
|---|---|---|
| **R01** | **脑干安全底座与 `0.1` 开箱成立** | `R01.a` 联网 BYOK 单机完整对话/记忆/日程/待办/收件；`R01.b` 无网仅本地读写与诚实离线标注；`R01.c` 破坏外围插件配置后仍能进最小安全模式回退；`R01.d` Windows/macOS 等多桌面形态构建核验 |
| **R02** | **Home Hub、隧道与反代四分流** | `R02.a` 首次创世初始化并绑定 `home_epoch`；`R02.b` Web UI 强认证、设备 RPC/SSE 免 BasicAuth 但强制设备 Token+指纹校验、MCP 独立 Token；`R02.c` 内部管理员接口对公网返回拒绝；`R02.d` 双云节点互不越权且单台断联不连锁拖垮另一台 |
| **R03** | **双路径 Mesh 与家庭断代理生存** | `R03.a` 独立入口完成 Mesh 控制面首次注册；`R03.b` **故障注入**切断海外代理后，Mesh 控制面/数据面、家庭 GPU 注册、直连模型全通，需海外模型转交云端或降级；`R03.c` 切路径前对 `unknown` 任务按 `request_id` 对账，重复执行次数 = `0`；`R03.d` 单路径故障不误标整机离线 |
| **R04** | **移动端主脑切换、离线同步与双平台推送** | `R04.a` Android 原生端显式从 `Standalone` 切至 `Remote Home`、零密钥归档导入无重复待办且正文无秘密泄漏；`R04.b` 断网写 `intent_outbox` 重连后按修订号有序补传（`401/403` 不缓存重放）；`R04.c` iOS Safari 主屏幕 PWA 独立验证（或明确独立测试环境与推送送达证据） |
| **R05** | **ModelHub SSOT、弹性多脑与定时回路** | `R05.a` 零明文命令行入库并跨三端热同步最新精简模型目录；`R05.b` 1 模型优雅分工（标明非独立质证）vs 2+ 异构模型独立背靠背质证；`R05.c` 后台额度采集超 15 分钟准确标 `stale`；`R05.d` Routine、做梦、晨报与主动关心闭环实测通过 |
| **R06** | **Harness 五动作与跨层权限交集** | `R06.a` 至少 2 个真实 CLI 跑通五动作与取消；`R06.b` 停用工具立即阻断新执行且保留只读历史；`R06.c` **负向测试**：拥有 `full_auto` 的 L3 会话越权调用 L1/L2 外部写入/支付/MCP 时仍强制触发审批拦截 |
| **R07** | **本地常驻 GPU + 云端按需 GPU 与 3D 转换** | `R07.a` 本地 GPU 节点完成实际渲染及至少 1 例专有 3D 格式转换交付验收；`R07.b` 本地离线时排队或经批准拉起真实云 GPU，**故障注入**实例创建后 Home 重启仍能通过资源回收器找到并销毁实例，零孤儿计费 |
| **R08** | **冷热双轨同步、商业脱敏与项目 SSOT** | `R08.a` 热同步严格阻断 SQLite/Vault/Profile 进入；`R08.b` 模拟商业基座字段级增量更新 + 脱敏快照导出（禁直接暴露原库）；`R08.c` 冷同步 3D 工程 Manifest 上传**故障注入**中断后严禁删源，核验全通过后再安全修剪；`R08.d` `/opt/*` 后台守护与测试会话不进入 12+ 研发主目录 |
| **R09** | **云浏览器 390px 接管、参谋门禁与外部平台闭环** | `R09.a` 执行云节点触发登录墙 → Home → 手机 390px 接管，注入测试密码后**全链路日志/截图/AXTree/上下文零密码残留**；`R09.b` 外部参谋仅可读简报与提 `pending_approval` 工单，吊销 Token 立即失效且旧审批不丢；`R09.c` 外部平台执行完成 ≠ 送达 ≠ 业务验收关闭三态分离 |
| **R10** | **沙箱自生长、凋亡修剪与表型保留升级** | `R10.a` 对话长出微应用完成 3 分钟试用、保留与 5 版回退；`R10.b` `30` 天零使用计数与依赖检查触发可控凋亡提案；`R10.c` **故障注入**：带表型备份升级脑干失败自动回滚恢复完整业务数据，升级成功则幂等重放 `Phenotype-001` 恢复所有器官 |
