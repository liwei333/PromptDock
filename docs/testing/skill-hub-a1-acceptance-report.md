# PromptDock Skill Hub Phase 0 + A1 Independent Acceptance Report

Test date: 2026-10-19 (Asia/Shanghai)

Candidate: branch `feat/skill-hub-a1-registry`, application source through commit `1c9b3a2a2561431c9842c6db72790f2328531549` (`feat: add offline Skill Hub A1 interface`). This report is an independent verification artifact and is not implementation evidence for a later phase.

Environment: macOS 26.4.1 (25E253), Apple Silicon arm64, Node 25.6.0, pnpm 10.34.5, Rust/Cargo 1.92.0, Tauri CLI 2.12.2, PromptDock 1.1.2.

## Decision

Overall Phase 0 + A1 gate: **BLOCKED**.

The implementation, static contract, SQLite integration, security boundaries, frontend tests, Rust tests, type checks, lint, builds, and macOS application packaging passed independent verification. No P0 or P1 code defect was found in the reviewed diff.

The phase cannot be promoted to PASS because the frozen A1 contract requires applicable native-operation evidence and the current evidence set does not contain an independently observed native directory-picker/clipboard workflow, the exact 1280×760 and 1440×820 packaged-window layouts, or any Windows 10/11 x64 runtime result. These are evidence gaps, not assertions that the implementation is defective. A2 is not authorized while this gate remains blocked.

Evidence tags reached: `L1_STATIC_REVIEWED`, `L2_BUILD_VERIFIED`, `L3_CONTRACT_VERIFIED`, `L4_DB_VERIFIED`.

Evidence tags not reached: packaged native UI/clipboard verification on macOS and native verification on Windows.

## Review scope and findings

The review used the delegated deterministic selection and rule-resolution workflow for `main...feat/skill-hub-a1-registry`; review reasoning was performed by the host agent. The merge base was `5e703508b85b6d54308fec9f27b50437b55b4ebf`. OCR selected 24 reviewable files and excluded 28 documentation, lockfile, test, manifest, and binary-source-artifact files; the host additionally inspected the relevant excluded tests, contracts, lockfile changes, and manifests.

Reviewed implementation areas:

- sequential migration `0004_skill_hub_core.sql` and preservation of the existing prompt database;
- typed Rust domain, repository, service, error, command, and event boundaries;
- descriptor-relative/nofollow scanning and preview, path normalization, symlink rejection, race handling, limits, stable manifests, immutable revisions, and transactional index updates;
- six narrow Tauri IPC commands using the shared application `SqlitePool`;
- Pinia request ordering, refresh recovery, clipboard error recovery, pure-text rendering, future-stage disabled states, and one shared main-window icon rail;
- A1 Rust integration tests and frontend behavior/layout/API/store tests;
- absence of production `localStorage`, `v-html`, dynamic code execution, network clients, arbitrary SQL IPC, Skill script execution, and URL fetching in the A1 paths.

Result: no actionable code-review finding. Imported source-package HTML, Python QA, JSON, Markdown, and preview PNG files are not runtime application code. Their repository copies are byte-identical to the user-provided package except for the source folder's absent `.DS_Store`; both `MANIFEST.sha256` checks passed.

## Acceptance matrix

