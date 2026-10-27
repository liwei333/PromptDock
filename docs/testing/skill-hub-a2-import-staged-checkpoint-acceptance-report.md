# Skill Hub A2 STAGED Checkpoint Independent Acceptance

**OVERALL: FAIL**

## Metadata

- Task ID: `SH-A2-MAC-IMPORT-STAGED-CHECKPOINT-001`
- Date: `2026-10-27` (Asia/Shanghai)
- Verifier: Codex independent verifier (root thread)
- Repository: `/Users/qianduoduo/Desktop/AI_app/PromptDock`
- Baseline: `ec18779 docs: accept backed-up checkpoint repair`
- Candidate: `1a029ca feat: stage verified Skill import candidates`
- Branch: `feat/skill-hub-a2-import-staged-checkpoint`
- Report Path: `docs/testing/skill-hub-a2-import-staged-checkpoint-acceptance-report.md`
- Implementation Status: executor reported `IMPLEMENTATION_COMPLETE`; that report was used only as a verification lead
- Required Acceptance: `L1_STATIC_REVIEWED`, `L2_BUILD_VERIFIED`, `L3_CONTRACT_VERIFIED`, `L4_RUNTIME_VERIFIED`, `L4_DB_VERIFIED`
- Achieved Acceptance: `L1_STATIC_REVIEWED`, `L2_BUILD_VERIFIED`, `L4_RUNTIME_VERIFIED`, `L4_DB_VERIFIED` for the covered normal and failure paths
- Missing Acceptance: `L3_CONTRACT_VERIFIED` because a macOS-valid source-folder name accepted by the existing preview/prepare/BACKED_UP pipeline cannot reach `STAGED`
- Repair Required: `YES`
- Repair ID: `SH-A2-MAC-IMPORT-STAGED-CHECKPOINT-001-R1`
- Next Action: complete and independently verify R1 before any `SWITCHING`, central-library publication, Skill indexing, cleanup, UI/IPC, or later A2 work

## Verification Governance

- Role: `VERIFIER`
- State transition: `IMPLEMENTED -> VERIFYING -> FAIL`
- Applied invariants:
  - `IMPLEMENTED != PASS`
  - `No Evidence, No PASS`
  - `Executor Cannot Self-Approve`
  - `Verifier Must Independently Verify`
  - `Blocking AC Failure -> Overall FAIL`
  - `FAIL -> Repair First`
- Skills used:
  - `open-code-review-delegate`: OCR supplied deterministic file selection and rule resolution only; no OCR-side LLM or credential was used
  - `ai-task-governor`: Full Evidence Matrix, gate selection, counterexample verification, FAIL persistence, and Repair Contract
  - `verification-before-completion`: fresh focused, full regression, build, formatting, platform, Git, and verifier-authored counterexample evidence

## Changed Files Snapshot

- `BASELINE_CHANGED_FILES`: none; implementation started from clean `ec18779`.
- `FINAL_CHANGED_FILES`: exactly six contract-allowed files in one implementation commit:
  - `M src-tauri/src/skill_hub/import_backup.rs`
  - `A src-tauri/src/skill_hub/import_persistence.rs`
  - `A src-tauri/src/skill_hub/import_stage.rs`
  - `M src-tauri/src/skill_hub/mod.rs`
  - `M src-tauri/src/tests/mod.rs`
  - `A src-tauri/src/tests/skill_hub_import_stage_tests.rs`
- Task-attributable changes: shared immutable-file persistence primitive, private staging coordinator, BACKED_UP helper visibility/refactor, module registration, and 16 focused tests.
- Attribution: `CERTAIN`.
- Diffstat: `6 files changed, 2792 insertions(+), 176 deletions(-)`.
- Implementation worktree before this report: clean on `feat/skill-hub-a2-import-staged-checkpoint`, HEAD `1a029ca`.
- Verifier counterexample test was added temporarily, executed, then removed with `apply_patch`; the implementation worktree was restored exactly before this report was added.

## Classification

