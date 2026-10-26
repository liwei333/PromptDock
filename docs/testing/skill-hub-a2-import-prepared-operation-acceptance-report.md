# Skill Hub A2 Prepared Import Operation Independent Acceptance

**OVERALL: FAIL**

## Metadata

- Task ID: `SH-A2-MAC-IMPORT-PREPARED-OPERATION-001-VERIFY-001`
- Implementation Task ID: `SH-A2-MAC-IMPORT-PREPARED-OPERATION-001`
- Date: `2026-10-26`（Asia/Shanghai）
- Verifier: Codex independent verifier（非原实现执行者）
- Repository: `/Users/qianduoduo/Desktop/AI_app/PromptDock`
- Baseline: `9568713 fix: tolerate noncanonical import display paths`
- Candidate: `e90fdf9 feat: prepare durable Skill import operations`
- Branch: `feat/skill-hub-a2-import-prepared-operation`
- Report Path: `docs/testing/skill-hub-a2-import-prepared-operation-acceptance-report.md`
- Implementation Status: 执行者报告为 `IMPLEMENTATION_COMPLETE`；该自述仅作线索，不作为 PASS 证据
- Required Acceptance: `L1_STATIC_REVIEWED`、`L2_BUILD_VERIFIED`、`L3_CONTRACT_VERIFIED`、`L4_RUNTIME_VERIFIED`、`L4_DB_VERIFIED`
- Achieved Acceptance: `L1_STATIC_REVIEWED`、`L2_BUILD_VERIFIED`、`L4_RUNTIME_VERIFIED`、`L4_DB_VERIFIED`（真实 DB/运行时已执行并取得成功与失败边界证据）
- Missing Acceptance: `L3_CONTRACT_VERIFIED`；合法的 trim 后 256 字符幂等键在 Unicode 空白包裹时无法持久化
- Repair Required: `YES`
- Next Action: 先执行 `SH-A2-MAC-IMPORT-PREPARED-OPERATION-001-R1`，完整重验通过前不得派发 `BACKED_UP`、staging 或任何后续状态/文件写入任务

## Verification Governance

- Role: `VERIFIER`
- State transition: `IMPLEMENTED -> VERIFYING -> FAIL`
- Core invariants applied:
  - `IMPLEMENTED != PASS`
  - `No Evidence, No PASS`
  - `Executor Cannot Self-Approve`
  - `Verifier Must Independently Verify`
  - `Blocking AC Failure -> Overall FAIL`
  - `FAIL -> Repair First`
  - `Out of Scope Blocks Drift`
  - `Repair Must Not Break Passed AC`
- Skills used:
  - `ai-task-governor`: Verify Workflow、Full Evidence Matrix、Gate 与 Repair Contract
  - `open-code-review-delegate`: 仅用于 OCR 的确定性文件选择和规则解析；未调用 OCR 外部 LLM，未配置或请求 OCR LLM 凭据
  - `verification-before-completion`: 提交与最终结论前刷新测试及 Git 证据

## Changed Files Snapshot

### `BASELINE_CHANGED_FILES`

启动时工作区与暂存区均干净。`9568713..e90fdf9` 精确包含：

1. `A src-tauri/src/skill_hub/import_prepare.rs`
2. `M src-tauri/src/skill_hub/mod.rs`
3. `A src-tauri/src/tests/skill_hub_import_prepare_tests.rs`
4. `M src-tauri/src/tests/mod.rs`

统计：`4 files changed, 795 insertions(+), 0 deletions(-)`。

### `FINAL_CHANGED_FILES`

- 实现归因文件仍为上述四个文件；candidate commit 未发生修改。
- Verifier 唯一项目内变更：本验收报告。
- 隔离反例测试只写入 `/private/tmp/promptdock-verify-XPuLLx/repo` 的临时 clone，不属于项目工作区，不会进入提交。

### Task-attributable Changes

