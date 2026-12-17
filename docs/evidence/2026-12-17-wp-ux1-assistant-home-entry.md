# WP-UX1 离线验证证据：主 Agent 首屏极简入口与自然语言直录待办

- **日期**：2026-12-17
- **基线提交**：`20d4f53`
- **范畴**：纯前端交互层实现（`apps/bob-app/`），不触及 `crates/bob-kernel/migrations/file_intake/*`、`FileIntakePanel.vue`、`file-intake-controller.mjs`、`DshSessions.vue`、`attachment-upload.mjs` 及 `client-view-state.mjs::chooseStartupConversation`。

---

## 1. 交付能力摘要

1. **主助理首屏收敛与 1 键恢复**：
   - `resolveAssistantFirstStartup`（[assistant-home-entry.mjs](../../apps/bob-app/src/assistant-home-entry.mjs)）使应用冷启动始终优先落入主助理对话，而非强行切入上一次远端终端或工程会话。
   - 若存在上次活跃的远端会话或非归档本地工程对话，只在主助理顶部呈现非打扰的一键恢复条（`ux1-resume-pill`），支持继续或关闭；`resumeLastWorkSession` 在底层切换失败时保留恢复目标并回滚临时选择状态。
2. **桌面工作区双侧栏焦点收敛**：
   - `shouldShowDesktopWorkspacePanels` 与 `App.vue` 联动：桌面端停留在主助理对话时默认收起左侧对接会话栏与右侧速记/今日侧栏（`bob.workspace-panels.v1`），可通过顶栏按钮（`ux1OpenWorkspaceBtn` / `ux1HideWorkspaceBtn`）随时展开/收起；一旦下钻进入本地工程会话或远端节点会话则自动恢复双侧栏；`App.vue` 保持在 500 行阈值以内（490 行）。
3. **自然语言即时落盘待办与一键撤销**：
   - [quick-todo-parser.mjs](../../apps/bob-app/src/quick-todo-parser.mjs) 提供纯前端解析器：支持 `待办：` / `待办 ` / `记一下：` / `记待办 ` / `/todo ` / `todo:` 前缀识别与常用中英文日期时间解析（含紧邻汉字的 `15:30交稿`、`下午3点半`、`下周一`、`M月D日`、`YYYY-MM-DD`），并严格遵循 `todo-calendar.mjs` 的日历契约（仅日期记入 `timing: { due_date }` 且 `endAt = null`，具体时刻记入数值 `endAt`）。
   - 项目匹配优先识别全量活跃目录 `catalog.projects`（不受侧栏搜索过滤影响），并对纯 ASCII 项目名强制词边界匹配（避免 `repair` 误匹配 `AI`）。
   - 显式前缀回车与底部「记待办」按钮共用 `captureQuickTodoFromComposer` / `undoQuickTodoFromComposer`：显式前缀失败或忙碌时绝不降级外发到聊天；`draftMutationEpoch` 与立即取消/落盘 `saveViewState` 防止异步清除误伤新草稿或重启后重复恢复；带附件时禁用「记待办」按钮；撤销时若用户已键入新内容则追加而非覆盖。
   - 空主屏新增静默待办统计胶囊（仅统计 `kind === 'todo'`，排除普通日程 `event`）与 3 枚低打扰起步芯片（查看今天安排通过 `send({ directText })` 直发而不污染输入草稿或误带附件）。

---

## 2. 自动化测试与构建验证记录

| 检查项 | 命令 | 结果 |
|---|---|---|
| WP-UX1 专项单元测试与 SFC 编译 | `node --test apps/bob-app/tests/wp-ux1-assistant-home.test.mjs` | **5/5 通过**，0 失败 |
| `apps/bob-app` 全量前端测试集 | `node --test apps/bob-app/tests/*.test.mjs` | **326/326 通过**，0 失败，0 跳过 |
| `App.vue` 模块化行数与样式/Emoji/多语言约束 | 包含于 `phase-a-ux.test.mjs`、`security-lock-and-qr-connect.test.mjs`、`wp-ux1-assistant-home.test.mjs` | 通过（`App.vue` < 500 行；双语 1,561 键 100% 对称；零硬编码色值；零装饰 Emoji） |
| 边界保护核对 | `git status --short` / `git diff --stat 20d4f53` | **零修改** `WP-U1` 数据库迁移、文件分拣组件、`DshSessions.vue`、`attachment-upload.mjs` 与 `client-view-state.mjs` |

---

## 3. Codex (`gpt-6.3-astra`) 独立只读审查闭环

- **审查会话**：`01a28200-a453-7d32-a79f-a5a64e7fc14f`（`--sandbox read-only`，`CODEX_EXIT_CODE=0`）
- **结论摘要**：0 个 `[P0]`，3 个 `[P1]`，6 个 `[P2]`；全部 6 项受保护边界文件确认零改动。
- **逐项处理**：
  - `[P1-1]` 显式前缀保存失败/忙碌可能退回普通聊天发送 -> 已修复：`detectQuickTodoPrefix` 命中后无条件 `return`，失败保留草稿并设置 `ux1QuickTodoFailed`。
  - `[P1-2]` 异步落盘/撤销及「看看今天安排」可能覆盖新草稿或误带附件 -> 已修复：`draftMutationEpoch` 会话+修订号守卫、`undoQuickTodoFromComposer` 非破坏性合并、起步芯片改用 `send({ directText })`。
  - `[P1-3]` 已录入待办可能在重启后作为未发送草稿复活 -> 已修复：`setComposerDraft(..., { persist: true })` 立即取消 180ms 防抖定时器并同步写入 `saveViewState` 与内存 `catalog` 快照。
  - `[P2-4]` 恢复远端/本地会话前过早清空指针 -> 已修复：`resumeLastWorkSession` 改为导航成功后再清空 `resumeTarget`，`selectConversation` 失败时完整回滚状态。
  - `[P2-5]` 非 `chat` 抽屉隐藏双侧栏 -> 核对基线 `App.vue`（`20d4f53`），该行为为 `Schedule/Inbox/Work/Knowledge/Settings` 原生全宽工作区既定布局，予以保留。
  - `[P2-6]` `15:30交稿` 未识别时刻 -> 已修复：扩展 `colonTimeMatch` 允许后接汉字并保留前导正文字符。
  - `[P2-7]` 短 ASCII 项目名子串误匹配及受侧栏搜索影响 -> 已修复：改读 `ctx.catalog?.value?.projects`，ASCII 项目名强制词边界校验。
  - `[P2-8]` 暂存附件时「记待办」按钮未禁用 -> 已修复：增加 `|| composerAttachments.length > 0` 禁用条件。
  - `[P2-9]` 待办计数把 `kind === 'event'` 日程计入 -> 已修复：`countTodayPendingTodos` 仅统计 `item.kind === 'todo'`。

---

## 4. 尚未验证范围（需真机/桌面端人工点验）

- 尚未执行正式桌面打包（遵守重型操作防火墙，未运行 `npm run build` / `tauri build` / `cargo build --release`）。
- 桌面端与移动端真实 Tauri WebView 中的点击、输入法 `composition` 回车、明暗主题切换与首屏视觉留白尚未运行端到端 UI 点击验真；建议通过以下单条命令启动本地开发窗口实操试用：

```powershell
pnpm --dir apps/bob-app tauri dev
```