| Acceptance item | Result | Evidence |
| --- | --- | --- |
| `SH-A1-01` sequential 0001→0004 upgrade, preservation, no demo Skill rows | PASS | Rust migration/fresh-database/reopen/failure-preservation tests passed against real temporary SQLite files. |
| `SH-A1-02` real local Unicode and multi-file scan persisted | PASS | Rust service integration creates a real Unicode directory tree, scans files, persists library/index/revision/file rows, closes, and reopens the database. |
| `SH-A1-03` unchanged rescan is idempotent | PASS | Integration test asserts one revision and `changed_count=0` after an unchanged rescan. |
| `SH-A1-04` file change creates a new revision and retains history | PASS | Integration test mutates a real indexed file and asserts a second distinct manifest/revision. |
| `SH-A1-05` malformed/missing/duplicate Skill states are explicit | PASS | Partial-invalid and duplicate-name tests passed; UI tests render invalid/conflict/updating states distinctly. |
| `SH-A1-06` missing root/Skill retains last good history | PASS | Missing root and deleted Skill tests passed and preserve prior revision/file rows. |
| `SH-A1-07` permissions/limits fail stably without partial revision | PASS with platform boundary | Limit and POSIX permission-mode tests passed on macOS; Windows permission semantics remain unverified. |
| `SH-A1-08` symlink/path escape does not escape the selected root | PASS with platform boundary | Root/file/intermediate swap tests and symlink escape/broken/loop/in-root-link tests passed on Unix; Windows reparse-point runtime remains unverified. |
| `SH-A1-09` changing content is reported as updating and preserves last good revision | PASS | Deterministic repeated-mutation test passed. |
| `SH-A1-10` scripts and URLs remain inert | PASS | Integration test verifies executable script and remote URL are indexed data only; static scan found no A1 network or process-execution path. |
| `SH-A1-11` UI uses real list/filter/detail/files/versions and unknown ≠ zero | PASS at component/contract level | Frontend tests cover real DTOs, filters, five detail tabs, pure-text preview, unknown Agent/usage states, refresh recovery, and no demo insertion. Packaged native observation remains pending. |
| `SH-A1-12` path copy succeeds through the real system clipboard and visibly recovers on failure | BLOCKED | API/component tests cover the plugin call and failure recovery, but no packaged native copy/paste was independently observed. |
| `SH-A1-13` one rail and usable native layouts at 1280×760 and 1440×820 | BLOCKED | Static layout contracts and Main integration tests passed, but the two exact packaged native sizes were not independently observed. |
| `SH-A1-14` migration/scan failure preserves the old DB and exposes recovery | PASS | Migration failure, scan failure, missing root, panic, and refresh-snapshot preservation tests passed. |

## Independently executed commands

| Command | Result | Evidence summary |
| --- | --- | --- |
| `ocr delegate preview --format json --from main --to feat/skill-hub-a1-registry` | PASS | Deterministic range selection: 52 changed files, 24 reviewable, 28 excluded. |
| `ocr delegate rule --format json <selected files>` | PASS | Language-appropriate correctness/security/performance/maintainability/test rules resolved; no OCR-side LLM was used. |
| `pnpm test:run` | PASS | 22 test files, 281 tests passed, 0 failed. |
| `cargo test --manifest-path src-tauri/Cargo.toml --locked` | PASS | 109 tests passed, 0 failed; binary and doc-test targets passed. Xcode emitted cache/FSEvents environment warnings only. |
| `pnpm format:check` | PASS | Prettier reported all matched application files formatted. |
| `pnpm typecheck` | PASS | `vue-tsc --noEmit`, exit 0. |
| `pnpm build` | PASS | Vite transformed 2,437 modules and produced the production frontend bundle. |
| `cargo fmt --manifest-path src-tauri/Cargo.toml -- --check` | PASS | Exit 0. |
| `cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets --all-features -- -D warnings` | PASS | Exit 0 with warnings denied. |
| `cargo build --manifest-path src-tauri/Cargo.toml --locked --offline` | PASS | Exit 0. |
| `pnpm tauri build --debug --bundles app` | PASS | Generated `src-tauri/target/debug/bundle/macos/PromptDock.app`, 40.88 MiB. |
| `codesign --verify --deep --strict src-tauri/target/debug/bundle/macos/PromptDock.app` | FAIL, non-blocking P2 | Debug bundle reported `code has no resources but signature indicates they must be present`; this reproduces the known packaging/signature artifact and is not presented as a signed distributable. |
| `shasum -a 256 -c MANIFEST.sha256` in both source-package directories | PASS | Five manifest-listed source files passed in both locations. |
| `diff -rq <download package> <repository source copy>` | PASS with expected exclusion | Only `.DS_Store` exists solely in the download directory. |
| `python3 qa/validate.py` in the imported source package | BLOCKED, non-product gate | The historical source-package visual QA script could not run because Python `playwright` is not installed. Its checked-in result is not counted as independent acceptance evidence. |
| `git diff --check main...HEAD` | DOCUMENTED EXCEPTION | It reports trailing spaces only in two byte-identical imported Markdown source documents. Removing them would break the archived-source identity; application formatting checks passed. |

## Data and safety boundaries

