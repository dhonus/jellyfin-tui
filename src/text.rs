/* --------------------------
Comparing names: folding, the fuzzy search in the lists, and sort order.
    - fold() lowercases, strips accents and normalizes how a name was encoded, so search and
      sorting treat "Björk", "BJORK" and a decomposed "Björk" as the same name.
-------------------------- */
use crate::client::Album;
use std::cmp::Ordering;
use unicode_normalization::char::{compose, decompose_compatible, is_combining_mark};
use unicode_segmentation::UnicodeSegmentation;

// ---------- folding ----------

/// Folds `text`, passing each folded char to `emit` with the byte range it came from.
///
/// - lowercases, and folds katakana to hiragana
/// - folds compatibility forms (fullwidth, ligatures) to their plain letters
/// - drops Latin/Greek/Cyrillic accents, Hebrew/Arabic pointing and invisible formatting
/// - respells letters and punctuation that don't decompose (ø → o, ’ → ')
/// - recomposes the rest, so Hangul syllables and voiced kana stay single letters
///
/// Marks that change the word, like Thai tones or Indic vowel signs, are kept.
pub fn fold_each(text: &str, mut emit: impl FnMut(char, (usize, usize))) {
    if text.is_ascii() {
        return text
            .bytes()
            .enumerate()
            .for_each(|(at, b)| emit(b.to_ascii_lowercase() as char, (at, at + 1)));
    }
    // the last char, kept until we know nothing composes with it
    let mut held: Option<(char, (usize, usize))> = None;
    let mut push = |c: char, range: (usize, usize)| {
        // ASCII is never ignored, respelled or composed onto
        if c.is_ascii() {
            if let Some((h, at)) = held.take() {
                emit(h, at);
            }
            return emit(c, range);
        }
        if is_ignored(c) {
            return;
        }
        let c = hiragana(c);
        if let Some((h, at)) = held.take() {
            if let Some(joined) = compose(h, c) {
                held = Some((joined, (at.0, range.1)));
                return;
            }
            emit(h, at);
        }
        match respell(c) {
            Some(spelling) => spelling.chars().for_each(|c| emit(c, range)),
            // can't start a composition
            None if c < '\u{300}' => emit(c, range),
            None => held = Some((c, range)),
        }
    };

    for (start, c) in text.char_indices() {
        let range = (start, start + c.len_utf8());
        match c {
            '\0'..='\x7f' => push(c.to_ascii_lowercase(), range),
            // already composed; held only in case a decomposed final consonant follows
            '가'..='힣' => push(c, range),
            _ => decompose_compatible(c, |c| {
                if c.is_uppercase() {
                    c.to_lowercase().for_each(|c| push(c, range));
                } else {
                    push(c, range);
                }
            }),
        }
    }
    if let Some((c, range)) = held {
        emit(c, range);
    }
}

pub fn fold(text: &str) -> String {
    let mut folded = String::with_capacity(text.len());
    fold_each(text, |c, _| folded.push(c));
    folded
}

/// Optional accents and pointing, and invisible formatting.
fn is_ignored(c: char) -> bool {
    match c as u32 {
        // Latin, Greek and Cyrillic accents, then Hebrew and Arabic pointing
        0x0300..=0x036F
        | 0x0483..=0x0489
        | 0x1AB0..=0x1AFF
        | 0x1DC0..=0x1DFF
        | 0x20D0..=0x20FF
        | 0xFE20..=0xFE2F
        | 0x0591..=0x05C7
        | 0x0610..=0x061A
        | 0x064B..=0x065F
        | 0x0670
        | 0x06D6..=0x06ED
        | 0x0898..=0x089F
        | 0x08CA..=0x08FF => is_combining_mark(c),
        // Arabic tatweel
        0x0640 => true,
        // soft hyphen, zero-width and directional controls, variation selectors
        0x00AD
        | 0x061C
        | 0x180B..=0x180F
        | 0x200B..=0x200F
        | 0x202A..=0x202E
        | 0x2060..=0x206F
        | 0xFE00..=0xFE0F
        | 0xFEFF
        | 0xE0000..=0xE0FFF => true,
        _ => false,
    }
}

fn hiragana(c: char) -> char {
    match c {
        'ァ'..='ヶ' | 'ヽ' | 'ヾ' => char::from_u32(c as u32 - 0x60).unwrap_or(c),
        _ => c,
    }
}

/// Letters and punctuation with no decomposition, spelled as typed on a plain keyboard.
fn respell(c: char) -> Option<&'static str> {
    Some(match c {
        'ß' => "ss",
        'æ' => "ae",
        'œ' => "oe",
        'þ' => "th",
        'ø' => "o",
        'đ' | 'ð' => "d",
        'ł' => "l",
        'ħ' => "h",
        'ı' => "i",
        'ŧ' => "t",
        'ς' => "σ",
        '‘' | '’' | '‚' | '‛' | 'ʼ' | '′' => "'",
        '“' | '”' | '„' | '‟' => "\"",
        '‐' | '‒' | '–' | '—' | '―' | '−' => "-",
        '〜' => "~",
        '×' => "x",
        _ => return None,
    })
}

// ---------- search ----------

