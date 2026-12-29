use std::{
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};

use promptdock_lib::db::Database;
use serde_json::{Value, json};
use tempfile::tempdir;

fn cli(path: &Path, args: &[&str], input: Option<Value>) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_promptdock-cli"))
        .arg("--db")
        .arg(path)
        .arg("glossary")
        .args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Some(input) = input {
        child
            .stdin
            .take()
            .unwrap()
            .write_all(&serde_json::to_vec(&input).unwrap())
            .unwrap();
    }
    child.wait_with_output().unwrap()
}

fn success(output: Output) -> Value {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn error(output: Output) -> Value {
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    serde_json::from_slice(&output.stderr).unwrap()
}

fn term(name: &str) -> Value {
    json!({
        "name": name, "role": "设计", "en": "Example",
        "def": "保留的定义", "line": "初始例句", "keys": "鼠标移进去没感觉"
    })
}

#[tokio::test]
async fn cli_shares_catalog_batches_deduplicates_and_updates_by_id() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("promptdock.sqlite3");
    let database = Database::connect_path(&path).await.unwrap();

    let english = success(cli(
        &path,
        &["search", "Optical Alignment", "--role", "设计"],
        None,
    ));
    assert_eq!(
        english["items"][0]["id"],
        "builtin-design-optical-alignment"
    );

    let added = success(cli(
        &path,
        &["add", "--file", "-"],
        Some(json!([term("光学对齐"), term("ＵＩ 验收"), term("UI验收")])),
    ));
    let id = added["added"][0]["id"].as_str().unwrap();
    assert_eq!(added["added"].as_array().unwrap().len(), 1);
    assert_eq!(
        added["skipped"][0]["existingId"],
        "builtin-design-optical-alignment"
    );
    assert_eq!(added["skipped"][1]["existingId"], id);
    let found = success(cli(
        &path,
        &["search", "鼠标移进去没感觉", "--role", "设计"],
        None,
    ));
    assert_eq!(found["items"][0]["id"], id);

    let patched = success(cli(
        &path,
        &["update", id, "--file", "-"],
        Some(json!({
            "line": "修改例句",
            "fav": true
        })),
    ));
    let mut expected = added["added"][0].clone();
    expected["line"] = json!("修改例句");
    expected["fav"] = json!(true);
    assert_eq!(patched["term"], expected);

    let conflict = error(cli(
        &path,
        &["update", id, "--file", "-"],
        Some(json!({"name":" 光学对齐 "})),
    ));
    assert_eq!(conflict["code"], "CONFLICT");
    let missing = error(cli(
        &path,
        &["update", "missing-id", "--file", "-"],
        Some(json!({"line":"缺项"})),
    ));
    assert_eq!(missing["code"], "NOT_FOUND");
    let forbidden = error(cli(
        &path,
        &["update", id, "--file", "-"],
        Some(json!({"id":"new-id"})),
    ));
    assert_eq!(forbidden["code"], "VALIDATION_ERROR");

    let built_in = success(cli(
        &path,
        &["update", "builtin-design-keyboard-focus", "--file", "-"],
        Some(json!({"line":"可保存的内置词覆盖"})),
    ));
    assert_eq!(built_in["term"]["id"], "builtin-design-keyboard-focus");

    let mut connection = database.pool().acquire().await.unwrap();
    let records = promptdock_lib::glossary::terms(&mut connection)
        .await
        .unwrap();
    assert_eq!(records.len(), 2);
    assert_eq!(serde_json::to_value(&records[0]).unwrap(), expected);
    assert_eq!(records[1].line, "可保存的内置词覆盖");
}

#[tokio::test]
async fn cli_rejects_missing_db_and_never_commits_half_a_batch() {
    let dir = tempdir().unwrap();
    let missing = dir.path().join("does-not-exist.sqlite3");
    assert_eq!(
        error(cli(&missing, &["search"], None))["code"],
        "VALIDATION_ERROR"
    );
    assert!(!missing.exists());
    let path = dir.path().join("promptdock.sqlite3");
    let database = Database::connect_path(&path).await.unwrap();
    let invalid = error(cli(
        &path,
        &["add", "--file", "-"],
        Some(json!([
            term("有效的第一条"), {"name":"第二条缺少释义","role":"设计","line":"例句"}
        ])),
    ));
    assert_eq!(invalid["code"], "VALIDATION_ERROR");
    sqlx::query("CREATE TRIGGER reject_test_term BEFORE INSERT ON glossary WHEN json_extract(NEW.entry,'$.name') = '触发失败' BEGIN SELECT RAISE(ABORT,'synthetic test'); END")
        .execute(database.pool()).await.unwrap();
    let failed = error(cli(
        &path,
        &["add", "--file", "-"],
        Some(json!([term("有效的第一条"), term("触发失败")])),
    ));
    assert_eq!(failed["code"], "DATABASE_ERROR");
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM glossary")
        .fetch_one(database.pool())
        .await
        .unwrap();
    assert_eq!(count, 0);
}

#[tokio::test]
async fn concurrent_glossary_batches_only_insert_one_same_name() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("promptdock.sqlite3");
    let database = Database::connect_path(&path).await.unwrap();
    let left = path.clone();
    let right = path.clone();
    let (one, two) = tokio::join!(
        tokio::task::spawn_blocking(move || success(cli(
            &left,
            &["add", "--file", "-"],
            Some(json!([term("同时新增")]))
        ))),
        tokio::task::spawn_blocking(move || success(cli(
            &right,
            &["add", "--file", "-"],
            Some(json!([term("同时新增")]))
        ))),
    );
    let results = [one.unwrap(), two.unwrap()];
    assert_eq!(
        results
            .iter()
            .map(|result| result["added"].as_array().unwrap().len())
            .sum::<usize>(),
        1
    );
    assert_eq!(
        results
            .iter()
            .map(|result| result["skipped"].as_array().unwrap().len())
            .sum::<usize>(),
        1
    );

    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM glossary")
        .fetch_one(database.pool())
        .await
        .unwrap();
    assert_eq!(count, 1);
}
