# PromptDock — 单机版技术架构与实施方案 V1.1

## Workspace V2 增量合同

保留 com.promptdock.local 与 app_data_dir/promptdock.sqlite3。已存在旧库在迁移前校验完整性并用 VACUUM INTO 创建独立快照。只识别已知 checksum 的旧分支 0007，原账本行另存至 legacy_upgrade_migration_history，正式 0007 与后续迁移在同一外层事务执行。历史脚本不可改。

系统剪贴板成功后，以同一个本地时刻在事务内更新单条、daily_copy_stats 与 copy_events。事件只含 UUID、提示词 ID、毫秒时间、本地日期及 main / quick / sticky。usage_start 记录明细起点。内置词为离线资源，glossary 保存覆盖和自建词，rules 与 prompt_rules 保存复用关系。

正式 JSON 写 version 3，读 version 1、2、3。备份在同一事务读取，替换须先写安全备份。合并时按事件 UUID 去重，同一稳定 ID 和日期的未知历史基数取较大值，已知事件取并集，禁止累加两个重叠快照。旧格式无逐次明细，不展开历史。

术语 CLI 只打开已完成 0020 的现有数据库，搜索采用只读连接，写入使用带等待期限的同一 SQLite 库。术语服务合并内置条目与数据库覆盖。新增和补丁在短写事务内验证同名与按 ID 更新，桌面表单以原词条检测并发覆盖。主窗术语页获焦时立即刷新，保持打开时定期刷新，保留尚未保存的例句。

下文既有主列表与图标栏合同继续适用于「提示词库」管理视图。入口及冲突交互以本节与更新的便签条款为准。

> **V1.1.1 跨平台修订（2026-10-14）**：桌面发行目标扩展为 macOS 13+
> （Apple Silicon / Intel）与 Windows 10/11 x64。共享 Vue、Rust、SQLite 与 Tauri
> command 实现；平台专用原生代码必须使用条件编译隔离，并由各自原生 runner 构建验证。

> 日期：2026-10-13 ｜ 当前适用范围：**macOS 13+ 与 Windows 10/11 x64 本地版** ｜ 对应 `PRD.md`、`UI_DESIGN_SPEC.md`；`UI_PROTOTYPE.html` 仅作历史视觉参考
>
> **开发目标不是把 HTML 页面打包成窗口**。HTML 原型只提供配色、CSS Token 和轻量 macOS 视觉语言；当前主窗口布局、导航、按钮位置和交互以 `PRD.md`、`UI_DESIGN_SPEC.md` 第 3–4 节及当前组件合同为准，并交付真实的桌面剪贴板、数据库、跨进程快捷键和本地备份能力。

## 1. 架构决策（ADR-001）

| 层级 | 方案 | 为什么 |
|---|---|---|
| 客户端运行时 | **Tauri 2** | 小型 macOS/Windows 桌面程序，Rust 原生能力，独立主窗、快捷窗与便签窗 |
| 前端 | **Vue 3 + TypeScript + Vite** | 实现当前组件合同，并沿用历史 HTML 的配色、CSS Token 和轻量 macOS 视觉语言 |
| 状态管理 | **Pinia** | 页面筛选、选中条目、弹窗状态、请求状态；不充当数据库 |
| 样式 | 历史原型配色/CSS Token + scoped CSS | 沿用已确认的轻量 macOS 视觉语言；首版不引入重型 UI 框架 |
| 后端桥接 | **Tauri `invoke` + Rust `#[tauri::command]`** | 暴露受控、可测试、经过参数校验的业务 API |
| 业务数据库 | **SQLite + Rust `sqlx`** | 无需服务器、离线持久化、数据库迁移和事务 |
| 剪贴板 | `@tauri-apps/plugin-clipboard-manager` | 使用系统剪贴板 API，而非 WebView 兼容兜底 |
| 全局快捷键 | `tauri-plugin-global-shortcut`（Rust 端注册） | 其他应用在前台时也能打开快捷面板 |
| 单实例 | `tauri-plugin-single-instance` | 防止重复运行导致的热键冲突和误操作 |
| 本地对话框 | `tauri-plugin-dialog` | 选择 JSON 备份的输入/输出位置；文件处理在 Rust |
| 系统托盘 | Tauri tray API（**P1**） | 首版非必需，避免先增加 OS 生命周期复杂度 |
| 开发包管理 | pnpm + Cargo | 显式 lockfile，简化可复现构建 |
| 测试 | Vitest + Vue Test Utils + cargo test + macOS/Windows 分平台原生手工验收 | UI/数据/原生能力分层验证 |

**为什么不直接使用 Tauri SQL JS 插件？** 官方插件支持 SQLite 及 migration，适合快速构建；本项目考虑数据校验、导入事务、重复 ID 策略和能力边界，首版选择 Rust Repository 包装 sqlx。这样前端无法直接拼接任意 SQL，导入校验集中处理。两条路线都可行，但**不能同时保留两套数据访问路径**。

**为什么不需要 Node/Python 服务端？** 所有数据在当前用户的一台 macOS 或 Windows 电脑上。Tauri 的 Rust 主进程既是本地业务层，也是 SQLite 访问层；Vue 与 Rust 通过进程内 IPC 通信，不占用本机 HTTP 端口，不提供 `localhost` API。

## 2. 系统结构

```text
┌────────────────────────── macOS / Windows Desktop ─────────────────────────┐
│  ┌──────────────────┐  ┌──────────────────┐  ┌──────────────────┐          │
│  │ main（主工作台）  │  │ quick（快捷搜索） │  │ sticky（滚动便签）│          │
│  │ 搜索/列表/编辑/复制│  │ 平台全局热键/复制 │  │ 双密度/排序/复制   │          │
│  └────────┬─────────┘  └────────┬─────────┘  └────────┬─────────┘          │
│           └─────────────────────┼─────────────────────┘                    │
│                 typed Tauri invoke / 共享复制服务                         │
│                                 ▼                                         │
│              ┌──────────────────────────────────┐                         │
│              │ Rust Commands / Services         │                         │
│              │ 输入校验/搜索/事务/窗口/导入导出  │                         │
│              ├──────────────────────────────────┤                         │
│              │ SQLite Repository (sqlx)         │                         │
│              └────────────────┬─────────────────┘                         │
│                               ▼                                           │
│                   app_data_dir/promptdock.sqlite3                         │
│                                                                           │
│  main / quick / sticky ── clipboard-manager writeText ──► OS Clipboard    │
│  Global Shortcut ──► show/focus quick    本地 JSON ◄──► 导入/导出服务     │
└───────────────────────────────────────────────────────────────────────────┘

                  不包含 HTTP / 云端 / 远程遥测 / AI 模型接口
```

主窗口、快捷窗口和便签窗口共享**同一套 Rust IPC、复制服务与一个应用进程内 `SqlitePool`**，但各自维护 Vue 界面状态。当前 `main` 与 `sticky` 监听 `prompts-changed` 并重新查询；独立 `quick` 在组件挂载、搜索词变化及指定 `quick-select-prompt` 流程中读取，尚未监听通用 `prompts-changed` 或在每次重新显示/获得焦点时重载。因此，如产品验收要求 quick 立即反映其他窗口的变更，这仍是既有实现差距；各窗口不得为此维护独立持久化快照。

## 3. 工程目录约定