- Rust acceptance tests used temporary real SQLite files named `promptdock.sqlite3`; no user application database was opened or modified during this independent verification.
- The production database path remains `app_data_dir/promptdock.sqlite3`. Skill content remains in the user-selected central local library; `sh_*` tables contain configuration/index/revision/file/status/operation facts only.
- No network access, cloud service, model call, telemetry, updater, automatic paste, Agent scan, Link/Sync, import, deployment, or A2–E behavior was added or exercised.
- The generated debug bundle is a build artifact only. It was not launched against the user's existing `com.promptdock.local` application data.

## Native verification boundaries

- `UNVERIFIED_MACOS_RUNTIME` — packaged native directory picker, isolated central-library selection, real system clipboard round-trip, exact 1280×760 and 1440×820 layouts, Prompt-library regression in the packaged candidate, and Option+Space foreground behavior were not observed in this acceptance run.
- `UNVERIFIED_WINDOWS_RUNTIME` — Windows 10/11 x64 build, directory/reparse semantics, native clipboard, 1280×760 and 1440×820 layouts, and `Ctrl+Alt+Space` behavior were not tested because no Windows runner was available.

## Defects and next gate

- P0: none found.
- P1: none found in code; the native acceptance evidence gap blocks stage promotion.
- P2: debug macOS bundle strict signature verification fails; imported Python visual-QA script cannot run without Playwright. Neither is treated as evidence that the A1 runtime feature is broken.

Next authorized task: close the A1 native acceptance evidence on an isolated macOS application identifier and temporary Skill library, record exact evidence, preserve `UNVERIFIED_WINDOWS_RUNTIME` if no Windows runner exists, and stop. If a product defect is found, fix it test-first on a separate `fix/...` branch and rerun the full gate. Do not begin A2 until a subsequent independent acceptance decision promotes A1.

## 2026-10-19 isolated macOS native acceptance follow-up

### Follow-up decision

Follow-up status: **BLOCKED**.

This follow-up closed the previously missing native macOS evidence for the directory picker, real SQLite indexing, actual system-clipboard write, exact 1280×760 and 1440×820 packaged-window layouts, prompt-library regression, restart persistence, permissions, file limits, and concurrent content mutation. No P0 or P1 product-code defect was found, so no product source or migration was changed.

The overall Phase 0 + A1 gate remains blocked for two evidence-integrity reasons:

1. the isolated bundle reported `Option+Space · 已注册`, but three automated/synthetic key-injection methods did not activate the Quick window while Calculator was foreground; a physical-key observation is still required and this result is not classified as a product failure;
2. the formal user database's SHA-256 and mtime changed during the acceptance window while the already-installed formal PromptDock process was running. Process/file-handle inspection proved the candidate process used only the isolated identifier and database, but it cannot prove that the formal database itself remained byte-for-byte unchanged. The strict before/after invariant therefore failed.

Windows runtime remains `UNVERIFIED_WINDOWS_RUNTIME`. A2 was not started.

### Branch, build, and isolation traceability

- Follow-up branch: `fix/skill-hub-a1-native-acceptance`, created from clean commit `5ed6dbc` (`docs: record Skill Hub A1 independent acceptance`).
- Temporary root: `/tmp/promptdock-a1-native.Of49La`.
- Temporary Tauri override: `/tmp/promptdock-a1-native.Of49La/tauri.acceptance.conf.json`, SHA-256 `ba45ee2177d47b40b1c0b9c1a40c984135f82fb30b29fcb4c769bfdc83cdf578`.
- Isolated application name: `PromptDock A1 Acceptance`.
- Isolated application identifier: `com.promptdock.a1acceptance.of49la`.
- Packaged executable: `src-tauri/target/debug/bundle/macos/PromptDock A1 Acceptance.app/Contents/MacOS/promptdock`, SHA-256 `07bb7ffdecbe3669d53fd29dd8efb9f36b5c837d8d3e6d231573a899f242878c`.
- Bundle file-manifest composite SHA-256: `1af9a9362159e1aea3e66a2e404ff14cc75e0dc7af4556277399816a45893f27`.
- Isolated application-data directory: `/Users/qianduoduo/Library/Application Support/com.promptdock.a1acceptance.of49la`.
- Isolated database: `/Users/qianduoduo/Library/Application Support/com.promptdock.a1acceptance.of49la/promptdock.sqlite3`; the directory did not exist before the first launch.
- Selected fixture library: `/tmp/promptdock-a1-native.Of49La/library`; PromptDock persisted its canonical path as `/private/tmp/promptdock-a1-native.Of49La/library`.
- The repository's `src-tauri/tauri.conf.json` was not edited. Temporary configuration, fixture files, helper binaries/source, SQLite files, logs, and application bundles are not committed.

