# PromptDock Skill Hub Phase 0 + A1 Independent Acceptance Report

## Current decision — 2026-10-24

This section is the single current decision. The 2026-10-19 results are historical context only and are explicitly superseded for macOS by this closure run.

| Decision scope | Current result | Meaning |
| --- | --- | --- |
| Task `SH-A1-MAC-NATIVE-CLOSURE-20261024` | **PASS** | All three assigned macOS-native blockers were closed with independent evidence: formal database integrity, a human physical `Option+Space` observation, and real packaged Tauri clipboard-failure recovery. |
| Phase 0 + A1 on macOS | **PASS** | The complete A1 contract is verified by fresh build/test results, real SQLite checks, prior exact-size/native evidence, and the blocker-closure evidence in this report. |
| Cross-platform Phase 0 + A1 gate | **BLOCKED** | `UNVERIFIED_WINDOWS_RUNTIME`: no Windows 10/11 x64 runner was available. Windows filesystem/reparse-point behavior, native clipboard, layout, and `Ctrl+Alt+Space` remain unverified. |
| Authorization after this report | **STOP AT A1** | A2 and all later phases remain unauthorized. This report neither implements nor authorizes A2. |

The macOS closure found no P0 or P1 product defect. Cross-platform promotion remains blocked solely by missing Windows-native evidence, not by a known macOS failure.

Evidence tags achieved for the macOS candidate:

- `L1_STATIC_REVIEWED`
- `L2_BUILD_VERIFIED`
- `L3_CONTRACT_VERIFIED`
- `L4_RUNTIME_VERIFIED`
- `L4_DB_VERIFIED`
- `L4_BROWSER_VERIFIED`

Required acceptance: full macOS-native closure plus preservation of the Windows boundary. Achieved acceptance: all required macOS tags and all three closure ACs. Missing acceptance: Windows-native runtime only.

## Verification identity and scope

| Field | Value |
| --- | --- |
| Task ID | `SH-A1-MAC-NATIVE-CLOSURE-20261024` |
| Verification role | Independent Codex verifier using the `ai-task-governor` Full Evidence Matrix and counterexample-first rules |
| Test date/time zone | 2026-10-24, Asia/Shanghai |
| Environment | macOS 26.4.1 (25E253), Apple Silicon arm64 |
| Toolchain | Node 25.6.0, pnpm 10.34.5, Rust/Cargo 1.92.0, Tauri CLI 2.12.2, PromptDock 1.1.2 |
| Closure branch | `fix/skill-hub-a1-native-acceptance-closure` |
| Exact branch base | `473f078287541ed72b56d0f2beaa06c1a9255e04` (`docs: record isolated macOS A1 acceptance`) |
| Product source candidate | `1c9b3a2a2561431c9842c6db72790f2328531549` (`feat: add offline Skill Hub A1 interface`) |
| Excluded later commits | `30e8003` and `85668ee` are not ancestors of this closure branch and were not part of the candidate |
| Classification | Testing / Independent Acceptance / Documentation repair; MEDIUM; Full Evidence Matrix |
| Gates applied | G0 baseline, G1 scope, G2 contract, G3 architecture/safety, G4 tests/build, G5 regression/runtime/DB, G6 evidence/persistence |
| Repository changes allowed | This report and acceptance evidence only |
| Repository changes made | This report plus two PNG evidence files; no product source, migration, dependency, lockfile, or formal configuration change |

The run began from a clean `473f078` worktree. The formal `/Applications/PromptDock.app` was fully closed before the integrity baseline, and only the uniquely identified isolated candidate was launched during the acceptance window.

## Candidate traceability

### Normal isolated candidate

