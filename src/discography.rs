//! The discography pane's two coordinate systems.
//!
//! `App::tracks` is the model: every track for the current artist, never filtered, with an album
//! header row before each album. `DiscographyView` is what's rendered, after search and collapsing.
//! `State::selected_track` is always a view row, never a model index.
//!
//! Playback resolves selections back to model ranges (see `play_range`), so collapsing can't change
//! what ends up in the queue.
//!
//! The `impl App` block at the bottom builds the model (`group_tracks_into_albums`) and moves the
//! cursor and the collapsed albums over it.
use std::collections::{HashMap, HashSet};
use std::ops::Range;

use chrono::NaiveDate;
use rand::seq::SliceRandom;

use crate::client::{DiscographySong, TempDiscographyAlbum};
use crate::helpers::AlbumCollapseMode;
use crate::keyboard::{ActiveSection, ActiveTab, Selectable};
use crate::text::{self, search_ranked_indices};
use crate::tui::{App, PendingReveal, Sort};

pub const ALBUM_HEADER_PREFIX: &str = "_album_";

impl DiscographySong {
    pub fn is_album_header(&self) -> bool {
        self.id.starts_with(ALBUM_HEADER_PREFIX)
    }

    /// `None` for real tracks. Header rows carry an empty `album_id`, so this is the only way to
    /// get an album id out of one.
    pub fn header_album_id(&self) -> Option<&str> {
        self.id.strip_prefix(ALBUM_HEADER_PREFIX)
    }
}

pub fn header_index(tracks: &[DiscographySong], album_id: &str) -> Option<usize> {
    tracks.iter().position(|t| t.header_album_id() == Some(album_id))
}

/// An album's tracks, header excluded. Relies on `group_tracks_into_albums` emitting each album
/// contiguously, header first.
pub fn album_span(tracks: &[DiscographySong], header_index: usize) -> Range<usize> {
    let start = header_index + 1;
    let end = tracks
        .iter()
        .enumerate()
        .skip(start)
        .find(|(_, t)| t.is_album_header())
        .map(|(i, _)| i)
        .unwrap_or(tracks.len());
    start..end.max(start)
}

/// Whether `row` gets a blank line above: it heads an album, and it or the one before is
/// expanded.
pub fn album_gap(tracks: &[DiscographySong], rows: &[usize], row: usize) -> bool {
    let is_header = |row: usize| tracks[rows[row]].is_album_header();
    row > 0
        && row < rows.len()
        && is_header(row)
        && (!is_header(row - 1) || rows.get(row + 1).is_some_and(|&m| !tracks[m].is_album_header()))
}

/// Where an album's cover goes beside a scrolled discography.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoverSlot {
    /// Model index of the album header.
    pub header: usize,
    /// Window row the visible part starts on.
    pub top: usize,
    /// Height of the whole cover.
    pub rows: usize,
    /// Rows of the cover on screen.
    pub shown: Range<usize>,
}

/// Covers for the albums in `window` (view rows). A cover starts on its header and is as tall
/// as the album's visible rows, up to `max_rows`, so a collapsed album gets a one-row band.
pub fn album_cover_slots(
    tracks: &[DiscographySong],
    rows: &[usize],
    window: Range<usize>,
    max_rows: usize,
) -> Vec<CoverSlot> {
    let is_header = |row: usize| tracks[rows[row]].is_album_header();
    let bottom = window.end.min(rows.len());
    if window.start >= bottom {
        return vec![];
    }
    // the first album's header may be above the window
    let first = (0..=window.start).rev().find(|&r| is_header(r));
    let Some(mut header) = first.or_else(|| (window.start..bottom).find(|&r| is_header(r))) else {
        return vec![];
    };

    let mut slots = vec![];
    while header < bottom {
        let next = (header + 1..rows.len()).find(|&r| is_header(r)).unwrap_or(rows.len());
        let height = (next - header).min(max_rows);
        let (start, end) = (header.max(window.start), (header + height).min(bottom));
        if start < end {
            slots.push(CoverSlot {
                header: rows[header],
                top: start - window.start,
                rows: height,
                shown: start - header..end - header,
            });
        }
        header = next;
    }
    slots
}

/// Use this rather than filtering on `parent_id` — headers share their album's `parent_id`, so a
/// naive filter picks up an unplayable row.
pub fn album_tracks<'a>(tracks: &'a [DiscographySong], album_id: &str) -> Vec<&'a DiscographySong> {
    match header_index(tracks, album_id) {
        Some(h) => tracks[album_span(tracks, h)].iter().collect(),
        None => vec![],
    }
}

