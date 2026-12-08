/* --------------------------
Keyboard related functions
    - The entry point for handling keyboard events is the `process_terminal_events` function
    - Handles all key events - movement within the program, seeking, volume control, etc.
    - Also used for searching
-------------------------- */
use crate::{
    client::{Album, DiscographySong},
    database::{
        database::{
            t_discography_updater, t_playlist_updater, Command, DownloadCommand, RemoveCommand,
            Status,
        },
        extension::DownloadStatus,
    },
    text,
    tui::App,
};
use std::borrow::Cow;
use std::sync::Arc;

use crate::database::extension::{
    get_album_tracks, get_discography, get_playlist_tracks, set_favorite_album,
    set_favorite_artist, set_favorite_playlist, set_favorite_track,
};
use crate::discography::{self, DiscographyView};
use crate::mpv::SeekFlag;
use crate::select::SelectPane;
use crate::text::{search_ranked_indices, search_ranked_refs};

use crate::text::Searchable;
use crokey::{key, KeyCombination};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind};
use indexmap::IndexMap;
use ratatui::widgets::ScrollbarState;
use serde::{Deserialize, Serialize};
use std::io;
use std::time::Duration;
use strum::EnumIter;

#[derive(EnumIter, Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Action {
    /// Jump to tab by index (1-based)
    Tab(u8),
    /// Go up 1 in the current list
    Up,
    /// Go down 1 in the current list
    Down,
    /// Jump up/down N in the current list. Positive values go down, negatives go up.
    Jump(i64),
    /// PageUp
    PageUp,
    /// PageDown
    PageDown,
    /// Go all the way up
    JumpFirst,
    /// Go all the way down
    JumpLast,
    /// Jump forward alphabetically or logically in a list.
    /// E.g. jump the next album in discography, jump to next artist starting with a different letter, etc.
    JumpForward,
    /// The opposite of JumpForward
    JumpBackward,
    /// Focus primary group or cycle within it
    CyclePrimaryPanes,
    /// Focus secondary group or cycle within it
    CycleSecondaryPanes,
    /// Jump to next pane sequentially (regardless of group)
    NextPane,
    /// Jump to previous pane sequentially (regardless of group)
    PreviousPane,

    /// Mark item as favorite / toggle favorite
    ToggleFavorite,
    /// Download item (if not downloaded)
    Download,
    /// Remove downloaded item
    RemoveDownload,

    /// Move current item up (relocate)
    MoveItemUp,
    /// Move current item down (relocate)
    MoveItemDown,
    /// Push to START of temporary queue
    QueueTempFront,
    /// Push to END of temporary queue
    QueueTempBack,
    /// Push to END of main queue
    QueueAppend,
    /// Clear the temporary queue
    ClearTempQueue,
    /// Play all tracks from the current list (discography / album / playlist), respecting shuffle
    PlayAll,

    /// Play / pause
    PlayPause,
    /// Stop playback
    Stop,
    /// Next track
    Next,
    /// Previous track
    Previous,
    /// Seek forward by N seconds. By default comes with Seek(5 / -5) and Seek(60 / -60), but can be arbitrary
    Seek(i64),
    /// Louder
    Volume(i64),
    /// Cycle repeat modes (Off -> All -> One -> Radio -> Off)
    Repeat,
    /// Cycle radio mode (if currently playing a radio, switch to the next radio mode. If not, enable radio)
    CycleRadio,
    /// Shuffle / unshuffle
    Shuffle,
    /// Global shuffle (shuffle the entire library, ignoring current queue and playlist)
    GlobalShuffle,
    /// Toggle transcoding on/off
    ToggleTranscode,

    /// Type a character - e.g. for searching
    Type(char),
    /// Backspace - e.g. delete last character of search term
    DeleteBack,
    /// Delete - e.g. delete search term, delete current from queue, etc.
    Delete,
    /// Enable local searching within the active pane
    SearchLocally,

    /// Default accept action - e.g. play selected track, open selected album, etc.
    Enter,
    /// Cancel a temporary state. For example during editing, searching, or when a popup is open.
    Cancel,
    /// Toggle help
    Help,
    /// Open a popup (context-sensitive)
    Popup,
    /// Open the global popup with additional settings
    GlobalPopup,
    /// Widen current pane
    WidenPane,
    /// Shrink current pane
    ShrinkPane,
    /// Make current pane taller
    HeightenPane,
    /// Make current pane shorter
    ShortenPane,
    /// Toggle zen mode (fullscreen player view)
    ZenMode,

    /// Exit the app
    Quit,
    /// Arbitrary shell command
    Shell(String),
    /// Reset state
    Reset,
    /// Collapse or expand the album under the cursor in the discography pane
    CollapseAlbum,
    /// Collapse every album in the discography pane, or expand them all
    CollapseAllAlbums,
    /// Toggle select mode in the current tracks pane, to act on multiple tracks at once
    ToggleSelectMode,
}

impl Action {
    pub fn description(&self) -> Cow<'static, str> {
        match self {
            // Navigation
            Action::Tab(i) => Cow::Owned(format!("Switch to tab {}", i)),
            Action::Up => Cow::Borrowed("Move up"),
            Action::Down => Cow::Borrowed("Move down"),
            Action::Jump(lines) => {
                if *lines < 0 {
                    Cow::Owned(format!("Jump up {} lines", lines.abs()))
                } else {
                    Cow::Owned(format!("Jump down {} lines", lines))
                }
            }
            Action::PageUp => Cow::Borrowed("Page up"),
            Action::PageDown => Cow::Borrowed("Page down"),
            Action::JumpFirst => Cow::Borrowed("Jump to first item"),
            Action::JumpLast => Cow::Borrowed("Jump to last item"),
            Action::JumpForward => Cow::Borrowed("Jump forward"),
            Action::JumpBackward => Cow::Borrowed("Jump backward"),
            Action::CyclePrimaryPanes => Cow::Borrowed("Cycle focus between primary panes"),
            Action::CycleSecondaryPanes => Cow::Borrowed("Cycle focus between secondary panes"),
            Action::NextPane => Cow::Borrowed("Next pane (sequential)"),
            Action::PreviousPane => Cow::Borrowed("Previous pane (sequential)"),
            // Library
            Action::ToggleFavorite => Cow::Borrowed("Toggle favorite"),
            Action::Download => Cow::Borrowed("Download"),
            Action::RemoveDownload => Cow::Borrowed("Remove download"),
            // Queue
            Action::MoveItemUp => Cow::Borrowed("Move item up"),
            Action::MoveItemDown => Cow::Borrowed("Move item down"),
            Action::QueueTempFront => Cow::Borrowed("Queue at front of temporary queue"),
            Action::QueueTempBack => Cow::Borrowed("Queue at end of temporary queue"),
            Action::QueueAppend => Cow::Borrowed("Queue at end of main queue"),
            Action::ClearTempQueue => Cow::Borrowed("Clear temporary queue"),
            Action::PlayAll => Cow::Borrowed("Play all (discography / album / playlist)"),
            // Playback
            Action::PlayPause => Cow::Borrowed("Play / Pause"),
            Action::Stop => Cow::Borrowed("Stop playback"),
            Action::Next => Cow::Borrowed("Next track"),
            Action::Previous => Cow::Borrowed("Previous track"),
            Action::Seek(secs) => {
                if *secs >= 0 {
                    Cow::Owned(format!("Seek forward {}s", secs))
                } else {
                    Cow::Owned(format!("Seek backward {}s", secs.abs()))
                }
            }
            Action::Volume(delta) => Cow::Owned(format!(
                "{} volume by {}%",
                if *delta >= 0 { "Increase" } else { "Decrease" },
                delta.abs()
            )),
            Action::Shuffle => Cow::Borrowed("Toggle shuffle"),
            Action::GlobalShuffle => Cow::Borrowed("Global shuffle"),
            Action::ToggleTranscode => Cow::Borrowed("Toggle transcoding"),
            Action::Repeat => Cow::Borrowed("Cycle repeat mode"),
            Action::CycleRadio => Cow::Borrowed("Change radio mode (Random, Similar, Continues)"),
            // Input
            Action::Type(c) => Cow::Owned(format!("Type '{}'", c)),
            Action::DeleteBack => Cow::Borrowed("Delete character"),
            Action::Delete => Cow::Borrowed("Delete selected item"),
            Action::SearchLocally => Cow::Borrowed("Search in current pane"),
            // UI
            Action::Enter => Cow::Borrowed("Confirm / Play"),
            Action::Cancel => Cow::Borrowed("Cancel / Back"),
            Action::Popup => Cow::Borrowed("Open popup"),
            Action::GlobalPopup => Cow::Borrowed("Open global popup"),
            Action::WidenPane => Cow::Borrowed("Increase pane width (normal mode)"),
            Action::ShrinkPane => Cow::Borrowed("Shrink pane width (normal mode)"),
            Action::HeightenPane => Cow::Borrowed("Increase pane height (vertical mode)"),
            Action::ShortenPane => Cow::Borrowed("Shrink pane height (vertical mode)"),
            Action::ZenMode => Cow::Borrowed("Toggle zen mode"),
            Action::Help => Cow::Borrowed("Open help"),
            // System
            Action::Quit => Cow::Borrowed("Quit application"),
            Action::Shell(cmd) => Cow::Owned(format!("Run shell command: {}", cmd)),
            Action::Reset => Cow::Borrowed("Reset state"),
            Action::CollapseAlbum => Cow::Borrowed("Collapse / expand selected album"),
            Action::CollapseAllAlbums => Cow::Borrowed("Collapse / expand all albums"),
            Action::ToggleSelectMode => Cow::Borrowed("Select mode / select under cursor"),
        }
    }

    pub fn category(&self) -> ActionCategory {
        match self {
            Action::Tab(_)
            | Action::Up
            | Action::Down
            | Action::Jump(_)
            | Action::PageUp
            | Action::PageDown
            | Action::JumpFirst
            | Action::JumpLast
            | Action::JumpForward
            | Action::JumpBackward
            | Action::CyclePrimaryPanes
            | Action::CycleSecondaryPanes
            | Action::NextPane
            | Action::PreviousPane => ActionCategory::Navigation,

            Action::ToggleFavorite | Action::Download | Action::RemoveDownload => {
                ActionCategory::Library
            }

            Action::MoveItemUp
            | Action::MoveItemDown
            | Action::QueueTempFront
            | Action::QueueTempBack
            | Action::QueueAppend
            | Action::ClearTempQueue
            | Action::PlayAll => ActionCategory::Queue,

            Action::PlayPause
            | Action::Stop
            | Action::Next
            | Action::Previous
            | Action::Seek(_)
            | Action::Volume(_)
            | Action::Repeat
            | Action::CycleRadio
            | Action::Shuffle
            | Action::GlobalShuffle
            | Action::ToggleTranscode => ActionCategory::Playback,

            Action::Type(_) | Action::DeleteBack | Action::Delete | Action::SearchLocally => {
                ActionCategory::Input
            }

            Action::Enter
            | Action::Cancel
            | Action::Help
            | Action::Popup
            | Action::GlobalPopup
            | Action::WidenPane
            | Action::ShrinkPane
            | Action::HeightenPane
            | Action::ShortenPane
            | Action::ZenMode
            | Action::CollapseAlbum
            | Action::CollapseAllAlbums
            | Action::ToggleSelectMode => ActionCategory::UI,

            Action::Quit | Action::Shell(_) | Action::Reset => ActionCategory::System,
        }
    }

    pub fn is_concrete(&self) -> bool {
        !matches!(
            self,
            Action::Jump(_)
                | Action::Seek(_)
                | Action::Volume(_)
                | Action::Shell(_)
                | Action::Type(_)
                | Action::Tab(_)
        )
    }

    pub fn to_config_string(&self) -> String {
        serde_yaml::to_string(self).unwrap_or_default().trim().to_string()
    }
}

