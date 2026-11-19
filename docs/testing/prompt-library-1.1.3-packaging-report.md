# PromptDock 1.1.3 macOS 打包记录

> 后续启动验收发现：本包漏带已应用的迁移 19，导致该历史库无法启动。已由 1.1.4 修复并完成本机安装及真实启动，见 `startup-migration-1.1.4-repair-report.md`。本记录仅保留当时打包检查的历史结果。

【阶段】2026-11-19，用户授权重新打包提示词主页优化版本。

【Git 分支 / 最新提交 / 工作区状态】`feat/prompt-library-layout`，基于主页改动提交 `47b1b9e`；本阶段只统一版本号并记录打包证据，保留原有三个未跟踪文档。

【本阶段实现】生成 macOS 13+ Apple Silicon arm64 的 1.1.3 本地安装包。未安装、未启动应用、未上传或发布。

【实际变更文件】`package.json`、`src-tauri/tauri.conf.json`、`src-tauri/Cargo.toml`、`src-tauri/Cargo.lock` 中应用自身版本由 1.1.2 更新为 1.1.3；无依赖升级；新增本记录。

【执行命令和结果】
- `CARGO_NET_OFFLINE=true pnpm tauri build --bundles app -- --locked --offline`：exit 0。前端 vue-tsc/Vite 构建通过；Rust release 优化构建完成，耗时 2m 31s；生成 `.app`，Tauri 报告 9.23 MiB。
- `file …/PromptDock.app/Contents/MacOS/promptdock`：exit 0，Mach-O 64-bit executable arm64。
- 初次 `codesign --verify --deep --strict --verbose=2 …/PromptDock.app`：未通过，输出 `code has no resources but signature indicates they must be present`。
- `codesign --force --deep --sign - …/PromptDock.app`：exit 0；随后严格校验 exit 0，`valid on disk`，`satisfies its Designated Requirement`。本地 ad-hoc 签名，无 Developer ID，无 Apple 公证。
- 用 `ditto` 将已验证应用复制到临时目录，并创建指向 `/Applications` 的 `Applications` 符号链接。
- `hdiutil create -volname 'PromptDock 1.1.3' -srcfolder <临时目录> -format UDZO <安装包路径>`：沙箱内首次失败（设备未配置）；获准在沙箱外执行后 exit 0。
- `hdiutil verify <安装包路径>`：exit 0，checksum VALID，CRC32 `$ED9E507E`。
- `hdiutil attach -readonly -nobrowse -mountpoint <临时挂载点> <安装包路径>`：exit 0。
- 挂载后检查顶层应用与 Applications 链接、校验挂载应用严格签名、比较挂载和构建可执行文件 SHA-256：全部通过；`hdiutil detach` exit 0。
- `pnpm exec prettier --check package.json`、`git diff --check`：exit 0。

【验收用例】
- 通过：Info.plist 版本 `1.1.3`，bundle ID `com.promptdock.local`，最低 macOS `13.0`。
- 通过：DMG 中恰有应用与正确的 Applications 链接（忽略系统隐藏元数据）。
- 通过：安装包完整性、应用签名和二进制一致性。
- 主页源码在前一阶段已通过 314 项前端测试；本阶段无行为代码修改，未重复执行该测试集。

【安装包】
`src-tauri/target/release/bundle/dmg/PromptDock_1.1.3_aarch64.dmg`

大小：5,040,572 bytes（约 4.81 MiB）。

SHA-256：`63e3b4d4535280aaa6f6010b3055c03189c0bb0cb7bbe7e089f47e2709982d71`。

校验和文件：同目录 `PromptDock_1.1.3_aarch64.dmg.sha256`。

【实际数据路径】沿用 `app_data_dir/promptdock.sqlite3`。本次仅构建、签名、制作与只读挂载校验，不连接或修改用户数据库。

【原生 macOS 测试】打包与静态制品检查通过；本次未启动安装包内应用，交互仍为 `UNVERIFIED_MACOS_RUNTIME`。

【原生 Windows 测试】`UNVERIFIED_WINDOWS_RUNTIME`，本次不生成 Windows 或 Intel Mac 安装包。

【遗留缺陷】无打包阻塞；当前包仅 ad-hoc 签名、未公证，首次打开可能需要 Finder 右键打开。

【是否达到进入下一阶段的门槛】本机安装包交付通过；不等同于原生交互验收或公开发布，未推送、未合并、未创建 Release。
