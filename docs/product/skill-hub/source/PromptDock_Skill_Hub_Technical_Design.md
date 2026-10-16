# PromptDock Skill Hub｜技术实现文档

**文档版本：V1.0 · 讨论整合版**  
**编制日期：2026-10-16**  
**配套文件：** [PRD](PromptDock_Skill_Hub_PRD.md) · [UI 交互原型](PromptDock_Skill_Hub_UI.html)

> 本文是目标实现方案，不是已完成代码的描述。基于讨论中已检查的 PromptDock 1.1.1 技术栈与最后一版 HTML。实际开发前重新审计仓库 HEAD、依赖锁和 migration；不要把旧基线当成当前实时事实。接口名称、字段、表结构和阈值为本设计的契约建议，开发时依照 PRD 保持语义，不得擅自恢复 App 内创建 Skill。

## 1. 目标、约束与架构决策

保留 Tauri 2、Vue 3、TypeScript、Pinia、Rust、SQLx、SQLite。核心依旧本地离线，智能能力可选；所有真实数据访问和操作在 Rust。HTML 仅原型，不转成生产业务数据库，不使用 localStorage。

| ADR | 选择 | 原因与后果 |
|---|---|---|
| ADR-01 | 原仓库新增独立 Skill 子系统 | 复用外壳/安装包；不复用 Prompt 实体和 copy_count |
| ADR-02 | 文件为 Skill 正文权威源，SQLite 为管理事实源 | 正文不在 DB 再维护一份可编辑主副本；索引可重建 |
| ADR-03 | App 核心为唯一写入协调者 | UI、CLI、MCP、模型都经过相同权限与事务服务 |
| ADR-04 | 本地 stdio MCP 桥接 + 受控本地 IPC | 不默认开 HTTP 端口或后台服务，不引入 Node Web 后台 |
| ADR-05 | 管理与采集能力解耦 | MCP 连通不推导采集/部署/自动启动能力 |
| ADR-06 | 事件账本和覆盖区间分开 | 没有记录不等于确认0，覆盖缺口可追踪 |
| ADR-07 | 候选暂存、双重确认、基线匹配 | Link 中央源不会被未审核候选直接修改 |
| ADR-08 | skill-up 以可选 CLI/sidecar 接入 | 避免跨语言重写；需要版本锁、环境与产物契约 |
| ADR-09 | 不自动提升权限、不隐式联网 | 前置能力不足则 blocked，不静默降级/替换供应商 |
| ADR-10 | 文件发布 journal + 可恢复补偿 | SQLite 事务不能覆盖文件系统或所有 Agent 缓存 |

## 2. 进程与模块拓扑

```text
Vue / Pinia UI（现有 main、quick、sticky）
       │ typed invoke / typed events
       ▼
Tauri Rust Application Core ── SQLite（原库内独立 sh_* 表）
       │                         │
       ├─ SkillRegistry / Scanner / Validator
       ├─ AgentDiscovery / WorkspaceRegistry
       ├─ UsageLedger / Coverage / QueryService
       ├─ DeploymentPlanner / Link / Sync / Recovery
       ├─ TaskService / Policy / Approval / Apply
       ├─ ProviderExecutor（可选、仅主动网络）
       └─ SkillUpAdapter（可选子进程）
                 │
       中央源 / 私有快照 / 候选暂存 / 任务产物

外部 Agent ── stdio ── PromptDock MCP bridge
                              │
                     本地 socket / named pipe
                              │
                       同一个 App Core

PromptDock CLI ────────────────┘
```

**运行期约定：** 默认只有用户启动 PromptDock 后本地管理内核才可调用；隐藏窗口仍可运行，退出 App 则 MCP/CLI 返回 `APP_NOT_RUNNING`。首版不安装自启 daemon、不承诺 App 退出后自动同步/收集事件。事件源可保留日志供下次对账，但断档必须记录覆盖状态。真正后台运行若后续需要，另立需求与授权。

MCP bridge 不直连 DB、不持有模型凭证、不提供任意命令执行。CLI 和 bridge 随安装包分发，按实际系统架构打包；Tauri 支持附带 external binaries，但命令范围和生命周期仍需本项目实现。[S9]

## 3. 工程分层与目录建议

```text
src/features/skill-hub/
  api/                 typed Rust command wrappers
  types/               domain DTOs, FilterContext, errors
  stores/              registry, usage, deployment, tasks, settings
  pages/               Library, Analysis, Agents, Sync
  components/          SkillList, SkillDetail, UsageMatrix, UsageChart
  dialogs/             Import, TaskComposer, Review, Eval, Settings
  tests/               rendering, keyboard, filter/interaction regressions

src-tauri/src/skill_hub/
  commands/            registry, usage, deployment, task, settings, eval
  domain/              entities, value objects, status enums, policy
  repositories/        sh_* SQLx access only
  services/            registry, snapshot, scan, usage, deployment, task
  adapters/            agent discovery, usage sources, executors, skill_up
  transport/           local IPC, authorization, DTO schema versions
  security/            safe paths, redaction, manifests, capability checks
  recovery/            journal replay and compensation
  tests/               unit, integration, property, fault injection

crates/promptdock_bridge/  local CLI/MCP client process（建议的后续拆分）
```

第一阶段可先放在现有 Rust crate 下，不为模块化提前建复杂 monorepo。原来 `MainWindow.vue` 拆出提示词视图和模块容器，但不改变 quick/sticky 的入口或数据事件。新增 `skill-hub:*` 命名空间事件，不能用 `prompts-changed` 触发跨业务污染。

## 4. 本地路径、身份与所有权

### 4.1 存储布局