const DEFAULT_BINDINGS: &[(KeyCombination, Action)] = &[
    (key!(ctrl - c), Action::Quit),
    // tabs are 1-based
    (key!(1), Action::Tab(1)),
    (key!(2), Action::Tab(2)),
    (key!(3), Action::Tab(3)),
    (key!(4), Action::Tab(4)),
    // up
    (key!(k), Action::Up),
    (key!(up), Action::Up),
    // down
    (key!(j), Action::Down),
    (key!(down), Action::Down),
    // jump
    (key!(ctrl - u), Action::Jump(-20)),
    (key!(ctrl - d), Action::Jump(20)),
    // navigation
    (key!(enter), Action::Enter),
    (key!(esc), Action::Cancel),
    (key!('?'), Action::Help),
    // text editing
    (key!(backspace), Action::DeleteBack),
    (key!(delete), Action::Delete),
    // local search
    (key!('/'), Action::SearchLocally),
    // seeking
    (key!(left), Action::Seek(-5)),
    (key!(right), Action::Seek(5)),
    (key!(','), Action::Seek(-60)),
    (key!('.'), Action::Seek(60)),
    // visual panes
    (key!(tab), Action::CyclePrimaryPanes),
    (key!(shift - backtab), Action::CycleSecondaryPanes),
    (key!('l'), Action::NextPane),
    (key!('h'), Action::PreviousPane),
    // pane resizing
    (key!(ctrl - right), Action::WidenPane),
    (key!(ctrl - left), Action::ShrinkPane),
    (key!(ctrl - l), Action::WidenPane),
    (key!(ctrl - h), Action::ShrinkPane),
    (key!(ctrl - up), Action::HeightenPane),
    (key!(ctrl - down), Action::ShortenPane),
    (key!(ctrl - k), Action::HeightenPane),
    (key!(ctrl - j), Action::ShortenPane),
    // playback
    (key!('n'), Action::Next),
    (key!(shift - n), Action::Previous),
    (key!(space), Action::PlayPause),
    (key!(x), Action::Stop),
    (key!(ctrl - x), Action::Reset),
    (key!(shift - t), Action::ToggleTranscode),
    (key!('+'), Action::Volume(5)),
    (key!('-'), Action::Volume(-5)),
    (key!(shift - up), Action::MoveItemUp),
    (key!(shift - down), Action::MoveItemDown),
    (key!(shift - k), Action::MoveItemUp),
    (key!(shift - j), Action::MoveItemDown),
    (key!(pageup), Action::PageUp),
    (key!(pagedown), Action::PageDown),
    (key!(home), Action::JumpFirst),
    (key!(end), Action::JumpLast),
    (key!('g'), Action::JumpFirst),
    (key!(shift - g), Action::JumpLast),
    (key!('a'), Action::JumpForward),
    (key!(shift - a), Action::JumpBackward),
    // queue
    (key!(ctrl - enter), Action::QueueTempFront),
    (key!(shift - enter), Action::QueueTempBack),
    (key!(alt - enter), Action::PlayAll),
    (key!(ctrl - e), Action::QueueTempFront),
    (key!('e'), Action::QueueTempBack),
    (key!(shift - e), Action::ClearTempQueue),
    // row commands
    (key!('f'), Action::ToggleFavorite),
    (key!(shift - d), Action::RemoveDownload),
    (key!('d'), Action::Download),
    // global commands
    (key!(r), Action::Repeat),
    (key!(shift - r), Action::CycleRadio),
    (key!(s), Action::Shuffle),
    (key!(shift - s), Action::GlobalShuffle),
    // popups
    (key!(shift - p), Action::GlobalPopup),
    (key!('p'), Action::Popup),
    // zen mode
    (key!('z'), Action::ZenMode),
    // album collapsing
    (key!('o'), Action::CollapseAlbum),
    (key!(shift - o), Action::CollapseAllAlbums),
    // playlist select mode
    (key!('v'), Action::ToggleSelectMode),
];

pub fn try_load_keymap(
    config: &serde_yaml::Value,
) -> Result<IndexMap<KeyCombination, Action>, serde_yaml::Error> {
    let keymap_inherit = config.get("keymap_inherit").and_then(|v| v.as_bool()).unwrap_or(true);

    let mut keymap: IndexMap<KeyCombination, Action> =
        if keymap_inherit { DEFAULT_BINDINGS.iter().cloned().collect() } else { IndexMap::new() };

    if let Some(value) = config.get("keymap") {
        let overrides: IndexMap<KeyCombination, Option<Action>> =
            serde_yaml::from_value(value.to_owned())?;

        let overridden_actions: std::collections::HashSet<Action> =
            overrides.values().filter_map(|v| v.clone()).collect();

        if keymap_inherit {
            keymap.retain(|_, action| !overridden_actions.contains(action));
        }

        for (key, action) in overrides {
            match action {
                Some(action) => {
                    keymap.insert(key, action);
                }
                None => {
                    keymap.swap_remove(&key);
                }
            }
        }
    }

    Ok(keymap)
}

impl App {
    /// Poll for events and handle them
    pub async fn process_terminal_events(&mut self) -> io::Result<()> {
        // input cuts the wait short. No wait with a frame owed, a short one mid-fade
        let mut timeout = if self.dirty {
            Duration::ZERO
        } else {
            match self.recent_input_activity.elapsed().as_millis() {
                0..=300 => Duration::ZERO,
                301..=2000 => Duration::from_millis(2),
                _ if self.theme.is_lerping(self.auto_color_fade_ms) => Duration::from_millis(14),
                _ => Duration::from_millis(48),
            }
        };

        while event::poll(timeout)? {
            // drain the rest without waiting
            timeout = Duration::ZERO;
            match event::read()? {
                Event::Key(k) => {
                    self.recent_input_activity = tokio::time::Instant::now();
                    self.process_key_event(k).await;
                }
                Event::Mouse(_) => {
                    self.recent_input_activity = tokio::time::Instant::now();
                }
                Event::Resize(c, r) => {
                    self.refresh_picker_font_size();
                    self.refresh_cover_art().await;
                    if c == self.last_term_size.0 && r == self.last_term_size.1 {
                        // Size hasn't changed. Do a full redraw in case we are running under a terminal
                        // session manager which just restored  the session.
                        self.dirty_clear = true;
                    } else {
                        // Size has changed. So redraw whatever needs to be redrawn.
                        self.dirty = true;
                    }
                    self.last_term_size = (c, r);
                }
                _ => {}
            }
        }
        self.exit_select_if_left();

        Ok(())
    }

    pub async fn process_key_event(&mut self, key_event: KeyEvent) {
        if key_event.kind == KeyEventKind::Release {
            return;
        }
        let combo = KeyCombination::from(key_event);

        // handle searching in help menu
        if self.help_searching {
            if let KeyCode::Char(c) = key_event.code {
                self.dirty = true;
                self.help_search.push(c);
                return;
            }
        }

        // if inputting text, treat any Char events as text input - convert to Type(c)
        if self.locally_searching || self.popup.editing || self.searching {
            if let KeyCode::Char(c) = key_event.code {
                self.dirty = true;
                let action = Action::Type(c);
                if self.state.active_section == ActiveSection::Popup {
                    self.process_popup_action(&action).await;
                    return;
                } else if self.state.active_tab == ActiveTab::Search {
                    self.process_search_tab_action(&action).await;
                }
                self.route_local_search(&action).await;
                return;
            }
        }

        if self.sleep_timer_is_fading() {
            self.clear_sleep_timer().await;
        }

        if let Some(action) = self.keymap.get(&combo).cloned() {
            self.dirty = true;
            self.route_action(&action).await;
        }
    }

    async fn route_action(&mut self, action: &Action) {
        if self.state.active_section == ActiveSection::Popup {
            self.process_popup_action(action).await;
            return;
        }
        if self.locally_searching {
            self.route_local_search(action).await;
            return;
        }

        if self.show_help {
            if self.help_searching {
                match action {
                    Action::Down => self.state.help_scroll_state.next(),
                    Action::Up => self.state.help_scroll_state.prev(),
                    Action::JumpFirst => self.state.help_scroll_state.first(),
                    Action::JumpLast => self.state.help_scroll_state.last(),
                    Action::Cancel => {
                        self.help_search.clear();
                        self.help_searching = false;
                    }
                    Action::Delete => {
                        self.help_search.clear();
                    }
                    Action::DeleteBack => {
                        self.help_search.pop();
                    }
                    _ => {}
                }
                return;
            }
            match action {
                Action::Down => self.state.help_scroll_state.next(),
                Action::Up => self.state.help_scroll_state.prev(),
                Action::Jump(lines) => self.jump(*lines),
                Action::JumpFirst => self.state.help_scroll_state.first(),
                Action::JumpLast => self.state.help_scroll_state.last(),
                Action::Cancel | Action::Help => self.show_help = false,
                Action::SearchLocally => self.help_searching = true,
                _ => {}
            }
            return;
        }

        if self.playlist_editing {
            match action {
                Action::Enter => self.commit_playlist_edit().await,
                Action::Cancel => self.cancel_playlist_edit(),
                Action::Down => self.move_playlist_edit_step(1),
                Action::Up => self.move_playlist_edit_step(-1),
                Action::MoveItemDown => self.move_playlist_edit_step(1),
                Action::MoveItemUp => self.move_playlist_edit_step(-1),
                _ => {
                    let confirm = self.key_hint(&Action::Enter, "<Enter>");
                    let cancel = self.key_hint(&Action::Cancel, "<Esc>");
                    self.warn(format!("Reordering: {} to confirm, {} to cancel", confirm, cancel));
                    return;
                }
            }
            return;
        }

        self.exit_select_if_left();
        if let Some(pane) = self.select.pane() {
            match action {
                Action::Cancel => {
                    self.exit_select_mode();
                    return;
                }
                // `v` keeps its meaning from entry. Esc is the exit; a second one just
                // meant discarding the selection by accident
                Action::ToggleSelectMode => {
                    self.toggle_select_item();
                    return;
                }
                Action::PlayPause | Action::Enter => {
                    self.toggle_select_item();
                    return;
                }
                Action::Delete => {
                    if pane == SelectPane::Playlist {
                        self.request_playlist_selection_removal();
                    }
                    return;
                }
                Action::MoveItemUp | Action::MoveItemDown => return,
                Action::Popup => {
                    self.request_popup(false).await;
                    return;
                }
                // navigation keeps working while selecting
                Action::Up => {
                    self.select_previous();
                    return;
                }
                Action::Down => {
                    self.select_next();
                    return;
                }
                Action::Jump(lines) => {
                    self.jump(*lines);
                    return;
                }
                Action::PageUp => {
                    self.page_up();
                    return;
                }
                Action::PageDown => {
                    self.page_down();
                    return;
                }
                Action::JumpFirst => {
                    self.go_first();
                    return;
                }
                Action::JumpLast => {
                    self.go_last();
                    return;
                }
                Action::JumpForward => {
                    self.jump_forward();
                    return;
                }
                Action::JumpBackward => {
                    self.jump_backward();
                    return;
                }
                Action::Quit => {
                    self.exit().await;
                    return;
                }
                Action::Help => {
                    self.show_help();
                    return;
                }
                Action::GlobalPopup => {
                    self.request_popup(true).await;
                    return;
                }
                // everything else (e.g. CollapseAlbum) falls
                // through to the normal keymap below
                _ => {}
            }
        }

        if self.zen_mode {
            match action {
                Action::Cancel | Action::ZenMode => self.zen_mode = false,
                Action::Quit => self.exit().await,
                Action::PlayPause => self.play_pause().await,
                Action::Next => self.next().await,
                Action::Previous => self.previous().await,
                Action::Seek(secs) => self.execute_seek(*secs).await,
                Action::Volume(delta) => self.volume_delta(*delta).await,
                Action::ToggleFavorite => {
                    let current = self.state.current_playback_state.current_index;
                    self.toggle_favorite_queue_item(current).await;
                }

                Action::Up => {}
                Action::Down => {}
                _ => {}
            }
            return;
        }

        if self.state.active_tab == ActiveTab::Search {
            self.process_search_tab_action(action).await;
            return;
        }

        match action {
            Action::Quit => self.exit().await,
            Action::SearchLocally => {
                self.locally_searching = true;
            }
            Action::Seek(secs) => self.execute_seek(*secs).await,
            Action::CyclePrimaryPanes => self.cycle_section(true),
            Action::CycleSecondaryPanes => self.cycle_section(false),
            Action::NextPane => self.step_section(true),
            Action::PreviousPane => self.step_section(false),
            Action::WidenPane => {
                let is_vertical =
                    self.layout_mode.is_vertical(self.last_term_size.0, self.vertical_threshold);
                if !is_vertical {
                    self.preferences.widen_current_pane(&self.state.active_section, true, false)
                }
            }
            Action::ShrinkPane => {
                let is_vertical =
                    self.layout_mode.is_vertical(self.last_term_size.0, self.vertical_threshold);
                if !is_vertical {
                    self.preferences.widen_current_pane(&self.state.active_section, false, false)
                }
            }
            Action::HeightenPane => {
                let is_vertical =
                    self.layout_mode.is_vertical(self.last_term_size.0, self.vertical_threshold);
                if is_vertical {
                    self.preferences.widen_current_pane(&self.state.active_section, true, true)
                }
            }
            Action::ShortenPane => {
                let is_vertical =
                    self.layout_mode.is_vertical(self.last_term_size.0, self.vertical_threshold);
                if is_vertical {
                    self.preferences.widen_current_pane(&self.state.active_section, false, true)
                }
            }
            Action::Next => self.next().await,
            Action::Previous => self.previous().await,
            Action::Tab(index) => self.set_tab(std::cmp::min(*index, 4)).await,
            Action::PlayPause => self.play_pause().await,
            Action::Stop => self.stop().await,
            Action::Reset => self.reset().await,
            Action::CollapseAlbum => self.toggle_collapse_album(),
            Action::CollapseAllAlbums => self.toggle_all_albums_collapse(),
            Action::ToggleSelectMode => self.toggle_select_mode(),
            Action::ToggleTranscode => self.toggle_transcoding().await,
            Action::Volume(delta) => self.volume_delta(*delta).await,
            Action::Up => self.select_previous(),
            Action::Down => self.select_next(),
            Action::MoveItemUp => self.handle_move_item_up().await,
            Action::MoveItemDown => self.handle_move_item_down().await,
            Action::Jump(lines) => self.jump(*lines),
            Action::PageUp => self.page_up(),
            Action::PageDown => self.page_down(),
            Action::JumpFirst => self.go_first(),
            Action::JumpLast => self.go_last(),
            Action::JumpForward => self.jump_forward(),
            Action::JumpBackward => self.jump_backward(),
            Action::Enter => self.execute_primary_action().await,
            Action::Cancel => self.execute_cancel_action().await,
            Action::Help => self.show_help(),
            Action::QueueTempFront => self.emplace_temp(true).await,
            Action::QueueTempBack => self.emplace_temp(false).await,
            Action::QueueAppend => self.emplace_main().await,
            Action::ClearTempQueue => self.clear_temporary_queue().await,
            Action::PlayAll => self.execute_play_all().await,
            Action::ToggleFavorite => self.toggle_favorite().await,
            Action::Download => self.download(false).await,
            Action::RemoveDownload => self.download(true).await,
            Action::Repeat => self.cycle_repeat_mode().await,
            Action::Shuffle => self.toggle_shuffle().await,
            Action::GlobalShuffle => self.global_shuffle().await,
            Action::Delete => self.pop_from_queue().await,
            Action::Popup => self.request_popup(false).await,
            Action::GlobalPopup => self.request_popup(true).await,
            Action::CycleRadio => self.cycle_radio().await,
            Action::ZenMode => self.zen_mode = true,
            // noops
            Action::DeleteBack => {}
            Action::Type(_) => {}
            Action::Shell(cmd) => {
                crate::helpers::run_shell_command(cmd).await;
            }
        }
    }