- Task Type: `BACKEND`, `FILESYSTEM_PERSISTENCE`, `DB_PERSISTENCE`, `IDEMPOTENCY`, `RECOVERY`
- Risk Type: path semantics, candidate integrity, immutable checkpoint publication, concurrency, owned cleanup, transaction rollback
- Touched Layers: crate-internal coordinator, source and private control-root filesystem, existing repository transition path, file-backed SQLite, tests
- Task Size: `MEDIUM`
- Evidence Matrix Type: `Full`
- Selected Gates: G0 Baseline, G1 Scope, G2 Contract, G3 Architecture, G4 Test, DB/Filesystem Persistence, G5 Regression, G6 Evidence
- Not Applicable Gates: Browser/UI; Windows runtime is explicitly non-blocking for this macOS-first task

## OCR Delegation and Review Coverage

- `ocr delegate preview --format json --from ec18779 --to 1a029ca`: exit `0`.
- Total files: `6`.
- Reviewable files: `6`.
- Excluded files: `0`.
- Insertions/deletions: `2792/176`.
- `ocr delegate rule --format json <six files>`: exit `0`; Rust rules resolved for all files.
- Host review coverage: `6/6`, skipped `0`, coverage `100%`.

## Top Blocking AC Results

| Top AC | Result | Independent Evidence |
|---|---|---|
| TOP-AC-01: copy every accepted frozen source into an exact private candidate without changing source or central library | **FAIL** | Existing project behavior accepts `valid\\folder` as a platform-valid macOS root child. A verifier test proved preview, prepare, and BACKED_UP succeed, but STAGED returns `IMPORT_STAGING_INVALID`. `validate_candidate_path` rejects the full serialized path because `validate_relative_path` unconditionally rejects `\\`. |
| TOP-AC-02: append-only canonical `staged.json` while preserving `journal.json` | PASS | Focused success, retry, malformed/symlink/conflicting winner, inode, and no-clobber tests pass; static review found no journal replacement path. |
| TOP-AC-03: persist candidate/checkpoint before the atomic DB transition and exact sequence-2 event | PASS | Real file-backed SQLite tests prove exact metadata/event order, rollback on event failure, retry reuse, reopen integrity, and one sequence-2 event. |
| TOP-AC-04: safe retry, concurrency, conflicts, failures, and owned cleanup | PASS for covered cases; does not cure TOP-AC-01 | Concurrent-winner, cleanup-failure, source race, candidate mismatch, symlink, checkpoint fault, and stale-target tests pass. |
| TOP-AC-05: stop at STAGED and avoid central/index/UI/IPC/later-state drift | PASS | Complete diff and runtime assertions show no central target write, Skill fact write, migration, dependency, UI/IPC, or later-state implementation. |

## Gate Results

| Gate | Result | Evidence |
|---|---|---|
| G0 Baseline | PASS | Task Contract, execution report, clean baseline, candidate commit, environment, and exact diff range were available. |
| G1 Scope | PASS | Exactly six allowed files; no migration, dependency, lockfile, UI/IPC, central publication, Skill indexing, or later state. |
| G2 Contract | **FAIL** | TOP-AC-01 is violated for a source-folder name explicitly accepted as macOS-valid by the existing project contract. |
| G3 Architecture | **FAIL** | Preview/binding validation treats `\\` as an opaque macOS folder character, while the new checkpoint-path validator treats it as universally invalid; the pipeline has inconsistent path semantics. |
| G4 Test | **FAIL** | The committed 16-test suite omits this existing macOS path-contract regression; the verifier-authored counterexample fails with exit `101`. |
| DB/Filesystem Persistence | PASS for covered persistence semantics | Normal, concurrent, rollback, retry, reopen, integrity, foreign-key, sync, and no-clobber paths have real runtime evidence. The path-contract failure still blocks the task overall. |
| G5 Regression | **FAIL** | Existing `backslash_root_child_is_opaque_and_bad_neighbor_does_not_abort_scan` establishes the accepted macOS behavior; the new stage rejects the same naming class. |
| G6 Evidence | PASS | Full matrix, 6/6 source review, fresh commands, and an independent failing runtime counterexample support a definitive FAIL. |

## Full Evidence Matrix