| File | Attribution | Review Result |
|---|---|---|
| `src-tauri/src/skill_hub/import_prepare.rs` | 新增 crate-internal coordinator、key 校验、binding 构造、`PLAN_EXPIRED` fallback | Reviewed；发现 1 个 Blocking 跨层约束缺陷 |
| `src-tauri/src/skill_hub/mod.rs` | 注册 crate-internal 模块 | Reviewed；无独立 finding |
| `src-tauri/src/tests/skill_hub_import_prepare_tests.rs` | 新增 9 个 coordinator/SQLite/文件树测试 | Reviewed；主路径覆盖较强，但未覆盖 Unicode/control whitespace + 256 边界的 DB 一致性 |
| `src-tauri/src/tests/mod.rs` | 注册测试模块 | Reviewed；无独立 finding |

- Attribution: `CERTAIN`
- Commit range: 单一提交；`git rev-list --count 9568713..e90fdf9 = 1`
- Merge base: `9568713ca43931329f54d8399575088ed8f164fd`
- 未发现 migration、domain/repository 语义、IPC/UI、依赖、锁文件、中央库文件或后续状态实现进入 candidate diff。

## Classification

- Task Type: `CODE_REVIEW + BACKEND_SERVICE + DB_PERSISTENCE + IDEMPOTENCY`
- Risk Type: SQLite integrity、transaction/event uniqueness、idempotency、error fail-closed、privacy、scope drift
- Touched Layers: crate-internal coordinator、existing service/preflight/repository integration、SQLite persistence tests
- Task Size: `MEDIUM`
- Evidence Matrix Type: `Full`
- Selected Gates: G0 Baseline、G1 Scope、G2 Contract、G3 Architecture、G4 Test、DB Persistence、G5 Regression、G6 Evidence
- Not Applicable Gates: Browser/UI、network/API、Windows native runtime
- Medium-task counterexample requirement: satisfied；覆盖超过 3 个高风险反例

## OCR Delegation Result and Review Coverage

### Preview

`ocr delegate preview --format json --from 9568713 --to e90fdf9`：exit code `0`。

- mode: `range`
- from: `9568713`
- to: `e90fdf9`
- merge_base: `9568713ca43931329f54d8399575088ed8f164fd`
- total_files: `4`
- reviewable_count: `4`
- excluded_count: `0`
- total_insertions: `795`
- total_deletions: `0`

### Rules

`ocr delegate rule --format json <all four reviewable_files>`：exit code `0`。

- schema version: `1`
- one Rust rule group matched `**/*.rs`
- all four reviewable files were included
- no compatibility fallback was needed
- no OCR-side LLM was invoked

### Coverage

- `total_files = 4`
- `reviewed_files = 4`
- `skipped_files = 0`
- `coverage_rate = 100%`

完整 diff、完整新增文件、调用方、`ValidatedImportPlan`/plan store、service preview、domain validation、repository transaction、migration `0005`、preflight/recovery/Skill Hub 回归测试均已阅读。没有因为发现首个问题而停止其余文件覆盖。

## Top Blocking AC Results

| Top AC | Result | Independent Evidence |
|---|---|---|
| TOP-AC-01 | PASS | 启动路径/分支/HEAD/洁净状态匹配；range 仅四个 allowlist 文件；`git diff --check` 为 0；无 migration/domain/repository/IPC/UI/依赖或后续状态 diff。 |
| TOP-AC-02 | **FAIL** | `import_prepare.rs:52-54` 使用 Rust `trim().chars().count()` 接受 trim 后 256 字符 key，并在 `:89` 原样持久化；但既有 `0005_skill_import_recovery.sql:4` 使用 SQLite 默认 `trim()`，只移除 ASCII U+0020。隔离测试中 `U+3000 + "界"×256 + U+3000` 的 Rust trim 后长度为 256，却被真实 SQLite 拒绝为 `IMPORT_OPERATION_INVALID`。合法输入未满足 coordinator 合同。其余子项（只收 token/key、消费前校验、stored plan、UUID、repository 复用、错误脱敏）通过。 |
| TOP-AC-03 | PASS | frozen source/baseline/recovery JSON、`target-absent:` lowercase SHA-256、state=`prepared`、sequence=0 `IMPORT_PREPARED`、Skill/revision/file=0 均由真实测试验证；source/central 递归 manifest 前后相同；生产模块无文件写 API。 |
| TOP-AC-04 | **FAIL** | 同 key/同 binding、fresh-token、lost-response、different binding、非 `PLAN_EXPIRED` fail-closed 等均通过；但 key 合法性与 DB 可持久化集合不一致，使一个按合同合法的 key 失败。非法 key 前置拒绝语义本身通过。 |
| TOP-AC-05 | PASS | 所有 Required Verification 均由 verifier 亲自运行；真实文件型 SQLite、重开、`integrity_check=ok`、`foreign_key_check=0`、文件清单与故障注入均取得独立证据。Windows 未验证按合同记为 `UNVERIFIED_WINDOWS_RUNTIME`，不单独导致失败。 |

