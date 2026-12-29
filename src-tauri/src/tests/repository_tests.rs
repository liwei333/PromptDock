use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use tempfile::tempdir;
use uuid::Uuid;

use crate::db::Database;
use crate::{
    domain::models::{PromptInput, PromptQuery, PromptSort, PromptView},
    repositories::{
        category_repo::CategoryRepository, prompt_repo::PromptRepository,
        settings_repo::SettingsRepository,
    },
};

const GENERAL_CATEGORY_ID: &str = "10000000-0000-4000-8000-000000000006";

fn prompt_input(title: &str, body: &str) -> PromptInput {
    PromptInput {
        title: title.to_string(),
        description: "用于自动化测试".to_string(),
        body: body.to_string(),
        category_id: GENERAL_CATEGORY_ID.to_string(),
        tags: vec!["测试".to_string(), "Codex".to_string()],
        is_favorite: false,
        is_pinned: false,
    }
}

#[tokio::test]
async fn initializes_six_default_categories_and_no_prompts() {
    let directory = tempdir().expect("temporary directory");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database initializes");

    let category_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM categories")
        .fetch_one(database.pool())
        .await
        .expect("count categories");
    let prompt_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM prompts")
        .fetch_one(database.pool())
        .await
        .expect("count prompts");

    assert_eq!(category_count, 6);
    assert_eq!(prompt_count, 0);
}

#[tokio::test]
async fn restarting_the_database_does_not_duplicate_default_categories() {
    let directory = tempdir().expect("temporary directory");
    let path = directory.path().join("promptdock.sqlite3");

    let first = Database::connect_path(&path)
        .await
        .expect("first startup initializes");
    first.close().await;

    let second = Database::connect_path(&path)
        .await
        .expect("second startup initializes");
    let category_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM categories")
        .fetch_one(second.pool())
        .await
        .expect("count categories");

    assert_eq!(category_count, 6);
}

#[tokio::test]
async fn validates_and_persists_prompt_crud_without_losing_multiline_text() {
    let directory = tempdir().expect("temporary directory");
    let path = directory.path().join("promptdock.sqlite3");
    let database = Database::connect_path(&path).await.expect("database");
    let repository = PromptRepository::new(database.pool().clone());

    let body = "第一行\n  第二行保留缩进\n第三行 % _ ' ; DROP TABLE prompts;";
    let created = repository
        .create(prompt_input(" 中文标题 ", body))
        .await
        .expect("create prompt");
    assert_eq!(created.title, "中文标题");
    assert_eq!(created.body, body);
    assert_eq!(created.tags, vec!["测试", "Codex"]);

    let fetched = repository.get(&created.id).await.expect("fetch prompt");
    assert_eq!(fetched.body, body);

    let mut update = prompt_input("更新后的标题", "更新正文\n仍保留换行");
    update.is_favorite = true;
    let updated = repository
        .update(&created.id, update)
        .await
        .expect("update prompt");
    assert!(updated.is_favorite);

    database.close().await;
    let reopened = Database::connect_path(&path)
        .await
        .expect("reopen database");
    let reopened_repository = PromptRepository::new(reopened.pool().clone());
    assert_eq!(
        reopened_repository
            .get(&created.id)
            .await
            .expect("persisted prompt")
            .body,
        "更新正文\n仍保留换行"
    );

    reopened_repository
        .delete(&created.id)
        .await
        .expect("delete prompt");
    let error = reopened_repository
        .get(&created.id)
        .await
        .expect_err("deleted prompt is missing");
    assert_eq!(error.code(), "NOT_FOUND");
}

#[tokio::test]
async fn rejects_invalid_prompt_fields_and_unknown_categories() {
    let directory = tempdir().expect("temporary directory");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let repository = PromptRepository::new(database.pool().clone());

    let empty_title = repository
        .create(prompt_input("   ", "有效正文"))
        .await
        .expect_err("empty title rejected");
    assert_eq!(empty_title.code(), "VALIDATION_ERROR");

    let mut unknown_category = prompt_input("有效标题", "有效正文");
    unknown_category.category_id = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa".to_string();
    let category_error = repository
        .create(unknown_category)
        .await
        .expect_err("unknown category rejected");
    assert_eq!(category_error.code(), "CATEGORY_NOT_FOUND");

    let too_many_tags = PromptInput {
        tags: (0..11).map(|index| format!("标签{index}")).collect(),
        ..prompt_input("有效标题", "有效正文")
    };
    assert_eq!(
        repository
            .create(too_many_tags)
            .await
            .expect_err("too many tags rejected")
            .code(),
        "VALIDATION_ERROR"
    );
}

