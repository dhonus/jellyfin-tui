/* --------------------------
Generic select mode
    - Lets a list pane mark several items, then act on them all at once
    - What a key means is up to the pane (playlist entry id, media id, ...); it only has to
      be stable for the lifetime of the session
    - A pane opts in by picking a `SelectPane` variant, entering with `SelectMode::enter`
      seeded with the item under the cursor, and rendering markers via `SelectMode::is_selected`
    - The `impl App` block at the bottom enters, leaves and toggles the session for the pane in
      focus
-------------------------- */

use indexmap::IndexSet;

use crate::client::DiscographySong;
use crate::helpers::playlist_track_key;
use crate::keyboard::{ActiveSection, ActiveTab, Selectable};
use crate::text::search_ranked_refs;
use crate::tui::App;

/// Identifies the list pane a select-mode session is bound to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectPane {
    /// Artist's discography in the Library tab
    Library,
    /// Album's tracks in the Albums tab
    Album,
    /// A playlist's tracks in the Playlists tab
    Playlist,
}

impl SelectPane {
    /// Every pane that supports select mode. Used to resolve the current focus back to a pane.
    pub const ALL: [SelectPane; 3] = [SelectPane::Library, SelectPane::Album, SelectPane::Playlist];
}

/// State of a select-mode session.
///
/// What a key means is up to the pane (playlist entry id, media id, ...); it only has to be
/// stable for the lifetime of the session.
#[derive(Debug, Default)]
pub struct SelectMode {
    /// Pane the session is bound to; `None` while inactive.
    active_pane: Option<SelectPane>,
    selected: IndexSet<String>,
}

impl SelectMode {
    pub fn is_active(&self) -> bool {
        self.active_pane.is_some()
    }

    pub fn is_active_in(&self, pane: SelectPane) -> bool {
        self.active_pane == Some(pane)
    }

    /// The pane the session is bound to; `None` while inactive.
    pub fn pane(&self) -> Option<SelectPane> {
        self.active_pane
    }

    /// Enter select mode in `pane`, seeding the selection with the item under the cursor.
    pub fn enter(&mut self, pane: SelectPane, cursor_key: Option<String>) {
        self.active_pane = Some(pane);
        self.selected.clear();
        if let Some(key) = cursor_key.filter(|k| !k.is_empty()) {
            self.selected.insert(key);
        }
    }

    /// Leave select mode, forgetting every marked item.
    pub fn exit(&mut self) {
        self.active_pane = None;
        self.selected.clear();
    }

    /// Mark `key`, or unmark it if it was already marked. No-op while inactive.
    pub fn toggle(&mut self, key: String) {
        if self.active_pane.is_none() || key.is_empty() {
            return;
        }
        if !self.selected.shift_remove(&key) {
            self.selected.insert(key);
        }
    }

    /// Mark every key, or unmark them all if every one is already marked. For rows that stand
    /// for a group, like an album header over its tracks.
    pub fn toggle_all(&mut self, keys: Vec<String>) {
        if self.active_pane.is_none() {
            return;
        }
        let keys: Vec<String> = keys.into_iter().filter(|k| !k.is_empty()).collect();
        if keys.is_empty() {
            return;
        }
        let all_marked = keys.iter().all(|k| self.selected.contains(k));
        for key in keys {
            if all_marked {
                self.selected.shift_remove(&key);
            } else {
                self.selected.insert(key);
            }
        }
    }

    pub fn is_selected(&self, key: &str) -> bool {
        self.selected.contains(key)
    }

    pub fn len(&self) -> usize {
        self.selected.len()
    }

    pub fn is_empty(&self) -> bool {
        self.selected.is_empty()
    }

    /// Every marked key, in insertion order (deterministic, unlike `HashSet`).
    pub fn keys(&self) -> Vec<String> {
        self.selected.iter().cloned().collect()
    }

    /// Every marked key sorted to match `canonical_order` (e.g. album order).
    /// Keys missing from the order keep their insertion order at the end.
    pub fn ordered_keys(&self, canonical_order: &[String]) -> Vec<String> {
        use std::collections::HashMap;
        let position: HashMap<&str, usize> =
            canonical_order.iter().enumerate().map(|(i, k)| (k.as_str(), i)).collect();
        let mut keys = self.keys();
        keys.sort_by_key(|k| position.get(k.as_str()).copied().unwrap_or(usize::MAX));
        keys
    }
}

impl App {
    /// Where each select-mode pane lives; sessions exit when the focus leaves this spot.
    fn select_location(pane: SelectPane) -> (ActiveTab, ActiveSection) {
        match pane {
            SelectPane::Library => (ActiveTab::Library, ActiveSection::Tracks),
            SelectPane::Album => (ActiveTab::Albums, ActiveSection::Tracks),
            SelectPane::Playlist => (ActiveTab::Playlists, ActiveSection::Tracks),
        }
    }