## Gate Results

| Gate | Result | Evidence |
|---|---|---|
| G0 Baseline | PASS | Task Contract、Execution Report、commit range、四文件 diff、相关源码/schema/repository/tests 均可访问；启动 Git 门禁全匹配。 |
| G1 Scope | PASS | candidate 只含四个允许文件；无 A2 后续状态、filesystem write、migration、IPC/UI、依赖或测试弱化。 |
| G2 Contract | **FAIL** | TOP-AC-02 与 TOP-AC-04 的 trim 后字符数/原值持久化合同在 Unicode 空白边界失败。 |
| G3 Architecture | **FAIL** | coordinator/domain 的 Rust trim 输入域与 SQLite schema 的默认 trim 约束不一致，形成跨层 contract mismatch。 |
| G4 Test | **FAIL** | 所有仓库测试与构建均绿，但 verifier-only 高风险反例以 exit `101` 稳定复现合法 key 失败；现有测试未覆盖该组合。 |
| DB Persistence | **FAIL** | 真实文件型 SQLite 对 contract-valid key 拒绝写入。其他原子性、唯一性、重开、FK/integrity 证据通过。 |
| G5 Regression | PASS | preflight 12/12、recovery 12/12、Skill Hub 46/46、Rust 160/160、Vue 293/293；无已有测试弱化。 |
| G6 Evidence | PASS | Full Evidence Matrix 完整；所有 Blocking AC 有代码、命令、运行时、DB 与反例证据；结论不依赖执行者自述。 |

## Full Evidence Matrix