    async fn set_tab(&mut self, index: u8) {
        match index {
            1 => {
                self.state.active_tab = ActiveTab::Library;
                if self.tracks.is_empty() {
                    self.state.active_section = ActiveSection::List;
                }
            }
            2 => {
                // pressed again: albums -> genres -> years
                if self.state.active_tab == ActiveTab::Albums {
                    self.cycle_album_view();
                    return;
                }
                self.state.active_tab = ActiveTab::Albums;
                if self.album_tracks.is_empty() {
                    self.state.active_section = ActiveSection::List;
                }
                self.hint_album_views();
            }
            3 => {
                self.state.active_tab = ActiveTab::Playlists;
                if self.playlist_tracks.is_empty() {
                    self.state.active_section = ActiveSection::List;
                }
            }
            4 => {
                self.state.active_tab = ActiveTab::Search;
                self.searching = true;
            }
            _ => {}
        }
    }

    async fn route_local_search(&mut self, action: &Action) {
        match action {
            Action::Cancel | Action::Tab(1) => {
                self.locally_searching = false;
                let artist_id = self.get_id_of_selected(&self.artists, Selectable::Artist);
                let track_id = self.get_id_of_selected(&self.tracks, Selectable::Track);
                let album_id = self.get_id_of_selected(&self.albums, Selectable::Album);
                let album_track_id =
                    self.get_id_of_selected(&self.album_tracks, Selectable::AlbumTrack);
                let playlist_id = self.get_id_of_selected(&self.playlists, Selectable::Playlist);
                let playlist_track_id =
                    self.get_id_of_selected(&self.playlist_tracks, Selectable::PlaylistTrack);

                match self.state.active_tab {
                    ActiveTab::Library => match self.state.active_section {
                        ActiveSection::List => {
                            self.state.artists_search_term = String::from("");
                            self.reposition_cursor(&artist_id, Selectable::Artist);
                        }
                        ActiveSection::Tracks => {
                            self.state.tracks_search_term = String::from("");
                            self.reposition_cursor(&track_id, Selectable::Track);
                        }
                        _ => {}
                    },
                    ActiveTab::Albums => match self.state.active_section {
                        ActiveSection::List => {
                            self.state.albums_search_term = String::from("");
                            self.reposition_cursor(&album_id, Selectable::Album);
                        }
                        ActiveSection::Tracks => {
                            self.state.album_tracks_search_term = String::from("");
                            self.reposition_cursor(&album_track_id, Selectable::AlbumTrack);
                        }
                        _ => {}
                    },
                    ActiveTab::Playlists => match self.state.active_section {
                        ActiveSection::List => {
                            self.state.playlists_search_term = String::from("");
                            self.reposition_cursor(&playlist_id, Selectable::Playlist);
                        }
                        ActiveSection::Tracks => {
                            self.state.playlist_tracks_search_term = String::from("");
                            self.reposition_cursor(&playlist_track_id, Selectable::PlaylistTrack);
                        }
                        _ => {}
                    },
                    _ => {}
                }
            }
            Action::Enter => match self.state.active_tab {
                ActiveTab::Library => {
                    self.locally_searching = false;
                    if self.state.active_section == ActiveSection::List {
                        self.state.tracks_search_term = String::from("");
                    }
                }
                ActiveTab::Albums => {
                    self.locally_searching = false;
                    if self.state.active_section == ActiveSection::List {
                        self.state.album_tracks_search_term = String::from("");
                    }
                }
                ActiveTab::Playlists => {
                    self.locally_searching = false;
                    if self.state.active_section == ActiveSection::List {
                        self.state.playlist_tracks_search_term = String::from("");
                    }
                }
                _ => {}
            },
            Action::DeleteBack => match self.state.active_tab {
                ActiveTab::Library => match self.state.active_section {
                    ActiveSection::List => {
                        let selected_id =
                            self.get_id_of_selected(&self.artists, Selectable::Artist);
                        self.state.artists_search_term.pop();
                        self.reposition_cursor(&selected_id, Selectable::Artist);
                    }
                    ActiveSection::Tracks => {
                        let selected_id = self.get_id_of_selected(&self.tracks, Selectable::Track);
                        self.state.tracks_search_term.pop();
                        self.reposition_cursor(&selected_id, Selectable::Track);
                    }
                    _ => {}
                },
                ActiveTab::Albums => match self.state.active_section {
                    ActiveSection::List => {
                        let selected_id = self.get_id_of_selected(&self.albums, Selectable::Album);
                        self.state.albums_search_term.pop();
                        self.reposition_cursor(&selected_id, Selectable::Album);
                    }
                    ActiveSection::Tracks => {
                        let selected_id =
                            self.get_id_of_selected(&self.album_tracks, Selectable::AlbumTrack);
                        self.state.album_tracks_search_term.pop();
                        self.reposition_cursor(&selected_id, Selectable::AlbumTrack);
                    }
                    _ => {}
                },
                ActiveTab::Playlists => match self.state.active_section {
                    ActiveSection::List => {
                        let selected_id =
                            self.get_id_of_selected(&self.playlists, Selectable::Playlist);
                        self.state.playlists_search_term.pop();
                        self.reposition_cursor(&selected_id, Selectable::Playlist);
                    }
                    ActiveSection::Tracks => {
                        let selected_id = self
                            .get_id_of_selected(&self.playlist_tracks, Selectable::PlaylistTrack);
                        self.state.playlist_tracks_search_term.pop();
                        self.reposition_cursor(&selected_id, Selectable::PlaylistTrack);
                    }
                    _ => {}
                },
                _ => {}
            },
            Action::Delete => match self.state.active_tab {
                ActiveTab::Library => match self.state.active_section {
                    ActiveSection::List => {
                        let selected_id =
                            self.get_id_of_selected(&self.artists, Selectable::Artist);
                        self.state.artists_search_term.clear();
                        self.reposition_cursor(&selected_id, Selectable::Artist);
                    }
                    ActiveSection::Tracks => {
                        let selected_id = self.get_id_of_selected(&self.tracks, Selectable::Track);
                        self.state.tracks_search_term.clear();
                        self.reposition_cursor(&selected_id, Selectable::Track);
                    }
                    _ => {}
                },
                ActiveTab::Albums => match self.state.active_section {
                    ActiveSection::List => {
                        let selected_id = self.get_id_of_selected(&self.albums, Selectable::Album);
                        self.state.albums_search_term.clear();
                        self.reposition_cursor(&selected_id, Selectable::Album);
                    }
                    ActiveSection::Tracks => {
                        let selected_id =
                            self.get_id_of_selected(&self.album_tracks, Selectable::AlbumTrack);
                        self.state.album_tracks_search_term.clear();
                        self.reposition_cursor(&selected_id, Selectable::AlbumTrack);
                    }
                    _ => {}
                },
                ActiveTab::Playlists => match self.state.active_section {
                    ActiveSection::List => {
                        let selected_id =
                            self.get_id_of_selected(&self.playlists, Selectable::Playlist);
                        self.state.playlists_search_term.clear();
                        self.reposition_cursor(&selected_id, Selectable::Playlist);
                    }
                    ActiveSection::Tracks => {
                        let selected_id = self
                            .get_id_of_selected(&self.playlist_tracks, Selectable::PlaylistTrack);
                        self.state.playlist_tracks_search_term.clear();
                        self.reposition_cursor(&selected_id, Selectable::PlaylistTrack);
                    }
                    _ => {}
                },
                _ => {}
            },
            Action::Type(c) => match self.state.active_tab {
                ActiveTab::Library => match self.state.active_section {
                    ActiveSection::List => {
                        self.state.artists_search_term.push(*c);
                        self.artist_select_by_index(0);
                    }
                    ActiveSection::Tracks => {
                        self.state.tracks_search_term.push(*c);
                        self.select_track_row(0);
                    }
                    _ => {}
                },
                ActiveTab::Albums => match self.state.active_section {
                    ActiveSection::List => {
                        self.state.albums_search_term.push(*c);
                        self.album_select_by_index(0);
                    }
                    ActiveSection::Tracks => {
                        self.state.album_tracks_search_term.push(*c);
                        self.album_track_select_by_index(0);
                    }
                    _ => {}
                },
                ActiveTab::Playlists => match self.state.active_section {
                    ActiveSection::List => {
                        self.state.playlists_search_term.push(*c);
                        self.playlist_select_by_index(0);
                    }
                    ActiveSection::Tracks => {
                        self.state.playlist_tracks_search_term.push(*c);
                        self.playlist_track_select_by_index(0);
                    }
                    _ => {}
                },
                _ => {}
            },
            _ => {}
        }
    }

    async fn execute_seek(&mut self, secs: i64) {
        if self.stopped {
            return;
        }
        let rel = secs as f64;
        self.state.current_playback_state.position = f64::max(
            0.0,
            f64::min(
                self.state.current_playback_state.position + rel,
                self.state.current_playback_state.duration,
            ),
        );
        self.notify_mpris_seek(self.state.current_playback_state.position);
        let _ = self.handle_discord(true).await;
        self.mpv_handle.seek(rel, SeekFlag::Relative).await;
    }

    async fn process_search_tab_action(&mut self, action: &Action) {
        if self.searching {
            match action {
                Action::Cancel => {
                    self.searching = false;
                    return;
                }

                Action::DeleteBack => {
                    self.search_term.pop();
                    return;
                }

                Action::Delete => {
                    self.search_term.clear();
                    return;
                }

                Action::Enter => {
                    self.global_search().await;
                    return;
                }

                Action::Type(c) => {
                    self.search_term.push(*c);
                    return;
                }

                _ => {}
            }
        }

        match action {
            Action::Cancel => {
                self.state.active_tab = ActiveTab::Library;
            }

            Action::Tab(index @ 1..=3) => self.set_tab(*index).await,

            Action::Tab(4) => {
                self.searching = true;
            }

            Action::CyclePrimaryPanes => {
                self.toggle_search_section(true);
            }

            Action::CycleSecondaryPanes => {
                self.toggle_search_section(false);
            }

            Action::Enter => {
                self.global_search().await;
            }

            Action::Down => match self.state.search_section {
                SearchSection::Artists => {
                    self.state.selected_search_artist.select_next();
                    self.state.search_artist_scroll_state.next();
                }
                SearchSection::Albums => {
                    self.state.selected_search_album.select_next();
                    self.state.search_album_scroll_state.next();
                }
                SearchSection::Tracks => {
                    self.state.selected_search_track.select_next();
                    self.state.search_track_scroll_state.next();
                }
            },

            Action::Up => match self.state.search_section {
                SearchSection::Artists => {
                    self.state.selected_search_artist.select_previous();
                    self.state.search_artist_scroll_state.prev();
                }
                SearchSection::Albums => {
                    self.state.selected_search_album.select_previous();
                    self.state.search_album_scroll_state.prev();
                }
                SearchSection::Tracks => {
                    self.state.selected_search_track.select_previous();
                    self.state.search_track_scroll_state.prev();
                }
            },

            Action::JumpFirst => match self.state.search_section {
                SearchSection::Artists => {
                    self.state.selected_search_artist.select_first();
                    self.state.search_artist_scroll_state.first();
                }
                SearchSection::Albums => {
                    self.state.selected_search_album.select_first();
                    self.state.search_album_scroll_state.first();
                }
                SearchSection::Tracks => {
                    self.state.selected_search_track.select_first();
                    self.state.search_track_scroll_state.first();
                }
            },

            Action::JumpLast => match self.state.search_section {
                SearchSection::Artists => {
                    self.state.selected_search_artist.select_last();
                    self.state.search_artist_scroll_state.last();
                }
                SearchSection::Albums => {
                    self.state.selected_search_album.select_last();
                    self.state.search_album_scroll_state.last();
                }
                SearchSection::Tracks => {
                    self.state.selected_search_track.select_last();
                    self.state.search_track_scroll_state.last();
                }
            },

            Action::PreviousPane => {
                self.vim_search_left();
            }

            Action::NextPane => {
                self.vim_search_right();
            }

            Action::SearchLocally => {
                self.searching = true;
            }

            Action::PageDown => {
                if matches!(self.state.search_section, SearchSection::Tracks) {
                    self.search_tracks_next_page().await;
                }
            }

            Action::PageUp => {
                if matches!(self.state.search_section, SearchSection::Tracks) {
                    self.search_tracks_prev_page().await;
                }
            }

            _ => {}
        }
    }