/// Widens ascending byte `ranges` to whole graphemes and drops the duplicates that leaves, so
/// a highlight never splits an accent from its letter or an emoji sequence apart.
fn snap_to_graphemes(text: &str, ranges: &mut Vec<(usize, usize)>) {
    if text.is_ascii() {
        return;
    }
    let mut graphemes = text.grapheme_indices(true).map(|(at, g)| (at, at + g.len()));
    let mut grapheme = graphemes.next();
    let mut covered = 0;
    ranges.retain_mut(|range| {
        while grapheme.is_some_and(|(_, end)| end <= range.0) {
            grapheme = graphemes.next();
        }
        if let Some((start, _)) = grapheme {
            range.0 = start;
        }
        while grapheme.is_some_and(|(_, end)| end < range.1) {
            grapheme = graphemes.next();
        }
        if let Some((_, end)) = grapheme {
            range.1 = end;
        }
        range.0 = range.0.max(covered);
        covered = covered.max(range.1);
        range.0 < range.1
    });
}

fn tightest_match(needle: &[char], haystack: &[(char, (usize, usize))]) -> Option<Vec<usize>> {
    let mut best: Option<Vec<usize>> = None;
    let mut from = 0;
    while let Some(end) = needle.iter().try_fold(from, |at, wanted| {
        Some(at + haystack.get(at..)?.iter().position(|(c, _)| c == wanted)? + 1)
    }) {
        let mut picked = Vec::with_capacity(needle.len());
        let mut at = end;
        for wanted in needle.iter().rev() {
            at = haystack[..at].iter().rposition(|(c, _)| c == wanted)?;
            picked.push(at);
        }
        picked.reverse();

        let spread = |positions: &[usize]| positions[positions.len() - 1] - positions[0];
        if best.as_ref().is_none_or(|current| spread(&picked) < spread(current)) {
            best = Some(picked);
        }
        from = at + 1;
    }
    best
}

/// Byte ranges of `haystack` matching the folded `needle`: a literal match if there is one,
/// otherwise the tightest subsequence. `folded` is a buffer reused across calls.
fn match_ranges(
    needle: &[char],
    haystack: &str,
    folded: &mut Vec<(char, (usize, usize))>,
) -> Vec<(usize, usize)> {
    if needle.is_empty() {
        return Vec::new();
    }
    folded.clear();
    fold_each(haystack, |c, range| folded.push((c, range)));

    let literal = folded
        .windows(needle.len())
        .find(|window| window.iter().zip(needle).all(|((c, _), n)| c == n));
    match literal {
        Some(window) => window.iter().map(|(_, range)| *range).collect(),
        None => tightest_match(needle, folded)
            .map(|picked| picked.into_iter().map(|i| folded[i].1).collect())
            .unwrap_or_default(),
    }
}

/// Byte ranges of `haystack` matched by `needle`, for highlighting.
pub fn find_all_subsequences(needle: &str, haystack: &str) -> Vec<(usize, usize)> {
    if needle.is_empty() {
        return Vec::new();
    }
    let needle: Vec<char> = fold(needle).chars().collect();
    let mut folded = Vec::with_capacity(haystack.len());
    let mut matched = match_ranges(&needle, haystack, &mut folded);
    snap_to_graphemes(haystack, &mut matched);
    matched
}

/// Anything searchable by name: artists, albums, tracks, playlists, popup options.
pub trait Searchable {
    fn id(&self) -> &str;
    fn name(&self) -> &str;
}

/// Indices of the items matching `search_term`, tightest match first.
pub fn search_ranked_indices<T: Searchable>(
    items: &[T],
    search_term: &str,
    empty_returns_all: bool,
) -> Vec<usize> {
    if empty_returns_all && search_term.is_empty() {
        return (0..items.len()).collect();
    }

    let needle: Vec<char> = fold(search_term).chars().collect();
    let mut folded = Vec::new();

    let mut scored: Vec<(usize, usize)> = items
        .iter()
        .enumerate()
        .filter_map(|(i, item)| {
            let matched = match_ranges(&needle, item.name(), &mut folded);
            Some((i, matched.last()?.1 - matched.first()?.0))
        })
        .collect();

    scored.sort_by_key(|&(_, score)| score);
    scored.into_iter().map(|(i, _)| i).collect()
}

pub fn search_ranked_refs<'a, T: Searchable>(
    items: &'a [T],
    search_term: &str,
    empty_returns_all: bool,
) -> Vec<&'a T> {
    search_ranked_indices(items, search_term, empty_returns_all)
        .into_iter()
        .map(|i| &items[i])
        .collect()
}

// ---------- sorting ----------

/// The folded name without a leading "the", "an" or "a".
pub(crate) fn sort_key(name: &str) -> String {
    let key = fold(name);
    let key = key.trim_start();
    let key = ["the ", "an ", "a "].iter().find_map(|a| key.strip_prefix(a)).unwrap_or(key);
    key.trim_start().to_string()
}

/// For sorting a long list, use `sort_by_cached_key` with [`sort_key`] instead.
pub(crate) fn compare(a: &str, b: &str) -> Ordering {
    sort_key(a).cmp(&sort_key(b))
}

/// First album artist, then title. Albums without an artist go last.
pub(crate) fn album_artist_key(album: &Album) -> (bool, String, String) {
    let artist = album.album_artists.first();
    (artist.is_none(), artist.map(|a| sort_key(&a.name)).unwrap_or_default(), sort_key(&album.name))
}

/// The letter a name is filed under, for jumping between letters.
pub(crate) fn initial(name: &str) -> Option<char> {
    sort_key(name).chars().next()
}