#[tokio::test]
async fn searches_chinese_and_treats_like_wildcards_as_literal_text() {
    let directory = tempdir().expect("temporary directory");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let repository = PromptRepository::new(database.pool().clone());

    repository
        .create(prompt_input("季度复盘", "检查经营现金流和合同负债"))
        .await
        .expect("create Chinese prompt");
    repository
        .create(prompt_input("百分比模板", "SQL LIKE 中的 100% 和下划线 _"))
        .await
        .expect("create wildcard prompt");

    let chinese = repository
        .list(PromptQuery {
            search: Some("现金流".to_string()),
            ..PromptQuery::default()
        })
        .await
        .expect("Chinese search");
    assert_eq!(chinese.total, 1);

    let percent = repository
        .list(PromptQuery {
            search: Some("100%".to_string()),
            ..PromptQuery::default()
        })
        .await
        .expect("literal percent search");
    assert_eq!(percent.total, 1);

    let underscore = repository
        .list(PromptQuery {
            search: Some("_".to_string()),
            ..PromptQuery::default()
        })
        .await
        .expect("literal underscore search");
    assert_eq!(underscore.total, 1);
}

#[tokio::test]
async fn records_copy_count_and_applies_views_and_sorting() {
    let directory = tempdir().expect("temporary directory");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let repository = PromptRepository::new(database.pool().clone());

    let first = repository
        .create(prompt_input("A 提示词", "正文 A"))
        .await
        .expect("first prompt");
    let mut favorite_input = prompt_input("B 提示词", "正文 B");
    favorite_input.is_favorite = true;
    let favorite = repository
        .create(favorite_input)
        .await
        .expect("favorite prompt");

    repository
        .record_successful_copy(&first.id)
        .await
        .expect("record first copy");
    repository
        .record_successful_copy(&first.id)
        .await
        .expect("record second copy");

    let popular = repository
        .list(PromptQuery {
            sort: PromptSort::Popular,
            ..PromptQuery::default()
        })
        .await
        .expect("popular list");
    assert_eq!(popular.items[0].id, first.id);
    assert_eq!(popular.items[0].copy_count, 2);
    assert!(popular.items[0].last_copied_at.is_some());

    let favorites = repository
        .list(PromptQuery {
            view: PromptView::Favorite,
            ..PromptQuery::default()
        })
        .await
        .expect("favorites list");
    assert_eq!(favorites.items.len(), 1);
    assert_eq!(favorites.items[0].id, favorite.id);
}

#[tokio::test]
async fn workbench_filters_compose() {
    let directory = tempdir().expect("temporary directory");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let categories = CategoryRepository::new(database.pool().clone());
    let prompts = PromptRepository::new(database.pool().clone());
    let category = categories.create("组合筛选").await.expect("category");

    let mut matching = prompt_input("组合命中", "请处理 {{项目名}}");
    matching.category_id = category.id.clone();
    matching.tags = vec!["Alpha".to_string(), "共享".to_string()];
    matching.is_favorite = true;
    matching.is_pinned = true;
    let matching = prompts.create(matching).await.expect("matching prompt");
    prompts
        .record_successful_copy(&matching.id)
        .await
        .expect("matching prompt is recent");

    let mut wrong_tag = prompt_input("标签不匹配", "请处理 {{项目名}}");
    wrong_tag.category_id = category.id.clone();
    wrong_tag.tags = vec!["Beta".to_string()];
    wrong_tag.is_favorite = true;
    wrong_tag.is_pinned = true;
    let wrong_tag = prompts.create(wrong_tag).await.expect("wrong tag prompt");
    prompts
        .record_successful_copy(&wrong_tag.id)
        .await
        .expect("wrong tag prompt is recent");

    let mut not_favorite = prompt_input("未收藏", "请处理 {{项目名}}");
    not_favorite.category_id = category.id.clone();
    not_favorite.tags = vec!["Alpha".to_string()];
    not_favorite.is_pinned = true;
    let not_favorite = prompts
        .create(not_favorite)
        .await
        .expect("not favorite prompt");
    prompts
        .record_successful_copy(&not_favorite.id)
        .await
        .expect("not favorite prompt is recent");

    let filtered = prompts
        .list(PromptQuery {
            search: Some("处理".to_string()),
            category_id: Some(category.id),
            tag: Some("Alpha".to_string()),
            favorite_only: true,
            pinned_only: true,
            recent_only: true,
            template_only: true,
            ..PromptQuery::default()
        })
        .await
        .expect("combined workbench filters");

    assert_eq!(filtered.total, 1);
    assert_eq!(filtered.items[0].id, matching.id);
}