    /// Switch to the next section
    fn toggle_search_section(&mut self, forwards: bool) {
        match forwards {
            true => match self.state.search_section {
                SearchSection::Artists => self.state.search_section = SearchSection::Albums,
                SearchSection::Albums => self.state.search_section = SearchSection::Tracks,
                SearchSection::Tracks => self.state.search_section = SearchSection::Artists,
            },
            false => match self.state.search_section {
                SearchSection::Artists => self.state.search_section = SearchSection::Tracks,
                SearchSection::Albums => self.state.search_section = SearchSection::Artists,
                SearchSection::Tracks => self.state.search_section = SearchSection::Albums,
            },
        }
    }

    /// Move the cursor left in the search
    fn vim_search_left(&mut self) {
        match self.state.search_section {
            SearchSection::Tracks => self.state.search_section = SearchSection::Albums,
            SearchSection::Albums => self.state.search_section = SearchSection::Artists,
            _ => {}
        }
    }

    /// Move the cursor right in the search
    fn vim_search_right(&mut self) {
        match self.state.search_section {
            SearchSection::Artists => self.state.search_section = SearchSection::Albums,
            SearchSection::Albums => self.state.search_section = SearchSection::Tracks,
            _ => {}
        }
    }

    pub fn reposition_cursor(&mut self, id: &str, selectable: Selectable) {
        // The discography owns its row lookup. The generic path below would be wrong for it even
        // without collapsing: it finds a position in the backing Vec and hands it to a row-indexed
        // setter, which only agree while no search term is active.
        if matches!(selectable, Selectable::Track) {
            let view = self.track_view();
            // unknown id (nothing selected, or gone after a refresh) leaves the cursor put, as the
            // generic path does — re-selecting just clamps it back into range
            let row = view
                .row_of_id(&self.tracks, id)
                .unwrap_or_else(|| self.state.selected_track.selected().unwrap_or(0));
            self.select_track_row(row);
            return;
        }

        // the `Selectable::Track` arms below are unreachable, kept only for exhaustiveness
        let search_term = match selectable {
            Selectable::Artist => &self.state.artists_search_term,
            Selectable::Album => &self.state.albums_search_term,
            Selectable::AlbumTrack => &self.state.album_tracks_search_term,
            Selectable::Track => &self.state.tracks_search_term,
            Selectable::Playlist => &self.state.playlists_search_term,
            Selectable::PlaylistTrack => &self.state.playlist_tracks_search_term,
            Selectable::Popup => &self.popup_search_term,
        };
        let ids = match selectable {
            Selectable::Artist => {
                self.artists.iter().map(|a| a.id.clone()).collect::<Vec<String>>()
            }
            Selectable::Album => self.albums.iter().map(|a| a.id.clone()).collect::<Vec<String>>(),
            Selectable::AlbumTrack => {
                self.album_tracks.iter().map(|t| t.id.clone()).collect::<Vec<String>>()
            }
            Selectable::Track => self.tracks.iter().map(|t| t.id.clone()).collect::<Vec<String>>(),
            Selectable::Playlist => {
                self.playlists.iter().map(|p| p.id.clone()).collect::<Vec<String>>()
            }
            Selectable::PlaylistTrack => {
                self.playlist_tracks.iter().map(|t| t.id.clone()).collect::<Vec<String>>()
            }
            Selectable::Popup => {
                if let Some(menu) = &self.popup.current_menu {
                    menu.options(&self.symbols)
                        .iter()
                        .map(|o| String::from(o.id()))
                        .collect::<Vec<String>>()
                } else {
                    vec![]
                }
            }
        };

        if id.is_empty() && !ids.is_empty() {
            match selectable {
                Selectable::Artist => self.artist_select_by_index(0),
                Selectable::Album => self.album_select_by_index(0),
                Selectable::AlbumTrack => self.album_track_select_by_index(0),
                Selectable::Track => self.select_track_row(0),
                Selectable::Playlist => self.playlist_select_by_index(0),
                Selectable::PlaylistTrack => self.playlist_track_select_by_index(0),
                Selectable::Popup => self.popup.selected.select_first(),
            }
            return;
        }

        if !search_term.is_empty() {
            let indices: Vec<usize> = match selectable {
                Selectable::Artist => search_ranked_indices(&self.artists, search_term, false),
                Selectable::Album => search_ranked_indices(&self.albums, search_term, false),
                Selectable::AlbumTrack => {
                    search_ranked_indices(&self.album_tracks, search_term, false)
                }
                Selectable::Track => search_ranked_indices(&self.tracks, search_term, false),
                Selectable::Playlist => search_ranked_indices(&self.playlists, search_term, false),
                Selectable::PlaylistTrack => {
                    search_ranked_indices(&self.playlist_tracks, search_term, false)
                }
                Selectable::Popup => self.popup.current_menu.as_ref().map_or(vec![], |menu| {
                    search_ranked_indices(&menu.options(&self.symbols), search_term, false)
                }),
            };

            if let Some(index) = indices.iter().position(|&i| match selectable {
                Selectable::Artist => self.artists[i].id == id,
                Selectable::Album => self.albums[i].id == id,
                Selectable::AlbumTrack => self.album_tracks[i].id == id,
                Selectable::Track => self.tracks[i].id == id,
                Selectable::Playlist => self.playlists[i].id == id,
                Selectable::PlaylistTrack => self.playlist_tracks[i].id == id,
                Selectable::Popup => self
                    .popup
                    .current_menu
                    .as_ref()
                    .is_some_and(|menu| menu.options(&self.symbols)[i].id() == id),
            }) {
                match selectable {
                    Selectable::Artist => self.artist_select_by_index(index),
                    Selectable::Album => self.album_select_by_index(index),
                    Selectable::AlbumTrack => self.album_track_select_by_index(index),
                    Selectable::Track => self.select_track_row(index),
                    Selectable::Playlist => self.playlist_select_by_index(index),
                    Selectable::PlaylistTrack => self.playlist_track_select_by_index(index),
                    Selectable::Popup => self.popup.selected.select(Some(index)),
                }
                return;
            }
        }
        if let Some(index) = ids.iter().position(|i| i == id) {
            match selectable {
                Selectable::Artist => self.artist_select_by_index(index),
                Selectable::Album => self.album_select_by_index(index),
                Selectable::AlbumTrack => self.album_track_select_by_index(index),
                Selectable::Track => self.select_track_row(index),
                Selectable::Playlist => self.playlist_select_by_index(index),
                Selectable::PlaylistTrack => self.playlist_track_select_by_index(index),
                Selectable::Popup => self.popup.selected.select(Some(index)),
            }
        }
    }

    pub fn get_id_of_selected<T: Searchable>(&self, items: &[T], selectable: Selectable) -> String {
        // as in `reposition_cursor`: the discography resolves its own selection, and the
        // `Selectable::Track` arms below are unreachable
        if matches!(selectable, Selectable::Track) {
            let row = self.state.selected_track.selected().unwrap_or(0);
            return self
                .track_view()
                .track(&self.tracks, row)
                .map(|t| t.id.clone())
                .unwrap_or_default();
        }

        let search_term = match selectable {
            Selectable::Artist => &self.state.artists_search_term,
            Selectable::Album => &self.state.albums_search_term,
            Selectable::AlbumTrack => &self.state.album_tracks_search_term,
            Selectable::Track => &self.state.tracks_search_term,
            Selectable::Playlist => &self.state.playlists_search_term,
            Selectable::PlaylistTrack => &self.state.playlist_tracks_search_term,
            Selectable::Popup => &self.popup_search_term,
        };
        let selected = match selectable {
            Selectable::Artist => self.state.selected_artist.selected(),
            Selectable::Album => self.state.selected_album.selected(),
            Selectable::AlbumTrack => self.state.selected_album_track.selected(),
            Selectable::Track => self.state.selected_track.selected(),
            Selectable::Playlist => self.state.selected_playlist.selected(),
            Selectable::PlaylistTrack => self.state.selected_playlist_track.selected(),
            Selectable::Popup => self.popup.selected.selected(),
        };
        let selected = selected.unwrap_or(0);
        if !search_term.is_empty() {
            let indices = search_ranked_indices(items, search_term, false);
            if indices.is_empty() || indices.len() <= selected {
                return String::new();
            }
            return items[indices[selected]].id().to_string();
        }
        if items.is_empty() || items.len() <= selected {
            return String::from("");
        }
        String::from(items[selected].id())
    }

    pub fn artist_select_by_index(&mut self, index: usize) {
        let indices = search_ranked_indices(&self.artists, &self.state.artists_search_term, true);
        if indices.is_empty() {
            return;
        }

        let index = index.min(indices.len() - 1);
        self.state.selected_artist.select(Some(index));
        self.state.artists_scroll_state =
            self.state.artists_scroll_state.content_length(indices.len()).position(index);
    }

    pub fn album_select_by_index(&mut self, index: usize) {
        let indices = search_ranked_indices(&self.albums, &self.state.albums_search_term, true);
        if indices.is_empty() {
            return;
        }
        let index = index.min(indices.len() - 1);
        self.state.selected_album.select(Some(index));
        self.state.albums_scroll_state =
            self.state.albums_scroll_state.content_length(indices.len()).position(index);
    }

    pub fn album_track_select_by_index(&mut self, index: usize) {
        let indices =
            search_ranked_indices(&self.album_tracks, &self.state.album_tracks_search_term, true);
        if indices.is_empty() {
            return;
        }

        let index = index.min(indices.len() - 1);
        self.state.selected_album_track.select(Some(index));
        self.state.album_tracks_scroll_state =
            self.state.album_tracks_scroll_state.content_length(indices.len()).position(index);
    }

    pub fn playlist_track_select_by_index(&mut self, index: usize) {
        let indices = search_ranked_indices(
            &self.playlist_tracks,
            &self.state.playlist_tracks_search_term,
            true,
        );
        if indices.is_empty() {
            return;
        }

        let index = index.min(indices.len() - 1);
        self.state.selected_playlist_track.select(Some(index));
        self.state.playlist_tracks_scroll_state =
            self.state.playlist_tracks_scroll_state.content_length(indices.len()).position(index);
    }

    pub fn playlist_select_by_index(&mut self, index: usize) {
        let indices =
            search_ranked_indices(&self.playlists, &self.state.playlists_search_term, true);
        if indices.is_empty() {
            return;
        }

        let index = index.min(indices.len() - 1);
        self.state.selected_playlist.select(Some(index));
        self.state.playlists_scroll_state =
            self.state.playlists_scroll_state.content_length(indices.len()).position(index);
    }

    fn cycle_section(&mut self, forwards: bool) {
        let has_lyrics = self.lyrics.as_ref().is_some_and(|(_, l, _)| !l.is_empty());

        match forwards {
            true => match self.state.active_section {
                ActiveSection::List => self.state.active_section = ActiveSection::Tracks,
                ActiveSection::Tracks => self.state.active_section = ActiveSection::List,
                ActiveSection::Queue => {
                    match self.state.last_section {
                        ActiveSection::List => self.state.active_section = ActiveSection::List,
                        ActiveSection::Tracks => self.state.active_section = ActiveSection::Tracks,
                        _ => self.state.active_section = ActiveSection::List,
                    }
                    self.state.last_section = ActiveSection::Queue;
                    self.state.selected_queue_item_manual_override = false;
                }
                ActiveSection::Lyrics => {
                    match self.state.last_section {
                        ActiveSection::List => self.state.active_section = ActiveSection::List,
                        ActiveSection::Tracks => self.state.active_section = ActiveSection::Tracks,
                        _ => self.state.active_section = ActiveSection::List,
                    }
                    self.state.last_section = ActiveSection::Lyrics;
                    self.state.selected_lyric_manual_override = false;
                }
                _ => {}
            },
            false => match self.state.active_section {
                ActiveSection::List => {
                    self.state.last_section = ActiveSection::List;
                    self.state.active_section =
                        if has_lyrics { ActiveSection::Lyrics } else { ActiveSection::Queue };
                }
                ActiveSection::Tracks => {
                    self.state.last_section = ActiveSection::Tracks;
                    self.state.active_section =
                        if has_lyrics { ActiveSection::Lyrics } else { ActiveSection::Queue };
                }
                ActiveSection::Lyrics => {
                    self.state.selected_lyric_manual_override = false;
                    self.state.active_section = ActiveSection::Queue;
                }
                ActiveSection::Queue => {
                    self.state.selected_queue_item_manual_override = false;
                    self.state.active_section = if has_lyrics {
                        ActiveSection::Lyrics
                    } else {
                        match self.state.last_section {
                            ActiveSection::Tracks => ActiveSection::Tracks,
                            ActiveSection::List => ActiveSection::List,
                            _ => ActiveSection::List,
                        }
                    };
                }
                _ => {}
            },
        }
    }