```text
promptdock/
├── AGENTS.md                         # Codex 协作规则（随交付包提供）
├── README.md                         # 项目启动、构建、测试及本地数据库位置
├── package.json
├── pnpm-lock.yaml
├── index.html
├── vite.config.ts
├── tsconfig.json
├── src/
│   ├── main.ts                       # main/quick/sticky 共用的 Vue bootstrap
│   ├── App.vue                       # 按 window target 分发三个窗口组件
│   ├── styles/
│   │   ├── global.css
│   │   └── tokens.css                # 与 UI_DESIGN_SPEC 一致
│   ├── types/
│   │   ├── prompt.ts                 # 提示词领域类型
│   │   ├── backup.ts                 # 导入导出类型
│   │   └── runtime.ts                # 本机运行信息类型
│   ├── api/commands.ts               # typed invoke 统一封装 / 错误归一化
│   ├── services/clipboard.ts         # Tauri 系统剪贴板
│   ├── stores/promptStore.ts
│   ├── composables/useTemplateVariables.ts
│   ├── ui/platform.ts                # 平台键位与显示差异
│   ├── components/
│   │   ├── WorkbenchIconRail.vue
│   │   ├── WorkbenchFilters.vue
│   │   ├── DashboardStatCards.vue
│   │   ├── PromptListPane.vue
│   │   ├── TemplateVariablesPanel.vue  # 主窗变量对话框与快捷面板复用
│   │   ├── PromptEditorDialog.vue
│   │   ├── CategoryManagerDialog.vue
│   │   ├── CategoryDeleteDialog.vue
│   │   ├── ImportPreviewDialog.vue
│   │   ├── QuickPalette.vue
│   │   ├── StickyManagerDialog.vue
│   │   ├── RuntimeInfoDialog.vue
│   │   ├── TemplateVariablesPanel.vue
│   │   └── ui/                       # PdButton/PdDialog/PdSwitch 等基础组件
│   ├── windows/
│   │   ├── MainWindow.vue
│   │   ├── QuickWindow.vue
│   │   └── StickyWindow.vue
│   └── tests/                         # Vitest 前端行为与回归测试
├── src-tauri/
│   ├── Cargo.toml
│   ├── Cargo.lock
│   ├── tauri.conf.json
│   ├── capabilities/
│   │   ├── default.json
│   │   └── auxiliary.json
│   ├── migrations/
│   │   ├── 0001_init.sql
│   │   ├── 0002_sticky_mode.sql
│   │   └── 0003_daily_copy_stats.sql
│   └── src/
│       ├── main.rs                    # Rust 程序入口
│       ├── lib.rs                     # 启动、插件、窗口事件与命令注册
│       ├── menu.rs                    # 原生应用菜单
│       ├── state.rs                   # 共享进程状态与 intent 槽位
│       ├── window_mode.rs             # main/sticky 窗口模式与原生配置
│       ├── commands/
│       │   ├── prompts.rs
│       │   ├── categories.rs
│       │   ├── backup.rs
│       │   └── windows.rs
│       ├── db/mod.rs                  # 数据库路径、连接池、迁移
│       ├── repositories/
│       │   ├── prompt_repo.rs
│       │   ├── category_repo.rs
│       │   └── settings_repo.rs       # app_settings 受控读写
│       ├── domain/
│       │   ├── models.rs
│       │   ├── validation.rs
│       │   └── errors.rs
│       ├── services/backup_service.rs
│       └── tests/                     # DB/迁移/窗口/平台集成测试
└── docs/product/                      # 复制本套开发资料
```

## 4. 数据库：路径、初始化、迁移

### 4.1 本机路径

在 Rust 使用 Tauri `Manager` 的 `app.path().app_data_dir()` 解析真实用户目录，再创建：

```text
<app_data_dir>/promptdock.sqlite3
```

macOS 通常对应 `~/Library/Application Support/<app-identifier>/`，Windows 通常对应 `%APPDATA%\<app-identifier>\`；**两者都必须在运行时使用 Tauri `app_data_dir` 取值**，不得在代码写死。App ID 可采用 `com.promptdock.local`。不要把数据库放在 Documents、iCloud Drive、OneDrive 等同步目录、临时目录或应用安装包内，以免文件级同步或更新造成损坏。

### 4.2 SQL（提供独立 SQL 文件）

完整可执行建表见 `reference/schema.sql`，落地时复制为 `src-tauri/migrations/0001_init.sql` 并由 `sqlx::migrate!()` 统一执行。

| 表 | 关键字段 | 约束与含义 |
|---|---|---|
| `categories` | id, name, icon, color, sort_order, timestamps | 用户与默认分类；name 去重 |
| `prompts` | id, title, description, body, category_id, tags_json, is_favorite, is_pinned, copy_count, last_copied_at, timestamps | 单条提示词主体，FK 关联分类 |
| `app_settings` | key, value_json, updated_at | 默认快捷键、窗口设置（首版极少） |
| `_sqlx_migrations` | SQLx 内部维护 | 记录 Schema migration 版本，不手工修改 |

- 应用新建的提示词与分类主键统一由 Rust 生成 **UUID v4**；前端不生成业务主键。导入旧浏览器 JSON 遇到 `demo-*` 等非 UUID 旧 ID 时，应基于固定命名空间生成**确定性 UUID v5**（例如 `legacy:原始ID`），避免重复导入同一文件产生无意义副本；合法 UUID 的冲突按导入合并规则处理。
- 时间统一 UTC epoch **milliseconds**，UI 在本地时区格式化。
- `tags_json` 是 `JSON.stringify(string[])`；后端每次读写校验，避免伪造字段或乱码污染。
- 收藏与置顶是独立字段，不取代分类。
- 正文以 TEXT 原样存储，保留换行。主列表行可以摘要截断，数据库绝不能截断正文。
- SQL 注入防护：所有动态字符串都用 `.bind()` 参数化 SQL；搜索 `%`、`_` 要按明确规则作为普通文本处理。
- `foreign_keys = ON` 必须在**每个连接**启用；开启 WAL 和合理 busy timeout；单实例运行，连接池可保守设为 `max_connections=1`。
- migration 必须可检测且不会在每次运行时丢失现有数据；禁止 `DROP TABLE` 重建用户数据。

### 4.3 启动顺序（必须稳定）

1. Tauri 初始化、注册单实例插件（应最先注册）、剪贴板/快捷键/对话框插件。
2. 获取 `app_data_dir` 并 `create_dir_all`；连接 SQLite、设置 `PRAGMA`、执行 `sqlx` migrations。
3. 事务内检查是否存在分类；**当分类表为空时**插入 6 个默认分类；提示词表保持空。
4. 初始化 Repository/Service 并注入共享 State；仅数据库准备成功后才允许主窗口写操作。
5. 按当前平台注册一次全局热键：macOS `Option + Space`，Windows `Ctrl + Alt + Space`；若被占用/注册失败，记录可读错误，应用仍可启动并可从主窗口按 macOS `⌘K` 或 Windows `Ctrl+K` 打开快捷面板。
6. `main.ts` 为 `main`、`quick`、`sticky` 提供共用 Vue bootstrap，`App.vue` 按 URL window target 分发对应组件；主窗口加载数据库结果，快捷窗口预创建并隐藏供系统热键调用，便签窗口预创建后应用已持久化的密度/置顶/位置设置并协调恢复显示模式。三者复用同一共享 State 与数据库连接池。

数据库连接失败：保留错误和现有文件，提供「打开数据目录/导出诊断说明」等只读退路；**不可**静默重新生成空数据库覆盖用户内容。

## 5. 领域模型与入参校验

```ts
// 表层 DTO 示例；时间全部为 UTC epoch milliseconds。
export type Prompt = {
  id: string;
  title: string;
  description: string;
  body: string;
  categoryId: string;
  tags: string[];
  isFavorite: boolean;
  isPinned: boolean;
  copyCount: number;
  lastCopiedAt: number | null;
  createdAt: number;
  updatedAt: number;
};

export type Category = {
  id: string;
  name: string;
  icon: string;
  color: string;
  sortOrder: number;
  createdAt: number;
  updatedAt: number;
};

export type PromptInput = Pick<Prompt,
  'title' | 'description' | 'body' | 'categoryId' | 'tags' | 'isFavorite' | 'isPinned'
>;