The isolated process was observed as:

```text
/Users/qianduoduo/Desktop/AI_app/PromptDock/src-tauri/target/debug/bundle/macos/PromptDock A1 Acceptance.app/Contents/MacOS/promptdock
```

`lsof` for that process showed only the isolated bundle and `com.promptdock.a1acceptance.of49la/promptdock.sqlite3{,-wal,-shm}`. The concurrently running formal process was separately identified as `/Applications/PromptDock.app/Contents/MacOS/promptdock` with bundle identifier `com.promptdock.local`.

### Native fixture and data results

Before central-library configuration, the newly created isolated SQLite database contained six default categories, zero prompts, and zero `sh_*` rows. No demo prompt, Skill, Agent, or event was injected.

The native macOS directory picker selected the temporary library. The initial hand-triggered scan produced the following real UI/SQLite state:

```text
valid=2, invalid=6, conflict=2, missing=0, updating=0
```

The two initially valid Skills were a Unicode/multi-file text fixture and an inert URL/executable-script fixture. Invalid fixtures covered malformed YAML, empty required fields, a missing `SKILL.md`, unsupported/broken/escaping symlinks, and a multi-file package containing an unsupported cycle link. The two case-insensitive duplicate names were both retained with `SKILL_NAME_CONFLICT`.

The persisted operation records used count-only JSON summaries and generic Chinese safe details; no absolute path or file body was stored in `safe_summary` or `safe_detail`.

The following real native scan transitions were observed:

| Scenario | Native/UI result | SQLite result |
| --- | --- | --- |
| unchanged hand rescan | counts remained stable | revision count stayed 4; latest job reported `changedCount=0`, `unchangedCount=4` |
| modify `references/说明.txt` | Unicode Skill stayed valid and preview displayed all three lines as text | exactly two revisions retained with manifest hashes `937553fbe27bf4711f1b8973c48abed1af82a510a246e4ebbc0a2da597ce84f4` and `29c0cb87161f180809c199631dafac066b2ff722a36480fdbac4acc88cf6f6da`; current revision contained `SKILL.md` and `references/说明.txt` |
| remove the inert fixture directory | UI changed to `valid=1, invalid=6, conflict=2, missing=1` | `ENTRY_MISSING`; one last-good revision and its two file rows were retained |
| restart isolated app | prior path, counts, detail, revisions, and missing state restored directly | persisted state was read from the same isolated SQLite database |
| root mode changed temporarily to `000` | visible `PERMISSION_DENIED 没有权限读取中央库目录` and recovery guidance | failed scan job with `{"errorCode":"PERMISSION_DENIED"}`; revision count remained 6; permissions were restored to `0700` |
| 10,485,761-byte file | invalid count increased and scan completed | `上限Skill` stored `FILE_TOO_LARGE`, empty `current_revision_id`, zero revision/file rows |
| file content alternated during all stability attempts | UI showed `更新中 1`; detail showed `CONTENT_UPDATING Skill 内容持续变化，请稍后重试` | exactly one last-good revision and two file rows remained; no partial/new revision was committed |

After the supplemental failure-mode scans, the cleanly stopped application left the final logical SQLite state in the database plus its WAL:

```text
status: conflict=2, invalid=7, missing=1, updating=1, valid=1
totals: revisions=6, files=10, operation_jobs=8, operation_logs=16
prompts=0, prompt copy_count sum=0
```

The main SQLite file SHA-256 was `60e8da87ee143bc2fe2237fe862fef4dbd8394d7e26bbd203fd7d1b17795ae6b`; the retained WAL and SHM SHA-256 values were `a203782eb2e5a9f5e75092654b595f1a00935e3f5cf3b48851060986ae5687ee` and `322f21f75821d6f0e268681f678cd651f525d01a65c1e1b6af6f6a42688d0559`. Read-only SQLite queries including the WAL produced the counts above.