- Temporary root: `/tmp/promptdock-a1-native-closure.PAaHk7`.
- Temporary Tauri config: `/tmp/promptdock-a1-native-closure.PAaHk7/tauri.acceptance.conf.json`.
- Config SHA-256: `10c54f2130a28e459833ed7a9cabdd817f3f1569365cd34c07650e87e9bca287`.
- Application name: `PromptDock A1 Closure PAAHk7`.
- Unique bundle identifier: `com.promptdock.a1closure.paahk7`.
- Isolated application-data directory: `/Users/qianduoduo/Library/Application Support/com.promptdock.a1closure.paahk7`.
- Isolated SQLite database: `/Users/qianduoduo/Library/Application Support/com.promptdock.a1closure.paahk7/promptdock.sqlite3`; its parent data directory was absent before first launch.
- Packaged executable SHA-256: `5036b6e3b25898018bd9d42d2adffa025f7806dcccd012e94a11ab09b31ada48`.
- `Info.plist` SHA-256: `054037b52831685417a24458a652fd61cc92595b9f1ae78d9243413a2a5c5f89`.
- Bundle file-manifest composite SHA-256: `97b0b1b95a12d20c63f8f6505c162f9f0f4eadfeb64d07c1dd9b7af337cb20f4`.

### Native clipboard-failure candidate

The same source commit, name, bundle identifier, isolated data directory, and fixture were rebuilt with a temporary-only capability override that removed `clipboard-manager:allow-write-text` from the main window while retaining only the normal core/dialog permissions required to run the acceptance UI. This exercised the real packaged button → frontend catch path → Tauri IPC permission rejection; it did not patch application source, edit the DOM, replace the clipboard API, or use a component/unit-test mock.

- Fault config SHA-256: `efdb7abae8891ec24bfe9763da2ef0df7b542a0de2d3177f41682d7590ef7a42`.
- Packaged executable SHA-256: `ae688efd226b568acba9779f4cf78539680a43133f5706a9f06a6478c59296f1`.
- `Info.plist` SHA-256: `054037b52831685417a24458a652fd61cc92595b9f1ae78d9243413a2a5c5f89`.
- Bundle file-manifest composite SHA-256: `c285cf16b1c677d9036371c31e4ef41eb07e4d127aeb6a931b7f4692d9382feb`.
- Binary string inspection confirmed the embedded capability name `acceptance-main-no-clipboard` and its restricted permission set.

All temporary configs, fixtures, bundles, logs, and isolated SQLite files remained outside the repository and are not committed.

## Full evidence matrix

