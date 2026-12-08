//! Tests for the offline track search against in-memory SQLite.

use crate::client::DiscographySong;
use crate::database::extension::{get_tracks, run_migrations};
use sqlx::sqlite::SqlitePoolOptions;
use sqlx::SqlitePool;

/// A migrated DB with these (title, album, artist) downloaded into one library.
async fn library(tracks: &[(&str, &str, &str)]) -> SqlitePool {
    let pool =
        SqlitePoolOptions::new().max_connections(1).connect("sqlite::memory:").await.unwrap();
    run_migrations(&pool).await.unwrap();

    sqlx::query("INSERT INTO libraries (id, name, last_seen) VALUES ('lib', 'Music', 0)")
        .execute(&pool)
        .await
        .unwrap();
    for (i, (name, album, artist)) in tracks.iter().enumerate() {
        let track = DiscographySong {
            id: format!("track-{i}"),
            name: name.to_string(),
            album: album.to_string(),
            artists: vec![artist.to_string()],
            ..Default::default()
        };
        sqlx::query(
            "INSERT INTO tracks (id, album_id, download_status, track, library_id)
             VALUES (?, 'album', 'Downloaded', ?, 'lib')",
        )
        .bind(&track.id)
        .bind(serde_json::to_string(&track).unwrap())
        .execute(&pool)
        .await
        .unwrap();
    }
    pool
}

async fn found(pool: &SqlitePool, term: &str) -> Vec<String> {
    get_tracks(pool, term).await.unwrap().into_iter().map(|track| track.name).collect()
}

#[tokio::test]
async fn offline_search_ignores_case_and_accents_in_any_script() {
    // LIKE missed both `bjork` and `ёлка`
    let pool = library(&[
        ("Jóga", "Homogenic", "Björk"),
        ("Ёлка", "Точки", "Ёлка"),
        ("가수", "앨범", "나무"),
        ("ライブ", "東京", "椎名林檎"),
    ])
    .await;

    assert_eq!(found(&pool, "bjork").await, ["Jóga"]);
    assert_eq!(found(&pool, "joga").await, ["Jóga"]);
    assert_eq!(found(&pool, "ёлка").await, ["Ёлка"]);
    assert_eq!(found(&pool, "가수").await, ["가수"]);
    assert_eq!(found(&pool, "らいぶ").await, ["ライブ"]);
    assert_eq!(found(&pool, "東京").await, ["ライブ"]);
    assert_eq!(found(&pool, "").await.len(), 4);
}

#[tokio::test]
async fn offline_search_matches_names_not_json() {
    let pool = library(&[("100% Love", "Singles", "A"), ("1000 Nights", "Singles", "B")]).await;

    // `%` was a LIKE wildcard, and JSON keys matched every track
    assert_eq!(found(&pool, "100%").await, ["100% Love"]);
    assert!(found(&pool, "mediatype").await.is_empty());
    assert!(found(&pool, "track-0").await.is_empty());
}
