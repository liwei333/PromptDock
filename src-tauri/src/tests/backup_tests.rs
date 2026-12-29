use serde_json::json;
use tempfile::tempdir;

use crate::{
    db::Database,
    domain::models::PromptInput,
    repositories::prompt_repo::PromptRepository,
    services::backup_service::{
        BackupCategory, BackupDocument, BackupPrompt, ImportMode, MAX_BACKUP_BYTES, commit_import,
        commit_replace_with_safety_backup, export_document, parse_backup_bytes,
        write_document_atomic,
    },
};

fn current_backup(prompts: serde_json::Value) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "app": "PromptDock",
        "version": 2,
        "exportedAt": "2026-10-13T12:00:00Z",
        "categories": [{
            "id": "10000000-0000-4000-8000-000000000006",
            "name": "通用效率",
            "icon": "sparkles",
            "color": "#6687AE",
            "sortOrder": 0,
            "createdAt": 1,
            "updatedAt": 1
        }],
        "prompts": prompts
    }))
    .expect("serialize fixture")
}

#[test]
fn current_backup_validates_without_changing_multiline_text() {
    let bytes = current_backup(json!([{
        "id": "20000000-0000-4000-8000-000000000001",
        "title": "备份测试",
        "description": "说明",
        "body": "第一行\n  第二行",
        "categoryId": "10000000-0000-4000-8000-000000000006",
        "tags": ["测试"],
        "isFavorite": true,
        "isPinned": true,
        "pinOrder": 1,
        "copyCount": 3,
        "lastCopiedAt": 123,
        "createdAt": 1,
        "updatedAt": 2
    }]));
    let parsed = parse_backup_bytes(&bytes).expect("valid current backup");
    assert_eq!(parsed.prompts[0].body, "第一行\n  第二行");
    assert_eq!(parsed.prompts[0].copy_count, 3);
}

#[test]
fn legacy_ids_are_mapped_to_stable_uuids() {
    let legacy = serde_json::to_vec(&json!({
        "app": "PromptDock",
        "version": 1,
        "categories": ["技术研发"],
        "prompts": [{
            "id": "demo-import-1",
            "title": "旧版",
            "body": "正文",
            "category": "技术研发",
            "tags": [],
            "favorite": false,
            "pinned": true,
            "uses": 2,
            "createdAt": 1,
            "updatedAt": 2,
            "lastUsed": null
        }]
    }))
    .expect("legacy fixture");
    let first = parse_backup_bytes(&legacy).expect("first parse");
    let second = parse_backup_bytes(&legacy).expect("second parse");
    assert_eq!(first.prompts[0].id, second.prompts[0].id);
    assert!(uuid::Uuid::parse_str(&first.prompts[0].id).is_ok());
}

#[test]
fn invalid_json_oversize_and_duplicate_ids_are_rejected() {
    assert_eq!(
        parse_backup_bytes(b"not-json")
            .expect_err("invalid JSON")
            .code(),
        "SERIALIZATION_ERROR"
    );
    assert_eq!(
        parse_backup_bytes(&vec![b' '; MAX_BACKUP_BYTES + 1])
            .expect_err("oversize")
            .code(),
        "VALIDATION_ERROR"
    );

    let prompt = json!({
        "id": "20000000-0000-4000-8000-000000000001",
        "title": "重复",
        "description": "",
        "body": "正文",
        "categoryId": "10000000-0000-4000-8000-000000000006",
        "tags": [],
        "isFavorite": false,
        "isPinned": false,
        "pinOrder": null,
        "copyCount": 0,
        "lastCopiedAt": null,
        "createdAt": 1,
        "updatedAt": 1
    });
    let duplicated = current_backup(json!([prompt.clone(), prompt]));
    assert_eq!(
        parse_backup_bytes(&duplicated)
            .expect_err("duplicate IDs")
            .code(),
        "CONFLICT"
    );
}

#[test]
fn more_than_ten_thousand_prompts_are_rejected() {
    let base = json!({
        "id": "placeholder",
        "title": "大量导入",
        "description": "",
        "body": "正文",
        "categoryId": "10000000-0000-4000-8000-000000000006",
        "tags": [],
        "isFavorite": false,
        "isPinned": false,
        "pinOrder": null,
        "copyCount": 0,
        "lastCopiedAt": null,
        "createdAt": 1,
        "updatedAt": 1
    });
    let prompts: Vec<_> = (0..10_001)
        .map(|index| {
            let mut prompt = base.clone();
            prompt["id"] = json!(uuid::Uuid::new_v4().to_string());
            prompt["title"] = json!(format!("提示词 {index}"));
            prompt
        })
        .collect();
    assert_eq!(
        parse_backup_bytes(&current_backup(json!(prompts)))
            .expect_err("item limit")
            .code(),
        "VALIDATION_ERROR"
    );
}

