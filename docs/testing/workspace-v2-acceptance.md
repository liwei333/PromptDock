# PromptDock Workspace V2 本地验收

分支 `feat/workspace-v2` 从 `bdd4d1a` 开始。设计和兼容约定见 `7c2cba6`，Rust 和 SQLite 见 `51611b5`，Vue 和桌面版本见 `0bcd855`。本机版本设为 2.0.0。原型路径在启动时已不可用，从 `005fc71` 提取[同版 HTML](../product/PromptDock-Workspace-V2.html)，SHA-256 为 `9a118e172ec02c428a0fafe1547e980a2c4c8d4d5af81b926b788c68102e9c19`。历史 0001–0019 迁移未修改，新增 0020。未安装、发布或推送。

## 实测结果

| 命令 | 退出码 | 结果 |
| --- | --- | --- |
| `pnpm format:check` | 0 | 前端格式通过 |
| `pnpm build` | 0 | vue-tsc 类型检查与 Vite 生产构建成功 |
| `pnpm test:run` | 0 | 24 个文件，320 项通过 |
| `cd src-tauri && cargo fmt --check` | 0 | Rust 格式通过 |
| `cd src-tauri && cargo test --offline --locked` | 0 | 312 通过，0 失败，5 个挂载磁盘映像的 Skill Hub 用例默认忽略 |
| `pnpm tauri build --bundles app -- --locked --offline` | 0 | macOS arm64，最低 13.0，应用标识 com.promptdock.local |
| `cd docs/product && shasum -a 256 -c MANIFEST.sha256` | 0 | 22 项一致 |
| `python3 /private/tmp/pdv2-native/capture.py` | 0 | 仅对隔离 QA 进程截图，重启后两次观测为 340×270、层级 5 |
| `git diff --check bdd4d1a HEAD` | 0 | 源码和文档无空白错误 |

应用包输出至 `src-tauri/target/release/bundle/macos/`。初次 `codesign --verify --deep --strict --verbose=2 PromptDock.app` 返回 1，资源签名不完整。仅对新产物运行 `codesign --force --deep --sign - --timestamp=none PromptDock.app` 后返回 0。用 `ditto -c -k --sequesterRsrc --keepParent PromptDock.app PromptDock-2.0.0-macOS-arm64.zip` 打包，`unzip -tq` 校验通过，原包和重新解包的副本严格验签均返回 0。二进制中核对到正式应用标识，未发现隔离标识、临时数据路径或截图脚本文件名。仅本地 ad hoc 签名，未做 Developer ID 签名、公证或 Windows 打包。

ZIP SHA-256 为 `f46825ab15db379eb3132c54e737811ca1789f19b664ad2d904a8bc16577233f`。

## 数据保护与功能用例

- [SQLite 升级和恢复](../../src-tauri/src/tests/repository_tests.rs)通过。合成 0019 库及旧分支 1、2、3、4、7 库各含 12 条置顶，其中常规旧库第六条起无槽位。逐项对照 ID、标题、说明、含空格换行的正文、分类 ID、标签、收藏、置顶状态、累计、最近复制时间和创建修改时间。快照仍处于旧版本。升级后保留既有顺序，补齐无序项。交换第 5 与第 12 项，拒绝缺项排序，移出再追加，重开顺序一致。每日汇总仍为 57，测试设置保留，二次启动无重复快照。
- 故障注入通过。占用备份路径使升级停止。另以同名表触发迁移中途失败，原库和快照副本均保留第 3 版及每日 41 次。解除合成冲突后，两份均可升级。详见[升级和恢复指南](../product/WORKSPACE_V2_RECOVERY.md)。
- [JSON 和事件测试](../../src-tauri/src/tests/backup_tests.rs)通过。读取 V1 样本和 V2 七条置顶，校验 V3 导出、重复合并、替换及分开新增再合并。当地 23 时 59 分 59 秒连记两次工作台和一次快捷面板，次日便签一次。原有每日 9 次变为 12 次，次日 1 次，非法来源整笔回滚。两库各新增一次再重复合并仍是 6 个唯一事件。事件列仅含 ID、提示词 ID、时间、本地日期和来源。术语修改、收藏及规则关联往返一致。
- [工作台测试](../../src/tests/workspace-v2.test.ts)通过。32 个内置词、四类、英文与口语搜索，变量字面值只替换一次，例句编辑、插入和移除均保留模板。仅复制术语和例句不计数，完整成品连续复制两次计两次。四个时段、未知历史与确切零次、从统计返回对应模板均有断言。剪贴板失败和统计失败分别测试。
- 便签测试通过。在 205 条中找到并追加最后一条，跨第五条调序。[主窗管理器](../../src/tests/prompt-editor.test.ts)对 12 条顺序分别执行取消与保存，取消无写入。便签内「管理」的上下移和移出为即时操作，主窗「排序」才有可取消的顺序草稿。[便签组件](../../src/tests/sticky-window.test.ts)验证取消填变量不复制及成功后的来源。

## 原生 macOS 窗口证据