export type PromptQuery = {
  search?: string;
  view?: 'all' | 'recent' | 'favorite' | 'pinned';
  tab?: 'all' | 'favorite' | 'template';
  categoryId?: string;
  sort?: 'recent' | 'popular' | 'name';
  limit?: number;
  offset?: number;
};
```

Rust 的 `PromptInput` 必须独立 validate：标题 1–80 字符，正文非空且 ≤100,000 字符，说明 ≤160，标签最多 10 个/30 字符，分类有效；前端只是体验校验，**不替代 Rust 校验**。禁止把模板字段当成 JS/HTML 执行。UI 渲染原始正文使用文本节点/`v-text`，不用 `v-html`。

> Unicode 长度须统一。建议用户可见字符限制按 JavaScript 的 code points / Rust `chars().count()` 计算（不严格等于字素簇），需要在测试中包含中文和 emoji；不得前端截断后端接受不同长度上限。

## 6. Rust IPC 契约（前后端唯一数据入口）

所有返回值须是 JSON 可序列化 DTO。错误统一 `{ code, message, detail? }`；`detail` 不回显隐私数据正文。

| Rust command | 输入 | 输出 | 事务 / 注意事项 |
|---|---|---|---|
| `list_prompts` | `PromptQuery` | `{items:Prompt[],total:number}` | 参数化、组合筛选/排序 |
| `get_prompt` | `{id}` | `Prompt` | 不存在返回 NOT_FOUND |
| `create_prompt` | `PromptInput` | `Prompt` | 校验 + INSERT 原子提交 |
| `update_prompt` | `{id,input}` | `Prompt` | 未找到返回 NOT_FOUND |
| `delete_prompt` | `{id}` | `{deleted:true}` | 二次确认放在前端，后端验证 ID |
| `set_favorite` | `{id,value:boolean}` | `Prompt` | 置顶无关 |
| `set_pinned` | `{id,value:boolean}` | `Prompt` | 收藏无关 |
| `record_successful_copy` | `{id}` | `{copyCount,lastCopiedAt}` | **仅在系统剪贴板成功后由客户端调用** |
| `list_categories` | 无 | `Category[]` | 同时提供每分类计数或单独 `get_stats` |
| `create_category` | `{name}` | `Category` | 去重、校验 |
| `get_dashboard_stats` | 无 | 数量/收藏/置顶/使用统计 | 查询实际 SQLite |
| `export_backup` | 无 | `{cancelled:boolean,path?:string,counts?:...}` | Rust 打开原生保存对话框，写 JSON |
| `preview_import_backup` | 无 | `{cancelled:boolean,token?,summary?...}` | Rust 选择文件，**不写库**；仅暂存安全校验后的导入对象/Token |
| `commit_import_backup` | `{token,mode:'merge'|'replace'}` | `{imported,skipped,duplicated,categoriesAdded}` | 安全备份 + 单事务导入 |
| `show_quick_window` | 无 | `{shown:true}` | 打开/聚焦独立快捷取用窗 |
| `hide_quick_window` | 无 | `{hidden:true}` | Esc/复制完成调用 |
| `get_runtime_info` | 无 | `{dbPath,shortcutStatus,version}` | 路径只展示给本机用户，不记录完整提示词 |

**注意**：Vue 的 `invoke` 参数一般使用 camelCase JS 属性，而 Rust 定义接收变量依 `#[tauri::command]` 规则绑定；不直接复制表字段 snake_case 到 IPC。使用同一处 `commands.ts` 封装映射并写测试。

**示例：仅演示 typed invoke 外壳，不是整套可运行代码**

```ts
import { invoke } from '@tauri-apps/api/core';
import type { Prompt, PromptInput } from '@/types/prompt';

export const promptApi = {
  list: (query: PromptQuery) => invoke<{items:Prompt[];total:number}>('list_prompts', { query }),
  create: (input: PromptInput) => invoke<Prompt>('create_prompt', { input }),
  update: (id: string, input: PromptInput) => invoke<Prompt>('update_prompt', { id, input }),
  copyRecorded: (id: string) => invoke<{copyCount:number;lastCopiedAt:number}>('record_successful_copy', { id }),
};
```

## 7. 一键复制服务及失败策略

推荐写成独立 TS 服务，所有入口（主列表行、变量对话框、快捷窗口、便签窗口）**调用同一个流程**：

```ts
import { writeText } from '@tauri-apps/plugin-clipboard-manager';

export async function copyPlainPrompt(prompt: Prompt): Promise<void> {
  // 真实项目还需加入界面 toast、loading、捕获错误、刷新状态等。
  await writeText(prompt.body);              // 系统剪贴板，失败将 reject
  try {
    await promptApi.copyRecorded(prompt.id);  // 成功后才记录次数
  } catch (err) {
    // 剪贴板已写成功：报告统计更新失败，不得误报复制失败。
    reportNonFatalCopyCountError(err);
  }
}
```

上述示例假定 `reportNonFatalCopyCountError` 是项目内 UI 通知函数，Codex 应在实际实现中提供，不得复制后留下未定义符号。**禁止**用 `navigator.clipboard.writeText()` + 浏览器 fallback 作为正式版唯一实现（HTML 原型保留是合理的）。

模板复制服务：

```text
Body → 提取 {{...}} → 去重、校验数量 → 变量输入 → 生成最终字符串
     → writeText(最终字符串) → 成功后 record_successful_copy(id)
```

替换规则：仅对原正文进行一次匹配替换；如果用户输入值含 `$&` 或 `{{新变量}}`，必须作为字面值插入，不进行二次替换。没有变量就直接复制，不弹表单。

## 8. 搜索实现（离线中文片段检索）

V1.0 数据规模目标在数千条以内，推荐**SQLite LIKE + 参数化**：

```sql
SELECT p.*
FROM prompts p
JOIN categories c ON c.id = p.category_id
WHERE (:search_empty = 1
  OR p.title LIKE :pattern ESCAPE '\'
  OR p.description LIKE :pattern ESCAPE '\'
  OR p.body LIKE :pattern ESCAPE '\'
  OR p.tags_json LIKE :pattern ESCAPE '\'
  OR c.name LIKE :pattern ESCAPE '\')
ORDER BY p.updated_at DESC
LIMIT :limit OFFSET :offset;
```

