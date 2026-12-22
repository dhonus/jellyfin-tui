/* --------------------------
Keyboard related functions
    - The entry point for handling keyboard events is the `process_terminal_events` function
    - Handles all key events - movement within the program, seeking, volume control, etc.
    - Also used for searching
-------------------------- */
use crate::{client::DiscographySong, text, tui::App};
use std::borrow::Cow;

use crate::database::extension::{
    get_album_tracks, get_discography, get_playlist_tracks, set_favorite_album,
    set_favorite_artist, set_favorite_playlist, set_favorite_track,
};
use crate::discography::{self, DiscographyView};
use crate::mpv::SeekFlag;
use crate::select::SelectPane;
use crate::text::search_ranked_indices;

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
                Event::Mouse(m) => {
                    self.recent_input_activity = tokio::time::Instant::now();
                    if self.mouse.enabled {
                        self.process_mouse_event(m).await;
                    }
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

    pub(crate) async fn route_action(&mut self, action: &Action) {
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
                Action::Cancel => return self.exit_select_mode(),
                // `v` keeps its meaning from entry. Esc is the exit; a second one just
                // meant discarding the selection by accident
                Action::ToggleSelectMode | Action::PlayPause | Action::Enter => {
                    return self.toggle_select_item();
                }
                Action::Delete => {
                    if pane == SelectPane::Playlist {
                        self.request_playlist_selection_removal();
                    }
                    return;
                }
                Action::MoveItemUp | Action::MoveItemDown => return,
                Action::Popup => return self.request_popup(false).await,
                Action::GlobalPopup => return self.request_popup(true).await,
                // navigation keeps working while selecting
                Action::Up => return self.select_previous(),
                Action::Down => return self.select_next(),
                Action::Jump(lines) => return self.jump(*lines),
                Action::PageUp => return self.page_up(),
                Action::PageDown => return self.page_down(),
                Action::JumpFirst => return self.go_first(),
                Action::JumpLast => return self.go_last(),
                Action::JumpForward => return self.jump_forward(),
                Action::JumpBackward => return self.jump_backward(),
                Action::Quit => return self.exit().await,
                Action::Help => return self.show_help(),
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
            // width only means something side by side, height only when stacked
            Action::WidenPane | Action::ShrinkPane | Action::HeightenPane | Action::ShortenPane => {
                let grow = matches!(action, Action::WidenPane | Action::HeightenPane);
                let height = matches!(action, Action::HeightenPane | Action::ShortenPane);
                let is_vertical =
                    self.layout_mode.is_vertical(self.last_term_size.0, self.vertical_threshold);
                if is_vertical == height {
                    self.resize_pane(self.state.active_section, grow, height);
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
        let focused = self.focused();
        match action {
            Action::Cancel | Action::Tab(1) => {
                self.locally_searching = false;
                if let Some(which) = focused {
                    self.edit_search_term(which, String::clear);
                }
            }
            Action::Enter => {
                if self.state.active_tab != ActiveTab::Search {
                    self.locally_searching = false;
                }
                // confirming a list search opens the item, whose tracks start unfiltered
                if self.state.active_section == ActiveSection::List {
                    match self.state.active_tab {
                        ActiveTab::Library => self.state.tracks_search_term.clear(),
                        ActiveTab::Albums => self.state.album_tracks_search_term.clear(),
                        ActiveTab::Playlists => self.state.playlist_tracks_search_term.clear(),
                        ActiveTab::Search => {}
                    }
                }
            }
            Action::DeleteBack => {
                if let Some(which) = focused {
                    self.edit_search_term(which, |term| {
                        term.pop();
                    });
                }
            }
            Action::Delete => {
                if let Some(which) = focused {
                    self.edit_search_term(which, String::clear);
                }
            }
            Action::Type(c) => {
                if let Some(which) = focused {
                    self.search_term_mut(which).push(*c);
                    self.select_by_index(which, 0);
                }
            }
            _ => {}
        }
    }

    pub(crate) async fn execute_seek(&mut self, secs: i64) {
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

            Action::Down | Action::Up | Action::JumpFirst | Action::JumpLast => {
                let state = &mut self.state;
                let (list, scroll) = match state.search_section {
                    SearchSection::Artists => {
                        (&mut state.selected_search_artist, &mut state.search_artist_scroll_state)
                    }
                    SearchSection::Albums => {
                        (&mut state.selected_search_album, &mut state.search_album_scroll_state)
                    }
                    SearchSection::Tracks => {
                        (&mut state.selected_search_track, &mut state.search_track_scroll_state)
                    }
                };
                match action {
                    Action::Down => {
                        list.select_next();
                        scroll.next();
                    }
                    Action::Up => {
                        list.select_previous();
                        scroll.prev();
                    }
                    Action::JumpFirst => {
                        list.select_first();
                        scroll.first();
                    }
                    _ => {
                        list.select_last();
                        scroll.last();
                    }
                }
            }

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

    /// The list the cursor keys act on, when a list or track pane has focus.
    pub(crate) fn focused(&self) -> Option<Selectable> {
        Some(match (self.state.active_section, self.state.active_tab) {
            (ActiveSection::List, ActiveTab::Library) => Selectable::Artist,
            (ActiveSection::List, ActiveTab::Albums) => Selectable::Album,
            (ActiveSection::List, ActiveTab::Playlists) => Selectable::Playlist,
            (ActiveSection::Tracks, ActiveTab::Library) => Selectable::Track,
            (ActiveSection::Tracks, ActiveTab::Albums) => Selectable::AlbumTrack,
            (ActiveSection::Tracks, ActiveTab::Playlists) => Selectable::PlaylistTrack,
            _ => return None,
        })
    }

    fn search_term(&self, which: Selectable) -> &String {
        match which {
            Selectable::Artist => &self.state.artists_search_term,
            Selectable::Album => &self.state.albums_search_term,
            Selectable::AlbumTrack => &self.state.album_tracks_search_term,
            Selectable::Track => &self.state.tracks_search_term,
            Selectable::Playlist => &self.state.playlists_search_term,
            Selectable::PlaylistTrack => &self.state.playlist_tracks_search_term,
            Selectable::Popup => &self.popup_search_term,
        }
    }

    fn search_term_mut(&mut self, which: Selectable) -> &mut String {
        match which {
            Selectable::Artist => &mut self.state.artists_search_term,
            Selectable::Album => &mut self.state.albums_search_term,
            Selectable::AlbumTrack => &mut self.state.album_tracks_search_term,
            Selectable::Track => &mut self.state.tracks_search_term,
            Selectable::Playlist => &mut self.state.playlists_search_term,
            Selectable::PlaylistTrack => &mut self.state.playlist_tracks_search_term,
            Selectable::Popup => &mut self.popup_search_term,
        }
    }

    fn selected_row(&self, which: Selectable) -> Option<usize> {
        match which {
            Selectable::Artist => self.state.selected_artist.selected(),
            Selectable::Album => self.state.selected_album.selected(),
            Selectable::AlbumTrack => self.state.selected_album_track.selected(),
            Selectable::Track => self.state.selected_track.selected(),
            Selectable::Playlist => self.state.selected_playlist.selected(),
            Selectable::PlaylistTrack => self.state.selected_playlist_track.selected(),
            Selectable::Popup => self.popup.selected.selected(),
        }
    }

    /// The tracks behind one of the three track panes.
    pub(crate) fn track_list(&self, which: Selectable) -> Option<&Vec<DiscographySong>> {
        match which {
            Selectable::Track => Some(&self.tracks),
            Selectable::AlbumTrack => Some(&self.album_tracks),
            Selectable::PlaylistTrack => Some(&self.playlist_tracks),
            _ => None,
        }
    }

    pub(crate) fn track_list_mut(
        &mut self,
        which: Selectable,
    ) -> Option<&mut Vec<DiscographySong>> {
        match which {
            Selectable::Track => Some(&mut self.tracks),
            Selectable::AlbumTrack => Some(&mut self.album_tracks),
            Selectable::PlaylistTrack => Some(&mut self.playlist_tracks),
            _ => None,
        }
    }

    /// Change a pane's search term, keeping the cursor on the item it was on.
    fn edit_search_term(&mut self, which: Selectable, edit: impl FnOnce(&mut String)) {
        let id = self.selected_id(which);
        let was_searching = !self.search_term(which).is_empty();
        edit(self.search_term_mut(which));
        // leaving a discography search lands on the result, as Enter does
        if matches!(which, Selectable::Track) && was_searching && self.search_term(which).is_empty()
        {
            self.land_on_track(&id);
        } else {
            self.reposition_cursor(&id, which);
        }
    }

    /// Put `selectable`'s cursor on the item with `id`.
    pub fn reposition_cursor(&mut self, id: &str, selectable: Selectable) {
        let term = self.search_term(selectable);
        let row = match selectable {
            // The discography owns its row lookup: its rows are a view over the model, not the
            // backing Vec. An unknown id (nothing selected, or gone after a refresh) leaves the
            // cursor put, and re-selecting clamps it back into range
            Selectable::Track => Some(
                self.track_view()
                    .row_of_id(&self.tracks, id)
                    .unwrap_or_else(|| self.state.selected_track.selected().unwrap_or(0)),
            ),
            Selectable::Artist => row_of_id(&self.artists, term, id),
            Selectable::Album => row_of_id(&self.albums, term, id),
            Selectable::AlbumTrack => row_of_id(&self.album_tracks, term, id),
            Selectable::Playlist => row_of_id(&self.playlists, term, id),
            Selectable::PlaylistTrack => row_of_id(&self.playlist_tracks, term, id),
            Selectable::Popup => self
                .popup
                .current_menu
                .as_ref()
                .and_then(|menu| row_of_id(&menu.options(&self.symbols), term, id)),
        };
        if let Some(row) = row {
            self.select_by_index(selectable, row);
        }
    }

    /// Id of the item under `which`'s cursor, empty if there is none.
    pub fn selected_id(&self, which: Selectable) -> String {
        match which {
            Selectable::Artist => self.get_id_of_selected(&self.artists, which),
            Selectable::Album => self.get_id_of_selected(&self.albums, which),
            Selectable::AlbumTrack => self.get_id_of_selected(&self.album_tracks, which),
            Selectable::Playlist => self.get_id_of_selected(&self.playlists, which),
            Selectable::PlaylistTrack => self.get_id_of_selected(&self.playlist_tracks, which),
            // the discography resolves its own selection, as in `reposition_cursor`
            Selectable::Track => {
                let row = self.state.selected_track.selected().unwrap_or(0);
                self.track_view().track(&self.tracks, row).map(|t| t.id.clone()).unwrap_or_default()
            }
            Selectable::Popup => {
                self.popup.current_menu.as_ref().map_or_else(String::new, |menu| {
                    self.get_id_of_selected(&menu.options(&self.symbols), which)
                })
            }
        }
    }

    /// `selected_id` over a list the caller holds. Only the popup needs this, for its options.
    pub fn get_id_of_selected<T: Searchable>(&self, items: &[T], selectable: Selectable) -> String {
        if matches!(selectable, Selectable::Track) {
            return self.selected_id(selectable);
        }
        let selected = self.selected_row(selectable).unwrap_or(0);
        search_ranked_indices(items, self.search_term(selectable), true)
            .get(selected)
            .map(|&i| items[i].id().to_string())
            .unwrap_or_default()
    }

    /// Move `which`'s cursor to row `index` of what its search term leaves, clamped.
    pub fn select_by_index(&mut self, which: Selectable, index: usize) {
        let term = self.search_term(which);
        let len = match which {
            Selectable::Track => return self.select_track_row(index),
            Selectable::Popup => return self.popup.selected.select(Some(index)),
            Selectable::Artist => search_ranked_indices(&self.artists, term, true).len(),
            Selectable::Album => search_ranked_indices(&self.albums, term, true).len(),
            Selectable::AlbumTrack => search_ranked_indices(&self.album_tracks, term, true).len(),
            Selectable::Playlist => search_ranked_indices(&self.playlists, term, true).len(),
            Selectable::PlaylistTrack => {
                search_ranked_indices(&self.playlist_tracks, term, true).len()
            }
        };
        if len == 0 {
            return;
        }
        let index = index.min(len - 1);

        let state = &mut self.state;
        let (cursor, scroll) = match which {
            Selectable::Artist => (&mut state.selected_artist, &mut state.artists_scroll_state),
            Selectable::Album => (&mut state.selected_album, &mut state.albums_scroll_state),
            Selectable::AlbumTrack => {
                (&mut state.selected_album_track, &mut state.album_tracks_scroll_state)
            }
            Selectable::Playlist => {
                (&mut state.selected_playlist, &mut state.playlists_scroll_state)
            }
            Selectable::PlaylistTrack => {
                (&mut state.selected_playlist_track, &mut state.playlist_tracks_scroll_state)
            }
            Selectable::Track | Selectable::Popup => return,
        };
        cursor.select(Some(index));
        *scroll = scroll.content_length(len).position(index);
    }

    /// One keyboard resize step. False at a limit.
    pub(crate) fn resize_step(
        &mut self,
        section: ActiveSection,
        grow: bool,
        vertical: bool,
    ) -> bool {
        let p = &mut self.preferences;
        let before = (p.horizontal_pane_ratios, p.vertical_pane_ratios);
        p.widen_current_pane(&section, grow, vertical, self.last_term_size.0);
        before != (p.horizontal_pane_ratios, p.vertical_pane_ratios)
    }

    /// Stacked, a ratio point is usually less than a row, so step until a pane moves.
    fn resize_pane(&mut self, section: ActiveSection, grow: bool, vertical: bool) {
        let container = self.mouse.container();
        let before = self.build_vertical_chunks(container);
        while self.resize_step(section, grow, vertical)
            && vertical
            && self.build_vertical_chunks(container) == before
        {}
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
            ActiveSection::List | ActiveSection::Tracks => self.move_cursor(-1),
            ActiveSection::Queue => {
                self.state.selected_queue_item_manual_override = true;
                let selected = self.state.selected_queue_item.selected().unwrap_or(0);
                self.state.selected_queue_item.select(Some(selected.saturating_sub(1)));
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
            ActiveSection::List | ActiveSection::Tracks => self.move_cursor(1),
            ActiveSection::Queue => {
                self.state.selected_queue_item_manual_override = true;
                if self.state.queue.is_empty() {
                    return;
                }
                let selected = self.state.selected_queue_item.selected().unwrap_or(0);
                let last = self.state.queue.len() - 1;
                self.state.selected_queue_item.select(Some((selected + 1).min(last)));
            }
            ActiveSection::Lyrics => {
                self.state.selected_lyric_manual_override = true;
                if self.lyrics.as_ref().is_some_and(|(_, lyrics, _)| !lyrics.is_empty()) {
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

    /// Move the cursor of the focused list by `delta` rows.
    fn move_cursor(&mut self, delta: isize) {
        let state = &mut self.state;
        match state.active_section {
            ActiveSection::Queue if !state.queue.is_empty() => {
                state.selected_queue_item_manual_override = true;
                let last = state.queue.len() - 1;
                let row = state.selected_queue_item.selected().unwrap_or(0).min(last);
                state.selected_queue_item.select(Some(row.saturating_add_signed(delta).min(last)));
            }
            ActiveSection::Lyrics => {
                let len = self.lyrics.as_ref().map_or(0, |(_, lyrics, _)| lyrics.len());
                if len > 0 {
                    state.selected_lyric_manual_override = true;
                    let row = state.selected_lyric.selected().unwrap_or(state.current_lyric);
                    let row = row.min(len - 1).saturating_add_signed(delta).min(len - 1);
                    state.selected_lyric.select(Some(row));
                }
            }
            _ => {}
        }
        if let Some(which) = self.focused() {
            let row = self.selected_row(which).map_or(0, |row| row.saturating_add_signed(delta));
            self.select_by_index(which, row);
        }
        self.dirty = true;
    }

    fn go_first(&mut self) {
        match self.state.active_section {
            ActiveSection::List | ActiveSection::Tracks => {
                if let Some(which) = self.focused() {
                    self.select_by_index(which, 0);
                }
            }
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
            ActiveSection::List | ActiveSection::Tracks => {
                if let Some(which) = self.focused() {
                    self.select_by_index(which, usize::MAX);
                }
            }
            ActiveSection::Queue => {
                if !self.state.queue.is_empty() {
                    self.state.selected_queue_item_manual_override = true;
                    self.state.selected_queue_item.select(Some(self.state.queue.len() - 1));
                }
            }
            ActiveSection::Lyrics => {
                self.state.selected_lyric_manual_override = true;
                if let Some((_, lyrics, _)) = self.lyrics.as_ref().filter(|(_, l, _)| !l.is_empty())
                {
                    self.state.selected_lyric.select(Some(lyrics.len() - 1));
                }
            }
            ActiveSection::Popup => {
                self.popup.selected.select_last();
            }
        }
    }

    fn jump_lyrics_paragraph(&mut self, forward: bool) {
        let Some((_, lyrics, _)) = &self.lyrics else {
            return;
        };
        let blank: Vec<bool> = lyrics.iter().map(|l| l.text.trim().is_empty()).collect();
        let row = self.state.selected_lyric.selected().unwrap_or(self.state.current_lyric);
        if let Some(target) = crate::helpers::paragraph_jump(&blank, row, forward) {
            self.state.selected_lyric_manual_override = true;
            self.state.selected_lyric.select(Some(target));
        }
    }

    fn jump_forward(&mut self) {
        if self.state.active_section == ActiveSection::Lyrics {
            return self.jump_lyrics_paragraph(true);
        }
        match self.focused() {
            // start of the next album: its first track, or the header if collapsed
            Some(Selectable::Track) => {
                let Some(row) = self.state.selected_track.selected() else {
                    return;
                };
                let view = self.track_view();
                if view.track(&self.tracks, row).is_some_and(|t| t.is_album_header()) {
                    let start = album_start_row(&view, &self.tracks, row);
                    if start != row {
                        self.select_track_row(start);
                        return;
                    }
                }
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
            Some(which) => self.jump_letter(which, true),
            None => {}
        }
    }

    fn jump_backward(&mut self) {
        if self.state.active_section == ActiveSection::Lyrics {
            return self.jump_lyrics_paragraph(false);
        }
        match self.focused() {
            // go to the start of the current album; if already there, the previous one
            Some(Selectable::Track) => {
                let Some(row) = self.state.selected_track.selected() else {
                    return;
                };
                let view = self.track_view();
                let Some((header_row, _)) = view.header_at_or_above(&self.tracks, row) else {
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
            Some(which) => self.jump_letter(which, false),
            None => {}
        }
    }

    /// To the nearest row filed under another letter. Only the left-hand lists go by name.
    fn jump_letter(&mut self, which: Selectable, forward: bool) {
        let selected = self.selected_row(which).unwrap_or(0);
        let term = self.search_term(which);
        let row = match which {
            Selectable::Artist => {
                other_letter_row(&self.artists, term, selected, forward, text::initial)
            }
            Selectable::Album => {
                other_letter_row(&self.albums, term, selected, forward, text::initial)
            }
            // playlists aren't filed without their leading article
            Selectable::Playlist => {
                other_letter_row(&self.playlists, term, selected, forward, |name| {
                    text::fold(name).chars().next()
                })
            }
            _ => None,
        };
        if let Some(row) = row {
            self.select_by_index(which, row);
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
            self.land_on_track(&anchor);
        }
    }

    /// Album / playlist tabs. Resolves to a position in the full list before enqueueing, so a
    /// filtered view still plays through the whole thing rather than just the matches.
    async fn play_selected_flat_row(&mut self, which: Selectable) {
        let Some(list) = self.track_list(which).cloned() else {
            return;
        };
        let id = self.selected_id(which);
        let row = self.selected_row(which).unwrap_or(0);
        let pos = list.iter().position(|t| t.id == id).unwrap_or(row);

        self.search_term_mut(which).clear();
        self.select_by_index(which, pos);
        self.initiate_main_queue(&list, pos).await;
    }

    async fn execute_primary_action(&mut self) {
        match self.state.active_section {
            ActiveSection::List => match self.state.active_tab {
                ActiveTab::Library => {
                    self.state.tracks_search_term.clear();
                    self.state.selected_track.select(Some(0));

                    let id = self.selected_id(Selectable::Artist);
                    if !id.is_empty() {
                        self.discography(&id).await;
                        self.state.artists_search_term.clear();
                        self.reposition_cursor(&id, Selectable::Artist);
                    }
                }
                ActiveTab::Albums => {
                    self.state.album_tracks_search_term.clear();
                    self.state.selected_album_track.select(Some(0));

                    let id = self.selected_id(Selectable::Album);
                    if !id.is_empty() && !self.open_album_group(&id) {
                        self.album_tracks(&id).await;
                        self.state.albums_search_term.clear();
                        self.reposition_cursor(&id, Selectable::Album);
                    }
                }
                ActiveTab::Playlists => self.open_playlist(Some(200)).await,
                ActiveTab::Search => {}
            },
            ActiveSection::Tracks => match self.focused() {
                Some(Selectable::Track) => self.play_selected_discography_row().await,
                Some(which) => self.play_selected_flat_row(which).await,
                None => {}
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

    /// Everything under the cursor's item (or the whole open track list), from the db if it is
    /// there and the server otherwise.
    async fn execute_play_all(&mut self) {
        let Some(which) = self.focused() else {
            return;
        };
        let id = self.selected_id(which);
        let client = self.client.clone();

        let tracks: Vec<DiscographySong> = match which {
            Selectable::Artist => {
                let raw = match get_discography(&self.db.pool, &id, client.as_ref()).await {
                    Ok(t) if !t.is_empty() => t,
                    _ => {
                        let Some(client) = &client else { return };
                        let Ok(t) = client.discography(&id).await else { return };
                        t
                    }
                };
                // grouping is what puts a discography in play order
                let saved = std::mem::take(&mut self.tracks);
                self.group_tracks_into_albums(raw, None);
                let ordered = std::mem::replace(&mut self.tracks, saved);
                ordered.into_iter().filter(|t| !t.is_album_header()).collect()
            }
            Selectable::Album => {
                if let Some(facet) = crate::album_groups::AlbumFacet::from_row_id(&id) {
                    self.queue_album_group(&facet, crate::album_groups::GroupQueue::Play).await;
                    return;
                }
                match get_album_tracks(&self.db.pool, &id, client.as_ref()).await {
                    Ok(t) if !t.is_empty() => t,
                    _ => {
                        let Some(client) = &client else { return };
                        let Ok(t) = client.album_tracks(&id).await else { return };
                        t
                    }
                }
            }
            Selectable::Playlist => {
                match get_playlist_tracks(&self.db.pool, &id, client.as_ref()).await {
                    Ok(t) if !t.is_empty() => t,
                    _ => {
                        let Some(client) = &client else { return };
                        let Ok(playlist) = client.playlist(&id, None).await else { return };
                        playlist.items
                    }
                }
            }
            Selectable::Track => {
                self.tracks.iter().filter(|t| !t.is_album_header()).cloned().collect()
            }
            Selectable::AlbumTrack => self.album_tracks.clone(),
            Selectable::PlaylistTrack => self.playlist_tracks.clone(),
            Selectable::Popup => return,
        };
        let tracks: Vec<_> = tracks.into_iter().filter(|t| !t.disliked).collect();
        self.initiate_main_queue(&tracks, 0).await;
    }

    async fn execute_cancel_action(&mut self) {
        let (tab, section) = (self.state.active_tab, self.state.active_section);

        if tab == ActiveTab::Search {
            self.searching = false;
            self.search_term.clear();
            self.state.active_tab = ActiveTab::Library;
            return;
        }
        if tab == ActiveTab::Playlists && section == ActiveSection::Popup {
            self.state.active_section = self.state.last_section;
            return;
        }
        // steps out of an open genre / year
        if tab == ActiveTab::Albums
            && section == ActiveSection::List
            && self.state.albums_search_term.is_empty()
            && self.close_album_group()
        {
            return;
        }
        if let Some(which) = self.focused() {
            self.edit_search_term(which, String::clear);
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
        let which = match self.state.active_tab {
            ActiveTab::Library => {
                let row = self.state.selected_track.selected().unwrap_or(0);
                return Some((self.tracks.clone(), self.track_view().model_index(row)?));
            }
            ActiveTab::Albums => Selectable::AlbumTrack,
            ActiveTab::Playlists => Selectable::PlaylistTrack,
            ActiveTab::Search => return None,
        };
        let id = self.selected_id(which);
        let tracks = self.track_list(which)?;
        let pos = tracks.iter().position(|t| t.id == id)?;
        Some((tracks.clone(), pos))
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
        let Some(which) = self.focused() else {
            return;
        };
        let id = self.selected_id(which);
        let Some(track) = self.track_list(which).and_then(|l| l.iter().find(|t| t.id == id)) else {
            return;
        };
        let tracks: Vec<DiscographySong> = match track.header_album_id() {
            // a discography header stands for its album
            Some(album_id) => crate::discography::album_tracks(&self.tracks, album_id)
                .into_iter()
                .cloned()
                .collect(),
            None => vec![track.clone()],
        };
        self.append_to_main_queue(&tracks, 0).await;
    }

    async fn toggle_favorite_queue_item(&mut self, index: usize) {
        let Some(song) = self.state.queue.get(index) else { return };
        let (id, favorite) = (song.id.clone(), !song.is_favorite);
        self.set_track_favorite(&id, favorite).await;
    }

    async fn toggle_favorite(&mut self) {
        if self.state.active_section == ActiveSection::Queue {
            let selected = self.state.selected_queue_item.selected().unwrap_or(0);
            return self.toggle_favorite_queue_item(selected).await;
        }

        let Some(which) = self.focused() else {
            return;
        };
        let Some(client) = self.client.clone() else {
            return;
        };
        let id = self.selected_id(which);

        match which {
            Selectable::Artist => {
                let Some(artist) = self.original_artists.iter().find(|a| a.id == id) else {
                    return;
                };
                let favorite = !artist.user_data.is_favorite;
                if client.set_favorite(&id, favorite).await.is_err() {
                    return self.warn("Failed to update favorite");
                }
                for artist in self.original_artists.iter_mut().filter(|a| a.id == id) {
                    artist.user_data.is_favorite = favorite;
                }
                let _ = set_favorite_artist(&self.db.pool, &id, favorite).await;
                self.reorder_lists();
            }
            Selectable::Album => {
                let Some(album) = self.original_albums.iter().find(|a| a.id == id) else {
                    return;
                };
                self.set_album_favorite(&id, !album.user_data.is_favorite).await;
            }
            Selectable::Playlist => {
                let Some(playlist) = self.original_playlists.iter().find(|p| p.id == id) else {
                    return;
                };
                let favorite = !playlist.user_data.is_favorite;
                if client.set_favorite(&id, favorite).await.is_err() {
                    return self.warn("Failed to update favorite");
                }
                for playlist in self.original_playlists.iter_mut().filter(|p| p.id == id) {
                    playlist.user_data.is_favorite = favorite;
                }
                let _ = set_favorite_playlist(&self.db.pool, &id, favorite).await;
                self.reorder_lists();
            }
            Selectable::Track | Selectable::AlbumTrack | Selectable::PlaylistTrack => {
                let Some(track) =
                    self.track_list(which).and_then(|l| l.iter().find(|t| t.id == id))
                else {
                    return;
                };
                let favorite = !track.user_data.is_favorite;
                // a discography header stands for its album
                match track.header_album_id().map(String::from) {
                    Some(album_id) => self.set_album_favorite(&album_id, favorite).await,
                    None => self.set_track_favorite(&id, favorite).await,
                }
            }
            Selectable::Popup => {}
        }
    }

    /// Favourite a track on the server, in the db, and everywhere it is listed.
    async fn set_track_favorite(&mut self, id: &String, favorite: bool) {
        let Some(client) = &self.client else { return };
        if client.set_favorite(id, favorite).await.is_err() {
            self.warn("Failed to update favorite");
            return;
        }
        let _ = set_favorite_track(&self.db.pool, id, favorite).await;

        for song in self.state.queue.iter_mut().filter(|s| &s.id == id) {
            song.is_favorite = favorite;
        }
        for track in self
            .tracks
            .iter_mut()
            .chain(self.album_tracks.iter_mut())
            .chain(self.playlist_tracks.iter_mut())
            .filter(|t| &t.id == id)
        {
            track.user_data.is_favorite = favorite;
        }
    }

    /// Same for an album, including its header in the open discography.
    async fn set_album_favorite(&mut self, id: &String, favorite: bool) {
        let Some(client) = &self.client else { return };
        if client.set_favorite(id, favorite).await.is_err() {
            self.warn("Failed to update favorite");
            return;
        }
        let _ = set_favorite_album(&self.db.pool, id, favorite).await;

        for album in self.original_albums.iter_mut().filter(|a| &a.id == id) {
            album.user_data.is_favorite = favorite;
        }
        if let Some(header) =
            self.tracks.iter_mut().find(|t| t.header_album_id() == Some(id.as_str()))
        {
            header.user_data.is_favorite = favorite;
        }
        self.reorder_lists();
    }

    /// Opens the playlist under the cursor.
    /// limit: if set, the playlist is opened with that many tracks and fetched fully with a delay
    pub async fn open_playlist(&mut self, limit: Option<usize>) {
        self.state.playlist_tracks_search_term.clear();
        self.state.selected_playlist_track.select(Some(0));

        let id = self.selected_id(Selectable::Playlist);
        if id.is_empty() {
            return;
        }

        self.playlist(&id, limit).await;

        self.state.playlists_search_term.clear();
        self.reposition_cursor(&id, Selectable::Playlist);
    }
}

/// Row of `id` among the items `term` leaves; if it isn't one of them, its place in the full
/// list. An empty id means the first row.
fn row_of_id<T: Searchable>(items: &[T], term: &str, id: &str) -> Option<usize> {
    if items.is_empty() {
        return None;
    }
    if id.is_empty() {
        return Some(0);
    }
    search_ranked_indices(items, term, true)
        .iter()
        .position(|&i| items[i].id() == id)
        .or_else(|| items.iter().position(|item| item.id() == id))
}

/// The nearest row past `selected` whose name is filed under a different letter.
fn other_letter_row<T: Searchable>(
    items: &[T],
    term: &str,
    selected: usize,
    forward: bool,
    letter: impl Fn(&str) -> Option<char>,
) -> Option<usize> {
    let rows = search_ranked_indices(items, term, true);
    let letter_at = |row: usize| letter(items[rows[row]].name());
    let current = letter(items[*rows.get(selected)?].name());
    if forward {
        (selected + 1..rows.len()).find(|&row| letter_at(row) != current)
    } else {
        (0..selected).rev().find(|&row| letter_at(row) != current)
    }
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
