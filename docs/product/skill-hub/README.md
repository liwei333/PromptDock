# PromptDock Skill Hub 文档入口

本目录把 Skill Hub V1.0 设计包纳入 PromptDock 的可追溯产品资料，但不把供应方原型中的演示数据或模拟能力当作正式实现。

## 来源与完整性

- 来源包名称：`PromptDock_Skill_Hub_V1.0`
- 导入日期：2026-10-16
- 原始文件保存位置：[`source/`](source/README.md)
- 供应方完整性检查：在原目录和本目录的 `source/` 中执行 `shasum -a 256 -c MANIFEST.sha256` 均为 **5/5 OK**。该 manifest 覆盖 `README.md`、PRD、技术设计、HTML 原型和 QA 报告。
- 仓库完整导入检查：在本目录执行 `shasum -a 256 -c IMPORT_MANIFEST.sha256`；[`IMPORT_MANIFEST.sha256`](IMPORT_MANIFEST.sha256) 覆盖 `source/` 下保留的全部 13 个文件，包括供应方 manifest 本身、`qa/*` 与五张 `previews/*.png`。
- [`source/QA_REPORT.md`](source/QA_REPORT.md) 是资料包提供方在 Chromium/Playwright 中生成的浏览器原型证据，本次仅验证其文件哈希，**没有重新运行** `qa/validate.py`。它不证明 Tauri、SQLite、系统权限或 macOS/Windows 原生行为已经通过。禁止在 `source/` 中原地运行 `source/qa/validate.py`，避免脚本或工具生成物污染字节级存档；如需复验，先把完整 `source/` 包（至少 HTML、`qa/validate.py` 及其所需 QA 文件）复制到系统临时目录，再从临时副本运行。

以下来源文件保持字节级原样，方便校验和追溯：

| 来源资料 | 仓库路径 | 使用方式 |
|---|---|---|
| Skill Hub PRD | [`source/PromptDock_Skill_Hub_PRD.md`](source/PromptDock_Skill_Hub_PRD.md) | 决策 D01–D10 和完整目标范围的来源 |
| 技术设计 | [`source/PromptDock_Skill_Hub_Technical_Design.md`](source/PromptDock_Skill_Hub_Technical_Design.md) | 后续分阶段架构参考，不代表全部已实现 |
| HTML 原型 | [`source/PromptDock_Skill_Hub_UI.html`](source/PromptDock_Skill_Hub_UI.html) | 仅作视觉、信息层级和交互参考 |
| QA 与原始结果 | [`source/QA_REPORT.md`](source/QA_REPORT.md)、[`source/qa/results.json`](source/qa/results.json) | 供应方原型证据及其限制 |
| 预览图 | [`source/previews/`](source/previews/) | 静态视觉参考 |

## 仓库内的规范优先级

实施时先读仓库当前的 [`../PRD.md`](../PRD.md)、[`../UI_DESIGN_SPEC.md`](../UI_DESIGN_SPEC.md)、[`../TECH_ARCHITECTURE.md`](../TECH_ARCHITECTURE.md) 与 [`../CODEX_SKILL_HUB_TASKS.md`](../CODEX_SKILL_HUB_TASKS.md)。它们把来源包的完整愿景收敛到当前仓库和当前阶段；来源 HTML 不覆盖这些正式规范。

本分支只允许 **Phase 0 + A1 中央 Skill 库登记/扫描/索引/只读展示**。A2 及以后仍是后续门禁，不得从原型的可点击页面或演示文案推断为已交付。

## 原型与正式数据的边界

- HTML 的 6 个 Skill、4 个 Agent、529 条事件及图表数字都是内存演示数据；正式应用不得种入 SQLite，也不得显示成真实用户状态。
- HTML 不扫描目录、不写 SQLite、不创建或部署 Skill、不调用模型、不运行评测。原型断言通过只证明指定浏览器交互，没有证明正式代码路径。
- 正式 A1 的所有名称、描述、文件、哈希、修订和错误状态必须来自用户选择的本地目录与 `sh_*` 索引；无法采集的 Agent/usage 信息显示“尚未登记”或“未采集”，不能显示为 `0`。
- Skill 内容的唯一长期权威源是中央本地目录；SQLite 保存管理、索引、修订和状态事实。Prompt 数据仍以同一 `promptdock.sqlite3` 为事实源。

基线审计和冲突裁决见 [`PHASE_0_BASELINE.md`](PHASE_0_BASELINE.md)。