- 传入前先对用户字符串转义 `\`、`%`、`_`，再包装成 `%escaped%`；使用 `.bind`，不要直接拼接 SQL 条件。
- SQL 示例中 `:search_empty` 仅为语义展示；落地可用 SQLx 支持的 SQLite 占位符形式 `?`/绑定，多条件分支应有单元/集成测试。
- 组合收藏/置顶/最近使用/分类过滤，分别构建预定义 SQL 条件/QueryBuilder，只从安全的枚举选择 ORDER BY；别把用户传入的 `sort` 当原始 SQL。
- 主列表分页默认 100 条，可在前端追加加载；`quick` 最多 12 条和 `sticky` 不限条数分别使用受控独立查询。主工作台不存在单独的前三条置顶面板。
- 中国语料无法仅依赖 SQLite FTS5 unicode61 实现自然中文分词；**V1 采用子串匹配**，数据量大时再考虑分词或 FTS 索引。标签的 `tags_json` 搜索可能匹配 JSON 转义文本，首版可接受，但测试中必须覆盖中文。

## 9. 主窗口、快捷搜索窗口与便签窗口、快捷键和单实例

### 9.1 窗口划分

**`main`**：正常装饰桌面窗口，初始 1360×860，最小 1024×700，渲染主工作台。

**`quick`**：Tauri 预创建、初始隐藏、约 680×520 的轻量窗口，渲染 `QuickWindow.vue`。对 `main` / `quick` / `sticky` 采用明确路由或 URL 查询参数标识，不复制应用与数据库。quick 只需查询、模板变量、复制与关闭能力。

**`sticky`**：Tauri 预创建、初始隐藏的滚动独立窗口，渲染 `StickyWindow.vue`。默认舒适模式为 420×695 逻辑像素，精简模式为 340×270 逻辑像素；只允许在两档间切换，`resizable=false`，不接受任意缩放。它与 `main`、`quick` 共享 Rust IPC 和同一个 `SqlitePool`，详细契约见第 17 章。

快捷窗出场：Rust shortcut handler 收到平台全局热键（macOS `Option+Space`；Windows `Ctrl+Alt+Space`）后显示并聚焦已有 `quick` 窗口；携带 prompt ID 的显示请求可发送 `quick-select-prompt` 让 Vue 读取指定提示词。当前没有通用 reopen/focus 重载监听，也不应把重新显示误记为已完成全量刷新。前台激活必须分别依照 Tauri 当前 macOS/Windows API 实测并采用最少的原生调整；**不得未经验证假定失焦背景时 set_focus 必然成功**。

快捷窗离场：普通复制成功后 `quick.hide()`；模板编辑中 Esc 先退出编辑，再 Esc 隐藏面板；点击面板外是否隐藏留到 P1，避免焦点事件不稳定引发误关闭。

### 9.2 全局键位策略

- macOS 默认系统热键为 `Option + Space`，Windows 为 `Ctrl + Alt + Space`；当前平台的热键在 Rust 启动期仅注册一次。macOS 选择该键是避免与 Spotlight 常见的 `⌘Space` 冲突。
- 注册失败不影响应用启动；主窗口退路为 macOS `⌘K`、Windows `Ctrl+K`。
- 新建快捷键为 macOS `⌘N`、Windows `Ctrl+N`；应用内快捷键仅主 WebView 前台有效，监听时应区分 textarea 并避免覆盖系统编辑快捷键。
- `↑↓/Enter/Esc` 在面板内控制候选焦点，快捷栏候选如果是变量模板，回车先进入变量输入。
- 使用 `tauri-plugin-single-instance`，且根据官方要求将其排在其他插件之前注册；二次启动时聚焦已有主窗口。

### 9.3 macOS / Windows 分平台原生核验

- macOS：在 Safari、Chrome、VS Code、终端前台按 `Option+Space`；Windows：在 Edge、Chrome、VS Code、Windows Terminal 前台按 `Ctrl+Alt+Space`。两者都必须真实呼起并聚焦输入框。
- 检查应用获得焦点后输入框实际接收按键，而不是窗显示了却仍输入到原程序。
- 分别核验平台默认热键被其他应用占用时的可用退路和错误提示，以及 `⌘K`/`Ctrl+K` 应用内入口。
- 多显示器、macOS 全屏/Spaces、Windows 虚拟桌面与不同 DPI 至少测试主屏场景。记录操作系统版本、缩放、最小复现步骤和结果；不能用另一平台或浏览器 HTML 原型代替。

## 10. JSON 备份、格式迁移与安全

### 10.1 正式 V1 备份 JSON

```json
{
  "format": "promptdock-backup",
  "schemaVersion": 1,
  "exportedAt": "2026-10-13T09:00:00.000Z",
  "appVersion": "1.0.0",
  "categories": [
    {"id":"uuid-cat", "name":"技术研发", "icon":"code", "color":"#5776CF", "sortOrder":0}
  ],
  "prompts": [
    {
      "id":"uuid-prompt", "title":"代码审查", "description":"",
      "body":"请审查以下代码...", "categoryId":"uuid-cat", "tags":["Codex"],
      "isFavorite":true, "isPinned":true, "copyCount":3,
      "createdAt":1791870000000, "updatedAt":1791870000000, "lastCopiedAt":null
    }
  ]
}
```

以上 UUID 为**格式示意占位值**，真实导出必须是合法 UUID。日期/时间为格式示意；落地不应写死示例时间。

### 10.2 导出

- Rust 原生文件对话框选择目录和文件名，用户取消直接返回 `{cancelled:true}`。
- 同一个数据库事务/一致性只读快照获取全部 prompt + category 数据，构建 UTF-8 JSON。
- 写到用户选择目录下的 `.tmp` 文件，写入完成/同步后原子 rename（注意跨磁盘或覆盖已存在文件的差异）；遇错误清理临时文件，保留旧文件。
- **绝不**直接在 WAL 运行中 `cp promptdock.sqlite3` 当备份。V2 升级前使用 `VACUUM INTO` 并校验快照，恢复流程见 [本机升级与恢复](WORKSPACE_V2_RECOVERY.md)。

### 10.3 导入安全链路

```text
native open dialog → 读取 max 10MiB → 判断正式格式/旧浏览器格式
  → schema/字段长度/数量校验 → 映射 categoryId & name → 冲突预览
  → 用户选择合并或替换 → 二次确认（替换） → 备份（替换必须）
  → BEGIN transaction → 写类别与 prompt → COMMIT → 刷新 UI
                      ↘ 失败 ROLLBACK，现有数据保持不变