    fn step_section(&mut self, left: bool) {
        let has_lyrics = self.lyrics.as_ref().is_some_and(|(_, l, _)| !l.is_empty());

        let current = self.state.active_section;

        let next = if has_lyrics {
            if left {
                // List -> Tracks -> Lyrics -> Queue
                match current {
                    ActiveSection::List => ActiveSection::Tracks,
                    ActiveSection::Tracks => ActiveSection::Lyrics,
                    ActiveSection::Lyrics => ActiveSection::Queue,
                    ActiveSection::Queue => ActiveSection::Queue,
                    _ => current,
                }
            } else {
                // Queue -> Lyrics -> Tracks -> List
                match current {
                    ActiveSection::Queue => ActiveSection::Lyrics,
                    ActiveSection::Lyrics => ActiveSection::Tracks,
                    ActiveSection::Tracks => ActiveSection::List,
                    ActiveSection::List => ActiveSection::List,
                    _ => current,
                }
            }
        } else {
            // List -> Tracks -> Queue
            if left {
                match current {
                    ActiveSection::List => ActiveSection::Tracks,
                    ActiveSection::Tracks => ActiveSection::Queue,
                    ActiveSection::Queue => ActiveSection::Queue,
                    _ => current,
                }
            } else {
                match current {
                    ActiveSection::Queue => ActiveSection::Tracks,
                    ActiveSection::Tracks => ActiveSection::List,
                    ActiveSection::List => ActiveSection::List,
                    _ => current,
                }
            }
        };

        if next != current {
            match current {
                ActiveSection::Queue => {
                    self.state.selected_queue_item_manual_override = false;
                }
                ActiveSection::Lyrics => {
                    self.state.selected_lyric_manual_override = false;
                }
                _ => {}
            }
        }

        self.state.active_section = next;
    }

    fn select_previous(&mut self) {
        match self.state.active_section {
            ActiveSection::List => match self.state.active_tab {
                ActiveTab::Library => {
                    let prev = move_up(self.state.selected_artist.selected());
                    self.artist_select_by_index(prev);
                }
                ActiveTab::Albums => {
                    let prev = move_up(self.state.selected_album.selected());
                    self.album_select_by_index(prev);
                }
                ActiveTab::Playlists => {
                    let prev = move_up(self.state.selected_playlist.selected());
                    self.playlist_select_by_index(prev);
                }
                ActiveTab::Search => {}
            },
            ActiveSection::Tracks => match self.state.active_tab {
                ActiveTab::Library => {
                    let prev = move_up(self.state.selected_track.selected());
                    self.select_track_row(prev);
                }
                ActiveTab::Albums => {
                    let prev = move_up(self.state.selected_album_track.selected());
                    self.album_track_select_by_index(prev);
                }
                ActiveTab::Playlists => {
                    let prev = move_up(self.state.selected_playlist_track.selected());
                    self.playlist_track_select_by_index(prev);
                }
                _ => {}
            },
            ActiveSection::Queue => {
                self.state.selected_queue_item_manual_override = true;
                let selected = self.state.selected_queue_item.selected().unwrap_or(0);
                self.state
                    .selected_queue_item
                    .select(Some(std::cmp::max(selected as i32 - 1, 0) as usize));
            }
            ActiveSection::Lyrics => {
                self.state.selected_lyric_manual_override = true;
                self.state.selected_lyric.select_previous();
            }
            ActiveSection::Popup => {
                self.popup.selected.select_previous();
            }
        }
    }

    fn select_next(&mut self) {
        match self.state.active_section {
            ActiveSection::List => match self.state.active_tab {
                ActiveTab::Library => {
                    let len = if !self.state.artists_search_term.is_empty() {
                        search_ranked_indices(&self.artists, &self.state.artists_search_term, false)
                            .len()
                    } else {
                        self.artists.len()
                    };

                    if len == 0 {
                        return;
                    }

                    let next = move_down(self.state.selected_artist.selected(), len);
                    self.artist_select_by_index(next);
                }
                ActiveTab::Albums => {
                    let len = if !self.state.albums_search_term.is_empty() {
                        search_ranked_indices(&self.albums, &self.state.albums_search_term, false)
                            .len()
                    } else {
                        self.albums.len()
                    };

                    if len == 0 {
                        return;
                    }

                    let next = move_down(self.state.selected_album.selected(), len);
                    self.album_select_by_index(next);
                }
                ActiveTab::Playlists => {
                    let len = if !self.state.playlists_search_term.is_empty() {
                        search_ranked_indices(
                            &self.playlists,
                            &self.state.playlists_search_term,
                            false,
                        )
                        .len()
                    } else {
                        self.playlists.len()
                    };

                    if len == 0 {
                        return;
                    }

                    let next = move_down(self.state.selected_playlist.selected(), len);
                    self.playlist_select_by_index(next);
                }
                ActiveTab::Search => {}
            },
            ActiveSection::Tracks => {
                if self.state.active_tab == ActiveTab::Library {
                    let len = self.track_view().len();
                    if len == 0 {
                        return;
                    }

                    let next = move_down(self.state.selected_track.selected(), len);
                    self.select_track_row(next);
                    return;
                }
                if self.state.active_tab == ActiveTab::Albums {
                    let len = search_ranked_indices(
                        &self.album_tracks,
                        &self.state.album_tracks_search_term,
                        true,
                    )
                    .len();

                    if len == 0 {
                        return;
                    }

                    let next = move_down(self.state.selected_album_track.selected(), len);
                    self.album_track_select_by_index(next);
                    return;
                }
                if self.state.active_tab == ActiveTab::Playlists {
                    let len = search_ranked_indices(
                        &self.playlist_tracks,
                        &self.state.playlist_tracks_search_term,
                        true,
                    )
                    .len();

                    if len == 0 {
                        return;
                    }

                    let next = move_down(self.state.selected_playlist_track.selected(), len);
                    self.playlist_track_select_by_index(next);
                }
            }
            ActiveSection::Queue => {
                self.state.selected_queue_item_manual_override = true;
                if self.state.queue.is_empty() {
                    return;
                }
                let selected = self.state.selected_queue_item.selected().unwrap_or(0);
                if selected == self.state.queue.len() - 1 {
                    self.state.selected_queue_item.select(Some(selected));
                    return;
                }
                self.state.selected_queue_item.select(Some(selected + 1));
            }
            ActiveSection::Lyrics => {
                self.state.selected_lyric_manual_override = true;
                if let Some((_, lyrics_vec, _)) = &self.lyrics {
                    if lyrics_vec.is_empty() {
                        return;
                    }
                    self.state.selected_lyric.select_next();
                }
            }
            ActiveSection::Popup => {
                self.popup.selected.select_next();
            }
        }
    }

    async fn handle_move_item_up(&mut self) {
        match self.state.active_section {
            ActiveSection::Tracks if self.state.active_tab == ActiveTab::Playlists => {
                self.move_playlist_edit_step(-1);
            }
            ActiveSection::Queue => {
                self.move_queue_item_up().await;
            }
            _ => {}
        }
    }

    async fn handle_move_item_down(&mut self) {
        match self.state.active_section {
            ActiveSection::Tracks if self.state.active_tab == ActiveTab::Playlists => {
                self.move_playlist_edit_step(1);
            }
            ActiveSection::Queue => {
                self.move_queue_item_down().await;
            }
            _ => {}
        }
    }

    fn jump(&mut self, lines: i64) {
        self.move_cursor(lines as isize);
    }

    fn page_up(&mut self) {
        self.move_cursor(-(self.page_height() as isize));
    }

    fn page_down(&mut self) {
        self.move_cursor(self.page_height() as isize);
    }

    fn page_height(&self) -> usize {
        match self.state.active_section {
            ActiveSection::List => self.left_list_height,
            _ => self.track_list_height,
        }
        .max(1)
    }

    /// Move the cursor of the focused list by `delta` rows. Goes through the `*_select_by_index`
    /// helpers, which clamp to the rows the search filter leaves.
    fn move_cursor(&mut self, delta: isize) {
        let target = |state: &ratatui::widgets::TableState| {
            state.selected().unwrap_or(0).saturating_add_signed(delta)
        };
        match (self.state.active_section, self.state.active_tab) {
            (ActiveSection::List, ActiveTab::Library) => {
                self.artist_select_by_index(target(&self.state.selected_artist));
            }
            (ActiveSection::List, ActiveTab::Albums) => {
                self.album_select_by_index(target(&self.state.selected_album));
            }
            (ActiveSection::List, ActiveTab::Playlists) => {
                self.playlist_select_by_index(target(&self.state.selected_playlist));
            }
            (ActiveSection::Tracks, ActiveTab::Library) => {
                self.select_track_row(target(&self.state.selected_track));
            }
            (ActiveSection::Tracks, ActiveTab::Albums) => {
                self.album_track_select_by_index(target(&self.state.selected_album_track));
            }
            (ActiveSection::Tracks, ActiveTab::Playlists) => {
                self.playlist_track_select_by_index(target(&self.state.selected_playlist_track));
            }
            _ => {}
        }
        self.dirty = true;
    }

    fn go_first(&mut self) {
        match self.state.active_section {
            ActiveSection::List => match self.state.active_tab {
                ActiveTab::Library => {
                    self.artist_select_by_index(0);
                }
                ActiveTab::Albums => {
                    self.album_select_by_index(0);
                }
                ActiveTab::Playlists => {
                    self.playlist_select_by_index(0);
                }
                _ => {}
            },
            ActiveSection::Tracks => match self.state.active_tab {
                ActiveTab::Library if !self.tracks.is_empty() => {
                    self.select_track_row(0);
                }
                ActiveTab::Albums if !self.album_tracks.is_empty() => {
                    self.album_track_select_by_index(0);
                }
                ActiveTab::Playlists if !self.playlist_tracks.is_empty() => {
                    self.playlist_track_select_by_index(0);
                }
                _ => {}
            },
            ActiveSection::Queue => {
                self.state.selected_queue_item_manual_override = true;
                self.state.selected_queue_item.select_first();
            }
            ActiveSection::Lyrics => {
                self.state.selected_lyric_manual_override = true;
                self.state.selected_lyric.select_first();
            }
            ActiveSection::Popup => {
                self.popup.selected.select_first();
            }
        }
    }

    fn go_last(&mut self) {
        match self.state.active_section {
            ActiveSection::List => match self.state.active_tab {
                ActiveTab::Library if !self.artists.is_empty() => {
                    self.artist_select_by_index(self.artists.len() - 1);
                }
                ActiveTab::Albums if !self.albums.is_empty() => {
                    self.album_select_by_index(self.albums.len() - 1);
                }
                ActiveTab::Playlists if !self.playlists.is_empty() => {
                    self.playlist_select_by_index(self.playlists.len() - 1);
                }
                _ => {}
            },
            ActiveSection::Tracks => match self.state.active_tab {
                ActiveTab::Library => {
                    let len = self.track_view().len();
                    if len > 0 {
                        self.select_track_row(len - 1);
                    }
                }
                ActiveTab::Albums if !self.album_tracks.is_empty() => {
                    self.album_track_select_by_index(self.album_tracks.len() - 1);
                }
                ActiveTab::Playlists if !self.playlist_tracks.is_empty() => {
                    self.playlist_track_select_by_index(self.playlist_tracks.len() - 1);
                }
                _ => {}
            },
            ActiveSection::Queue => {
                if !self.state.queue.is_empty() {
                    self.state.selected_queue_item_manual_override = true;
                    self.state.selected_queue_item.select_last();
                }
            }
            ActiveSection::Lyrics => {
                self.state.selected_lyric_manual_override = true;
                if let Some((_, lyrics_vec, _)) = &self.lyrics {
                    if !lyrics_vec.is_empty() {
                        self.state.selected_lyric.select_last();
                    }
                }
            }
            ActiveSection::Popup => {
                self.popup.selected.select_last();
            }
        }
    }