| AC | Requirement | Implementation Evidence | Verification Evidence | Boundary / Negative Evidence | Verdict |
|---|---|---|---|---|---|
| TOP-AC-01 [BLOCKING] | 精确 baseline、归因、四文件范围，无下一状态或额外层变更 | candidate 单提交四文件；`mod.rs`/`tests/mod.rs` 仅模块注册 | 启动 Git 命令、OCR preview、`git diff --name-status/stat/check` | `rg` 未在生产模块发现 fs write、backup/staging/journal/transition；无 excluded review files | PASS |
| TOP-AC-02A [BLOCKING] | 调用方只能传 token/key；先校验 key；只从 `consume_and_revalidate` 获得 plan；服务端 UUID；复用 repository | `import_prepare.rs:22-49,64-114` | 完整静态调用链；prepare tests 9/9；UUID、stored plan 与 repository path 断言 | invalid key 不消费 token；caller 无 binding/operation ID 参数 | PASS |
| TOP-AC-02B [BLOCKING] | trim 后字符数 1..=256 的 key 合法且原值不 trim/改写 | `import_prepare.rs:52-54,89`；domain `validate_non_empty` 同样使用 Rust trim/chars | verifier-only 256 个 `界` key 通过并原样恢复；padded ASCII key 的仓库测试通过 | `U+3000 + 界×256 + U+3000`：Rust trim count=256，但真实 SQLite INSERT 失败；SQLite 直接查询输出 `258|256`（默认 trim / 显式 Unicode trim） | **FAIL** |
| TOP-AC-02C [BLOCKING] | 错误脱敏，不泄漏 token/key/display path/body/manifest | 固定 invalid/conflict/preflight 错误；DB error display 为泛化信息 | invalid/preflight tests 断言 token/path/key 不出现；noncanonical test 断言 body/displayPath 不持久化 | verifier failure 也只返回通用 `IMPORT_OPERATION_INVALID`，未泄漏 key/path/body | PASS |
| TOP-AC-03A [BLOCKING] | frozen binding v1 字段准确 | `new_import_operation` 只读取 validated stored plan；明确构造 source/baseline/recovery JSON | `prepare_creates_exact_frozen_binding...` 逐字段断言；noncanonical plan_hash 断言 | source manifest 无 displayPath/name/description/metadata/body；baseline 仅 schema/classification/target/ownership | PASS |
| TOP-AC-03B [BLOCKING] | 只创建 PREPARED operation + sequence=0 event；不创建 Skill/revision/file；不写文件 | repository 固有事务插入 prepared row/event；coordinator 不调用 transition/fs API | operations/events=`1/1`；state=`prepared`；event code/sequence；Skill/revision/file=`0/0/0` | source/central manifest before==after；故障注入证明 event insert 失败时 operation/event=`0/0` | PASS |
| TOP-AC-04A [BLOCKING] | 同 key/binding 幂等；different fresh binding 冲突；丢响应重试返回同 ID | `PLAN_EXPIRED` 仅分支 lookup；repository binding comparison + UNIQUE key | lost response、two fresh tokens、different binding tests；recovery 并发两连接测试 | 事实始终保持单 operation/single event；冲突后旧 binding 未变 | PASS |
| TOP-AC-04B [BLOCKING] | 非 `PLAN_EXPIRED` 不得 fallback；非法 key 不消费 token/写 DB | match guard 只匹配 `error.code()=="PLAN_EXPIRED"`；validation first | `BASE_STALE`、`ENTRY_MISSING`、`APPROVAL_REQUIRED` + existing key；preflight regression覆盖 `PATH_ESCAPE`/`CONTENT_UPDATING` | unknown token + unknown key 保持 `PLAN_EXPIRED`；invalid key 后原 token 可用 | PASS |
| TOP-AC-04C [BLOCKING] | 所有 contract-valid key 均能通过真实持久化路径 | coordinator/domain accept set 应与 DB schema一致 | verifier-only 256 Unicode characters pass | Unicode whitespace padded boundary被 DB 拒绝，因此整体幂等 key 合同不闭合 | **FAIL** |
| TOP-AC-05 [BLOCKING] | Required Verification、真实 SQLite、重开、integrity/FK、回归和 Full Matrix | 项目测试使用 `Database::connect_path(tempdir/promptdock.sqlite3)` 与真实 repository | 全部 required commands；reopen evidence；integrity=`ok`；foreign keys=`0` | 不访问真实用户 DB；无联网；Windows 明确未验证 | PASS |

### Evidence Quality Notes

- Automated command evidence: 全部 Required Verification 为当前 verifier 新鲜运行结果；不是复制执行者报告。
- Runtime/DB evidence: 真实 macOS 临时文件树、真实 SQLx/SQLite 文件、重开、PRAGMA 检查、事件失败触发器回滚。
- Code-location evidence: candidate 新文件、preflight、domain、repository、migration 和测试均定位到具体符号/行。
- Contract/schema consistency: 唯一不一致即 Rust trim 与 SQLite default trim 输入域不等价。
- Executor self-report: 仅用于发现命令与预期线索；未用于支撑任何 PASS。

## Commands Actually Executed

