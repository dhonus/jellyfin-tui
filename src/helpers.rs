use crate::client::{DiscographySong, ProgressReportInternal};
use crate::tui::RadioMode;
use crate::{
    client::{Album, Artist, Playlist},
    keyboard::{ActiveSection, ActiveTab, SearchSection},
    popup::PopupMenu,
    tui::{Filter, MpvPlaybackState, Repeat, Song, Sort},
};
use chrono::DateTime;
use dirs::data_dir;
use ratatui::widgets::{ListState, ScrollbarState, TableState};
use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::{BufWriter, Write};
use tokio::process::Command;
use unicode_segmentation::UnicodeSegmentation;
use unicode_truncate::UnicodeTruncateStr;

/// A cancellable background fetch. `generation` tags each request so stale results
/// can be dropped; `task` lets us abort the one in flight.
#[derive(Default)]
pub struct AsyncLoad {
    pub loading: bool,
    pub generation: u64,
    pub task: Option<tokio::task::JoinHandle<()>>,
}

impl AsyncLoad {
    /// Cancel any running fetch and return a fresh generation for the new one.
    pub fn begin(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        if let Some(task) = self.task.take() {
            task.abort();
        }
        self.loading = false;
        self.generation
    }
}

fn log_at(
    level: log::Level,
    loc: &std::panic::Location<'_>,
    context: &str,
    e: &dyn std::fmt::Display,
) {
    let module =
        std::path::Path::new(loc.file()).file_stem().and_then(|s| s.to_str()).unwrap_or("?");
    log::logger().log(
        &log::Record::builder()
            .args(format_args!("{context}: {e}"))
            .level(level)
            .target(module)
            .module_path(Some(module))
            .file(Some(loc.file()))
            .line(Some(loc.line()))
            .build(),
    );
}

pub trait LogErr<T, E> {
    #[track_caller]
    fn log_err(self, context: &str) -> Self;
    #[track_caller]
    fn log_warn(self, context: &str) -> Self;
    #[track_caller]
    fn log_dbg(self, context: &str) -> Self;
}

impl<T, E: std::fmt::Display> LogErr<T, E> for Result<T, E> {
    #[track_caller]
    fn log_err(self, context: &str) -> Self {
        if let Err(ref e) = self {
            log_at(log::Level::Error, std::panic::Location::caller(), context, e);
        }
        self
    }
    #[track_caller]
    fn log_warn(self, context: &str) -> Self {
        if let Err(ref e) = self {
            log_at(log::Level::Warn, std::panic::Location::caller(), context, e);
        }
        self
    }
    #[track_caller]
    fn log_dbg(self, context: &str) -> Self {
        if let Err(ref e) = self {
            log_at(log::Level::Debug, std::panic::Location::caller(), context, e);
        }
        self
    }
}

/// Used because paths can contain spaces and other characters that need to be normalized.
pub fn normalize_mpvsafe_url(raw: &str) -> Result<String, String> {
    if raw.starts_with("http://") || raw.starts_with("https://") {
        Ok(raw.to_string())
    } else {
        std::path::Path::new(raw)
            .canonicalize()
            .map_err(|e| format!("Failed to resolve path '{}': {:?}", raw, e))
            .and_then(|path| {
                url::Url::from_file_path(&path)
                    .map_err(|_| format!("Invalid file path: {}", path.display()))
                    .map(|url| url.to_string())
            })
    }
}

pub async fn run_shell_command(cmd: &String) {
    if let Err(e) = Command::new("sh").arg("-c").arg(cmd).spawn() {
        log::error!("Failed to run shell command '{}': {:#?}", cmd, e);
    }
}

/// Greedy word wrap measured in terminal columns rather than bytes, so accented,
/// Cyrillic and CJK lyrics break where they actually reach the edge of the pane.
pub fn wrap_to_width(text: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return vec![text.to_string()];
    }
    let mut lines: Vec<String> = Vec::new();
    let mut line = String::new();
    let mut line_width = 0;
    for mut word in text.split_whitespace() {
        let mut word_width = ratatui::text::Span::raw(word).width();
        if line_width > 0 && line_width + 1 + word_width > width {
            lines.push(std::mem::take(&mut line));
            line_width = 0;
        }
        // break words wider than the pane, e.g. CJK lyrics with no spaces
        while word_width > width {
            let (head, head_width) = word.unicode_truncate(width);
            if head.is_empty() {
                break; // too narrow for even one grapheme
            }
            line.push_str(head);
            lines.push(std::mem::take(&mut line));
            word = &word[head.len()..];
            word_width -= head_width;
        }
        if line_width > 0 {
            line.push(' ');
            line_width += 1;
        }
        line.push_str(word);
        line_width += word_width;
    }
    if !line.is_empty() || lines.is_empty() {
        lines.push(line);
    }
    lines
}

