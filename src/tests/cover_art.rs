//! The discography's album cover cache.

#[test]
fn covers_on_disk_are_known_by_album_id_and_half_written_ones_are_not() {
    let dir = std::env::temp_dir().join(format!("jellyfin-tui-covers-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for name in ["a1.png", "b2.jpeg", "c3.png.part"] {
        std::fs::write(dir.join(name), b"").unwrap();
    }

    let found = crate::cover_art::covers_on_disk(&dir);
    std::fs::remove_dir_all(&dir).unwrap();

    let mut found = found.into_iter().collect::<Vec<_>>();
    found.sort();
    assert_eq!(found, vec!["a1", "b2"]);
    assert!(crate::cover_art::covers_on_disk(&dir).is_empty());
}