为保护用户资料，未运行使用正式数据路径的发行包。自动审批拒绝了覆盖 HOME 的启动方式。改为独立测试构建，固定 `/private/tmp/pdv2-native/Library/Application Support/com.promptdock.qa.fcf8v2/promptdock.sqlite3`，停用测试进程的快捷键注册，使用只在该构建中加载的脚本操作 WebView。所有记录均为合成样本，图中次数来自预置的测试数据。下图由 macOS 按测试 PID 和窗口 ID 截取，Retina 像素尺寸为逻辑尺寸的两倍。

| 主窗口 | 独立便签 |
| --- | --- |
| [填写变量和本次要求](evidence/workspace-v2/workspace.png) | [舒适 420×695](evidence/workspace-v2/comfortable.png) |
| [口语查询与区别说明](evidence/workspace-v2/glossary.png) | [重启后精简 340×270，常用 12 条](evidence/workspace-v2/compact.png) |
| [加入乐观锁后的成品](evidence/workspace-v2/inserted.png) | [填写变量](evidence/workspace-v2/variables.png) |
| [趋势与来源明细](evidence/workspace-v2/statistics.png) | [术语列表](evidence/workspace-v2/search.png) · [可编辑例句](evidence/workspace-v2/term.png) |

## 验收边界

- 未发现阻塞隔离验收的 P0。正式数据路径由应用标识与 `app_data_dir/promptdock.sqlite3` 决定。未访问或升级个人库，不能据此断言某个真实数据库的现状。
- P1 沿用 AT-23 的多屏限制。位置使用物理坐标，显示器拔插时的工作区夹紧和主屏回退尚未完整验证。真实全局快捷键、真实系统剪贴板跨应用粘贴、实际跨屏移动及正式包启动标为 `UNVERIFIED_MACOS_RUNTIME`。复制链路使用模拟剪贴板和真实临时 SQLite 分层测试。Windows 为 `UNVERIFIED_WINDOWS_RUNTIME`。
- P2 统计页读取全部事件，大量历史下的性能未专项测试。「全部」的排名与明细覆盖全部，趋势图显示最近 30 天。JSON 保留 10 MiB、10,000 条的格式限制。
- 已达到本地隔离功能验收与 macOS 试用包交付条件。跨平台发布仍需原生验收和发行签名。

## 实际变更清单

以下来自 `git diff --name-status bdd4d1a 0bcd855`，另附本报告与上表九张截图。

```text
M	AGENTS.md
M	README.md
M	docs/product/AGENTS.md
M	docs/product/CODEX_TASKS.md
M	docs/product/MANIFEST.sha256
M	docs/product/PRD.md
A	docs/product/PromptDock-Workspace-V2.html
M	docs/product/README.md
M	docs/product/STICKY_MODE_CODEX_PROMPT.md
M	docs/product/TECH_ARCHITECTURE.md
M	docs/product/UI_DESIGN_SPEC.md
A	docs/product/WORKSPACE_V2_RECOVERY.md
M	docs/product/reference/acceptance-checklist.md
M	package.json
M	src-tauri/Cargo.lock
M	src-tauri/Cargo.toml
A	src-tauri/migrations/0020_workspace.sql
M	src-tauri/src/commands/backup.rs
M	src-tauri/src/commands/prompts.rs
M	src-tauri/src/commands/windows.rs
A	src-tauri/src/db/legacy_0007_unlimited_sticky_pins.sql
A	src-tauri/src/db/legacy_upgrade.rs
M	src-tauri/src/db/mod.rs
M	src-tauri/src/domain/errors.rs
M	src-tauri/src/domain/models.rs
M	src-tauri/src/lib.rs
M	src-tauri/src/repositories/prompt_repo.rs
M	src-tauri/src/services/backup_service.rs
M	src-tauri/src/state.rs
M	src-tauri/src/tests/backup_tests.rs
M	src-tauri/src/tests/repository_tests.rs
M	src-tauri/src/tests/skill_hub_codex_registry_tests.rs
M	src-tauri/src/tests/skill_hub_import_recovery_tests.rs
M	src-tauri/src/tests/skill_hub_snapshot_tests.rs
M	src-tauri/src/tests/skill_hub_tests.rs
A	src-tauri/src/workspace.rs
M	src-tauri/tauri.conf.json
M	src/api/commands.ts
M	src/components/DashboardStatCards.vue
M	src/components/ImportPreviewDialog.vue
M	src/components/PromptEditorDialog.vue
M	src/components/QuickPalette.vue
M	src/components/StickyManagerDialog.vue
M	src/components/TemplateVariablesPanel.vue
A	src/features/workspace/Glossary.vue
A	src/features/workspace/Stats.vue
A	src/features/workspace/Workspace.vue
A	src/features/workspace/model.ts
A	src/features/workspace/terms.json
A	src/features/workspace/usage.ts
M	src/main.ts
M	src/services/clipboard.ts
M	src/stores/promptStore.ts
A	src/styles/workspace.css
M	src/tests/category-copy-regressions.test.ts
M	src/tests/main-window.test.ts
M	src/tests/prompt-editor.test.ts
M	src/tests/prompt-store.test.ts
M	src/tests/quick-palette.test.ts
M	src/tests/skill-hub-layout-contract.test.ts
M	src/tests/sticky-window.test.ts
M	src/tests/window-api.test.ts
A	src/tests/workspace-v2.test.ts
M	src/types/prompt.ts
M	src/types/runtime.ts
M	src/windows/MainWindow.vue
M	src/windows/StickyWindow.vue
```