/// The one duration format used across the whole app: `m:ss`, growing to
/// `h:mm:ss` only once the duration actually reaches an hour.
pub fn format_seconds(total_seconds: u64) -> String {
    let hours = total_seconds / 3600;
    let minutes = (total_seconds % 3600) / 60;
    let seconds = total_seconds % 60;
    if hours > 0 {
        format!("{}:{:02}:{:02}", hours, minutes, seconds)
    } else {
        format!("{}:{:02}", minutes, seconds)
    }
}

/// Same, for jellyfin's 100ns ticks.
pub fn format_ticks(ticks: u64) -> String {
    format_seconds(ticks / 10_000_000)
}

pub fn format_release_date(s: &str) -> Option<String> {
    DateTime::parse_from_rfc3339(s).ok().map(|dt| dt.format(" (%-d %b %Y)").to_string())
}

/// Digits in `n`, 0 for 0.
pub fn figure_width(n: u64) -> usize {
    n.checked_ilog10().map_or(0, |d| d as usize + 1)
}

/// "a, b, c", or "a, b, c +2 more" past three names.
pub fn summarize_names(names: &[String]) -> String {
    const MAX: usize = 3;
    if names.len() <= MAX {
        return names.join(", ");
    }
    format!("{} +{} more", names[..MAX].join(", "), names.len() - MAX)
}

/// Select-mode key for a playlist track: position + media id (position changes on every sync;
/// `PlaylistItemId` collides for duplicates).
pub fn playlist_track_key(track: &DiscographySong) -> String {
    format!("pl:{}:{}", track.playlist_position, track.id)
}

/// Media ids of the playlist tracks marked in `select`, in playlist order (keys are positions;
/// resolve through the list).
pub fn selected_playlist_media_ids(
    tracks: &[DiscographySong],
    select: &crate::select::SelectMode,
) -> Vec<String> {
    if !select.is_active_in(crate::select::SelectPane::Playlist) {
        return vec![];
    }
    tracks
        .iter()
        .filter(|t| select.is_selected(&playlist_track_key(t)))
        .map(|t| t.id.clone())
        .collect()
}

/// Entries the playlist gained between two snapshots, plus the requested tracks the server
/// dropped (already present, or repeated in one request). Jellyfin returns success either way,
/// so the snapshots around the POST are the only proof of what landed.
pub fn playlist_add_diff(
    before: &[String],
    after: &[String],
    requested: &[String],
) -> (Vec<String>, Vec<String>) {
    let mut held: HashMap<&str, usize> = HashMap::new();
    for id in before {
        *held.entry(id.as_str()).or_insert(0) += 1;
    }

    // entries past the before snapshot are what the request gained
    let mut added = Vec::new();
    for id in after {
        match held.get_mut(id.as_str()) {
            Some(n) if *n > 0 => *n -= 1,
            _ => added.push(id.clone()),
        }
    }

    // requested tracks that gained no entry were dropped by the server
    let mut gained: HashMap<&str, usize> = HashMap::new();
    for id in &added {
        *gained.entry(id.as_str()).or_insert(0) += 1;
    }
    let mut skipped = Vec::new();
    for id in requested {
        match gained.get_mut(id.as_str()) {
            Some(n) if *n > 0 => *n -= 1,
            _ => skipped.push(id.clone()),
        }
    }

    (added, skipped)
}

/// Timestamp for something we just created locally, in the shape Jellyfin uses for DateCreated.
///
/// The sorts only ever compare this as a plain string, so any ISO-8601 spelling orders correctly
/// against the server's. Built without a chrono format string on purpose: an unsupported
/// specifier (`%.7f`, say) makes chrono's `Display` return `Err`, and `to_string()` turns that
/// into a panic rather than a bad string.
pub fn iso8601_now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true)
}