#[tokio::test]
async fn successful_copies_update_daily_dashboard_total() {
    let directory = tempdir().expect("temporary directory");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let prompts = PromptRepository::new(database.pool().clone());
    let mut input = prompt_input("今日复制", "真实统计");
    input.is_favorite = true;
    input.is_pinned = true;
    let prompt = prompts.create(input).await.expect("prompt");

    prompts
        .record_successful_copy(&prompt.id)
        .await
        .expect("first copy");
    prompts
        .record_successful_copy(&prompt.id)
        .await
        .expect("second copy");

    let persisted = prompts.get(&prompt.id).await.expect("persisted prompt");
    let stats = prompts.dashboard_stats().await.expect("dashboard stats");
    assert_eq!(persisted.copy_count, 2);
    assert_eq!(stats.total, 1);
    assert_eq!(stats.today_copies, 2);
    assert_eq!(stats.favorites, 1);
    assert_eq!(stats.pinned, 1);
}

#[tokio::test]
async fn lists_distinct_prompt_tags() {
    let directory = tempdir().expect("temporary directory");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let prompts = PromptRepository::new(database.pool().clone());

    let mut first = prompt_input("标签一", "正文");
    first.tags = vec!["共享".to_string(), "Alpha".to_string()];
    prompts.create(first).await.expect("first prompt");
    let mut second = prompt_input("标签二", "正文");
    second.tags = vec!["共享".to_string(), "Beta".to_string()];
    prompts.create(second).await.expect("second prompt");

    let tags = prompts.list_tags().await.expect("distinct tags");
    assert_eq!(tags, vec!["Alpha", "Beta", "共享"]);
}

#[tokio::test]
async fn categories_are_case_insensitively_unique() {
    let directory = tempdir().expect("temporary directory");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let repository = CategoryRepository::new(database.pool().clone());

    let category = repository.create("Research").await.expect("new category");
    assert_eq!(category.name, "Research");
    let duplicate = repository
        .create("research")
        .await
        .expect_err("case insensitive duplicate rejected");
    assert_eq!(duplicate.code(), "CATEGORY_EXISTS");
}

#[tokio::test]
async fn categories_can_be_renamed_and_deleted_after_moving_prompts() {
    let directory = tempdir().expect("temporary directory");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let categories = CategoryRepository::new(database.pool().clone());
    let prompts = PromptRepository::new(database.pool().clone());

    let source = categories.create("待整理").await.expect("source category");
    let target = categories.create("已整理").await.expect("target category");
    let renamed = categories
        .rename(&source.id, "进行中")
        .await
        .expect("rename category");
    assert_eq!(renamed.name, "进行中");

    let mut input = prompt_input("分类移动", "删除分类时保留提示词");
    input.category_id = source.id.clone();
    let prompt = prompts.create(input).await.expect("prompt in source");

    categories
        .delete_and_move(&source.id, &target.id)
        .await
        .expect("delete and move");
    assert_eq!(
        prompts
            .get(&prompt.id)
            .await
            .expect("moved prompt")
            .category_id,
        target.id
    );
    assert_eq!(
        categories
            .get(&source.id)
            .await
            .expect_err("source deleted")
            .code(),
        "NOT_FOUND"
    );
}

#[tokio::test]
async fn category_delete_rejects_same_or_missing_move_target() {
    let directory = tempdir().expect("temporary directory");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let categories = CategoryRepository::new(database.pool().clone());
    let source = categories
        .create("临时分类")
        .await
        .expect("source category");

    assert_eq!(
        categories
            .delete_and_move(&source.id, &source.id)
            .await
            .expect_err("same target rejected")
            .code(),
        "CONFLICT"
    );
    assert_eq!(
        categories
            .delete_and_move(&source.id, "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa")
            .await
            .expect_err("missing target rejected")
            .code(),
        "CATEGORY_NOT_FOUND"
    );
}