    fn jump_forward(&mut self) {
        match self.state.active_tab {
            ActiveTab::Library => {
                match self.state.active_section {
                    ActiveSection::List => {
                        if self.artists.is_empty() {
                            return;
                        }

                        let indices = if !self.state.artists_search_term.is_empty() {
                            search_ranked_indices(
                                &self.artists,
                                &self.state.artists_search_term,
                                false,
                            )
                        } else {
                            (0..self.artists.len()).collect()
                        };

                        if indices.is_empty() {
                            return;
                        }

                        let selected = self.state.selected_artist.selected().unwrap_or(0);
                        let current_idx = indices[selected];
                        let current = text::initial(&self.artists[current_idx].name);

                        if let Some((next_pos, _)) = indices
                            .iter()
                            .enumerate()
                            .skip(selected + 1)
                            .find(|(_, &i)| text::initial(&self.artists[i].name) != current)
                        {
                            self.artist_select_by_index(next_pos);
                        }
                    }
                    // start of the next album: its first track, or the header if collapsed
                    ActiveSection::Tracks => {
                        let Some(row) = self.state.selected_track.selected() else {
                            return;
                        };
                        let view = self.track_view();
                        let next_header = view
                            .rows()
                            .iter()
                            .enumerate()
                            .skip(row + 1)
                            .find(|(_, &m)| self.tracks[m].is_album_header())
                            .map(|(r, _)| r);

                        if let Some(header_row) = next_header {
                            self.select_track_row(album_start_row(&view, &self.tracks, header_row));
                        }
                    }
                    _ => {}
                }
            }
            ActiveTab::Albums => {
                if matches!(self.state.active_section, ActiveSection::List) {
                    if self.albums.is_empty() {
                        return;
                    }

                    let indices = if !self.state.albums_search_term.is_empty() {
                        search_ranked_indices(&self.albums, &self.state.albums_search_term, false)
                    } else {
                        (0..self.albums.len()).collect()
                    };

                    if indices.is_empty() {
                        return;
                    }

                    let selected = self.state.selected_album.selected().unwrap_or(0);
                    let current_idx = indices[selected];
                    let current = text::initial(&self.albums[current_idx].name);

                    if let Some((next_pos, _)) = indices
                        .iter()
                        .enumerate()
                        .skip(selected + 1)
                        .find(|(_, &i)| text::initial(&self.albums[i].name) != current)
                    {
                        self.album_select_by_index(next_pos);
                    }
                }
            }
            ActiveTab::Playlists => {
                if matches!(self.state.active_section, ActiveSection::List) {
                    if self.playlists.is_empty() {
                        return;
                    }

                    let indices = if !self.state.playlists_search_term.is_empty() {
                        search_ranked_indices(
                            &self.playlists,
                            &self.state.playlists_search_term,
                            false,
                        )
                    } else {
                        (0..self.playlists.len()).collect()
                    };

                    if indices.is_empty() {
                        return;
                    }

                    let selected = self.state.selected_playlist.selected().unwrap_or(0);
                    let current_idx = indices[selected];
                    let current = text::fold(&self.playlists[current_idx].name).chars().next();

                    if let Some((next_pos, _)) =
                        indices.iter().enumerate().skip(selected + 1).find(|(_, &i)| {
                            text::fold(&self.playlists[i].name).chars().next() != current
                        })
                    {
                        self.playlist_select_by_index(next_pos);
                    }
                }
            }
            _ => {}
        }
    }

    fn jump_backward(&mut self) {
        match self.state.active_tab {
            ActiveTab::Library => {
                match self.state.active_section {
                    // first artist with previous letter
                    ActiveSection::List => {
                        if self.artists.is_empty() {
                            return;
                        }
                        let indices = if !self.state.artists_search_term.is_empty() {
                            search_ranked_indices(
                                &self.artists,
                                &self.state.artists_search_term,
                                false,
                            )
                        } else {
                            (0..self.artists.len()).collect()
                        };

                        if indices.is_empty() {
                            return;
                        }

                        let selected = self.state.selected_artist.selected().unwrap_or(0);
                        let current_idx = indices[selected];
                        let current = text::initial(&self.artists[current_idx].name);

                        if let Some((prev_pos, _)) = indices
                            .iter()
                            .enumerate()
                            .take(selected)
                            .rev()
                            .find(|(_, &i)| text::initial(&self.artists[i].name) != current)
                        {
                            self.artist_select_by_index(prev_pos);
                        }
                    }
                    // go to the start of the current album; if already there, the previous one
                    ActiveSection::Tracks => {
                        let Some(row) = self.state.selected_track.selected() else {
                            return;
                        };
                        let view = self.track_view();
                        let Some((header_row, _)) = view.header_at_or_above(&self.tracks, row)
                        else {
                            return;
                        };

                        let start = album_start_row(&view, &self.tracks, header_row);
                        let target_header = if row != start && row != header_row {
                            // mid-album: fall back to the start of this album
                            Some(header_row)
                        } else {
                            view.rows()
                                .iter()
                                .enumerate()
                                .take(header_row)
                                .rev()
                                .find(|(_, &m)| self.tracks[m].is_album_header())
                                .map(|(r, _)| r)
                        };

                        if let Some(header_row) = target_header {
                            self.select_track_row(album_start_row(&view, &self.tracks, header_row));
                            // keep the album header on screen above the cursor
                            if header_row < self.state.selected_track.offset() {
                                self.state.selected_track =
                                    self.state.selected_track.with_offset(header_row);
                            }
                        }
                    }
                    _ => {}
                }
            }
            ActiveTab::Albums => {
                if matches!(self.state.active_section, ActiveSection::List) {
                    if self.albums.is_empty() {
                        return;
                    }

                    let indices = if !self.state.albums_search_term.is_empty() {
                        search_ranked_indices(&self.albums, &self.state.albums_search_term, false)
                    } else {
                        (0..self.albums.len()).collect()
                    };

                    if indices.is_empty() {
                        return;
                    }

                    let selected = self.state.selected_album.selected().unwrap_or(0);
                    let current_idx = indices[selected];
                    let current = text::initial(&self.albums[current_idx].name);

                    if let Some((prev_pos, _)) = indices
                        .iter()
                        .enumerate()
                        .take(selected)
                        .rev()
                        .find(|(_, &i)| text::initial(&self.albums[i].name) != current)
                    {
                        self.album_select_by_index(prev_pos);
                    }
                }
            }
            ActiveTab::Playlists => {
                if matches!(self.state.active_section, ActiveSection::List) {
                    if self.playlists.is_empty() {
                        return;
                    }

                    let indices = if !self.state.playlists_search_term.is_empty() {
                        search_ranked_indices(
                            &self.playlists,
                            &self.state.playlists_search_term,
                            false,
                        )
                    } else {
                        (0..self.playlists.len()).collect()
                    };

                    if indices.is_empty() {
                        return;
                    }

                    let selected = self.state.selected_playlist.selected().unwrap_or(0);
                    let current_idx = indices[selected];
                    let current = text::fold(&self.playlists[current_idx].name).chars().next();

                    if let Some((prev_pos, _)) =
                        indices.iter().enumerate().take(selected).rev().find(|(_, &i)| {
                            text::fold(&self.playlists[i].name).chars().next() != current
                        })
                    {
                        self.playlist_select_by_index(prev_pos);
                    }
                }
            }
            _ => {}
        }
    }

    /// Resolves to a range of `self.tracks` and reads from there, so neither a local search nor a
    /// collapsed album can change what gets enqueued.
    async fn play_selected_discography_row(&mut self) {
        let row = self.state.selected_track.selected().unwrap_or(0);
        let view = self.track_view();
        let Some(range) = discography::play_range(&self.tracks, &view, row) else {
            return;
        };

        // committing ends the local search, so hold the row's track to put the cursor back on
        let was_searching = !self.state.tracks_search_term.is_empty();
        let anchor = view.track(&self.tracks, row).map(|t| t.id.clone()).unwrap_or_default();

        let tracks = self.tracks[range].to_vec();
        self.initiate_main_queue(&tracks, 0).await;

        if was_searching {
            self.state.tracks_search_term.clear();
            self.reveal_track(&anchor);
            // show the album header above the track we landed on
            let row = self.state.selected_track.selected().unwrap_or(0);
            let view = self.track_view();
            if let Some((header_row, _)) = view.header_at_or_above(&self.tracks, row) {
                self.state.selected_track = self.state.selected_track.with_offset(header_row);
            }
        }
    }

    /// Album / playlist tabs. Resolves to a position in the full list before enqueueing, so a
    /// filtered view still plays through the whole thing rather than just the matches.
    async fn play_selected_flat_row(&mut self, tab: ActiveTab) {
        let (pos, len) = match tab {
            ActiveTab::Albums => {
                let id = self.get_id_of_selected(&self.album_tracks, Selectable::AlbumTrack);
                let row = self.state.selected_album_track.selected().unwrap_or(0);
                let pos = self.album_tracks.iter().position(|t| t.id == id).unwrap_or(row);
                (pos, self.album_tracks.len())
            }
            ActiveTab::Playlists => {
                let id = self.get_id_of_selected(&self.playlist_tracks, Selectable::PlaylistTrack);
                let row = self.state.selected_playlist_track.selected().unwrap_or(0);
                let pos = self.playlist_tracks.iter().position(|t| t.id == id).unwrap_or(row);
                (pos, self.playlist_tracks.len())
            }
            _ => return,
        };

        let list = match tab {
            ActiveTab::Albums => {
                self.state.album_tracks_search_term.clear();
                self.state.selected_album_track.select(Some(pos));
                self.state.album_tracks_scroll_state =
                    self.state.album_tracks_scroll_state.content_length(len).position(pos);
                self.album_tracks.clone()
            }
            ActiveTab::Playlists => {
                self.state.playlist_tracks_search_term.clear();
                self.state.selected_playlist_track.select(Some(pos));
                self.state.playlist_tracks_scroll_state =
                    self.state.playlist_tracks_scroll_state.content_length(len).position(pos);
                self.playlist_tracks.clone()
            }
            _ => return,
        };

        self.initiate_main_queue(&list, pos).await;
    }

    async fn execute_primary_action(&mut self) {
        match self.state.active_section {
            ActiveSection::List => {
                if self.state.active_tab == ActiveTab::Library {
                    self.state.tracks_search_term.clear();
                    self.state.selected_track.select(Some(0));

                    let artists =
                        search_ranked_refs(&self.artists, &self.state.artists_search_term, true);

                    let selected = self.state.selected_artist.selected().unwrap_or(0);
                    let artist_id = artists.get(selected).map(|a| a.id.clone());

                    if let Some(id) = artist_id {
                        self.discography(&id).await;
                        self.state.artists_search_term.clear();
                        self.reposition_cursor(&id, Selectable::Artist);
                    }
                }

                if self.state.active_tab == ActiveTab::Albums {
                    self.state.album_tracks_search_term.clear();
                    self.state.selected_album_track.select(Some(0));
                    let albums =
                        search_ranked_refs(&self.albums, &self.state.albums_search_term, true);

                    let selected = self.state.selected_album.selected().unwrap_or(0);
                    let album_id = albums.get(selected).map(|a| a.id.clone());

                    if let Some(id) = album_id {
                        if self.open_album_group(&id) {
                            return;
                        }
                        self.album_tracks(&id).await;
                        self.state.albums_search_term.clear();
                        self.reposition_cursor(&id, Selectable::Album);
                    }
                }

                if self.state.active_tab == ActiveTab::Playlists {
                    self.open_playlist(Some(200)).await;
                }
            }
            ActiveSection::Tracks => match self.state.active_tab {
                ActiveTab::Library => self.play_selected_discography_row().await,
                tab @ (ActiveTab::Albums | ActiveTab::Playlists) => {
                    self.play_selected_flat_row(tab).await
                }
                _ => {}
            },
            ActiveSection::Queue => {
                self.relocate_queue_and_play().await;
            }
            ActiveSection::Lyrics => {
                // jump to that timestamp
                if let Some((_, lyrics_vec, _)) = &self.lyrics {
                    let selected = self.state.selected_lyric.selected().unwrap_or(0);

                    if let Some(lyric) = lyrics_vec.get(selected) {
                        let time = lyric.start as f64 / 10_000_000.0;

                        if time != 0.0 {
                            self.mpv_handle.seek(time, SeekFlag::Absolute).await;
                            self.play().await;
                            self.buffering = true;
                        }
                    }
                }
            }
            _ => {}
        }
    }

    async fn execute_play_all(&mut self) {
        let tracks: Vec<DiscographySong> = match self.state.active_section {
            ActiveSection::List => match self.state.active_tab {
                ActiveTab::Library => {
                    let artists =
                        search_ranked_refs(&self.artists, &self.state.artists_search_term, true);
                    let selected = self.state.selected_artist.selected().unwrap_or(0);
                    let Some(id) = artists.get(selected).map(|a| a.id.clone()) else {
                        return;
                    };
                    let raw = match get_discography(&self.db.pool, &id, self.client.as_ref()).await
                    {
                        Ok(t) if !t.is_empty() => t,
                        _ => {
                            if let Some(client) = self.client.as_ref() {
                                match client.discography(&id).await {
                                    Ok(t) => t,
                                    Err(_) => return,
                                }
                            } else {
                                return;
                            }
                        }
                    };
                    let saved = std::mem::take(&mut self.tracks);
                    self.group_tracks_into_albums(raw, None);
                    let ordered: Vec<DiscographySong> =
                        self.tracks.iter().filter(|t| !t.is_album_header()).cloned().collect();
                    self.tracks = saved;
                    ordered
                }
                ActiveTab::Albums => {
                    let albums =
                        search_ranked_refs(&self.albums, &self.state.albums_search_term, true);
                    let selected = self.state.selected_album.selected().unwrap_or(0);
                    let Some(id) = albums.get(selected).map(|a| a.id.clone()) else {
                        return;
                    };
                    if let Some(facet) = crate::album_groups::AlbumFacet::from_row_id(&id) {
                        self.queue_album_group(&facet, crate::album_groups::GroupQueue::Play).await;
                        return;
                    }
                    match get_album_tracks(&self.db.pool, &id, self.client.as_ref()).await {
                        Ok(t) if !t.is_empty() => t,
                        _ => {
                            if let Some(client) = self.client.as_ref() {
                                match client.album_tracks(&id).await {
                                    Ok(t) => t,
                                    Err(_) => return,
                                }
                            } else {
                                return;
                            }
                        }
                    }
                }
                ActiveTab::Playlists => {
                    let selected = self.state.selected_playlist.selected().unwrap_or(0);
                    let Some(id) = self.playlists.get(selected).map(|p| p.id.clone()) else {
                        return;
                    };
                    match get_playlist_tracks(&self.db.pool, &id, self.client.as_ref()).await {
                        Ok(t) if !t.is_empty() => t,
                        _ => {
                            if let Some(client) = self.client.as_ref() {
                                match client.playlist(&id, None).await {
                                    Ok(r) => r.items,
                                    Err(_) => return,
                                }
                            } else {
                                return;
                            }
                        }
                    }
                }
                _ => return,
            },
            ActiveSection::Tracks => match self.state.active_tab {
                ActiveTab::Library => {
                    self.tracks.iter().filter(|t| !t.is_album_header()).cloned().collect()
                }
                ActiveTab::Albums => self.album_tracks.clone(),
                ActiveTab::Playlists => self.playlist_tracks.clone(),
                _ => return,
            },
            _ => return,
        };
        let tracks: Vec<_> = tracks.into_iter().filter(|t| !t.disliked).collect();
        self.initiate_main_queue(&tracks, 0).await;
    }