| Command | Exit | Key Result / Purpose |
|---|---:|---|
| `pwd` | 0 | `/Users/qianduoduo/Desktop/AI_app/PromptDock` |
| `git status --short --branch` | 0 | `## feat/skill-hub-a2-import-prepared-operation`；启动时 clean |
| `git branch --show-current` | 0 | `feat/skill-hub-a2-import-prepared-operation` |
| `git log -1 --oneline` | 0 | `e90fdf9 feat: prepare durable Skill import operations` |
| `git diff --stat 9568713..e90fdf9` | 0 | 4 files, 795 insertions |
| `git diff --name-status 9568713..e90fdf9` | 0 | 精确四个 allowlist 文件 |
| `git diff --check 9568713..e90fdf9` | 0 | 无输出 |
| `ocr delegate preview --format json --from 9568713 --to e90fdf9` | 0 | 4 reviewable, 0 excluded |
| `ocr delegate rule --format json <4 files>` | 0 | 4 files 全部解析到 Rust rules |
| `cargo test --manifest-path src-tauri/Cargo.toml --locked skill_hub_import_prepare_tests -- --nocapture` | 0 | 9 passed；operations/events 1/1；Skill facts 0/0/0；reopen integrity/FK clean |
| `cargo test --manifest-path src-tauri/Cargo.toml --locked skill_hub_import_preflight_tests -- --nocapture` | 0 | 12 passed；PATH_ESCAPE/CONTENT_UPDATING/atomic consume 等回归通过 |
| `cargo test --manifest-path src-tauri/Cargo.toml --locked skill_hub_import_recovery_tests -- --nocapture` | 0 | 12 passed；两连接幂等、迁移、状态机、回滚通过 |
| `cargo test --manifest-path src-tauri/Cargo.toml --locked skill_hub_tests -- --nocapture` | 0 | 46 passed；预览、安全、扫描与 Prompt 隔离回归通过 |
| `cargo test --manifest-path src-tauri/Cargo.toml --locked` | 0 | 160 passed, 0 failed；doc tests 0 failed |
| `cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check` | 0 | 无格式差异 |
| `cargo clippy --manifest-path src-tauri/Cargo.toml --locked --all-targets --all-features -- -D warnings` | 0 | 无 warning/error |
| `cargo build --manifest-path src-tauri/Cargo.toml --locked` | 0 | dev build 完成 |
| `pnpm test:run` | 0 | 23 files, 293 tests passed |
| `pnpm typecheck` | 0 | `vue-tsc --noEmit` 通过 |
| `pnpm build` | 0 | typecheck + Vite；2439 modules transformed |
| `pnpm format:check` | 0 | Prettier all matched |
| 隔离 verifier test：`cargo test ... verifier_ -- --nocapture` | **101** | 2 tests 中 256 Unicode 字符边界通过；Unicode whitespace padded 合法 key 真实 DB 写入失败 |
| 隔离 verifier test：`cargo test ... verifier_prepared_event_failure_rolls_back_the_operation_fact -- --nocapture` | 0 | 注入 `IMPORT_PREPARED` event insert failure 后 operation/event=`0/0`，重试 `PLAN_EXPIRED` |
| `sqlite3 ':memory:' <Unicode trim diagnostic query>` | 0 | 输出 `258|256`：SQLite default trim 未移除 U+3000，显式 Unicode trim 后为 256 |
| `uname -srm && sw_vers` | 0 | Darwin 25.4.0 arm64；macOS 26.4.1 (25E253) |
| `git diff --check`（报告写入后、提交前） | 0 | 无 whitespace error |
| `git status --short --branch`（报告写入后、提交前） | 0 | 仅本验收报告为 untracked；分支正确 |
| `git diff --cached --name-status`（报告写入后、提交前） | 0 | 无 staged change |
| `git log -2 --oneline`（报告写入后、提交前） | 0 | `e90fdf9` / `9568713` |

说明：Rust 输出中的两个 panic 文本来自既有受控 poison/join-failure 测试，相关测试结果为 `ok`，不属于失败。真正的 verifier-only 失败是 Unicode whitespace padded key 反例。

## Counterexample / Negative Verification

