# PromptDock Skill Hub 分阶段任务与门禁

> 当前执行分支：`feat/skill-hub-a1-registry`。本分支严格只交付 **Phase 0 + A1**；A2、A3、A4、B、C、D、E 是后续独立分支，不得因为原型已有页面而提前实现或宣称完成。

## 共同前置与交付证据

每个阶段开始前必须执行并记录：

```bash
pwd
git status --short --branch
git branch --show-current
git log -1 --oneline
```

阅读 `AGENTS.md`、当前 `PRD.md`、`UI_DESIGN_SPEC.md`、`TECH_ARCHITECTURE.md`、本文件与 [`skill-hub/README.md`](skill-hub/README.md)。遇用户未提交改动不 stash/reset/覆盖；不得直接在 `main` 开发，不自动 push/merge/rebase。

每阶段至少报告：变更文件、migration、真实命令和退出码、通过/失败/未验证用例、实际数据路径、恢复证据、原功能回归及下一阶段门槛。HTML/截图只能作为参考，不能代替 Rust/SQLite/Tauri 原生证据。

共用质量命令按改动范围执行：

```bash
pnpm format:check
pnpm typecheck
pnpm test:run
pnpm build
cargo fmt --manifest-path src-tauri/Cargo.toml --check
cargo test --manifest-path src-tauri/Cargo.toml --locked
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets --all-features -- -D warnings
```

涉及原生目录、权限、剪贴板、链接或窗口行为时，还须在目标 macOS/Windows 环境执行手工验收；未执行写 `UNVERIFIED_MACOS_RUNTIME` 或 `UNVERIFIED_WINDOWS_RUNTIME`。

## Phase 0 — 基线、资料与范围冻结

- [ ] 来源包复制到 `docs/product/skill-hub/source/`，保持供应方 manifest 所列文件字节一致；排除 `.DS_Store`。另以仓库自有 `skill-hub/IMPORT_MANIFEST.sha256` 覆盖并验证 `source/` 下全部保留文件，包括供应方 manifest、`qa/*` 和 `previews/*.png`。
- [ ] 记录来源、导入日期、两个 manifest 的结果与 QA 证据限制；不得把 `qa/validate.py` 的旧结果当作本仓库测试，也不得在字节级存档 `source/` 内原地运行该脚本。需要复验时将完整 source 包（至少 HTML、QA 脚本及所需文件）复制到临时目录后运行。
- [ ] 审计 Git、迁移、窗口、IPC、剪贴板、backup、锁文件和运行环境。
- [ ] 更新 PRD、UI、技术架构、AGENTS 和任务书，明确同应用增量、中央文件真值、`sh_*` 管理事实和核心离线边界。
- [ ] 锁定 D01–D10；记录平台、76/84px rail、离线/API 与原型演示冲突的裁决。

**门槛**：进入 `skill-hub/source/` 后运行供应方 `MANIFEST.sha256` 得到 5/5 通过；进入 `skill-hub/` 后运行仓库 `IMPORT_MANIFEST.sha256`，全部 13 个保留文件通过；相对链接可解析；文档只授权 A1，没有将 A2+ 写成已交付。

## A1 — 中央库登记、扫描、索引与只读 Skill 库

- [ ] 用户通过原生目录对话框明确选择中央 Skill 根目录；验证存在、目录类型、读权限、canonical path 与文件身份并持久化。禁止自动扫描 HOME、Agent 目录或工作区。
- [ ] 只枚举根目录的一级子目录作为 Skill 候选；每个候选必须有 `SKILL.md` 及合法 YAML frontmatter，`name`、`description` 必填，未知元数据原样保留但不执行。
- [ ] 新增前向 migration `0004`，最少包含 `sh_libraries`、`sh_skills`、`sh_skill_revisions`、`sh_skill_files`、`sh_operation_jobs`、`sh_operation_logs`；与已有 Prompt 表、同一个 `SqlitePool`、同一个 `promptdock.sqlite3` 共存。
- [ ] 对排序后的文件 manifest 计算内容哈希；扫描前后复核稳定性，变更中有限重试并显示 updating；相同 manifest 不创建新修订。
- [ ] missing、invalid、permission denied、name conflict、updating、limit exceeded 使用稳定错误码和不同文案，保留最近成功索引与修订历史，不把刷新失败渲染成空库。
- [ ] canonical containment 按路径组件判断；拒绝逃逸、破损、循环、越界 symlink/reparse point；不执行脚本、不抓取 URL、不请求网络。
- [ ] 真实 Skill Hub UI 复用唯一共享 rail；水平导航只开放“Skill 库”，列表与固定详情展示真实概览/文件/版本。Agent 显示“尚未登记/能力待验证”，usage 显示“未采集/未知”，不得显示伪造 `0`。
- [ ] 支持搜索、状态筛选、手工扫描、选择/更改/复制库路径。复制失败时保留可手工选择路径，且绝不增加 Prompt 的 `copy_count`。
- [ ] 目录和索引跨 App 重启保留；不种入演示 Skill、Agent 或统计事件。