| AC | Requirement | Implementation Evidence | Verification Evidence | Boundary / Negative Evidence | Verdict |
|---|---|---|---|---|---|
| TOP-AC-01 [BLOCKING] | every source accepted by the frozen new-import pipeline can be copied to the private candidate with safe platform-correct folder semantics | `copy_candidate_blocking`; `validate_candidate_path`; `open_candidate_dir`; frozen manifest copy/verification | normal focused test passes, but verifier test with folder `valid\\folder` fails after preview, prepare, and BACKED_UP succeed | macOS backslash root child is already covered as platform-valid in `skill_hub_tests`; STAGED returns `IMPORT_STAGING_INVALID` | **FAIL** |
| TOP-AC-02 [BLOCKING] | immutable append-only staged checkpoint and unchanged journal | typed schemas; shared hard-link publisher; bounded nofollow readback | focused 16/16; journal bytes/inode and staged bytes/hash assertions | malformed, unknown-field, wrong chain/operation/manifest, symlink, and concurrent winner cases | PASS |
| TOP-AC-03 [BLOCKING] | candidate/checkpoint durability precedes exact DB transition | coordinator ordering; production repository transaction | event-failure rollback/retry, exact event sequence, reopen, integrity and FK checks | target appears after checkpoint; DB remains BACKED_UP with durable checkpoint/candidate | PASS |
| TOP-AC-04 [BLOCKING] | idempotent retry/concurrency and owned cleanup | candidate UUID ownership; winner validation; capability-relative recursive cleanup | focused concurrency and fault tests pass | source identity/content/exec race, candidate missing/extra/changed/exec, parent/file symlinks, cleanup failure | PASS for covered cases |
| TOP-AC-05 [BLOCKING] | no work beyond STAGED | diff and module wiring | source/central manifests unchanged; Skill facts `(0,0,0)`; no backup; no later event | searches found no network, process, central write, later transition, migration, dependency, UI/IPC | PASS |

### Acceptance Level Evidence

- Required Acceptance: `L1_STATIC_REVIEWED`, `L2_BUILD_VERIFIED`, `L3_CONTRACT_VERIFIED`, `L4_RUNTIME_VERIFIED`, `L4_DB_VERIFIED`.
- Achieved Acceptance: static review, build/static checks, and real runtime/DB evidence for the covered paths.
- Missing Acceptance: `L3_CONTRACT_VERIFIED` for macOS-valid source-folder path semantics.
- Self-report evidence was used only as a clue.
- Runtime/DB evidence used native macOS tempfile trees and file-backed SQLite.

## Commands Actually Executed

| Command | Result | Purpose |
|---|---|---|
| startup Git gate (`pwd`, status, branch, log) | exit 0; clean candidate branch at `1a029ca` | baseline and attribution |
| `git diff --name-status/stat/check ec18779..1a029ca` | exit 0; exactly 6 files; no whitespace errors | scope |
| `git rev-list --count` / `git merge-base` | one implementation commit; merge base `ec18779` | candidate isolation |
| OCR preview/rule for `ec18779..1a029ca` | exit 0; 6 reviewable, 0 excluded | deterministic file/rule selection |
| `cargo test --manifest-path src-tauri/Cargo.toml --locked skill_hub_import_stage_tests -- --nocapture` | exit 0; 16/16 | submitted focused suite |
| focused backup/preflight/prepare/recovery/Skill Hub suites | exits 0; 16/16, 12/12, 12/12, 17/17, 46/46 | affected regression |
| verifier temporary test `verifier_macos_backslash_source_folder_reaches_staged` | **exit 101; 0/1**; panic reports `IMPORT_STAGING_INVALID` | independent macOS path counterexample |
| `cargo test --manifest-path src-tauri/Cargo.toml --locked` | exit 0; 200/200 | full Rust regression apart from the omitted counterexample |
| `cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check` | exit 0 | Rust formatting |
| `cargo clippy --manifest-path src-tauri/Cargo.toml --locked --all-targets --all-features -- -D warnings` | exit 0 | strict Rust static analysis |
| `cargo build --manifest-path src-tauri/Cargo.toml --locked` | exit 0 | locked Rust build |
| `pnpm test:run` | exit 0; 23 files, 293 tests | frontend regression |
| `pnpm typecheck` | exit 0 | TypeScript/Vue contract |
| `pnpm build` | exit 0; 2439 modules | production frontend build |
| `pnpm format:check` | exit 0 | frontend formatting |
| post-counterexample `git diff --check` and status | clean before adding this report | verifier test fully removed |

