# PromptDock V1.1 验收记录表

**环境**：macOS 版本 ______ ｜ 芯片架构 ______ ｜ Tauri 版本 ______ ｜ Git commit ______ ｜ 测试日期 ______

标识：`PASS` / `FAIL` / `BLOCKED` / `NOT_TESTED`。每项补充截图、终端日志或手工操作视频路径。

| ID | 用例 | 状态 | 证据/问题 |
|---|---|---|---|
| AT-01 | 首次离线启动默认 6 类，0 条提示词 | NOT_TESTED | |
| AT-02 | 新建多行提示词，重启后正文完全保留 | NOT_TESTED | |
| AT-03 | 单击复制，外部 App 粘贴逐字符一致 | NOT_TESTED | |
| AT-04 | 收藏与置顶独立保持，重启仍正确 | NOT_TESTED | |
| AT-05 | 中文正文片段检索、列表正确 | NOT_TESTED | |
| AT-06 | Safari/VSCode 前台 Option+Space 呼起并聚焦 | NOT_TESTED | |
| AT-07 | 快捷浮窗 ↑↓、Enter、Esc 生效 | NOT_TESTED | |
| AT-08 | 重复模板变量只出现一输入框，复制全部替换 | NOT_TESTED | |
| AT-09 | 编辑未保存按 Esc 需确认丢弃 | NOT_TESTED | |
| AT-10 | 导出后删除一条，合并导入恢复正确 | NOT_TESTED | |
| AT-11 | 非法 JSON / >10MiB 被拒且数据不变 | NOT_TESTED | |
| AT-12 | 断开网络后完整流程可用，无外发 | NOT_TESTED | |
| AT-13 | 重复运行只能有一个实例 | NOT_TESTED | |
| AT-14 | 模拟剪贴板失败不增使用次数 | NOT_TESTED | |
| AT-15 | 关闭/重开以及非正常终止后已提交记录保留 | NOT_TESTED | |
| AT-16 | 旧浏览器 JSON 格式导入正确 | NOT_TESTED | |

## V1.1 便签模式新增验收（macOS 真机）

| ID | 用例 | 状态 | 证据/问题 |
|---|---|---|---|
| AT-17 | 首次为 420×695 舒适模式；一键切到 340×270 精简模式并可一键切回，两档尺寸精确、不可任意缩放，密度重启保留；主窗关闭后便签仍可用 | NOT_TESTED | |
| AT-18 | 两档可滚动浏览 0/1/4/5/12 条常用，精简模式优先显示短标题和次数，超长标题仍可完整复制 | PARTIAL | [V2 自动化与隔离原生证据](../../testing/workspace-v2-acceptance.md) |
| AT-19 | 追加第六条至第十二条不替换，跨第五条调序，取消不落库，保存后重启顺序不变 | PARTIAL | [V2 自动化与隔离原生证据](../../testing/workspace-v2-acceptance.md) |
| AT-20 | 「排序」直接打开主窗口既有管理器，有其他模态时安全排队；手工重排后重启顺序不变，复制次数变化不影响排序 | NOT_TESTED | |
| AT-21 | 便签一键复制后在 Notes/VS Code 粘贴逐字符一致，不自动收起 | NOT_TESTED | |
| AT-22 | 变量模板必须填写才能复制，未完成无原文直出 | NOT_TESTED | |
| AT-23 | 系统级始终置顶开关、拖动/位置记忆、多屏拔插恢复 | NOT_TESTED | `UNVERIFIED_MACOS_RUNTIME`；当前物理坐标/全显示器边界实现与逻辑坐标/work-area/主屏回退目标仍有 P1 差距，不得标 PASS |
| AT-24 | 编辑、删除、移出和复制后多窗口刷新，常用排序为不重复的正整数 | PARTIAL | [V2 自动化与隔离原生证据](../../testing/workspace-v2-acceptance.md) |
| AT-25 | 便签断网可用，无自动粘贴/自动发送/越权权限 | NOT_TESTED | |

## 额外非功能测试

- [ ] `pnpm typecheck` 通过；真实命令/日志：________
- [ ] `pnpm test` 通过；真实命令/日志：________
- [ ] `pnpm build` 通过；真实命令/日志：________
- [ ] `cargo test` 通过；真实命令/日志：________
- [ ] `pnpm tauri build` 通过；安装路径：________
- [ ] SQLite 实际路径：________
- [ ] 单机无账号、无自动同步、无远端依赖：________
- [ ] 原生 macOS 不是浏览器 HTML：________

**阻塞缺陷（P0）**：________

**验收结论**：未验收 / 不通过 / 有条件通过 / 通过