| Risk | Checked? | Independent Evidence | Verdict |
|---|---|---|---|
| 空 key / whitespace-only key | YES | 仓库测试覆盖空白；隔离测试覆盖 empty；均在 consume 前拒绝，DB 0/0 | PASS |
| 256 Unicode 字符 | YES | `"界".repeat(256)` 经真实 coordinator/SQLite 创建并原样读回 | PASS |
| 257 Unicode 字符 | YES | `"界".repeat(257)` 返回 `IMPORT_OPERATION_INVALID`，token 保留，DB 0/0 | PASS |
| 前后 ASCII 空格且 trim 后合法 | YES | 仓库正常创建测试使用 padded key，并断言原值持久化 | PASS |
| 前后 Unicode 空白且 trim 后正好 256 | YES | U+3000 padded key 的 Rust trim count=256，但真实 SQLite 拒绝 | **FAIL** |
| 同 token/key 丢响应重试 | YES | second result `created=false`、同 operation、facts 1/1 | PASS |
| 两 fresh token / same plan / same key | YES | 同 ID、facts 1/1 | PASS |
| fresh different plan / same key | YES | `IMPORT_OPERATION_CONFLICT`，旧 operation/event 未变 | PASS |
| existing key + BASE_STALE | YES | 返回 BASE_STALE，不 fallback | PASS |
| existing key + ENTRY_MISSING | YES | 返回 ENTRY_MISSING，不 fallback | PASS |
| existing key + APPROVAL_REQUIRED | YES | 返回 APPROVAL_REQUIRED，不 fallback | PASS |
| PATH_ESCAPE / CONTENT_UPDATING | YES | guard 静态审查只 fallback PLAN_EXPIRED；preflight 真实回归保留相应错误 | PASS |
| noncanonical display path | YES | stored plan hash 保留；manifest 无 displayPath/body；文件树不变 | PASS |
| prepared event insert failure | YES | 隔离真实 trigger 故障注入；transaction 回滚到 0 operations / 0 events | PASS |
| DB close/reopen | YES | operation/binding/recovery/event 完整相等；sequence=0/code=`IMPORT_PREPARED` | PASS |
| SQLite health | YES | `integrity_check=ok`；`foreign_key_check=0` | PASS |
| source/central mutation | YES | recursive relative path + SHA-256 + bytes + executable manifest before==after | PASS |

## DB Persistence Result

- Schema constraints:
  - `sh_import_operations.idempotency_key` is `NOT NULL UNIQUE` with `CHECK(length(trim(idempotency_key)) BETWEEN 1 AND 256)`.
  - event has FK to operation、`UNIQUE(operation_id, sequence)`、sequence/from/to checks and immutable triggers.
  - Blocking mismatch: SQLite default `trim` semantics do not match Rust `str::trim` semantics.
- Read semantics:
  - `get_import_operation` and `find_import_operation_by_idempotency_key` map binding/recovery JSON back as objects and fail closed on invalid stored enum/JSON.
- Idempotent create semantics:
  - `ON CONFLICT DO NOTHING` followed by key lookup and exact binding comparison.
  - same binding returns existing operation；different binding returns `IMPORT_OPERATION_CONFLICT`.
- Transaction boundary:
  - operation insert、sequence=0 event insert、read-back and commit share one SQL transaction.
  - verifier-injected event failure leaves both tables at zero rows.
- State boundary:
  - coordinator only invokes create；repository creates `prepared` only；no transition call in production module.
- Version/snapshot/history:
  - existing migration/recovery tests preserve v4 history and re-open cleanly；candidate adds no migration.
- Real persistence vs fake/mock:
  - all acceptance DB evidence uses file-backed SQLite through production `Database`/repository paths；no InMemory/Fake/Mock evidence was counted as L4 DB evidence.
- Row/event evidence:
  - success: operations=`1`, events=`1`, event sequence=`0`, code=`IMPORT_PREPARED`, state=`prepared`.
  - Skill facts: skills=`0`, revisions=`0`, files=`0`.
  - failure injection: operations=`0`, events=`0`.
  - reopen: operations=`1`, events=`1`, exact operation equality, integrity=`ok`, FK failures=`0`.

## Source and Central Library Filesystem Evidence

Tests used only `tempfile::tempdir()` locations, never real user `app_data_dir` or an existing PromptDock database.

Recursive fixture manifests record:

- relative path
- SHA-256
- byte size
- executable bit

Observed evidence:

- normal prepare: source files=`2`, central files=`0`, before==after
- noncanonical path prepare: source before==after, central before==after
- prepared-event failure injection: source before==after, central before==after
- candidate production module contains no `std::fs`、`tokio::fs`、copy、rename、remove、create-dir、backup、staging、journal or transition call

## Blocking Findings