| AC | Preconditions and counterexample | Action | Expected | Independently observed result | Evidence | Result |
| --- | --- | --- | --- | --- | --- | --- |
| `TOP-AC-01` formal database remains exactly unchanged | Formal bundle ID resolved as `com.promptdock.local`; no formal/isolated process, LaunchServices entry, helper, or database handle; two checks 10 seconds apart; baseline includes DB, WAL, and SHM existence, size, mtime, and SHA-256 | Launch only `com.promptdock.a1closure.paahk7`; scan/copy/failure-check its isolated data; quit it; repeat quiescence and exact three-file comparison | The complete formal DB/WAL/SHM set is byte-for-byte and metadata-for-metadata identical | Every existence flag, size, mtime, and SHA-256 matched exactly; no candidate handle ever referenced the formal data directory | Exact table below; process/LaunchServices/`lsof` checks before, during, and after | **PASS** |
| `TOP-AC-02` physical macOS global shortcut | Calculator was independently confirmed foreground (`PID 26461`, window `计算器`) before the user action; the isolated candidate title/ID/PID were known; synthetic events were excluded as acceptable evidence | Human user physically pressed `Option+Space`; verifier then inspected the resulting native state | The isolated Quick window appears and receives focus from a third-party foreground app | The unique `PromptDock 快速搜索` window was observed at `tauri://localhost/index.html?window=quick`; the user-provided post-state capture shows `PromptDock A1 Closure PAAHk7` as the active menu-bar app, the Quick window front/center, and an insertion caret/focus ring in its search input | [Physical Option+Space post-state](evidence/skill-hub-a1/macos-closure-user-physical-option-space.png), SHA-256 `2b8c7f7e0570604449e29069a6aca2293037681873352f41c63ec9cdeff18ecd` | **PASS** |
| `TOP-AC-03` native clipboard failure recovery | Packaged fault candidate uses real Tauri IPC but denies only main-window clipboard write; real isolated Skill row/path already exists; no DOM/API mock | Click the real `复制路径` button, inspect visible recovery, select the displayed full path, and query SQLite afterward | Clear failure message; complete path remains manually selectable; Prompt usage does not change | UI displayed `系统剪贴板写入失败。完整路径仍保留在上方，可选中后手工复制。`; `/private/tmp/promptdock-a1-native-closure.PAaHk7/library` was selected in full; prompts and copy-count sum stayed zero | [Native clipboard failure](evidence/skill-hub-a1/macos-closure-native-clipboard-failure.png), SHA-256 `a6269b27572f6c6ee4b93bd857b9cc0573e7e244ea3a4092b66a426471aa86e8` | **PASS** |
| `TOP-AC-04` report consistency and scope | Historical report contained an earlier top-level BLOCKED decision followed by a later BLOCKED follow-up | Rewrite the report as one current decision; preserve history only as superseded context; modify no product code | A reader can identify the current macOS and cross-platform decisions without reconciling contradictory sections | Current decision is explicitly split into task/macOS PASS and cross-platform BLOCKED; A2 remains unauthorized; only report/evidence are changed | This report plus final staged diff/status checks | **PASS** |
| `CROSS-PLATFORM-01` Windows-native acceptance | No authorized Windows 10/11 x64 runner was available | Do not extrapolate macOS/Unix results to Windows | Windows-specific evidence remains visibly missing and blocks cross-platform promotion | `UNVERIFIED_WINDOWS_RUNTIME` retained for reparse-point/permission behavior, clipboard, layouts, and `Ctrl+Alt+Space` | Current decision and A1 matrix | **BLOCKED** |

## Formal database integrity evidence

Formal database directory: `/Users/qianduoduo/Library/Application Support/com.promptdock.local`.

Baseline was captured at 2026-10-24 09:37:02 +0800 after the formal application and any candidate were absent in two independent checks ten seconds apart. Final state was captured at 10:19:10 +0800 after the isolated candidate was quit and the same quiescence/handle checks passed.

| File | Exists before/after | Size before/after | mtime before/after | SHA-256 before/after | Result |
| --- | --- | --- | --- | --- | --- |
| `promptdock.sqlite3` | `1 / 1` | `217088 / 217088` | `2026-10-24T09:25:56+0800 / same` | `94328db618686f4f864d8f6619cdc58cd272f2b6b32166afa055d2ad102e287c / same` | PASS |
| `promptdock.sqlite3-wal` | `1 / 1` | `24752 / 24752` | `2026-10-24T09:35:41+0800 / same` | `df089fd6fe2084ac50f48735cd4333cfc53b61dad562a65465f2074a99ae145a / same` | PASS |
| `promptdock.sqlite3-shm` | `1 / 1` | `32768 / 32768` | `2026-10-24T09:28:55+0800 / same` | `7b0940fc0c7b6263dd0a5116e1e8ed9a4c69825edabaa2fc368c964e8d3eda35 / same` | PASS |

During candidate execution, `lsof` showed only `com.promptdock.a1closure.paahk7/promptdock.sqlite3{,-wal,-shm}` for the isolated process. The formal data directory had no open handle. This run therefore closes the old ambiguity caused by a concurrently running formal app.

## Physical shortcut evidence and limits

1. Calculator was placed in the foreground and independently read back as `Calculator`, PID 26461, window `计算器`, frame `270,396,230,408`.
2. The human user—not CUA, AppleScript, CoreGraphics, or another injector—pressed the physical `Option+Space` keys.
3. The verifier observed the uniquely titled native window `PromptDock 快速搜索` associated with `PromptDock A1 Closure PAAHk7` and the Quick URL `tauri://localhost/index.html?window=quick`.
4. The committed user-provided screenshot shows the candidate as the active macOS application and the Quick search field focused.