/// This struct should contain all the values that should **PERSIST** when the app is closed and reopened.
/// This is PER SERVER, so if you have multiple servers, each will have its own state.
///
#[derive(Default, serde::Serialize, serde::Deserialize)]
pub struct State {
    // (URL, Title, Artist, Album)
    #[serde(default)]
    pub queue: Vec<Song>,
    // Music - active section (Artists, Tracks, Queue)
    #[serde(default)]
    pub active_section: ActiveSection, // current active section (Artists, Tracks, Queue)
    #[serde(default)]
    pub last_section: ActiveSection, // last active section
    // Search - active section (Artists, Albums, Tracks)
    #[serde(default)]
    pub search_section: SearchSection, // current active section (Artists, Albums, Tracks)

    // active tab (Music, Search)
    #[serde(default)]
    pub active_tab: ActiveTab,
    #[serde(default)]
    pub current_artist: Artist,
    #[serde(default)]
    pub current_album: Album,
    #[serde(default)]
    pub current_playlist: Playlist,

    // ratatui list indexes
    #[serde(default)]
    pub selected_artist: TableState,
    #[serde(default)]
    pub selected_track: TableState,
    #[serde(default)]
    pub selected_album: TableState,
    #[serde(default)]
    pub selected_album_track: TableState,
    #[serde(default)]
    pub selected_playlist_track: TableState,
    #[serde(default)]
    pub selected_playlist: TableState,
    #[serde(default)]
    pub artists_scroll_state: ScrollbarState,
    #[serde(default)]
    pub tracks_scroll_state: ScrollbarState,
    #[serde(default)]
    pub albums_scroll_state: ScrollbarState,
    #[serde(default)]
    pub album_tracks_scroll_state: ScrollbarState,
    #[serde(default)]
    pub playlists_scroll_state: ScrollbarState,
    #[serde(default)]
    pub playlist_tracks_scroll_state: ScrollbarState,
    #[serde(default)]
    pub help_scroll_state: ScrollbarState,
    #[serde(default)]
    pub selected_queue_item: ListState,
    #[serde(default)]
    pub selected_queue_item_manual_override: bool,
    #[serde(default)]
    pub selected_lyric: ListState,
    #[serde(default)]
    pub selected_lyric_manual_override: bool,
    #[serde(default)]
    pub current_lyric: usize,
    #[serde(default)]
    pub selected_search_artist: ListState,
    #[serde(default)]
    pub selected_search_album: ListState,
    #[serde(default)]
    pub selected_search_track: ListState,

    #[serde(default)]
    pub artists_search_term: String,
    #[serde(default)]
    pub albums_search_term: String,
    #[serde(default)]
    pub album_tracks_search_term: String,
    #[serde(default)]
    pub tracks_search_term: String,
    #[serde(default)]
    pub playlist_tracks_search_term: String,
    #[serde(default)]
    pub playlists_search_term: String,

    // scrollbars for search results
    #[serde(default)]
    pub search_artist_scroll_state: ScrollbarState,
    #[serde(default)]
    pub search_album_scroll_state: ScrollbarState,
    #[serde(default)]
    pub search_track_scroll_state: ScrollbarState,

    #[serde(default)]
    pub shuffle: bool,

    #[serde(default)]
    pub current_playback_state: MpvPlaybackState,

    #[serde(skip)]
    pub last_reported: Option<ProgressReportInternal>,

    /// Restored in preference to `selected_track`'s row index, which only means anything alongside
    /// the search term and collapse state it was recorded under.
    #[serde(default)]
    pub selected_track_id: String,

    #[serde(default)]
    pub album_view: crate::album_groups::AlbumView,
    #[serde(default)]
    pub album_facet: Option<crate::album_groups::AlbumFacet>,
}

impl State {
    pub fn new() -> State {
        Self::default()
    }

    /// Save the current state to a file. We keep separate files for offline and online states.
    ///
    pub fn save(
        &self,
        server_id: &String,
        offline: bool,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let data_dir = data_dir().unwrap();
        let states_dir = data_dir.join("jellyfin-tui").join("states");

        let filename = if offline {
            format!("offline_{}.json", server_id)
        } else {
            format!("{}.json", server_id)
        };

        let final_path = states_dir.join(&filename);
        let tmp_path = states_dir.join(format!("{}.tmp", filename));

        {
            let file =
                OpenOptions::new().create(true).write(true).truncate(true).open(&tmp_path)?;
            let mut writer = BufWriter::new(file);
            serde_json::to_writer(&mut writer, &self)?;
            writer.flush()?;
        }
        std::fs::rename(&tmp_path, &final_path)?;

        Ok(())
    }