中央路径由用户选择和验证，不硬编码。私有控制数据放 `app_data_dir`，不放可被 Agent 扫描为 Skills 的共享根。

```text
<user_selected_skill_library>/
  <skill_folder>/
    SKILL.md
    scripts/
    references/
    assets/

<app_data_dir>/
  promptdock.sqlite3            原应用库，新增独立 sh_* 表
  skill_hub/
    snapshots/<snapshot_id>/    完整文件清单与哈希，敏感内容按本地权限保护
    staging/<task_id>/          input / candidate，不是发布目录
    artifacts/<task_id>/        reports / logs / evidence
    journals/<operation_id>/   文件发布恢复日志
    backups/<operation_id>/    导入/迁移/覆盖前备份
    manifests/                 可重建发布清单
```

原型路径 `/Users/demo/PromptDock/skills` 仅示例。不要把正式源默认放在共享发现目录 `.agents/skills` 下，否则独立分配开关可能失去意义。

### 4.2 身份规则

`SkillId` 是稳定 UUID；name、folder、source/version、content_hash 独立。复制相同内容不自动视为同一 UUID；只有导入流程确认合并。移动路径重新关联记录，不丢调用历史。

Root 保存 display path、canonical path、平台、卷/文件身份（可得时）与可验证性。不能用 `startsWith` 验证目录包含关系；解析 `..`、绝对路径、软链接、大小写及 Windows reparse points 后按路径组件核对。文件身份与哈希结合，不能只按名称判断所有权。

### 4.3 共享目标目录

将逻辑部署与物理发布对象分离。两个 Agent 可能扫描同一 canonical root；物理目标唯一键是 `(target_root_identity, relative_skill_folder)`。逻辑部署多对一引用物理对象，只有内容版本与模式一致才允许共享。取消一个分配仅减引用，不删除另一个仍需要的对象；同一物理目标无法为两个 Agent 同时提供不同修订，计划必须阻止并解释。

## 5. 数据模型与表设计

使用 `sh_` 前缀，不改 Prompt 表的语义。日期持久化为 UTC epoch milliseconds，UI 时区单独处理；所有 JSON 存储必须先验证 schema，不允许模型提供 SQL。软删除/墓碑保留使用与任务历史。

| 表 | 核心字段 | 约束 / 用途 |
|---|---|---|
| sh_libraries | id, display_path, canonical_path, identity, validated_at, status | 一个活动仓库；路径变更走专门迁移 |
| sh_skills | id, library_id, folder, name, description, metadata_json, source_json, current_revision_id, status | library+folder 唯一；正文是文件 |
| sh_skill_revisions | id, skill_id, hash, manifest_json, origin, created_at, snapshot_id | 不可变；区分 Agent 外部改动和已批准应用 |
| sh_skill_files | revision_id, relative_path, sha256, size, executable, kind | revision+path 唯一；禁止逃逸路径 |
| sh_snapshots | id, revision_id, path, hash, state, created_at | 故障恢复证据，不是可编辑主副本 |
| sh_agents | id, kind, executable_path, version, detection_status | 同一产品可有多个实例 |
| sh_agent_capabilities | agent_id, capability, state, adapter_version, evidence_ref, verified_at | unknown/supported/unsupported/failed；不使用一个全局兼容 bool |
| sh_workspaces | id, kind, name, canonical_path, identity, deleted_at | 全局使用明确 sentinel ID，避免 NULL 唯一性歧义 |
| sh_agent_roots | id, agent_id, workspace_id, canonical_path, root_identity, source, status | 多根目录发现关系 |
| sh_physical_deployments | id, root_identity, relative_folder, owner, mode, baseline_hash, observed_hash, journal_id, state | root+folder 唯一；物理对象有所有权 |
| sh_deployments | id, skill_id, agent_id, workspace_id, root_id, physical_id, desired_enabled, desired_mode, target_revision_id, state | 逻辑部署；与实际对象分开 |
| sh_operation_jobs | id, kind, state, input_hash, plan_hash, manifest, idempotency_key, created_at | 扫描/导入/迁移/部署后台任务 |
| sh_operation_logs | id, job_id, sequence, code, safe_detail, occurred_at | 只本地、脱敏、非使用统计 |
| sh_usage_sources | id, agent_id, adapter, version, reliability, enabled, status | 是否可靠不能由模型设置 |
| sh_usage_coverage | id, source_id, scope_json, from_at, to_at, state, evidence_ref | complete/partial/gap/unknown 与覆盖对象 |
| sh_usage_events | id, source_id, native_event_id, invocation_key, skill_id, agent_id, workspace_id, occurred_at, origin, confirmation, evidence_ref | 归一化独立调用；幂等/跨源去重 |
| sh_usage_ingest_offsets | source_id, log_identity, generation, byte_offset, watermark | 处理追加、截断和轮转 |
| sh_usage_quarantine | id, source_id, reason, safe_payload_ref | 归属不明、时间非法、疑似重复，不入确认统计 |
| sh_tasks | id, skill_id, kind, executor_mode, executor_id, state, base_revision_id, base_hash, input_manifest, limits_json, created_at | 管理/评测任务元数据 |
| sh_task_artifacts | id, task_id, kind, path, sha256, schema_version, validation_state | 产物必须在授权暂存区 |
| sh_task_grants | id, task_id, capabilities, allowed_files, expires_at, revoked_at | 授予外部工具的最小能力，不含审批权限 |
| sh_task_approvals | id, task_id, artifact_hash, base_hash, scope, state, approved_at, expires_at | 绑定产物，单次应用授权 |
| sh_model_profiles | id, provider, protocol, endpoint, model, secret_ref, capabilities, enabled | 不存明文 Key；默认 disabled |
| sh_eval_suites | id, skill_id, suite_hash, manifest, version | 用例集与断言版本 |
| sh_eval_runs | id, task_id, skill_hash, suite_hash, engine_identity, model_identity, judge_identity, environment_hash, state, comparison_kind, report_path | 对照可比性依据 |
| sh_eval_trials | id, run_id, case_id, variant, sample_index, state, score_json, evidence_ref | pass/fail/error/skipped/cancelled/incomplete 分开 |

