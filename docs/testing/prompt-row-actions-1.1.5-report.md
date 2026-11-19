# 提示词行尾操作与提示框修复（1.1.5）

【阶段】2026-11-19，用户要求修复截图中的样式错乱，并将复制改成纯图标。

【Git 分支 / 最新提交 / 工作区状态】`fix/prompt-row-action-tooltips`，基于 `53a4d9a`，保留原有三个未跟踪文档。

【根因与证据】TooltipContent 通过 Portal 渲染到顶层，实际节点没有原 scoped CSS 所依赖的 scope 属性。浏览器复现测得背景透明、max-width=none、宽度 3152px，长标题作为更多按钮默认 Tooltip 穿出视口。

【本阶段实现】Tooltip 样式移至全局，共享提示框宽度受 240px 和视口边界约束，可换行，collision-padding=12。更多操作的可见 Tooltip 固定为「更多操作」，可访问名称继续保留标题。复制改用 PdIconButton，仅显示 Copy/成功后的 Check 图标，保留 aria-label、Tooltip、禁用及 aria-busy 状态。行尾五个按钮统一 32×32px，顺序为收藏、便签、编辑、复制、更多。复制沿用完整正文到系统剪贴板的原流程，变量项仍打开填写表单。

【实际变更文件】
- `src/components/PromptListPane.vue`
- `src/components/ui/PdTooltip.vue`
- `src/styles/global.css`
- `src/tests/prompt-list-pane.test.ts`
- `src/tests/category-copy-regressions.test.ts`
- `docs/product/PRD.md`、`docs/product/UI_DESIGN_SPEC.md`
- `package.json`、`src-tauri/Cargo.toml`、`src-tauri/Cargo.lock`、`src-tauri/tauri.conf.json` 版本升至 1.1.5
- 本验收记录

【执行命令和结果】
- `pnpm exec vitest run src/tests/prompt-list-pane.test.ts --exclude '**/.worktrees/**'`：修改实现前 exit 1，纯图标、变量复制标签、更多短提示三项断言如预期失败。
- `pnpm exec vitest run --exclude '**/.worktrees/**'`：exit 0，23 个文件，315 项测试通过。
- `pnpm format:check`、`git diff --check`：exit 0。
- `CARGO_NET_OFFLINE=true pnpm tauri build --bundles app -- --locked --offline`：exit 0；类型检查、Vite 生产构建与 Rust 发布构建通过，后者 2m 22s。
- 应用 ad-hoc 重签、严格签名验证、hdiutil create/verify、只读挂载后的应用签名及二进制比较、卸载全部通过。

【验收用例】
- 浏览器通过：1024px 视口，更多提示框深色背景、白色文字，宽 60px、范围 x=917..977，不再横向溢出。
- 浏览器通过：复制按钮 textContent 为空；悬停文本为「复制提示词」；五个行尾按钮均 32×32px；无页面横向溢出。
- 浏览器通过：更多菜单打开显示「删除提示词」，菜单宽 160px，Escape 关闭。
- 自动化通过：纯图标普通/变量复制标签、已复制状态、异步禁用、独立行选择、变量表单、删除确认与错误路径等回归。

【安装与制品】已备份旧应用，正常退出后替换 `/Applications/PromptDock.app` 为 1.1.5。安装包 `src-tauri/target/release/bundle/dmg/PromptDock_1.1.5_aarch64.dmg`，5,039,389 bytes。
SHA-256：`79042ab5b82c5e4dde2c640240b0938345abbdba363c0a0e4332980310fd339c`。

【实际数据路径与保留验证】沿用 `/Users/qianduoduo/Library/Application Support/com.promptdock.local/promptdock.sqlite3`。旧应用和一致性 SQLite 快照保存在 `/var/folders/zm/t2_3l0bs7yjgbng07cfk8gyr0000gn/T/promptdock-iconfix-1.1.5-od_9r_hm/`。更新后只读对比 10 张受保护表，行数与内容摘要全相同，integrity_check=ok。

【原生 macOS 测试】真实已安装版本为 1.1.5。首次替换启动出现一次空白 WebView，进程未崩溃；已记录系统日志与栈采样。正常退出重开后主窗口正常加载原库 16 条提示词、收藏 6、置顶 5/5，并观察到列表图标行。未将浏览器 Tooltip 测试冒充原生鼠标悬停测试；该项为 `UNVERIFIED_MACOS_RUNTIME`。应用保持打开。

【原生 Windows 测试】`UNVERIFIED_WINDOWS_RUNTIME`。

【遗留缺陷】P2 观察项：本机替换后首次启动的一次性空白窗口，重启恢复，根因未确认；不声称已修复通用 WebView 加载问题。本次截图中的 Tooltip 样式缺失已复现并修复。

【是否达到进入下一阶段的门槛】当前样式及纯图标交互验证通过，已更新本机；保留上述原生观察项，不扩展到新功能阶段。未 push、未 merge。