```

- 旧浏览器格式示例参考 `reference/sample_import_v1.json`。
- 默认**合并**：同一 ID 同内容跳过，同 ID 不同内容新建 UUID v4、标题加「（导入副本）」；新增分类先按名称去重映射到已有分类 ID。旧浏览器导入时先将非 UUID 的旧 ID 规范为固定命名空间 UUID v5，然后再套用冲突规则，确保再次导入的判断可预测。
- **替换**前必须做一次可恢复备份，且要求用户确认「即将用导入文件替换当前 X 条提示词」。自动备份失败禁止继续替换。
- 导入预览返回 token，Rust 内存保存已校验结果并限制 token 过期（例如 10 分钟）；执行时再次检查 token 对应内容，避免导入预览与真正导入数据不一致。
- 不能在前端把未经验证的 JSON 直接逐行写入数据库；不能在失败时跳过非法条目仍报告成功。
- 文件属于用户私人信息，日志不记录正文/复制内容/明文备份。

### 10.4 为什么要保留「导出 JSON」

本轮没有任何跨设备同步。更换 macOS/Windows 电脑、系统重装或数据库损坏时，唯一正常的数据迁移入口是 JSON 备份；因此导入导出 **P0 不可延期**。可在用户手动操作时导出，不开发自动上传或云同步。

## 11. 安全与权限最小化

- Tauri `capabilities` 仅授予主窗/快捷窗/便签窗各自所需权限：剪贴板 `writeText`、窗口显示/隐藏/聚焦、主窗对话框、事件监听；不允许不必要的通配全部文件读写和 shell 执行。
- 业务 Rust commands 只暴露明确的 prompt/category/backup 入口，**禁止**通用 `execute_sql(sql)` 或 `read_file(any_path)` 命令。
- 数据、日志和异常信息默认仅在本机，不包含第三方分析、在线字体、CDN 图片、外部脚本、自动更新机制。
- 若集成可点击外部超链接，必须经过显式白名单或确认；V1 可直接不做外链。
- 防止 XSS：正文预览仅文本渲染；标签/标题作为纯文本，不解释 HTML/Markdown 中的脚本。
- 数据明文保存在 SQLite；设备层加密可由 macOS FileVault 或 Windows BitLocker/设备加密提供，但不等于数据库加密。剪贴板内容是系统剪贴板，可能被其他有权限的应用读取；不要声称“复制后只有自己能看到”。
- **可核查的离线性**：移除网络访问代码、Remote URL、自动更新和 telemetry 依赖；测试时关闭 Wi-Fi 验证全流程。

## 12. macOS / Windows 打包和开发环境

### 12.1 环境检查（在对应平台原生 runner 上执行，不猜版本）

```bash
uname -m                       # 预期 arm64，需按真实结果判断
sw_vers
node --version
pnpm --version
rustc --version
cargo --version
xcode-select -p
```

Windows runner 另外记录 `systeminfo`/`Get-ComputerInfo`、`rustc --version`、`cargo --version`、`node --version`、`pnpm --version`、MSVC/Windows SDK 与 WebView2 Runtime 实际版本；不要把 macOS 命令输出当作 Windows 环境证据。

macOS 按 Tauri 官方要求安装 Xcode Command Line Tools（**桌面目标不强制安装完整 Xcode**）；Windows 安装受支持的 Microsoft C++ Build Tools/Windows SDK，并确认 WebView2 Runtime。两个平台都配置 Rust stable、Node LTS、pnpm。部分官方 Tauri v2 插件当前要求 Rust ≥1.90，版本以锁定依赖的实际编译结果核对，不能强行使用旧 Rust。

### 12.2 推荐初始化方式

```bash
pnpm create tauri-app
# 交互选择：Vue + TypeScript + pnpm
cd <实际生成的项目目录>
pnpm install
pnpm tauri dev
```

安装插件和 SQLx 等依赖时，**以当日官方文档与实际 Cargo feature 解析结果为准**。不建议把示例版本号硬编码成旧版本；提交 `pnpm-lock.yaml` 和 `Cargo.lock` 以保证构建可复现。

### 12.3 编译交付

```bash
pnpm typecheck
pnpm test
pnpm build
(cd src-tauri && cargo test)
pnpm tauri build
```

同一提交分别在原生 runner 产出 macOS `.app`/DMG 与 Windows NSIS `.exe`/WiX `.msi`。开发者签名、公证或 Windows 代码签名是分发议题，必须如实标记当前状态；本机编译不等于两个平台均已发布验收。Gatekeeper 或 SmartScreen 提示按当前平台安全策略处理，不建议关闭系统防护。

## 13. 测试矩阵与验收证据

### 13.1 前端测试

- `useTemplateVariables`：多个变量、重复变量、空值、Unicode、花括号、`$&`、反斜杠、字面值替换。
- `PromptListPane`：单栏宽列表，标题控制原位全文展开，行尾收藏/置顶/编辑/复制/更多删除事件隔离，普通复制保持展开状态。`MainWindow` 按需使用 `PdDialog` + `TemplateVariablesPanel` 填写变量；关闭销毁表单，沿用统一剪贴板流程。
- `QuickPalette`：中文搜索、12 条截断、上下箭头切换、Enter 和 Esc。
- `PromptEditorDialog`：空标题、超长正文、编辑未保存退出确认。
- `clipboard service`：writeText 成功/失败；成功才调用复制计数。

### 13.2 Rust / SQLite 测试

- 临时目录建库、迁移后再次启动、默认分类只写入一次。
- CRUD、删除 FK、排序、筛选/中文子串、SQL 注入字符测试。
- 复制成功计数原子递增、更新时间变化正确。
- 导出→清空临时库→导入→逐字段对比；正式格式和旧浏览器格式。
- 大文件、无效字段、重复 ID、替换备份失败、事务回滚。
- 文件权限受限、数据迁移失败时不覆盖原 SQLite。

### 13.3 macOS / Windows 原生手工实测

- **在其他 App 前台**分别按 macOS `Option+Space` 和 Windows `Ctrl+Alt+Space` 能唤起，并获得输入焦点；不仅仅是菜单项出现。
- 主界面分别按 macOS `⌘K`、Windows `Ctrl+K` 打开内部浮层；Esc 可关闭。
- 点击复制后，由用户在 macOS 按 `⌘V`、Windows 按 `Ctrl+V` 手工粘贴；VS Code/Notes/Notepad/浏览器中的文本与 SQLite 原文一致（含多行）。应用不得注入粘贴按键。
- 断开网络后，两个平台的所有 P0 核心功能运行正常。
- 系统退出/重启后重新运行仍有保存提示词。
- 二次打开 App 聚焦现有实例，热键不会注册两次。
- 导入导出到用户选定文件路径，备份确实存在并能恢复。

测试证据：终端命令、exit code、测试输出、Tauri 原生运行截图/简短录屏、DB 实际记录截图/查询结果、未通过项的复现步骤。**静态 HTML 演示和 Toast 不能代替原生功能验收。**

## 14. 分阶段任务建议

| 阶段 | 交付内容 | 验收出口 |
|---|---|---|
| **0. 基础准备** | 新 repo/独立分支、环境核验、Tauri+Vue+TS 空壳、lint/test | macOS 与 Windows 原生窗口分别能启动 |
| **1. 数据真实落盘** | SQL migration、Rust Repository、CRUD、种子分类 | 重启/断网能保存，DB 真实可查 |
| **2. 高频工作流** | 系统剪贴板、UI 迁移、主窗搜索/筛选/收藏/置顶 | 一键复制跨应用粘贴，主窗组件与当前 PRD、UI_DESIGN_SPEC 第 3–4 节及组件合同一致 |
| **3. 快捷浮窗/模板** | Rust global shortcut、独立 quick window、模板变量、键盘导航 | 其他 App 前台真实唤起、Enter 复制 |
| **4. 恢复与稳定性** | JSON 备份导入导出、冲突策略、异常处理、测试、打包 | AT-01~AT-16 分平台实测，macOS `.app`/DMG 与 Windows `.exe`/`.msi` 可用 |

每阶段独立 commit（未经验收不 merge main）；不得先宣布功能完成，再在报告中说“尚未接入真实 SQLite”。

## 15. 特别防坑清单

1. 原型的 `localStorage` 和假数据不能带入正式 App。
2. **不要将 SQLite DB 放在安装目录、iCloud Drive、OneDrive 或其他同步目录**。
3. SQLite 有 WAL 时不能只复制 `.sqlite3` 文件当备份。
4. 主窗、快捷窗和便签窗必须共享一套 SQLite 数据，而不是各存一份 Pinia/LocalStorage。
5. 不要把业务 SQL 暴露为通用 Rust IPC 命令。
6. 从导入 JSON 读取的正文/标题一律当纯文本显示，不用 `v-html`。
7. 检查 macOS `Option+Space` 与 Windows `Ctrl+Alt+Space` 快捷键抢占失败时的降级，不让启动崩溃。
8. 区分「复制成功但计数失败」和「复制失败」。
9. 不要伪造自动粘贴、网络功能或 macOS/Windows 系统权限；用户只手工按 `⌘V`/`Ctrl+V`。
10. 每个 UI 元素要对应真实行为，不能只靠静态截图通过验收。

## 16. 官方资料与技术依据（2026-10-13 核验）

- [Tauri v2 — macOS / Windows 开发前置要求](https://v2.tauri.app/start/prerequisites/)
- [Tauri v2 — IPC / Commands](https://v2.tauri.app/concept/inter-process-communication/)
- [Tauri v2 — Global Shortcut](https://v2.tauri.app/plugin/global-shortcut/)
- [Tauri v2 — Clipboard Manager](https://v2.tauri.app/plugin/clipboard/)
- [Tauri v2 — Single Instance](https://v2.tauri.app/plugin/single-instance/)
- [Tauri v2 — Native Dialog](https://v2.tauri.app/plugin/dialog/)
- [Tauri v2 — Window API](https://v2.tauri.app/reference/javascript/api/namespacewindow/)
- [Tauri v2 — Capabilities](https://v2.tauri.app/reference/acl/capability/)
- [Tauri v2 — SQL plugin（对比方案，可不采用）](https://v2.tauri.app/plugin/sql/)
- [SQLite — Online Backup API](https://www.sqlite.org/backup.html)

> 技术文档说明：API 结构是可执行设计约定，但不是已经编译通过的完整项目。Codex 必须以所安装 Tauri v2/SQLx 版本的实际 API 为准编写，运行本机编译和实测，不可直接宣称「技术文档有示例代码 = 功能已经完成」。


## 17. V1.1 新增「便签模式」的完整技术设计（P0）

### 17.1 第三个原生窗口

原先第 9 章规定 `main` + `quick` 两窗口。V1.1 增加 `sticky`，三者职责不同：

```text
main (普通管理窗口，1360×860) ──────────────┐
quick (全局快捷搜索，680×520，默认隐藏) ──┼── Rust IPC ── 单例 SqlitePool ── promptdock.sqlite3
sticky (滚动便签，舒适 420×695 / 精简 340×270，默认隐藏) ──┘
                   │
                   └─ copy service ── OS Clipboard (macOS / Windows)
