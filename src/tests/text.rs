//! Tests for src/text.rs: folding, then matching, highlighting and ranking.

use crate::text::{find_all_subsequences, fold, search_ranked_indices, Searchable};
use unicode_normalization::UnicodeNormalization;

#[test]
fn case_and_accents_are_ignored() {
    assert_eq!(fold("Příliš žluťoučký"), "prilis zlutoucky");
    assert_eq!(fold("Nguyễn"), "nguyen");
    assert_eq!(fold("Ёлка"), "елка");
    assert_eq!(fold("İstanbul"), "istanbul");
    assert_eq!(fold("Sıla"), "sila");
    assert_eq!(fold("Μίκης"), fold("ΜΙΚΗΣ"));
}

#[test]
fn special_letters_fold_to_ascii() {
    for (name, typed) in [
        ("Røyksopp", "royksopp"),
        ("Łódź", "lodz"),
        ("Đorđe", "dorde"),
        ("Straße", "strasse"),
        ("Cœur", "coeur"),
        ("Æon", "aeon"),
        ("Þeyr", "theyr"),
        ("Guðmundsson", "gudmundsson"),
    ] {
        assert_eq!(fold(name), typed);
    }
}

#[test]
fn typographic_punctuation_folds_to_ascii() {
    assert_eq!(fold("Don’t Stop"), "don't stop");
    assert_eq!(fold("“Heroes”"), "\"heroes\"");
    assert_eq!(fold("A–B—C‐D"), "a-b-c-d");
    assert_eq!(fold("HUNTER×HUNTER"), "hunterxhunter");
    assert_eq!(fold("Wait…"), "wait...");
}

#[test]
fn composed_and_decomposed_spellings_fold_alike() {
    // files tagged on macOS arrive decomposed
    for name in ["Björk", "가수", "각", "ガーデン", "Nguyễn", "क़िला", "কোলকাতা", "கொடி", "น้ำ"]
    {
        let decomposed: String = name.nfd().collect();
        assert_eq!(fold(&decomposed), fold(name), "{name}");
    }
}

#[test]
fn width_and_compatibility_variants_collapse() {
    assert_eq!(fold("ＬＩＶＥ　２００１"), "live 2001");
    assert_eq!(fold("ｶﾞｰﾃﾞﾝ"), fold("ガーデン"));
    assert_eq!(fold("恋～"), fold("恋〜"));
    assert_eq!(fold("ﬁre"), "fire");
    assert_eq!(fold("ℌ𝔢𝔩𝔩𝔬"), "hello");
}

#[test]
fn katakana_folds_to_hiragana_but_voicing_is_kept() {
    assert_eq!(fold("サカナクション"), fold("さかなくしょん"));
    assert_ne!(fold("か"), fold("が"));
    assert_ne!(fold("は"), fold("ぱ"));
}

#[test]
fn hangul_syllables_stay_whole() {
    assert_eq!(fold("가수"), "가수");
    assert_ne!(fold("가수"), fold("나무"));
    assert_ne!(fold("각"), fold("간"));
}

#[test]
fn vowel_and_tone_marks_are_kept() {
    assert_ne!(fold("น้ำ"), fold("นำ"));
    assert_ne!(fold("कि"), fold("की"));
    assert_ne!(fold("東京"), fold("京都"));
}

#[test]
fn pointing_and_invisible_formatting_are_dropped() {
    assert_eq!(fold("שָׁלוֹם"), "שלום");
    assert_eq!(fold("مُحَمَّد"), "محمد");
    assert_eq!(fold("محمـــد"), "محمد");
    assert_eq!(fold("AC\u{200B}DC"), "acdc");
    assert_eq!(fold("❤\u{FE0F}"), "❤");
}

fn check_ranges(needle: &str, haystack: &str) -> Vec<String> {
    let ranges = find_all_subsequences(needle, haystack);
    let mut last = 0;
    let mut matched = vec![];
    for (start, end) in ranges {
        assert!(last <= start, "{:?} overlaps the previous range in {:?}", (start, end), haystack);
        let _ = &haystack[last..start];
        matched.push(haystack[start..end].to_string());
        last = end;
    }
    let _ = &haystack[last..];
    matched
}

#[test]
fn ranges_index_the_haystack_as_given_not_a_lowercased_copy() {
    assert_eq!(check_ranges("iç", "İstanbul'da çay"), vec!["İ", "ç"]);
    assert_eq!(check_ranges("ny", "İnce çay"), vec!["n", "y"]);
    assert_eq!(check_ranges("i", "İ"), vec!["İ"]);
}

#[test]
fn matching_ignores_case_and_diacritics() {
    assert_eq!(check_ranges("prilis", "Příliš"), vec!["P", "ř", "í", "l", "i", "š"]);
    assert_eq!(check_ranges("ZL", "žluťoučký"), vec!["ž", "l"]);
    assert_eq!(check_ranges("ay", "Çay"), vec!["a", "y"]);
}

#[test]
fn a_needle_that_does_not_fit_matches_nothing() {
    assert!(find_all_subsequences("xyz", "İstanbul").is_empty());
    assert!(find_all_subsequences("ba", "abc").is_empty());
    assert_eq!(find_all_subsequences("", "İstanbul"), vec![]);
}

