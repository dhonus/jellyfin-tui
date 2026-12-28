use super::extension::{applied_versions, has_pending_migrations, MIGRATOR};
use crate::themes::dialoguer::DialogTheme;
use chrono::NaiveDateTime;
use dialoguer::{Confirm, Select};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::SqlitePool;
use std::path::{Path, PathBuf};
use std::time::Duration;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const TIMESTAMP: &str = "%Y-%m-%d_%H-%M-%S";
const TIMESTAMP_LEN: usize = 19;
const AUTO_SUFFIX: &str = "_auto";
const KEEP_AUTO: usize = 3;

/// `<server id>_<local time>[_auto].db`
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Backup {
    pub path: PathBuf,
    pub server_id: String,
    pub taken: NaiveDateTime,
    pub auto: bool,
}

impl Backup {
    pub(crate) fn from_path(path: PathBuf) -> Option<Self> {
        let name = path.file_name()?.to_str()?.strip_suffix(".db")?;
        let (name, auto) = match name.strip_suffix(AUTO_SUFFIX) {
            Some(rest) => (rest, true),
            None => (name, false),
        };
        let (server_id, taken) = name.split_at_checked(name.len().checked_sub(TIMESTAMP_LEN)?)?;
        let server_id = server_id.strip_suffix('_').filter(|id| !id.is_empty())?.to_string();
        let taken = NaiveDateTime::parse_from_str(taken, TIMESTAMP).ok()?;
        Some(Self { path, server_id, taken, auto })
    }
}

fn data_dir() -> Result<PathBuf> {
    Ok(dirs::data_dir().ok_or("Could not find data directory")?.join("jellyfin-tui"))
}

pub(crate) fn backup_dir() -> Result<PathBuf> {
    Ok(data_dir()?.join("backups"))
}

pub(crate) fn list(dir: &Path) -> Vec<Backup> {
    let Ok(files) = std::fs::read_dir(dir) else {
        return vec![];
    };
    let mut backups: Vec<Backup> =
        files.flatten().filter_map(|file| Backup::from_path(file.path())).collect();
    backups.sort_by(|a, b| b.taken.cmp(&a.taken).then_with(|| a.path.cmp(&b.path)));
    backups
}

/// A plain file copy would miss what is still in the WAL.
pub(crate) async fn snapshot(
    pool: &SqlitePool,
    server_id: &str,
    dir: &Path,
    auto: bool,
) -> Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let suffix = if auto { AUTO_SUFFIX } else { "" };
    let name = format!("{}_{}{}.db", server_id, chrono::Local::now().format(TIMESTAMP), suffix);
    let path = dir.join(&name);
    if path.exists() {
        return Err(format!("{} already exists", path.display()).into());
    }

    let part = dir.join(format!("{}.part", name));
    let _ = std::fs::remove_file(&part);
    let target = part.to_str().ok_or("Backup path is not valid UTF-8")?;
    if let Err(e) = sqlx::query("VACUUM INTO ?").bind(target).execute(pool).await {
        let _ = std::fs::remove_file(&part);
        return Err(e.into());
    }
    std::fs::rename(&part, &path)?;
    Ok(path)
}

pub(crate) async fn before_migrations(
    pool: &SqlitePool,
    server_id: &str,
    dir: &Path,
) -> Result<Option<PathBuf>> {
    if !has_pending_migrations(pool).await? {
        return Ok(None);
    }
    let path = snapshot(pool, server_id, dir, true).await?;
    for old in list(dir).into_iter().filter(|b| b.auto && b.server_id == server_id).skip(KEEP_AUTO)
    {
        if let Err(e) = std::fs::remove_file(&old.path) {
            log::warn!("Could not remove old backup {}: {}", old.path.display(), e);
        }
    }
    Ok(Some(path))
}

async fn open(path: &Path, read_only: bool) -> Result<SqlitePool> {
    let options = SqliteConnectOptions::new()
        .filename(path)
        .read_only(read_only)
        .busy_timeout(Duration::from_secs(5));
    Ok(SqlitePoolOptions::new().max_connections(1).connect_with(options).await?)
}