#[tokio::test]
async fn current_format_round_trip_preserves_all_prompt_fields() {
    let source_dir = tempdir().expect("source directory");
    let source = Database::connect_path(source_dir.path().join("source.sqlite3"))
        .await
        .expect("source database");
    let repository = PromptRepository::new(source.pool().clone());
    let created = repository
        .create(PromptInput {
            title: "完整往返".to_string(),
            description: "保留全部字段".to_string(),
            body: "第一行\n  第二行 {{变量}}".to_string(),
            category_id: "10000000-0000-4000-8000-000000000006".to_string(),
            tags: vec!["备份".to_string(), "Unicode".to_string()],
            is_favorite: true,
            is_pinned: true,
        })
        .await
        .expect("create prompt");
    repository
        .record_successful_copy(&created.id)
        .await
        .expect("record copy");

    let document = export_document(source.pool())
        .await
        .expect("export document");
    let backup_path = source_dir.path().join("roundtrip.json");
    write_document_atomic(&backup_path, &document).expect("atomic write");
    let parsed = parse_backup_bytes(&std::fs::read(&backup_path).expect("read backup"))
        .expect("parse exported backup");

    let target_dir = tempdir().expect("target directory");
    let target = Database::connect_path(target_dir.path().join("target.sqlite3"))
        .await
        .expect("target database");
    commit_import(target.pool(), &parsed, ImportMode::Replace)
        .await
        .expect("replace import");
    let restored = PromptRepository::new(target.pool().clone())
        .get(&created.id)
        .await
        .expect("restored prompt");
    assert_eq!(restored.title, created.title);
    assert_eq!(restored.description, created.description);
    assert_eq!(restored.body, created.body);
    assert_eq!(restored.tags, created.tags);
    assert_eq!(restored.is_favorite, created.is_favorite);
    assert_eq!(restored.is_pinned, created.is_pinned);
    assert_eq!(restored.pin_order, created.pin_order);
    assert_eq!(restored.copy_count, 1);
}

