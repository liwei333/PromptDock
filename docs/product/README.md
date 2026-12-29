# PromptDock · macOS / Windows 本地提示词管理 App — 开发交付包

> Workspace V2 已更新工作台、便签、术语和使用统计。下文保留 V1 历史资料。新开发请参阅 [当前 PRD](PRD.md)、[确认原型](PromptDock-Workspace-V2.html) 和 [升级与恢复](WORKSPACE_V2_RECOVERY.md)。常用列表不再限制五条。

**版本：V1.1（2026-10-13；跨平台修订 2026-10-14）** 　|　**平台：macOS 13+ / Windows 10/11 x64，个人单机离线使用**

## 包内文件与阅读顺序

| 文件 | 用途 | 读者 |
|---|---|---|
| `PRD.md` | 需求、范围、用户流程、验收标准 | 产品/开发 |
| `UI_PROTOTYPE.html` | 已认可的单文件交互原型，**可直接用浏览器打开** | 开发/设计 |
| `UI_DESIGN_SPEC.md` | 色彩/尺寸/组件/交互状态/键盘细则 | 前端开发 |
| `UI_STICKY_WINDOW.html` | **新增独立五条黄色便签**的可操作视觉原型 | 前端/Tauri 开发 |
| `STICKY_MODE_CODEX_PROMPT.md` | V1.1 增量功能 Codex 任务书 | Codex |
| `reference/002_sticky_mode.sql` | 置顶顺序数据库增量 migration | Rust 开发 |
| `reference/STICKY_WINDOW_PREVIEW.png` | 便签模式的参考预览 | 设计 |
| `reference/STICKY_STANDALONE_PREVIEW.png` | 独立便签设计预览 | 设计 |
| `UI_QUICK_WINDOW.html` | **独立快捷复制浮窗**的浏览器可操作视觉原型（正式全局热键需原生实现） | 前端开发 |
| `TECH_ARCHITECTURE.md` | 技术栈、SQLite SQL、IPC、安全、备份、测试、工程目录 | 技术负责人/Codex |
| `CODEX_TASKS.md` | 已完成 Prompt 主功能阶段 0～4/3B 的 legacy 任务与回归追溯 | Codex |
| `CODEX_SKILL_HUB_TASKS.md` | Skill Hub Phase 0、A1～A4、B～E 的独立阶段门禁；当前只授权 Phase 0+A1 | Codex |
| `skill-hub/README.md` | Skill Hub 来源包、manifest、QA 限制和正式规范入口 | 产品/开发/测试 |
| `AGENTS.md` | 代码协作约束，可复制到工程仓库根目录 | Codex |
| `reference/schema.sql` | SQLite 初始建表 SQL（开发时可转为 migration 文件） | Rust 开发 |
| `reference/acceptance-checklist.md` | 手工验收表，方便逐项记录通过/失败 | 测试 |
| `reference/UI_PREVIEW.png` | 已认可交互原型的页面预览 | 设计 |
| `reference/QUICK_WINDOW_PREVIEW.png` | 系统快捷浮窗的样式预览 | 设计 |
| `reference/sample_import_v1.json` | 旧浏览器导出结构兼容测试数据（示例） | 测试 |
| `reference/document_validation.md` | HTML 和 SQL 交付资料的烟雾测试记录（**非原生 App 验收**） | 开发/测试 |

## 已经作出的决定

1. **现在不做跨设备同步**：没有 iCloud、账号、网络 API、云数据库或 SDK。
2. **桌面应用跨平台**：使用 Tauri 2 + Vue 3 + TS + Rust + SQLite，正式支持 macOS 13+ 与 Windows 10/11 x64；平台专用能力分别验收。
3. **核心是复制**：主窗口和快捷面板均有「点击复制」，最终写入系统剪贴板，不自动模拟粘贴。
4. **全局快捷面板列入 P0**：macOS 默认 `Option + Space`、应用内 `⌘K`；Windows 默认 `Ctrl + Alt + Space`、应用内 `Ctrl+K`。键位冲突要可见、可退路。
5. **SQLite 是事实源**：UI 原型为了浏览器可单文件体验才用 `localStorage`，正式 App 必须替换，不能直接把演示 JS 包进应用当作完成。
6. **本人自用且不上架**：当前不要求苹果付费开发者资格。Tauri 原生本机编译与安装需 macOS/Rust/Node/Command Line Tools 等开发环境。
7. **离线无联网** 不等于数据库加密：默认 SQLite 和 JSON 备份是明文；建议开启系统 FileVault。

## 原型使用说明