async fn verify(path: &Path) -> Result<()> {
    let pool = open(path, true).await?;
    let check = async {
        let state: String =
            sqlx::query_scalar("PRAGMA integrity_check(1)").fetch_one(&pool).await?;
        if state != "ok" {
            return Err(format!("it is damaged ({})", state).into());
        }
        let applied = applied_versions(&pool).await?;
        if applied.is_empty() {
            return Err("it is not a jellyfin-tui database".into());
        }
        if applied.iter().any(|v| !MIGRATOR.migrations.iter().any(|m| m.version == *v)) {
            return Err("it was made by a newer version of jellyfin-tui".into());
        }
        Ok(())
    }
    .await;
    pool.close().await;
    check
}

/// Nothing may have `database` open. Returns the snapshot of what was replaced.
pub(crate) async fn restore(
    backup: &Backup,
    database: &Path,
    dir: &Path,
) -> Result<Option<PathBuf>> {
    verify(&backup.path).await.map_err(|e| format!("Can't use this backup, {}", e))?;

    let replaced = if database.exists() {
        let pool = open(database, false).await?;
        let taken = snapshot(&pool, &backup.server_id, dir, true).await;
        pool.close().await;
        Some(taken.map_err(|e| format!("Could not back up the current database: {}", e))?)
    } else {
        None
    };

    let sibling = |suffix: &str| {
        let mut name = database.as_os_str().to_owned();
        name.push(suffix);
        PathBuf::from(name)
    };
    let incoming = sibling(".restoring");
    std::fs::copy(&backup.path, &incoming)?;
    // sqlite would replay a leftover WAL into the restored file
    for leftover in [sibling("-wal"), sibling("-shm")] {
        match std::fs::remove_file(&leftover) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    std::fs::rename(&incoming, database)?;
    Ok(replaced)
}

pub async fn run_backup() -> Result<()> {
    let mut databases: Vec<PathBuf> = std::fs::read_dir(data_dir()?.join("databases"))?
        .flatten()
        .map(|file| file.path())
        .filter(|path| path.extension().is_some_and(|e| e == "db"))
        .collect();
    databases.sort();
    if databases.is_empty() {
        return Err("There are no databases to back up".into());
    }

    let dir = backup_dir()?;
    for database in databases {
        let server_id = database.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let pool = open(&database, false).await?;
        let taken = snapshot(&pool, &server_id, &dir, false).await;
        pool.close().await;
        println!(" - Backed up to {}", taken?.display());
    }
    Ok(())
}

pub async fn run_restore() -> Result<()> {
    let dir = backup_dir()?;
    let backups = list(&dir);
    if backups.is_empty() {
        return Err(format!("There are no backups in {}", dir.display()).into());
    }

    let servers = crate::config::load_auth_cache().unwrap_or_default();
    let choices: Vec<String> = backups
        .iter()
        .map(|b| {
            let server = servers
                .get(&b.server_id)
                .and_then(|entry| entry.known_urls.first())
                .unwrap_or(&b.server_id);
            let size = std::fs::metadata(&b.path).map_or(0, |m| m.len()) as f64 / 1024.0 / 1024.0;
            let auto = if b.auto { ", automatic" } else { "" };
            format!("{} ({}, {:.1} MB{})", b.taken.format("%Y-%m-%d %H:%M:%S"), server, size, auto)
        })
        .collect();

    let picked = Select::with_theme(&DialogTheme::default())
        .with_prompt("Which backup do you want to restore?")
        .items(&choices)
        .default(0)
        .interact_opt()?;
    let confirmed = picked.is_some()
        && Confirm::with_theme(&DialogTheme::default())
            .with_prompt("Replace the current database? It is backed up first")
            .default(false)
            .wait_for_newline(true)
            .interact_opt()?
            .unwrap_or(false);
    let Some(backup) = picked.filter(|_| confirmed).map(|i| &backups[i]) else {
        println!(" - Aborted, nothing was changed.");
        return Ok(());
    };

    let database = data_dir()?.join("databases").join(format!("{}.db", backup.server_id));
    if let Some(replaced) = restore(backup, &database, &dir).await? {
        println!(" - Previous database saved to {}", replaced.display());
    }
    println!(" - Restored {}", backup.path.display());
    Ok(())
}
