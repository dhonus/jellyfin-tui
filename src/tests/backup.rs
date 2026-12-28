use crate::database::backup::{before_migrations, list, restore, snapshot, Backup};
use crate::database::extension::run_migrations;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
use sqlx::SqlitePool;
use std::path::{Path, PathBuf};

struct TempDir(PathBuf);

impl TempDir {
    fn new(test: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("jellyfin-tui-{}-{}", test, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn database(&self) -> PathBuf {
        self.0.join("server.db")
    }
    fn backups(&self) -> PathBuf {
        self.0.join("backups")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn open(path: &Path) -> SqlitePool {
    let options = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal);
    SqlitePoolOptions::new().max_connections(1).connect_with(options).await.unwrap()
}

async fn set_marker(pool: &SqlitePool, value: i64) {
    sqlx::query("INSERT OR REPLACE INTO meta (key, value) VALUES ('marker', ?)")
        .bind(value)
        .execute(pool)
        .await
        .unwrap();
}

async fn marker(path: &Path) -> i64 {
    let pool = open(path).await;
    let value = sqlx::query_scalar("SELECT value FROM meta WHERE key = 'marker'")
        .fetch_one(&pool)
        .await
        .unwrap();
    pool.close().await;
    value
}

fn touch_auto(dir: &Path, server: &str, year: u32) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join(format!("{}_{}-01-01_00-00-00_auto.db", server, year));
    std::fs::write(&path, "").unwrap();
    path
}

#[test]
fn backup_names_parse() {
    let parse = |name: &str| Backup::from_path(PathBuf::from(name));
    let manual = parse("/b/a_b-c_2026-12-28_14-03-59.db").unwrap();
    assert_eq!((manual.server_id.as_str(), manual.auto), ("a_b-c", false));
    assert!(parse("id_2026-12-28_14-03-59_auto.db").unwrap().auto);

    for name in [
        "id.db",
        "2026-12-28_14-03-59.db",
        "_2026-12-28_14-03-59.db",
        "id_2026-13-28_14-03-59.db",
        "id_2026-12-28_14-03-59.db.part",
        "ééééééééééééééé.db",
    ] {
        assert_eq!(parse(name), None, "{}", name);
    }
}

#[tokio::test]
async fn snapshot_includes_the_wal_while_the_database_is_open() {
    let tmp = TempDir::new("wal");
    let pool = open(&tmp.database()).await;
    run_migrations(&pool).await.unwrap();
    set_marker(&pool, 7).await;
    assert!(std::fs::metadata(tmp.0.join("server.db-wal")).unwrap().len() > 0);

    let backup = snapshot(&pool, "server", &tmp.backups(), false).await.unwrap();
    pool.close().await;
    assert_eq!(marker(&backup).await, 7);
}

#[tokio::test]
async fn restore_brings_back_old_data_and_saves_what_it_replaced() {
    let tmp = TempDir::new("restore");
    let pool = open(&tmp.database()).await;
    run_migrations(&pool).await.unwrap();
    set_marker(&pool, 1).await;
    snapshot(&pool, "server", &tmp.backups(), false).await.unwrap();
    set_marker(&pool, 2).await;
    pool.close().await;
    std::fs::write(tmp.0.join("server.db-shm"), "").unwrap();

    let backup = list(&tmp.backups()).remove(0);
    let replaced = restore(&backup, &tmp.database(), &tmp.backups()).await.unwrap().unwrap();

    assert_eq!(marker(&tmp.database()).await, 1);
    assert_eq!(marker(&replaced).await, 2);
    assert_eq!(marker(&backup.path).await, 1);
}

#[tokio::test]
async fn restore_refuses_unusable_backups_and_leaves_the_database_alone() {
    let tmp = TempDir::new("refuse");
    let pool = open(&tmp.database()).await;
    run_migrations(&pool).await.unwrap();
    set_marker(&pool, 1).await;

    let newer = snapshot(&pool, "server", &tmp.backups(), false).await.unwrap();
    pool.close().await;
    let newer_pool = open(&newer).await;
    sqlx::query("UPDATE _sqlx_migrations SET version = 99999 WHERE version = 10")
        .execute(&newer_pool)
        .await
        .unwrap();
    newer_pool.close().await;
    let garbage = touch_auto(&tmp.backups(), "server", 2020);
    std::fs::write(&garbage, "not a database, just some text").unwrap();

    for path in [newer, garbage] {
        let backup = Backup::from_path(path).unwrap();
        assert!(restore(&backup, &tmp.database(), &tmp.backups()).await.is_err());
        assert_eq!(marker(&tmp.database()).await, 1);
    }
}

#[tokio::test]
async fn migrations_are_preceded_by_a_backup_only_when_pending() {
    let tmp = TempDir::new("pending");
    let pool = open(&tmp.database()).await;
    run_migrations(&pool).await.unwrap();
    assert_eq!(before_migrations(&pool, "server", &tmp.backups()).await.unwrap(), None);
    assert!(list(&tmp.backups()).is_empty());

    sqlx::query("DELETE FROM _sqlx_migrations WHERE version = 10").execute(&pool).await.unwrap();
    for year in 2020..2024 {
        touch_auto(&tmp.backups(), "server", year);
    }
    let other = touch_auto(&tmp.backups(), "other", 2019);
    let manual = tmp.backups().join("server_2018-01-01_00-00-00.db");
    std::fs::write(&manual, "").unwrap();

    let taken = before_migrations(&pool, "server", &tmp.backups()).await.unwrap().unwrap();
    pool.close().await;

    let left = list(&tmp.backups());
    let auto: Vec<_> = left.iter().filter(|b| b.auto && b.server_id == "server").collect();
    assert_eq!(auto.len(), 3);
    assert_eq!(auto[0].path, taken);
    assert!(other.exists() && manual.exists());
}