### [HIGH][BLOCKING] Contract-valid Unicode-whitespace-padded key is rejected by SQLite

- Path: `src-tauri/src/skill_hub/import_prepare.rs`
- New-file line: `53`
- Related existing schema: `src-tauri/migrations/0005_skill_import_recovery.sql:4`
- Failed AC: `TOP-AC-02`、`TOP-AC-04`
- Failed Gate: `G2 Contract`、`G3 Architecture`、`G4 Test`、`DB Persistence`
- Category: bug / database / idempotency

`validate_idempotency_key` uses Rust `idempotency_key.trim().chars().count()`, so leading/trailing Unicode whitespace is excluded from the 1..=256 limit. The validated original value is intentionally preserved and passed to SQLite. Migration 0005 checks `length(trim(idempotency_key))`, but SQLite's one-argument `trim` removes only ASCII space U+0020. Consequently, a key formed as `U+3000 + "界"×256 + U+3000` is contract-valid in Rust (trimmed character count 256) yet violates the DB CHECK (SQLite length 258). The production path returns `IMPORT_OPERATION_INVALID` instead of creating the PREPARED fact.

Reproduction:

1. Clone candidate `e90fdf9` into an isolated temporary directory.
2. Create a real temporary library/source and file-backed SQLite via production `Database`.
3. Issue a real authoritative plan token.
4. Call `prepare_import_operation` with the padded key above.
5. Observe verifier test exit `101` and safe error `IMPORT_OPERATION_INVALID / 导入操作绑定无法持久化，请检查中央库与绑定约束`.
6. Direct SQLite diagnostic reports `258|256` for default trim length versus explicit U+3000 trim length.

Impact: the caller-visible accepted input contract differs from durable persistence. The failure consumes the single-use token during preflight, writes no operation/event, and forces a new preview. Because key boundary behavior is a Blocking AC and idempotency/DB persistence risk is high, this cannot be treated as a non-blocking edge case.

## Non-Blocking Findings

- None. No low-confidence or style-only findings are reported.

## Regression Result

- Result: PASS for existing repository and application regression surface; overall task remains FAIL due the new counterexample.
- Preserved behavior:
  - preflight 12/12
  - import recovery 12/12
  - Skill Hub 46/46
  - Rust full suite 160/160
  - Vue 23 files / 293 tests
  - Prompt/backup/window paths remain green
- Regression gaps exposed:
  - current prepare tests cover ASCII whitespace and ASCII 257 length, but do not combine Unicode/control whitespace trimming with the exact 256-character persistence boundary.

## macOS Backend Runtime Boundary

- Host: Darwin arm64, macOS 26.4.1 (build 25E253).
- Verified on macOS backend runtime:
  - real temporary directories and multi-file Skill trees
  - canonical/noncanonical absolute source paths
  - real preflight/revalidation
  - real file-backed SQLite and SQLx repository transactions
  - DB close/reopen, `integrity_check`, `foreign_key_check`
  - source/central recursive manifest non-mutation
- Not claimed:
  - no packaged `.app` GUI, directory picker, Tauri command, window, or IPC behavior is in this task
  - no network or external Agent/model execution
- Windows: `UNVERIFIED_WINDOWS_RUNTIME`（合同明确不因此自动失败）

## Repair Required

- YES
- Repair ID: `SH-A2-MAC-IMPORT-PREPARED-OPERATION-001-R1`
- Failed AC/Gate: TOP-AC-02、TOP-AC-04；G2、G3、G4、DB Persistence

## Minimal Repair Contract

### REPAIR CONTRACT

- Repair ID: `SH-A2-MAC-IMPORT-PREPARED-OPERATION-001-R1`
- Original Task: `SH-A2-MAC-IMPORT-PREPARED-OPERATION-001`
- Source Acceptance Report: `docs/testing/skill-hub-a2-import-prepared-operation-acceptance-report.md`
- Required Acceptance: original five tags unchanged
- Evidence Matrix Type: Full

### Root Evidence