#[tokio::test]
async fn category_transfer_preserves_prompt_content_and_metadata() {
    let directory = tempdir().expect("temporary directory");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let categories = CategoryRepository::new(database.pool().clone());
    let prompts = PromptRepository::new(database.pool().clone());
    let source = categories.create("待安全迁移").await.expect("source");
    let target = categories.create("安全目标").await.expect("target");

    let mut created_ids = Vec::new();
    for index in 1..=3 {
        let mut input = prompt_input(
            &format!("迁移提示词 {index}"),
            &format!("正文 {index}\n{{{{变量{index}}}}}"),
        );
        input.category_id = source.id.clone();
        input.tags = vec![format!("标签{index}"), "保留".to_string()];
        input.is_favorite = index == 1;
        input.is_pinned = index <= 2;
        created_ids.push(prompts.create(input).await.expect("source prompt").id);
    }
    prompts
        .record_successful_copy(&created_ids[0])
        .await
        .expect("copy metadata");
    sqlx::query("UPDATE prompts SET updated_at = updated_at - 10000 WHERE category_id = ?")
        .bind(&source.id)
        .execute(database.pool())
        .await
        .expect("make update timestamps distinctive");

    let mut before = Vec::new();
    for id in &created_ids {
        before.push(prompts.get(id).await.expect("source snapshot"));
    }
    let total_before: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM prompts")
        .fetch_one(database.pool())
        .await
        .expect("total before");

    categories
        .delete_and_move(&source.id, &target.id)
        .await
        .expect("transactional transfer");

    let total_after: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM prompts")
        .fetch_one(database.pool())
        .await
        .expect("total after");
    let target_after = categories.get(&target.id).await.expect("target after");
    assert_eq!(total_after, total_before);
    assert_eq!(target_after.prompt_count, 3);

    for original in before {
        let moved = prompts.get(&original.id).await.expect("moved prompt");
        assert_eq!(moved.category_id, target.id);
        assert_eq!(moved.id, original.id);
        assert_eq!(moved.title, original.title);
        assert_eq!(moved.description, original.description);
        assert_eq!(moved.body.as_bytes(), original.body.as_bytes());
        assert_eq!(moved.tags, original.tags);
        assert_eq!(moved.is_favorite, original.is_favorite);
        assert_eq!(moved.is_pinned, original.is_pinned);
        assert_eq!(moved.pin_order, original.pin_order);
        assert_eq!(moved.copy_count, original.copy_count);
        assert_eq!(moved.last_copied_at, original.last_copied_at);
        assert_eq!(moved.created_at, original.created_at);
        assert_eq!(moved.updated_at, original.updated_at);
    }
}

#[tokio::test]
async fn category_delete_rejects_the_final_category() {
    let directory = tempdir().expect("temporary directory");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let categories = CategoryRepository::new(database.pool().clone());
    sqlx::query("DELETE FROM categories WHERE id != ?")
        .bind(GENERAL_CATEGORY_ID)
        .execute(database.pool())
        .await
        .expect("leave one category");

    let error = categories
        .delete_and_move(GENERAL_CATEGORY_ID, "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa")
        .await
        .expect_err("final category is protected");

    assert_eq!(error.code(), "CONFLICT");
    assert!(error.to_string().contains("最后一个分类"));
    assert_eq!(categories.list().await.expect("categories remain").len(), 1);
}