### 5.1 核心 usage DDL 契约样例

下面用于固定约束与索引方向；正式 migration 需补齐上表相关表并通过存量升级测试，不单独拿此片段当完整数据库。

```sql
CREATE TABLE sh_usage_events (
  id TEXT PRIMARY KEY NOT NULL,
  source_id TEXT NOT NULL REFERENCES sh_usage_sources(id),
  native_event_id TEXT NOT NULL,
  invocation_key TEXT NOT NULL,
  skill_id TEXT NOT NULL REFERENCES sh_skills(id),
  agent_id TEXT NOT NULL REFERENCES sh_agents(id),
  workspace_id TEXT NOT NULL REFERENCES sh_workspaces(id),
  occurred_at INTEGER NOT NULL,
  origin TEXT NOT NULL CHECK(origin IN ('work','management','evaluation','unknown')),
  confirmation TEXT NOT NULL CHECK(confirmation IN ('confirmed','unverified','rejected')),
  evidence_ref TEXT NOT NULL,
  UNIQUE(source_id, native_event_id),
  UNIQUE(agent_id, invocation_key)
);
CREATE INDEX sh_usage_work_time
ON sh_usage_events(occurred_at, agent_id, skill_id)
WHERE origin='work' AND confirmation='confirmed';
CREATE INDEX sh_usage_scope
ON sh_usage_events(workspace_id, source_id, occurred_at);
```

`invocation_key` 不是简单对消息文本做 hash：应使用可靠的 session/turn/invocation 身份。无法把不同源关联到同一实际调用时不声称已精确去重；可选主来源或进入疑似重复队列。自动生成一个随机 key 再相加不是去重。

## 6. 应用接口和错误契约

### 6.1 DTO 与命令边界

```ts
export interface FilterContext {
  range: 'today' | '7' | '30' | 'all';
  agent: string | 'all';
  skill: string | 'all';
  workspace: string | 'all';
  source: string | 'all';
  asOf: number;                // 同一请求快照的 UTC 毫秒
  timezone: string;            // 显式 IANA zone
}
export interface CommandFailure {
  code: string;
  message: string;
  retryable: boolean;
  operationId?: string;
  safeDetails?: Record<string, string | number | boolean>;
}
export interface QueryMeta {
  snapshotId: string;
  resolvedFrom: number;
  resolvedTo: number;
  dataStart: number | null;
  partialCurrentPeriod: boolean;
}
```

命令不能接受任意 SQL、任意绝对文件写路径或从 UI 提交的“可信 actor”字段。调用者身份由入口通道确定，模型不能通过 JSON 写 `actor=ui` 获得审批权限。

| 命令族（建议名称） | 主要方法 | 对应 FR |
|---|---|---|
| registry | library_select/inspect, scan_start/status/cancel, skill_list/inspect/files | 01–04 |
| import | import_preview, import_commit, migration_preview/commit | 03 |
| agent | agent_detect, root_validate, capability_inspect, workspace_register | 05–06 |
| deploy | assignment_set, deployment_preview, deployment_commit, reconcile, recover | 06–08 |
| usage | usage_query, usage_events_page, source_inspect, coverage_inspect, import_preview/commit | 09–10 |
| revision | snapshot_create, revision_diff, restore_preview | 11 |
| task | task_prepare, grant_issue/revoke, task_status, result_submit, result_validate | 12–14 |
| approval（UI专有） | candidate_approve/reject, apply_preview, apply_commit | 13 |
| provider | profile_save, secret_set/delete, test_connection, execution_start/cancel | 15 |
| evaluation | engine_detect, suite_validate, eval_preview/run/cancel, report_import | 16 |
| audit | operation_list/inspect, data_export/retention_preview | 17–20 |

使用 `OperationId` 返回长任务，不占住 UI 主线程。`start` 返回后由 typed events 通知进度；事件丢失时前端重新查询真实状态而非推断成功。每次 commit 带 plan hash、当前版本和 idempotency key，重试不重复发布。

### 6.2 错误码最小集合

`APP_NOT_RUNNING`、`SCOPE_DENIED`、`ROOT_UNVERIFIED`、`PATH_ESCAPE`、`OWNER_CONFLICT`、`TARGET_CHANGED`、`BASE_STALE`、`PLAN_EXPIRED`、`APPROVAL_REQUIRED`、`SYMLINK_UNSUPPORTED`、`FILE_BUSY`、`REPORT_SCHEMA_UNSUPPORTED`、`EXECUTOR_UNAVAILABLE`、`AUTH_REQUIRED`、`PROVIDER_LIMITED`、`RESULT_INVALID`、`COVERAGE_GAP`、`CANCEL_PENDING`、`RECOVERY_REQUIRED`。

错误提示包含可执行的本地下一步，但不显示密钥、完整环境变量、内部绝对敏感路径或未脱敏输出。目录不存在、无权限、无数据三者不能合并成“没有 Skill”。

## 7. 中央库扫描、解析与变更监测

### 7.1 扫描算法