    /// Load the state from a file. We keep separate files for offline and online states.
    ///
    pub fn load(server_id: &String, is_offline: bool) -> Result<State, Box<dyn std::error::Error>> {
        let data_dir = data_dir().unwrap();
        let states_dir = data_dir.join("jellyfin-tui").join("states");
        match OpenOptions::new().read(true).open(states_dir.join(if is_offline {
            format!("offline_{}.json", server_id)
        } else {
            format!("{}.json", server_id)
        })) {
            Ok(file) => {
                let state: State = serde_json::from_reader(file)?;
                Ok(state)
            }
            Err(_) => Ok(State::new()),
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Symbols {
    pub favorite: String,
    pub shuffle: String,
    pub play: String,
    pub pause: String,
    pub sleep: String,
    pub downloaded: String,
    pub queued: String,
    pub lyrics: String,
    /// The list cursor, drawn left of the selected row.
    pub selector: String,
    /// Replaces the cursor on a popup row being edited in place.
    pub editing: String,
    pub spinner: String,
    pub separator: String,
    /// Between the bits of one line: stream details, album and year, tabs.
    pub dot: String,
    /// The player's progress rail, filled and unfilled part. Single-width each.
    pub progress_filled: String,
    pub progress_unfilled: String,
    pub disc: String,
    /// Multi-select markers in popups (select libraries, shuffle filters).
    pub checked: String,
    pub unchecked: String,
    /// Single-choice and on/off markers in popups (album collapsing, album covers).
    pub radio_on: String,
    pub radio_off: String,
}

impl Default for Symbols {
    fn default() -> Self {
        Self {
            favorite: "♥".into(),
            shuffle: "⤮".into(),
            play: "►".into(),
            pause: "⏸︎".into(),
            sleep: "⏾".into(),
            downloaded: "⇊".into(),
            queued: "◴".into(),
            lyrics: "♪".into(),
            selector: ">>".into(),
            editing: "E:".into(),
            spinner: "◰◳◲◱".into(),
            separator: "›".into(),
            dot: "·".into(),
            progress_filled: "─".into(),
            progress_unfilled: "─".into(),
            disc: "○".into(),
            checked: "☑".into(),
            unchecked: "☐".into(),
            radio_on: "●".into(),
            radio_off: "○".into(),
        }
    }
}

impl Symbols {
    /// Never empty: the spinner is indexed modulo its length.
    pub fn spinner_stages(&self) -> Vec<String> {
        let spinner =
            if self.spinner.is_empty() { Self::default().spinner } else { self.spinner.clone() };
        spinner.graphemes(true).map(String::from).collect()
    }
}

/// How the player lays itself out. Large artwork is one of its states, not a separate setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlayerLayout {
    LargeCover,
    Medium,
    #[default]
    Compact,
}

impl PlayerLayout {
    /// The strip's height, borders included. What's inside it is what the cover can be.
    pub fn height(self) -> u16 {
        match self {
            Self::LargeCover => 5,
            Self::Medium => 8,
            Self::Compact => 6,
        }
    }

    pub fn large_cover(self) -> bool {
        matches!(self, Self::LargeCover)
    }

    /// Vertical mode has no left pane to put a large cover in.
    pub fn in_strip(self) -> Self {
        match self {
            Self::LargeCover => Self::Medium,
            other => other,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::LargeCover => "large cover art",
            Self::Medium => "medium",
            Self::Compact => "compact",
        }
    }
}

/// How albums are collapsed when an artist is opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlbumCollapseMode {
    #[default]
    Expanded,
    Collapsed,
    /// Collapse only once the artist has more than `album_collapse_cutoff` albums.
    Auto,
}

/// This one is similar, but it's preferences independent of the server. Applies to ALL servers.
///
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Preferences {
    // repeat mode
    #[serde(default)]
    pub repeat: Repeat,
    /// Kept in step with `player_layout`, the source of truth, for versions reading it direct.
    #[serde(default)]
    pub large_art: bool,

    #[serde(default, rename = "prefer_track_art")]
    pub track_based_art: bool,

    #[serde(default)]
    player_layout: Option<PlayerLayout>,

    /// Crop the large cover to whole cells instead of leaving the remainder blank.
    #[serde(default = "Preferences::default_crop_cover")]
    pub crop_cover: bool,

    /// Album covers beside the discography.
    #[serde(default)]
    pub album_covers: bool,
    #[serde(default = "Preferences::default_album_cover_rows")]
    pub album_cover_rows: u16,

    /// A rule from each album header's title out to its duration.
    #[serde(default = "Preferences::default_album_dividers")]
    pub album_dividers: bool,

    #[serde(default)]
    pub transcoding: bool,

    #[serde(default)]
    pub artist_filter: Filter,
    #[serde(default)]
    pub artist_sort: Sort,
    #[serde(default)]
    pub album_filter: Filter,
    #[serde(default)]
    pub album_sort: Sort,
    #[serde(default)]
    pub playlist_filter: Filter,
    #[serde(default)]
    pub playlist_sort: Sort,
    #[serde(default = "Preferences::default_discography_track_sort")]
    pub tracks_sort: Sort,

    #[serde(default)]
    pub preferred_global_shuffle: Option<PopupMenu>,

    #[serde(default = "Preferences::default_theme")]
    pub theme: String,

    // (List, Tracks, Lyrics+Queue) width percentages for the horizontal layout, as they come out
    // in a REFERENCE_WIDTH wide terminal - see horizontal_pane_widths. Must add up to 100.
    #[serde(
        default = "Preferences::default_horizontal_pane_ratios",
        alias = "constraint_width_percentages_music"
    )]
    pub horizontal_pane_ratios: (u16, u16, u16),

    // (List, Tracks, Queue) height percentages for the vertical layout. Must add up to 100.
    #[serde(default = "Preferences::default_vertical_pane_ratios")]
    pub vertical_pane_ratios: (u16, u16, u16),

    #[serde(default = "Preferences::default_instant_playlist_size")]
    pub instant_playlist_size: usize,
    #[serde(default)]
    pub radio_mode: RadioMode,

    // runtime assigned server_id
    #[serde(skip)]
    #[serde(default)]
    server_id: String,

    #[serde(default = "Preferences::default_sleep_timer_minutes")]
    pub preferred_sleep_timer_minutes: u64,

    #[serde(default)]
    pub album_collapse_mode: AlbumCollapseMode,
    #[serde(default = "Preferences::default_album_collapse_cutoff")]
    pub album_collapse_cutoff: usize,

    #[serde(default = "crate::album_groups::GroupSort::most_albums")]
    pub genre_sort: crate::album_groups::GroupSort,
    #[serde(default)]
    pub year_sort: crate::album_groups::GroupSort,
    // retires the album views tip
    #[serde(default)]
    pub album_views_discovered: bool,
}

