# 1.1.4 已安装应用启动修复

【阶段】2026-11-19，用户报告安装 1.1.3 后打不开，并授权直接操作修复。

【Git 分支 / 最新提交 / 工作区状态】`fix/startup-migration-history`，基于 `7bfba19`。用户原有三个未跟踪文档保留。

【根因】已安装 `/Applications/PromptDock.app` 的版本为 1.1.3，严格签名正常；原生直接执行退出码 134，setup hook 报数据库迁移失败。数据库备份的完整性检查为 ok，迁移 1–17 校验和均匹配，但用户数据库还保存了迁移 19。该迁移来自历史提交 `f1d1386`，当前打包分支遗漏，SQLx 因 `VersionMissing(19)` 拒绝启动。未使用删除库、清空内容、重写迁移记录或忽略未知迁移的方式绕过。

【修复】恢复历史 `0019_legacy_in_place_upgrade_history.sql` 原始字节，SHA-384 为 `a48e348f4a90422ad1f12336e4f4528dcbeac4d2d3268a81832c156240e7cc99b4bd37804d45966f93892be775bb91ab`，与实际已应用迁移一致。版本统一更新为 1.1.4；已执行第 19 号迁移的库会正常跳过，不改写既有历史。新库与旧版升级的结构测试同步包含该历史迁移。

【实际变更文件】迁移 0019；`package.json`、`src-tauri/Cargo.toml`、`src-tauri/Cargo.lock`、`src-tauri/tauri.conf.json` 版本；`repository_tests.rs` 新增回归，`skill_hub_tests.rs`、`skill_hub_import_recovery_tests.rs`、`skill_hub_snapshot_tests.rs`、`skill_hub_codex_registry_tests.rs` 更新迁移列表断言；本记录。

【执行命令和结果】
- `RUST_BACKTRACE=1 /Applications/PromptDock.app/Contents/MacOS/promptdock`（1.1.3）：exit 134，实际重现 setup hook 数据库迁移失败。
- `cargo test --manifest-path src-tauri/Cargo.toml --locked --offline reopens_in_place_upgraded_v19_database -- --nocapture`：修复前 exit 101，`Migration(VersionMissing(19))`。
- `cargo test --manifest-path src-tauri/Cargo.toml --locked --offline --lib`：修复并同步迁移历史断言后 exit 0，307 passed、0 failed、5 ignored；跳过项为已有的特殊环境测试。
- `cargo fmt --manifest-path src-tauri/Cargo.toml --check` 与 `git diff --check`：exit 0。

【数据库与旧应用备份】
`/var/folders/zm/t2_3l0bs7yjgbng07cfk8gyr0000gn/T/promptdock-startup-safety-3dcaj0qf/`

备份包含数据库、WAL、文件 SHA-256 清单、原安装应用，以及受保护表的行数和内容摘要。用户正文未写入仓库。原库初始 16 条提示词、16 条 Skill 索引。

【实际数据路径】`/Users/qianduoduo/Library/Application Support/com.promptdock.local/promptdock.sqlite3`，保持原路径和 bundle ID。

【验收用例】回归覆盖已应用 v19 的历史库连续两次重开、提示词多行正文/复制次数/收藏/便签顺序不变、历史迁移校验和不变、旧便签存档不变及 integrity_check=ok。

【打包与安装】
- `CARGO_NET_OFFLINE=true pnpm tauri build --bundles app -- --locked --offline`：exit 0，Rust release 2m 27s，前端类型检查及生产构建通过。
- 应用重签 ad-hoc 后 `codesign --verify --deep --strict --verbose=2` 通过；DMG create、verify、只读挂载、挂载应用严格签名、二进制一致性比较与卸载均通过。
- 安装包：`src-tauri/target/release/bundle/dmg/PromptDock_1.1.4_aarch64.dmg`；5,038,271 bytes。
- SHA-256：`6d25232376f03be6e55da84a765057bf9170574ca392b8a34853b2b22307abb4`；同目录提供 `.dmg.sha256`。
- 已验证暂存应用后，原子替换 `/Applications/PromptDock.app` 为 1.1.4；旧安装应用移入备份目录，不修改数据目录。

【原生 macOS 测试】已通过已安装 1.1.4 的真实启动。使用 CUA 打开 `/Applications/PromptDock.app`，AX 状态显示 `tauri://localhost` 主窗口、新单栏列表及真实 16 条提示词、6 个收藏、5/5 置顶。应用保持打开，进程实际存活。

【数据保留核验】应用打开后用只读 SQLite 事务比较修复前后 10 张受保护表：prompts、categories、daily_copy_stats、sh_libraries、sh_skills、sh_skill_revisions、sh_skill_files、legacy_upgrade_migration_history、legacy_upgrade_pin_order、_sqlx_migrations。全部行数和规范化内容 SHA-256 完全一致；仍为 16 条提示词、16 条 Skill 索引；integrity_check=ok，foreign_key_check 零错误。未手工更新任何迁移记录。

【原生 Windows 测试】`UNVERIFIED_WINDOWS_RUNTIME`。本次只修复本机 macOS 启动；其他原生交互场景不由本次启动检查覆盖。

【遗留缺陷】本次启动故障已复现、修复并在已安装应用验证。原有 ad-hoc 签名及未公证限制仍保留；5 项特殊环境测试未运行。

【是否达到进入下一阶段的门槛】本次启动修复与本机安装交付通过；不构成后续 Skill Hub 功能授权或公开发布。未推送、未合并。