```

`sticky` 的 Tauri 配置要点（仅配置意图，实际字段须以项目锁定版本的 Tauri 2 API/Schema 校验）：`label='sticky'`、默认 width=420、height=695、minWidth=340、minHeight=270、maxWidth=420、maxHeight=695、visible=false、resizable=false、decorations=false、alwaysOnTop=true；设置独立路由 `/#/sticky` 或同等清晰的 window label 分发，并由页面渲染 `#FFF3AC` 背景。运行时只能由类型化密度设置把窗口改为舒适 420×695 或精简 340×270 两个精确逻辑尺寸，不能组合出第三种尺寸。不要创建第二套数据库与临时前端演示数组。

应用生命周期：`sticky` 点击 × 只执行 `hide()`；macOS Dock/应用菜单与 Windows 应用菜单提供「打开/隐藏便签」「打开主窗口」「退出」。主窗口关闭但便签还显示时，不能使进程终止。首次运行便签隐藏，后续恢复用户明确选择的可见状态；异常启动应有可靠的主窗口入口。

**按钮/拖动**　标题栏非按钮区域负责拖动，页签切换常用、全部和术语。底部提供管理、主窗排序、统计与原生置顶。权限不含任意 SQL 或文件系统。

**位置契约与实现状态（截至 2026-10-15）**：PRD 的目标契约是在拖动结束（或经合理节流）持久化逻辑坐标与显示器/缩放信息，恢复时按显示器工作区 `workArea` 夹紧，原显示器被移除时显式回退到主显示器的安全位置，不遮挡 macOS 菜单栏/Dock 或 Windows 任务栏。

当前实现仍有一项本 UI 控件任务未交付的既有 P1 差距：Rust handler 在每个 `WindowEvent::Moved` 上都启动一次持久化，没有节流或移动结束判定；采集的是 `outer_position()` 物理坐标。configure/restore 路径优先匹配已保存显示器，否则使用 `current_monitor()`，没有显式主显示器回退；夹紧基于 monitor 的完整 `position()` / `size()` 边界，而非 `workArea`。`get_sticky_settings` 只返回已持久化并反序列化的原始坐标、密度与置顶字段，不夹紧、移动或改写窗口状态。因此 AT-23 的位置恢复/多屏原生行为必须分别标为 `UNVERIFIED_MACOS_RUNTIME` / `UNVERIFIED_WINDOWS_RUNTIME`，未经对应平台实测不得记为 PASS。

### 17.2 SQLite 0020 与历史 0002

已发布的 0002 保持不动，0020 在事务中更新约束，最终顺序列与索引如下。

```sql
ALTER TABLE prompts ADD COLUMN pin_order INTEGER
  CHECK (pin_order IS NULL OR pin_order > 0);
CREATE UNIQUE INDEX IF NOT EXISTS idx_prompts_pin_order_unique
  ON prompts(pin_order) WHERE pin_order IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_prompts_mini_list
  ON prompts(is_pinned, pin_order);
```

原有非空序号保持不动。已置顶而缺少序号的记录按原有使用次数、更新时间和 ID 一次性补在末尾。恢复 0019 归档的溢出项。

Rust 不允许从 UI 直接执行字符串形式 SQL；实现 transaction `BEGIN IMMEDIATE` 语义完成 `pin_order` 排序、置顶、取消置顶。因为有部分唯一索引，交换两条顺序必须先将受影响序号清空，再依次赋新序号，统一事务提交；任何一步失败整笔回滚。

### 17.3 Rust IPC 新增契约

| 命令 | 参数 | 返回 | 规则 |
|---|---|---|---|
| `list_sticky_prompts` | 无 | `Prompt[]` | SQL `WHERE is_pinned=1 AND pin_order > 0 ORDER BY pin_order ASC`；返回完整提示词，不限条数 |
| `set_pinned` | `{id,value:boolean}` | `Prompt` | 与第 6 章共用同一命令；置顶时单事务按最大序号追加，取消时清空并紧凑编号 |
| `reorder_sticky_prompts` | `{orderedIds:string[]}` | `Prompt[]` | 验证与当前置顶 ID 集合完全一致，无重复；单事务重编 1..N |
| `get_sticky_settings` | 无 | `{visible,alwaysOnTop,density,x,y,monitorName,scaleFactor}` | 返回持久化后反序列化的原始位置、密度与置顶字段；`density` 为 `"comfortable" \| "compact"`，旧设置缺失时默认 `"comfortable"`；getter 不移动窗口或夹紧坐标 |
| `set_sticky_settings` | `{settings:{alwaysOnTop?,density?}}` | `StickySettings` | 只接受白名单字段；`density` 仅允许 `"comfortable"` / `"compact"`，原生尺寸应用成功后持久化 |
| `enter_sticky_mode` | 无 | `{mode:"sticky"}` | 配置并显示既有 `sticky` 窗口，不重复创建 |
| `enter_main_mode` | `{intent?:"manage-sticky" \| "usage"}` | `{mode:"main"}` | 无 intent 时仅执行通用完整窗口切换；排序入口携带类型化 intent |
| `peek_main_intent` | 无 | `{id:number,intent:"manage-sticky" \| "usage"} \| null` | 非破坏性读取，读取或 IPC 响应失败不清除 |
| `ack_main_intent` | `{id:number}` | `{acknowledged:boolean}` | 只清除 ID 与当前槽位匹配的 intent；旧 ID 不得清除新请求 |
| `hide_sticky_window` | 无 | `{hidden:true}` | 仅收起，无退出进程 |

`density` 与 `alwaysOnTop`、位置、可见状态一起存入 `app_settings` 的受控便签设置；它不是前端 `localStorage` 状态。前端必须等初次设置读取完成后才能提交密度或始终置顶变更，避免默认值覆盖已持久化偏好。

排序意图采用**进程内单槽位、两阶段投递**：`pending_main_intent: AsyncMutex<MainIntentSlot>` 保存至多一个 `{id,intent}` 信封。携带 intent 的 `enter_main_mode` 先写槽位，再执行窗口转换；跨锁路径的固定顺序为 `pending_main_intent -> mode_transition`。窗口转换失败时仅回滚刚写入且 ID 仍匹配的信封；转换成功后，槽位保持到 `peek_main_intent` 返回、主窗口安全打开或排队既有 `StickyManagerDialog`，再由匹配 ID 的 `ack_main_intent` 清除，除此之外不主动清空。`peek` 本身不清除，所以 `peek_main_intent` 的 IPC 响应丢失或前端处理失败不会吞掉请求；迟到的旧 ack 也不能清除更新的请求。该槽位只为当前 Rust 进程内的瞬时导航协调，不写 SQLite、`app_settings` 或 `localStorage`，重启后不恢复导航意图。

`ack_main_intent` 存在响应丢失的正常歧义：Rust 端可能已经按匹配 ID 清空槽位，但 renderer 没有收到或拒绝了成功响应。前端保留已经打开或排队的对话框状态，并在下一次 focus 再次 `peek`：若返回同一个 `{id,intent}`，就幂等地打开/排队并对该精确 ID 重新 ack；若返回 `null`，说明先前 ack 已经生效；若返回更新的信封，则处理新 intent，而任何迟到的旧 ID ack 都不能清除它。

