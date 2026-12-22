//! Tests for the small pure helpers in src/helpers.rs.

use crate::helpers::iso8601_now;

#[test]
fn iso8601_now_does_not_panic_and_round_trips() {
    // chrono's Display returns Err for an unsupported specifier, which `to_string()` turns into
    // a panic. This shipped once as `%.7f` and only blew up on playlist creation, so pin it.
    let now = iso8601_now();
    assert!(chrono::DateTime::parse_from_rfc3339(&now).is_ok(), "not valid rfc3339: {}", now);
}

#[test]
fn iso8601_now_sorts_against_jellyfin_timestamps() {
    // DateCreated is compared as a plain string by the playlist sorts, so ours has to order
    // correctly against the 7-fractional-digit shape the server sends.
    let now = iso8601_now();
    let past = "2001-01-01T00:00:00.0000000Z".to_string();
    let future = "2999-01-01T00:00:00.0000000Z".to_string();

    assert!(past < now, "{} should sort before {}", past, now);
    assert!(now < future, "{} should sort before {}", now, future);

    let mut dates = vec![future.clone(), past.clone(), now.clone()];
    dates.sort();
    assert_eq!(dates, vec![past, now, future]);
}

use crate::client::DiscographySong;
use crate::helpers::{playlist_track_key, selected_playlist_media_ids};
use crate::select::{SelectMode, SelectPane};

/// Playlist track fixture; duplicates share `id` but have different positions.
fn entry(media_id: &str, position: i64) -> DiscographySong {
    DiscographySong { id: media_id.to_string(), playlist_position: position, ..Default::default() }
}

#[test]
fn selection_resolves_position_keys_back_to_media_ids() {
    // keys are entry positions; adding to a playlist needs the media id, not the key
    let tracks = vec![entry("media-a", 0), entry("media-b", 1)];

    let mut select = SelectMode::default();
    select.enter(SelectPane::Playlist, Some("pl:1:media-b".to_string()));
    select.toggle("pl:0:media-a".to_string());

    assert_eq!(selected_playlist_media_ids(&tracks, &select), vec!["media-a", "media-b"]);
}

#[test]
fn selection_is_returned_in_playlist_order_not_click_order() {
    let tracks = vec![entry("a", 0), entry("b", 1), entry("c", 2)];

    let mut select = SelectMode::default();
    select.enter(SelectPane::Playlist, None);
    select.toggle("pl:2:c".to_string());
    select.toggle("pl:0:a".to_string());

    assert_eq!(selected_playlist_media_ids(&tracks, &select), vec!["a", "c"]);
}

#[test]
fn selection_is_empty_for_other_panes() {
    let tracks = vec![entry("a", 0)];
    let mut select = SelectMode::default();
    select.enter(SelectPane::Library, Some("a".to_string()));
    assert!(selected_playlist_media_ids(&tracks, &select).is_empty());
}

#[test]
fn playlist_track_key_is_position_and_media_id_and_does_not_collide_for_duplicates() {
    // both position and media id: holds duplicates apart, and a stale position won't resolve.
    let first = entry("media-a", 0);
    let second = entry("media-a", 1);
    let moved = entry("media-a", 3);

    assert_eq!(playlist_track_key(&first), "pl:0:media-a");
    assert_eq!(playlist_track_key(&second), "pl:1:media-a");
    assert_eq!(playlist_track_key(&moved), "pl:3:media-a");
    assert_ne!(playlist_track_key(&first), playlist_track_key(&second));
    assert_ne!(playlist_track_key(&first), playlist_track_key(&moved));
}

use crate::helpers::{format_seconds, format_ticks, wrap_to_width};

#[test]
fn durations_only_grow_an_hours_field_when_they_reach_an_hour() {
    assert_eq!(format_seconds(0), "0:00");
    assert_eq!(format_seconds(9), "0:09");
    assert_eq!(format_seconds(225), "3:45");
    assert_eq!(format_seconds(3599), "59:59");
    assert_eq!(format_seconds(3600), "1:00:00");
    assert_eq!(format_seconds(3753), "1:02:33");
    assert_eq!(format_ticks(225 * 10_000_000), "3:45");
}

