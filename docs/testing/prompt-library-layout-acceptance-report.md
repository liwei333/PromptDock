# 提示词主页单栏布局验收记录

【阶段】用户于 2026-11-19 授权的提示词主页样式与布局优化，使用 unslop 技能；不涉及 Skill Hub 功能推进。

【Git 分支 / 最新提交 / 工作区状态】分支 `feat/prompt-library-layout`；从 `16b2f24` 开始。保留用户原有三个未跟踪文档，本次仅提交列明的实现、测试和规范。

【本阶段实现】移除常驻详情及其组件、样式；单栏宽列表标题原位展开纯文本全文；每行唯一复制入口，变量项显示填写并复制，按需使用可关闭的变量对话框；收藏、便签、编辑靠近条目；更多菜单内删除保留原生确认；新建只在顶部；整库导出只在底栏。缩减统计区、合并辅助信息，保留既有配色、系统字体、真实数据 API。

【实际变更文件】
- `src/windows/MainWindow.vue`
- `src/components/PromptListPane.vue`
- `src/components/DashboardStatCards.vue`
- 删除 `src/components/PromptDetailPane.vue`
- `src/styles/global.css`
- `src/tests/main-window.test.ts`
- `src/tests/prompt-list-pane.test.ts`
- `src/tests/category-copy-regressions.test.ts`
- `docs/product/PRD.md`、`UI_DESIGN_SPEC.md`、`TECH_ARCHITECTURE.md`
- 本验收记录与 `docs/superpowers/plans/2026-11-19-prompt-library-layout.md`

【执行命令和结果】
- `pnpm exec vitest run src/tests/prompt-list-pane.test.ts`：首次 exit 1，新增展开与变量按钮文案两个测试按预期失败；同时发现默认扫描会混入历史 `.worktrees`。后续命令显式排除该目录，不改动历史工作树。
- `pnpm exec vitest run --exclude '**/.worktrees/**'`：exit 0，23 个文件、314 项测试通过。
- `pnpm build`：exit 0，vue-tsc 类型检查与 Vite 生产构建通过。
- `pnpm format:check`：exit 0，所有匹配文件格式通过。
- `git diff --check`：exit 0。

【验收用例】
- 通过：普通复制与原位展开互不干扰；收藏、便签、编辑事件独立。
- 通过：变量复制不提前写剪贴板；取消后销毁旧变量值；填完复制替换后的完整正文。
- 通过：更多菜单键盘打开，删除事件不立即执行删除；主窗确认取消不删除，确认后删除，重复请求被阻止，失败保留条目。
- 通过：无效变量模板的错误提示可在原位全文中查看，并能复制原始正文。
- 浏览器通过：1360×860 与 1024×700 无页面横向溢出；最小宽度行尾操作未被裁切。8 条临时条目恰有 8 个复制入口、新建与整库导出各 1 个。
- 浏览器通过：长标题展开时完整可读；变量输入实时更新预览；Escape 关闭对话框；更多菜单 ArrowDown 打开并聚焦菜单项、Escape 后焦点回到触发按钮。
- 浏览器验收通过 Ego Lite 访问本机 Vite 页面，临时样例仅注入浏览器内存，未进入生产代码或 SQLite。

【实际数据路径】原有 Rust `app_data_dir/promptdock.sqlite3` 未改动；本次未连接或修改原生用户数据库。

【原生 macOS 测试】`UNVERIFIED_MACOS_RUNTIME`。在 macOS 的 Chromium 浏览器验证页面；不代表原生 Tauri 剪贴板、系统弹窗或跨窗行为已完成本次复测。

【原生 Windows 测试】`UNVERIFIED_WINDOWS_RUNTIME`。

【遗留缺陷】自动化与浏览器检查未发现阻塞问题；原生平台复测待完成。

【是否达到进入下一阶段的门槛】本次页面改动的前端验证通过；本记录不授权任何 Skill Hub 后续阶段，也不替代原生平台验收。

设计校准：unslop by Damir Sokolovsky (@heydamir)，CC BY 4.0。
