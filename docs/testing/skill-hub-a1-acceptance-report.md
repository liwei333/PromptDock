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