### Native UI, clipboard, offline, and regression evidence

- One shared left navigation rail was visible. `使用分析`, `Agent 与部署`, and `同步与冲突` remained visibly disabled as later-stage entries.
- Real search returned the indexed Unicode Skill. Its file tab showed `SKILL.md` and `references/说明.txt`; the reference preview was pure text. Version view showed both real revisions and manifests.
- Agent detail showed `尚未登记 / 能力待验证。A1 不扫描 Agent，也不执行部署。`; usage detail showed `未采集` and explicitly stated that unknown is not zero.
- The path-copy button changed to `已复制`. An immediate private comparison after a second click reported `clipboard_exact_match=True`, expected 48 bytes, actual 48 bytes. The first comparison was invalidated because the privilege-approval dialog replaced the system clipboard; no clipboard payload was printed. Native failure injection was not performed; the fresh frontend suite continued to pass its clipboard failure/recovery coverage.
- Prompt-library regression in the same isolated app showed total prompts 0, today's copies 0, favorites 0, pins 0/5, offline SQLite status, and exactly the six default categories. No prompt statistic changed after Skill path copy.
- `lsof -nP -a -p <isolated-pid> -i` returned no sockets during the initial run and after restart. The fixture's executable script was indexed with `executable=1` but never run: `/tmp/promptdock-a1-native.Of49La/SCRIPT_EXECUTED_FORBIDDEN` remained absent. The remote URL remained inert data, and an outside-root sentinel remained untouched.
- Runtime information showed `Option+Space · 已注册`. CUA key injection, AppleScript key events, and a CoreGraphics HID-level synthetic event all left Calculator foreground and did not expose Quick. This is recorded as `BLOCKED` pending a physical-key observation, not as a failed hotkey implementation.

### Exact-size layout evidence

An accessibility helper targeted the verified isolated PID/window, checked that `AXPosition` and `AXSize` were settable, set each logical size, and read back the exact values before capture. Retina screenshots therefore have 2× pixel dimensions.

- [macOS isolated 1280×760](evidence/skill-hub-a1/macos-isolated-1280x760.png): AX readback 1280×760; PNG 2560×1520; SHA-256 `ab7a79dc920f2c53a65e6e479e0f94f0f6468a4c864f4d75ad67f15cd873392d`.
- [macOS isolated 1440×820](evidence/skill-hub-a1/macos-isolated-1440x820.png): AX readback 1440×820; PNG 2880×1640; SHA-256 `859afa928f2ff961d82ae932095a37b2b45fef3042ac015a31d50ce7e9193fb8`.

Both captures were visually inspected: the full window was visible, there was one shared rail, the central-library path and real indexed detail rendered without horizontal overflow, and no formal user data appeared.

### Formal database integrity check

Formal database path: `/Users/qianduoduo/Library/Application Support/com.promptdock.local/promptdock.sqlite3`.

```text
before: size=122880, mtime=2026-10-19T16:13:45+0800,
        sha256=95ac7e17614848647eba63fc06a55436c34004cc9494c5fb31569209b930b9ce
after:  size=122880, mtime=2026-10-19T16:33:45+0800,
        sha256=66f85a6de1e76e7e53b0c6b083e7f861155df21988c4bb0bb5a09afeead1fe50
```

The formal app process had been running from `/Applications/PromptDock.app` since 09:13:43, before this follow-up began. At final inspection it did not hold the database open, while the isolated candidate's open-file list had contained only the isolated database. This supports process separation but does not satisfy the stronger byte-for-byte before/after requirement. The evidence item is therefore `BLOCKED`; the report does not claim that the candidate modified the formal database, nor that it remained unchanged.

### Follow-up acceptance matrix