- 双击 `UI_PROTOTYPE.html` 在浏览器打开即可演示；不需要服务器、依赖或联网。
- 原型内含 **10 条示例提示词**；这些是交互演示数据，不会被自动植入正式 App。
- 可体验新建、编辑、分类、搜索、收藏、置顶、变量模板、一键复制、JSON 导入导出、应用内 `⌘K` 快捷面板。
- 打开 `UI_QUICK_WINDOW.html` 可单独预览和操作全局快捷浮窗的 UI（搜索、候选键盘导航、模板输入）；HTML 无法真实注册 macOS 全局快捷键。
- 浏览器可能因本地文件来源限制系统剪贴板写入；**不能据此判断原生 Tauri 剪贴板能力是否可用**。
- 原型无法实现其他程序前台时的全局快捷键；真实行为需在 macOS `.app` 实测。

## 历史开发方法（Prompt 主功能已完成）

`CODEX_TASKS.md` 中的 0～4/3B 顺序保留为已发布 Prompt 主功能的历史追溯，不要在现有仓库重新初始化。新的 Skill Hub 工作按 `CODEX_SKILL_HUB_TASKS.md` 分支推进：当前只执行 Phase 0 + A1，完成真实测试和验收后停止；A2 及以后另行授权。

## 交付合格的判定

Codex 必须展示**真实文件、真实运行命令、实际测试结果**。不得以静态 UI、浏览器 localStorage 或「按钮点了有 Toast」冒充本机持久化、剪贴板或全局唤起成功。

官方资料入口：
- Tauri 2 macOS 前置环境：https://v2.tauri.app/start/prerequisites/
- Tauri 2 IPC：https://v2.tauri.app/concept/inter-process-communication/
- Tauri 2 Global Shortcut：https://v2.tauri.app/plugin/global-shortcut/
- Tauri 2 Clipboard：https://v2.tauri.app/plugin/clipboard/
- Tauri 2 Single Instance：https://v2.tauri.app/plugin/single-instance/
- Tauri 2 Dialog：https://v2.tauri.app/plugin/dialog/
- SQLite Online Backup API：https://www.sqlite.org/backup.html

## Skill Hub 增量（开发中）

Skill Hub 是同一 PromptDock App 内的独立业务模块，不是新的应用、在线商城或云服务。来源资料已按原文件导入 [`skill-hub/source/`](skill-hub/source/README.md)，正式范围以 [`PRD.md`](PRD.md)、[`UI_DESIGN_SPEC.md`](UI_DESIGN_SPEC.md)、[`TECH_ARCHITECTURE.md`](TECH_ARCHITECTURE.md) 和 [`CODEX_SKILL_HUB_TASKS.md`](CODEX_SKILL_HUB_TASKS.md) 为准。

当前开发分支只覆盖 Phase 0 + A1：用户选择中央本地 Skill 目录，Rust 只读扫描一级 Skill 子目录，解析 `SKILL.md`，在同一个 SQLite 中持久化 `sh_*` 管理索引/修订/文件清单，并在真实 Skill 库列表与固定详情中展示。Skill 文件本身仍是内容事实源。

本阶段不包括创建/编辑/导入 Skill、Agent 发现、Workspace、Link/Sync、usage 采集、任务审批、MCP/CLI、API/模型或 skill-up/评测；没有数据时不插入来源原型中的 6 个 Skill、4 个 Agent 或 529 条事件。Agent 与 usage 在 A1 只能分别显示“尚未登记”和“未采集/未知”。

上述是分支开发范围，不是已发布 V1.1.2 能力，也不表示构建、测试或原生运行已经通过；真实状态必须以本分支最终测试报告为准。


## V1.1 新增：Mac 黄色便签尺寸的「五条快捷提示词」模式

- `UI_PROTOTYPE.html` 已加入顶部 **「📌 便签模式」**：点击可在页面中演示黄色 340×270 浮动便签，五条置顶提示词点击复制、上下排序、移除、拖动、空位提示、置顶按钮状态。
- `UI_STICKY_WINDOW.html` 为第三窗口 `sticky` 的单独视觉原型。
- `STICKY_MODE_CODEX_PROMPT.md` 是在既有项目完成阶段 0～3 后，交给 Codex 实施阶段 **3B** 的专用增量提示词。
- `reference/002_sticky_mode.sql` 是在 `schema.sql` 之后执行的非破坏性迁移，用于持久化 `pin_order`。
- **注意**：浏览器 HTML 只能演示页面内拖动和样式，**无法真的始终置顶于 VS Code 或 Safari 之上**；系统级始终置顶只能由 macOS 原生 Tauri 实现及验收。
- 小便签只展示最多五条**标题**，点击复制的是完整 `body`，绝不使用已被截断的可见标题代替正文；变量模板需先填写变量。
- **不做 iCloud、联网、自动粘贴或其他额外权限**。

建议开发顺序：阶段 0 → 1 → 2 → 3 → **3B** → 4；如果 Codex 已经完成上一阶段，则直接把本包作为 V1.1 增量需求使用，不清库、不重建项目。