## Counterexample / Negative Verification

| Risk | Checked? | Evidence | Verdict |
|---|---|---|---|
| macOS-valid source root contains a literal backslash | YES | preview/prepare/BACKED_UP succeed; STAGED fails with `IMPORT_STAGING_INVALID` | **FAIL** |
| source bytes, identity, or executable changes during copy | YES | focused tests reject with `BASE_STALE` and clean owned candidate | PASS |
| staging/checkpoint/candidate parent or candidate file is a symlink | YES | focused tests reject without following outside targets | PASS |
| malformed, unknown-field, wrong-operation, wrong-chain, or wrong-manifest checkpoint | YES | winner preserved; no DB advance | PASS |
| candidate missing/extra/changed/executable mismatch | YES | STAGED retry rejects | PASS |
| two BACKED_UP calls create different candidates | YES | one checkpoint/candidate/event winner; loser cleanup | PASS |
| sequence-2 event insertion fails | YES | DB rolls back; checkpoint/candidate retained and reused | PASS |
| source/library/target becomes stale before or after checkpoint | YES | no premature DB transition; post-checkpoint artifacts retained where required | PASS |
| copy/write/sync/checkpoint/readback/cleanup fault | YES | stable failure and retry evidence; cleanup failure does not advance that call | PASS |

## Root Cause

- Existing service validation and the accepted regression at `src-tauri/src/tests/skill_hub_tests.rs:2195` treat a literal backslash in a first-level folder name as an opaque, platform-valid character on Unix/macOS.
- `src-tauri/src/skill_hub/import_stage.rs:795` validates the entire slash-delimited control-root-relative checkpoint path with `validate_relative_path`.
- `src-tauri/src/skill_hub/security.rs:194` rejects any string containing `\\` on every platform because that helper is designed for portable Skill-file relative paths.
- The frozen folder segment is already matched exactly later in `validate_candidate_path`, and all filesystem opens use fixed capability-relative components. Reusing the file-path validator for the whole serialized candidate path therefore rejects a legitimate macOS folder instead of adding a necessary confinement check.

## DB Persistence Result

- Schema constraints: unchanged; no schema or migration change.
- Read/write semantics: operation and event mutations use the production repository.
- Transaction boundary: candidate/checkpoint precede the repository transaction; injected event failure rolls back state and event together.
- Current/history semantics: successful covered paths produce exactly sequence 0/1/2 and one `IMPORT_STAGED` event.
- Real persistence: file-backed SQLite, close/reopen, `PRAGMA integrity_check=ok`, and zero foreign-key violations are covered.
- Blocking note: DB correctness on the normal path does not compensate for the macOS-valid source that cannot enter that path.

## Blocking Findings

### P1 — macOS-valid backslash folder cannot reach STAGED

- Failed AC/Gates: TOP-AC-01, G2 Contract, G3 Architecture, G4 Test, G5 Regression.
- Code: `src-tauri/src/skill_hub/import_stage.rs:790-810`, specifically line 795; conflicting established behavior at `src-tauri/src/tests/skill_hub_tests.rs:2193-2223` and unconditional rejection at `src-tauri/src/skill_hub/security.rs:192-202`.
- Reproduction: create an external Skill root named `valid\\folder` on macOS, then run the production preview -> prepare -> BACKED_UP -> STAGED chain. The first three steps succeed; STAGED returns `IMPORT_STAGING_INVALID` and the DB remains `BACKED_UP`.
- Impact: a user-visible import accepted and durably prepared by earlier A2 steps cannot progress, so the STAGED checkpoint is not complete for the project’s established macOS input domain.

## Non-Blocking Findings