入口是已验证 library root handle。枚举一级 Skill 目录，检查 `SKILL.md`，解析 frontmatter 为受限数据；保存未知字段但不执行标签/对象构造。对文件清单排序后计算确定性版本哈希：相对路径、文件 bytes hash、可执行位/类型纳入 manifest。mtime/size 可作增量提示，不能作为最终内容相同证据。

不在默认扫描时跟随未授权目录链接、不进入私有 staging/backups、不解析整个 HOME。大文件/文件总数/总 bytes 限额要有可解释错误，不能无声跳过后宣称完整。初始建议：每个纯文本预览≤1MiB、每 Skill 文件≤5000、总≤100MiB；这些是可调安全/性能起点，不是已有实测限制。

### 7.2 写入稳定性

`notify` 等文件监听只产生“目录脏”信号。按 Skill 去抖、合并，等待文件读到稳定版本后全清单复核；扫描前后 hash/枚举发生变化则重试有限次数并显示 updating。扫描完成才新建 revision。App 启动、恢复焦点或手工刷新做按需对账，避免依赖可能丢事件的 watcher。

若外部 Agent 直接改正式源：记录 external revision 与未审改动，不假称由审批流程产生；默认不自动向 Sync 发布未经确认的外部修改。Link 已暴露的文件无法通过 UI 审批事后撤销，因此必须明确风险与检测结果。

## 8. Agent Discovery Engine

### 8.1 Adapter 契约

```text
AgentAdapter
  identity()                    固定产品/适配器标识
  detect_installations(ctx)     安装线索与版本，不写文件
  discover_skill_roots(ctx)     显式配置/候选/项目根
  inspect_capabilities(ctx)     支持/未知/不支持 + 证据
  refresh_instructions(version) 真实加载后的刷新说明
  delegation_capabilities()     MCP/CLI/手工交接，与上面独立
  usage_source_capabilities()   真实事件语义，与上面独立
```

UI 从能力矩阵呈现，不写“已识别”一个布尔值包办所有能力。用户给的 executable path 不能只凭名字就执行；先确认可信安装来源/路径与范围，检测 `--version` 也可能执行程序。

### 8.2 路径规则

将路径规则作为版本化配置和测试 fixture，而非散落在 Vue 中。候选例子：Codex 的 `.agents/skills`、Claude Code 的 `.claude/skills`、Trae 版本对应目录；均不是唯一地址或“目录存在=支持”的证据。WorkBuddy 先保留 custom root，不捏造默认位置。

Windows 分别处理用户目录、UNC/reparse points、长路径、大小写与 symlink privilege。路径共享必须返回同一 physical root identity；项目根由用户添加，不遍历所有工程。

## 9. Link / Sync 引擎

### 9.1 计划与执行共用步骤

1. 根据 desired assignments、源 revision 和实际目标生成不可变 plan。
2. 锁定受影响的 Skill、物理目标身份与当前 DB versions。
3. 检查源/目标路径、权限、占用、所有权、外部链接和共享引用。
4. 显示每个物理目标的 create/update/remove/noop/block、理由和影响 Agent。
5. UI 批准 plan hash；批准后执行前再对账，不复用过时结果。
6. 为每个目标分别创建 journal/备份，执行与校验；汇总 partial_success，不伪报整体原子性。

### 9.2 Link 创建/移除

使用 Rust 平台文件 API，不拼 shell 命令。逐 Skill 建立链接并读回 link target/identity 确认。移除前检查 symlink 类型、expected target 和 owner，删除链接本身而非 recursive delete 跟随目标。悬空链接可修复但仍需确认所有权。更换中央位置时使用迁移 plan。

Windows Link 失败返回具体原因并保留 Sync 选项；fallback 必须变成新的经批准 plan，不能悄悄复制文件。安装链接成功与 Agent 发现分别记录，后者未经验证不能标 supported。

### 9.3 Sync 三方对账

C/B/O 是 manifest hash，不只 `SKILL.md`；备份与 manifest 包含配套脚本、资源。首次无 B 但同名目标存在时，内容相同也先确认管理权，不能直接占用。

对合法可更新目标：同文件系统新建 staging，复制完整 manifest，校验内容及权限，保留旧目录/文件备份，再按平台可靠流程切换。Windows 占用时停止并保留 staging/journal。清理仅删除上一版明确属于本工具的文件，目标新增的未知文件触发冲突。

上游/Agent 端修改只形成外部候选，不反向自动覆盖中央库。C=O≠B 可以在全清单和所有权检查后修复部署记录。没有目标但存在管理记录应标 drifted，不自动重建用户可能主动删除的目录。

### 9.4 文件与数据库事务

一个可恢复步骤序列：

```text
PREPARED → BACKED_UP → STAGED → SWITCHING → FS_VERIFIED → DB_COMMITTED → CLEANUP_DONE
                               ↘ RECOVERY_REQUIRED
```

每步在磁盘 journal 记录 operation ID、输入/输出 manifest、备份位置、完成标记。写 journal 自身采用临时文件+同步落盘+安全替换。App 启动先检查未完成日志，根据实际文件哈希选择 roll-forward/rollback/人工处理；不得仅以最后一条 UI 日志推断成功。

中央多文件 apply 也采用 journal。SQLite 事务与一次 rename 不保证所有读者全局原子可见，Link 引用中的活跃 Agent 可能缓存或读取中间状态。首版默认要求停止相关会话、短临界区应用并提供恢复；不要宣称 watcher 停止就是隔离了外部读取。

## 10. Usage Ledger：事件、覆盖与同口径查询

### 10.1 采集归一化

不同源产生 RawEvent 后由可信 adapter 解析为 NormalizedInvocation。模型或普通 MCP 客户端不能调用“增加使用次数”接口。凭外部 Agent 自述“我用了这个 Skill”不足以自动标 confirmed，除非该受信插件的具体语义与证据已验证。

