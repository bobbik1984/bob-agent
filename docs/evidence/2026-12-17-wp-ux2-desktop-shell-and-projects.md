# WP-UX2 离线验证证据：无边框桌面外壳、悬浮会话切换与单列可拖拽项目工作区

- **日期**：2026-12-17
- **基线提交**：`d1ad847`
- **范畴**：桌面外壳与交互体验升级（`apps/bob-app/`、`crates/bob-kernel/`、`crates/bob-node/`），零数据库 Schema 迁移改动，严格不触及 `WP-U1` 私有文件数据库、`FileIntakePanel.vue`、`file-intake-controller.mjs`、`DshSessions.vue`、`attachment-upload.mjs`、`client-view-state.mjs` 与 `OnboardingWizard.vue`。

---

## 1. 交付能力摘要

1. **无边框一体化桌面外壳与首次开箱欢迎流**：
   - [tauri.conf.json](../../apps/bob-app/src-tauri/tauri.conf.json) 主窗口设置 `decorations: false` 与 `shadow: true`（保留默认 `dragDropEnabled` 以兼容 `WP-U1` 原生文件拖入）；[capabilities/default.json](../../apps/bob-app/src-tauri/capabilities/default.json) 最小化授予 `start-dragging`、`minimize`、`toggle-maximize`、`close`、`is-maximized` 权限。
   - [DesktopWindowControls.vue](../../apps/bob-app/src/components/DesktopWindowControls.vue) 与 [desktop-window-controls.mjs](../../apps/bob-app/src/desktop-window-controls.mjs) 仅在桌面 Tauri 窗口下挂载（排除 Web `bob-online` 与移动端）：顶栏空白处拖动、双击最大化，最右侧提供极简线条三键，并通过模块级 `acquireFramelessClass` / `releaseFramelessClass` 引用计数维护根外边框类名 `is-desktop-frameless`。
   - [DesktopWelcomeOverlay.vue](../../apps/bob-app/src/components/DesktopWelcomeOverlay.vue) 提供桌面专属 2 步开箱流程（中英/明暗实时切换 + 可选模型 Key / Home 连接或一键离线进主助理），配合 [useModelHub.mjs](../../apps/bob-app/src/composables/useModelHub.mjs) 严格核验持久化结果，保存失败时保留弹窗并提示 `ux2WelcomeSaveError`。
2. **顶栏聚焦 + 悬浮会话切换浮层**：
   - [App.vue](../../apps/bob-app/src/App.vue)（保持 < 500 行）在左轨独立开放 `Work` 入口，将主对话顶栏精简为可点击标题触发器，将低频「转为项目」收进 `...` 菜单，移除挤占聊天宽度的固定左右侧栏。
   - [SessionSwitcherPopover.vue](../../apps/bob-app/src/components/SessionSwitcherPopover.vue) 以悬浮浮层弹出（支持 `Esc` / 遮罩关闭），默认聚焦快速切换 `Agent` 与扁平会话（内置悬浮重命名与删除），并支持切换至内嵌 `<ConversationDirectory />` 发现远端节点会话与高级目录管理。
3. **单列手风琴项目行 + 跨项目指针拖拽与一键改绑**：
   - [catalog.rs](../../crates/bob-kernel/src/catalog.rs) 新增 `move_conversation_to_project`（即时事务 + 校验非 `assistant:*`、非保留前缀、未归档目标项目、拒绝空白串并仅在显式 `None` 时解绑），同步打通 Tauri `app_conversation_move`（[lib.rs](../../apps/bob-app/src-tauri/src/lib.rs)）、`bob-node`（[lib.rs](../../crates/bob-node/src/lib.rs)，拒绝非字符串 `projectId`）、[kernel-bridge.mjs](../../apps/bob-app/src/kernel-bridge.mjs) 与 [useChatSession.mjs](../../apps/bob-app/src/composables/useChatSession.mjs)。
   - [WorkView.vue](../../apps/bob-app/src/views/WorkView.vue) 重构为单列可展开手风琴行（顶部带 `未归属会话`），采用 Pointer Events 指针拖拽（`pointerdown` + `document.elementFromPoint` 命中 `[data-drop-target]`，既不冲突 `dragDropEnabled` 又无子元素 `dragleave` 闪烁）及每行内联项目切换下拉框；移动失败时回滚选择并提示 `ux2WorkMoveFailed`。

---

## 2. 自动化测试与编译检查记录（均在最后一次代码修改后执行）

| 检查项 | 命令 | 结果 |
|---|---|---|
| Rust 内核门面与文件收件测试 | `cargo test -p bob-kernel --test app --test file_intake` | **app 6/6 通过**（含 `move_conversation_to_project_updates_assignment_and_guards_assistant`），**file_intake 17/17 通过**，0 失败 |
| `bob-node` 服务端编译检查 | `cargo check -p bob-node` | **退出码 0** |
| Tauri 桌面壳编译检查 | `cargo check --manifest-path apps/bob-app/src-tauri/Cargo.toml --no-default-features` | **退出码 0** |
| `WP-UX2` 专项前端测试 | `node --test apps/bob-app/tests/wp-ux2-desktop-shell.test.mjs` | **4/4 通过**，0 失败 |
| `apps/bob-app` 全量前端测试 | `node --test apps/bob-app/tests/*.test.mjs` | **330/330 通过**，0 失败，0 跳过 |

---

## 3. Codex (`gpt-6.3-astra`) 独立只读审查与闭环记录

- **审查会话**：`01a282bc-3d69-7c80-b85a-6ef27e068d1a`（`--sandbox read-only`，`CODEX_EXIT_CODE=0`）
- **审查初评**：0 `[P0]`，3 `[P1]`，4 `[P2]`；全部 7 项受保护边界确认零改动。
- **逐项关闭情况**：
  - `[P1-1]` + `[P2-3]` HTML5 `draggable` 在 Windows 下与 Tauri `dragDropEnabled` 冲突及 `dragleave` 闪烁 -> 已改为 Pointer Events + `document.elementFromPoint` 命中，保留 Tauri 默认原生文件拖入能力。
  - `[P1-2]` 桌面 `NavigationDrawer` 移除导致缺少远端会话发现与本地重命名/删除 -> 已在 `SessionSwitcherPopover` 补回行内重命名/删除与 `<ConversationDirectory />` 节点视图切换。
  - `[P1-3]` `DesktopWelcomeOverlay` 保存 Key 失败时仍可能关闭向导 -> 已收紧 `useModelHub.saveProviderKey` 与 `selectRoleModel` 返回确认布尔值，并在失败时保持弹窗显示错误提示。
  - `[P2-1]` 跨项目移动失败无感知与下拉框残留旧目标 -> 已由 `WorkView` 接收 `moveLocalConversation` 返回值，加并发锁、错误提示条及失败回滚原选项。
  - `[P2-2]` `framelessMountCount` 在 `<script setup>` 内按实例隔离 -> 已迁入 `desktop-window-controls.mjs` 模块作用域共享引用计数。
  - `[P2-4]` 非法 `projectId`（如空白串或非字符串 JSON）被静默当作移至未归属 -> 已在 `catalog.rs` 与 `bob-node/src/lib.rs` 显式拒绝非法类型与空字符串。

---

## 4. 尚未验证范围

- 未执行正式安装包编译（遵循防火墙未运行 `npm run build` / `tauri build`）。
- 本轮 Codex 修复后的 Pointer 跨项目拖拽、`SessionSwitcherPopover` 远端节点标签页及桌面开箱实填 Key 路径尚未在实机 WebView / Android / Web `bob-online` 上完成交互点验。