Two timed foreground monitors did not overlap the user's later keystroke and timed out. They are not counted as successful evidence. A later press while Quick was already visible produced no obvious visual transition; that observation does not negate the independently inspected open/focused post-state. No synthetic key result is used to claim physical-key success.

## Native clipboard-failure evidence and hygiene

The fault was induced only through a temporary Tauri capability configuration outside the repository. Clicking the real packaged UI button caused the actual plugin invocation to be rejected by Tauri, allowing the existing production frontend catch/recovery behavior to run. The full path stayed rendered as ordinary selectable text, and an independent selection action covered the exact entire value.

Read-only SQLite checks after both normal copy success and native copy failure returned:

```text
prompts=0
sum(prompt.copy_count)=0
sh_libraries=1
sh_skills=1
sh_skill_revisions=1
sh_skill_files=2
```

A later Web Inspector command intended only to obtain additional diagnostic text landed in the inspector document as plain text instead of executing. That attempt is invalid evidence, was discarded immediately, and is not used anywhere in the decision. The candidate was quit and cleanly relaunched; the real-button failure message, full-path selection, and unchanged SQLite counts were then reproduced. The committed failure screenshot predates the discarded attempt.

## A1 acceptance matrix

| Item | macOS result | Current evidence basis | Windows boundary |
| --- | --- | --- | --- |
| `SH-A1-01` sequential 0001→0004 upgrade, preservation, no demo rows | PASS | Fresh Rust migration/fresh-database/reopen/failure-preservation tests against real temporary SQLite files | Runtime not independently run on Windows |
| `SH-A1-02` Unicode/multi-file local scan persists | PASS | Real isolated fixture `原生验收测试技能` with `SKILL.md` and `references/说明.txt`; real Tauri IPC/Rust validation/SQLite path; one Skill, one revision, two files persisted | Runtime not independently run on Windows |
| `SH-A1-03` unchanged rescan is idempotent | PASS | Fresh integration suite plus prior native unchanged-rescan evidence; no duplicate revision | Runtime not independently run on Windows |
| `SH-A1-04` changed file creates a revision and retains history | PASS | Fresh real-filesystem integration test plus prior native revision/history evidence | Runtime not independently run on Windows |
| `SH-A1-05` invalid/conflict reasons are explicit and legal entries survive | PASS | Fresh Rust/UI suites plus prior packaged native malformed/conflict observation | Runtime not independently run on Windows |
| `SH-A1-06` removed Skill/root becomes missing while history remains | PASS | Fresh service tests plus prior packaged native remove/rescan/restart observation | Runtime not independently run on Windows |
| `SH-A1-07` permission and limit errors are stable; no partial revision | PASS on macOS | Fresh limit/POSIX permission tests plus prior packaged native permission and oversize-file evidence | `UNVERIFIED_WINDOWS_RUNTIME` permission semantics |
| `SH-A1-08` escape, broken/loop symlink, and invalid preview paths are rejected | PASS on macOS/Unix | Fresh symlink/race/path tests; no outside-root read in native evidence | `UNVERIFIED_WINDOWS_RUNTIME` reparse-point semantics |
| `SH-A1-09` continuously changing content reports `CONTENT_UPDATING` | PASS | Fresh deterministic repeated-mutation test plus prior native updating/last-good preservation evidence | Runtime not independently run on Windows |
| `SH-A1-10` scripts and remote URLs remain inert | PASS | Fresh tests/static review plus prior native marker/socket/sentinel checks | Runtime not independently run on Windows |
| `SH-A1-11` real list/search/filter/five-tab details; unknown is not zero | PASS | Fresh frontend contract tests and prior packaged native fixture-backed UI observation; no A2 action exposed | Layout/runtime not independently run on Windows |
| `SH-A1-12` exact path copy succeeds and native failure is recoverable | PASS | Normal packaged copy changed to `已复制`; prompt counters stayed zero; temporary-capability packaged failure showed selectable full path and exact recovery text | Native clipboard not independently run on Windows |
| `SH-A1-13` one rail and usable 1280×760 / 1440×820 layouts | PASS on macOS | Exact AX size readback and committed Retina screenshots; fresh build/component tests | Exact native layouts not independently run on Windows |
| `SH-A1-14` migration/scan failure never replaces old DB with empty DB | PASS | Fresh migration/service failure tests; formal DB/WAL/SHM exact closure comparison; prior last-good native recovery evidence | Runtime not independently run on Windows |