struct Named(&'static str);
impl Searchable for Named {
    fn id(&self) -> &str {
        self.0
    }
    fn name(&self) -> &str {
        self.0
    }
}

#[test]
fn ranking_prefers_the_tighter_match_and_survives_wide_chars() {
    let items = [Named("Sıla"), Named("İstanbul"), Named("Sokak Lambası")];
    assert_eq!(
        search_ranked_indices(&items, "sla", false)
            .into_iter()
            .map(|i| items[i].0)
            .collect::<Vec<_>>(),
        vec!["Sıla", "Sokak Lambası"]
    );
    assert_eq!(search_ranked_indices(&items, "ist", false), vec![1]);
}

#[test]
fn hangul_syllables_match_only_themselves() {
    // #257
    let items = [Named("가수"), Named("나무"), Named("바다")];
    assert_eq!(search_ranked_indices(&items, "가수", false), vec![0]);
    assert_eq!(search_ranked_indices(&items, "바다", false), vec![2]);
    assert!(find_all_subsequences("が", "ぎ").is_empty());
}

#[test]
fn matches_across_encodings() {
    let decomposed = "\u{1100}\u{1161}\u{1109}\u{116e}";
    assert_eq!(check_ranges("가수", decomposed), vec!["\u{1100}\u{1161}", "\u{1109}\u{116e}"]);
    assert_eq!(check_ranges(decomposed, "가수"), vec!["가", "수"]);
    assert_eq!(check_ranges("bjo\u{308}rk", "Björk"), vec!["B", "j", "ö", "r", "k"]);
    assert_eq!(check_ranges("live", "ＬＩＶＥ"), vec!["Ｌ", "Ｉ", "Ｖ", "Ｅ"]);
    assert_eq!(check_ranges("don't", "Don’t"), vec!["D", "o", "n", "’", "t"]);
    assert_eq!(check_ranges("らいぶ", "ライブ"), vec!["ラ", "イ", "ブ"]);
}

#[test]
fn highlights_cover_whole_graphemes() {
    assert_eq!(check_ranges("boa", "bo\u{302}a"), vec!["b", "o\u{302}", "a"]);
    assert_eq!(check_ranges("น", "น้ำ"), vec!["น้ำ"]);
    assert_eq!(check_ranges("👩", "👨‍👩‍👧"), vec!["👨‍👩‍👧"]);
    // folds to two chars, but is one range
    assert_eq!(check_ranges("ss", "Straße"), vec!["ß"]);
}

fn matched(needle: &str, haystack: &str) -> String {
    find_all_subsequences(needle, haystack)
        .into_iter()
        .map(|(start, end)| &haystack[start..end])
        .collect()
}

#[test]
fn prefers_the_literal_text_over_earlier_scattered_letters() {
    let text = "Tracks of an info log, configured";
    let ranges = find_all_subsequences("config", text);
    let start = text.find("configured").unwrap();
    assert_eq!(ranges.first().unwrap().0, start);
    assert_eq!(ranges.last().unwrap().1, start + "config".len());
}

#[test]
fn scattered_matches_are_pulled_tight() {
    let text = "axxaxb";
    assert_eq!(find_all_subsequences("ab", text), vec![(3, 4), (5, 6)]);
}

#[test]
fn real_words_outrank_letters_scattered_through_a_description() {
    let items = [
        Named("Library: Media Segment Scan (Extracts or obtains media segments from MediaSegment enabled plugins.)"),
        Named("Library: Download missing subtitles (Searches the internet for missing subtitles based on metadata configuration.)"),
        Named("Last.fm: Import Last.fm Loved Tracks (Import favourite tracks for each user with Last.fm accounted configured)"),
        Named("Maintenance: Clean Activity Log (Deletes activity log entries older than the configured age.)"),
        Named("Maintenance: Optimize database (Compacts database and truncates free space. Running this task after scanning the library or doing other changes)"),
        Named("Maintenance: Migrate Trickplay Image Location (Moves existing trickplay files according to the library settings.)"),
        Named("Application: Update Plugins (Downloads and installs updates for plugins that are configured to update automatically.)"),
        Named("Library: Refresh upcoming and missing episodes (TheMovieDb) (Checks TheMovieDb for newly announced episodes and creates virtual entries)"),
    ];
    let order = search_ranked_indices(&items, "config", false);
    assert_eq!(order[..4], [1, 2, 3, 6]);
    assert!(order.len() > 4);
}

#[test]
fn abbreviations_still_find_what_they_abbreviate() {
    for (needle, name) in [
        ("gbl", "Gruvbox Light"),
        ("rhcp", "Red Hot Chili Peppers"),
        ("dsotm", "Dark Side of the Moon"),
        ("wywh", "Wish You Were Here"),
        ("pf", "Pink Floyd"),
    ] {
        assert!(!find_all_subsequences(needle, name).is_empty(), "{needle} in {name}");
    }
}

#[test]
fn a_tight_match_is_found_past_a_wide_one() {
    let text = "g.................b.................l and then gbl";
    assert_eq!(matched("gbl", text), "gbl");
    let start = text.rfind("gbl").unwrap();
    assert_eq!(find_all_subsequences("gbl", text)[0].0, start);
}

#[test]
fn a_tight_fuzzy_match_is_found_past_a_wide_one() {
    let text = "g.................b.................l and g.b.l";
    let ranges = find_all_subsequences("gbl", text);
    assert_eq!(ranges[0].0, text.rfind("g.b.l").unwrap());
}