#[test]
fn wrapping_measures_columns_not_bytes() {
    // "příliš" is 6 columns but 8 bytes; wrapping on byte length broke a line early for
    // every accented, Cyrillic or CJK lyric
    assert_eq!(wrap_to_width("příliš žluťoučký", 16), vec!["příliš žluťoučký"]);
    assert_eq!(wrap_to_width("příliš žluťoučký", 15), vec!["příliš", "žluťoučký"]);
}

#[test]
fn wrapping_cuts_a_word_wider_than_the_pane() {
    // CJK lyrics have no spaces to break at
    assert_eq!(
        wrap_to_width("夢ならばどれほどよかったでしょう", 10),
        vec!["夢ならばど", "れほどよか", "ったでしょ", "う"]
    );
    assert_eq!(
        wrap_to_width("la supercalifragilistic", 5),
        vec!["la", "super", "calif", "ragil", "istic"]
    );
    // cut between graphemes, never inside one
    assert_eq!(wrap_to_width("e\u{301}e\u{301}e\u{301}", 2), vec!["e\u{301}e\u{301}", "e\u{301}"]);
    // a zero-width word stays on the line
    assert_eq!(wrap_to_width("\u{200b} abcdefgh", 4), vec!["\u{200b}abcd", "efgh"]);
}

#[test]
fn wrapping_never_emits_a_leading_empty_line_or_panics_when_narrow() {
    assert_eq!(wrap_to_width("supercalifragilistic", 5)[0], "super");
    assert_eq!(wrap_to_width("", 20), vec![""]);
    assert_eq!(wrap_to_width("a b", 0), vec!["a b"]);
    // too narrow for a single char
    assert_eq!(wrap_to_width("東京", 1), vec!["東京"]);
}

use crate::helpers::{playlist_add_diff, summarize_names};