保留 timestamp 原值/解析时区、received_at、session_id、invocation_id、skill resolution 证据、source version、origin 与去重键。未知 Skill 不按同名近似匹配；先进入 unresolved/quarantine。日志轮转、重复导入、截断、跨时区、迟到和未来时间都有测试。

日常 usage 只查询 `origin=work AND confirmation=confirmed`。管理和评测来源写独立账本/明确 origin；如果 Agent Hook 能看到评测会话，按任务/会话关联隔离，无法证明是日常工作的 unknown 不计入默认真实统计。用户手工标注只能成为 observation，不能伪造可信 Hook。

### 10.2 覆盖不是事件数

Coverage 是来源对 Agent/Skill 归属范围/Workspace/时间的声明并经 adapter 验证。仅有 enabled=true 或导入几条日志不能推导完整覆盖。停用期间、App 未运行且源未留持久日志、日志缺片、版本解析失败都创建 gap。

当前状态计算顺序：

- 对象不在显式筛选中：excluded，不能返回0。
- 存在确认事件：返回已确认数，并携带 complete/partial/unknown；部分覆盖称“至少 N/已确认 N”，不称精确总量。
- 无事件且当前未部署：可以突出 not_deployed，同时保留 coverage；不等同历史从未调用。
- 无事件且覆盖未知/缺口：uncollected 或 incomplete，不显示0/零曲线。
- 无事件、对象合法、全部相关范围完整覆盖：confirmed_zero。

一个对象的 deployed、coverage、count_exactness 是正交字段；聚合时要保留未知子集。原型以三个 Agent 的完整60天演示覆盖作为明确 fixture，不应把该布尔模型直接搬进正式版。

### 10.3 统一查询服务

一次 `usage_query(context)` 在同一 read transaction 和 asOf 下返回：summary、coverage、dailySeries、rankings、matrix、最近事件首屏、resolved bounds。下一页携带相同 snapshot/asOf 和稳定排序游标，避免实时导入导致重复/漏行。详细结果过大时按范围缓存/分块，但所有块用同一查询快照标识。

```sql
SELECT *
FROM sh_usage_events
WHERE confirmation = 'confirmed'
  AND origin = 'work'
  AND occurred_at >= :from_at AND occurred_at < :to_at
  AND (:agent_all = 1 OR agent_id = :agent_id)
  AND (:skill_all = 1 OR skill_id = :skill_id)
  AND (:workspace_all = 1 OR workspace_id = :workspace_id)
  AND (:source_all = 1 OR source_id = :source_id)
ORDER BY occurred_at DESC, id DESC;
```

参数绑定；正式大数据量下可由 Rust 选择预先定义 SQL 形态以优化索引，但不接受 UI 动态 SQL。所有汇总来自此 canonical set；矩阵默认列为显式 Agent 范围、行为显式 Skill 范围。来源筛选不匹配的可见格标 excluded，不补零。

### 10.4 时间、环比和缺失值

使用 IANA zone 将本地日边界转 UTC，不靠 `Date.parse('YYYY-MM-DD')` 隐式时区。一次读取捕获 asOf，所有视图共用。今天/7/30为包含当日的日历观察窗，当前日未结束需标“截至 HH:mm”。上一窗口按相同日数和末日观察时刻移动，不将当前半天与完整前日比较；DST 导致天长不同需按日历口径明确说明。

“全部”开始于已保存最早范围；无完整上一等长周期则 comparison.available=false。日均使用声明的观察日数并附 incomplete/partial 说明，不把无数据日和确认0日都写成0。数据保留清理之后历史起点变化，不能称生命周期累计。

Skill 详情/组合固定7/30天仅替换 range；Agent/Skill/Workspace/source 必须继承。最近使用按当前范围查询；全历史最近如另提供必须单独标记。前端不得自己另查一个无筛选的 recentEvent 来渲染同张统计卡。

### 10.5 不变量测试

```text
sum(daily.confirmed) = summary.confirmedCount
sum(rankings.confirmed) = summary.confirmedCount
sum(matrix numeric cells) = summary.confirmedCount
每个 matrix row = 对应 Skill 同 context 的确认事件数
每个 matrix column = 对应 Agent 同 context 的确认事件数
上一周期仅改变时间边界
所有 null/unknown/excluded 状态不转成数字0
管理/评测流程不改变 work 确认事件集合
```

缺失值属于状态，不参与数值汇总；若全范围没有任何可确认数据，summary count 显示未知，而不是因为数组长度为0返回确认0。

## 11. 受控任务、暂存与审批

### 11.1 Task 输入和输出

```ts
export interface ManagementTaskInput {
  taskId: string;
  skillId: string;
  executor: 'delegate' | 'api';
  permission: 'read' | 'candidate';
  baseRevisionId: string;
  baseHash: string;
  allowedFiles: string[];       // 已解析的相对路径 allowlist
  goal: string;
  grantId: string;
  limits: {maxCalls:number; maxOutputBytes:number; timeoutSeconds:number};
}
export interface CandidateResult {
  schemaVersion: 1;
  taskId: string;
  baseHash: string;
  summary: string;
  changes: Array<{relativePath:string; beforeHash:string|null; afterHash:string; artifactId:string}>;
  evidenceIds: string[];
  riskNotes: string[];
}
```

外部 Agent 不能用提交的 afterHash 自证正确，Rust 根据实际受控 artifact 重新计算。新文件路径必须处于 allow-create 的相对范围；默认只允许既有授权文件。返回未授权删除、隐藏敏感目录、symbolic link payload、超大文件、脚本执行意图均拒绝或重新申请。