const MIN_WIDTH: u16 = 10;
/// Terminal width at which the horizontal pane ratios are literal percentages.
const REFERENCE_WIDTH: f32 = 200.0;
/// How fast the ratios flatten as the terminal narrows: the exponent they are raised to drops by
/// this much every time the width shrinks by a factor of e. Has to stay under 1 / ln(80 / 10),
/// the widest spread MIN_WIDTH allows, or the smallest pane would shrink as the terminal grows.
const WIDTH_CURVE: f32 = 0.45;
const MIN_EXPONENT: f32 = 0.5;
const MAX_EXPONENT: f32 = 1.25;
impl Preferences {
    /// Files written before this was one setting only carry `large_art`.
    pub fn player_layout(&self) -> PlayerLayout {
        self.player_layout.unwrap_or(if self.large_art {
            PlayerLayout::LargeCover
        } else {
            PlayerLayout::default()
        })
    }

    pub fn set_player_layout(&mut self, layout: PlayerLayout) {
        self.player_layout = Some(layout);
        self.large_art = layout.large_cover();
    }

    pub fn new(server_id: String) -> Preferences {
        Self {
            repeat: Repeat::All,
            large_art: false,
            player_layout: None,
            crop_cover: Self::default_crop_cover(),
            album_covers: false,
            album_cover_rows: Self::default_album_cover_rows(),
            album_dividers: Self::default_album_dividers(),
            track_based_art: false,

            transcoding: false,

            artist_filter: Filter::default(),
            artist_sort: Sort::default(),
            album_filter: Filter::default(),
            album_sort: Sort::default(),
            playlist_filter: Filter::default(),
            playlist_sort: Sort::default(),
            tracks_sort: Self::default_discography_track_sort(),

            preferred_global_shuffle: Some(PopupMenu::GlobalShuffle(
                crate::popup::ShuffleConfig::default(),
            )),

            theme: Self::default_theme(),

            horizontal_pane_ratios: Self::default_horizontal_pane_ratios(),
            vertical_pane_ratios: Self::default_vertical_pane_ratios(),

            instant_playlist_size: Self::default_instant_playlist_size(),
            radio_mode: RadioMode::default(),

            server_id,

            preferred_sleep_timer_minutes: Self::default_sleep_timer_minutes(),

            album_collapse_mode: AlbumCollapseMode::default(),
            album_collapse_cutoff: Self::default_album_collapse_cutoff(),

            genre_sort: crate::album_groups::GroupSort::most_albums(),
            year_sort: crate::album_groups::GroupSort::default(),
            album_views_discovered: false,
        }
    }

