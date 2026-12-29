# AGENTS.md — PromptDock 本地桌面 App 协作准则

> 将本文件复制到 **PromptDock 工程仓库根目录**。适用于 Codex/其他 AI 编程代理在此仓库中的全部工作。

## 1. 任务与范围

本项目是一款个人自用、macOS 13+ 与 Windows 10/11 x64 本地离线提示词管理工具，使用 Tauri 2 + Vue 3 + TypeScript + Rust + SQLite。Skill Hub 是同一桌面应用内的增量功能，不是第二套应用。**当前 Phase 0+A1 与核心路径不开发账号、隐式联网、云数据库、iOS 版本、自动粘贴、模型调用、自动更新或埋点**。Skill Hub 的 A2～E 是分别授权、分别验收的后续阶段；Link/Sync 只属于 A4，API/模型只允许作为未来独立授权的 D 阶段例外，不能借实现 A1 提前接入。

需求真值优先级：
1. `docs/product/PRD.md`（产品范围和验收）
2. `docs/product/UI_DESIGN_SPEC.md`（视觉/交互）
3. `docs/product/TECH_ARCHITECTURE.md`（架构和安全约束）
4. `docs/product/UI_PROTOTYPE.html`（仅提供配色、CSS Token 和轻量 macOS 视觉语言参考；不作为布局、导航、按钮位置或交互真值）

Skill Hub 范围内追加适用以下真值，仍服从上述总优先级：
1. `docs/product/PRD.md` 中的 Skill Hub 冻结条款与 A1 验收；
2. `docs/product/skill-hub/source/PromptDock_Skill_Hub_PRD.md`（完整产品决策 D01–D10）；
3. `docs/product/UI_DESIGN_SPEC.md` 的 Skill Hub 增量规范；
4. `docs/product/TECH_ARCHITECTURE.md` 的 Skill Hub 增量架构；
5. `docs/product/skill-hub/source/PromptDock_Skill_Hub_Technical_Design.md`；
6. `docs/product/skill-hub/source/PromptDock_Skill_Hub_UI.html`（仅作视觉与交互参考，内含演示数据，绝不是数据或功能真值）。

如文档之间冲突：停止相关冲突实现，先在反馈中列出冲突和建议，再按最高优先级规范执行；不自行添加云功能来解决。

## 2. Git 工作纪律

- 每个独立开发阶段使用新的 `feat/...` 或 `fix/...` 分支；**禁止直接在 main 开发**。
- 启动任务先执行 `pwd; git status --short --branch; git branch --show-current; git log -1 --oneline` 并记录结果。
- 发现已有用户未提交修改时，不覆盖、不 stash、不 reset；调整实施范围并汇报。
- 按阶段完成最小可审查 commit，可保留未 push 状态；**不自动 push、merge、rebase 到 main**，除非用户明确授权。
- 不修改无关仓库，不下载或复制其他产品业务代码，不接触生产系统。

## 3. 开发约束