/// Owns its buffers and borrows nothing, so callers can still take `&mut self` after building one.
/// The model slice is passed back into the methods that need it.
#[derive(Debug, Clone, Default)]
pub struct DiscographyView {
    /// row -> index into the model
    rows: Vec<usize>,
    /// index into the model -> row, if currently visible
    row_of_model: Vec<Option<usize>>,
}

impl DiscographyView {
    /// Search wins over collapsing: ranking reorders rows across album boundaries anyway, and every
    /// track has to stay reachable by search.
    pub fn build(
        tracks: &[DiscographySong],
        search_term: &str,
        collapsed: &HashSet<String>,
    ) -> Self {
        let rows: Vec<usize> = if !search_term.is_empty() {
            search_ranked_indices(tracks, search_term, false)
        } else if collapsed.is_empty() {
            (0..tracks.len()).collect()
        } else {
            // asking the set per track hashes the album id every time, which on a long
            // discography costs more than the render. Tracks arrive grouped, so carry the
            // answer over and consult the set once per run
            let mut rows = Vec::with_capacity(tracks.len());
            let mut last: Option<(&str, bool)> = None;
            for (i, track) in tracks.iter().enumerate() {
                if track.is_album_header() {
                    rows.push(i);
                    continue;
                }
                let hidden = match last {
                    Some((album_id, hidden)) if album_id == track.album_id => hidden,
                    _ => {
                        let hidden = collapsed.contains(&track.album_id);
                        last = Some((&track.album_id, hidden));
                        hidden
                    }
                };
                if !hidden {
                    rows.push(i);
                }
            }
            rows
        };

        let mut row_of_model = vec![None; tracks.len()];
        for (row, &model) in rows.iter().enumerate() {
            row_of_model[model] = Some(row);
        }

        Self { rows, row_of_model }
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn rows(&self) -> &[usize] {
        &self.rows
    }

    pub fn model_index(&self, row: usize) -> Option<usize> {
        self.rows.get(row).copied()
    }

    pub fn row_of(&self, model_index: usize) -> Option<usize> {
        self.row_of_model.get(model_index).copied().flatten()
    }

    pub fn row_of_id(&self, tracks: &[DiscographySong], id: &str) -> Option<usize> {
        self.row_of(tracks.iter().position(|t| t.id == id)?)
    }

    pub fn track<'a>(
        &self,
        tracks: &'a [DiscographySong],
        row: usize,
    ) -> Option<&'a DiscographySong> {
        self.model_index(row).and_then(|m| tracks.get(m))
    }

    /// The album the cursor is in, as `(row, album id)`. Walks the view, not the model, so
    /// collapsed rows in between don't throw it off.
    pub fn header_at_or_above(
        &self,
        tracks: &[DiscographySong],
        row: usize,
    ) -> Option<(usize, String)> {
        self.rows
            .iter()
            .enumerate()
            .take(row + 1)
            .rev()
            .find_map(|(r, &m)| tracks[m].header_album_id().map(|id| (r, id.to_string())))
    }
}

/// What Enter on `row` enqueues: a header gives its album, a track gives itself plus the rest of
/// the discography. Collapsing is deliberately not consulted.
pub fn play_range(
    tracks: &[DiscographySong],
    view: &DiscographyView,
    row: usize,
) -> Option<Range<usize>> {
    let model_index = view.model_index(row)?;
    if tracks.get(model_index)?.is_album_header() {
        Some(album_span(tracks, model_index))
    } else {
        Some(model_index..tracks.len())
    }
}