`MainWindow` 在 mount 与每次 focus 时都先发起 intent 检查，不等待提示词 store 加载；检查采用 single-flight 加一次排队重查，避免并发 focus 丢失请求。收到 `manage-sticky` 后，若无冲突就幂等打开既有 `StickyManagerDialog`；若已有编辑、快捷面板、运行信息、分类管理、导入文件选择/预览等工作，则保留现有界面并排队，在阻塞界面关闭后打开。对话框已经打开时重复意图不叠加第二层；对话框须能接收稍后完成的置顶提示词 hydration。该机制不宣称或实现持久化导航状态。

既有 `set_pinned` 命令负责置顶/取消置顶并保持向后兼容（以前无 `pin_order` 的调用不能出现两个不同真值源）。不要两边分别维护一套 pin 状态 API。管理排序、取消置顶、编辑删除后，Rust 发轻量 `prompts-changed` 事件；`main` 和 `sticky` 当前监听它并重新查询 SQLite，事件只传变更类型和 ID，不广播正文。`quick` 同样监听该事件并刷新。

`sticky` 直接按 `list_sticky_prompts` 的 `pin_order` 顺序展示全部常用项。主工作台不额外截取或展示“前三条”置顶面板，复制次数不会改变手工顺序。

### 17.4 复制与模板复用

```text
sticky row click(id)
  ├─ retrieve full prompt(id) from SQLite
  ├─ no {{variables}} → Tauri clipboard.writeText(fullBody)
  │      ├─ success → record_successful_copy → toast/check; sticky stays open
  │      └─ fail → error banner; no count change; sticky stays open
  └─ has {{variables}} → open sticky variable form
            ├─ incomplete → no write clipboard
            └─ completed → literal replacement → clipboard.writeText → count
```

点击便签会使 App 获得焦点，用户粘贴时通常仍需要点击目标 AI 输入框并在 macOS 手工按 `⌘V`、Windows 手工按 `Ctrl+V`；不要为“恢复外部 App 焦点”或“自动粘贴”引入 AppleScript/Accessibility、Windows SendInput/UI Automation、键盘模拟或远程代理。

### 17.5 测试与发布门槛

- Rust：0/1/5 置顶、添加第 6 条、重复置顶、删除中间位置、重排并发、rollback、migration 001→002、旧版 >5 条迁移保留正文；密度默认值/白名单/原生尺寸回滚；intent 的非破坏 peek、匹配/过期 ack、转换失败回滚与固定锁顺序。
- Vue：两档都支持滚动、舒适/精简行内容差异、目标态按钮文案/图标、设置就绪保护、空列表引导、超长标题截断、模板入口、成功/失败 Toast、读屏名称；排序 intent 在主窗口直接打开或模态安全排队，并兼容置顶数据稍后加载；ack 响应丢失后在下一次 focus 重试 peek，覆盖同一信封幂等重开/重 ack 与槽位已空两种结果。
- macOS / Windows 原生：两平台分别验证窗口独立于 main、关闭 main 不杀 sticky、420×695 / 340×270 精确切换且不可任意缩放、密度跨重启恢复、置顶开关，以及 Safari/VS Code 或 Edge/VS Code 的手工粘贴。AT-23 的逻辑坐标、`workArea` 夹紧、显式主屏回退与多屏断开恢复当前为 P1 实现差距；未测平台分别记为 `UNVERIFIED_MACOS_RUNTIME` / `UNVERIFIED_WINDOWS_RUNTIME`，不得 PASS。
- 录制/截图可遮挡个人提示词正文。HTML 原型只能证明视觉与 JS 模拟，不能代替上述系统级验收。

参考官方 API（访问/版本核验日期以实施当天为准）：
- https://v2.tauri.app/reference/javascript/api/namespacewindow/ （`setAlwaysOnTop`、`startDragging`、`onMoved`、`hide/show`）
- https://v2.tauri.app/learn/window-customization/ （自定义装饰与拖动权限）
- https://v2.tauri.app/plugin/window-state/ （可选的窗口状态恢复插件）

## 18. Skill Hub Phase 0 + A1 增量架构

本节把 [`skill-hub/source/PromptDock_Skill_Hub_Technical_Design.md`](skill-hub/source/PromptDock_Skill_Hub_Technical_Design.md) 收敛到当前仓库和 A1 停止线。来源设计中的 Agent、Link/Sync、usage、task、provider、MCP/CLI 和 evaluation 只保留为后续门禁，不是本节授权的代码范围。

### 18.1 同应用、同数据库、分离业务模块

```text
Vue main window
├─ 既有 prompts / quick / sticky feature
└─ features/skill-hub/          # 独立 types/api/store/components/page
          │ typed invoke + typed events
          ▼
Rust Tauri process
├─ 既有 commands/services/repositories
└─ skill_hub/
   ├─ commands                  # 白名单 DTO，不接受任意 SQL/路径
   ├─ domain                    # library/skill/revision/file/status
   ├─ repositories              # 仅 sh_* 参数化 SQL
   ├─ services                  # validate/scan/hash/preview
   ├─ security                  # canonical containment/limits
   └─ tests
          │
          ├─ 同一个 SqlitePool ─ app_data_dir/promptdock.sqlite3
          └─ 用户选择的中央 Skill 根目录（内容事实源）
```

- 不启动 Node/Python/HTTP/WebSocket 服务，不创建第二个 SQLite 文件。A1 复用既有 `AppState` 的同一个 `SqlitePool`，当前 `max_connections(1)`；耗时文件遍历和哈希必须在持有数据库事务/连接之外完成，最终短事务提交索引，避免自锁和长时间阻塞 Prompt 命令。
- Prompt 正文、分类、计数和设置继续由既有表管理；Skill 的 `SKILL.md`/随附文件由中央目录管理。SQLite 不存一份可编辑正文副本，只保存选择路径、identity、metadata、manifest/hash、revision、状态和操作事实。
- 前端 skill-hub store 只作 UI 缓存。刷新失败继续保留最后成功快照；不得使用 `localStorage` 或内存演示对象作为恢复来源。

### 18.2 migration `0004` 与 A1 表

只新增 `src-tauri/migrations/0004_skill_hub_core.sql`，让 SQLx 在现有 `0001_init.sql`、`0002_sticky_mode.sql`、`0003_daily_copy_stats.sql` 后执行。不得编辑前三个 migration（会破坏 SQLx checksum），不得删除/重建打不开的用户库。

| 表 | A1 必要字段/关系 | 用途和关键约束 |
|---|---|---|
| `sh_libraries` | id, display_path, canonical_path, identity, active, status, error_code/message, validated_at, last_successful_scan_at, timestamps | 单一活动库；canonical/identity 唯一；失败仍保留配置与最近成功时间。 |
| `sh_skills` | id, library_id, folder, name, description, metadata_json, current_revision_id, status, error_code/message, first_seen_at, last_seen_at | `library_id + folder` 唯一；同 name 的不同 folder 标记冲突，不合并；missing/invalid 保留记录。 |
| `sh_skill_revisions` | id, skill_id, manifest_hash, manifest_json, frontmatter_json, origin, created_at | 不可变；`skill_id + manifest_hash` 唯一；A1 origin 为 external/scan，只有稳定且变化的 manifest 才新增。 |
| `sh_skill_files` | revision_id, relative_path, sha256, size_bytes, executable, kind, previewable | `revision_id + relative_path` 唯一；相对路径规范化，不允许 `..`/绝对路径。 |
| `sh_operation_jobs` | id, kind, state, input_hash, idempotency_key, started_at, finished_at, safe_summary | 记录选择/扫描的本地操作状态；不存正文、密钥或未脱敏错误。 |
| `sh_operation_logs` | id, job_id, sequence, code, safe_detail, occurred_at | 本地、可排序、脱敏的诊断日志；不是 usage 事件。 |