fn ids(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

#[test]
fn add_diff_reports_every_entry_the_playlist_gained() {
    let (added, skipped) =
        playlist_add_diff(&ids(&["a"]), &ids(&["a", "b", "c"]), &ids(&["b", "c"]));
    assert_eq!(added, ids(&["b", "c"]));
    assert!(skipped.is_empty());
}

#[test]
fn add_diff_calls_out_tracks_the_server_dropped_as_already_present() {
    // 204 OK but nothing added
    let (added, skipped) = playlist_add_diff(&ids(&["a", "b"]), &ids(&["a", "b"]), &ids(&["a"]));
    assert!(added.is_empty());
    assert_eq!(skipped, ids(&["a"]));
}

#[test]
fn add_diff_treats_repeats_inside_one_request_as_dropped_too() {
    // ids=A,A in one request: the server keeps a single entry
    let (added, skipped) = playlist_add_diff(&ids(&[]), &ids(&["a", "b"]), &ids(&["a", "b", "a"]));
    assert_eq!(added, ids(&["a", "b"]));
    assert_eq!(skipped, ids(&["a"]));
}

#[test]
fn add_diff_counts_duplicate_entries_not_just_distinct_tracks() {
    // a playlist that already holds two copies gains one more, not zero
    let (added, skipped) =
        playlist_add_diff(&ids(&["a", "a"]), &ids(&["a", "a", "a"]), &ids(&["a"]));
    assert_eq!(added, ids(&["a"]));
    assert!(skipped.is_empty());
}

#[test]
fn add_diff_mixes_kept_and_dropped_tracks_of_the_same_request() {
    let (added, skipped) =
        playlist_add_diff(&ids(&["a"]), &ids(&["a", "b"]), &ids(&["a", "b", "b"]));
    assert_eq!(added, ids(&["b"]));
    assert_eq!(skipped, ids(&["a", "b"]));
}

#[test]
fn name_lists_stay_short_enough_for_a_toast() {
    assert_eq!(summarize_names(&ids(&["a", "b"])), "a, b");
    assert_eq!(summarize_names(&ids(&["a", "b", "c"])), "a, b, c");
    assert_eq!(summarize_names(&ids(&["a", "b", "c", "d"])), "a, b, c +1 more");
    assert_eq!(summarize_names(&ids(&["a", "b", "c", "d", "e", "f"])), "a, b, c +3 more");
}

use crate::helpers::Preferences;
use crate::keyboard::ActiveSection;

fn prefs_with_ratios(ratios: (u16, u16, u16)) -> Preferences {
    let mut prefs = Preferences::new(String::new());
    prefs.horizontal_pane_ratios = ratios;
    prefs
}

#[test]
fn pane_widths_are_the_literal_percentages_at_the_reference_width() {
    assert_eq!(prefs_with_ratios((22, 56, 22)).horizontal_pane_widths(200), [44, 112, 44]);
}

#[test]
fn pane_widths_always_fill_the_terminal_exactly() {
    for ratios in [(22, 56, 22), (10, 80, 10), (10, 10, 80), (33, 33, 34), (47, 13, 40)] {
        let prefs = prefs_with_ratios(ratios);
        for width in 0..=500 {
            let widths = prefs.horizontal_pane_widths(width);
            assert_eq!(widths.iter().sum::<u16>(), width, "{:?} at {}", ratios, width);
        }
    }
}

#[test]
fn small_panes_keep_more_of_a_narrow_window_and_less_of_a_wide_one() {
    let prefs = prefs_with_ratios((22, 56, 22));
    let narrow = prefs.horizontal_pane_widths(100);
    let wide = prefs.horizontal_pane_widths(300);
    assert!(narrow[0] > 22, "{:?}", narrow);
    assert!(narrow[1] > narrow[0], "the split must keep its order: {:?}", narrow);
    assert!(wide[0] < 66, "{:?}", wide);
}

#[test]
fn no_pane_gets_narrower_when_the_terminal_grows() {
    for ratios in [(22, 56, 22), (10, 80, 10), (10, 10, 80), (80, 10, 10)] {
        let prefs = prefs_with_ratios(ratios);
        for width in 40..500 {
            let (now, next) =
                (prefs.horizontal_pane_widths(width), prefs.horizontal_pane_widths(width + 1));
            assert!((0..3).all(|i| next[i] >= now[i]), "{:?}: {:?} -> {:?}", ratios, now, next);
        }
    }
}

#[test]
fn every_resize_step_moves_the_panes_until_the_minimum() {
    for width in [80, 100, 140, 200, 320] {
        let mut prefs = prefs_with_ratios((22, 56, 22));
        loop {
            let (ratios, widths) =
                (prefs.horizontal_pane_ratios, prefs.horizontal_pane_widths(width));
            prefs.widen_current_pane(&ActiveSection::List, true, false, width);
            if prefs.horizontal_pane_ratios.1 == 10 {
                break;
            }
            assert_ne!(prefs.horizontal_pane_ratios, ratios, "stuck at {}", width);
            assert!(prefs.horizontal_pane_widths(width)[0] > widths[0], "no change at {}", width);
        }
        let (a, b, c) = prefs.horizontal_pane_ratios;
        assert_eq!(a + b + c, 100);
    }
}

mod paragraph_jump {
    use crate::helpers::paragraph_jump;

    // 0 a, 1 b, 2 _, 3 c, 4 d, 5 _, 6 _, 7 e
    const LINES: [bool; 8] = [false, false, true, false, false, true, true, false];

    #[test]
    fn forward_skips_the_rest_of_the_paragraph_and_the_gap() {
        assert_eq!(paragraph_jump(&LINES, 0, true), Some(3));
        assert_eq!(paragraph_jump(&LINES, 1, true), Some(3));
        assert_eq!(paragraph_jump(&LINES, 4, true), Some(7));
        // from a gap, the paragraph right after it
        assert_eq!(paragraph_jump(&LINES, 5, true), Some(7));
        assert_eq!(paragraph_jump(&LINES, 7, true), None);
    }

    #[test]
    fn backward_goes_to_this_paragraph_then_the_one_before() {
        assert_eq!(paragraph_jump(&LINES, 4, false), Some(3));
        assert_eq!(paragraph_jump(&LINES, 3, false), Some(0));
        assert_eq!(paragraph_jump(&LINES, 7, false), Some(3));
        assert_eq!(paragraph_jump(&LINES, 6, false), Some(3));
        assert_eq!(paragraph_jump(&LINES, 1, false), Some(0));
        assert_eq!(paragraph_jump(&LINES, 0, false), None);
    }

    #[test]
    fn no_gaps_means_no_forward_jump() {
        assert_eq!(paragraph_jump(&[false; 3], 0, true), None);
        assert_eq!(paragraph_jump(&[], 0, true), None);
    }
}