    pub fn default_horizontal_pane_ratios() -> (u16, u16, u16) {
        (20, 60, 20)
    }

    pub fn default_vertical_pane_ratios() -> (u16, u16, u16) {
        (30, 45, 25)
    }

    fn default_crop_cover() -> bool {
        true
    }

    fn default_album_dividers() -> bool {
        true
    }

    pub const ALBUM_COVER_ROWS: std::ops::RangeInclusive<u16> = 3..=5;

    fn default_album_cover_rows() -> u16 {
        4
    }

    fn default_theme() -> String {
        "Dark".to_string()
    }

    pub fn default_discography_track_sort() -> Sort {
        Sort::Descending
    }

    pub fn default_instant_playlist_size() -> usize {
        100
    }

    fn default_sleep_timer_minutes() -> u64 {
        30
    }

    pub fn default_album_collapse_cutoff() -> usize {
        5
    }

    /// Column widths of the (List, Tracks, Lyrics+Queue) panes in a `width` wide terminal.
    ///
    /// The stored ratios are literal percentages only at `REFERENCE_WIDTH`. A plain percentage
    /// that reads well full screen is a sliver in a small window, so each ratio is raised to an
    /// exponent that follows the log of the width: below the reference the split flattens toward
    /// even thirds, above it the larger panes take more of the extra room. The order of the panes
    /// never changes, and a small pane ends up about as many columns wide in any window.
    pub(crate) fn horizontal_pane_widths(&self, width: u16) -> [u16; 3] {
        let (a, b, c) = self.horizontal_pane_ratios;
        let exponent = (1.0 + WIDTH_CURVE * (f32::from(width.max(1)) / REFERENCE_WIDTH).ln())
            .clamp(MIN_EXPONENT, MAX_EXPONENT);
        let weights = [a, b, c].map(|ratio| f32::from(ratio.max(1)).powf(exponent));
        let total: f32 = weights.iter().sum();

        let exact = weights.map(|weight| weight / total * f32::from(width));
        let mut widths = exact.map(|cells| cells as u16);
        // hand the columns lost to rounding down to the panes that lost the most
        let mut by_remainder = [0, 1, 2];
        by_remainder.sort_by(|&i, &j| exact[j].fract().total_cmp(&exact[i].fract()));
        let leftover = width.saturating_sub(widths.iter().sum());
        for &i in by_remainder.iter().take(leftover as usize) {
            widths[i] += 1;
        }
        widths
    }

    /// Grows or shrinks the active pane at the cost of its neighbour. `width` is the terminal
    /// width: side by side, one ratio point can be less than a column, so this keeps stepping
    /// until the panes actually move.
    pub(crate) fn widen_current_pane(
        &mut self,
        active_section: &ActiveSection,
        up: bool,
        is_vertical: bool,
        width: u16,
    ) {
        // In vertical mode the lyrics slot is fixed-height, so resizing from
        // the Lyrics pane would silently shift unrelated panes — skip it.
        if is_vertical && matches!(active_section, ActiveSection::Lyrics) {
            return;
        }

        if is_vertical {
            Self::step_ratios(&mut self.vertical_pane_ratios, active_section, up);
            return;
        }

        let pane = match active_section {
            ActiveSection::List => 0,
            ActiveSection::Tracks => 1,
            _ => 2,
        };
        let before = self.horizontal_pane_widths(width)[pane];
        while Self::step_ratios(&mut self.horizontal_pane_ratios, active_section, up)
            && self.horizontal_pane_widths(width)[pane] == before
        {}
    }