impl App {
    /// This will regroup the tracks into albums and assign to self.tracks
    pub fn group_tracks_into_albums(
        &mut self,
        mut tracks: Vec<DiscographySong>,
        album_order: Option<Vec<String>>,
    ) {
        tracks.retain(|s| !s.is_album_header());
        if tracks.is_empty() {
            return;
        }

        let track_id = self.selected_id(Selectable::Track);

        // first we sort the songs by album
        tracks.sort_by(|a, b| a.album_id.cmp(&b.album_id));

        // group the songs by album
        let mut albums: Vec<TempDiscographyAlbum> = vec![];
        let mut current_album = TempDiscographyAlbum { songs: vec![], id: "".to_string() };

        for mut song in tracks {
            // you wouldn't believe the kind of things i have to deal with
            song.name.retain(|c| c != '\t' && c != '\n');
            song.name = song.name.trim().to_string();

            if current_album.id.is_empty() {
                current_album.id = song.album_id.clone();
            }

            // push songs until we find a different album
            if current_album.songs.is_empty() {
                current_album.songs.push(song);
                continue;
            }
            if current_album.songs[0].album_id == song.album_id {
                current_album.songs.push(song);
                continue;
            }
            albums.push(current_album);
            current_album = TempDiscographyAlbum { id: song.album_id.clone(), songs: vec![song] };
        }
        albums.push(current_album);

        // sort the songs within each album by indexnumber
        for album in albums.iter_mut() {
            album.songs.sort_by_key(|a| a.index_number);
        }

        if self.preferences.tracks_sort == Sort::Random {
            if let Some(order) = album_order {
                let order_map: HashMap<&str, usize> =
                    order.iter().enumerate().map(|(i, id)| (id.as_str(), i)).collect();
                let fallback = order_map.len();
                albums.sort_by(|a, b| {
                    let ai = order_map.get(a.id.as_str()).copied().unwrap_or(fallback);
                    let bi = order_map.get(b.id.as_str()).copied().unwrap_or(fallback);
                    ai.cmp(&bi)
                });
            } else {
                let mut rng = rand::rng();
                albums.shuffle(&mut rng);
            }
        } else {
            // (year, full release date) so same-year albums keep their release order
            let release = |album: &TempDiscographyAlbum| -> (u64, String) {
                let original = self.original_albums.iter().find(|a| a.id == album.id);
                let year = Some(album.songs[0].production_year)
                    .filter(|&y| y > 0)
                    .or_else(|| original.map(|a| a.production_year).filter(|&y| y > 0))
                    .or_else(|| album.songs.iter().map(|s| s.production_year).find(|&y| y > 0))
                    .unwrap_or(0);
                let date = original
                    .map(|a| a.premiere_date.clone())
                    .filter(|d| !d.is_empty())
                    .or_else(|| {
                        album
                            .songs
                            .iter()
                            .map(|s| &s.premiere_date)
                            .find(|d| !d.is_empty())
                            .cloned()
                    })
                    .unwrap_or_default();
                (year, date)
            };

            // presort by name to have a consistent order when the release date is the same
            albums.sort_by_cached_key(|a| text::fold(&a.songs[0].album));
            albums.sort_by_cached_key(|a| std::cmp::Reverse(release(a)));

            match self.preferences.tracks_sort {
                Sort::Ascending => {
                    albums.reverse();
                }
                Sort::Descending => {
                    // default
                }
                Sort::Random => {
                    let mut rng = rand::rng();
                    albums.shuffle(&mut rng);
                }
                Sort::Title => {
                    albums.sort_by_cached_key(|a| text::fold(&a.songs[0].album));
                }
                Sort::TitleDesc => {
                    albums.sort_by_cached_key(|a| std::cmp::Reverse(text::fold(&a.songs[0].album)));
                }
                Sort::Duration => {
                    albums.sort_by_key(|al| al.songs.iter().map(|s| s.run_time_ticks).sum::<u64>());
                }
                Sort::DurationDesc => {
                    albums.sort_by_key(|al| {
                        std::cmp::Reverse(al.songs.iter().map(|s| s.run_time_ticks).sum::<u64>())
                    });
                }
                Sort::DateCreated => {
                    albums.sort_by(|a, b| {
                        let parse =
                            |s: &str| NaiveDate::parse_from_str(s, "%Y-%m-%dT%H:%M:%S.%fZ").ok();
                        let amax = a.songs.iter().filter_map(|s| parse(&s.date_created)).max();
                        let bmax = b.songs.iter().filter_map(|s| parse(&s.date_created)).max();
                        match (amax, bmax) {
                            (Some(ad), Some(bd)) => bd.cmp(&ad),
                            (Some(_), None) => std::cmp::Ordering::Less,
                            (None, Some(_)) => std::cmp::Ordering::Greater,
                            (None, None) => std::cmp::Ordering::Equal,
                        }
                    });
                }
                Sort::DateCreatedInverse => {
                    albums.sort_by(|a, b| {
                        let parse =
                            |s: &str| NaiveDate::parse_from_str(s, "%Y-%m-%dT%H:%M:%S.%fZ").ok();
                        let amin = a.songs.iter().filter_map(|s| parse(&s.date_created)).min();
                        let bmin = b.songs.iter().filter_map(|s| parse(&s.date_created)).min();
                        match (amin, bmin) {
                            (Some(ad), Some(bd)) => ad.cmp(&bd),
                            (Some(_), None) => std::cmp::Ordering::Less,
                            (None, Some(_)) => std::cmp::Ordering::Greater,
                            (None, None) => std::cmp::Ordering::Equal,
                        }
                    });
                }
                _ => {}
            }
        }

        let artist = &self.state.current_artist;
        let is_own = |album: &TempDiscographyAlbum| {
            album
                .songs
                .iter()
                .any(|s| s.album_artists.iter().any(|a| a.id == artist.id || a.name == artist.name))
        };
        let own: Vec<bool> = albums.iter().map(is_own).collect();
        // nothing to separate if the artist owns none (or all) of them
        let separate = own.contains(&true) && own.contains(&false);
        let mut albums: Vec<(TempDiscographyAlbum, bool)> =
            albums.into_iter().zip(own.into_iter().map(|o| separate && !o)).collect();
        albums.sort_by_key(|(_, appears_on)| *appears_on);

        // sort over parent_index_number to separate into separate disks
        for (album, _) in albums.iter_mut() {
            album.songs.sort_by_key(|a| a.parent_index_number);
        }

        // now we flatten the albums back into a list of songs
        let mut songs: Vec<DiscographySong> = vec![];
        for (album, appears_on) in albums.into_iter() {
            if album.songs.is_empty() {
                continue;
            }

            // push a dummy song with the album name
            let mut album_song = album.songs[0].clone();
            // let name be Artist - Album - Year
            album_song.name =
                album.songs.iter().map(|s| s.album.clone()).next().unwrap_or_default();
            album_song.id = format!("{}{}", crate::discography::ALBUM_HEADER_PREFIX, album.id);
            album_song.album_artists = album.songs[0].album_artists.clone();
            album_song.album_id = "".to_string();
            album_song.album_artists = vec![];
            album_song.appears_on = appears_on;
            album_song.run_time_ticks = 0;
            album_song.user_data.is_favorite =
                self.original_albums.iter().any(|a| a.id == album.id && a.user_data.is_favorite);
            for song in album.songs.iter() {
                album_song.run_time_ticks += song.run_time_ticks;
            }
            if album_song.production_year == 0 {
                album_song.production_year = self
                    .original_albums
                    .iter()
                    .find(|a| a.id == album.id)
                    .map(|a| a.production_year)
                    .filter(|&y| y > 0)
                    .or_else(|| album.songs.iter().map(|s| s.production_year).find(|&y| y > 0))
                    .unwrap_or(0);
            }
            songs.push(album_song);

            for song in album.songs {
                songs.push(song);
            }
        }

        self.tracks = songs;
        self.reposition_cursor(&track_id, Selectable::Track);
        self.prefetch_album_covers();
    }