- 提示词、设置及 Skill Hub 管理事实一律落到 `app_data_dir/promptdock.sqlite3`（SQLite），**不使用 localStorage** 作为业务数据库；Skill 正文及随附文件的内容事实源是用户明确选择的本地中央 Skill 库目录，`sh_*` 表只保存库配置、索引、修订、文件清单、状态和操作记录。
- 首次运行只创建六个默认分类，**不自动注入演示提示词、演示 Skill、演示 Agent 或演示统计事件**。
- Rust commands 为唯一数据操作 API。禁止前端直接拼动态 SQL、禁止通用任意 SQL IPC 命令。
- 同一 `SqlitePool` 提供主窗口、quick 快捷窗口和 sticky 便签窗口的数据访问；通过刷新/内部事件处理跨窗更新。
- 一键复制必须使用 Tauri clipboard-manager。成功后才增加 `copy_count`；复制成功但统计失败需区分错误级别。
- 全局快捷键为 macOS `Option + Space`、Windows `Ctrl + Alt + Space`，仅在 Rust 进程中注册一次；各平台的焦点唤起分别在原生 App 验证。
- `sticky` 第三窗口按 `PRD.md` FR-17 按手工顺序滚动显示全部常用项，持久化 `pin_order`，不可根据复制次数重排、不可静默替换第六条、不可在前端模拟独立窗体当作交付。
- 快捷窗口只复制到剪贴板，不控制其他程序、模拟 `⌘V` 或请求不相关辅助功能权限。
- 变量模板只做**一次文本替换**，变量值视为字面文本，不执行任何模板代码。
- 所有用户内容在 UI 上只作为纯文本展示，不使用 `v-html`，不运行 HTML/JS。
- JSON 导入先全部校验并预览，再事务导入；替换必须安全备份后继续。
- 当前 Phase 0+A1 和全部核心路径不连接任何远程 API、字体 CDN、遥测、Crash 上传或自动更新源。唯一可能的远程 API 例外是未来独立授权的 D 阶段；它必须默认关闭、逐任务展示范围并取得主动批准，且不能成为核心能力的前置条件。
- Skill 扫描只读取用户选择的本地目录；不自动扫描 home、Agent 目录或工作区，不执行 Skill 中的脚本，不抓取 Skill 文本里的 URL。A1 不得触发 D 阶段的任何网络例外。
- 锁定依赖，提交 `pnpm-lock.yaml` 与 `Cargo.lock`；对代码改动执行相应测试。

## 4. 阶段推进约定

- 已发布提示词能力的 0~3、3B、4 阶段记录在 `docs/product/CODEX_TASKS.md`；当前 Skill Hub 分支只执行 `docs/product/CODEX_SKILL_HUB_TASKS.md` 的 Phase 0+A1。A2、A3、A4、B、C、D、E 均须后续分别明确授权并使用独立阶段/分支；其中 Link/Sync 只在 A4，API/模型只在默认关闭且逐任务授权的 D 阶段。不得跨阶段提交。
- 先实现并测试**真实 SQLite CRUD + 系统剪贴板**，再进行快捷窗和美术微调。
- 单项功能完成的标准是：代码路径真实 + 能运行 + 有测试或手工复现证据，不是「页面看得到按钮」。
- 若平台或权限行为未在目标系统验证，必须分别明示 `UNVERIFIED_MACOS_RUNTIME` / `UNVERIFIED_WINDOWS_RUNTIME`，不能写成已通过。
- 若缺失必须的开发依赖，说明实际缺失内容和安装指令；不要假设依赖已存在。

## 5. 修改边界

- 界面沿用历史 HTML 原型的配色、CSS Token 与轻量 macOS 视觉语言；V2 工作台以确认版 `PromptDock-Workspace-V2.html` 和更新的产品规范为准。提示词库管理视图的布局、导航、按钮位置和交互以 `PRD.md`、`UI_DESIGN_SPEC.md` 第 3–4 节及当前组件合同为准。**V1.1 例外**：独立 `sticky` 便签允许浅黄色主题；默认舒适模式为 420×695、精简模式为 340×270，只有这两个精确受控尺寸，不允许任意缩放。当前便签行为以 `PRD.md` FR-17 为准，历史原型不构成固定单一尺寸要求。
- 如改数据表，必须新增顺序 migration 并提供升级兼容性测试；不可删现有用户库。
- 新增依赖需解释解决的问题；避免引入不必要的 Node 服务端、ORM、WebSocket、AI SDK。
- 故障时优先保护数据库：禁止在“打不开库”时删除老库新建空库。

## 6. 每阶段验收反馈模板

```text
【阶段】
【Git 分支 / 最新提交 / 工作区状态】
【本阶段实现】
【实际变更文件】
【执行命令和结果】（真实命令、exit code、日志摘要）
【验收用例】（通过/失败/未验证；证据）
【实际数据路径】
【原生 macOS 测试】（是否在 macOS 上测试；没测写 `UNVERIFIED_MACOS_RUNTIME`）
【原生 Windows 测试】（是否在 Windows 上测试；没测写 `UNVERIFIED_WINDOWS_RUNTIME`）
【遗留缺陷】（P0/P1/P2）
【是否达到进入下一阶段的门槛】
```

禁止「应该能」「理论上通过」「我已经完成」而没有运行验证；不伪造构建和测试输出。