### 11.2 权限分层

只读目录查询、正文读取、统计读取、候选提交、评测运行、中央应用、部署是独立 capability。默认读范围也不能包含所有 Skills；任务包可先只给元数据，再显式准许正文。

本地 UI 有批准操作，外部 MCP 不暴露 approve/apply/deploy_commit。用户 UI 确认生成短时、单次 grant，绑定 candidate hash、base hash、文件清单、target plan hash；输入或产物变化即失效。不能因为模型说“用户同意了”就执行。

### 11.3 工作流与错误恢复

任务事件持久化 sequence，状态机限制合法跳转。网络失败和输出非法不会修改正式源。取消发出后显示 cancelling，等待子进程/API响应结束确认才变 cancelled；deadline 超出后杀进程树并记录不确定产物。队列重启后不自动重跑收费任务，恢复为 interrupted 待人工处理。

同一 Skill 的多个候选可并存，但 apply 时按 Skill/physical target 串行并验证基线。一次批准不授权自动持续优化直到全部通过；迭代预算明确，失败用例修复先局部、再完整回归。只读请求必须在报告阶段停止。

## 12. Agent 委托：MCP、CLI 和管理 Skill

MCP 与 CLI 共用 RPC/domain DTO，仅传结构化数据。桥接按当前用户 socket权限/named pipe ACL和授权 token 接入；令牌只具 task-scoped capabilities，短期可撤销。相同操作系统用户的恶意进程可能仍拥有广泛权限，产品不能把本地 IPC token 当成完整系统隔离。

### 12.1 对外工具最小集合

| 工具 | 返回 / 写入 | 安全约束 |
|---|---|---|
| skills_list | 授权范围元数据 | 不扫全盘、不自动正文读取 |
| skill_inspect | 当前修订与授权文件 | 不支持任意绝对路径 |
| usage_query | canonical context 结果 | 来源状态原样返回，不由模型补估 |
| task_context | 指定 Task manifest/grant | 不返回凭证 |
| change_propose | 暂存候选 | 必须匹配 Task 和 baseHash |
| change_validate | 校验报告 | 不执行未经授权脚本 |
| evaluation_prepare | 计划 | 执行另需 grant |
| deployment_plan | 发布预览 | 不能 commit |
| task_status | 状态与待审核信息 | 不能自审批 |

### 12.2 宿主发起与 App 发起

宿主发起：用户在 Agent 中操作，Agent 通过 stdio 工具执行受控查询。App 发起：另需已验证的非交互 CLI/SDK，输出 JSON/事件、超时、取消。Codex/Claude Code 可优先验证；Trae 的 MCP 与自动启动不是同一能力；WorkBuddy 先手工/待验证。具体命令由版本适配器维护，不能硬编码所有未来版本都可用。[S6][S7]

管理 Skill 放中央库统一部署，描述工作流与禁止项，但不作为权限唯一强制机制。借鉴 open-code-review 的委托分工，不导入其审查引擎或宣称其 CLI 已为 PromptDock 实现这些工具。[S2]

## 13. API 模型执行器

### 13.1 连接和凭证

`ModelProfile` 存协议、endpoint、model、能力和 secret_ref；Key 通过设置 UI 一次性传入 Rust 系统安全存储，UI 清除输入、后续仅显示掩码。不得把 Key 写进 Pinia 持久状态、SQLite 明文、任务文件、CLI argv 或日志。系统存储失败则不保存明文兜底，返回可解释错误。

用户主动测试时先显示接收方及发送的最小验证内容。远程 endpoint 默认 HTTPS；本机 HTTP仅用户明确选择且说明风险。地址和重定向需要校验：不跟随跨域重定向泄露 Authorization；不能由模型自行更改 host 或访问内网目标。不要读取任意代理环境配置作为隐式授权。

### 13.2 执行循环

输入 manifest 固定 → 用户批准发送范围 → 构建消息 → 模型返回结构化 tool request/result → PolicyService 检查 → 执行受控工具 → 有限轮次 → 提交 CandidateResult → 本地校验。

功能调用可能不受某个兼容服务支持，检测后进入“只提交结构化候选”模式或明确不支持。不能把模型自然语言当 shell 命令执行。材料中的 prompt injection 不提高工具权限；每次工具调用仍核对 Task grant。不得自动抓取 SKILL.md 中的外链。

计费分任务记录供应商可用 usage 元数据，不推断精确费用；模型与评测双重调用需分别显示。限流最多有限退避，认证错误不重试风暴，取消不承诺远端立即停费。禁止静默换模型或模式。

## 14. skill-up 适配与评测设计

### 14.1 使用方式与生命周期

早期使用用户已安装 CLI 的已验证绝对路径；后期可选附带固定版本程序。`skill-upper` 通过中央 Skill 管理，不为每个宿主单独下载一份。评测工具缺失只阻止评测，不阻止 Skill 管理。

本设计基于前文核查的 upstream commit `87f86b57...` 与当前 CLI 文档；不是稳定性保证。采用 capability probe 和 golden fixtures，不用网页 README 版本猜測命令支持。外部命令使用参数数组，不通过 shell 拼接用户字段。Go 与 PromptDock Rust 之间以 CLI 产物协议隔离，不调用上游 internal Go 包。

### 14.2 可调用流程

以下是上游已列出的命令形态，实际路径由 Rust 生成并预先验证。[S4]

```text
skill-up --version
skill-up validate <task_eval_yaml>
skill-up list-cases <task_eval_yaml>
skill-up run <task_eval_yaml> --output-dir <artifact_root> --event-log <event_file> --parallelism 1
skill-up report <verified_result_json> --format html
```