    /// Derived fresh every call rather than cached — one pass over `self.tracks`, and a stale
    /// row/model mapping is exactly the bug this type exists to prevent.
    pub fn track_view(&self) -> DiscographyView {
        DiscographyView::build(&self.tracks, &self.state.tracks_search_term, &self.collapsed_albums)
    }

    /// Takes a view row, not an index into `self.tracks` — convert with `DiscographyView::row_of`.
    pub fn select_track_row(&mut self, row: usize) {
        let view = self.track_view();
        if view.is_empty() {
            return;
        }
        let row = row.min(view.len() - 1);
        self.state.selected_track.select(Some(row));
        self.state.tracks_scroll_state =
            self.state.tracks_scroll_state.content_length(view.len()).position(row);
    }

    /// Put the cursor on `id`, expanding its album if hidden. Every "jump to this track" entry
    /// point goes through here so the expand-and-defer dance lives in one place.
    pub fn reveal_track(&mut self, id: &str) {
        if id.is_empty() {
            return;
        }
        // headers are always visible, so targeting one must not expand its album
        if let Some(album_id) = self
            .tracks
            .iter()
            .find(|t| t.id == id)
            .filter(|t| !t.is_album_header())
            .map(|t| t.album_id.clone())
        {
            self.collapsed_albums.remove(&album_id);
        }
        let view = self.track_view();
        if let Some(row) = view.row_of_id(&self.tracks, id) {
            self.select_track_row(row);
        } else if self.discography_load.loading {
            // nothing to land on yet, replay once the fetch returns
            self.pending_reveal = Some(PendingReveal::Track(id.to_string()));
        }
    }

