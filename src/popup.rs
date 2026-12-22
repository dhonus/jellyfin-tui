/*
This file can look very daunting, but it actually just defines a sort of structure to render popups.
- Each popup is defined as an enum, and each enum variant has a different set of actions that can be taken.
- The `PopupState` struct keeps track of the current state of the popup, such as which option is selected.
- We make a decision as to which action to take based on the current state :)
- The `create_popup` function is responsible for creating and rendering the popup on the screen.
*/
use crate::album_groups::{AlbumFacet, AlbumView, GroupQueue, GroupSort};
use crate::client::{Album, DiscographySong, LibraryView};
use crate::database::database::{
    Command, CreateCommand, DeleteCommand, RenameCommand, UpdateCommand,
};
use crate::database::extension::{playlists_holding, set_selected_libraries};
use crate::helpers::{
    iso8601_now, playlist_track_key, selected_playlist_media_ids, AlbumCollapseMode, LogErr,
    PlayerLayout, State, Symbols,
};
use crate::keyboard::{Action, Selectable};
use crate::select::SelectPane;
use crate::text::{find_all_subsequences, search_ranked_indices, search_ranked_refs, Searchable};
use crate::themes::theme::Theme;
use crate::ui::Mark;
use crate::{
    client::{Artist, Playlist, ScheduledTask},
    keyboard::{ActiveSection, ActiveTab},
    tui::{Filter, Sort},
};
use chrono::Datelike;
use crossterm::{clipboard::CopyToClipboard, execute};
use ratatui::style::Color;
use ratatui::text::{Line, Span};
use ratatui::{
    layout::{Constraint, Flex, Layout, Rect},
    prelude::Text,
    style::{self, Style, Stylize},
    widgets::{Clear, List, ListItem, ListState, ScrollbarState},
    Frame,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use url::form_urlencoded;

// the grid size to snap to at a given magnitude: 1min steps below 10, 5min steps
// below an hour, 15min steps below 2h, 30min steps beyond that
fn sleep_timer_grid(minutes: u64) -> u64 {
    match minutes {
        0..=9 => 1,
        10..=59 => 5,
        60..=119 => 15,
        _ => 30,
    }
}

fn step_sleep_timer_minutes(minutes: u64, up: bool) -> u64 {
    if up {
        let grid = sleep_timer_grid(minutes);
        minutes / grid * grid + grid
    } else if minutes <= 1 {
        1
    } else {
        let grid = sleep_timer_grid(minutes - 1);
        (minutes - 1) / grid * grid
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShuffleConfig {
    pub tracks_n: usize,
    pub only_played: bool,
    pub only_unplayed: bool,
    #[serde(default)]
    pub only_favorite: bool,
    #[serde(default)]
    pub only_downloaded: bool,
    #[serde(default)]
    pub year_from: Option<u32>,
    #[serde(default)]
    pub year_to: Option<u32>,
}

impl Default for ShuffleConfig {
    /// What global shuffle offers before a preferred configuration is saved.
    fn default() -> Self {
        ShuffleConfig {
            tracks_n: 100,
            only_played: true,
            only_unplayed: false,
            only_favorite: false,
            only_downloaded: false,
            year_from: None,
            year_to: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum PopupMenu {
    GenericMessage {
        title: String,
        message: String,
    },
    /**
     * Global commands
     */
    GlobalRoot {
        track_based_art: bool,
        player_layout: PlayerLayout,
        downloading: bool,
        sleep_timer_enabled: bool,
        incognito: bool,
    },
    GlobalPlayerLayout {
        layout: PlayerLayout,
        crop_cover: bool,
    },
    GlobalRunScheduledTask {
        tasks: Vec<ScheduledTask>,
    },
    GlobalShuffle(ShuffleConfig),
    TrackCollapseAlbums {
        mode: AlbumCollapseMode,
        cutoff: usize,
    },
    GlobalCoverArtSource {
        track_based: bool,
    },
    GlobalPickTheme {
        custom: Vec<crate::themes::theme::Theme>,
        current: String,
    },
    GlobalSelectLibraries {
        libraries: Vec<LibraryView>,
    },
    GlobalSleepTimer {
        minutes: u64,
        sleep_timer_enabled: bool,
    },
    /**
     * Playlist related popups
     */
    PlaylistRoot {
        playlist_name: String,
    },
    PlaylistSetName {
        playlist_name: String,
        new_name: String,
    },
    PlaylistConfirmRename {
        new_name: String,
    },
    PlaylistConfirmDelete {
        playlist_name: String,
    },
    PlaylistCreate {
        name: String,
        public: bool,
        track_ids: Vec<String>, // added once it exists
    },
    PlaylistsChangeSort {
        sort: Sort,
    },
    PlaylistsChangeFilter {
        filter: Filter,
    },
    /**
     * Track related popups
     */
    TrackRoot {
        track: DiscographySong,
        transcoding: bool,
        now_playing_name: Option<String>,
        album_covers: bool,
        album_cover_rows: u16,
        album_dividers: bool,
        album_header_background: bool,
    },
    QueueTrackRoot {
        track_name: String,
        track_id: String,
    },
    TrackAddToPlaylist {
        track_name: String,
        track_id: String,
        playlists: Vec<Playlist>,
        held: HashMap<String, bool>, // playlist id -> holds all of the tracks, else some
    },
    TrackAlbumOrder {
        sort: Sort,
    },
    /**
     * Playlist tracks related popups
     */
    PlaylistTracksRoot {
        track: DiscographySong,
        transcoding: bool,
    },
    // Playlist picker for adding every track marked in select mode (Library / Albums panes)
    TracksAddToPlaylist {
        track_ids: Vec<String>,
        playlists: Vec<Playlist>,
        held: HashMap<String, bool>,
    },
    // Confirmation for removing one or many tracks from a playlist; also used when
    // removing a selection marked with select mode (`v`)
    PlaylistTracksRemove {
        keys: Vec<String>,
        playlist_name: String,
        playlist_id: String,
    },
    /**
     * Artist related popups
     */
    ArtistRoot {
        artist: Artist,
        playing_artists: Option<Vec<Artist>>,
    },
    ArtistJumpToCurrent {
        // this one is for if there are multiple artists for a track
        artists: Vec<Artist>,
    },
    ArtistsChangeFilter {
        filter: Filter,
    },
    ArtistsChangeSort {
        sort: Sort,
    },
    /**
     * Albums related popups
     */
    AlbumsRoot {
        album: Album,
    },
    AlbumsChangeFilter {
        filter: Filter,
    },
    AlbumsChangeSort {
        sort: Sort,
    },
    AlbumGroupRoot {
        row_id: String,
        name: String,
    },
    AlbumGroupsChangeSort {
        view: AlbumView,
        sort: GroupSort,
    },
    /**
     * Album tracks related popups
     */
    AlbumTrackRoot {
        track_id: String,
        track_name: String,
        disliked: bool,
        transcoding: bool,
        now_playing_name: Option<String>,
    },
}

#[derive(Debug, Clone)]
pub enum PopupCommand {
    None,
    Yes,
    No,
    Ok,
    Play,
    Rename,
    Confirm,
    Type,
    Delete,
    Append,
    AppendTemporary,
    Cancel,
    CancelDownloads,
    AddToPlaylist { playlist_id: String },
    GoAlbum,
    JumpToCurrent,
    LocateSelected,
    Download,
    RemoveDownload,
    Refresh,
    Create,
    Toggle,
    ChangeFilter,
    ChangeOrder,
    PremiereDate,
    Ascending,
    Descending,
    DateCreated,
    DateCreatedInverse,
    DurationAsc,
    DurationDesc,
    TitleAsc,
    TitleDesc,
    AlbumArtist,
    Random,
    Normal,
    ShowFavoritesFirst,
    MostAlbums,
    RunScheduledTasks,
    ToggleLibrary { library_id: String },
    SelectLibraries,
    RunScheduledTask { task: Option<ScheduledTask> },
    CoverArtSourceSettings,
    SetCoverArtSource(bool),
    PlayerLayoutSettings,
    SetPlayerLayout(PlayerLayout),
    ToggleCropCover,
    OnlyPlayed,
    OnlyUnplayed,
    OnlyFavorite,
    OnlyDownloaded,
    OfflineRepair,
    ResetSectionWidths,
    FetchArt,
    GlobalSetTheme,
    SetTheme { theme: crate::themes::theme::Theme },
    Dislike,
    InstantMix,
    CopyUrl,
    CopyLastfmUrl,
    SleepTimer,
    SleepEndTrack,
    SleepOff,
    ToggleIncognito,
    AlbumCollapseSettings,
    SetCollapseMode(AlbumCollapseMode),
    ToggleAlbumCovers,
    ToggleAlbumDividers,
    ToggleAlbumHeaderBackground,
}

pub(crate) fn sort_of(action: &PopupCommand) -> Option<Sort> {
    Some(match action {
        PopupCommand::Ascending => Sort::Ascending,
        PopupCommand::Descending => Sort::Descending,
        PopupCommand::DateCreated => Sort::DateCreated,
        PopupCommand::DateCreatedInverse => Sort::DateCreatedInverse,
        PopupCommand::PremiereDate => Sort::PremiereDate,
        PopupCommand::DurationAsc => Sort::Duration,
        PopupCommand::DurationDesc => Sort::DurationDesc,
        PopupCommand::TitleAsc => Sort::Title,
        PopupCommand::TitleDesc => Sort::TitleDesc,
        PopupCommand::AlbumArtist => Sort::AlbumArtist,
        PopupCommand::Random => Sort::Random,
        _ => return None,
    })
}

/// What an action needs and where it applies.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Flags(u8);

/// Plain entry: available offline, acts on the single row under the cursor.
pub(crate) const NONE: Flags = Flags(0);
/// Needs a server, so it is hidden while offline.
pub(crate) const ONLINE: Flags = Flags(1 << 0);
/// Survives the filter while a selection is live. Only set once the handler resolves the
/// selection.
pub(crate) const MULTI: Flags = Flags(1 << 1);
pub(crate) const HEADING: Flags = Flags(1 << 2);
/// The active choice of a one-of-many menu.
pub(crate) const CURRENT: Flags = Flags(1 << 3);

/// Popups with more rows than this show a scrollbar.
const POPUP_SCROLLBAR_ROWS: usize = 10;

impl std::ops::BitOr for Flags {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        Flags(self.0 | rhs.0)
    }
}

impl Flags {
    fn has(self, flag: Flags) -> bool {
        self.0 & flag.0 != 0
    }
}

#[derive(Clone, Debug)]
pub struct PopupAction {
    pub(crate) label: String,
    pub action: PopupCommand,
    id: String,
    style: Style,
    flags: Flags,
    mark: &'static str,
    trail: String,
}

impl Searchable for PopupAction {
    fn id(&self) -> &str {
        self.id.as_str()
    }
    fn name(&self) -> &str {
        if self.has(HEADING) {
            ""
        } else {
            self.label.as_str()
        }
    }
}

pub(crate) fn selectable_row(rows: &[PopupAction], start: usize, forward: bool) -> Option<usize> {
    let selectable = |i: &usize| rows.get(*i).is_some_and(|row| !row.has(HEADING));
    if forward {
        (start..rows.len()).find(selectable)
    } else {
        (0..=start.min(rows.len().checked_sub(1)?)).rev().find(selectable)
    }
}

pub(crate) fn section_row(rows: &[PopupAction], selected: usize, forward: bool) -> Option<usize> {
    let starts: Vec<usize> =
        rows.iter().enumerate().filter(|(_, row)| row.has(HEADING)).map(|(i, _)| i + 1).collect();
    if forward {
        starts.iter().find(|&&start| start > selected).copied()
    } else {
        starts.iter().rfind(|&&start| start < selected).copied()
    }
}

impl PopupAction {
    pub(crate) fn new(label: impl Into<String>, action: PopupCommand, flags: Flags) -> Self {
        let label = label.into();
        // this better be unique :)
        let id = format!("{}-{:?}", label, action);
        Self { label, action, id, style: Style::default(), flags, mark: "", trail: String::new() }
    }

    /// Whether this entry carries `flag`.
    pub(crate) fn has(&self, flag: Flags) -> bool {
        self.flags.has(flag)
    }

    /// Only a handful of entries colour themselves, so this stays a builder.
    fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    /// Right-edge columns: `mark` in the accent colour, then `trail` dimmed and right-aligned.
    fn trail(mut self, mark: &'static str, trail: String) -> Self {
        self.mark = mark;
        self.trail = trail;
        self
    }
}

/// Entries indented under their headings.
fn grouped(groups: Vec<(&str, Vec<PopupAction>)>) -> Vec<PopupAction> {
    let mut rows = vec![];
    for (heading, actions) in groups {
        rows.push(PopupAction::new(heading, PopupCommand::None, HEADING));
        rows.extend(actions.into_iter().map(|mut action| {
            action.label = format!("  {}", action.label);
            action
        }));
    }
    rows
}

fn radio(symbols: &Symbols, on: bool) -> &str {
    if on {
        &symbols.radio_on
    } else {
        &symbols.radio_off
    }
}

/// An entry of a one-of-many menu, dotted when it's the active one.
fn choice(symbols: &Symbols, label: &str, action: PopupCommand, on: bool) -> PopupAction {
    let flags = if on { CURRENT } else { NONE };
    PopupAction::new(format!("{} {}", radio(symbols, on), label), action, flags)
}

/// An on/off setting, dotted while on.
fn toggle(
    symbols: &Symbols,
    label: &str,
    action: PopupCommand,
    on: bool,
    flags: Flags,
) -> PopupAction {
    PopupAction::new(format!("{} {}", radio(symbols, on), label), action, flags)
}

fn sorts(symbols: &Symbols, sort: Sort, entries: Vec<(&str, PopupCommand)>) -> Vec<PopupAction> {
    entries
        .into_iter()
        .map(|(label, action)| {
            let on = sort_of(&action) == Some(sort);
            choice(symbols, label, action, on)
        })
        .collect()
}

fn filters(symbols: &Symbols, filter: Filter) -> Vec<PopupAction> {
    vec![
        choice(symbols, "Normal", PopupCommand::Normal, filter == Filter::Normal),
        choice(
            symbols,
            "Show favorites first",
            PopupCommand::ShowFavoritesFirst,
            filter == Filter::FavoritesFirst,
        ),
    ]
}

/// Drops `online` actions while offline, and non-`multi` ones on a root menu with a live
/// selection, then any heading left with nothing under it.
pub(crate) fn filter_options(
    options: Vec<PopupAction>,
    menu: &PopupMenu,
    offline: bool,
    selecting: bool,
) -> Vec<PopupAction> {
    let filter_multi = selecting && is_track_root(menu);
    let mut rows = vec![];
    let mut heading = None;
    for option in options {
        if option.has(HEADING) {
            heading = (!filter_multi).then_some(option);
            continue;
        }
        if (offline && option.has(ONLINE)) || (filter_multi && !option.has(MULTI)) {
            continue;
        }
        rows.extend(heading.take());
        rows.push(option);
    }
    rows
}

/// Menus whose entries are actions on the current row. Only these get the MULTI filter.
pub(crate) fn is_track_root(menu: &PopupMenu) -> bool {
    matches!(
        menu,
        PopupMenu::TrackRoot { .. }
            | PopupMenu::AlbumTrackRoot { .. }
            | PopupMenu::PlaylistTracksRoot { .. }
    )
}

impl crate::tui::App {
    /// With a live selection, root menus name the selection instead of the row under the cursor.
    pub(crate) fn popup_title(&self, menu: &PopupMenu) -> String {
        let selecting = self.select.pane().is_some() && !self.select.is_empty();
        if selecting && is_track_root(menu) {
            let n = self.select.len();
            return format!("{} selected track{}", n, if n == 1 { "" } else { "s" });
        }
        menu.title()
    }

    /// The actions a menu offers right now, given the current connection and selection.
    pub(crate) fn visible_options(&self, menu: &PopupMenu) -> Vec<PopupAction> {
        let selecting = self.select.pane().is_some() && !self.select.is_empty();
        filter_options(menu.options(&self.symbols), menu, self.client.is_none(), selecting)
    }

    /// Opens a one-of-many menu on its active choice.
    fn open_choices(&mut self, menu: PopupMenu) {
        self.popup.current_menu = Some(menu);
        self.popup.selected.select_first();
        self.select_current();
    }

    fn select_current(&mut self) {
        let row = self
            .popup
            .current_menu
            .as_ref()
            .and_then(|menu| self.visible_options(menu).iter().position(|o| o.has(CURRENT)));
        if row.is_some() {
            self.popup.selected.select(row);
        }
    }
}

impl PopupMenu {
    fn title(&self) -> String {
        match self {
            PopupMenu::GenericMessage { title, .. } => title.to_string(),
            // ---------- Global commands ---------- //
            PopupMenu::GlobalRoot { .. } => "Global Commands".to_string(),
            PopupMenu::GlobalRunScheduledTask { .. } => "Run a Jellyfin task".to_string(),
            PopupMenu::GlobalSleepTimer { .. } => "Sleep Timer".to_string(),
            PopupMenu::GlobalShuffle(_) => "Global Shuffle".to_string(),
            PopupMenu::TrackCollapseAlbums { .. } => "Album collapsing".to_string(),
            PopupMenu::GlobalCoverArtSource { .. } => "Cover art source".to_string(),
            PopupMenu::GlobalPlayerLayout { .. } => "Player layout".to_string(),
            PopupMenu::GlobalPickTheme { .. } => "Pick variant".to_string(),
            PopupMenu::GlobalSelectLibraries { .. } => "Select Libraries".to_string(),
            // ---------- Playlists ---------- //
            PopupMenu::PlaylistRoot { playlist_name, .. } => playlist_name.to_string(),
            PopupMenu::PlaylistSetName { .. } => "Type to change name".to_string(),
            PopupMenu::PlaylistConfirmRename { .. } => "Confirm Rename".to_string(),
            PopupMenu::PlaylistConfirmDelete { .. } => "Confirm Delete".to_string(),
            PopupMenu::PlaylistCreate { .. } => "Create Playlist".to_string(),
            PopupMenu::PlaylistsChangeSort { .. } => "Change sort order".to_string(),
            PopupMenu::PlaylistsChangeFilter { .. } => "Change filter".to_string(),
            // ---------- Tracks ---------- //
            PopupMenu::TrackRoot { track, .. } => track.name.to_string(),
            PopupMenu::QueueTrackRoot { track_name, .. } => track_name.to_string(),
            PopupMenu::TrackAddToPlaylist { track_name, .. } => track_name.to_string(),
            PopupMenu::TrackAlbumOrder { .. } => "Album order".to_string(),
            // ---------- Playlist tracks ---------- //
            PopupMenu::PlaylistTracksRoot { track, .. } => track.name.to_string(),
            PopupMenu::TracksAddToPlaylist { track_ids, .. } => {
                format!("{} selected tracks", track_ids.len())
            }
            PopupMenu::PlaylistTracksRemove { keys, .. } => {
                format!("Remove {} selected track(s)?", keys.len())
            }
            // ---------- Artists ---------- //
            PopupMenu::ArtistRoot { artist, .. } => artist.name.to_string(),
            PopupMenu::ArtistJumpToCurrent { artists, .. } => {
                format!("Which of these {} to jump to?", artists.len())
            }
            PopupMenu::ArtistsChangeFilter { .. } => "Change filter".to_string(),
            PopupMenu::ArtistsChangeSort { .. } => "Change sort".to_string(),
            // ---------- Albums ---------- //
            PopupMenu::AlbumsRoot { album } => album.name.to_string(),
            PopupMenu::AlbumsChangeFilter { .. } => "Change filter".to_string(),
            PopupMenu::AlbumsChangeSort { .. } => "Change sort".to_string(),
            PopupMenu::AlbumGroupRoot { name, .. } => name.to_string(),
            PopupMenu::AlbumGroupsChangeSort { .. } => "Change sort".to_string(),
            // ---------- Album tracks ---------- //
            PopupMenu::AlbumTrackRoot { track_name, .. } => track_name.to_string(),
        }
    }

    // Return the list of options displayed by this menu
    pub fn options(&self, symbols: &Symbols) -> Vec<PopupAction> {
        match self {
            PopupMenu::GenericMessage { message, .. } => vec![
                PopupAction::new(message.to_string(), PopupCommand::Ok, NONE),
                PopupAction::new("Ok", PopupCommand::Ok, NONE),
            ],
            // ---------- Global commands ---------- //
            PopupMenu::GlobalRoot {
                track_based_art,
                player_layout,
                downloading,
                incognito,
                ..
            } => grouped(vec![
                (
                    "Playback",
                    vec![
                        PopupAction::new("Sleep timer", PopupCommand::SleepTimer, NONE),
                        toggle(
                            symbols,
                            "Incognito (don't report playback to Jellyfin)",
                            PopupCommand::ToggleIncognito,
                            *incognito,
                            ONLINE,
                        ),
                    ],
                ),
                (
                    "Appearance",
                    vec![
                        PopupAction::new("Theme", PopupCommand::GlobalSetTheme, NONE),
                        PopupAction::new(
                            format!("Player layout ({})", player_layout.label()),
                            PopupCommand::PlayerLayoutSettings,
                            NONE,
                        ),
                        PopupAction::new(
                            format!(
                                "Cover art source ({})",
                                if *track_based_art { "track" } else { "album" }
                            ),
                            PopupCommand::CoverArtSourceSettings,
                            NONE,
                        ),
                        PopupAction::new(
                            "Reset section widths",
                            PopupCommand::ResetSectionWidths,
                            NONE,
                        ),
                    ],
                ),
                (
                    "Library",
                    vec![
                        PopupAction::new(
                            "Select music libraries",
                            PopupCommand::SelectLibraries,
                            NONE,
                        ),
                        PopupAction::new(
                            "Synchronize with Jellyfin (runs every hour)",
                            PopupCommand::Refresh,
                            ONLINE,
                        ),
                        PopupAction::new(
                            "Run a Jellyfin task",
                            PopupCommand::RunScheduledTasks,
                            ONLINE,
                        ),
                    ],
                ),
                (
                    "Downloads",
                    vec![
                        PopupAction::new(
                            "Repair offline downloads (could take a minute)",
                            PopupCommand::OfflineRepair,
                            NONE,
                        ),
                        PopupAction::new(
                            "Stop downloading and abort queued",
                            PopupCommand::CancelDownloads,
                            ONLINE,
                        )
                        .style(Style::default().fg(if *downloading {
                            style::Color::Red
                        } else {
                            style::Color::DarkGray
                        })),
                    ],
                ),
            ]),
            PopupMenu::GlobalRunScheduledTask { tasks } => {
                let mut actions = vec![];
                let mut categories =
                    tasks.iter().map(|t| t.category.clone()).collect::<Vec<String>>();
                categories.sort();
                categories.dedup();
                for category in categories {
                    for task in tasks.iter().filter(|t| t.category == category) {
                        actions.push(PopupAction::new(
                            format!("{}: {} ({})", category, task.name, task.description),
                            PopupCommand::RunScheduledTask { task: Some(task.clone()) },
                            ONLINE,
                        ));
                    }
                }
                actions
            }
            PopupMenu::GlobalSelectLibraries { libraries } => {
                let mut actions = vec![];

                for library in libraries {
                    actions.push(PopupAction::new(
                        format!(
                            "{} {}",
                            if library.selected { &symbols.checked } else { &symbols.unchecked },
                            library.name
                        ),
                        PopupCommand::ToggleLibrary { library_id: library.id.clone() },
                        NONE,
                    ));
                }
                actions.push(PopupAction::new("Confirm", PopupCommand::Confirm, NONE));
                actions
            }
            PopupMenu::GlobalShuffle(s) => {
                let check =
                    |b| if b { symbols.checked.as_str() } else { symbols.unchecked.as_str() };
                let year = |y: Option<u32>| y.map_or("Any".to_string(), |v| v.to_string());
                vec![
                    PopupAction::new(
                        format!("Shuffle {} tracks, +/- to change", s.tracks_n),
                        PopupCommand::None,
                        NONE,
                    ),
                    PopupAction::new(
                        format!("{} Only played tracks", check(s.only_played)),
                        PopupCommand::OnlyPlayed,
                        NONE,
                    ),
                    PopupAction::new(
                        format!("{} Only unplayed tracks", check(s.only_unplayed)),
                        PopupCommand::OnlyUnplayed,
                        NONE,
                    ),
                    PopupAction::new(
                        format!("{} Only favorite tracks", check(s.only_favorite)),
                        PopupCommand::OnlyFavorite,
                        NONE,
                    ),
                    PopupAction::new(
                        format!("{} Only downloaded tracks", check(s.only_downloaded)),
                        PopupCommand::OnlyDownloaded,
                        ONLINE,
                    ),
                    PopupAction::new(
                        format!("  From year: {} (+/- to change)", year(s.year_from)),
                        PopupCommand::None,
                        NONE,
                    ),
                    PopupAction::new(
                        format!("  To year:   {} (+/- to change)", year(s.year_to)),
                        PopupCommand::None,
                        NONE,
                    ),
                    PopupAction::new("Play", PopupCommand::Play, NONE),
                ]
            }
            PopupMenu::GlobalPickTheme { custom, current } => {
                let (dark, light): (Vec<Theme>, Vec<Theme>) =
                    Theme::builtin_themes().into_iter().partition(|t| t.dark);
                let mut sections = vec![("Dark", dark), ("Light", light)];
                if !custom.is_empty() {
                    sections.push(("Custom", custom.clone()));
                }

                grouped(
                    sections
                        .into_iter()
                        .map(|(heading, themes)| {
                            let rows = themes.into_iter().map(|t| {
                                let on = t.name == *current;
                                choice(
                                    symbols,
                                    &t.name.clone(),
                                    PopupCommand::SetTheme { theme: t },
                                    on,
                                )
                            });
                            (heading, rows.collect())
                        })
                        .collect(),
                )
            }
            PopupMenu::GlobalSleepTimer { minutes, sleep_timer_enabled } => {
                vec![
                    PopupAction::new(
                        format!("Start ({} min), +/- to change.", minutes),
                        PopupCommand::Confirm,
                        NONE,
                    ),
                    PopupAction::new(
                        "Start (after current track)",
                        PopupCommand::SleepEndTrack,
                        NONE,
                    ),
                    PopupAction::new(
                        "Turn off",
                        if *sleep_timer_enabled {
                            PopupCommand::SleepOff
                        } else {
                            PopupCommand::None
                        },
                        NONE,
                    )
                    .style(if *sleep_timer_enabled {
                        Style::default()
                    } else {
                        Style::default().fg(style::Color::DarkGray)
                    }),
                ]
            }
            PopupMenu::TrackCollapseAlbums { mode, cutoff } => {
                let radio = |label, m: AlbumCollapseMode| {
                    choice(symbols, label, PopupCommand::SetCollapseMode(m), *mode == m)
                };
                let mut actions = vec![
                    radio("Expanded (never collapse)", AlbumCollapseMode::Expanded),
                    radio("Collapsed (always collapse)", AlbumCollapseMode::Collapsed),
                    radio("Auto", AlbumCollapseMode::Auto),
                ];
                if *mode == AlbumCollapseMode::Auto {
                    actions.push(
                        PopupAction::new(
                            format!("  Collapse above {} albums, +/- to change.", cutoff),
                            PopupCommand::None,
                            NONE,
                        )
                        .style(Style::default().fg(style::Color::DarkGray)),
                    );
                }
                actions.push(PopupAction::new("Confirm", PopupCommand::Confirm, NONE));
                actions
            }
            PopupMenu::GlobalCoverArtSource { track_based } => {
                let radio = |label, on: bool| {
                    choice(symbols, label, PopupCommand::SetCoverArtSource(on), *track_based == on)
                };
                vec![radio("Album artwork", false), radio("Track artwork", true)]
            }
            PopupMenu::GlobalPlayerLayout { layout, crop_cover } => {
                let layout_choice = |label, option: PlayerLayout| {
                    choice(symbols, label, PopupCommand::SetPlayerLayout(option), *layout == option)
                };
                let mut actions = vec![layout_choice("Large cover art", PlayerLayout::LargeCover)];
                if layout.large_cover() {
                    actions.push(PopupAction::new(
                        format!("   {} Crop cover to fit the pane", radio(symbols, *crop_cover)),
                        PopupCommand::ToggleCropCover,
                        NONE,
                    ));
                }
                actions.extend([
                    layout_choice("Medium", PlayerLayout::Medium),
                    layout_choice("Compact", PlayerLayout::Compact),
                ]);
                actions
            }
            // ---------- Playlists ----------
            PopupMenu::PlaylistRoot { .. } => grouped(vec![
                (
                    "Play",
                    vec![
                        PopupAction::new("Play", PopupCommand::Play, NONE),
                        PopupAction::new("Append to main queue", PopupCommand::Append, NONE),
                        PopupAction::new(
                            "Append to temporary queue",
                            PopupCommand::AppendTemporary,
                            NONE,
                        ),
                    ],
                ),
                (
                    "This playlist",
                    vec![
                        PopupAction::new("Rename", PopupCommand::Rename, ONLINE),
                        PopupAction::new("Download all tracks", PopupCommand::Download, ONLINE),
                        PopupAction::new(
                            "Remove downloaded tracks",
                            PopupCommand::RemoveDownload,
                            ONLINE,
                        ),
                        PopupAction::new("Delete", PopupCommand::Delete, ONLINE)
                            .style(Style::default().fg(style::Color::Red)),
                    ],
                ),
                (
                    "All playlists",
                    vec![
                        PopupAction::new("Create new playlist", PopupCommand::Create, ONLINE),
                        PopupAction::new("Change filter", PopupCommand::ChangeFilter, NONE),
                        PopupAction::new("Change sort order", PopupCommand::ChangeOrder, NONE),
                    ],
                ),
            ]),
            PopupMenu::PlaylistSetName { new_name, .. } => {
                vec![
                    PopupAction::new(
                        // if new_name is empty, then the user has not typed anything yet. Otherwise show the new name
                        if new_name.is_empty() {
                            "Type in the new name".to_string()
                        } else {
                            format!("Name: {}", new_name)
                        },
                        PopupCommand::Type,
                        ONLINE,
                    ),
                    PopupAction::new("Confirm", PopupCommand::Confirm, ONLINE),
                    PopupAction::new("Cancel", PopupCommand::Cancel, ONLINE),
                ]
            }
            PopupMenu::PlaylistConfirmRename { new_name, .. } => vec![
                PopupAction::new(format!("Rename to: {}", new_name), PopupCommand::Rename, ONLINE),
                PopupAction::new("Yes", PopupCommand::Yes, ONLINE),
                PopupAction::new("No", PopupCommand::No, ONLINE),
            ],
            PopupMenu::PlaylistConfirmDelete { playlist_name } => vec![
                PopupAction::new(
                    format!("Delete playlist: {}", playlist_name),
                    PopupCommand::Delete,
                    ONLINE,
                ),
                PopupAction::new("Yes", PopupCommand::Yes, ONLINE),
                PopupAction::new("No", PopupCommand::No, ONLINE),
            ],
            PopupMenu::PlaylistCreate { name, public, .. } => vec![
                PopupAction::new(
                    if name.is_empty() {
                        "Type in the new playlist name".into()
                    } else {
                        format!("Name: {}", name)
                    },
                    PopupCommand::Type,
                    ONLINE,
                ),
                toggle(symbols, "Public", PopupCommand::Toggle, *public, ONLINE),
                PopupAction::new("Create", PopupCommand::Create, ONLINE),
                PopupAction::new("Cancel", PopupCommand::Cancel, ONLINE),
            ],
            PopupMenu::PlaylistsChangeSort { sort } => sorts(
                symbols,
                *sort,
                vec![
                    ("Ascending", PopupCommand::Ascending),
                    ("Descending", PopupCommand::Descending),
                    ("Date created", PopupCommand::DateCreated),
                    ("Random", PopupCommand::Random),
                ],
            ),
            PopupMenu::PlaylistsChangeFilter { filter } => filters(symbols, *filter),
            // ---------- Tracks ---------- //
            PopupMenu::TrackRoot {
                track,
                transcoding,
                now_playing_name,
                album_covers,
                album_cover_rows,
                album_dividers,
                album_header_background,
            } => {
                // on a header these act on the whole album
                let mut row = vec![
                    PopupAction::new("Append to main queue", PopupCommand::Append, NONE),
                    PopupAction::new(
                        "Append to temporary queue",
                        PopupCommand::AppendTemporary,
                        NONE,
                    ),
                    PopupAction::new(
                        "Add to playlist",
                        PopupCommand::AddToPlaylist { playlist_id: String::new() },
                        ONLINE | MULTI,
                    ),
                    PopupAction::new("Instant Mix", PopupCommand::InstantMix, ONLINE),
                ];
                let album = vec![
                    PopupAction::new("Copy Last.fm URL", PopupCommand::CopyLastfmUrl, ONLINE),
                    PopupAction::new("Re-fetch artwork", PopupCommand::FetchArt, ONLINE),
                ];
                let mut groups = vec![(
                    "Now playing",
                    vec![PopupAction::new(
                        match now_playing_name {
                            Some(name) => format!("Locate {}", name),
                            None => "Locate".to_string(),
                        },
                        PopupCommand::JumpToCurrent,
                        NONE,
                    )],
                )];
                if track.is_album_header() {
                    row.extend(album);
                    groups.push(("Album", row));
                } else {
                    row.extend([
                        PopupAction::new(
                            if track.disliked { "Remove dislike" } else { "Dislike" },
                            PopupCommand::Dislike,
                            NONE,
                        ),
                        PopupAction::new(
                            if *transcoding { "Copy URL (transcoded)" } else { "Copy URL" },
                            PopupCommand::CopyUrl,
                            ONLINE,
                        ),
                    ]);
                    groups.extend([("Track", row), ("Album", album)]);
                }
                groups.push((
                    "Settings",
                    vec![
                        PopupAction::new("Album order", PopupCommand::ChangeOrder, NONE),
                        PopupAction::new(
                            "Album collapsing",
                            PopupCommand::AlbumCollapseSettings,
                            NONE,
                        ),
                        toggle(
                            symbols,
                            &if *album_covers {
                                format!("Album covers, {album_cover_rows} rows (+/-)")
                            } else {
                                "Album covers".to_string()
                            },
                            PopupCommand::ToggleAlbumCovers,
                            *album_covers,
                            NONE,
                        ),
                        toggle(
                            symbols,
                            "Album dividers",
                            PopupCommand::ToggleAlbumDividers,
                            *album_dividers,
                            NONE,
                        ),
                        toggle(
                            symbols,
                            "Album header background",
                            PopupCommand::ToggleAlbumHeaderBackground,
                            *album_header_background,
                            NONE,
                        ),
                    ],
                ));
                grouped(groups)
            }
            PopupMenu::QueueTrackRoot { .. } => vec![
                PopupAction::new("Locate this track", PopupCommand::LocateSelected, NONE),
                PopupAction::new("Locate now-playing track", PopupCommand::JumpToCurrent, NONE),
                PopupAction::new(
                    "Add to playlist",
                    PopupCommand::AddToPlaylist { playlist_id: String::new() },
                    ONLINE,
                ),
            ],

            PopupMenu::TrackAlbumOrder { sort } => sorts(
                symbols,
                *sort,
                vec![
                    ("Release date - Ascending", PopupCommand::Ascending),
                    ("Release date - Descending", PopupCommand::Descending),
                    ("Date added - Newest first", PopupCommand::DateCreated),
                    ("Date added - Oldest first", PopupCommand::DateCreatedInverse),
                    ("Duration - Ascending", PopupCommand::DurationAsc),
                    ("Duration - Descending", PopupCommand::DurationDesc),
                    ("Title - Ascending", PopupCommand::TitleAsc),
                    ("Title - Descending", PopupCommand::TitleDesc),
                    ("Random", PopupCommand::Random),
                ],
            ),
            // ---------- Playlist tracks ---------- //
            PopupMenu::PlaylistTracksRoot { track, transcoding } => vec![
                PopupAction::new("Jump to album", PopupCommand::GoAlbum, NONE),
                PopupAction::new(
                    "Add to playlist",
                    PopupCommand::AddToPlaylist { playlist_id: String::new() },
                    ONLINE | MULTI,
                ),
                PopupAction::new(
                    if track.disliked {
                        "Remove dislike".to_string()
                    } else {
                        "Dislike track".to_string()
                    },
                    PopupCommand::Dislike,
                    NONE,
                ),
                PopupAction::new(
                    if *transcoding {
                        "Copy URL to clipboard (transcoded)".to_string()
                    } else {
                        "Copy URL to clipboard".to_string()
                    },
                    PopupCommand::CopyUrl,
                    ONLINE,
                ),
                PopupAction::new(
                    "Copy Last.fm album URL to clipboard",
                    PopupCommand::CopyLastfmUrl,
                    ONLINE,
                ),
                PopupAction::new("Remove from this playlist", PopupCommand::Delete, ONLINE | MULTI)
                    .style(Style::default().fg(style::Color::Red)),
            ],
            PopupMenu::TrackAddToPlaylist { playlists, held, .. }
            | PopupMenu::TracksAddToPlaylist { playlists, held, .. } => {
                let mut actions =
                    vec![PopupAction::new("New playlist", PopupCommand::Create, ONLINE)];
                for playlist in playlists {
                    let favorite = if playlist.user_data.is_favorite {
                        format!("{} ", symbols.favorite)
                    } else {
                        String::new()
                    };
                    let mark = match held.get(&playlist.id) {
                        Some(true) => Mark::Selected,
                        Some(false) => Mark::Partial,
                        None => Mark::None,
                    };
                    let count = match playlist.child_count {
                        0 => String::new(),
                        n => n.to_string(),
                    };
                    actions.push(
                        PopupAction::new(
                            format!("{}{}", favorite, playlist.name),
                            PopupCommand::AddToPlaylist { playlist_id: playlist.id.clone() },
                            ONLINE,
                        )
                        .trail(mark.symbol(), count),
                    );
                }
                actions
            }
            PopupMenu::PlaylistTracksRemove { keys, .. } => vec![
                PopupAction::new(
                    format!("Remove {} selected track(s) from playlist?", keys.len()),
                    PopupCommand::None,
                    ONLINE,
                )
                .style(Style::default().fg(style::Color::Red)),
                PopupAction::new("Yes", PopupCommand::Yes, ONLINE)
                    .style(Style::default().fg(style::Color::Red)),
                PopupAction::new("No", PopupCommand::No, ONLINE),
            ],
            // ---------- Artists ---------- //
            PopupMenu::ArtistRoot { playing_artists, .. } => {
                let mut actions = vec![];
                if let Some(artists) = playing_artists {
                    actions.push(PopupAction::new(
                        format!(
                            "Jump to current artist: {}",
                            artists
                                .iter()
                                .map(|a| a.name.clone())
                                .collect::<Vec<String>>()
                                .join(", ")
                        ),
                        PopupCommand::JumpToCurrent,
                        NONE,
                    ));
                }
                actions.push(PopupAction::new("Change filter", PopupCommand::ChangeFilter, NONE));
                actions.push(PopupAction::new(
                    "Change sort order",
                    PopupCommand::ChangeOrder,
                    NONE,
                ));
                actions
            }
            PopupMenu::ArtistJumpToCurrent { artists, .. } => {
                let mut actions = vec![];
                for artist in artists {
                    actions.push(PopupAction::new(
                        artist.name.to_string(),
                        PopupCommand::JumpToCurrent,
                        NONE,
                    ));
                }
                actions
            }
            PopupMenu::ArtistsChangeFilter { filter } => filters(symbols, *filter),
            PopupMenu::ArtistsChangeSort { sort } => sorts(
                symbols,
                *sort,
                vec![
                    ("Ascending", PopupCommand::Ascending),
                    ("Descending", PopupCommand::Descending),
                    ("Date created - Newest first", PopupCommand::DateCreated),
                    ("Date created - Oldest first", PopupCommand::DateCreatedInverse),
                    ("Random", PopupCommand::Random),
                ],
            ),
            // ---------- Albums ---------- //
            PopupMenu::AlbumsRoot { .. } => vec![
                PopupAction::new("Jump to current album", PopupCommand::JumpToCurrent, NONE),
                PopupAction::new("Download album", PopupCommand::Download, ONLINE),
                PopupAction::new("Append to main queue", PopupCommand::Append, NONE),
                PopupAction::new("Append to temporary queue", PopupCommand::AppendTemporary, NONE),
                PopupAction::new("Change filter", PopupCommand::ChangeFilter, NONE),
                PopupAction::new("Change sort order", PopupCommand::ChangeOrder, NONE),
            ],
            PopupMenu::AlbumsChangeFilter { filter } => filters(symbols, *filter),
            PopupMenu::AlbumsChangeSort { sort } => sorts(
                symbols,
                *sort,
                vec![
                    ("Ascending", PopupCommand::Ascending),
                    ("Descending", PopupCommand::Descending),
                    ("Album artist", PopupCommand::AlbumArtist),
                    ("Premiere Date", PopupCommand::PremiereDate),
                    ("Duration", PopupCommand::DurationAsc),
                    ("Date created - Newest first", PopupCommand::DateCreated),
                    ("Date created - Oldest first", PopupCommand::DateCreatedInverse),
                    ("Random", PopupCommand::Random),
                ],
            ),
            PopupMenu::AlbumGroupRoot { .. } => vec![
                PopupAction::new("Play all", PopupCommand::Play, NONE),
                PopupAction::new("Append to main queue", PopupCommand::Append, NONE),
                PopupAction::new("Append to temporary queue", PopupCommand::AppendTemporary, NONE),
                PopupAction::new("Change sort order", PopupCommand::ChangeOrder, NONE),
            ],
            PopupMenu::AlbumGroupsChangeSort { view, sort } => {
                let (ascending, descending) = match view {
                    AlbumView::Years => ("Oldest first", "Newest first"),
                    _ => ("A to Z", "Z to A"),
                };
                vec![
                    choice(
                        symbols,
                        ascending,
                        PopupCommand::Ascending,
                        *sort == GroupSort::Ascending,
                    ),
                    choice(
                        symbols,
                        descending,
                        PopupCommand::Descending,
                        *sort == GroupSort::Descending,
                    ),
                    choice(
                        symbols,
                        "Most albums first",
                        PopupCommand::MostAlbums,
                        *sort == GroupSort::MostAlbums,
                    ),
                ]
            }
            // ---------- Album tracks ---------- //
            PopupMenu::AlbumTrackRoot { disliked, transcoding, now_playing_name, .. } => vec![
                PopupAction::new(
                    match now_playing_name {
                        Some(name) => format!("Locate now-playing ({})", name),
                        None => "Locate now-playing track".to_string(),
                    },
                    PopupCommand::JumpToCurrent,
                    NONE,
                ),
                PopupAction::new(
                    "Add to playlist",
                    PopupCommand::AddToPlaylist { playlist_id: String::new() },
                    ONLINE | MULTI,
                ),
                PopupAction::new(
                    if *disliked {
                        "Remove dislike".to_string()
                    } else {
                        "Dislike track".to_string()
                    },
                    PopupCommand::Dislike,
                    NONE,
                ),
                PopupAction::new(
                    if *transcoding {
                        "Copy URL to clipboard (transcoded)".to_string()
                    } else {
                        "Copy URL to clipboard".to_string()
                    },
                    PopupCommand::CopyUrl,
                    ONLINE,
                ),
                PopupAction::new(
                    "Copy Last.fm album URL to clipboard",
                    PopupCommand::CopyLastfmUrl,
                    ONLINE,
                ),
            ],
        }
    }
}

#[derive(Default)]
pub struct PopupState {
    pub selected: ratatui::widgets::ListState,
    pub current_menu: Option<PopupMenu>,
    pub editing: bool,
    editing_new: String,
    pub global: bool, // if true the popup will be for global commands. Set before calling create_popup
    displayed_options: Vec<PopupAction>,
}

pub(crate) fn open_queue_track_popup(state: &mut State, popup: &mut PopupState) -> bool {
    let Some(selected) = state.selected_queue_item.selected() else {
        return false;
    };
    let Some(track) = state.queue.get(selected) else {
        return false;
    };

    popup.current_menu = Some(PopupMenu::QueueTrackRoot {
        track_name: track.name.clone(),
        track_id: track.id.clone(),
    });
    popup.selected.select_first();
    state.last_section = state.active_section;
    state.active_section = ActiveSection::Popup;
    true
}

impl crate::tui::App {
    /// This function is called when a key is pressed while the popup is open
    ///
    pub async fn process_popup_action(&mut self, action: &Action) {
        if self.popup.editing {
            self.handle_editing_action(action).await;
            match &mut self.popup.current_menu {
                Some(PopupMenu::PlaylistSetName { new_name, .. }) => {
                    *new_name = self.popup.editing_new.clone();
                }
                Some(PopupMenu::PlaylistCreate { name, .. }) => {
                    *name = self.popup.editing_new.clone();
                }
                _ => {}
            }
            return;
        }
        if self.locally_searching {
            self.handle_popup_search_action(action).await;
            return;
        }
        self.handle_popup_special_action(action).await;
        self.handle_popup_navigation_action(action).await;
    }

    /// The "editing text" implementation here is a bit hacky, it just lets you remove or add characters.
    ///
    async fn handle_editing_action(&mut self, action: &Action) {
        match action {
            Action::Cancel => {
                self.popup.editing = false;
                self.close_popup();
            }
            Action::Enter => {
                self.popup.editing = false;
            }
            Action::DeleteBack => {
                self.popup.editing_new.pop();
            }
            Action::Type(c) => {
                self.popup.editing_new.push(*c);
            }
            _ => {}
        }
    }

    /// This function handles some special keys for the popup menu
    ///
    async fn handle_popup_special_action(&mut self, action: &Action) {
        match action {
            Action::SearchLocally => {
                self.locally_searching = true;
            }

            // same as above just combined
            Action::Volume(delta) => {
                if let Some(PopupMenu::GlobalShuffle(s)) = &self.popup.current_menu {
                    let s = s.clone();
                    let cur_yr = chrono::Utc::now().year() as u32;
                    let mut row = self.popup.selected.selected().unwrap_or(0);

                    // The "Only downloaded tracks" option is hidden when offline, so it needs to be skipped
                    if self.client.is_none() && row >= 4 {
                        row += 1;
                    }

                    let bump = |val: Option<u32>, floor: u32, cap: u32| match val {
                        None => {
                            if *delta > 0 {
                                Some(floor)
                            } else {
                                None
                            }
                        }
                        Some(y) => {
                            if *delta > 0 {
                                Some((y + 1).min(cap))
                            } else if y > floor {
                                Some(y - 1)
                            } else {
                                None
                            }
                        }
                    };

                    let updated = ShuffleConfig {
                        tracks_n: if row < 5 && *delta < 0 {
                            s.tracks_n.saturating_sub(10).max(10)
                        } else if row < 5 {
                            s.tracks_n + 10
                        } else {
                            s.tracks_n
                        },
                        year_from: if row == 5 {
                            bump(s.year_from, 1900, s.year_to.unwrap_or(cur_yr))
                        } else {
                            s.year_from
                        },
                        year_to: if row == 6 {
                            bump(s.year_to, s.year_from.unwrap_or(1900), cur_yr)
                        } else {
                            s.year_to
                        },
                        ..s
                    };
                    self.popup.current_menu = Some(PopupMenu::GlobalShuffle(updated));
                }
                if let Some(PopupMenu::GlobalSleepTimer { minutes, sleep_timer_enabled }) =
                    &self.popup.current_menu
                {
                    let new_minutes = step_sleep_timer_minutes(*minutes, *delta > 0);
                    self.popup.current_menu = Some(PopupMenu::GlobalSleepTimer {
                        minutes: new_minutes,
                        sleep_timer_enabled: *sleep_timer_enabled,
                    });
                }
                let on_covers_row = self
                    .popup
                    .selected
                    .selected()
                    .and_then(|row| self.popup.displayed_options.get(row))
                    .is_some_and(|o| matches!(o.action, PopupCommand::ToggleAlbumCovers));
                if let Some(PopupMenu::TrackRoot { album_covers: true, album_cover_rows, .. }) =
                    self.popup.current_menu.as_mut().filter(|_| on_covers_row)
                {
                    let rows = album_cover_rows.saturating_add_signed(delta.signum() as i16);
                    let rows = rows.clamp(
                        *crate::helpers::Preferences::ALBUM_COVER_ROWS.start(),
                        *crate::helpers::Preferences::ALBUM_COVER_ROWS.end(),
                    );
                    if rows != *album_cover_rows {
                        *album_cover_rows = rows;
                        self.preferences.album_cover_rows = rows;
                        let _ = self.preferences.save().log_err("save preferences");
                        self.album_covers.clear();
                        self.dirty_clear = true;
                    }
                }
                if let Some(PopupMenu::TrackCollapseAlbums { mode, cutoff }) =
                    &self.popup.current_menu
                {
                    // the cutoff only means anything in Auto mode
                    if *mode == AlbumCollapseMode::Auto {
                        let cutoff = if *delta > 0 {
                            cutoff.saturating_add(1)
                        } else {
                            cutoff.saturating_sub(1).max(1)
                        };
                        self.popup.current_menu =
                            Some(PopupMenu::TrackCollapseAlbums { mode: *mode, cutoff });
                    }
                }
            }
            _ => {}
        }
    }

    async fn apply_popup_selection(&mut self) {
        // the row's action, to find it again once the search is gone
        let applied = (!self.popup_search_term.is_empty())
            .then(|| self.popup.selected.selected())
            .flatten()
            .and_then(|row| self.popup.displayed_options.get(row))
            .map(|o| format!("{:?}", o.action));
        self.apply_action().await;
        self.popup_search_term.clear();
        self.locally_searching = false;
        if let Some(applied) = applied {
            // the row just used if the menu stayed, else the new menu's active choice
            let row = self.popup.current_menu.as_ref().and_then(|menu| {
                self.visible_options(menu).iter().position(|o| format!("{:?}", o.action) == applied)
            });
            match row {
                Some(row) => self.popup.selected.select(Some(row)),
                None => self.select_current(),
            }
        }
    }

    fn select_popup_row(&mut self, start: usize, forward: bool) {
        if let Some(row) = selectable_row(&self.popup.displayed_options, start, forward) {
            self.popup.selected.select(Some(row));
        }
    }

    /// This function handles the navigational keys for the popup menu
    ///
    async fn handle_popup_navigation_action(&mut self, action: &Action) {
        match action {
            Action::Down => {
                let start = self.popup.selected.selected().map_or(0, |row| row + 1);
                self.select_popup_row(start, true);
            }
            Action::Up => {
                let start = self.popup.selected.selected().unwrap_or(0).saturating_sub(1);
                self.select_popup_row(start, false);
            }
            Action::JumpForward | Action::JumpBackward => {
                let selected = self.popup.selected.selected().unwrap_or(0);
                let forward = matches!(action, Action::JumpForward);
                if let Some(row) = section_row(&self.popup.displayed_options, selected, forward) {
                    self.popup.selected.select(Some(row));
                }
            }
            Action::JumpFirst => {
                self.select_popup_row(0, true);
            }
            Action::Jump(lines) => {
                let options = &self.popup.displayed_options;
                let selected = self.popup.selected.selected().unwrap_or(0);
                let row = selected.saturating_add_signed(*lines as isize).min(options.len());

                let forward = *lines > 0;
                if let Some(row) = selectable_row(options, row, forward)
                    .or_else(|| selectable_row(options, row, !forward))
                {
                    self.popup.selected.select(Some(row));
                }
            }
            Action::JumpLast => {
                self.select_popup_row(usize::MAX, false);
            }
            Action::Cancel => {
                if !self.popup_search_term.is_empty() {
                    let selected_id = self.get_id_of_selected(
                        &self
                            .popup
                            .current_menu
                            .as_ref()
                            .map_or(vec![], |m| m.options(&self.symbols)),
                        Selectable::Popup,
                    );
                    self.popup_search_term.clear();
                    self.reposition_cursor(&selected_id, Selectable::Popup);
                } else {
                    self.close_popup();
                }
            }
            Action::Enter => {
                self.apply_popup_selection().await;
            }
            _ => {}
        }
    }

    async fn handle_popup_search_action(&mut self, action: &Action) {
        match action {
            Action::Type(c) => {
                self.popup_search_term.push(*c);
                self.popup.selected.select_first();
            }
            Action::DeleteBack => {
                let selected_id = self.get_id_of_selected(
                    &self.popup.current_menu.as_ref().map_or(vec![], |m| m.options(&self.symbols)),
                    Selectable::Popup,
                );
                self.popup_search_term.pop();
                self.reposition_cursor(&selected_id, Selectable::Popup);
            }
            Action::Delete => {
                let selected_id = self.get_id_of_selected(
                    &self.popup.current_menu.as_ref().map_or(vec![], |m| m.options(&self.symbols)),
                    Selectable::Popup,
                );
                self.popup_search_term.clear();
                self.reposition_cursor(&selected_id, Selectable::Popup);
            }
            Action::Cancel => {
                let selected_id = self.get_id_of_selected(
                    &self.popup.current_menu.as_ref().map_or(vec![], |m| m.options(&self.symbols)),
                    Selectable::Popup,
                );
                self.popup_search_term.clear();
                self.reposition_cursor(&selected_id, Selectable::Popup);
                self.locally_searching = false;
            }
            Action::Enter => {
                self.locally_searching = false;
            }
            _ => {}
        }
    }

    // Apply the Enter key action
    async fn apply_action(&mut self) {
        let menu = match self.popup.current_menu.as_ref() {
            Some(menu) => menu.clone(),
            None => return,
        };

        let selected = match self.popup.selected.selected() {
            Some(i) => i,
            None => return,
        };

        let options = self.visible_options(&menu);

        if options.is_empty() {
            return;
        }

        let action = match self.popup.displayed_options.get(selected).map(|a| &a.action) {
            Some(action) => action.clone(),
            None => return,
        };

        if let PopupMenu::GenericMessage { .. } = menu {
            if let PopupCommand::Ok = action {
                self.close_popup();
            }
            return;
        }

        if self.handle_add_to_playlist_action(&action, &menu).await {
            return;
        }

        if self.popup.global {
            self.apply_global_action(&action, menu.clone()).await;
            return;
        }

        if self.state.last_section == ActiveSection::Queue {
            self.apply_queue_track_action(&action, menu.clone()).await;
            return;
        }

        match self.state.active_tab {
            ActiveTab::Library => match self.state.last_section {
                ActiveSection::Tracks => {
                    self.apply_track_action(&action, menu.clone()).await;
                }
                ActiveSection::List => {
                    self.apply_artist_action(&action, menu.clone());
                }
                _ => {}
            },
            ActiveTab::Albums => match self.state.last_section {
                ActiveSection::List => {
                    self.apply_album_action(&action, menu.clone()).await;
                }
                ActiveSection::Tracks => {
                    self.apply_album_track_action(&action, menu.clone()).await;
                }
                _ => {}
            },
            ActiveTab::Playlists => match self.state.last_section {
                ActiveSection::List => {
                    let result = self.apply_playlist_action(&action, menu.clone()).await;
                    if result.is_none() {
                        self.close_popup();
                    }
                }
                ActiveSection::Tracks => {
                    self.apply_playlist_tracks_action(&action, menu.clone()).await;
                }
                _ => {}
            },
            _ => {}
        }
    }

    /// Following functions separate actions based on UI sections
    ///
    async fn apply_queue_track_action(
        &mut self,
        action: &PopupCommand,
        menu: PopupMenu,
    ) -> Option<()> {
        match menu {
            PopupMenu::QueueTrackRoot { track_name, track_id } => match action {
                PopupCommand::JumpToCurrent => {
                    self.locate_now_playing().await?;
                }
                PopupCommand::LocateSelected => {
                    let selected = self.state.selected_queue_item.selected().unwrap_or(0);
                    self.locate_queue_track(selected).await?;
                }
                PopupCommand::AddToPlaylist { .. } => {
                    self.open_add_to_playlist(vec![track_id], Some(track_name)).await;
                }
                _ => self.close_popup(),
            },
            _ => self.close_popup(),
        }

        Some(())
    }

    async fn apply_global_action(&mut self, action: &PopupCommand, menu: PopupMenu) -> Option<()> {
        match menu {
            PopupMenu::GlobalRoot { downloading, sleep_timer_enabled, .. } => match action {
                PopupCommand::Refresh => {
                    let _ = self
                        .db
                        .cmd_tx
                        .send(Command::Update(UpdateCommand::Library))
                        .await
                        .log_dbg("queue library update");
                    self.close_popup();
                }
                PopupCommand::CoverArtSourceSettings => {
                    self.open_choices(PopupMenu::GlobalCoverArtSource {
                        track_based: self.preferences.track_based_art,
                    });
                }
                PopupCommand::PlayerLayoutSettings => {
                    self.open_choices(PopupMenu::GlobalPlayerLayout {
                        layout: self.preferences.player_layout(),
                        crop_cover: self.preferences.crop_cover,
                    });
                }
                PopupCommand::ResetSectionWidths => {
                    self.preferences.horizontal_pane_ratios =
                        crate::helpers::Preferences::default_horizontal_pane_ratios();
                    self.preferences.vertical_pane_ratios =
                        crate::helpers::Preferences::default_vertical_pane_ratios();
                    let _ = self.preferences.save().log_err("save preferences");
                    self.close_popup();
                }
                PopupCommand::GlobalSetTheme => {
                    self.open_choices(PopupMenu::GlobalPickTheme {
                        custom: self.themes.clone(),
                        current: self.preferences.theme.clone(),
                    });
                }
                PopupCommand::RunScheduledTasks => {
                    let tasks = self.client.as_ref()?.scheduled_tasks().await.unwrap_or(vec![]);
                    if tasks.is_empty() {
                        self.set_generic_message(
                            "No scheduled tasks",
                            "You may not have permissions to run tasks.",
                        );
                        return None;
                    }
                    self.popup.current_menu = Some(PopupMenu::GlobalRunScheduledTask { tasks });
                    self.popup.selected.select_first();
                }
                PopupCommand::SelectLibraries => {
                    self.popup.current_menu = Some(PopupMenu::GlobalSelectLibraries {
                        libraries: self.music_libraries.clone(),
                    });
                    self.popup.selected.select_first();
                }
                PopupCommand::OfflineRepair => {
                    if self
                        .db
                        .cmd_tx
                        .send(Command::Update(UpdateCommand::OfflineRepair))
                        .await
                        .is_ok()
                    {
                        self.db_updating = true;
                        self.close_popup();
                    } else {
                        log::error!("Failed to start offline repair");
                        self.set_generic_message(
                            "Failed to start offline repair",
                            "Please try again later.",
                        );
                    }
                }
                PopupCommand::CancelDownloads => {
                    if !downloading {
                        return None;
                    }
                    match self.db.cmd_tx.send(Command::CancelDownloads).await {
                        Ok(_) => self.close_popup(),
                        Err(e) => self.set_generic_message(
                            "Failed to abort downloads",
                            &format!("Error: {}", e),
                        ),
                    }
                }
                PopupCommand::SleepTimer => {
                    self.popup.current_menu = Some(PopupMenu::GlobalSleepTimer {
                        minutes: self.preferences.preferred_sleep_timer_minutes,
                        sleep_timer_enabled,
                    });
                    self.popup.selected.select_first();
                }
                PopupCommand::ToggleIncognito => {
                    self.toggle_incognito().await;
                    self.close_popup();
                }
                _ => {}
            },
            PopupMenu::GlobalCoverArtSource { .. } => match action {
                PopupCommand::SetCoverArtSource(track_based) => {
                    self.preferences.track_based_art = *track_based;
                    let _ = self.preferences.save().log_err("save preferences");
                    self.close_popup();
                }
                _ => {
                    self.close_popup();
                }
            },
            PopupMenu::GlobalPlayerLayout { .. } => match action {
                PopupCommand::SetPlayerLayout(layout) => {
                    self.preferences.set_player_layout(*layout);
                    let _ = self.preferences.save().log_err("save preferences");
                    // stays open like the theme picker; rebuilt so the marker moves
                    self.popup.current_menu = Some(PopupMenu::GlobalPlayerLayout {
                        layout: *layout,
                        crop_cover: self.preferences.crop_cover,
                    });
                    // the crop row only exists under Large cover art, so the rows shift
                    self.select_current();
                }
                PopupCommand::ToggleCropCover => {
                    self.preferences.crop_cover = !self.preferences.crop_cover;
                    let _ = self.preferences.save().log_err("save preferences");
                    self.popup.current_menu = Some(PopupMenu::GlobalPlayerLayout {
                        layout: self.preferences.player_layout(),
                        crop_cover: self.preferences.crop_cover,
                    });
                }
                _ => {
                    self.close_popup();
                }
            },
            PopupMenu::GlobalSleepTimer { minutes, .. } => match action {
                PopupCommand::None => {
                    self.popup.selected.select_next();
                }
                PopupCommand::SleepEndTrack => {
                    self.sleep_end_of_track();
                    self.close_popup();
                }
                PopupCommand::Confirm => {
                    self.preferences.preferred_sleep_timer_minutes = minutes;
                    let _ = self.preferences.save().log_err("save preferences");

                    self.sleep_in_minutes(minutes);
                    self.close_popup();
                }
                PopupCommand::SleepOff => {
                    self.clear_sleep_timer().await;
                    self.close_popup();
                }

                _ => {}
            },
            PopupMenu::GlobalRunScheduledTask { .. } => match action {
                PopupCommand::RunScheduledTask { task } => {
                    if let Some(task) = task {
                        if self.client.as_ref()?.run_scheduled_task(&task.id).await.is_ok() {
                            self.set_generic_message(
                                &format!("Task {} executed successfully", task.name),
                                "Try reloading your library to see changes.",
                            );
                        } else {
                            self.set_generic_message(
                                "Error executing task",
                                &format!("Failed to execute task {}.", task.name),
                            );
                        }
                    }
                    return None;
                }
                _ => {
                    self.close_popup();
                }
            },
            PopupMenu::GlobalSelectLibraries { libraries } => match action {
                PopupCommand::ToggleLibrary { library_id } => {
                    let mut new_libraries = libraries.clone();
                    if let Some(lib) = new_libraries.iter_mut().find(|l| l.id == *library_id) {
                        lib.selected = !lib.selected;
                    }
                    self.popup.current_menu =
                        Some(PopupMenu::GlobalSelectLibraries { libraries: new_libraries });
                }
                PopupCommand::Confirm => {
                    if !libraries.iter().any(|l| l.selected) {
                        self.set_generic_message(
                            "No libraries selected",
                            "Please select at least one library.",
                        );
                        return None;
                    }
                    self.music_libraries = libraries;

                    if let Err(e) =
                        set_selected_libraries(&self.db.pool, &self.music_libraries).await
                    {
                        log::error!("Failed to save selected libraries: {}", e);
                        self.set_generic_message("Failed to save libraries", "Please try again");
                        return None;
                    } else {
                        let (original_artists, original_albums, original_playlists) =
                            Self::init_library(&self.db.pool, self.client.is_some()).await;
                        self.original_artists = original_artists;
                        self.original_albums = original_albums;
                        self.original_playlists = original_playlists;
                        self.tracks = vec![];
                        self.album_tracks = vec![];
                        self.playlist_tracks = vec![];
                        self.reorder_lists();
                        self.close_popup();
                    }
                }
                _ => {
                    self.close_popup();
                }
            },
            PopupMenu::GlobalShuffle(s) => {
                let s = s.clone();
                match action {
                    PopupCommand::None => {
                        self.popup.selected.select_next();
                    }
                    // played/unplayed are mutually exclusive; toggling one clears the other
                    PopupCommand::OnlyPlayed => {
                        self.popup.current_menu = Some(PopupMenu::GlobalShuffle(ShuffleConfig {
                            only_played: !s.only_played,
                            only_unplayed: false,
                            ..s
                        }));
                    }
                    PopupCommand::OnlyUnplayed => {
                        self.popup.current_menu = Some(PopupMenu::GlobalShuffle(ShuffleConfig {
                            only_played: false,
                            only_unplayed: !s.only_unplayed,
                            ..s
                        }));
                    }
                    PopupCommand::OnlyFavorite => {
                        self.popup.current_menu = Some(PopupMenu::GlobalShuffle(ShuffleConfig {
                            only_favorite: !s.only_favorite,
                            ..s
                        }));
                    }
                    PopupCommand::OnlyDownloaded => {
                        self.popup.current_menu = Some(PopupMenu::GlobalShuffle(ShuffleConfig {
                            only_downloaded: !s.only_downloaded,
                            ..s
                        }));
                    }
                    PopupCommand::Play => {
                        // the fetch below is the slow part, up to two round trips
                        self.close_popup();
                        self.notify(format!("Picking {} tracks", s.tracks_n));
                        let tracks = if s.only_downloaded || self.client.is_none() {
                            crate::database::extension::get_random_downloaded_tracks(
                                &self.db.pool,
                                s.tracks_n,
                                s.only_played,
                                s.only_unplayed,
                                s.only_favorite,
                                s.year_from,
                                s.year_to,
                            )
                            .await
                            .unwrap_or_default()
                        } else {
                            let client = self.client.as_ref()?;
                            let mut tracks = client
                                .random_tracks(
                                    s.tracks_n,
                                    s.only_played,
                                    s.only_unplayed,
                                    s.only_favorite,
                                    s.year_from,
                                    s.year_to,
                                )
                                .await
                                .unwrap_or_default();
                            tracks.retain(|t| !t.disliked);
                            if tracks.len() < s.tracks_n {
                                let needed = (s.tracks_n - tracks.len()) * 5;
                                let mut extra = client
                                    .random_tracks(
                                        needed,
                                        s.only_played,
                                        s.only_unplayed,
                                        s.only_favorite,
                                        s.year_from,
                                        s.year_to,
                                    )
                                    .await
                                    .unwrap_or_default();
                                extra.retain(|t| !t.disliked);
                                tracks.extend(extra);
                                tracks.truncate(s.tracks_n);
                            }
                            tracks
                        };
                        self.initiate_main_queue(&tracks, 0).await;
                        self.preferences.preferred_global_shuffle =
                            Some(PopupMenu::GlobalShuffle(s.clone()));
                        let _ = self.preferences.save().log_err("save preferences");
                    }
                    _ => {
                        self.close_popup();
                    }
                }
            }
            PopupMenu::GlobalPickTheme { custom, .. } => {
                if let PopupCommand::SetTheme { theme } = action {
                    self.preferences.theme = theme.name.clone();
                    self.popup.current_menu =
                        Some(PopupMenu::GlobalPickTheme { custom, current: theme.name.clone() });
                    let (theme, ..) = Self::load_theme_from_config(&self.config, &self.preferences);
                    self.theme = theme;
                    self.sync_picker();
                    if let Some(current_song) = self
                        .state
                        .queue
                        .get(self.state.current_playback_state.current_index)
                        .cloned()
                    {
                        self.update_cover_art(&current_song, true, false).await;
                    }
                    let _ = self.preferences.save().log_err("save preferences");
                }
            }
            _ => {}
        }
        Some(())
    }
    async fn apply_track_action(&mut self, action: &PopupCommand, menu: PopupMenu) -> Option<()> {
        match menu {
            PopupMenu::TrackRoot { track, transcoding, now_playing_name, .. } => match action {
                PopupCommand::ToggleAlbumCovers
                | PopupCommand::ToggleAlbumDividers
                | PopupCommand::ToggleAlbumHeaderBackground => {
                    match action {
                        PopupCommand::ToggleAlbumCovers => {
                            self.preferences.album_covers = !self.preferences.album_covers;
                            self.prefetch_album_covers();
                        }
                        PopupCommand::ToggleAlbumDividers => {
                            self.preferences.album_dividers = !self.preferences.album_dividers;
                        }
                        _ => {
                            self.preferences.album_header_background =
                                !self.preferences.album_header_background;
                        }
                    }
                    let _ = self.preferences.save().log_err("save preferences");
                    // rebuilt so the dot moves
                    self.popup.current_menu = Some(PopupMenu::TrackRoot {
                        track,
                        transcoding,
                        now_playing_name,
                        album_covers: self.preferences.album_covers,
                        album_cover_rows: self.preferences.album_cover_rows,
                        album_dividers: self.preferences.album_dividers,
                        album_header_background: self.preferences.album_header_background,
                    });
                }
                PopupCommand::AlbumCollapseSettings => {
                    self.open_choices(PopupMenu::TrackCollapseAlbums {
                        mode: self.preferences.album_collapse_mode,
                        cutoff: self.preferences.album_collapse_cutoff,
                    });
                }
                PopupCommand::AddToPlaylist { .. } => {
                    // the whole selection if there is one, else this row
                    if let Some(track_ids) = self.selected_track_ids() {
                        self.open_add_to_playlist(track_ids, None).await;
                    } else if let Some(album_id) = track.header_album_id() {
                        let track_ids = crate::discography::album_tracks(&self.tracks, album_id)
                            .into_iter()
                            .map(|t| t.id.clone())
                            .collect();
                        self.open_add_to_playlist(track_ids, None).await;
                    } else {
                        self.open_add_to_playlist(vec![track.id], Some(track.name)).await;
                    }
                }
                PopupCommand::InstantMix => {
                    let mix_id = if track.is_album_header() {
                        track.parent_id.clone()
                    } else {
                        track.id.clone()
                    };

                    self.close_popup();
                    self.notify("Building instant mix");
                    let playlist = self
                        .client
                        .as_ref()?
                        .instant_playlist(&mix_id, Some(self.preferences.instant_playlist_size))
                        .await;

                    match playlist {
                        Ok(tracks) => {
                            self.initiate_main_queue(&tracks, 0).await;
                            self.close_popup();
                        }
                        Err(_) => {
                            self.set_generic_message(
                                "Failed to generate Instant Mix",
                                &format!(
                                    "Failed to generate instant mix from item {}.",
                                    track.name
                                ),
                            );
                        }
                    }
                }
                PopupCommand::JumpToCurrent => {
                    self.locate_now_playing().await?;
                }
                PopupCommand::Append => {
                    let selected = self.tracks.iter().find(|t| t.id == track.id)?;
                    if let Some(album_id) = selected.header_album_id() {
                        let album_tracks = crate::discography::album_tracks(&self.tracks, album_id)
                            .into_iter()
                            .cloned()
                            .collect::<Vec<DiscographySong>>();
                        self.append_to_main_queue(&album_tracks, 0).await;
                        self.close_popup();
                        return Some(());
                    }
                    let selected = selected.clone();
                    self.append_to_main_queue(&[selected], 0).await;
                    self.close_popup();
                }
                PopupCommand::AppendTemporary => {
                    let selected = self.tracks.iter().find(|t| t.id == track.id)?;
                    if let Some(album_id) = selected.header_album_id() {
                        let album_tracks = crate::discography::album_tracks(&self.tracks, album_id)
                            .into_iter()
                            .cloned()
                            .collect::<Vec<DiscographySong>>();
                        self.push_to_temporary_queue(&album_tracks, 0, album_tracks.len()).await;
                        self.close_popup();
                        return Some(());
                    }
                    let selected = selected.clone();
                    self.push_to_temporary_queue(&[selected], 0, 1).await;
                    self.close_popup();
                }
                PopupCommand::Dislike => {
                    // send a message to the db thread
                    let _ = self
                        .db
                        .cmd_tx
                        .send(Command::DislikeTrack {
                            track_id: track.id.clone(),
                            disliked: !track.disliked,
                        })
                        .await
                        .log_dbg("dislike track");
                    if let Some(track) = self.tracks.iter_mut().find(|t| t.id == track.id) {
                        track.disliked = !track.disliked;
                    }
                    self.close_popup();
                }
                PopupCommand::CopyUrl => {
                    self.copy_url(&track)?;
                }
                PopupCommand::CopyLastfmUrl => {
                    self.copy_lastfm_album_url(&track)?;
                }
                PopupCommand::ChangeOrder => {
                    self.open_choices(PopupMenu::TrackAlbumOrder {
                        sort: self.preferences.tracks_sort,
                    });
                }
                PopupCommand::FetchArt => {
                    let client = self.client.as_ref()?;
                    let fetch_id =
                        if self.preferences.track_based_art { &track.id } else { &track.parent_id };
                    if client.download_cover_art(fetch_id).await.log_err("fetch artwork").is_err() {
                        self.set_generic_message(
                            "Error fetching artwork",
                            &format!("Failed to fetch artwork for track {}.", track.name),
                        );
                    } else {
                        if let Some(current_song) = self
                            .state
                            .queue
                            .get(self.state.current_playback_state.current_index)
                            .cloned()
                        {
                            self.clear_cover_art();
                            self.update_cover_art(&current_song, true, false).await;
                        }
                    }
                    self.close_popup();
                }
                _ => {
                    self.close_popup();
                }
            },

            PopupMenu::TrackCollapseAlbums { mode, cutoff } => match action {
                PopupCommand::None => {
                    self.popup.selected.select_next();
                }
                PopupCommand::SetCollapseMode(new_mode) => {
                    self.popup.current_menu =
                        Some(PopupMenu::TrackCollapseAlbums { mode: *new_mode, cutoff });
                }
                PopupCommand::Confirm => {
                    self.preferences.album_collapse_mode = mode;
                    self.preferences.album_collapse_cutoff = cutoff;
                    let _ = self.preferences.save().log_err("save preferences");
                    // re-apply to the artist already on screen so the change is visible
                    self.apply_default_collapse();
                    self.close_popup();
                }
                _ => {
                    self.close_popup();
                }
            },
            PopupMenu::TrackAlbumOrder { .. } => {
                if let Some(sort) = sort_of(action) {
                    self.preferences.tracks_sort = sort;
                }
                self.group_tracks_into_albums(self.tracks.clone(), None);
                self.close_popup();
            }
            _ => {}
        }
        Some(())
    }

    async fn apply_album_action(&mut self, action: &PopupCommand, menu: PopupMenu) -> Option<()> {
        match menu {
            PopupMenu::AlbumsRoot { album } => match action {
                PopupCommand::JumpToCurrent => {
                    let album_id = self
                        .state
                        .queue
                        .get(self.state.current_playback_state.current_index)?
                        .album_id
                        .clone();
                    self.unhide_album(&album_id);

                    let target_index = if !self.state.albums_search_term.is_empty() {
                        let albums =
                            search_ranked_refs(&self.albums, &self.state.albums_search_term, true);

                        albums.iter().position(|a| a.id == album_id)
                    } else {
                        self.albums.iter().position(|a| a.id == album_id)
                    };

                    let Some(index) = target_index else {
                        return Some(());
                    };

                    self.state.albums_search_term.clear();
                    self.select_by_index(Selectable::Album, index);
                    self.close_popup();
                }
                PopupCommand::Download => match self.download_album(&album, false).await {
                    Ok(()) => self.close_popup(),
                    Err(e) => self.set_generic_message("Error downloading album", &e),
                },
                PopupCommand::Append => {
                    self.album_tracks(&album.id).await;
                    let tracks = self.album_tracks.clone();
                    self.append_to_main_queue(&tracks, 0).await;
                    self.close_popup();
                }
                PopupCommand::AppendTemporary => {
                    self.album_tracks(&album.id).await;
                    let tracks = self.album_tracks.clone();
                    self.push_to_temporary_queue(&tracks, 0, tracks.len()).await;
                    self.close_popup();
                }
                PopupCommand::ChangeFilter => {
                    self.open_choices(PopupMenu::AlbumsChangeFilter {
                        filter: self.preferences.album_filter,
                    });
                }
                PopupCommand::ChangeOrder => {
                    self.open_choices(PopupMenu::AlbumsChangeSort {
                        sort: self.preferences.album_sort,
                    });
                }
                _ => {}
            },
            PopupMenu::AlbumsChangeFilter { .. } => match action {
                PopupCommand::Normal => {
                    self.preferences.album_filter = Filter::Normal;
                    self.reorder_lists();
                    self.close_popup();
                }
                PopupCommand::ShowFavoritesFirst => {
                    self.preferences.album_filter = Filter::FavoritesFirst;
                    self.reorder_lists();
                    self.close_popup();
                }
                _ => {}
            },
            PopupMenu::AlbumsChangeSort { .. } => {
                if let Some(sort) = sort_of(action) {
                    self.preferences.album_sort = sort;
                    self.reorder_lists();
                    self.close_popup();
                }
            }
            PopupMenu::AlbumGroupRoot { row_id, .. } => {
                let Some(facet) = AlbumFacet::from_row_id(&row_id) else {
                    self.close_popup();
                    return None;
                };
                let how = match action {
                    PopupCommand::Play => GroupQueue::Play,
                    PopupCommand::Append => GroupQueue::Append,
                    PopupCommand::AppendTemporary => GroupQueue::Temporary,
                    PopupCommand::ChangeOrder => {
                        let view = facet.view();
                        let sort = self.album_group_sort(view);
                        self.open_choices(PopupMenu::AlbumGroupsChangeSort { view, sort });
                        return Some(());
                    }
                    _ => return Some(()),
                };
                self.close_popup();
                self.queue_album_group(&facet, how).await;
            }
            PopupMenu::AlbumGroupsChangeSort { view, .. } => {
                let sort = match action {
                    PopupCommand::Ascending => GroupSort::Ascending,
                    PopupCommand::Descending => GroupSort::Descending,
                    PopupCommand::MostAlbums => GroupSort::MostAlbums,
                    _ => return Some(()),
                };
                self.set_album_group_sort(view, sort);
                self.close_popup();
            }
            _ => {}
        }

        Some(())
    }

    async fn apply_album_track_action(
        &mut self,
        action: &PopupCommand,
        menu: PopupMenu,
    ) -> Option<()> {
        if let PopupMenu::AlbumTrackRoot { disliked, .. } = menu {
            let selected = match self.state.selected_album_track.selected() {
                Some(i) => i,
                None => {
                    self.close_popup();
                    return None;
                }
            };

            let tracks =
                search_ranked_refs(&self.album_tracks, &self.state.album_tracks_search_term, true);

            let track = tracks.get(selected).map(|t| (*t).clone())?;
            let track_id = track.id.clone();

            match action {
                PopupCommand::AddToPlaylist { .. } => {
                    // the whole selection if there is one, else this row
                    if let Some(track_ids) = self.selected_track_ids() {
                        self.open_add_to_playlist(track_ids, None).await;
                    } else {
                        self.open_add_to_playlist(vec![track.id.clone()], Some(track.name.clone()))
                            .await;
                    }
                }
                PopupCommand::Dislike => {
                    let _ = self
                        .db
                        .cmd_tx
                        .send(Command::DislikeTrack {
                            track_id: track_id.clone(),
                            disliked: !disliked,
                        })
                        .await
                        .log_dbg("dislike track");
                    if let Some(t) = self.album_tracks.iter_mut().find(|t| t.id == track_id) {
                        t.disliked = !disliked;
                    }
                    self.close_popup();
                }
                PopupCommand::CopyUrl => {
                    self.copy_url(&track)?;
                }
                PopupCommand::CopyLastfmUrl => {
                    self.copy_lastfm_album_url(&track)?;
                }
                PopupCommand::JumpToCurrent => {
                    let current_track =
                        self.state.queue.get(self.state.current_playback_state.current_index)?;

                    let album_id = current_track.album_id.clone();
                    let track_id = current_track.id.clone();

                    if album_id != self.state.current_album.id {
                        self.unhide_album(&album_id);
                        if let Some(index) = self.albums.iter().position(|a| a.id == album_id) {
                            self.select_by_index(Selectable::Album, index);
                            self.album_tracks(&album_id).await;
                        }
                    }

                    if let Some(index) = self.album_tracks.iter().position(|t| t.id == track_id) {
                        self.select_by_index(Selectable::AlbumTrack, index);
                    }

                    self.close_popup();
                }

                _ => {}
            }
        }
        Some(())
    }

    async fn apply_playlist_tracks_action(
        &mut self,
        action: &PopupCommand,
        menu: PopupMenu,
    ) -> Option<()> {
        match menu {
            PopupMenu::PlaylistTracksRoot { track, .. } => {
                match action {
                    PopupCommand::GoAlbum => {
                        self.close_popup();

                        self.state.active_tab = ActiveTab::Library;
                        self.state.active_section = ActiveSection::List;
                        self.state.tracks_search_term.clear();

                        let first_artist = track.album_artists.first();
                        let artist_index = first_artist
                            .and_then(|artist| self.artists.iter().position(|a| a.id == artist.id))
                            .or_else(|| {
                                first_artist.as_ref().map(|artist| {
                                    self.artists
                                        .iter()
                                        .position(|a| a.name.eq_ignore_ascii_case(&artist.name))
                                })?
                            });
                        // DONT WORK YET
                        if let Some(index) = artist_index {
                            self.select_by_index(Selectable::Artist, index);
                            let artist_id = self.artists[index].id.clone();
                            self.discography(&artist_id).await;
                        }
                        let track_id = track.id.clone();
                        self.reveal_track(&track_id);
                    }
                    PopupCommand::AddToPlaylist { .. } => {
                        // honour a select-mode selection, the same way Delete does below
                        let selected =
                            selected_playlist_media_ids(&self.playlist_tracks, &self.select);
                        if selected.len() > 1 {
                            self.open_add_to_playlist(selected, None).await;
                        } else {
                            let (id, name) = (track.id.clone(), track.name.clone());
                            self.open_add_to_playlist(vec![id], Some(name)).await;
                        }
                    }
                    PopupCommand::Dislike => {
                        let _ = self
                            .db
                            .cmd_tx
                            .send(Command::DislikeTrack {
                                track_id: track.id.clone(),
                                disliked: !track.disliked,
                            })
                            .await
                            .log_dbg("dislike track");
                        if let Some(t) = self.playlist_tracks.iter_mut().find(|t| t.id == track.id)
                        {
                            t.disliked = !track.disliked;
                        }
                        self.close_popup();
                    }
                    PopupCommand::CopyUrl => {
                        self.copy_url(&track)?;
                    }
                    PopupCommand::CopyLastfmUrl => {
                        self.copy_lastfm_album_url(&track)?;
                    }
                    PopupCommand::Delete => {
                        let keys: Vec<String> = if self.select.is_active_in(SelectPane::Playlist)
                            && !self.select.is_empty()
                        {
                            let order: Vec<String> =
                                self.playlist_tracks.iter().map(playlist_track_key).collect();
                            self.select.ordered_keys(&order)
                        } else {
                            vec![playlist_track_key(&track)]
                        };
                        self.popup.current_menu = Some(PopupMenu::PlaylistTracksRemove {
                            keys,
                            playlist_name: self.state.current_playlist.name.clone(),
                            playlist_id: self.state.current_playlist.id.clone(),
                        });
                        self.popup.selected.select(Some(1));
                    }
                    _ => {}
                }
            }

            PopupMenu::PlaylistTracksRemove { keys, .. } => match action {
                PopupCommand::Yes => {
                    self.close_popup();
                    self.remove_playlist_tracks(keys).await;
                }
                // keep the selection intact and stay in select mode
                _ => {
                    self.close_popup();
                }
            },
            _ => {}
        }
        Some(())
    }

    async fn apply_playlist_action(
        &mut self,
        action: &PopupCommand,
        menu: PopupMenu,
    ) -> Option<()> {
        let id = self.selected_id(Selectable::Playlist);
        let mut selected_playlist = self.playlists.iter().find(|p| p.id == id)?.clone();

        match menu {
            PopupMenu::PlaylistRoot { .. } => match action {
                PopupCommand::Play => {
                    self.close_popup();
                    self.notify(format!("Loading {}", selected_playlist.name));
                    self.open_playlist(None).await;
                    self.initiate_main_queue(&self.playlist_tracks.clone(), 0).await;
                }
                PopupCommand::Append => {
                    self.notify(format!("Loading {}", selected_playlist.name));
                    self.open_playlist(None).await;
                    self.append_to_main_queue(&self.playlist_tracks.clone(), 0).await;
                    self.close_popup();
                }
                PopupCommand::AppendTemporary => {
                    self.open_playlist(None).await;
                    self.push_to_temporary_queue(
                        &self.playlist_tracks.clone(),
                        0,
                        self.playlist_tracks.len(),
                    )
                    .await;
                    self.close_popup();
                }
                PopupCommand::Rename => {
                    self.popup.current_menu = Some(PopupMenu::PlaylistSetName {
                        playlist_name: selected_playlist.name.clone(),
                        new_name: selected_playlist.name.clone(),
                    });
                    self.popup.editing_new = selected_playlist.name.clone();
                    self.popup.selected.select_first();
                    self.popup.editing = true;
                }
                PopupCommand::Download => {
                    match self.download_playlist(&id, &selected_playlist.name, false).await {
                        Ok(()) => self.close_popup(),
                        Err(e) => self.set_generic_message("Error downloading playlist", &e),
                    }
                }
                PopupCommand::RemoveDownload => {
                    self.close_popup();
                    if let Err(e) = self.download_playlist(&id, &selected_playlist.name, true).await
                    {
                        self.set_generic_message("Error removing downloads", &e);
                    }
                }
                PopupCommand::Create => self.open_create_playlist(vec![]),
                PopupCommand::Delete => {
                    self.popup.current_menu = Some(PopupMenu::PlaylistConfirmDelete {
                        playlist_name: selected_playlist.name.clone(),
                    });
                    self.popup.selected.select(Some(1));
                }
                PopupCommand::ChangeFilter => {
                    self.open_choices(PopupMenu::PlaylistsChangeFilter {
                        filter: self.preferences.playlist_filter,
                    });
                }
                PopupCommand::ChangeOrder => {
                    self.open_choices(PopupMenu::PlaylistsChangeSort {
                        sort: self.preferences.playlist_sort,
                    });
                }
                _ => {}
            },
            PopupMenu::PlaylistSetName { playlist_name, new_name } => match action {
                PopupCommand::Type => {
                    self.popup.editing = true;
                }
                PopupCommand::Confirm => {
                    if new_name.trim().is_empty() {
                        self.popup.editing = true;
                        self.popup.selected.select_first();
                        return None;
                    }
                    self.popup.current_menu =
                        Some(PopupMenu::PlaylistConfirmRename { new_name: new_name.clone() });
                    self.popup.selected.select(Some(1));
                }
                PopupCommand::Cancel => {
                    let menu = PopupMenu::PlaylistRoot { playlist_name: playlist_name.clone() };
                    let rename = self
                        .visible_options(&menu)
                        .iter()
                        .position(|o| matches!(o.action, PopupCommand::Rename));
                    self.popup.current_menu = Some(menu);
                    self.popup.selected.select(rename.or(Some(0)));
                }
                _ => {}
            },
            PopupMenu::PlaylistConfirmRename { new_name, .. } => match action {
                PopupCommand::Rename => {
                    self.popup.selected.select_next();
                }
                PopupCommand::Yes => {
                    let old_name = selected_playlist.name.clone();
                    selected_playlist.name = new_name.clone();
                    // rename both view and original
                    self.playlists.iter_mut().find(|p| p.id == id)?.name = new_name.clone();
                    self.original_playlists.iter_mut().find(|p| p.id == id)?.name =
                        new_name.clone();

                    if self.client.as_ref()?.update_playlist(&selected_playlist).await.is_ok() {
                        let _ = self
                            .db
                            .cmd_tx
                            .send(Command::Rename(RenameCommand::Playlist {
                                id: id.clone(),
                                new_name: new_name.clone(),
                            }))
                            .await
                            .log_dbg("rename playlist");
                        self.reorder_lists();
                        self.close_popup();
                        self.notify(format!("Renamed to {}", new_name));
                    } else {
                        self.set_generic_message(
                            "Error renaming playlist",
                            &format!("Failed to rename playlist to {}.", new_name),
                        );
                        self.playlists.iter_mut().find(|p| p.id == id)?.name = old_name;
                    }
                }
                PopupCommand::No => {
                    self.close_popup();
                }
                _ => {}
            },
            PopupMenu::PlaylistConfirmDelete { playlist_name } => {
                match action {
                    PopupCommand::Delete => {
                        self.popup.selected.select_last();
                    }
                    PopupCommand::Yes => {
                        // Delete playlist: playlist_name
                        if self.client.as_ref()?.delete_playlist(&id).await.is_ok() {
                            self.original_playlists.retain(|p| p.id != id);
                            self.playlists.retain(|p| p.id != id);
                            let indices = search_ranked_indices(
                                &self.playlists,
                                &self.state.playlists_search_term,
                                true,
                            );
                            let _ = self.state.playlists_scroll_state.content_length(indices.len());

                            let _ = self
                                .db
                                .cmd_tx
                                .send(Command::Delete(DeleteCommand::Playlist { id: id.clone() }))
                                .await
                                .log_dbg("delete playlist");

                            self.close_popup();
                            self.notify(format!("Deleted {}", playlist_name));
                        } else {
                            self.set_generic_message(
                                "Error deleting playlist",
                                &format!("Failed to delete playlist {}.", playlist_name),
                            );
                        }
                    }
                    PopupCommand::No => {
                        self.close_popup();
                    }
                    _ => {}
                }
            }
            PopupMenu::PlaylistsChangeFilter { .. } => match action {
                PopupCommand::Normal => {
                    self.preferences.playlist_filter = Filter::Normal;
                    self.close_popup();
                    self.reorder_lists();
                }
                PopupCommand::ShowFavoritesFirst => {
                    self.preferences.playlist_filter = Filter::FavoritesFirst;
                    self.close_popup();
                    self.reorder_lists();
                }
                _ => {}
            },
            PopupMenu::PlaylistsChangeSort { .. } => {
                if let Some(sort) = sort_of(action) {
                    self.preferences.playlist_sort = sort;
                    self.close_popup();
                    self.reorder_lists();
                }
            }
            _ => {}
        }

        Some(())
    }

    fn apply_artist_action(&mut self, action: &PopupCommand, menu: PopupMenu) {
        match menu {
            PopupMenu::ArtistRoot { .. } => match action {
                PopupCommand::JumpToCurrent => {
                    let artists =
                        match self.state.queue.get(self.state.current_playback_state.current_index)
                        {
                            Some(song) => &song.album_artists,
                            None => return,
                        };
                    if artists.len() == 1 {
                        let artist = artists[0].clone();
                        if self.artists.iter().any(|a| a.id == artist.id) {
                            self.reposition_cursor(&artist.id, Selectable::Artist);
                        } else {
                            // try by name... jellyfin can be such a pain (the IDs are not always the same lol)
                            if let Some(artist) =
                                self.artists.iter().find(|a| a.name == artist.name).cloned()
                            {
                                self.reposition_cursor(&artist.id, Selectable::Artist);
                            }
                        }
                        self.close_popup();
                    } else {
                        self.popup.current_menu =
                            Some(PopupMenu::ArtistJumpToCurrent { artists: artists.clone() });
                        self.popup.selected.select_first();
                    }
                }
                PopupCommand::ChangeFilter => {
                    self.open_choices(PopupMenu::ArtistsChangeFilter {
                        filter: self.preferences.artist_filter,
                    });
                }
                PopupCommand::ChangeOrder => {
                    self.open_choices(PopupMenu::ArtistsChangeSort {
                        sort: self.preferences.artist_sort,
                    });
                }
                _ => {}
            },
            PopupMenu::ArtistJumpToCurrent { artists, .. } => {
                if let PopupCommand::JumpToCurrent = action {
                    let selected = match self.popup.selected.selected() {
                        Some(i) => i,
                        None => return,
                    };
                    let artist = &artists[selected];
                    self.reposition_cursor(&artist.id, Selectable::Artist);
                    self.close_popup();
                }
            }
            PopupMenu::ArtistsChangeFilter { .. } => match action {
                PopupCommand::Normal => {
                    self.preferences.artist_filter = Filter::Normal;
                    self.close_popup();
                    self.reorder_lists();
                }
                PopupCommand::ShowFavoritesFirst => {
                    self.preferences.artist_filter = Filter::FavoritesFirst;
                    self.close_popup();
                    self.reorder_lists();
                }
                _ => {}
            },
            PopupMenu::ArtistsChangeSort { .. } => {
                if let Some(sort) = sort_of(action) {
                    self.preferences.artist_sort = sort;
                }
                self.close_popup();
                self.reorder_lists();
            }
            _ => {}
        }
    }

    fn copy_url(&mut self, track: &DiscographySong) -> Option<()> {
        let url = self.client.as_ref()?.song_url_sync(&track.id, Some(&self.transcoding));
        self.copy_text(url, &format!("URL for {}", track.name));
        Some(())
    }

    fn copy_text(&mut self, text: String, what: &str) {
        // OSC 52: the terminal owns the copy, so it works over ssh and on any display server
        let failed = execute!(std::io::stdout(), CopyToClipboard::to_clipboard_from(text))
            .log_err(&format!("copy {what}"))
            .is_err();
        self.close_popup();
        if failed {
            self.warn(format!("Could not copy {what}"));
        } else {
            self.notify(format!("Copied {what}"));
        }
    }

    fn copy_lastfm_album_url(&mut self, track: &DiscographySong) -> Option<()> {
        if track.album_artist.is_empty() || track.album.is_empty() {
            self.set_generic_message(
                "Error copying URL",
                "This track is missing album or album-artist metadata, so no Last.fm URL can be built.",
            );
            return Some(());
        }
        let url = format!(
            "https://last.fm/music/{}/{}",
            form_urlencoded::byte_serialize(track.album_artist.as_bytes()).collect::<String>(),
            form_urlencoded::byte_serialize(track.album.as_bytes()).collect::<String>(),
        );
        self.copy_text(url, &format!("URL for {}", track.album));
        Some(())
    }

    /// Closes the popup including common state
    ///
    pub(crate) fn close_popup(&mut self) {
        self.popup.current_menu = None;
        self.popup.selected.select(None);
        self.state.active_section = self.state.last_section;
        self.popup.editing = false;
        self.popup.global = false;
        let _ = self.preferences.save().log_err("save preferences");

        self.popup_search_term.clear();
        self.locally_searching = false;
    }

    /// Opens a message with a title and message and an OK button
    ///
    pub fn set_generic_message(&mut self, title: &str, message: &str) {
        if self.state.active_section != ActiveSection::Popup {
            self.state.last_section = self.state.active_section;
            self.state.active_section = ActiveSection::Popup;
        }
        self.popup.current_menu = Some(PopupMenu::GenericMessage {
            title: title.to_string(),
            message: message.to_string(),
        });
        self.popup.selected.select_last(); // move selection to OK options
    }

    /// Marked tracks in source order. `None` means fall back to the row under the cursor.
    pub fn selected_track_ids(&self) -> Option<Vec<String>> {
        if self.select.pane().is_none() || self.select.is_empty() {
            return None;
        }
        let track_ids = match self.select.pane() {
            Some(SelectPane::Library) => {
                let order: Vec<String> = self
                    .tracks
                    .iter()
                    .filter(|t| !t.is_album_header())
                    .map(|t| t.id.clone())
                    .collect();
                self.select.ordered_keys(&order)
            }
            Some(SelectPane::Album) => {
                let order: Vec<String> = self.album_tracks.iter().map(|t| t.id.clone()).collect();
                self.select.ordered_keys(&order)
            }
            _ => self.select.keys(),
        };
        Some(track_ids)
    }

    pub async fn locate_queue_track(&mut self, queue_index: usize) -> Option<()> {
        let song = self.state.queue.get(queue_index)?;
        let artist = self
            .artists
            .iter()
            .find(|a| song.album_artists.first().is_some_and(|item| a.id == item.id))
            .or_else(|| {
                song.album_artists
                    .first()
                    .and_then(|item| self.artists.iter().find(|a| a.name == item.name))
            })?;

        let artist_id = artist.id.clone();
        let track_id = song.id.clone();
        if self.state.active_section == ActiveSection::Popup {
            self.close_popup();
        }
        self.open_artist(&artist_id).await;
        self.land_on_track(&track_id);
        Some(())
    }

    pub(crate) async fn open_artist(&mut self, artist_id: &str) {
        if artist_id != self.state.current_artist.id {
            let index = self.artists.iter().position(|a| a.id == artist_id).unwrap_or(0);
            self.select_by_index(Selectable::Artist, index);
            self.discography(artist_id).await;
        }
        self.state.active_tab = ActiveTab::Library;
        self.state.active_section = ActiveSection::Tracks;
    }

    pub(crate) async fn open_playing_artist(&mut self, index: usize) {
        let Some(song) = self.state.queue.get(self.state.current_playback_state.current_index)
        else {
            return;
        };
        let Some(name) = song.artists.get(index) else { return };
        let id = song
            .album_artists
            .iter()
            .find(|a| &a.name == name)
            .and_then(|a| self.artists.iter().find(|b| b.id == a.id))
            .or_else(|| self.artists.iter().find(|a| &a.name == name))
            .map(|a| a.id.clone());
        let Some(id) = id else { return };
        let opened = id != self.state.current_artist.id;
        self.open_artist(&id).await;
        if opened {
            self.select_by_index(Selectable::Track, 0);
        }
    }

    pub(crate) async fn open_playing_album(&mut self) {
        let Some(song) = self.state.queue.get(self.state.current_playback_state.current_index)
        else {
            return;
        };
        let album_id = song.album_id.clone();
        let id = song
            .album_artists
            .first()
            .and_then(|item| {
                self.artists
                    .iter()
                    .find(|a| a.id == item.id)
                    .or_else(|| self.artists.iter().find(|a| a.name == item.name))
            })
            .map(|a| a.id.clone());
        let Some(id) = id else { return };
        self.open_artist(&id).await;
        self.reveal_album(&album_id);
    }

    /// The track that is playing, wherever the cursor happens to be.
    pub async fn locate_now_playing(&mut self) -> Option<()> {
        self.locate_queue_track(self.state.current_playback_state.current_index).await
    }

    /// Open the playlist picker for `track_ids`, titled by `name` when it's one track.
    async fn open_add_to_playlist(&mut self, track_ids: Vec<String>, name: Option<String>) {
        let unique = track_ids.iter().collect::<HashSet<_>>().len();
        let held = playlists_holding(&self.db.pool, &track_ids)
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|(id, n)| (id, n >= unique))
            .collect();
        let playlists = self.playlists.clone();
        self.popup.current_menu = Some(match name {
            Some(track_name) if track_ids.len() == 1 => PopupMenu::TrackAddToPlaylist {
                track_name,
                track_id: track_ids[0].clone(),
                playlists,
                held,
            },
            _ => PopupMenu::TracksAddToPlaylist { track_ids, playlists, held },
        });
        self.popup.selected.select_first();
    }

    /// The name prompt for a new playlist, which gets `track_ids` once created.
    fn open_create_playlist(&mut self, track_ids: Vec<String>) {
        self.popup.current_menu =
            Some(PopupMenu::PlaylistCreate { name: String::new(), public: false, track_ids });
        self.popup.editing_new = String::new();
        self.popup.selected.select_first();
        self.popup.editing = true;
    }

    async fn handle_add_to_playlist_action(
        &mut self,
        action: &PopupCommand,
        menu: &PopupMenu,
    ) -> bool {
        match menu {
            PopupMenu::TrackAddToPlaylist { track_id, playlists, .. } => {
                match action {
                    PopupCommand::AddToPlaylist { playlist_id } => {
                        let track_ids = vec![track_id.clone()];
                        self.add_selection_to_playlist(&track_ids, playlists, playlist_id).await;
                    }
                    PopupCommand::Create => self.open_create_playlist(vec![track_id.clone()]),
                    _ => {
                        self.close_popup();
                    }
                }
                true
            }
            PopupMenu::TracksAddToPlaylist { track_ids, playlists, .. } => {
                match action {
                    PopupCommand::AddToPlaylist { playlist_id } => {
                        self.add_selection_to_playlist(track_ids, playlists, playlist_id).await;
                    }
                    PopupCommand::Create => self.open_create_playlist(track_ids.clone()),
                    _ => {
                        self.close_popup();
                    }
                }
                true
            }
            PopupMenu::PlaylistCreate { name, public, track_ids } => {
                match action {
                    PopupCommand::Type => {
                        self.popup.editing = true;
                    }
                    PopupCommand::Toggle => {
                        self.popup.current_menu = Some(PopupMenu::PlaylistCreate {
                            name: name.clone(),
                            public: !public,
                            track_ids: track_ids.clone(),
                        });
                    }
                    PopupCommand::Create => {
                        if name.trim().is_empty() {
                            self.popup.editing = true;
                            self.popup.selected.select_first();
                            return true;
                        }
                        let created = match &self.client {
                            Some(client) => client.create_playlist(name, *public).await.ok(),
                            None => None,
                        };
                        if let Some(id) = created {
                            // show it now rather than after a full library sync; the next sync
                            // replaces the row wholesale anyway
                            let playlist = Playlist {
                                id: id.clone(),
                                name: name.clone(),
                                date_created: iso8601_now(),
                                type_: "Playlist".to_string(),
                                child_count: 0,
                                ..Default::default()
                            };
                            let _ = self
                                .db
                                .cmd_tx
                                .send(Command::Create(CreateCommand::Playlist {
                                    playlist: playlist.clone(),
                                }))
                                .await
                                .log_dbg("insert new playlist");

                            self.original_playlists.push(playlist.clone());
                            self.reorder_lists();
                            if let Some(index) = self.playlists.iter().position(|p| p.id == id) {
                                self.state.selected_playlist.select(Some(index));
                            }

                            if track_ids.is_empty() {
                                self.close_popup();
                                self.notify(format!("Created {}", name));
                            } else {
                                let playlists = std::slice::from_ref(&playlist);
                                self.add_selection_to_playlist(track_ids, playlists, &id).await;
                            }
                        } else {
                            self.set_generic_message(
                                "Error creating playlist",
                                &format!("Failed to create playlist {}.", name),
                            );
                        }
                    }
                    PopupCommand::Cancel => {
                        self.close_popup();
                    }
                    _ => {}
                }
                true
            }
            _ => false,
        }
    }

    pub async fn request_popup(&mut self, global: bool) {
        self.popup.global = global;

        if self.state.active_section == ActiveSection::Popup {
            self.close_popup();
        } else {
            if !global && self.state.active_section == ActiveSection::Queue {
                if self.client.is_some() {
                    open_queue_track_popup(&mut self.state, &mut self.popup);
                }
            } else {
                self.state.last_section = self.state.active_section;
                self.state.active_section = ActiveSection::Popup;
                self.popup.current_menu = None;
                // a fresh list, not the last popup's scroll
                self.popup.selected = ListState::default();
            }
        }
    }

    /// Create popup based on the current selected tab and section
    ///
    pub fn create_popup(&mut self, frame: &mut Frame) -> Option<()> {
        if self.state.active_section != ActiveSection::Popup {
            return None;
        }

        if self.popup.global {
            if self.popup.current_menu.is_none() {
                self.popup.current_menu = Some(PopupMenu::GlobalRoot {
                    track_based_art: self.preferences.track_based_art,
                    player_layout: self.preferences.player_layout(),
                    downloading: self.download_item.is_some(),
                    sleep_timer_enabled: self.sleep_timer.is_some(),
                    incognito: self.incognito,
                });
                self.popup.selected.select_first();
            }
            self.render_popup(frame);
            return Some(());
        }

        if self.state.last_section == ActiveSection::Queue {
            if self.popup.current_menu.is_none() {
                self.close_popup();
                return None;
            }
            self.render_popup(frame);
            return Some(());
        }

        match self.state.active_tab {
            ActiveTab::Library => match self.state.last_section {
                ActiveSection::Tracks => {
                    let id = self.selected_id(Selectable::Track);
                    let track = self.tracks.iter().find(|t| t.id == id)?.clone();
                    if self.popup.current_menu.is_none() {
                        self.popup.current_menu = Some(PopupMenu::TrackRoot {
                            track,
                            transcoding: self.transcoding.enabled,
                            now_playing_name: self
                                .state
                                .queue
                                .get(self.state.current_playback_state.current_index)
                                .map(|s| s.name.clone()),
                            album_covers: self.preferences.album_covers,
                            album_cover_rows: self.preferences.album_cover_rows,
                            album_dividers: self.preferences.album_dividers,
                            album_header_background: self.preferences.album_header_background,
                        });
                        self.popup.selected.select_first();
                    }
                }
                ActiveSection::List => {
                    if self.popup.current_menu.is_none() {
                        let artists = self.selected_id(Selectable::Artist);
                        let artist = self.artists.iter().find(|a| a.id == artists)?.clone();
                        self.popup.current_menu = Some(PopupMenu::ArtistRoot {
                            artist: artist.clone(),
                            playing_artists: self
                                .state
                                .queue
                                .get(self.state.current_playback_state.current_index)
                                .map(|s| s.album_artists.clone()),
                        });
                        self.popup.selected.select_first();
                    }
                }
                _ => {
                    self.close_popup();
                }
            },
            ActiveTab::Albums => match self.state.last_section {
                ActiveSection::List => {
                    if self.popup.current_menu.is_none() {
                        let id = self.selected_id(Selectable::Album);
                        let row = self.albums.iter().find(|a| a.id == id)?.clone();
                        self.popup.current_menu = Some(if crate::album_groups::is_group_row(&id) {
                            PopupMenu::AlbumGroupRoot { row_id: row.id, name: row.name }
                        } else {
                            PopupMenu::AlbumsRoot { album: row }
                        });
                        self.popup.selected.select_first();
                    }
                }
                ActiveSection::Tracks => {
                    let id = self.selected_id(Selectable::AlbumTrack);
                    if self.popup.current_menu.is_none() {
                        let track = self.album_tracks.iter().find(|t| t.id == id)?;
                        self.popup.current_menu = Some(PopupMenu::AlbumTrackRoot {
                            track_id: id.clone(),
                            track_name: track.name.clone(),
                            disliked: track.disliked,
                            transcoding: self.transcoding.enabled,
                            now_playing_name: self
                                .state
                                .queue
                                .get(self.state.current_playback_state.current_index)
                                .map(|s| s.name.clone()),
                        });
                        self.popup.selected.select_first();
                    }
                }
                _ => {
                    self.close_popup();
                }
            },
            ActiveTab::Playlists => match self.state.last_section {
                ActiveSection::List => {
                    if self.popup.current_menu.is_none() {
                        let id = self.selected_id(Selectable::Playlist);
                        let playlist = self.playlists.iter().find(|p| p.id == id)?.clone();
                        self.popup.current_menu =
                            Some(PopupMenu::PlaylistRoot { playlist_name: playlist.name });
                        self.popup.selected.select_first();
                    }
                }
                ActiveSection::Tracks => {
                    let id = self.selected_id(Selectable::PlaylistTrack);
                    if self.popup.current_menu.is_none() {
                        let track = self.playlist_tracks.iter().find(|t| t.id == id)?;
                        self.popup.current_menu = Some(PopupMenu::PlaylistTracksRoot {
                            track: track.clone(),
                            transcoding: self.transcoding.enabled,
                        });
                        self.popup.selected.select_first();
                    }
                }
                _ => {
                    self.close_popup();
                }
            },
            _ => {
                self.close_popup();
            }
        }

        self.render_popup(frame);

        Some(())
    }

    /// This function decides which popup to draw based on state alone
    ///
    fn render_popup(&mut self, frame: &mut Frame) -> Option<()> {
        // Resolved up front: the menu below is borrowed mutably for the rest of the function.
        let cursor =
            if self.popup.editing { self.symbols.editing.clone() } else { self.selector() };
        let accent = self.pane_accent(true);
        let popup_block = self.pane_block(true).style(
            Style::default()
                .bg(self.theme.resolve_opt(&self.theme.background).unwrap_or(Color::Reset)),
        );
        let visible: Vec<PopupAction> = self
            .popup
            .current_menu
            .as_ref()
            .map(|menu| self.visible_options(menu))
            .unwrap_or_default();
        let title =
            self.popup.current_menu.as_ref().map(|menu| self.popup_title(menu)).unwrap_or_default();
        // Nothing applicable would otherwise hold the Popup section open with nothing drawn.
        // close_popup restores the previous section, so create_popup won't rebuild it next frame.
        if self.popup.current_menu.is_some() && visible.is_empty() {
            self.close_popup();
            return None;
        }
        if self.popup.current_menu.is_some() {
            let area = frame.area();
            let options = visible;

            let refs = search_ranked_refs(&options, &self.popup_search_term, true);
            self.popup.displayed_options = refs
                .iter()
                .filter_map(|action| {
                    options.iter().find(|o| o.id() == action.id()).cloned() // store owned versions
                })
                .collect();

            let on_heading = self.popup.selected.selected().filter(|row| {
                self.popup.displayed_options.get(*row).is_some_and(|o| o.has(HEADING))
            });
            if let Some(row) =
                on_heading.and_then(|row| selectable_row(&self.popup.displayed_options, row, true))
            {
                self.popup.selected.select(Some(row));
            }

            // sized to the widest row of the whole menu, so filtering doesn't make it jump;
            // the title and search line count too since they sit in the border
            let cursor_width = Line::from(cursor.as_str()).width();
            let search_width =
                "Searching: ".len() + Line::from(self.popup_search_term.as_str()).width();
            let mark_col = options.iter().map(|o| Line::from(o.mark).width()).max().unwrap_or(0);
            let trail_col =
                options.iter().map(|o| Line::from(o.trail.as_str()).width()).max().unwrap_or(0);
            let gap = usize::from(mark_col > 0 && trail_col > 0);
            let tail = mark_col + gap + trail_col;
            // a space before the columns and one after
            let tail = if tail > 0 { tail + 2 } else { 0 };
            let content = options
                .iter()
                .map(|o| Line::from(o.label.as_str()).width() + cursor_width + tail)
                .chain([Line::from(title.as_str()).width() + 2, search_width])
                .max()
                .unwrap_or(0) as u16;
            let max_width = if self.layout_mode.is_vertical(area.width, self.vertical_threshold) {
                area.width
            } else {
                area.width.saturating_mul(4) / 5
            };
            // the old 30% of the screen, kept within sane bounds, and wider only if a row needs it
            // (+4: borders, plus some air on the right)
            let base = (area.width * 3 / 10).clamp(44, 60);
            let width = base.max(content + 4).min(max_width);
            let height = (options.len() as u16 + 2).min(area.height);
            let [popup_area] = Layout::horizontal([Constraint::Length(width)])
                .flex(Flex::Center)
                .areas(Rect { height, ..area });
            // tall popups get a scrollbar in their last column, as do ones that overflow
            let scrolls = options.len() > POPUP_SCROLLBAR_ROWS
                || self.popup.displayed_options.len() > height.saturating_sub(2) as usize;
            let label_width =
                (width as usize).saturating_sub(2 + cursor_width + usize::from(scrolls));

            let items = self
                .popup
                .displayed_options
                .iter()
                .map(|action| {
                    let style = if action.has(HEADING) {
                        Style::default()
                            .fg(self.theme.resolve(&self.theme.album_header_foreground))
                            .bold()
                    } else {
                        action.style
                    };
                    // underline the matching search subsequence ranges
                    let mut item = Text::default();
                    let matches = find_all_subsequences(&self.popup_search_term, &action.label);
                    for span in crate::ui::highlight_matches(&action.label, &matches, style) {
                        item.push_span(span);
                    }
                    let name_width = label_width.saturating_sub(tail);
                    let mut item = Self::ellipsize(item, name_width);
                    if !action.mark.is_empty() || !action.trail.is_empty() {
                        let pad = |text: &str, col: usize| {
                            " ".repeat(col.saturating_sub(Line::from(text).width()))
                        };
                        let fill = name_width.saturating_sub(item.width()) + 1;
                        item.push_span(Span::raw(" ".repeat(fill)));
                        item.push_span(Span::raw(pad(action.mark, mark_col)));
                        item.push_span(Span::styled(
                            action.mark,
                            Style::default().fg(self.theme.primary_color).bold(),
                        ));
                        item.push_span(Span::raw(" ".repeat(gap)));
                        item.push_span(Span::raw(pad(&action.trail, trail_col)));
                        item.push_span(Span::styled(
                            action.trail.clone(),
                            Style::default().fg(self.theme.resolve(&self.theme.foreground_dim)),
                        ));
                    }
                    let row = ListItem::new(item);
                    match self.theme.resolve_opt(&self.theme.album_header_background) {
                        Some(bg) if action.has(HEADING) => row.style(Style::default().bg(bg)),
                        _ => row,
                    }
                })
                .collect::<Vec<ListItem>>();

            let list = List::new(items)
                .block(
                    popup_block.title(Line::from(title).fg(accent)).title_bottom(
                        (if self.locally_searching {
                            Line::from(format!("Searching: {}", self.popup_search_term))
                        } else if !self.popup_search_term.is_empty() {
                            Line::from(format!("Matching: {}", self.popup_search_term))
                        } else {
                            Line::from("")
                        })
                        .fg(accent),
                    ),
                )
                .highlight_style(
                    Style::default()
                        .bg(if self.popup.editing {
                            self.theme.primary_color
                        } else {
                            self.theme.resolve(&self.theme.selected_active_background)
                        })
                        .fg(self.theme.resolve(&self.theme.selected_active_foreground))
                        .bold(),
                )
                .style(Style::default().fg(self.theme.resolve(&self.theme.foreground)))
                .highlight_symbol(cursor);

            frame.render_widget(Clear, popup_area); // clears the background

            frame.render_stateful_widget(list, popup_area, &mut self.popup.selected);
            let (offset, len) = (self.popup.selected.offset(), self.popup.displayed_options.len());
            self.hit_list(popup_area, crate::mouse::Target::Popup, 0, offset, len);
            if scrolls {
                let mut scroll = ScrollbarState::new(self.popup.displayed_options.len())
                    .position(self.popup.selected.selected().unwrap_or(0));
                crate::ui::render_scrollbar(frame, popup_area, &mut scroll, &self.theme);
            }
        }

        Some(())
    }
}