#[tokio::test]
async fn sticky_pins_accept_more_than_five_and_keep_stable_manual_order() {
    let directory = tempdir().expect("temporary directory");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let repository = PromptRepository::new(database.pool().clone());
    let mut prompts = Vec::new();

    for index in 1..=6 {
        prompts.push(
            repository
                .create(prompt_input(&format!("提示词 {index}"), "完整正文"))
                .await
                .expect("create prompt"),
        );
    }
    for prompt in &prompts {
        repository
            .set_pinned(&prompt.id, true)
            .await
            .expect("pin prompt");
    }

    let reversed_ids: Vec<String> = prompts
        .iter()
        .rev()
        .map(|prompt| prompt.id.clone())
        .collect();
    let reversed = repository
        .reorder_sticky(&reversed_ids)
        .await
        .expect("reorder pins");
    assert_eq!(
        reversed.iter().map(|prompt| &prompt.id).collect::<Vec<_>>(),
        reversed_ids.iter().collect::<Vec<_>>()
    );

    repository
        .record_successful_copy(&prompts[0].id)
        .await
        .expect("copy does not reorder");
    assert_eq!(
        repository
            .list_sticky()
            .await
            .expect("sticky list after copy")
            .iter()
            .map(|prompt| &prompt.id)
            .collect::<Vec<_>>(),
        reversed_ids.iter().collect::<Vec<_>>()
    );

    repository
        .set_pinned(&reversed_ids[2], false)
        .await
        .expect("unpin middle");
    let compact = repository.list_sticky().await.expect("compact sticky list");
    assert_eq!(
        compact
            .iter()
            .map(|prompt| prompt.pin_order)
            .collect::<Vec<_>>(),
        vec![Some(1), Some(2), Some(3), Some(4), Some(5)]
    );
}

#[tokio::test]
async fn migration_backfills_all_legacy_pins() {
    let directory = tempdir().expect("temporary directory");
    let path = directory.path().join("legacy.sqlite3");
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(true),
        )
        .await
        .expect("legacy database");
    sqlx::raw_sql(include_str!("../../migrations/0001_init.sql"))
        .execute(&pool)
        .await
        .expect("legacy schema");
    sqlx::query("INSERT INTO categories (id, name, icon, color, sort_order, created_at, updated_at) VALUES (?, '旧分类', 'folder', '#000000', 0, 1, 1)")
        .bind(GENERAL_CATEGORY_ID)
        .execute(&pool)
        .await
        .expect("legacy category");
    for index in 0..6 {
        sqlx::query("INSERT INTO prompts (id, title, body, category_id, is_pinned, copy_count, created_at, updated_at) VALUES (?, ?, '正文', ?, 1, ?, 1, ?)")
            .bind(Uuid::new_v4().to_string())
            .bind(format!("旧置顶 {index}"))
            .bind(GENERAL_CATEGORY_ID)
            .bind(index)
            .bind(index)
            .execute(&pool)
            .await
            .expect("legacy prompt");
    }
    pool.close().await;

    let migrated = Database::connect_path(&path)
        .await
        .expect("migrate legacy database");
    let positioned: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM prompts WHERE pin_order IS NOT NULL")
            .fetch_one(migrated.pool())
            .await
            .expect("positioned pins");
    let pinned: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM prompts WHERE is_pinned = 1")
        .fetch_one(migrated.pool())
        .await
        .expect("all legacy pins");
    let first_title: String = sqlx::query_scalar("SELECT title FROM prompts WHERE pin_order = 1")
        .fetch_one(migrated.pool())
        .await
        .expect("highest-use prompt assigned first");

    assert_eq!(positioned, 6);
    assert_eq!(pinned, 6);
    assert_eq!(first_title, "旧置顶 5");
}

#[tokio::test]
async fn migration_keeps_saved_pin_order_and_appends_legacy_overflow() {
    let directory = tempdir().expect("temporary directory");
    let path = directory.path().join("promptdock.sqlite3");
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(true),
        )
        .await
        .expect("v1.1 database");
    let mut old_migrations = sqlx::migrate!("./migrations");
    old_migrations
        .migrations
        .to_mut()
        .retain(|migration| migration.version <= 3);
    old_migrations.run(&pool).await.expect("v1.1 schema");
    sqlx::query(
        "INSERT INTO categories (id, name, created_at, updated_at) VALUES (?, '旧分类', 1, 1)",
    )
    .bind(GENERAL_CATEGORY_ID)
    .execute(&pool)
    .await
    .expect("old category");
    for (index, order) in [Some(2), Some(1), Some(3), Some(4), Some(5), None, None]
        .into_iter()
        .enumerate()
    {
        sqlx::query("INSERT INTO prompts (id, title, body, category_id, is_pinned, pin_order, copy_count, created_at, updated_at) VALUES (?, ?, '旧正文', ?, 1, ?, ?, 1, 1)")
            .bind(Uuid::new_v4().to_string())
            .bind(format!("旧置顶 {index}"))
            .bind(GENERAL_CATEGORY_ID)
            .bind(order)
            .bind(index as i64)
            .execute(&pool)
            .await
            .expect("old prompt");
    }
    pool.close().await;

    let database = Database::connect_path(&path)
        .await
        .expect("upgrade database");
    let repository = PromptRepository::new(database.pool().clone());
    let pins = repository.list_sticky().await.expect("list upgraded pins");
    assert_eq!(
        pins.iter()
            .map(|pin| pin.title.as_str())
            .collect::<Vec<_>>(),
        [
            "旧置顶 1",
            "旧置顶 0",
            "旧置顶 2",
            "旧置顶 3",
            "旧置顶 4",
            "旧置顶 6",
            "旧置顶 5"
        ]
    );
    assert!(pins.iter().all(|pin| pin.body == "旧正文"));
}

