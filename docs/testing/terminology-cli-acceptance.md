# PromptDock 术语 CLI 验收

功能提交 `725b4db` 基于已完成设计术语词库的 `7d95e46`。对用户提供的接口见[术语 CLI 用法](../product/TERMINOLOGY_CLI.md)。

## 自动测试

| 命令 | 退出码 | 结果 |
| --- | --- | --- |
| `pnpm format:check` | 0 | Prettier 通过 |
| `pnpm test:run` | 0 | 24 个文件，323 项通过 |
| `cargo fmt --manifest-path src-tauri/Cargo.toml --check` | 0 | Rust 格式通过 |
| `cargo test --manifest-path src-tauri/Cargo.toml --offline --locked` | 0 | 312 个单元测试及 3 个真实 CLI 进程集成用例通过，5 个磁盘映像用例按项目配置忽略 |
| `cd docs/product && shasum -a 256 -c MANIFEST.sha256` | 0 | 产品资料校验通过 |
| `APPLE_SIGNING_IDENTITY=- pnpm tauri build --bundles app -- --locked --offline` | 0 | Apple Silicon 正式应用包生成，包含 2.0.2 的桌面程序和 CLI |

CLI 进程集成测试覆盖英文及口语查询、同批和已有词同名跳过、并发同名只写一次、按 ID 更新部分字段、覆盖内置词、未知 ID、未知字段、改名冲突、不创建缺失的库和 SQLite 写入中途失败的整批回滚。Vue 回归测试覆盖窗口获焦时读取另一进程的新增和例句变更，以及保留用户尚未保存的临时例句。

## macOS 隔离原生验收

测试构建使用独立应用标识 `com.promptdock.qa.clifcf8`，数据目录固定在 `/private/tmp/promptdock-cli-qa-fcf8/data`。测试进程使用实际打包的 `Contents/MacOS/promptdock-cli`，通过 `--db` 明确选中该库。

1. 在原生窗口打开「术语库 → 设计」，看到 60 个术语。
2. CLI 在另一进程中搜索 `Optical Alignment`，命中内置的「光学对齐」。批量输入「焦点陷阱」两次和已有的「光学对齐」一次，返回新增 1、跳过 2。按口语「Tab 跑到弹窗外」搜索，返回刚新增的同一 ID。
3. 原生术语页一直打开，列表由 60 变为 61，设计分类中出现「焦点陷阱」。打开详情，看到初始例句。
4. CLI 对返回的 ID 只更新 `line`，并逐字段对比返回结果。离开再进入同一个原生术语页，能看到更新后的例句「按 Tab 和 Shift+Tab 时，焦点在模态框内循环。关闭后回到触发按钮。」
5. 另以 CLI 默认路径只读查找已安装应用中的「光学对齐」，结果匹配。所有测试新增和更新均写入上述临时库。
6. 在包含窗口获焦刷新处理的最终测试构建里保持「焦点陷阱」详情打开，用正式包里的 CLI 对该 ID 再修改一次 `line`。无需切换分类或重新打开页面，原生详情显示「使用 Tab 和 Shift+Tab 验证焦点循环。关闭模态框后，焦点应回到打开它的按钮。」。词库仍为 61 条。

## 安装包

本地包位于 `src-tauri/target/release/bundle/macos/PromptDock_2.0.2_aarch64.dmg`。磁盘映像校验通过。只读挂载时，应用及 CLI 签名通过严格核验，包内 CLI 返回 `promptdock-cli 2.0.2`，两个包内可执行文件和产物逐字节相同。安装包采用本地 ad hoc 签名。

SHA-256 为 `5b123a947b154cb9eb359f17d5472d346c0e362974c41cad5db47a840631fb8e`。

Windows 原生验证为 `UNVERIFIED_WINDOWS_RUNTIME`。
