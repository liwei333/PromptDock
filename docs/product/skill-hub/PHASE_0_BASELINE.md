# Skill Hub Phase 0 基线审计

审计日期：2026-10-16。本文记录开工时事实，不等同于 Phase A1 构建、测试或原生验收结果。

## Git 与环境

| 项目 | 实际结果 |
|---|---|
| 工作目录 | `/Users/qianduoduo/Desktop/AI_app/PromptDock` |
| 初始分支 / 状态 | `main...origin/main`，工作区干净 |
| 初始 HEAD | `5e70350 chore: clean completed UI iteration` |
| 本次分支 | `feat/skill-hub-a1-registry`，从该 HEAD 新建 |
| 主机 | Apple Silicon `arm64`，macOS 26.4.1 (25E253) |
| 开发工具 | Node v25.6.0；pnpm 10.34.5；rustc 1.92.0；cargo 1.92.0；Xcode Developer path `/Applications/Xcode.app/Contents/Developer` |

仓库 README 要求 Node.js 22；当前实际 Node 为 25.6.0。它是环境差异，不可在未运行质量门禁前宣称兼容或失败。

## 代码与数据基线

- 已有顺序 migration 为 `0001_init.sql`、`0002_sticky_mode.sql`、`0003_daily_copy_stats.sql`；Skill Hub 只能新增前向 `0004`，不可修改旧 migration 或删除旧用户库。
- 数据库由 Rust 解析 Tauri `app_data_dir/promptdock.sqlite3`，主窗口、`quick`、`sticky` 与新增 Skill Hub 继续共用同一个 `SqlitePool`；当前池配置 `max_connections(1)`。
- 前端现由 `App.vue` 按 `?window=quick|sticky` 选择窗口；主窗口没有 Vue Router。一级入口由共享 `WorkbenchIconRail.vue` 提供。
- 所有业务数据经 typed `invoke` 进入 Rust commands/repositories；前端不得直接 SQL，也不得用 `localStorage` 作为业务库。
- 提示词复制由 Tauri clipboard-manager `writeText` 完成，写剪贴板成功后才调用 `record_successful_copy`。Skill Hub 的“复制库路径”只能复制路径，不得触发提示词使用计数。
- 当前 JSON backup v2 负责 Prompt/Category 数据。A1 的 `sh_*` 索引和外部中央 Skill 文件不进入该备份；“替换 Prompt 库”也不得删除或覆盖 Skill Hub 表/文件。
- Skill Hub 是同一应用内的独立业务模块，不增加第二套数据库、HTTP 服务、WebSocket 或云端服务。

## 依赖锁基线

前端直接依赖的锁定结果包括：Vue 3.5.44、Pinia 4.0.3、Reka UI 2.11.0、Lucide Vue Next 1.0.0、Tauri JS API 2.12.3、clipboard-manager 2.4.2、dialog 2.8.2；工具链包括 TypeScript 6.0.3、Vite 8.3.4、Vitest 5.0.4、Vue TSC 3.3.13。

Rust `cargo tree -p promptdock --depth 1` 的直接解析结果包括：Tauri 2.12.3、SQLx 0.8.6、Serde 1.0.229、serde_json 1.0.154、Tokio 1.53.2、UUID 1.28.0、Chrono 0.4.45、thiserror 2.0.21、clipboard-manager 2.4.2、dialog 2.8.2、global-shortcut 2.4.1、single-instance 2.5.3；测试依赖 tempfile 3.27.0。

新增依赖必须只解决 A1 的必要问题、更新锁文件并在交付中解释；不得引入 Agent、联网、模型或 Node 服务端依赖。

## 资料包验证

- 来源：本机 `PromptDock_Skill_Hub_V1.0` 下载包；开工时审计的绝对路径为 `/Users/qianduoduo/Downloads/PromptDock_Skill_Hub_V1.0`，这只是 2026-10-16 的不可移植时间点事实，不是仓库运行或校验所依赖的路径。
- `shasum -a 256 -c MANIFEST.sha256`：5 个 manifest 条目全部 `OK`。
- 原样导入到 [`source/`](source/README.md) 后再次检查：5/5 `OK`。
- 仓库自有 [`IMPORT_MANIFEST.sha256`](IMPORT_MANIFEST.sha256) 覆盖 `source/` 下全部 13 个保留文件（包括供应方 manifest、QA 文件和预览图），全部 `OK`。
- 没有导入 `.DS_Store`；没有执行 `source/qa/validate.py`。
- 不得在 `source/` 字节级存档中原地运行 QA 脚本；未来复验须把完整 source 包或至少 HTML、QA 脚本及依赖文件复制到临时目录后执行。
- QA 报告中的 56 条断言、1680 组合、529 演示事件和截图是来源包证据，不能作为本仓库正式应用通过项。

## 冲突与裁决

1. **平台表述**：旧包部分段落写“仅 macOS”，仓库当前 PRD 的 2026-10-14 修订支持 macOS 13+ 和 Windows 10/11 x64。采用当前跨平台修订；任何尚未实测的原生行为分别记录未验证。
2. **图标栏 76/84px**：来源原型在 1440/1280 视口固定验证 84px；旧正式文档写 76px；当前共享组件 CSS 实际为默认 84px、`<=1180px` 时 76px。A1 复用这一个响应式栏，不新增第二栏，也不为 Skill Hub 强制重排既有宽度。
3. **数据真值**：原 Prompt 功能以 SQLite 为业务真值；Skill 内容是用户选择的中央目录文件真值，SQLite `sh_*` 保存管理、索引、修订与状态事实。两者共用数据库但不混淆所有权。
4. **“完全离线”与来源 D06**：核心 Phase A/A1 离线且不得隐式联网。来源允许后续可选 API/外部 Agent，但只在 D/E 等独立门禁明确授权、默认关闭并逐任务确认；当前分支不实现。
5. **演示能力与正式范围**：原型包含分析、Agent、同步、任务、API 和评测演示。当前分支只做 Phase 0+A1；演示数字、模拟开关和“成功”状态一律不迁移。
6. **导航**：来源 D10 禁止扩大一级导航，而现有应用已有共享图标栏。裁决为在该栏增加一个 Skill Hub 入口，并在 Skill Hub 内保留四项水平导航；不新建 SaaS 侧栏或第二个全局 rail。

## 原生验收状态

- `UNVERIFIED_MACOS_RUNTIME`：Phase 0 文档整合没有在 macOS 原生 App 中验证目录对话框、权限拒绝、系统剪贴板、窗口尺寸或 macOS 文件系统行为。
- `UNVERIFIED_WINDOWS_RUNTIME`：Phase 0 文档整合没有在 Windows 原生 App 中验证目录对话框、权限拒绝、系统剪贴板、快捷键、窗口尺寸或 reparse point/文件系统行为。

这些状态只能在 A1 完整代码和对应平台原生验收后更新，不能用浏览器原型或另一平台的结果代替。