| Item | Result | Evidence |
| --- | --- | --- |
| isolated build identifier/data directory and native directory picker | PASS | unique bundle ID, absent-before isolated data directory, native NSOpenPanel selection, canonical persisted path |
| real scan/index, malformed/conflict/symlink states | PASS | native counts plus persisted Skill/revision/file rows |
| unchanged rescan, changed file, retained revision history | PASS | native hand scans and read-only SQL checks |
| missing state and restart persistence | PASS | native remove/rescan/relaunch and retained last-good revision |
| permission denied without losing last-good data | PASS | visible native error/recovery message, failed audited job, unchanged revision total |
| file limit without partial revision | PASS | native scan plus `FILE_TOO_LARGE`, no current revision, zero revision/file rows |
| concurrent mutation without partial revision | PASS | visible `更新中 1`, `CONTENT_UPDATING`, one retained last-good revision |
| scripts, URLs, path escape, and network inertness | PASS | marker absent, sentinel untouched, no process network socket, stable symlink errors |
| real detail/files/versions/search and unknown Agent/usage semantics | PASS | directly observed in packaged UI against fixture-backed rows |
| actual system clipboard success and prompt-stat isolation | PASS | exact private clipboard comparison; prompt/copy totals stayed zero |
| native clipboard failure/recovery injection | NOT_TESTED | frontend component coverage passed; no safe native clipboard failure injector was available |
| exact native 1280×760 and 1440×820 layouts | PASS | AX readback and committed screenshots with hashes |
| prompt-library/category regression | PASS | zero-state prompt UI, six default categories, offline indicator |
| Option+Space from a foreground third-party app | BLOCKED | registration visible; synthetic events did not trigger; physical key observation required |
| formal user database unchanged | BLOCKED | isolated handles were correct, but formal database hash and mtime changed during the window |
| Windows 10/11 x64 runtime | NOT_TESTED | `UNVERIFIED_WINDOWS_RUNTIME` |

### Fresh verification commands

All commands below were rerun on `fix/skill-hub-a1-native-acceptance` after native evidence collection; no historical result was substituted.

| Command | Result |
| --- | --- |
| `pnpm format:check` | PASS; all matched files used Prettier style |
| `pnpm typecheck` | PASS; exit 0 |
| `pnpm test:run` | PASS; 22 files, 281 tests, 0 failed |
| `pnpm build` | PASS; typecheck plus Vite production build, 2,437 modules |
| `cargo fmt --manifest-path src-tauri/Cargo.toml -- --check` | PASS; exit 0 |
| `cargo test --manifest-path src-tauri/Cargo.toml --locked` | PASS; 109 tests, 0 failed |
| `cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets --all-features -- -D warnings` | PASS; exit 0 with warnings denied |
| `cargo build --manifest-path src-tauri/Cargo.toml --locked --offline` | PASS; exit 0 |
| `pnpm tauri build --debug --bundles app --config /tmp/promptdock-a1-native.Of49La/tauri.acceptance.conf.json` | PASS; isolated macOS application bundle generated, approximately 41 MiB |
| `codesign --verify --deep --strict <isolated app>` | FAIL, known P2; debug bundle reports `code has no resources but signature indicates they must be present` |
| `git diff --check` | PASS for follow-up changes |

The Rust run explicitly passed the real-filesystem tests for fresh/migrated databases, stable and changed rescans, missing retention, permissions, distinct size/file-count limits, preview limits, repeated mutation, symlink escape/broken/loop/in-root cases, post-index symlink swaps, executable scripts and remote URLs as inert data, prompt/Skill isolation, safe audited operations, and root/file/intermediate replacement races.

### Remaining defects and minimum independent rerun

- P0: none found.
- P1 product defect: none found.
- P1 evidence blockers: physical `Option+Space` observation is missing; formal database before/after bytes were not stable because the already-running formal app was not quiescent.
- P2: strict verification of the debug macOS bundle's signature fails; native clipboard failure injection was not performed; Windows runtime is unverified.

Minimum independent rerun:

1. have the user or independent verifier fully quit the formal `com.promptdock.local` app, then record the formal database file plus any WAL/SHM hashes and mtimes;
2. launch only the isolated `com.promptdock.a1acceptance.of49la` bundle and verify its path/data directory;
3. with Calculator or a browser foreground, physically press `Option+Space` and verify that the isolated Quick window appears and receives focus;
4. quit the isolated app, re-hash the formal database/WAL/SHM set, and require exact equality;
5. preserve Windows as `UNVERIFIED_WINDOWS_RUNTIME` unless a Windows 10/11 x64 runner is separately authorized and available.

Until those steps close the two blockers, the recommendation is **BLOCKED** and A2 remains unauthorized.