    async fn execute_cancel_action(&mut self) {
        let artist_id = self.get_id_of_selected(&self.artists, Selectable::Artist);
        let album_id = self.get_id_of_selected(&self.albums, Selectable::Album);
        let album_track_id = self.get_id_of_selected(&self.album_tracks, Selectable::AlbumTrack);
        let track_id = self.get_id_of_selected(&self.tracks, Selectable::Track);
        let playlist_id = self.get_id_of_selected(&self.playlists, Selectable::Playlist);
        let playlist_track_id =
            self.get_id_of_selected(&self.playlist_tracks, Selectable::PlaylistTrack);

        match self.state.active_tab {
            ActiveTab::Library => match self.state.active_section {
                ActiveSection::List => {
                    self.state.artists_search_term = String::from("");
                    self.reposition_cursor(&artist_id, Selectable::Artist);
                }
                ActiveSection::Tracks => {
                    self.state.tracks_search_term = String::from("");
                    self.reposition_cursor(&track_id, Selectable::Track);
                }
                _ => {}
            },
            ActiveTab::Albums => match self.state.active_section {
                ActiveSection::List => {
                    // steps out of an open genre / year
                    if self.state.albums_search_term.is_empty() && self.close_album_group() {
                        return;
                    }
                    self.state.albums_search_term = String::from("");
                    self.reposition_cursor(&album_id, Selectable::Album);
                }
                ActiveSection::Tracks => {
                    self.state.album_tracks_search_term = String::from("");
                    self.reposition_cursor(&album_track_id, Selectable::AlbumTrack);
                }
                _ => {}
            },
            ActiveTab::Playlists => match self.state.active_section {
                ActiveSection::List => {
                    self.state.playlists_search_term = String::from("");
                    self.reposition_cursor(&playlist_id, Selectable::Playlist);
                }
                ActiveSection::Tracks => {
                    self.state.playlist_tracks_search_term = String::from("");
                    self.reposition_cursor(&playlist_track_id, Selectable::PlaylistTrack);
                }
                ActiveSection::Popup => {
                    self.state.active_section = self.state.last_section;
                }
                _ => {}
            },
            ActiveTab::Search => {
                self.searching = false;
                self.search_term = String::from("");
                self.state.active_tab = ActiveTab::Library;
            }
        }
    }

    fn show_help(&mut self) {
        self.show_help = !self.show_help;
        if self.show_help {
            self.state.help_scroll_state = ScrollbarState::new(0);
        }
    }

    /// The full list a queue action operates on, plus the selected track's position in it. For the
    /// discography that's the model and a model index, never the rendered rows.
    fn selected_tracks_and_index(&self) -> Option<(Vec<DiscographySong>, usize)> {
        match self.state.active_tab {
            ActiveTab::Library => {
                let row = self.state.selected_track.selected().unwrap_or(0);
                Some((self.tracks.clone(), self.track_view().model_index(row)?))
            }
            ActiveTab::Albums => {
                let id = self.get_id_of_selected(&self.album_tracks, Selectable::AlbumTrack);
                let pos = self.album_tracks.iter().position(|t| t.id == id)?;
                Some((self.album_tracks.clone(), pos))
            }
            ActiveTab::Playlists => {
                let id = self.get_id_of_selected(&self.playlist_tracks, Selectable::PlaylistTrack);
                let pos = self.playlist_tracks.iter().position(|t| t.id == id)?;
                Some((self.playlist_tracks.clone(), pos))
            }
            _ => None,
        }
    }

    async fn emplace_temp(&mut self, start: bool) {
        if self.state.active_section != ActiveSection::Tracks {
            return;
        }
        if let Some((items, selected)) = self.selected_tracks_and_index() {
            if start {
                self.push_next_to_temporary_queue(&items, selected).await;
            } else {
                self.push_to_temporary_queue(&items, selected, 1).await;
            }
        }
    }

    async fn emplace_main(&mut self) {
        if self.state.active_section != ActiveSection::Tracks {
            return;
        }
        match self.state.active_tab {
            ActiveTab::Library => {
                let id = self.get_id_of_selected(&self.tracks, Selectable::Track);
                let Some(track) = self.tracks.iter().find(|t| t.id == id) else {
                    return;
                };
                if let Some(album_id) = track.header_album_id() {
                    let album_tracks = crate::discography::album_tracks(&self.tracks, album_id)
                        .into_iter()
                        .cloned()
                        .collect::<Vec<DiscographySong>>();
                    self.append_to_main_queue(&album_tracks, 0).await;
                    return;
                }
                let track = track.clone();
                self.append_to_main_queue(std::slice::from_ref(&track), 0).await;
            }
            ActiveTab::Albums => {
                let id = self.get_id_of_selected(&self.album_tracks, Selectable::AlbumTrack);
                let Some(track) = self.album_tracks.iter().find(|t| t.id == id).cloned() else {
                    return;
                };
                self.append_to_main_queue(std::slice::from_ref(&track), 0).await;
            }
            ActiveTab::Playlists => {
                let id = self.get_id_of_selected(&self.playlist_tracks, Selectable::PlaylistTrack);
                let Some(track) = self.playlist_tracks.iter().find(|t| t.id == id).cloned() else {
                    return;
                };
                self.append_to_main_queue(std::slice::from_ref(&track), 0).await;
            }
            _ => {}
        }
    }

    async fn toggle_favorite_queue_item(&mut self, index: usize) {
        let Some(client) = &self.client else { return };
        let Some(song) = self.state.queue.get(index) else { return };
        let (id, favorite) = (song.id.clone(), !song.is_favorite);

        if client.set_favorite(&id, favorite).await.is_err() {
            self.warn("Failed to update favorite");
            return;
        }
        let _ = set_favorite_track(&self.db.pool, &id, favorite).await;

        for song in self.state.queue.iter_mut().filter(|s| s.id == id) {
            song.is_favorite = favorite;
        }
        for track in self
            .tracks
            .iter_mut()
            .chain(self.album_tracks.iter_mut())
            .chain(self.playlist_tracks.iter_mut())
            .filter(|t| t.id == id)
        {
            track.user_data.is_favorite = favorite;
        }
    }