- Failing command/test: isolated verifier-only `verifier_unicode_whitespace_padding_uses_trimmed_character_count`, exit `101`.
- Failing runtime/DB evidence: Rust trim count=`256`; production SQLite insert returns safe `IMPORT_OPERATION_INVALID`; operation/event remain `0/0`.
- Relevant code/diff: `import_prepare.rs:52-54,89`; schema constraint `0005_skill_import_recovery.sql:4`.
- Root cause: Rust Unicode whitespace trim semantics and SQLite default trim semantics define different accepted key sets.

### Objective

Make the idempotency-key validation and durable SQLite constraint accept/reject the same input set required by the original contract: trim-aware Unicode character count `1..=256`, while preserving every valid original key byte-for-byte/string-for-string.

### Must Fix

1. Add the smallest forward-compatible schema/application repair; do not rewrite already-applied migration 0005 in place.
2. Ensure all strings for which the contract's trim result contains 1..=256 Unicode scalar values can traverse coordinator -> domain validation -> real SQLite and be read back unchanged.
3. Keep empty/whitespace-only and trim-count 257 inputs rejected before token consumption and before DB writes.
4. Add real file-backed SQLite tests for:
   - empty
   - ASCII spaces/tabs/newlines
   - Unicode whitespace including U+3000
   - 256 and 257 Unicode non-ASCII characters
   - ASCII and Unicode whitespace around an exact 256-character core
   - original valid key preserved exactly
5. Add an upgrade/reopen test proving existing v5 import operations/events survive the new forward migration with unique/FK/trigger/integrity semantics intact.

### Preserve

- Already PASS AC: TOP-AC-01、TOP-AC-03、TOP-AC-05 and all passing subrequirements of TOP-AC-02/04.
- Existing regression paths: original prepare 9、preflight 12、recovery 12、Skill Hub 46、full Rust/Vue suites.
- Public/coordinator contract: only token + idempotency key; server UUID; stored validated plan only.
- Frozen binding/recovery/event shape and `target-absent:` identity algorithm.
- `PLAN_EXPIRED`-only fallback and all other fail-closed errors.
- Transactional operation/event uniqueness and no Skill/revision/file or filesystem writes.
- Error privacy and offline/no-network scope.
- Test strength; no deletion, skip, expectation weakening, or test-only production branch.

### Forbidden

- Do not change original AC/DoD/Required Verification/Evidence Required.
- Do not trim, normalize, case-fold, hash in place of, or otherwise rewrite the valid caller key stored in `idempotency_key`.
- Do not weaken uniqueness, FK, immutable binding/event, state, or event sequence constraints.
- Do not modify unrelated production/UI/IPC/A3+ code.
- Do not add backup/staging/journal/file copy/rename/remove/BACKED_UP behavior.
- Do not use a mock/in-memory DB as the persistence proof.

### Required Regression

- Re-run every original Required Verification command.
- Re-run the exact failing Unicode whitespace boundary against real file-backed SQLite.
- Re-run event failure rollback, same/different binding idempotency, non-PLAN_EXPIRED fail-closed, noncanonical path, filesystem manifest equality, reopen/integrity/FK checks.
- Re-run full Verify Workflow with a new independent Acceptance Report; do not self-approve the repair.

### Executor Final Response

Only `IMPLEMENTATION_COMPLETE` or `BLOCKED`; never `PASS`/`DONE`/`VERIFIED`.

## Final Decision Rationale

The candidate is tightly scoped, statically coherent, and passes all repository-provided verification. Its main PREPARED operation, frozen binding, idempotent retry, fail-closed preflight handling, transaction/event atomicity, filesystem non-mutation, reopen, integrity and regression evidence are strong. However, independent boundary testing proved that the Rust acceptance rule and SQLite durable constraint disagree for a contract-valid idempotency key. That is a direct failure of two Top Blocking ACs and four Blocking Gates. Under `Blocking AC Failure -> Overall FAIL`, the only valid conclusion is `FAIL`.

## Next Action

Execute the minimal R1 repair above, then have a verifier rerun the complete workflow. Do not start `BACKED_UP`, staging, filesystem mutation, IPC/UI, A3/A4/B/C/D/E, or any other next feature before R1 receives an independent `PASS`.