## Exact-size native layout evidence

The prior native run used accessibility size setters and read back the exact logical window size before each Retina capture. Those artifacts remain valid for the same source candidate and are retained in this report:

- [macOS isolated 1280×760](evidence/skill-hub-a1/macos-isolated-1280x760.png): AX 1280×760; PNG 2560×1520; SHA-256 `ab7a79dc920f2c53a65e6e479e0f94f0f6468a4c864f4d75ad67f15cd873392d`.
- [macOS isolated 1440×820](evidence/skill-hub-a1/macos-isolated-1440x820.png): AX 1440×820; PNG 2880×1640; SHA-256 `859afa928f2ff961d82ae932095a37b2b45fef3042ac015a31d50ce7e9193fb8`.

Both were visually inspected for the full window, one shared rail, fixture-backed list/detail/tabs, and absence of horizontal clipping. The 2026-10-24 closure did not alter product UI code.

## Fresh verification commands

Every required command below was rerun on the exact closure branch and source candidate; no historical green result was substituted.

| Command | Result |
| --- | --- |
| `pnpm format:check` | PASS; exit 0; all matched files use Prettier formatting |
| `pnpm typecheck` | PASS; `vue-tsc --noEmit`, exit 0 |
| `pnpm test:run` | PASS; 22 files, 281 tests, 0 failed |
| `pnpm build` | PASS; Vite production build completed, 2,437 modules transformed |
| `cargo fmt --manifest-path src-tauri/Cargo.toml -- --check` | PASS; exit 0 |
| `cargo test --manifest-path src-tauri/Cargo.toml --locked` | PASS; 109 tests, 0 failed; binary/doc-test targets passed |
| `cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets --all-features -- -D warnings` | PASS; exit 0 with warnings denied |
| `cargo build --manifest-path src-tauri/Cargo.toml --locked --offline` | PASS; exit 0 |
| `pnpm tauri build --debug --bundles app --config /tmp/promptdock-a1-native-closure.PAaHk7/tauri.acceptance.conf.json` | PASS; isolated `.app` generated, approximately 40.88 MiB |
| same Tauri build with temporary no-clipboard main capability | PASS; same source/ID rebuilt for real native failure-path acceptance |

The Rust run covered real-filesystem database migration/reopen, stable and changed rescans, missing retention, permissions and all configured limits, repeated mutation, path/symlink/race defenses, inert scripts/URLs, prompt/Skill isolation, and failure-preserving transactions. Final documentation checks and `git diff --check` are recorded in the repository commit containing this report.

## Gate results

| Gate | Result | Evidence |
| --- | --- | --- |
| G0 Baseline | PASS | Exact branch/commit recorded; clean start; formal app quiescence and three-file baseline captured |
| G1 Scope | PASS | Only report/evidence changed; no A2, network, source, migration, lockfile, or user-data mutation |
| G2 Contract | PASS on macOS | SH-A1-01–14 matrix complete; all three closure ACs pass |
| G3 Architecture and safety | PASS | Unique bundle/data ID; shared production architecture unchanged; real SQLite/IPC; no formal DB handle; no DOM/API mock counted |
| G4 Tests and build | PASS | All required frontend/Rust format, type, test, lint, offline build, and Tauri package commands pass |
| G5 Regression/runtime/DB | PASS on macOS | Native UI/clipboard/shortcut plus exact formal DB/WAL/SHM comparison; prompt counters remain unchanged |
| G6 Evidence/persistence | PASS for this task | Full matrix, hashes, counterexamples, evidence images, and single decision are persisted |
| Cross-platform release gate | BLOCKED | Windows-native acceptance is missing |