#[tokio::test]
async fn backup_import_preserves_all_pins_in_manual_order() {
    let directory = tempdir().expect("directory");
    let database = Database::connect_path(directory.path().join("restore.sqlite3"))
        .await
        .expect("database");
    let prompts: Vec<_> = (1..=7)
        .rev()
        .map(|index| {
            json!({
                "id": uuid::Uuid::new_v4().to_string(),
                "title": format!("置顶 {index}"),
                "description": "",
                "body": "正文",
                "categoryId": "10000000-0000-4000-8000-000000000006",
                "tags": [],
                "isFavorite": false,
                "isPinned": true,
                "pinOrder": if index == 7 { None } else { Some(index) },
                "copyCount": 0,
                "createdAt": 1,
                "updatedAt": 1
            })
        })
        .collect();
    let document = parse_backup_bytes(&current_backup(json!(prompts))).expect("parse seven pins");
    commit_import(database.pool(), &document, ImportMode::Replace)
        .await
        .expect("restore all pins");
    let exported = export_document(database.pool()).await.expect("export pins");
    let serialized = serde_json::to_vec(&exported).expect("serialize pins");
    let parsed = parse_backup_bytes(&serialized).expect("validate exported pins");
    assert_eq!(parsed.prompts.len(), 7);

    let repository = PromptRepository::new(database.pool().clone());
    let pins = repository.list_sticky().await.expect("list restored pins");
    assert_eq!(
        pins.into_iter().map(|pin| pin.title).collect::<Vec<_>>(),
        (1..=7)
            .map(|index| format!("置顶 {index}"))
            .collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn failed_import_rolls_back_categories_and_prompts() {
    let directory = tempdir().expect("directory");
    let database = Database::connect_path(directory.path().join("rollback.sqlite3"))
        .await
        .expect("database");
    let category_id = uuid::Uuid::new_v4().to_string();
    let document = BackupDocument {
        app: "PromptDock".to_string(),
        version: 2,
        workspace: None,
        exported_at: "2026-10-13T12:00:00Z".to_string(),
        categories: vec![BackupCategory {
            id: category_id.clone(),
            name: "事务回滚".to_string(),
            icon: "folder".to_string(),
            color: "#000000".to_string(),
            sort_order: 99,
            created_at: 1,
            updated_at: 1,
        }],
        prompts: vec![BackupPrompt {
            id: uuid::Uuid::new_v4().to_string(),
            title: "无效正文".to_string(),
            description: "".to_string(),
            body: "".to_string(),
            category_id,
            tags: vec![],
            is_favorite: false,
            is_pinned: false,
            pin_order: None,
            copy_count: 0,
            last_copied_at: None,
            created_at: 1,
            updated_at: 1,
        }],
    };
    commit_import(database.pool(), &document, ImportMode::Merge)
        .await
        .expect_err("prompt constraint fails");
    let category_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM categories WHERE name = '事务回滚'")
            .fetch_one(database.pool())
            .await
            .expect("count rolled-back category");
    assert_eq!(category_count, 0);
}

#[tokio::test]
async fn replace_aborts_without_changes_when_safety_backup_cannot_be_written() {
    let directory = tempdir().expect("directory");
    let database = Database::connect_path(directory.path().join("safety.sqlite3"))
        .await
        .expect("database");
    let repository = PromptRepository::new(database.pool().clone());
    let original = repository
        .create(PromptInput {
            title: "必须保留".to_string(),
            description: "".to_string(),
            body: "安全备份失败时不能清库".to_string(),
            category_id: "10000000-0000-4000-8000-000000000006".to_string(),
            tags: vec![],
            is_favorite: false,
            is_pinned: false,
        })
        .await
        .expect("original prompt");
    let replacement = export_document(database.pool()).await.expect("replacement");
    let impossible_path = directory.path().join("destination-is-a-directory");
    std::fs::create_dir(&impossible_path).expect("create conflicting directory");

    commit_replace_with_safety_backup(database.pool(), &replacement, &impossible_path)
        .await
        .expect_err("safety backup failure aborts replace");
    assert_eq!(
        repository
            .get(&original.id)
            .await
            .expect("original remains")
            .body,
        "安全备份失败时不能清库"
    );
}

#[tokio::test]
async fn workspace_history_is_atomic_local_and_idempotent_across_roundtrips() {
    use crate::workspace::{self, Term};
    use chrono::{Local, TimeZone};
    let dir = tempdir().unwrap();
    let db = Database::connect_path(dir.path().join("source.sqlite3"))
        .await
        .unwrap();
    let pool = db.pool();
    let repo = PromptRepository::new(pool.clone());
    let legacy = include_bytes!("../../../docs/product/reference/sample_import_v1.json");
    let old = parse_backup_bytes(legacy).unwrap();
    commit_import(pool, &old, ImportMode::Merge).await.unwrap();
    let p = &old.prompts[0];
    assert_eq!(repo.get(&p.id).await.unwrap().copy_count, p.copy_count);
    let t = Local
        .with_ymd_and_hms(2026, 1, 31, 23, 59, 59)
        .single()
        .unwrap();
    let next = t + chrono::Duration::seconds(1);
    sqlx::query("INSERT INTO daily_copy_stats VALUES('2026-01-31',9)")
        .execute(pool)
        .await
        .unwrap();
    for source in ["main", "main", "quick"] {
        repo.record_at(&p.id, source, t).await.unwrap();
    }
    repo.record_at(&p.id, "sticky", next).await.unwrap();
    assert!(repo.record_at(&p.id, "invalid-source", next).await.is_err());
    let term = Term {
        id: "builtin-0".into(),
        name: "乐观锁".into(),
        en: "Optimistic locking".into(),
        role: "后端".into(),
        keys: "同时修改".into(),
        def: "概念".into(),
        diff: "边界".into(),
        line: "我的例句".into(),
        fav: true,
    };
    let mut tx = pool.begin().await.unwrap();
    workspace::store_term(&mut tx, &term).await.unwrap();
    workspace::change_rule(&mut tx, &p.id, "检查边界", true)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let data = export_document(pool).await.unwrap();
    let bytes = serde_json::to_vec(&data).unwrap();
    let parsed = parse_backup_bytes(&bytes).unwrap();
    let w = parsed.workspace.as_ref().unwrap();
    assert_eq!(w.history.events.len(), 4);
    assert_eq!(w.history.events[0].source, "sticky");
    assert_eq!(
        w.history.daily,
        [
            ("2026-01-31".to_string(), 12),
            ("2026-02-01".to_string(), 1)
        ]
    );
    assert_eq!(w.terms, [term]);
    assert_eq!(w.links, [(p.id.clone(), "检查边界".to_string())]);
    assert_eq!(repo.get(&p.id).await.unwrap().copy_count, p.copy_count + 4);
    let fields: Vec<String> =
        sqlx::query_scalar("SELECT name FROM pragma_table_info('copy_events')")
            .fetch_all(pool)
            .await
            .unwrap();
    assert_eq!(
        fields,
        ["id", "prompt_id", "copied_at", "copy_date", "source"]
    );
    let target = Database::connect_path(dir.path().join("target.sqlite3"))
        .await
        .unwrap();
    let pool = target.pool();
    for mode in [
        ImportMode::Merge,
        ImportMode::Merge,
        ImportMode::Replace,
        ImportMode::Merge,
    ] {
        commit_import(pool, &parsed, mode).await.unwrap();
        let restored = export_document(pool).await.unwrap();
        assert_eq!(restored.workspace, data.workspace);
        assert_eq!(
            serde_json::to_value(restored.prompts).unwrap(),
            serde_json::to_value(&parsed.prompts).unwrap()
        );
    }
    let second = PromptRepository::new(pool.clone());
    second.record_at(&p.id, "quick", next).await.unwrap();
    repo.record_at(&p.id, "main", next).await.unwrap();
    let other = export_document(db.pool()).await.unwrap();
    for _ in 0..2 {
        commit_import(pool, &other, ImportMode::Merge)
            .await
            .unwrap();
    }
    let after = export_document(pool).await.unwrap().workspace.unwrap();
    assert_eq!(after.history.events.len(), 6);
    assert_eq!(after.history.daily[1].1, 3);
    assert_eq!(
        second.get(&p.id).await.unwrap().copy_count,
        p.copy_count + 6
    );
    let mut broken = parsed.clone();
    broken.workspace.as_mut().unwrap().history.daily.clear();
    assert!(parse_backup_bytes(&serde_json::to_vec(&broken).unwrap()).is_err());
}