#[tokio::test]
async fn empty_dashboard_stats_are_zero_and_settings_round_trip_as_json() {
    let directory = tempdir().expect("temporary directory");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let prompts = PromptRepository::new(database.pool().clone());
    let settings = SettingsRepository::new(database.pool().clone());

    let stats = prompts.dashboard_stats().await.expect("empty stats");
    assert_eq!(stats.total, 0);
    assert_eq!(stats.today_copies, 0);
    assert_eq!(stats.favorites, 0);
    assert_eq!(stats.pinned, 0);
    assert_eq!(stats.templates, 0);

    let value = serde_json::json!({"visible": true, "alwaysOnTop": false, "x": 120});
    settings
        .set("sticky_window", &value)
        .await
        .expect("save settings");
    assert_eq!(
        settings.get("sticky_window").await.expect("read settings"),
        Some(value)
    );
}

// The in-place-upgrade release applied this immutable migration before the
// prompt-library layout release. Keep a historical fixture independent of the
// current migration list so accidentally dropping it reproduces startup failure.
#[tokio::test]
async fn reopens_in_place_upgraded_v19_database_without_changing_history_or_prompts() {
    use sha2::{Digest, Sha384};
    use sqlx::migrate::Migrator;
    use std::fs;

    const HISTORICAL_SQL: &str = "CREATE TABLE legacy_upgrade_migration_history (\n    version INTEGER PRIMARY KEY,\n    description TEXT NOT NULL,\n    installed_on TIMESTAMP NOT NULL,\n    success BOOLEAN NOT NULL,\n    checksum BLOB NOT NULL,\n    execution_time BIGINT NOT NULL\n);\n\nCREATE TABLE legacy_upgrade_pin_order (\n    prompt_id TEXT PRIMARY KEY,\n    pin_order INTEGER\n);\n";
    let directory = tempdir().unwrap();
    let migration_dir = directory.path().join("historical_migrations");
    fs::create_dir(&migration_dir).unwrap();
    for entry in fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/migrations")).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().into_string().unwrap();
        let version: i64 = name.split('_').next().unwrap().parse().unwrap();
        if version <= 17 {
            fs::copy(entry.path(), migration_dir.join(name)).unwrap();
        }
    }
    fs::write(
        migration_dir.join("0019_legacy_in_place_upgrade_history.sql"),
        HISTORICAL_SQL,
    )
    .unwrap();
    let path = directory.path().join("promptdock.sqlite3");
    let options = SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .unwrap();
    Migrator::new(migration_dir.as_path())
        .await
        .unwrap()
        .run(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO categories (id, name, icon, color, sort_order, created_at, updated_at) VALUES ('old-category', '旧分类', 'folder', '#000000', 0, 1, 1)").execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO prompts (id, title, description, body, category_id, tags_json, is_favorite, is_pinned, copy_count, last_copied_at, created_at, updated_at, pin_order) VALUES ('old-prompt', '旧提示词', '', '第一行\n  第二行', 'old-category', '[]', 1, 1, 26, 2, 1, 2, 1)").execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO app_settings (key, value_json, updated_at) VALUES ('sticky_legacy_backfill_v1', 'true', 1)").execute(&pool).await.unwrap();
    sqlx::query(
        "INSERT INTO legacy_upgrade_pin_order (prompt_id, pin_order) VALUES ('old-prompt', 1)",
    )
    .execute(&pool)
    .await
    .unwrap();
    let before: Vec<(i64, Vec<u8>)> =
        sqlx::query_as("SELECT version, checksum FROM _sqlx_migrations ORDER BY version")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(before.last().unwrap().0, 19);
    assert_eq!(
        before.last().unwrap().1,
        Sha384::digest(HISTORICAL_SQL.as_bytes()).to_vec()
    );
    pool.close().await;

    for _ in 0..2 {
        let database = Database::connect_path(&path)
            .await
            .expect("previously upgraded database must reopen");
        let after: Vec<(i64, Vec<u8>)> =
            sqlx::query_as("SELECT version, checksum FROM _sqlx_migrations ORDER BY version")
                .fetch_all(database.pool())
                .await
                .unwrap();
        assert_eq!(
            &after[..before.len()],
            &before,
            "never rewrite applied migration history"
        );
        let prompt: (String, i64, i64, i64) = sqlx::query_as(
            "SELECT body, copy_count, is_favorite, pin_order FROM prompts WHERE id = 'old-prompt'",
        )
        .fetch_one(database.pool())
        .await
        .unwrap();
        assert_eq!(prompt, ("第一行\n  第二行".into(), 26, 1, 1));
        let old_pin: i64 = sqlx::query_scalar(
            "SELECT pin_order FROM legacy_upgrade_pin_order WHERE prompt_id = 'old-prompt'",
        )
        .fetch_one(database.pool())
        .await
        .unwrap();
        assert_eq!(old_pin, 1);
        let integrity: String = sqlx::query_scalar("PRAGMA integrity_check")
            .fetch_one(database.pool())
            .await
            .unwrap();
        assert_eq!(integrity, "ok");
        database.close().await;
    }
}

