use std::{
    fs::File,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

use promptdock_lib::{
    db::open_existing_glossary,
    domain::errors::{AppError, ErrorPayload},
    glossary::{self, NewTerm, TermPatch},
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

const MAX_INPUT_BYTES: u64 = 8 * 1024 * 1024;
const HELP: &str = "PromptDock CLI

Usage:
  promptdock-cli [--db PATH] glossary search [QUERY] [--role ROLE]
  promptdock-cli [--db PATH] glossary add --file PATH
  promptdock-cli [--db PATH] glossary update ID --file PATH

Search accepts Chinese, English, and colloquial text. Omit QUERY to list terms.
Roles: 后端, 前端, 设计, 产品.
Add reads a JSON array. Update reads a JSON object with the fields to change.
Use --file - to read UTF-8 JSON from stdin. Success and errors are emitted as JSON.
By default, commands share the existing database for com.promptdock.local.
";

enum Command<'a> {
    Search {
        query: &'a str,
        role: Option<&'a str>,
    },
    Add(&'a str),
    Update {
        id: &'a str,
        file: &'a str,
    },
}

fn invalid_usage() -> AppError {
    AppError::Validation("参数无效。运行 promptdock-cli --help 查看用法".into())
}

fn parse<'a>(args: &[&'a str]) -> Result<(Option<PathBuf>, Command<'a>), AppError> {
    let (path, args) = match args {
        ["--db", path, rest @ ..] if !path.is_empty() => (Some(PathBuf::from(path)), rest),
        _ => (None, args),
    };
    let command = match args {
        ["glossary", "search"] => Command::Search {
            query: "",
            role: None,
        },
        ["glossary", "search", "--role", role] => Command::Search {
            query: "",
            role: Some(role),
        },
        ["glossary", "search", query] if !query.starts_with("--") => {
            Command::Search { query, role: None }
        }
        ["glossary", "search", query, "--role", role] if !query.starts_with("--") => {
            Command::Search {
                query,
                role: Some(role),
            }
        }
        ["glossary", "add", "--file", file] => Command::Add(file),
        ["glossary", "update", id, "--file", file] if !id.starts_with("--") => {
            Command::Update { id, file }
        }
        _ => return Err(invalid_usage()),
    };
    Ok((path, command))
}

fn default_database() -> Result<PathBuf, AppError> {
    Ok(dirs::data_dir()
        .ok_or_else(|| AppError::Native("无法确定 PromptDock 数据目录，请用 --db 指定".into()))?
        .join("com.promptdock.local")
        .join("promptdock.sqlite3"))
}

fn input<T: DeserializeOwned>(path: &str) -> Result<T, AppError> {
    let reader: Box<dyn Read> = match path {
        "-" => Box::new(io::stdin().lock()),
        path => Box::new(File::open(Path::new(path))?),
    };
    let mut bytes = Vec::new();
    reader.take(MAX_INPUT_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_INPUT_BYTES {
        return Err(AppError::Validation("输入 JSON 超过 8 MiB".into()));
    }
    serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes)).map_err(|error| {
        AppError::Validation(format!(
            "JSON 第 {} 行第 {} 列格式或字段无效",
            error.line(),
            error.column()
        ))
    })
}

async fn execute(path: PathBuf, command: Command<'_>) -> Result<Value, AppError> {
    match command {
        Command::Search { query, role } => {
            let mut connection = open_existing_glossary(&path, true).await?;
            let items = glossary::search(&mut connection, query, role).await?;
            Ok(json!({ "total": items.len(), "items": items }))
        }
        Command::Add(file) => {
            let input: Vec<NewTerm> = input(file)?;
            let mut connection = open_existing_glossary(&path, false).await?;
            Ok(serde_json::to_value(
                glossary::add_batch(&mut connection, input).await?,
            )?)
        }
        Command::Update { id, file } => {
            let patch: TermPatch = input(file)?;
            let mut connection = open_existing_glossary(&path, false).await?;
            Ok(json!({ "term": glossary::update(&mut connection, id, patch).await? }))
        }
    }
}

async fn run() -> Result<(), AppError> {
    let arguments = std::env::args_os()
        .skip(1)
        .map(|argument| argument.into_string().map_err(|_| invalid_usage()))
        .collect::<Result<Vec<_>, _>>()?;
    let args: Vec<_> = arguments.iter().map(String::as_str).collect();
    let mut stdout = io::stdout().lock();
    if matches!(
        args.as_slice(),
        [] | ["--help"] | ["-h"] | ["glossary", "--help"]
    ) {
        write!(stdout, "{HELP}")?;
        return Ok(());
    }
    if args == ["--version"] {
        writeln!(stdout, "promptdock-cli {}", env!("CARGO_PKG_VERSION"))?;
        return Ok(());
    }
    let (path, command) = parse(&args)?;
    let path = match path {
        Some(path) => path,
        None => default_database()?,
    };
    let output = execute(path, command).await?;
    serde_json::to_writer(&mut stdout, &output)?;
    stdout.write_all(b"\n")?;
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let code = if matches!(error, AppError::Validation(_)) {
                2
            } else {
                1
            };
            let mut stderr = io::stderr().lock();
            let _ = serde_json::to_writer(&mut stderr, &ErrorPayload::from(error));
            let _ = stderr.write_all(b"\n");
            ExitCode::from(code)
        }
    }
}