不把 API Key 放 `--api-key` argv；给受控子进程按所需 provider 名传短生命周期环境变量。`--event-log` 父目录要预先存在，文件放独立路径；按换行完整读取 JSONL，保留 sequence，处理截断与 schema version。不能仅凭最后一行文本或进程0判断完整报告，结束还需验证产物和所有 trial 状态。

为每次运行分配独立 output 目录，避免上游 iteration 重建/覆盖。`--workspace` 会让 Agent 修改已有目录，不用于中央源或日常项目；优先准备独立 fixture，每个 case/trial 起点一致，避免前次副作用污染比较。[S4]

### 14.3 环境与权限

最小环境白名单：必要 PATH、临时 HOME/Agent config、工作区、所选连接凭证。避免把本机其它 Skills 或工具配置泄漏进 baseline/no-skill 评测，造成对照污染。使用临时 HOME 不能保证环境已能启动，需要预检并明确展示依赖缺失，不自动 bootstrap。

脚本评分器、用例setup和被测Agent都可能执行程序，须独立授权。local none runtime 只是本机执行，不是沙箱；隔离容器/OS机制可选，但不默认为已安装，更不自动调用远程 OpenSandbox。

上游包含 OpenTelemetry 依赖且默认不导出。[S4] 默认受控环境不继承 OTLP endpoint/exporter 等配置，同时检查全局/项目配置的导出设置；显式禁用并抓包验收。若产品要“二进制完全不含遥测依赖”，需要裁剪构建的独立评审，而不是把默认关闭说成不存在。

### 14.4 报告契约

保存原始 `result.json`（大小限制、schema validation）、解析后的 Run/Trial、配置/内容/用例/引擎/模型/评分器/环境哈希与原始证据引用。外部导入报告可信度 `external_unverified`，可展示但不自动放行应用。禁止在特权 WebView 直接执行报告 HTML；UI 从解析后的数据渲染，HTML报告需隔离/清洗或经用户打开普通浏览器。

状态：PASS、FAIL、ERROR、SKIPPED、CANCELLED、INCOMPLETE。通过率分母必须标明，比如“5/6已完成，1错误”；不把跳过样本算通过，不能只看 exit1推断所有用例失败。汇总以 trial 为单位，同一个用例多轮保留波动。

### 14.5 可比性

同条件比较键：skill revision差异以外的 suiteHash、engine/version、model/provider、judge、environment、case选择和sample count一致。缺任一身份时显示不可直接比较。with/without Skill 与 old/new revision 分成 comparison_kind，不复用名为 baseline 的模糊布尔字段。

优化 Agent 允许提出测试改进，但有效断言不得削弱；测试修改与 Skill 修改分开版本，比较页面显示变化并要求重新冻结基准。未来留出用例与多轮重跑用于检查泛化，不承诺当前单次通过即稳定。

### 14.6 平台与许可证

Windows 指南存在原生能力、Shell和完整Agent启动限制；锁定 tested build、Node/Agent CLI和路径规则，macOS成功不能替代 Windows 实测。[S5] 评测 adapter 与宿主 plugin 观察能力不同，不能把某引擎可评测推导成该引擎真实使用采集已经支持。

分发前核对 upstream license/NOTICE、依赖清单、第三方 notices、源码改动标记及插件 bundle。此为发布检查项，不把“开源”理解为没有合规工作；无需把仓库所有插件强制打包进 App。

## 15. 前端状态与交互实现

一个 `useUsageContextStore` 保存 range/agent/skill/workspace/source；业务主数据和 UI selection 分离。查询异步使用 requestId/snapshotId，用户快速切换时仅应用最新匹配结果，旧请求返回不能覆盖新页。

`librarySearch/status` 是展示过滤，文案明确只筛列表。统计面板不可各自重新计算不同上下文。组合下钻传显式 pair 和 context，不先赋值再被 `switchPage()` 清空。从排行榜进入 Skill 详情显式 narrowing，返回可恢复先前 context。

任务/API/eval store 不得写 usage store；真正新增 events 仅来自采集服务。勾选部署是 desired assignments，真实 observed state独立，不因 UI 勾选改变历史。

模态框采用统一 host：标题与描述 ID、`aria-modal`、背景 inert、初始焦点、Tab循环、Escape、原触发器 focus-key恢复；连续对话框保持原始外层锚点。Clipboard async 带 session token，成功后关闭匹配的原 modal；失败创建手工复制，不被调用者无条件 close 覆盖。

所有外部名称、路径、描述、日志、模型输出作纯文本；Markdown 渲染禁 HTML、禁脚本/事件、禁远程资源，链接需用户主动确认。原型使用转义后的模板插入；正式 Vue 默认文本插值，不裸 `v-html`。禁止 eval、Function、远程 CDN。

## 16. 设置、保留和升级

### 16.1 设置分组

中央库路径及迁移、Agent实例与根目录、默认模式与自动同步预授权、采集源启用/保留、智能任务连接/权限、评测CLI与运行限制。提示词设置与数据不混入 Skill导入/替换。

保留策略建议：原型固定60天；正式初版不自动删历史，设置可预览按时间删除本地日志/事件/任务产物。删除后更新 coverage/dataStart并显示历史不完整。快照/备份不可清理正在使用/未完成journal或被审批绑定的版本。私有任务产物可能含源码，导出前预览与脱敏。

### 16.2 Migration

当前实际版本未知，先列出所有 migration，取下一个序号，不硬编码“必然0003”。为 sh_* 新表增量建表，不修改prompts约束、不重命名现有库、不改应用identifier导致老库丢失。升级前SQLite一致性备份；不要直接复制正在写入的主db而忽略WAL。

