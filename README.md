# PromptDock

[![Release](https://img.shields.io/github/v/release/liwei333/PromptDock?display_name=tag)](https://github.com/liwei333/PromptDock/releases/latest)
[![Desktop release](https://github.com/liwei333/PromptDock/actions/workflows/release.yml/badge.svg)](https://github.com/liwei333/PromptDock/actions/workflows/release.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)

PromptDock 是一款完全离线、单机使用的桌面提示词工作台，支持 macOS 和
Windows。它使用 Vue 3 + TypeScript 构建界面，Tauri 2 提供原生窗口、系统剪贴板、
全局快捷键与单实例生命周期，Rust + SQLx + SQLite 负责持久化、校验和事务。

应用不需要账号，不连接远程服务，不包含遥测，不会自动粘贴或发送提示词。

## 下载

请从 [GitHub Releases](https://github.com/liwei333/PromptDock/releases/latest)
下载与你的平台匹配的文件：

| 平台                | 推荐下载                                             | 说明                  |
| ------------------- | ---------------------------------------------------- | --------------------- |
| macOS Apple Silicon | `PromptDock_1.1.2_aarch64.dmg`                       | M1、M2、M3、M4 等芯片 |
| macOS Intel         | `PromptDock_1.1.2_x64.dmg`                           | Intel Mac             |
| Windows x64         | `PromptDock_1.1.2_x64-setup.exe` 或 `_x64_en-US.msi` | Windows 10/11 64 位   |
| 源代码              | Release 页面自动提供的 `.zip` / `.tar.gz`            | 用于审计或自行构建    |

当前公开安装包未使用商业代码签名证书：

- macOS 包使用 ad-hoc 签名，但未经过 Apple 公证。首次运行可能需要在 Finder 中
  右键 PromptDock 并选择“打开”。
- Windows 包尚未使用 EV/OV 证书签名，Microsoft Defender SmartScreen 可能显示
  “未知发布者”。只有在确认下载地址来自本仓库后再选择继续运行。

## 功能

- 提示词新建、编辑、删除、分类、标签、收藏和本地全文检索
- 使用系统原生编辑菜单和复制、粘贴、撤销、重做快捷键
- 点击复制完整正文；剪贴板写入成功后才更新使用次数
- 全局快捷键呼出快速搜索窗口
  - macOS：`Option + Space`
  - Windows：`Ctrl + Alt + Space`
- 主窗口内使用 `⌘K`（macOS）或 `Ctrl+K`（Windows）打开快速面板
- 支持 `{{变量名}}` 模板，变量必须完整填写后才能复制
- 独立快捷便签窗口：默认舒适模式 420×695，精简模式 340×270；两档均可滚动浏览全部置顶提示词，支持手工排序、始终置顶和位置记忆
- 便签模式与完整模式互斥显示，不会同时打开两个产品窗口
- JSON 导出、导入预览、合并或替换；替换前自动创建安全备份
- 首次启动只创建 6 个默认分类，不写入示例提示词

## 术语命令行

`promptdock-cli` 支持搜索术语、批量新增和按 ID 修改指定字段，写入后桌面术语页会重新读取。参见[命令示例与输入格式](docs/product/TERMINOLOGY_CLI.md)。

## 系统要求与安装

### macOS

- macOS 13.0 或更高版本
- 支持 Apple Silicon 和 Intel

打开 DMG 后，将 `PromptDock.app` 拖到 `Applications`。如果 Gatekeeper 阻止首次
打开，请在 Finder 中右键应用并选择“打开”。不建议关闭系统安全保护。

### Windows

- Windows 10 或 Windows 11，64 位
- 需要 Microsoft Edge WebView2 Runtime；现代 Windows 10/11 通常已预装，安装器也会
  使用 Tauri 的默认 WebView2 安装策略

下载并运行 `-setup.exe`（NSIS）或 `.msi`（WiX）安装包。二者安装的是同一版本，
普通用户优先选择 `-setup.exe`。

## 使用

1. 左上角加号新建提示词。选中任务后可修改本次正文、填写变量、开启任务要求、插入术语、对比原稿或直接复制。通过「记下纠正」保存可复用规则。
2. 左下角进入提示词库管理分类、标签、收藏、导入导出和 Skill Hub。底部「工作台」返回。快捷面板支持方向键选择、Enter 复制与 Esc 取消。
3. 便签的「常用」「全部」均可滚动，置顶不限条数。点星标追加，点管理调序或移出，点标题填变量、添加术语，点复制图标复制。底部「排序」在主窗口打开管理界面。
4. 「使用统计」可按时间和来源核对成功复制。旧累计、历史每日总数和新明细分别显示，不能把三者相加。
5. 升级和恢复步骤见 [V2 本机升级与恢复](docs/product/WORKSPACE_V2_RECOVERY.md)。

## 数据与隐私

数据库是应用的唯一业务数据源。前端状态只作显示缓存，不使用 `localStorage` 保存
提示词。提示词以明文 SQLite 保存在当前用户的应用数据目录：

- macOS：`~/Library/Application Support/com.promptdock.local/promptdock.sqlite3`
- Windows：`%APPDATA%\com.promptdock.local\promptdock.sqlite3`

删除应用本体不会自动删除数据库。迁移或重装前请优先使用应用内 JSON 导出。

PromptDock 不包含账号、云同步、模型 API、遥测、崩溃上传、自动更新或自动粘贴。

## Skill Hub A1（开发分支）

Skill Hub A1 正在同一桌面应用内增量开发只读的中央 Skill 库能力：由用户明确选择本地根目录，扫描一级 Skill 子目录和 `SKILL.md`，将库配置、metadata、文件 manifest、内容哈希与不可变修订索引保存到同一个 `promptdock.sqlite3`。Skill 文件仍是内容事实源；前端提供真实列表、搜索/状态筛选、固定详情、文件纯文本预览与版本信息。具体开发分支和停止线以任务文档为准。

这是**开发中且尚未包含在公开 V1.1.2 安装包**的 A1 范围。本分支不创建或编辑 Skill，不自动扫描 HOME/Agent 目录，不植入演示 Skill/Agent/统计，不实现导入迁移、Agent discovery、Workspace、Link/Sync、usage、任务审批、MCP/CLI、API/模型或 skill-up/评测。未登记 Agent 显示“尚未登记”，未采集 usage 显示“未采集/未知”，不会用 `0` 伪装已采集。

完整范围、状态和分阶段门禁见 [`docs/product/skill-hub/README.md`](docs/product/skill-hub/README.md) 与 [`docs/product/CODEX_SKILL_HUB_TASKS.md`](docs/product/CODEX_SKILL_HUB_TASKS.md)。本段不声明质量命令或 macOS/Windows 原生验收已经通过。

## 本地开发

需要 Node.js 22、pnpm 10、Rust stable，以及对应平台的 Tauri 2 系统依赖：

```bash
pnpm install --frozen-lockfile
pnpm tauri dev
```

完整质量检查：

```bash
pnpm format:check
pnpm typecheck
pnpm test:run
pnpm build
cargo fmt --manifest-path src-tauri/Cargo.toml --check
cargo test --manifest-path src-tauri/Cargo.toml --locked
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets --all-features -- -D warnings
pnpm tauri build
```

## 架构

```text
Vue windows/components
        │ typed invoke/events
        ▼
Tauri commands ── window / clipboard / dialog plugins
        │
        ▼
Rust services + repositories
        │ transactions / bound SQL
        ▼
SQLite in app_data_dir
```

三个窗口共用一套前端产物：

- `main`：提示词库管理主窗口
- `quick`：默认隐藏的全局快速搜索窗口
- `sticky`：默认隐藏的独立快捷便签窗口

macOS 专用 AppKit 代码使用 `#[cfg(target_os = "macos")]` 隔离；共享业务逻辑由
macOS 与 Windows 的 GitHub Actions runner 分别编译和测试。

## 发布

推送 `v*` 标签会触发 `.github/workflows/release.yml`：

1. 在 macOS Apple Silicon、macOS Intel 和 Windows x64 环境运行测试。
2. 构建平台原生安装包和压缩包。
3. 将文件上传到同一个 GitHub Release 草稿。
4. 所有平台成功并完成附件检查后，再公开发行版。

## 项目文档

- `docs/product/PRD.md`：产品范围和验收基线
- `docs/product/UI_DESIGN_SPEC.md`：视觉和交互规范
- `docs/product/TECH_ARCHITECTURE.md`：架构与安全约束
- `docs/product/skill-hub/README.md`：Skill Hub 来源、范围、manifest 与 QA 限制
- `docs/product/CODEX_SKILL_HUB_TASKS.md`：Skill Hub 分阶段任务和停止线
- `docs/testing/`：测试报告、验收记录和已知限制
- `CHANGELOG.md`：版本更新记录

## 贡献与许可证

欢迎通过 Issue 或 Pull Request 报告问题和改进实现。提交代码前请运行完整质量检查。

PromptDock 使用 [MIT License](LICENSE) 开源。