## Counterexamples explicitly checked

- Formal app/helper still running or auto-restarting: rejected by two quiescence checks and final checks.
- Candidate accidentally using `com.promptdock.local` or the formal DB: rejected by bundle-ID, process-path, app-data, LaunchServices, and `lsof` evidence.
- WAL/SHM silently ignored: rejected; all three formal files were compared for existence, size, mtime, and SHA-256.
- A synthetic keyboard event presented as physical evidence: rejected; only the user's physical action plus independently inspected post-state is accepted.
- Component/unit failure mock or a manually edited DOM presented as native clipboard failure: rejected; the accepted path is the real packaged button and Tauri permission denial.
- Failure injection corrupting or changing Prompt statistics: rejected by read-only SQLite counts after failure.
- Later product commits accidentally included: rejected by exact ancestry/base selection from `473f078`; `30e8003` and `85668ee` are excluded.
- macOS/Unix behavior extrapolated to Windows: rejected; the Windows boundary remains explicit and blocking.

## Data and safety boundaries

- The production facts remain in `app_data_dir/promptdock.sqlite3`; Skill bodies/files remain in the explicitly selected local central library.
- The closure fixture path was `/private/tmp/promptdock-a1-native-closure.PAaHk7/library` and contained one real Unicode multi-file Skill.
- No user database was opened by the isolated candidate. The formal DB/WAL/SHM bytes and metadata were unchanged.
- No network API, telemetry, updater, cloud database, model call, automatic paste, Agent scan, Link/Sync, import, deployment, or A2–E path was added or exercised.
- The isolated candidate was stopped at the end; final checks found no formal or isolated process, LaunchServices entry, or DB handle.
- The screenshots contain only acceptance evidence intentionally captured/provided for this task. Clipboard contents were compared without printing payloads.

## Defects, residual risk, and next gate

- P0: none found.
- P1 product defect on macOS: none found.
- P1 cross-platform evidence blocker: Windows 10/11 x64 native acceptance is absent, so the overall Phase 0+A1 gate remains **BLOCKED**.
- P2 evidence-harness limitation: in the 2026-10-24 automation session, the native directory picker opened and navigated to the fixture but its `Open` control remained disabled under automation. This is not classified as a product failure; the prior independent run already contains successful native picker evidence for the same source candidate, and the closure setup used real Tauri IPC/Rust validation/SQLite rather than a UI-state edit.
- P2 packaging note: the debug bundle is an acceptance artifact, not a signed/notarized distributable. The historical strict `codesign` failure remains non-blocking and is not upgraded to fresh evidence here.

Minimum next authorized task: run a separate Windows 10/11 x64 acceptance against the same frozen Phase 0+A1 candidate, covering native directory/reparse semantics, actual clipboard success/failure recovery, 1280×760 and 1440×820 layouts, database preservation, and physical `Ctrl+Alt+Space`. Until that independent task passes, preserve `UNVERIFIED_WINDOWS_RUNTIME`, keep the cross-platform gate **BLOCKED**, and do not begin A2.

## Superseded historical status

The 2026-10-19 report at commit `473f078` first recorded a broad Phase 0+A1 **BLOCKED** decision and then an isolated macOS follow-up that remained **BLOCKED** because:

1. no human physical `Option+Space` observation had been captured;
2. the formal app was still running, so its database changed during the window and exact before/after integrity could not be proven; and
3. native clipboard failure recovery had not been exercised through packaged Tauri IPC.

Those three macOS blockers are closed by the 2026-10-24 evidence above. The old BLOCKED conclusion is therefore superseded for macOS only. Its Windows boundary remains current, which is why the cross-platform Phase 0+A1 decision is still **BLOCKED**.