- `UNVERIFIED_WINDOWS_RUNTIME`: explicitly non-blocking for this macOS-first task.
- The implementation is large but remains attributable to one filesystem/DB closure and stays inside the exact six-file allowlist; size alone is not the failure reason.

## Regression Result

- Result: **FAIL**.
- Preserved behavior: normal new-import staging, immutable journal/checkpoint behavior, concurrency, rollback/retry, symlink confinement, source/central non-mutation, exact event sequence, no Skill facts, and no later state.
- Regressed behavior: compatibility with the existing macOS-valid first-level folder-name domain.

## Repair Required

- YES.
- Repair ID: `SH-A2-MAC-IMPORT-STAGED-CHECKPOINT-001-R1`.
- Failed AC/Gates: TOP-AC-01; G2, G3, G4, G5.

## Minimal Repair Contract

### Objective

Make STAGED candidate-path validation preserve the project’s existing platform-correct folder-component semantics, so every macOS-valid frozen source folder accepted by preview/prepare/BACKED_UP—including a literal backslash—can stage safely without weakening path confinement.

### Allowed Changes

- `src-tauri/src/skill_hub/import_stage.rs`
- `src-tauri/src/tests/skill_hub_import_stage_tests.rs`
- No other production, test, schema, migration, dependency, lockfile, IPC, UI, or documentation file may change in the Repair implementation commit.

### Must Fix

1. Replace the incorrect whole-string use of `validate_relative_path` in `validate_candidate_path` with validation appropriate to the serialized six-segment candidate-path schema.
2. Preserve exact fixed segments, canonical operation UUID, canonical candidate UUID, exact frozen folder equality, control-root relativity, and rejection of absolute paths, `.`/`..`, empty components, extra/missing components, forward-slash injection, and actual platform separator escape.
3. On macOS/Unix, preserve a literal backslash inside the frozen folder segment as an opaque filename character. Do not trim, normalize, rewrite, percent-encode, hash, or otherwise change the frozen folder or stored candidate path.
4. Add a permanent production-path regression test proving an external Skill root named `valid\\folder` completes preview -> prepare -> BACKED_UP -> STAGED; verify exact candidate bytes, recovery metadata/path, source/central non-mutation, sequence-2 event, and idempotent STAGED retry.
5. Add or retain negative tests for absolute/`..`/empty/extra-component/wrong-folder/wrong-UUID checkpoint paths and symlink confinement. The Repair must not make malformed checkpoints acceptable.

### Preserve

- All previously passing TOP-AC-02 through TOP-AC-05 behavior.
- Existing `journal.json` bytes/hash/inode/no-clobber behavior.
- Candidate exact manifest, sync, checkpoint, concurrency winner/loser, owned cleanup, stale-source/library/target, DB rollback/retry/reopen, privacy, and error-code contracts.
- No central-library target write, Skill fact write, later state, IPC/UI, migration, dependency, or network work.
- The general `validate_relative_path` contract for frozen Skill-file paths; do not weaken that shared helper to fix a candidate-folder validation mismatch.

### Required Verification

Re-run the original complete verification set, including focused stage, backup, preflight, prepare, recovery, Skill Hub, full Rust, fmt, strict Clippy, locked build, Vue tests, typecheck, Vite build, Prettier, Git range checks, and macOS platform evidence. The new backslash-folder test must fail on `1a029ca` and pass after the Repair. Independent verification must re-run the entire original acceptance workflow.

## Final Decision Rationale

`FAIL`. The submitted implementation has strong normal-path, concurrency, rollback, no-clobber, and persistence evidence, but a Blocking Contract/Regression counterexample remains: an input explicitly accepted as valid by the existing macOS project path model cannot reach STAGED. Because TOP-AC-01 requires the staging closure for the frozen source domain and any Blocking AC failure forces an overall failure, later A2 work cannot begin.

## Next Action

Implement and independently verify `SH-A2-MAC-IMPORT-STAGED-CHECKPOINT-001-R1`. Do not dispatch `SWITCHING`, central-library publication, indexing, cleanup, UI/IPC, or any later feature until R1 receives an independent PASS.