所有 JSON 在 Rust 反序列化/结构校验成功后才能写入。使用 UTC epoch milliseconds，UI 再按本地时区展示。`sh_*` 不对 Prompt 表添加外键，也不改变已有表语义。

升级测试必须至少覆盖：从真实 `0001..0003` 数据库执行 `0004` 后 Prompt/Category/app_settings/daily stats/pin_order/_sqlx_migrations 保持；重复启动不重复建表/种数据；人为制造 migration 失败时原数据库文件和旧记录仍在。A1 migration 不插入任何 library/skill/revision/file/job/log 演示行。

### 18.3 目录选择、身份和读取边界

目录只能来自用户显式选择。Rust 收到路径后必须按顺序检查：路径存在 → 是目录 → 可读 → canonicalize → 取得平台 identity → 保存 display/canonical path。macOS/Unix 使用稳定设备/文件身份组合；Windows 使用 canonical 路径与可获得的文件 identity。前端传入的绝对路径不是授权本身。

所有后续读取都从数据库中的活动 library 身份开始，并使用路径组件检查 `candidate.strip_prefix(canonical_root)`；禁止字符串 `starts_with`。预览只接收 `skill_id + indexed relative_path`，先查当前 revision manifest，再在授权根下构造路径、重新 canonicalize/containment，并可复核 hash；拒绝任意绝对路径、`..`、未索引文件和状态过期读取。

A1 采用保守链接策略：

- 根目录、一级 Skill 目录或 Skill 内文件/目录如果是 symlink/reparse point，不跟随；越界返回 `PATH_ESCAPE`，破损返回 `ENTRY_MISSING`，其余返回 `SYMLINK_UNSUPPORTED`。循环必须有界失败，不能无限遍历。
- 不读取中央库外内容，不默认进入 `.git`、私有 staging/backups 或隐藏工具目录；实现使用显式排除规则并在 manifest/操作结果中说明。
- 不执行可执行位文件、shell、Python、Node、HTML/JS 或 frontmatter；不抓取 URL，不探测连通性，不下载依赖，不读取 API Key。
- 权限变化、目录移动或 identity 改变不能当作空目录；保留最近成功索引并进入 missing/permission/root unverified 状态。

### 18.4 scanner、frontmatter、hash 与稳定性

扫描只枚举 library root 的一级目录。每个候选读取 `SKILL.md`：要求 `---` YAML frontmatter、非空字符串 `name` 与 `description`；用受限 YAML 数据模型解析，未知字段转换并保留为 JSON，拒绝可执行类型/标签构造。正文和其他文件只作为 bytes/纯文本预览，不运行内容。

每个 Skill 递归枚举受控文件，按 `/` 规范化相对路径排序，计算每个文件 SHA-256。manifest 至少包含路径、hash、size、kind、executable/previewable；再序列化为确定性格式计算 `manifest_hash`，mtime/size 只能作为快速提示，不能证明内容相同。

默认 A1 安全限额：

| 限额 | 值 | 错误 |
|---|---:|---|
| 单个可预览 UTF-8 文本 | 1 MiB | `FILE_TOO_LARGE` 或 `PREVIEW_UNAVAILABLE` |
| 单个文件 | 10 MiB | `FILE_TOO_LARGE` |
| 每个 Skill 文件数 | 5000 | `FILE_LIMIT_EXCEEDED` |
| 每个 Skill 总字节 | 100 MiB | `FILE_LIMIT_EXCEEDED` |

一次候选扫描需要两次稳定读取/manifest 核对；不一致则退避并有限重试，达到上限后返回 `CONTENT_UPDATING`。只有完整、稳定 manifest 才在短事务中 upsert skill/file 并追加 revision；hash 未变化只更新时间/状态，不新增 revision。扫描错误或部分候选失败不能清空上次成功 revision。已经消失的已知 folder 标记 missing；不硬删除 history。

手工扫描至少生成 job/log，并在完成后发事件。A1 不要求长期 watcher；如以后加入 watcher，它只发送“目录脏”信号，最终仍必须走相同稳定扫描服务。

### 18.5 typed IPC、错误与事件

A1 使用独立且窄的 command；名称可以在实现时按现有 snake_case 规范确定，但必须覆盖且只覆盖以下能力：

| command 能力 | 入参 | 返回 |
|---|---|---|
| get/configure library | 无或 `{path}` | 当前已验证库、状态和安全错误 |
| scan library | 无 | job/result：有效、无效、冲突、missing、unchanged/changed 数量 |
| list skills | 类型化 query（关键词/状态） | 真实 summary 列表，不返回任意 SQL |
| get skill | `{skillId}` | metadata、current revision、revision 列表 |
| preview indexed file | `{skillId, relativePath}` | 纯文本/不可预览状态；拒绝任意路径 |

前端必须使用显式 TypeScript DTO 包装 `invoke`，Rust command 不接受 SQL、任意读根、可信 actor 或动态命令名。错误 payload 至少为 `{code,message,retryable?,operationId?,safeDetails?}`；稳定码包括：

`ROOT_UNVERIFIED`、`PATH_ESCAPE`、`ENTRY_MISSING`、`SKILL_INVALID`、`SKILL_NAME_CONFLICT`、`CONTENT_UPDATING`、`FILE_TOO_LARGE`、`FILE_LIMIT_EXCEEDED`、`PERMISSION_DENIED`、`SYMLINK_UNSUPPORTED`、`PREVIEW_UNAVAILABLE`、`NOT_FOUND`、`DATABASE_ERROR`。

错误消息不得泄露文件正文、环境变量或不必要的绝对敏感路径。目录不存在、无权限、合法空目录、未配置分别映射，不能归一成空数组。

成功配置或扫描后，Rust 向当前应用窗口发轻量 `skill-hub:changed` 事件，只带变更类型、library/job/skill ID 等，不广播文件正文。事件可能丢失；前端恢复焦点或手工刷新仍通过 command 重查 SQLite，不能凭事件推断提交成功。跨窗口 Prompt 的 `prompts-changed` 保持原契约。

### 18.6 clipboard、backup 与原能力隔离

- 复制已验证 library path 直接调用系统 clipboard `writeText(path)`。它不是“使用 Prompt”，不得调用 `record_successful_copy`、修改 daily stats 或写 usage 事件；失败返回可见错误并保留只读可选择路径。
- 既有 JSON backup v2 的 schema 和导入/替换含义保持 Prompt/Category 领域。A1 明确**不**把外部 Skill 文件或可重建 `sh_*` registry index 混入该 JSON，也不悄悄改变 backup 版本。
- `commit_import_backup` 的 replace 替换 Prompt、Category 及相应的工作台历史和关联，V3 还原术语与规则；不得 `DROP`/`DELETE sh_*`、更改中央目录或删除 Skill 文件。后续 A2 如提供 Skill Hub 备份/导入，必须设计独立格式、preview/commit/rollback 和用户确认。
- Skill Hub 扫描失败不能影响 Prompt CRUD、复制、quick、sticky 或 backup；Prompt replace 失败也不能损坏 `sh_*` 索引。

### 18.7 后续架构门禁

本节只实现 A1。下列结构即使出现在来源技术设计中也不得提前落地：A2 import/snapshot/apply；A3 agents/capabilities/workspaces；A4 physical/logical deployments、Link/Sync/journal/recovery；B usage sources/coverage/events/query；C task/grant/artifact/approval/MCP/CLI；D provider/profile/secret/model executor；E skill-up/evaluation tables和执行器。

后续每阶段必须新增前向 migration、独立分支、数据恢复测试和明确授权。D 默认关闭，密钥进系统安全存储；C/D/E 的执行和文件写入均不得绕过候选、审批、基线及权限门禁。A1 测试不能使用联网、真实 Agent、模型或 skill-up 作为通过前提。