    /// The pane `v` would enter here, or `None` when there is nothing selectable.
    fn select_target_pane(&self) -> Option<SelectPane> {
        self.client.as_ref()?;
        let here = (self.state.active_tab, self.state.active_section);
        let pane = SelectPane::ALL.into_iter().find(|&p| Self::select_location(p) == here)?;

        let usable = match pane {
            SelectPane::Playlist => {
                !self.playlist_editing && !self.playlist_incomplete && !self.playlist_stale
            }
            SelectPane::Library => !self.tracks.is_empty(),
            SelectPane::Album => !self.album_tracks.is_empty(),
        };
        usable.then_some(pane)
    }

    /// The key under the cursor for the given pane; headers and empty lists give `None`.
    fn select_key_under_cursor(&self, pane: SelectPane) -> Option<String> {
        match pane {
            SelectPane::Playlist => self.selected_playlist_track().map(playlist_track_key),
            SelectPane::Library => {
                let row = self.state.selected_track.selected().unwrap_or(0);
                let track = self.track_view().track(&self.tracks, row)?;
                if track.is_album_header() {
                    None
                } else {
                    Some(track.id.clone())
                }
            }
            SelectPane::Album => {
                let key = self.get_id_of_selected(&self.album_tracks, Selectable::AlbumTrack);
                if key.is_empty() {
                    None
                } else {
                    Some(key)
                }
            }
        }
    }

    /// Track ids under the album header at the cursor. Only the discography view has headers.
    fn album_keys_under_cursor(&self, pane: SelectPane) -> Option<Vec<String>> {
        if pane != SelectPane::Library {
            return None;
        }
        let row = self.state.selected_track.selected().unwrap_or(0);
        let album_id = self.track_view().track(&self.tracks, row)?.header_album_id()?;
        let keys: Vec<String> = crate::discography::album_tracks(&self.tracks, album_id)
            .iter()
            .filter(|t| !t.is_album_header())
            .map(|t| t.id.clone())
            .collect();
        (!keys.is_empty()).then_some(keys)
    }

    /// Why `v` did nothing. `None` where there is nothing to explain.
    fn select_blocked_reason(&self) -> Option<&'static str> {
        let here = (self.state.active_tab, self.state.active_section);
        let pane = SelectPane::ALL.into_iter().find(|&p| Self::select_location(p) == here)?;
        if self.client.is_none() {
            return Some("Select mode needs a connection");
        }
        match pane {
            SelectPane::Playlist if self.playlist_incomplete || self.playlist_stale => {
                Some("Playlist is still loading")
            }
            _ => None,
        }
    }

    /// Enter or exit select mode in the current pane. Pressing `v` somewhere else while a session
    /// is active steals the session; pressing it back in that pane exits it.
    pub fn toggle_select_mode(&mut self) {
        let target = self.select_target_pane();
        match (self.select.pane(), target) {
            // the key would otherwise just not work, with nothing said about why
            (None, None) => {
                if let Some(reason) = self.select_blocked_reason() {
                    self.warn(reason);
                }
            }
            (Some(_), None) => self.exit_select_mode(),
            (None, Some(pane)) => self.enter_select_mode(pane),
            (Some(active), Some(target)) => {
                if active == target {
                    self.exit_select_mode();
                } else {
                    self.enter_select_mode(target);
                }
            }
        }
    }

    fn enter_select_mode(&mut self, pane: SelectPane) {
        // a header seeds the whole album
        if let Some(keys) = self.album_keys_under_cursor(pane) {
            self.select.enter(pane, None);
            self.select.toggle_all(keys);
        } else {
            let cursor_key = self.select_key_under_cursor(pane);
            self.select.enter(pane, cursor_key);
        }
        self.dirty = true;
    }

    pub fn exit_select_mode(&mut self) {
        if !self.select.is_active() {
            return;
        }
        self.select.exit();
        self.dirty = true;
    }

    /// Exit select mode once focus leaves the owning pane. Popups act on the selection, so they don't count.
    pub(crate) fn exit_select_if_left(&mut self) {
        let Some(pane) = self.select.pane() else { return };
        if self.state.active_section == ActiveSection::Popup {
            return;
        }
        if (self.state.active_tab, self.state.active_section) != Self::select_location(pane) {
            self.exit_select_mode();
        }
    }

    /// Toggle the item under the cursor in/out of the selection (space / enter in select mode).
    pub fn toggle_select_item(&mut self) {
        let pane = match self.select.pane() {
            Some(pane) => pane,
            None => return,
        };
        // on a header, act on the album
        if let Some(keys) = self.album_keys_under_cursor(pane) {
            self.select.toggle_all(keys);
            self.dirty = true;
            return;
        }
        let Some(key) = self.select_key_under_cursor(pane) else {
            return;
        };
        self.select.toggle(key);
        self.dirty = true;
    }

    /// The track currently under the cursor in the playlist tracks pane, respecting the search
    /// filter. `None` if there is nothing to select.
    fn selected_playlist_track(&self) -> Option<&DiscographySong> {
        let idx = self.state.selected_playlist_track.selected().unwrap_or(0);
        search_ranked_refs(&self.playlist_tracks, &self.state.playlist_tracks_search_term, true)
            .get(idx)
            .copied()
    }
}