**A1 验收**：临时库覆盖中文、多文件、未知 frontmatter、坏 YAML、缺入口、空目录、重名、文件变化、扫描中变化、权限拒绝、大小/数量限额、symlink 逃逸/破损/循环、脚本不执行、URL 不访问；验证 `0001..0003 -> 0004` 存量升级、失败不清库、重启、typed IPC、错误映射、1280×760/1440×820 UI 和旧 Prompt 功能回归。完整质量命令全绿后才能请求原生验收；未原生操作不得标为通过。

## A2 — 本地导入、迁移、快照与恢复

独立分支。实现已有 Skill 的导入预览、去重、受控复制/迁移、快照、回滚与备份恢复；所有文件写入先计划、校验、明确确认，故障需可恢复。不得顺带发现 Agent、部署 Link/Sync 或执行外部工具。

**门槛**：冲突、取消、磁盘写失败、基线变化和回滚均有真实文件证据；A1 回归通过。

## A3 — Agent/Workspace 发现与能力事实

独立分支。以白名单 adapter 发现安装、版本、候选根目录与 workspace；未知/支持/不支持/失败分开，并保存证据和适配器版本。只读探测不得改变目标目录。

**门槛**：至少一个平台上的一个 adapter 端到端验证；其他 Agent 明确未知，不伪报覆盖。

## A4 — 分配、Link/Sync、journal 与恢复

独立分支。完成逻辑分配和物理对象分离、逐目标 Link/Sync 模式、preview/commit/idempotency、owner/baseline 冲突、安全 journal、恢复与对账。不得跟随越界链接或把“分配意向”当成已经部署。

**门槛**：至少一类 Link 和一类 Sync 在支持平台完成创建、冲突、取消、恢复和外部改动对账；不支持的平台/文件系统显式阻止。

## B — 可信使用账本与同口径分析

独立分支。先接入一条可验证的 source adapter，再实现 coverage、confirmed event、quarantine、offset 与统一 Filter Context。管理/评测事件不计工作使用；unknown/gap/partial 绝不等同于 0。

**门槛**：五维筛选及总数/排行/Agent/矩阵/逐日/环比在属性测试中对账；只声称已验证来源的覆盖。

## C — 受控委托、候选、审批与报告导入

独立分支。实现 Task/Grant/Artifact/Approval/Apply，同一 TaskService 支撑本地委托；外部执行者只有最小暂存权限，不能取得审批权限。先完成只读输入到候选结果、人工批准、过期基线阻止应用的真实闭环。

**门槛**：取消、失败、权限越界、产物篡改、基线过期和恢复均有测试；不自动改正式中央文件。

## D — 可选 API 模型执行器

独立、明确授权后才开始。默认关闭；凭据进系统安全存储，不写 SQLite/日志；每个任务展示供应商、endpoint、模型、文件范围、预算和联网事实，并复用 C 的任务/审批/应用路径。

**门槛**：未配置时核心功能完整；主动启用、授权、取消、限额、离线和供应商失败路径均实测。仅配置 profile 不等于允许调用。

## E — 可选 skill-up / 评测执行

独立、明确授权后才开始。锁定一个 CLI 版本和一个验证引擎，校验 suite、运行基准/候选同口径对照、解析事件/报告；版本、环境、模型、judge 或用例变化导致不可比时不允许放行。

**门槛**：至少一份高频 Skill 完成真实旧/新可比评测、失败/取消/不可比/报告损坏路径；Windows 限制单独验证。不安装 skill-up 时 A1–C 仍可用。

## 当前停止线

`feat/skill-hub-a1-registry` 在 Phase 0 与 A1 全部验证并报告后停止。不得在本分支新增导入/迁移写入、Agent discovery、workspace 分配、Link/Sync、usage ledger、任务/审批、MCP/CLI、API/profile/secret、模型调用或 skill-up/评测执行。
