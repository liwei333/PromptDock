# PromptDock 术语命令行

`promptdock-cli` 可以搜索术语、批量新增以及按 ID 修改部分字段。它读取桌面应用使用的 SQLite 库，也可通过 `--db` 指定一个已有的隔离库。

## 找到命令

macOS 应用包包含 `Contents/MacOS/promptdock-cli`。把 PromptDock 装在「应用程序」时，可以用下面的路径。也可运行交付的独立可执行文件。

```sh
"/Applications/PromptDock.app/Contents/MacOS/promptdock-cli" --help
```

从源码构建可使用 `cargo build --manifest-path src-tauri/Cargo.toml --locked --bin promptdock-cli`。产物在 `src-tauri/target/debug/`。Windows 的命令文件扩展名为 `.exe`。

## 搜索

```sh
promptdock-cli glossary search 'Optical Alignment' --role 设计
promptdock-cli glossary search '加载后页面跳一下' --role 设计
promptdock-cli glossary search --role 设计
```

`--role` 可取 `后端`、`前端`、`设计`、`产品`。返回 JSON 对象 `total` 和 `items`，其中每个词条都含有稳定的 `id`。搜索包含内置词、自建词及已保存的内置词修改。名称、英文、关键词和例句都可被搜索。

## 批量新增

下例通过标准输入传入一个 JSON 数组。要读取文件，可把 `-` 换成 JSON 文件路径。

```sh
promptdock-cli glossary add --file - <<'JSON'
[
  {
    "role": "设计",
    "name": "焦点陷阱",
    "en": "Focus Trap",
    "keys": "Tab 跑到弹窗外",
    "def": "模态对话框打开时，将键盘焦点限制在框内。",
    "diff": "焦点陷阱管理打开期间的导航，焦点恢复决定关闭后回到哪里。",
    "line": "用 Tab 和 Shift+Tab 检查焦点在模态框内循环，关闭后回到触发按钮。"
  }
]
JSON
```

必填字段为 `role`、`name`、`def`、`line`，其余可省略。应用为新词生成 ID。按分类比较规范化条目名，忽略空白和大小写，兼容全角与半角差异。已有同名词与同批重复词都跳过，重复导入不会覆盖原内容。返回 `added` 和 `skipped`，跳过项带 `existingId`。任何一条数据格式或必填字段无效，整批都不会写入。

## 按 ID 修改

把 `<术语 ID>` 换成搜索或新增结果里的 ID。这里仅修改例句。

```sh
printf '%s\n' '{"line":"关闭模态框后，将焦点还给打开它的按钮。"}' |
  promptdock-cli glossary update '<术语 ID>' --file -
```

可修改 `role`、`name`、`en`、`keys`、`def`、`diff`、`line`、`fav`。未提供的字段保留。不能修改 ID，改名或改分类遇到同名会返回冲突。修改内置词会保存为该 ID 的本地覆盖。成功返回 `term`。命令不提供删除操作。

## 数据与桌面同步

正常情况下不传 `--db`，命令使用应用标识 `com.promptdock.local` 对应的 `promptdock.sqlite3`。默认在 macOS 的 `~/Library/Application Support/com.promptdock.local/` 或 Windows 的 `%APPDATA%\com.promptdock.local\`。CLI 不创建数据库，也不执行迁移。若现有库尚未升级到 V2，请先打开桌面应用完成升级。

主窗口的术语页会在打开、窗口重新获焦及页面保持打开期间重新读取词库。便签在打开术语分类或重新获焦时读取。已在用的旧桌面版可离开术语页再返回。此 CLI 使用本地 Rust 和 SQLite，没有后台服务。

所有成功结果写到标准输出。错误以含 `code` 和 `message` 的 JSON 写到标准错误，进程返回非零。参数或输入无效返回 2，查无记录、冲突或数据库等错误返回 1。JSON 输入最大为 8 MiB。

隔离库示例

```sh
promptdock-cli --db /absolute/path/to/test.sqlite3 glossary search --role 设计
```