    /// Moves one ratio point between the active pane and its neighbour. False once the pane
    /// giving up room is at its minimum.
    fn step_ratios(ratios: &mut (u16, u16, u16), active_section: &ActiveSection, up: bool) -> bool {
        let (a, b, c) = (&mut ratios.0, &mut ratios.1, &mut ratios.2);
        let (active, neighbour) = match active_section {
            ActiveSection::List => (a, b),
            ActiveSection::Tracks => (b, c),
            ActiveSection::Lyrics | ActiveSection::Queue => (c, a),
            _ => return false,
        };
        let (grows, shrinks) = if up { (active, neighbour) } else { (neighbour, active) };
        if *shrinks <= MIN_WIDTH {
            return false;
        }
        *grows += 1;
        *shrinks -= 1;

        Self::normalize(ratios);
        true
    }

    fn normalize(p: &mut (u16, u16, u16)) {
        let total = p.0 + p.1 + p.2;
        if total == 100 {
            return;
        }

        let excess = total as i16 - 100;
        let (i, max) =
            [p.0, p.1, p.2].iter().cloned().enumerate().max_by_key(|(_, v)| *v).unwrap_or((0, 100));

        match i {
            0 => p.0 = (max as i16 - excess).clamp(MIN_WIDTH as i16, 100) as u16,
            1 => p.1 = (max as i16 - excess).clamp(MIN_WIDTH as i16, 100) as u16,
            2 => p.2 = (max as i16 - excess).clamp(MIN_WIDTH as i16, 100) as u16,
            _ => {}
        }
    }

    /// Save the current state to a file. We keep separate files for offline and online states.
    ///
    pub fn save(&self) -> Result<(), Box<dyn std::error::Error>> {
        let data_dir = data_dir().unwrap();
        let preferences_dir = data_dir.join("jellyfin-tui").join("preferences");
        match OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .append(false)
            .open(preferences_dir.join(format!("{}.json", self.server_id)))
        {
            Ok(file) => {
                let mut writer = BufWriter::new(file);
                serde_json::to_writer(&mut writer, &self)?;
                writer.flush()?;
            }
            Err(_) => {
                return Err("Could not open state file".into());
            }
        }
        Ok(())
    }

    /// Load the state from a file. We keep separate files for offline and online states.
    ///
    pub fn load(server_id: String) -> Result<Preferences, Box<dyn std::error::Error>> {
        let data_dir = data_dir().unwrap();
        let base_dir = data_dir.join("jellyfin-tui");
        let preferences_dir = base_dir.join("preferences");

        let new_path = preferences_dir.join(format!("{}.json", server_id));
        let old_path = base_dir.join("preferences.json");

        if let Ok(file) = OpenOptions::new().read(true).open(&new_path) {
            let mut prefs: Preferences = serde_json::from_reader(file)?;
            prefs.server_id = server_id.clone();
            return Ok(prefs);
        }

        // try old file. TODO: remove this step
        if let Ok(file) = OpenOptions::new().read(true).open(&old_path) {
            let mut prefs: Preferences = serde_json::from_reader(file)?;

            prefs.server_id = server_id.clone();

            prefs.save()?;

            let _ = std::fs::remove_file(old_path);

            return Ok(prefs);
        }

        Ok(Preferences::new(server_id))
    }
}

pub fn paragraph_jump(blank: &[bool], row: usize, forward: bool) -> Option<usize> {
    let n = blank.len();
    if row >= n {
        return None;
    }
    let start_of = |mut i: usize| {
        while i > 0 && !blank[i - 1] {
            i -= 1;
        }
        i
    };
    if forward {
        let mut i = row + 1;
        if !blank[row] {
            while i < n && !blank[i] {
                i += 1;
            }
        }
        while i < n && blank[i] {
            i += 1;
        }
        return (i < n).then_some(i);
    }
    if !blank[row] && start_of(row) < row {
        return Some(start_of(row));
    }
    let mut i = row;
    loop {
        if i == 0 {
            return None;
        }
        i -= 1;
        if !blank[i] {
            return Some(start_of(i));
        }
    }
}