    /// `reveal_track`, with the album's header at the top of the pane.
    pub fn land_on_track(&mut self, id: &str) {
        self.reveal_track(id);
        let row = self.state.selected_track.selected().unwrap_or(0);
        let view = self.track_view();
        if let Some((header_row, _)) = view.header_at_or_above(&self.tracks, row) {
            self.state.selected_track = self.state.selected_track.with_offset(header_row);
        }
    }

    /// First track of `album_id`, with the same deferral as `reveal_track`.
    pub fn reveal_album(&mut self, album_id: &str) {
        if album_id.is_empty() {
            return;
        }
        match crate::discography::album_tracks(&self.tracks, album_id).first().map(|t| t.id.clone())
        {
            Some(id) => self.reveal_track(&id),
            None if self.discography_load.loading => {
                self.pending_reveal = Some(PendingReveal::Album(album_id.to_string()));
            }
            None => {}
        }
    }

    pub(crate) fn discography_album_ids(&self) -> Vec<String> {
        self.tracks.iter().filter_map(|t| t.header_album_id().map(String::from)).collect()
    }

    pub fn apply_default_collapse(&mut self) {
        let album_ids = self.discography_album_ids();
        self.collapsed_albums = match self.preferences.album_collapse_mode {
            AlbumCollapseMode::Expanded => HashSet::new(),
            AlbumCollapseMode::Collapsed => album_ids.into_iter().collect(),
            AlbumCollapseMode::Auto => {
                if album_ids.len() > self.preferences.album_collapse_cutoff {
                    album_ids.into_iter().collect()
                } else {
                    HashSet::new()
                }
            }
        };
    }

    /// Collapse or expand the album the cursor is in. Lands on the header either way, so the row
    /// under the cursor keeps its identity as tracks appear and disappear beneath it.
    pub fn toggle_collapse_album(&mut self) {
        if self.state.active_tab != ActiveTab::Library
            || self.state.active_section != ActiveSection::Tracks
        {
            return;
        }
        let row = self.state.selected_track.selected().unwrap_or(0);
        let view = self.track_view();
        let Some((_, album_id)) = view.header_at_or_above(&self.tracks, row) else {
            return;
        };

        if !self.collapsed_albums.remove(&album_id) {
            self.collapsed_albums.insert(album_id.clone());
        }

        let header_id = format!("{}{}", crate::discography::ALBUM_HEADER_PREFIX, album_id);
        let view = self.track_view();
        if let Some(header_row) = view.row_of_id(&self.tracks, &header_id) {
            self.select_track_row(header_row);
        }
        self.dirty = true;
    }

    /// Collapse every album, or expand them all if they already are.
    pub fn toggle_all_albums_collapse(&mut self) {
        if self.state.active_tab != ActiveTab::Library
            || self.state.active_section != ActiveSection::Tracks
        {
            return;
        }
        let album_ids = self.discography_album_ids();
        if album_ids.is_empty() {
            return;
        }

        // keep the cursor on the same screen row so the list doesn't appear to jump
        let row = self.state.selected_track.selected().unwrap_or(0);
        let screen_row = row.saturating_sub(self.state.selected_track.offset());
        let view = self.track_view();
        let anchor = view.track(&self.tracks, row);
        // a track about to be collapsed away falls back to its album header
        let anchor_id = anchor.map(|t| t.id.clone()).unwrap_or_default();
        let anchor_header_id = anchor
            .filter(|t| !t.is_album_header())
            .map(|t| format!("{}{}", crate::discography::ALBUM_HEADER_PREFIX, t.album_id));

        if album_ids.iter().all(|id| self.collapsed_albums.contains(id)) {
            self.collapsed_albums.clear();
        } else {
            self.collapsed_albums = album_ids.into_iter().collect();
        }

        let view = self.track_view();
        let target = view
            .row_of_id(&self.tracks, &anchor_id)
            .or_else(|| anchor_header_id.and_then(|id| view.row_of_id(&self.tracks, &id)));
        if let Some(target) = target {
            self.select_track_row(target);
            *self.state.selected_track.offset_mut() = target.saturating_sub(screen_row);
        }
        self.dirty = true;
    }
}