    async fn toggle_favorite(&mut self) {
        match self.state.active_section {
            ActiveSection::List => {
                if let Some(client) = &self.client {
                    match self.state.active_tab {
                        ActiveTab::Library => {
                            let id = self.get_id_of_selected(&self.artists, Selectable::Artist);
                            if let Some(artist) =
                                self.original_artists.iter_mut().find(|a| a.id == id)
                            {
                                let _ = client
                                    .set_favorite(&artist.id, !artist.user_data.is_favorite)
                                    .await;
                                let _ = set_favorite_artist(
                                    &self.db.pool,
                                    &artist.id,
                                    !artist.user_data.is_favorite,
                                )
                                .await;
                                artist.user_data.is_favorite = !artist.user_data.is_favorite;
                                self.reorder_lists();
                                self.reposition_cursor(&id, Selectable::Artist);
                            }
                        }
                        ActiveTab::Albums => {
                            let id = self.get_id_of_selected(&self.albums, Selectable::Album);
                            if let Some(album) =
                                self.original_albums.iter_mut().find(|a| a.id == id)
                            {
                                let _ = client
                                    .set_favorite(&album.id, !album.user_data.is_favorite)
                                    .await;

                                let _ = set_favorite_album(
                                    &self.db.pool,
                                    &album.id,
                                    !album.user_data.is_favorite,
                                )
                                .await;
                                album.user_data.is_favorite = !album.user_data.is_favorite;
                                self.reorder_lists();
                                self.reposition_cursor(&id, Selectable::Album);
                            }
                            if let Some(album) = self
                                .tracks
                                .iter_mut()
                                .find(|a| a.header_album_id() == Some(id.as_str()))
                            {
                                album.user_data.is_favorite = !album.user_data.is_favorite;
                            }
                        }
                        ActiveTab::Playlists => {
                            let id = self.get_id_of_selected(&self.playlists, Selectable::Playlist);
                            if let Some(playlist) =
                                self.original_playlists.iter_mut().find(|a| a.id == id)
                            {
                                let _ = client
                                    .set_favorite(&playlist.id, !playlist.user_data.is_favorite)
                                    .await;
                                let _ = set_favorite_playlist(
                                    &self.db.pool,
                                    &playlist.id,
                                    !playlist.user_data.is_favorite,
                                )
                                .await;
                                playlist.user_data.is_favorite = !playlist.user_data.is_favorite;
                                self.reorder_lists();
                                self.reposition_cursor(&id, Selectable::Playlist);
                            }
                        }
                        _ => {}
                    }
                }
            }
            ActiveSection::Tracks => {
                if let Some(client) = &self.client {
                    match self.state.active_tab {
                        ActiveTab::Library => {
                            let id = self.get_id_of_selected(&self.tracks, Selectable::Track);
                            if let Some(track) = self.tracks.iter_mut().find(|t| t.id == id) {
                                let _ = client
                                    .set_favorite(&track.id, !track.user_data.is_favorite)
                                    .await;
                                let _ = set_favorite_track(
                                    &self.db.pool,
                                    &track.id,
                                    !track.user_data.is_favorite,
                                )
                                .await;
                                track.user_data.is_favorite = !track.user_data.is_favorite;
                                if let Some(tr) =
                                    self.state.queue.iter_mut().find(|t| t.id == track.id)
                                {
                                    tr.is_favorite = !tr.is_favorite;
                                }
                                if track.is_album_header() {
                                    let id = track.id.replace("_album_", "");
                                    if let Some(album) = self.albums.iter_mut().find(|a| a.id == id)
                                    {
                                        album.user_data.is_favorite = !album.user_data.is_favorite;
                                    }
                                    let _ = set_favorite_album(
                                        &self.db.pool,
                                        &id,
                                        !track.user_data.is_favorite,
                                    )
                                    .await;
                                    if let Some(album) =
                                        self.original_albums.iter_mut().find(|a| a.id == id)
                                    {
                                        album.user_data.is_favorite = !album.user_data.is_favorite;
                                    }
                                    self.reorder_lists();
                                }
                            }
                        }
                        ActiveTab::Albums => {
                            let id =
                                self.get_id_of_selected(&self.album_tracks, Selectable::AlbumTrack);
                            if let Some(track) = self.album_tracks.iter_mut().find(|t| t.id == id) {
                                let _ = client
                                    .set_favorite(&track.id, !track.user_data.is_favorite)
                                    .await;
                                let _ = set_favorite_track(
                                    &self.db.pool,
                                    &track.id,
                                    !track.user_data.is_favorite,
                                )
                                .await;
                                track.user_data.is_favorite = !track.user_data.is_favorite;
                                if let Some(tr) =
                                    self.state.queue.iter_mut().find(|t| t.id == track.id)
                                {
                                    tr.is_favorite = !tr.is_favorite;
                                }
                            }
                        }
                        ActiveTab::Playlists => {
                            let id = self.get_id_of_selected(
                                &self.playlist_tracks,
                                Selectable::PlaylistTrack,
                            );
                            if let Some(track) =
                                self.playlist_tracks.iter_mut().find(|t| t.id == id)
                            {
                                let _ = client
                                    .set_favorite(&track.id, !track.user_data.is_favorite)
                                    .await;
                                let _ = set_favorite_track(
                                    &self.db.pool,
                                    &track.id,
                                    !track.user_data.is_favorite,
                                )
                                .await;
                                track.user_data.is_favorite = !track.user_data.is_favorite;
                                if let Some(tr) =
                                    self.state.queue.iter_mut().find(|t| t.id == track.id)
                                {
                                    tr.is_favorite = !tr.is_favorite;
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            ActiveSection::Queue => {
                let selected = self.state.selected_queue_item.selected().unwrap_or(0);
                self.toggle_favorite_queue_item(selected).await;
            }
            _ => {}
        }
    }

    /// `d` / `D` on the album or playlist list acts on the whole album / playlist.
    async fn download_selected_container(&mut self, remove: bool) {
        let result = match self.state.active_tab {
            ActiveTab::Albums => {
                let id = self.get_id_of_selected(&self.albums, Selectable::Album);
                if crate::album_groups::is_group_row(&id) {
                    self.warn("Open the group to download its albums");
                    return;
                }
                let Some(album) = self.albums.iter().find(|a| a.id == id).cloned() else {
                    return;
                };
                self.download_album(&album, remove).await
            }
            ActiveTab::Playlists => {
                let id = self.get_id_of_selected(&self.playlists, Selectable::Playlist);
                let Some(playlist) = self.playlists.iter().find(|p| p.id == id).cloned() else {
                    return;
                };
                self.download_playlist(&playlist.id, &playlist.name, remove).await
            }
            _ => return,
        };

        if let Err(e) = result {
            self.error(e);
        }
    }

    /// Queue (or remove) every track of an album. Downloads refresh the discography in the
    /// background first since the tracks may never have been fetched; removals act on what is
    /// already stored locally.
    pub async fn download_album(&mut self, album: &Album, remove: bool) -> Result<(), String> {
        if remove {
            let tracks = get_album_tracks(&self.db.pool, &album.id, self.client.as_ref())
                .await
                .map_err(|_| format!("Failed fetching tracks of {}.", album.name))?;
            return self.queue_tracks_download_now(tracks, &album.name, true).await;
        }

        let Some(client) = self.client.clone() else {
            return Err("Not available offline.".to_string());
        };
        let parent = match album.album_artists.first() {
            Some(artist) => artist.id.clone(),
            None => album.parent_id.clone(),
        };

        self.notify(format!("Fetching {}", album.name));
        let pool = Arc::clone(&self.db.pool);
        let status_tx = self.db.status_tx.clone();
        let cmd_tx = self.db.cmd_tx.clone();
        let album_id = album.id.clone();
        let name = album.name.clone();
        tokio::spawn(async move {
            let refreshed = t_discography_updater(
                Arc::clone(&pool),
                parent.clone(),
                status_tx.clone(),
                Arc::clone(&client),
            )
            .await
            .is_ok();
            let tracks = if refreshed {
                get_album_tracks(&pool, &album_id, Some(&client)).await.ok()
            } else {
                None
            };
            let status = match tracks {
                Some(tracks) => queue_tracks_download(&cmd_tx, tracks, &name, false).await,
                None => Status::Error { error: format!("Failed to fetch {}.", name) },
            };
            let _ = status_tx.send(status).await;
        });
        Ok(())
    }

    /// Same for a playlist. Membership is only in the db once the playlist has been opened, so
    /// downloads refresh it first.
    pub async fn download_playlist(
        &mut self,
        playlist_id: &str,
        name: &str,
        remove: bool,
    ) -> Result<(), String> {
        if remove {
            let tracks = get_playlist_tracks(&self.db.pool, playlist_id, self.client.as_ref())
                .await
                .map_err(|_| "Failed fetching playlist tracks.".to_string())?;
            return self.queue_tracks_download_now(tracks, name, true).await;
        }

        let Some(client) = self.client.clone() else {
            return Err("Not available offline.".to_string());
        };

        self.notify(format!("Fetching {}", name));
        let pool = Arc::clone(&self.db.pool);
        let status_tx = self.db.status_tx.clone();
        let cmd_tx = self.db.cmd_tx.clone();
        let playlist_id = playlist_id.to_string();
        let name = name.to_string();
        tokio::spawn(async move {
            let refreshed = t_playlist_updater(
                Arc::clone(&pool),
                playlist_id.clone(),
                status_tx.clone(),
                Arc::clone(&client),
            )
            .await
            .is_ok();
            let tracks = if refreshed {
                get_playlist_tracks(&pool, &playlist_id, Some(&client)).await.ok()
            } else {
                None
            };
            let status = match tracks {
                Some(tracks) => queue_tracks_download(&cmd_tx, tracks, &name, false).await,
                None => Status::Error { error: format!("Failed to fetch {}.", name) },
            };
            let _ = status_tx.send(status).await;
        });
        Ok(())
    }

    async fn queue_tracks_download_now(
        &mut self,
        tracks: Vec<DiscographySong>,
        name: &str,
        remove: bool,
    ) -> Result<(), String> {
        match queue_tracks_download(&self.db.cmd_tx, tracks, name, remove).await {
            Status::Notice { message } => {
                self.notify(message);
                Ok(())
            }
            Status::Error { error } => Err(error),
            _ => Ok(()),
        }
    }

    async fn download(&mut self, remove: bool) {
        if self.state.active_section == ActiveSection::List {
            self.download_selected_container(remove).await;
            return;
        }
        if self.state.active_section != ActiveSection::Tracks {
            return;
        }

        let (id, selectable, playlist_id) = match self.state.active_tab {
            ActiveTab::Library => {
                (self.get_id_of_selected(&self.tracks, Selectable::Track), Selectable::Track, None)
            }
            ActiveTab::Albums => (
                self.get_id_of_selected(&self.album_tracks, Selectable::AlbumTrack),
                Selectable::AlbumTrack,
                None,
            ),
            ActiveTab::Playlists => (
                self.get_id_of_selected(&self.playlist_tracks, Selectable::PlaylistTrack),
                Selectable::PlaylistTrack,
                Some(self.state.current_playlist.id.clone()),
            ),
            _ => return,
        };

        let tracks = match selectable {
            Selectable::Track => &mut self.tracks,
            Selectable::AlbumTrack => &mut self.album_tracks,
            Selectable::PlaylistTrack => &mut self.playlist_tracks,
            _ => unreachable!(),
        };

        if let (Selectable::Track, Some(album_id)) =
            (&selectable, id.strip_prefix(crate::discography::ALBUM_HEADER_PREFIX))
        {
            let album_tracks = crate::discography::album_tracks(&self.tracks, album_id)
                .into_iter()
                .cloned()
                .collect::<Vec<_>>();

            if remove {
                let _ = self
                    .db
                    .cmd_tx
                    .send(Command::Remove(RemoveCommand::Tracks { tracks: album_tracks.clone() }))
                    .await;

                if self.client.is_none() {
                    for track in album_tracks {
                        self.tracks.retain(|t| t.id != track.id);
                        self.album_tracks.retain(|t| t.id != track.id);
                        self.playlist_tracks.retain(|t| t.id != track.id);
                        let _ = self.remove_from_queue_by_id(track.id).await;
                    }
                }
            } else {
                let to_download = album_tracks
                    .into_iter()
                    .filter(|t| !matches!(t.download_status, DownloadStatus::Downloaded))
                    .collect::<Vec<_>>();

                let _ = self
                    .db
                    .cmd_tx
                    .send(Command::Download(DownloadCommand::Tracks { tracks: to_download }))
                    .await;
            }

            return;
        }

        // Single track handling
        if let Some(track) = tracks.iter_mut().find(|t| t.id == id) {
            if remove {
                track.download_status = DownloadStatus::NotDownloaded;

                let _ = self
                    .db
                    .cmd_tx
                    .send(Command::Remove(RemoveCommand::Track { track: Box::new(track.clone()) }))
                    .await;

                if self.client.is_none() {
                    self.tracks.retain(|t| t.id != id);
                    self.album_tracks.retain(|t| t.id != id);
                    self.playlist_tracks.retain(|t| t.id != id);
                    let _ = self.remove_from_queue_by_id(id).await;
                }
            } else {
                let _ = self
                    .db
                    .cmd_tx
                    .send(Command::Download(DownloadCommand::Track {
                        track: Box::new(track.clone()),
                        playlist_id,
                    }))
                    .await;
            }
        }

        // shared cleanup
        let album_order = self.discography_album_ids();
        self.group_tracks_into_albums(self.tracks.clone(), Some(album_order));

        if self.tracks.is_empty() {
            self.artists.retain(|t| t.id != self.state.current_artist.id);
            self.original_artists.retain(|t| t.id != self.state.current_artist.id);
        }

        if self.album_tracks.is_empty() {
            self.albums.retain(|t| t.id != self.state.current_album.id);
            self.original_albums.retain(|t| t.id != self.state.current_album.id);
        }

        if self.playlist_tracks.is_empty() {
            self.playlists.retain(|t| t.id != self.state.current_playlist.id);
            self.original_playlists.retain(|t| t.id != self.state.current_playlist.id);
        }

        if self.tracks.is_empty() && self.album_tracks.is_empty() && self.playlist_tracks.is_empty()
        {
            self.state.active_section = ActiveSection::List;
            self.state.active_tab = ActiveTab::Library;
            self.state.selected_artist.select(Some(0));
            self.state.selected_album.select(Some(0));
            self.state.selected_playlist.select(Some(0));
        }
    }

    /// Opens the playlist under the cursor.
    /// limit: if set, the playlist is opened with that many tracks and fetched fully with a delay
    pub async fn open_playlist(&mut self, limit: Option<usize>) {
        self.state.playlist_tracks_search_term.clear();
        self.state.selected_playlist_track.select(Some(0));

        let playlist_id = if !self.state.playlists_search_term.is_empty() {
            let playlists =
                search_ranked_refs(&self.playlists, &self.state.playlists_search_term, false);

            let selected = self.state.selected_playlist.selected().unwrap_or(0);
            playlists.get(selected).map(|p| p.id.clone())
        } else {
            let selected = self.state.selected_playlist.selected().unwrap_or(0);
            self.playlists.get(selected).map(|p| p.id.clone())
        };

        let Some(id) = playlist_id else {
            return;
        };

        self.playlist(&id, limit).await;

        self.state.playlists_search_term.clear();
        self.reposition_cursor(&id, Selectable::Playlist);
    }
}

fn move_down(selected: Option<usize>, len: usize) -> usize {
    let sel = selected.unwrap_or(len.saturating_sub(1));
    if sel + 1 >= len {
        sel
    } else {
        sel + 1
    }
}

fn move_up(selected: Option<usize>) -> usize {
    selected.unwrap_or(0).saturating_sub(1)
}

/// First track of the album whose header is at `header_row`, or the header itself when collapsed.
fn album_start_row(view: &DiscographyView, tracks: &[DiscographySong], header_row: usize) -> usize {
    match view.track(tracks, header_row + 1) {
        Some(t) if !t.is_album_header() => header_row + 1,
        _ => header_row,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ActionCategory {
    /// Moving selection or position within lists and UI
    Navigation,

    /// Library browsing and content management
    Library,

    /// Queue manipulation and ordering
    Queue,

    /// Media playback control
    Playback,

    /// Text input and editing
    Input,

    /// User interface control and pane management
    UI,

    /// Application lifecycle and external commands
    System,
}

impl ActionCategory {
    pub fn title(self) -> &'static str {
        match self {
            ActionCategory::Navigation => "Navigation",
            ActionCategory::Library => "Library",
            ActionCategory::Queue => "Queue",
            ActionCategory::Playback => "Playback",
            ActionCategory::Input => "Input",
            ActionCategory::UI => "Interface",
            ActionCategory::System => "System",
        }
    }
}

/// Enum types for section switching
/// Active global tab
/// Used to identify which list is currently active for keyboard input and other context-sensitive actions.
pub enum Selectable {
    Artist,
    Album,
    AlbumTrack,
    Track,
    Playlist,
    PlaylistTrack,
    Popup,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
pub enum ActiveTab {
    #[default]
    Library,
    Albums,
    Playlists,
    Search,
}

// Music - active "section"
#[derive(Debug, PartialEq, Clone, Copy, Default, Serialize, Deserialize)]
pub enum ActiveSection {
    #[default]
    #[serde(alias = "Artists")] // TODO: remove -- backwards compatibility
    List,
    Tracks,
    Queue,
    Lyrics,
    Popup,
}

/// Search - active "section"
#[derive(Debug, Default, Serialize, Deserialize)]
pub enum SearchSection {
    #[default]
    Artists,
    Albums,
    Tracks,
}

/// Tracks already in the wanted state are skipped. Removal covers queued and in-flight
/// downloads too, which the db task cancels.
async fn queue_tracks_download(
    cmd_tx: &tokio::sync::mpsc::Sender<Command>,
    tracks: Vec<DiscographySong>,
    name: &str,
    remove: bool,
) -> Status {
    let tracks = tracks
        .into_iter()
        .filter(|t| {
            if remove {
                !matches!(t.download_status, DownloadStatus::NotDownloaded)
            } else {
                !matches!(t.download_status, DownloadStatus::Downloaded)
            }
        })
        .collect::<Vec<_>>();

    let n = tracks.len();
    if n == 0 {
        return Status::Notice { message: format!("Nothing to do for {}", name) };
    }

    let command = if remove {
        Command::Remove(RemoveCommand::Tracks { tracks })
    } else {
        Command::Download(DownloadCommand::Tracks { tracks })
    };
    if cmd_tx.send(command).await.is_err() {
        return Status::Error { error: "Database task is gone.".to_string() };
    }

    let verb = if remove { "Removing" } else { "Downloading" };
    Status::Notice { message: format!("{} {} tracks from {}", verb, n, name) }
}
