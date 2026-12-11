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

#[test]
fn shelved_covers_part_at_top_and_bottom_and_round_their_corners() {
    let source = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        64,
        64,
        image::Rgba([200, 100, 50, 255]),
    ));
    // a collapsed band: one 20px cell tall
    let band = crate::cover_art::shelved(&source, (60, 20), 20, 3).to_rgba8();
    let alpha = |x, y| band.get_pixel(x, y).0[3];

    assert_eq!(band.dimensions(), (60, 20));
    assert!((0..60).all(|x| alpha(x, 0) == 0 && alpha(x, 19) == 0));
    assert_eq!(alpha(30, 10), 255);
    assert_eq!(alpha(0, 1), 0);
    assert_eq!(alpha(59, 18), 0);
    assert_eq!(alpha(10, 1), 255);
}

#[test]
fn framed_art_fits_centred_or_fills_with_rounded_corners() {
    let source = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        100,
        50,
        image::Rgba([200, 100, 50, 255]),
    ));
    let fitted = crate::cover_art::framed(&source, (60, 60), false, 3).to_rgba8();
    let alpha = |x, y| fitted.get_pixel(x, y).0[3];
    // 60x30 centred: clear above and below, rounded at its own corners
    assert_eq!(alpha(30, 14), 0);
    assert_eq!(alpha(30, 15), 255);
    assert_eq!(alpha(30, 45), 0);
    assert_eq!(alpha(0, 15), 0);
    assert_eq!(alpha(5, 20), 255);

    let filled = crate::cover_art::framed(&source, (60, 60), true, 3).to_rgba8();
    assert_eq!(filled.get_pixel(0, 0).0[3], 0);
    assert_eq!(filled.get_pixel(30, 0).0[3], 255);
    assert_eq!(filled.get_pixel(30, 59).0[3], 255);
}