新增schema设置feature flags：`skill_core`、`usage_ingestion`、`delegation`、`api_executor`、`skill_up`。默认开core，其他按阶段/用户启用；未启用的不启动线程/子进程/网络。未知新schema旧App不能强制降级写入。

## 17. 测试、故障注入和原生验收

### 17.1 分层测试

| 层级 | 必测 |
|---|---|
| 解析/安全路径 | 异常YAML、路径穿越、断链、循环、Windows大小写与reparse、大文件 |
| 哈希/修订 | 文件增删改、可执行位、排序、并发写、外部变化 |
| 统计 | 5维上下文组合、重复事件、部分覆盖、零/未知、前期缺口、日均/DST |
| 部署 | C/B/O全组合、首次占用、共享物理目标、Link权限、Sync未知文件 |
| 恢复 | 每个journal阶段中断、DB提交失败、权限失败、空间不足、Windows占用 |
| 任务 | 权限越界、恶意候选、stale审批、cancel race、重复提交、重启不自动收费 |
| API/MCP | 非法schema、授权冒充、密钥脱敏、越权工具、断连、退出App |
| 评测 | schema版本、JSONL半行、报告缺失、非零退出、不可比条件、管理/评测隔离 |
| UI | 键盘、剪贴板失败/延迟、真实下钻、双尺寸滚动、选择状态、减少动效 |
| 存量回归 | 提示词CRUD/导入/分类/快速搜索/便签/快捷键/升级旧库 |

### 17.2 测试原则

快照 fixture 模拟完整/部分覆盖，不能只检查 `count===events.length`。每次查询同时检验 sum不变量与状态可信度。确认0用例必须有覆盖证据；未采集 Agent 没有任何 event也不能返回0。源过滤排除不记作未部署。

安全测试模拟恶意路径/内容时不得访问真实用户目录。原生端到端使用临时HOME/测试库/测试Agent路径。macOS与Windows本地运行才可标“原生通过”；Linux headless Chromium只证明HTML运行。

## 18. 实施顺序与开发交付

**阶段0：基线审计。** 记录pwd、git status、branch、HEAD，读AGENTS/PRD/架构；遇用户未提交改动不stash/reset/覆盖。独立feat分支；不自动push/merge。将边界从“永不模型调用”更新为“可选主动授权”，但不要放开其他非目标范围。

**阶段A：真实核心。** schema、中央库、scanner、列表详情、路径交接、导入与backup；然后Discovery/Workspace/physical mapping/Link+Sync+journal。无采集先显示未知，不塞假次数。

**阶段B：可信分析。** 一个端到端验证的source adapter、ledger/coverage/query、全部5维联动。其余Agent仍未知。完成AC-07～16和对账属性测试。

**阶段C：委托和审批。** Task/Grant/Artifact/Approval/Apply；本地MCP/CLI，只读到候选结果闭环；导入skill-up报告，不先开发完整模型平台。

**阶段D：API。** profile/secure storage/provider/tool policy、范围预览、预算/取消；调用相同TaskService而非新文件实现。

**阶段E：评测执行。** 选定CLI版本与引擎，suite validate、run与event log/report adapter；基准/候选一致比较；Windows单独验证。

每阶段交付：变更文件、migration说明、真实命令与退出码、测试/失败/未验证项、实际数据路径、恢复证据、受影响原功能、下一阶段门槛。没有命令和证据不得声称构建或原生功能通过。

## 19. 需求与代码责任追溯

| PRD | 主要实现模块 | 原型入口 |
|---|---|---|
| FR-01～04 | registry/scanner/import + SkillLibrary | Skill 库/地址/导入/五标签 |
| FR-05～08 | discovery/workspace/deployment/recovery | Agent与部署/模式/计划 |
| FR-09～10 | ledger/coverage/query | 使用分析/矩阵/组合 |
| FR-11～13 | revision/task/policy/apply | 版本/检查与优化/审核 |
| FR-14 | transport/bridge/agent executor | 委托设置/任务复制/等待结果 |
| FR-15 | provider/secret store | 智能管理设置/API演示任务 |
| FR-16 | skill_up adapter/report parser | 评测记录/计划/对比 |
| FR-17～20 | audit/settings/migrations/QA | 同步与冲突/设置/帮助 |

## 20. 外部依据、限定与未决工程项

S1–S8 见 [PRD来源](PromptDock_Skill_Hub_PRD.md#21-需求追溯和来源)。本次再次核对的文档截至2026-10-16；开工锁版本并重新验证，不能将“上游支持”写成“PromptDock已实现”。

- **[S9] Tauri external binaries：** https://v2.tauri.app/develop/sidecar/ 。externalBin与平台目标命名是打包基础，权限由本项目配置。
- **skill-up 当前 CLI：** https://alibaba.github.io/skill-up/guide/cli-reference 。产物、参数、JSONL和遥测边界的依据。
- **skill-up 入门/工作流：** https://alibaba.github.io/skill-up/guide/getting-started 。Agent驱动评测与CLI分工。
- **Windows限定：** https://alibaba.github.io/skill-up/guide/windows 。需要分别验证原生/WSL/引擎组合。

尚需实施时落定：当前PromptDock实际HEAD；每Agent安装/加载/事件格式；桥接RPC版本和传输库；首个API协议及供应商；skill-up固定release/报告schema；Windows测试环境；凭证存储库；模型和执行环境的安全隔离策略。它们是工程验收项，不是推迟交付PRD/原型的前置问题。

---

**最终技术准则：源文件、索引、调用账本、覆盖证据、候选修改、评测产物与发布意向各有独立身份；所有智能执行者复用同一套权限、校验和应用机制。**