#[tokio::test]
async fn workspace_upgrade_keeps_every_field_and_backs_up_before_migration() {
    for legacy in [false, true] {
        let dir = tempdir().unwrap();
        let path = dir.path().join("promptdock.sqlite3");
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(
                SqliteConnectOptions::new()
                    .filename(&path)
                    .create_if_missing(true),
            )
            .await
            .unwrap();
        let mut old = sqlx::migrate!("./migrations");
        old.migrations
            .to_mut()
            .retain(|m| m.version <= if legacy { 4 } else { 19 });
        if legacy {
            old.migrations.to_mut().push(sqlx::migrate::Migration::new(
                7,
                "unlimited sticky pins".into(),
                sqlx::migrate::MigrationType::Simple,
                include_str!("../db/legacy_0007_unlimited_sticky_pins.sql").into(),
                false,
            ));
        }
        old.run(&pool).await.unwrap();
        sqlx::query(
            "INSERT INTO categories(id,name,created_at,updated_at) VALUES(?,'合成类别',1,2)",
        )
        .bind(GENERAL_CATEGORY_ID)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO daily_copy_stats VALUES('2025-10-02',57)")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO app_settings VALUES('user-test','true',9)")
            .execute(&pool)
            .await
            .unwrap();
        for i in 1..=12 {
            let id = Uuid::new_v4().to_string();
            let order = if legacy || i <= 5 { Some(i) } else { None };
            sqlx::query("INSERT INTO prompts VALUES(?,?,'说明',?,?,'[\"多行\",\"旧标签\"]',1,1,?,101,31,71,?)")
                .bind(&id).bind(format!("旧模板{i}")).bind(format!("保留 {i}\n  第二行  ")).bind(GENERAL_CATEGORY_ID).bind(50-i).bind(order).execute(&pool).await.unwrap();
        }
        let fields = "SELECT json_array(id,title,description,body,category_id,tags_json,is_favorite,is_pinned,copy_count,last_copied_at,created_at,updated_at) FROM prompts ORDER BY id";
        let original: Vec<String> = sqlx::query_scalar(fields).fetch_all(&pool).await.unwrap();
        pool.close().await;
        let db = Database::connect_path(&path).await.unwrap();
        let repo = PromptRepository::new(db.pool().clone());
        let mut pins = repo.list_sticky().await.unwrap();
        assert_eq!(pins.len(), 12);
        for (i, p) in pins.iter().enumerate() {
            assert_eq!(p.title, format!("旧模板{}", i + 1));
            assert_eq!(p.pin_order, Some(i as i64 + 1));
        }
        assert_eq!(
            sqlx::query_scalar::<_, String>(fields)
                .fetch_all(db.pool())
                .await
                .unwrap(),
            original
        );
        let mut files = std::fs::read_dir(dir.path().join("backups")).unwrap();
        let backup = files.next().unwrap().unwrap().path();
        let copy = SqlitePoolOptions::new()
            .connect_with(SqliteConnectOptions::new().filename(backup).read_only(true))
            .await
            .unwrap();
        assert_eq!(
            sqlx::query_scalar::<_, String>(fields)
                .fetch_all(&copy)
                .await
                .unwrap(),
            original
        );
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT MAX(version) FROM _sqlx_migrations")
                .fetch_one(&copy)
                .await
                .unwrap(),
            if legacy { 7 } else { 19 }
        );
        copy.close().await;
        pins.swap(4, 11);
        let ids = pins.iter().map(|p| p.id.clone()).collect::<Vec<_>>();
        assert!(repo.reorder_sticky(&ids[..11]).await.is_err());
        repo.reorder_sticky(&ids).await.unwrap();
        repo.set_pinned(&ids[6], false).await.unwrap();
        repo.set_pinned(&ids[6], true).await.unwrap();
        let mut expected = ids.clone();
        let moved = expected.remove(6);
        expected.push(moved);
        db.close().await;
        let db = Database::connect_path(&path).await.unwrap();
        assert_eq!(
            std::fs::read_dir(dir.path().join("backups"))
                .unwrap()
                .count(),
            1
        );
        assert_eq!(
            PromptRepository::new(db.pool().clone())
                .list_sticky()
                .await
                .unwrap()
                .into_iter()
                .map(|p| p.id)
                .collect::<Vec<_>>(),
            expected
        );
        assert_eq!(
            sqlx::query_scalar::<_, i64>(
                "SELECT copy_count FROM daily_copy_stats WHERE copy_date='2025-10-02'"
            )
            .fetch_one(db.pool())
            .await
            .unwrap(),
            57
        );
        assert_eq!(
            sqlx::query_scalar::<_, String>(
                "SELECT value_json FROM app_settings WHERE key='user-test'"
            )
            .fetch_one(db.pool())
            .await
            .unwrap(),
            "true"
        );
        if legacy {
            assert_eq!(
                sqlx::query_scalar::<_, i64>(
                    "SELECT count(*) FROM legacy_upgrade_migration_history WHERE version=7"
                )
                .fetch_one(db.pool())
                .await
                .unwrap(),
                1
            );
        }
    }
}
#[tokio::test]
async fn workspace_failure_rolls_back_ddl_and_restores_from_snapshot() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("promptdock.sqlite3");
    let pool = SqlitePoolOptions::new()
        .connect_with(
            SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(true),
        )
        .await
        .unwrap();
    let mut old = sqlx::migrate!("./migrations");
    old.migrations.to_mut().retain(|m| m.version <= 3);
    old.run(&pool).await.unwrap();
    sqlx::raw_sql("INSERT INTO daily_copy_stats VALUES('2025-01-01',41);CREATE TABLE glossary(sentinel TEXT);").execute(&pool).await.unwrap();
    pool.close().await;
    std::fs::write(dir.path().join("backups"), "occupied").unwrap();
    assert!(Database::connect_path(&path).await.is_err());
    std::fs::rename(dir.path().join("backups"), dir.path().join("marker")).unwrap();
    assert!(Database::connect_path(&path).await.is_err());
    let backup = std::fs::read_dir(dir.path().join("backups"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let restored = dir.path().join("restored.sqlite3");
    std::fs::copy(backup, &restored).unwrap();
    for file in [&path, &restored] {
        let pool = SqlitePoolOptions::new()
            .connect_with(SqliteConnectOptions::new().filename(file))
            .await
            .unwrap();
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT max(version) FROM _sqlx_migrations")
                .fetch_one(&pool)
                .await
                .unwrap(),
            3
        );
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT copy_count FROM daily_copy_stats")
                .fetch_one(&pool)
                .await
                .unwrap(),
            41
        );
        sqlx::query("ALTER TABLE glossary RENAME TO original_glossary")
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
        assert!(Database::connect_path(file).await.is_ok());
    }
}
