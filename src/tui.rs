/* --------------------------
The main struct of the program. Holds the state and main logic.
    - Gets created in main.rs and the run() function is called in the main loop.
Notable fields:
    - state = main persistent state object (gets deserialized and loaded when you reopen the app)
    - client = HTTP client (client.rs)
    - mpv_thread = MPV thread handle. We use MPV for audio playback.
    - controls = MPRIS controls. We use MPRIS for media controls.
-------------------------- */
use crate::album_groups::{self, AlbumView};
use crate::client::{
    Album, Artist, AuthError, AuthMethod, Client, DiscographySong, LibraryView, Lyric,
    NetworkQuality, Playlist, ProgressReport, ProgressReportInternal, QueueItem, RemoteCommand,
    TempDiscographyAlbum, Transcoding,
};
use crate::config::{AlbumColumn, LyricsVisibility};
use crate::database;
use crate::database::database::{
    Command, DownloadCommand, DownloadItem, JellyfinCommand, Status, UpdateCommand, UpdateStage,
};
use crate::database::extension::{
    get_album_tracks, get_albums_with_tracks, get_all_albums, get_all_artists, get_all_playlists,
    get_artists_with_tracks, get_discography, get_libraries, get_lyrics, get_playlist_tracks,
    get_playlists_with_tracks,
};
use crate::discography::DiscographyView;
use crate::help::{build_tab_labels, render_help_modal};
use crate::helpers::{AlbumCollapseMode, AsyncLoad, LogErr, Preferences, State, Symbols};
use crate::keyboard::{try_load_keymap, Action, ActiveSection, ActiveTab, Selectable};
use crate::mpv::MpvHandle;
use crate::popup::PopupState;
use crate::select::SelectMode;
use crate::text::search_ranked_indices;
use crate::themes::dialoguer::DialogTheme;
use crate::themes::theme::Theme;
use crate::{helpers, text};

/// A type alias for the terminal type used in this application
pub type Tui = Terminal<CrosstermBackend<Stdout>>;

/// Clear the screen without asking the terminal where the cursor is.
pub fn clear_terminal(terminal: &mut Tui) -> std::io::Result<()> {
    let size = terminal.size()?;
    terminal.resize(size.into())
}

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
use sqlx::{Pool, Sqlite};
use tokio::sync::mpsc;

use std::collections::{HashMap, HashSet};
use std::io::{Stdout, Write};

use media_controls::{MediaControlEvent, MediaControls};

use dirs::data_dir;
use std::path::PathBuf;
use std::str::FromStr;

use ratatui::{prelude::*, widgets::*, Frame, Terminal};

use ratatui_image::{
    picker::{Picker, ProtocolType},
    protocol::StatefulProtocol,
};

use std::time::Duration;

use rand::seq::SliceRandom;

use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

use crokey::{Combiner, KeyCombination};

use dialoguer::Select;
use discord_rich_presence::activity::StatusDisplayType;
use indexmap::IndexMap;
use std::sync::atomic::Ordering;
use std::{env, thread};
use tokio::time::Instant;

const SLEEP_TIMER_FADE_SECS: f64 = 20.0;
const LIBRARY_CHANGE_QUIET_SECS: u64 = 10;
const LIBRARY_SYNC_COOLDOWN_SECS: u64 = 5 * 60;
/// One step of the auto colour fade (~60 fps).
const THEME_LERP_FRAME: Duration = Duration::from_millis(16);

/// Decides how a notification is marked.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Notice {
    /// Something slow has started.
    Progress,
    /// Something you asked for is not going to happen.
    Warning,
    /// Points out a feature.
    Tip,
    /// Something went wrong in the background.
    Error,
}

impl Notice {
    /// How long a notification stays on screen.
    fn lifetime_secs(&self) -> u64 {
        match self {
            Notice::Tip => 8,
            Notice::Error => 8,
            _ => 4,
        }
    }
}

/// This represents the playback state of MPV
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct MpvPlaybackState {
    #[serde(default)]
    pub position: f64,
    pub duration: f64,
    pub current_index: usize,
    pub volume: i64,
    pub audio_bitrate: i64,
    pub audio_samplerate: i64,
    pub hr_channels: String,
    pub file_format: String,
    #[serde(default)]
    pub buffering: bool,
    #[serde(default)]
    pub seek_active: bool,
    #[serde(default)]
    pub idle_active: bool,
    /// How far into the track mpv has buffered, in seconds. Streaming only.
    #[serde(default)]
    pub cached_to: f64,
}

impl Default for MpvPlaybackState {
    fn default() -> Self {
        MpvPlaybackState {
            position: 0.0,
            duration: 0.0,
            current_index: 0,
            volume: 100,
            audio_bitrate: 0,
            audio_samplerate: 0,
            file_format: String::from(""),
            hr_channels: String::from(""),
            buffering: false,
            seek_active: false,
            idle_active: false,
            cached_to: 0.0,
        }
    }
}

/// Internal song representation. Used in the queue and passed to MPV
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Song {
    pub id: String,
    pub url: String,
    pub name: String,
    pub artist: String,
    pub artists: Vec<String>, // vec of artist names from jellyfin
    pub album_artists: Vec<Artist>,
    pub album: String,
    #[serde(default)]
    pub album_id: String,
    #[serde(default)]
    pub musicbrainz_album_id: Option<String>,
    // pub parent_id: String,
    pub production_year: u64,
    #[serde(default)]
    pub index_number: u64,
    pub is_in_queue: bool,
    pub is_transcoded: bool,
    pub is_favorite: bool,
    #[serde(default)]
    pub has_lyrics: bool,
    pub original_index: i64,
    #[serde(default)]
    pub run_time_ticks: u64,
    #[serde(default)]
    pub disliked: bool,
}
#[derive(Copy, Clone, PartialEq, Serialize, Deserialize, Default)]
pub enum Repeat {
    None,
    One,
    #[default]
    All,
    Radio,
}

#[derive(PartialEq, Serialize, Deserialize, Default)]
pub enum RadioMode {
    #[default]
    Random,
    Similar,
    Continues,
}

#[derive(PartialEq, Serialize, Deserialize, Default)]
pub enum Filter {
    Normal,
    #[default]
    FavoritesFirst,
}

#[derive(PartialEq, Serialize, Deserialize, Default)]
pub enum Sort {
    #[default]
    Ascending,
    Descending,

    DateCreated,
    DateCreatedInverse,

    PremiereDate,

    Random,
    PlayCount,

    Duration,
    DurationDesc,

    Title,
    TitleDesc,
    AlbumArtist,
}

#[derive(Clone, Copy)]
pub enum SleepTimer {
    At(Instant),
    EndOfTrack,
}

/// A jump into a discography that wasn't fetched yet, replayed once its tracks arrive.
#[derive(Clone, Debug)]
pub enum PendingReveal {
    Track(String),
    /// The album's first track.
    Album(String),
}

pub struct DatabaseWrapper {
    pub pool: Arc<Pool<Sqlite>>,
    pub cmd_tx: mpsc::Sender<database::database::Command>,
    pub status_rx: mpsc::Receiver<database::database::Status>,
    pub status_tx: mpsc::Sender<database::database::Status>,
}

pub struct App {
    pub exit: bool,
    pub dirty: bool,       // dirty flag for rendering
    pub dirty_clear: bool, // dirty flag for clearing the screen
    /// `Option` so `flush_frame` can take it out and free the borrow on `self`.
    pub terminal: Option<Tui>,
    pub db_updating: bool, // flag to show if db is processing data
    /// A short-lived message and when it was raised.
    pub notification: Option<(String, Notice, Instant)>,
    pub update_progress: Option<(UpdateStage, Option<f32>)>, // updater phase + fraction
    pub transcoding: Transcoding,

    pub state: State,             // main persistent state
    pub preferences: Preferences, // user preferences
    pub server_id: String,

    pub music_libraries: Vec<LibraryView>, // all the libraries and whether they're enabled

    pub theme: crate::themes::theme::Theme, // current theme
    pub themes: Vec<crate::themes::theme::Theme>, // all available themes
    pub last_theme_lerp: Instant,
    pub auto_color_fade_ms: u64,

    pub config: serde_yaml::Value, // config
    pub keymap: IndexMap<KeyCombination, crate::keyboard::Action>,
    pub keymap_error: Option<String>,
    pub combiner: Combiner,
    tab_labels: [String; 4],
    config_watcher: crate::themes::theme::ConfigWatcher,
    pub auto_color: bool, // grab color from cover art (coolest feature ever omg)
    pub border_type: BorderType,

    pub original_artists: Vec<Artist>,     // all artists
    pub original_albums: Vec<Album>,       // all albums
    pub original_playlists: Vec<Playlist>, // playlists

    pub artists: Vec<Artist>,                  // all artists
    pub albums: Vec<Album>,                    // all albums
    pub album_tracks: Vec<DiscographySong>,    // current album's tracks
    pub playlists: Vec<Playlist>,              // playlists
    pub tracks: Vec<DiscographySong>,          // current artist's tracks
    pub playlist_tracks: Vec<DiscographySong>, // current playlist tracks

    /// Group row id -> albums in it.
    pub album_group_counts: HashMap<String, usize>,
    /// Last LibraryChanged from the server.
    pub library_changed_at: Option<std::time::Instant>,
    pub syncing_library_change: bool,
    pub last_library_sync: Option<std::time::Instant>,

    pub lyrics: Option<(String, Vec<Lyric>, bool)>, // ID, lyrics, time_synced
    /// Song id of an in-flight lyrics fetch, so the pane can tell "still loading" from "the
    /// fetch came back empty" - the track's own metadata can't, and claims lyrics either way.
    pub lyrics_fetching: Option<String>,
    /// The clock the lyric highlight follows, in seconds. Kept separate from the playback
    /// position because it's interpolated between mpv's pushes and must not tick backwards.
    pub lyric_clock: f64,
    pub lyrics_visibility: LyricsVisibility,
    pub album_column: AlbumColumn,
    pub album_column_threshold: u16,
    /// Album count beside each artist in the Artists list.
    pub artist_album_count: bool,
    pub layout_mode: crate::config::LayoutMode,
    pub vertical_threshold: u16,
    pub previous_song_parent_id: String,
    pub active_song_id: String,

    pub swap_play_pause: bool,

    pub cover_art: Option<StatefulProtocol>,
    pub cover_art_path: String,
    /// Kept decoded so a refit doesn't re-read the file.
    pub cover_art_source: Option<image::DynamicImage>,
    /// The cell box `cover_art` was cropped for. `None` means uncropped.
    pub cover_art_fitted: Option<(u16, u16)>,
    cover_art_dir: String,
    pub picker: Option<Picker>,
    /// What the terminal answered at startup; `picker` is this plus the theme's background.
    terminal_picker: Option<Picker>,
    probed_cell_size: Option<(u16, u16)>,
    resized_picker: Option<Picker>,

    pub paused: bool,
    pub stopped: bool,
    pub hard_seek_target: Option<f64>, // pending seek position
    pub buffering: bool,               // buffering state (spinner)
    pub download_item: Option<DownloadItem>,

    pub symbols: Symbols,
    pub spinner: usize, // spinner for buffering
    pub spinner_stages: Vec<String>,
    last_spinner_tick: Instant,

    pub searching: bool,
    pub show_help: bool,
    pub help_search: String,
    pub help_searching: bool,
    pub zen_mode: bool,
    pub zen_mode_timeout: Option<Duration>,
    pub search_term: String,
    pub search_term_last: String,

    pub locally_searching: bool,

    // this means some new data has been fetched
    pub discography_stale: bool,
    // background fetches for uncached lists, applied via Status::*Fetched
    pub discography_load: AsyncLoad,
    pub album_load: AsyncLoad,
    pub playlist_load: AsyncLoad,
    // debounced background refresh: (artist_id, queued_at)
    pub pending_discography_update: Option<(String, Instant)>,
    // debounced network fetch for uncached lists: only actually spawned once settled
    // here for a moment, so rapid opens (e.g. fast auto_browse scrolling) can't fire a
    // burst of requests the server ends up processing even if we cancel them client-side
    pub pending_discography_fetch: Option<(String, u64, Instant)>,
    /// Set when something asks to jump into an artist that isn't cached yet.
    pub pending_reveal: Option<PendingReveal>,
    pub pending_album_fetch: Option<(String, u64, Instant)>,
    pub pending_playlist_fetch: Option<((String, Option<usize>), u64, Instant)>,

    // open the selected item automatically once it's rested for this long
    pub auto_browse: Option<Duration>,
    auto_browse_since: Instant,
    auto_browse_armed_index: Option<usize>,
    auto_browse_armed_tab: Option<ActiveTab>,
    auto_browse_handled: bool,
    pub playlist_stale: bool,
    pub playlist_incomplete: bool, // we fetch 300 first, and fill the DB with the rest. Speeds up load times of HUGE playlists :)
    pub playlist_editing: bool, // this means the playlist has been changed by the user (such as changing track order). Send after ops done for obvious reasons
    pub playlist_edit_origin_index: Option<usize>,
    /// Select-mode session: mark several items in a list pane, then act on them at once.
    pub select: SelectMode,

    // dynamic frame bound heights for page up/down
    pub left_list_height: usize,
    pub track_list_height: usize,

    pub search_result_artists: Vec<Artist>,
    pub search_result_albums: Vec<Album>,
    pub search_result_tracks: Vec<DiscographySong>,
    pub search_track_page: usize,
    pub search_track_total: u64,

    pub popup: PopupState,
    pub popup_search_term: String, // this is here because popup isn't persisted

    pub client: Option<Arc<Client>>, // jellyfin http client
    pub client_ws_rx: Option<tokio::sync::mpsc::Receiver<RemoteCommand>>,
    pub network_quality: NetworkQuality,
    pub discord: Option<(
        mpsc::Sender<crate::discord::DiscordCommand>,
        Instant,
        crate::discord::DiscordArt,
        StatusDisplayType,
    )>, // discord presence tx
    pub downloads_dir: PathBuf,

    // mpv is run in a separate thread, this is the handle
    pub mpv_handle: MpvHandle,

    pub song_changed: bool,

    pub(crate) mpris_rx: tokio::sync::mpsc::Receiver<MediaControlEvent>,

    pub window_title_enabled: bool,
    pub window_title_format: String,

    // every second, we get the playback state from the mpv thread
    pub receiver: Receiver<MpvPlaybackState>,
    // and to avoid a jumpy tui we throttle this update to fast changing values
    pub last_meta_update: Instant,
    // when position last changed; we interpolate from here for sub-second lyric timing
    pub position_updated_at: Instant,
    pub recent_input_activity: Instant,
    last_state_saved: Instant,
    scrobble_this: (String, u64), // an id of the previous song we want to scrobble when it ends, and the position in jellyfin ticks
    should_scrobble: bool,        // flag to track if we should scrobble the current song
    pub controls: Option<MediaControls>,
    pub db: DatabaseWrapper,

    pub last_term_size: (u16, u16), // Last known terminal size used to trigger full redraw

    pub sleep_timer: Option<SleepTimer>,
    pub sleep_timer_original_volume: Option<i64>,

    /// Album ids collapsed shut in the discography pane. View-only, session-only, reset per artist.
    pub collapsed_albums: HashSet<String>,
}

impl App {
    pub async fn new(offline: bool, force_server_select: bool) -> Self {
        let (config_path, config) = crate::config::get_config().unwrap_or_else(|e| {
            println!(" ! Failed to load config: {}", e);
            log::error!("Failed to load config: {}", e);
            std::process::exit(1);
        });

        let config_watcher =
            crate::themes::theme::ConfigWatcher::new(config_path, Duration::from_millis(300));

        // `apply_config` below is what actually installs the keymap, but a broken one is fatal and
        // this is the last moment we can say so without having logged in, opened the database and
        // spawned mpv first
        match try_load_keymap(&config) {
            Ok(_) => log::info!("Loaded keymap"),
            Err(err) => {
                log::error!("Failed to parse keymap: {}", err);
                if err.to_string().contains("VolumeUp") || err.to_string().contains("VolumeDown") {
                    eprintln!(" ! VolumeUp and VolumeDown actions have been replaced by the !Volume delta action. Please update your keymap. \"VolumeDown\" -> \"!Volume -5\"");
                }
                eprintln!(" ! Failed to parse keymap: {}", err);
                std::process::exit(1);
            }
        }

        let (sender, receiver) = channel();
        let (cmd_tx, cmd_rx) = mpsc::channel::<database::database::Command>(64);
        let (status_tx, status_rx) = mpsc::channel::<database::database::Status>(64);

        // try to go online, construct the http client
        let (client, network_quality, client_ws_rx, successfully_online) = if !offline {
            // websocket init
            let (ws_tx, ws_rx) = tokio::sync::mpsc::channel(64);

            match App::init_online(&config, force_server_select, ws_tx).await {
                Some((client, network_quality)) => {
                    let ws_client = Arc::clone(&client);

                    tokio::spawn(async move {
                        ws_client.run_remote_socket().await;
                    });

                    (Some(client), network_quality, Some(ws_rx), true)
                }
                None => (None, NetworkQuality::Normal, None, false),
            }
        } else {
            (None, NetworkQuality::Normal, None, false)
        };

        // db init
        let (db_path, server_id) = Self::get_database_file(&config, &client);
        let pool = Self::init_db(&client, &db_path).await.unwrap_or_else(|e| {
            println!(" ! Failed to connect to database {}. Error: {}", db_path, e);
            log::error!("Failed to connect to database {}. Error: {}", db_path, e);
            std::process::exit(1);
        });
        let db = DatabaseWrapper { pool, cmd_tx, status_tx: status_tx.clone(), status_rx };

        Self::migrate_covers(&db.pool, &server_id).await;
        let cover_art_dir = crate::config::cover_dir(&server_id).to_string_lossy().into_owned();

        let music_libraries = get_libraries(&db.pool).await;

        let (
            // load initial data
            original_artists,
            original_albums,
            original_playlists,
        ) = Self::init_library(&db.pool, successfully_online).await;

        // this is the main background thread
        tokio::spawn(database::database::t_database(
            Arc::clone(&db.pool),
            cmd_rx,
            status_tx,
            successfully_online,
            client.clone(),
            server_id.clone(),
            network_quality,
        ));

        // connect to mpv, set options and default properties
        let mpv_handle = MpvHandle::new(&config, sender);

        let (controls, mpris_rx) = crate::mpris::init_media_controls().await;

        let preferences = Preferences::load(server_id.clone())
            .unwrap_or_else(|_| Preferences::new(server_id.clone()));

        // TEMPORARY. Notify users of `primary_color` moving to theme::primary_color
        if config.get("primary_color").is_some() {
            println!(" ! The `primary_color` config option has been moved to themes. Now `themes: theme: accent: #COLOR`.");
        }
        if config.get("always_show_lyrics").is_some() {
            println!(" ! The `always_show_lyrics` config option has been moved to lyrics: 'MODE'. The available modes are: 'always', 'never', 'auto'.");
        }

        // discord presence starts only if a discord id is set in the config
        let discord = if let Some(discord_id) = config.get("discord").and_then(|d| d.as_u64()) {
            let art_mode = match config.get("discord_art") {
                None => crate::discord::DiscordArt::MusicBrainz,
                Some(v) if v.as_str() == Some("musicbrainz") => {
                    crate::discord::DiscordArt::MusicBrainz
                }
                Some(v) if v.as_str() == Some("local") || v.as_bool() == Some(true) => {
                    crate::discord::DiscordArt::Local
                }
                _ => crate::discord::DiscordArt::Off,
            };
            let display_type =
                config.get("discord_status").and_then(|d| d.as_str()).unwrap_or("state");
            let status_display_type = match display_type {
                "name" => StatusDisplayType::Name,
                "state" => StatusDisplayType::State,
                "details" => StatusDisplayType::Details,
                _ => {
                    println!(" ! Invalid discord_status_display value. Defaulting to 'state'.");
                    StatusDisplayType::State
                }
            };
            let (cmd_tx, cmd_rx) = mpsc::channel::<crate::discord::DiscordCommand>(100);
            thread::spawn(move || {
                crate::discord::t_discord(cmd_rx, discord_id);
            });
            Some((cmd_tx, Instant::now(), art_mode, status_display_type))
        } else {
            None
        };

        // every field below that comes from config.yaml is a placeholder: `apply_config` at the
        // end of this function fills them in, the same call the file watcher makes on every save
        let mut app = Self {
            exit: false,
            dirty: true,
            dirty_clear: false,
            terminal: None,
            db_updating: false,
            notification: None,
            update_progress: None,
            // only `enabled` is ours; the rest comes from the file
            transcoding: Transcoding {
                enabled: preferences.transcoding,
                bitrate: 0,
                container: String::new(),
            },
            state: State::new(),
            preferences,
            server_id,

            music_libraries,

            theme: Theme::default(),
            themes: vec![],
            last_theme_lerp: Instant::now(),
            auto_color_fade_ms: 0,

            config: serde_yaml::Value::Null,
            keymap: IndexMap::default(),
            keymap_error: None,
            combiner: Combiner::default(),
            tab_labels: Default::default(),
            config_watcher,
            auto_color: false,
            border_type: BorderType::default(),

            original_artists,
            original_albums,
            original_playlists,

            artists: vec![],
            albums: vec![],
            album_group_counts: HashMap::new(),
            library_changed_at: None,
            syncing_library_change: false,
            last_library_sync: None,
            album_tracks: vec![],
            playlists: vec![],
            tracks: vec![],
            playlist_tracks: vec![],

            lyrics: None,
            lyrics_fetching: None,
            lyric_clock: 0.0,
            lyrics_visibility: LyricsVisibility::default(),
            album_column: AlbumColumn::default(),
            album_column_threshold: 0,
            artist_album_count: false,
            layout_mode: crate::config::LayoutMode::default(),
            vertical_threshold: 0,
            previous_song_parent_id: String::from(""),
            zen_mode_timeout: None,
            active_song_id: String::from(""),

            swap_play_pause: false,

            cover_art: None,
            cover_art_path: String::from(""),
            cover_art_source: None,
            cover_art_fitted: None,
            cover_art_dir,
            picker: None,
            terminal_picker: None,
            probed_cell_size: None,
            resized_picker: None,

            paused: true,
            stopped: false,

            hard_seek_target: None,
            buffering: false,
            download_item: None,

            spinner_stages: vec![],
            symbols: Symbols::default(),
            spinner: 0,
            last_spinner_tick: Instant::now(),

            searching: false,
            show_help: false,
            zen_mode: false,
            search_term: String::from(""),
            search_term_last: String::from(""),
            help_search: String::from(""),
            help_searching: false,

            locally_searching: false,

            discography_stale: client.is_some(),
            discography_load: AsyncLoad::default(),
            album_load: AsyncLoad::default(),
            playlist_load: AsyncLoad::default(),
            pending_discography_update: None,
            pending_discography_fetch: None,
            pending_album_fetch: None,
            pending_playlist_fetch: None,
            auto_browse: None,
            auto_browse_since: Instant::now(),
            auto_browse_armed_index: None,
            auto_browse_armed_tab: None,
            auto_browse_handled: false,
            playlist_stale: client.is_some(),
            playlist_incomplete: false,
            playlist_editing: false,
            playlist_edit_origin_index: None,
            select: SelectMode::default(),

            // these get overwritten in the first run loop
            left_list_height: 0,
            track_list_height: 0,

            search_result_artists: vec![],
            search_result_albums: vec![],
            search_result_tracks: vec![],
            search_track_page: 0,
            search_track_total: 0,

            popup: PopupState::default(),
            popup_search_term: String::from(""),

            client,
            client_ws_rx,
            network_quality,
            discord,
            downloads_dir: data_dir().unwrap().join("jellyfin-tui").join("downloads"),

            mpris_rx,

            window_title_enabled: true,
            window_title_format: String::new(),

            mpv_handle,
            song_changed: false,

            receiver,
            last_meta_update: Instant::now(),
            position_updated_at: Instant::now(),
            recent_input_activity: Instant::now(),
            last_state_saved: Instant::now(),

            scrobble_this: (String::from(""), 0),
            should_scrobble: false,
            controls,

            db,

            last_term_size: (0, 0),

            sleep_timer: None,
            sleep_timer_original_volume: None,

            collapsed_albums: HashSet::new(),
            pending_reveal: None,
        };

        let mut picker = Picker::from_query_stdio().unwrap_or_else(|_| Picker::halfblocks());
        // iTerm2 3.7 answers the kitty graphics query, which ratatui-image then prefers, but it
        // doesn't draw kitty's unicode placeholders, so covers stay blank. Its own protocol works.
        if Self::is_iterm2() && picker.protocol_type() != ProtocolType::Halfblocks {
            // iTerm2 reports its cell size in points but draws an image's `px` size in device
            // pixels, so on Retina the cover filled a quarter of its box. The kernel's window
            // size is in device pixels.
            if let Some(cell) = Self::window_cell_size() {
                #[allow(deprecated)]
                let sized = Picker::from_fontsize(cell.into());
                picker = sized;
            }
            picker.set_protocol_type(ProtocolType::Iterm2);
        }
        app.terminal_picker = Some(picker);
        app.probed_cell_size = Self::window_cell_size();
        app.apply_config(config);
        app
    }
}

impl App {
    async fn init_online(
        config: &serde_yaml::Value,
        force_server_select: bool,
        ws_tx: tokio::sync::mpsc::Sender<RemoteCommand>,
    ) -> Option<(Arc<Client>, NetworkQuality)> {
        let config_owned = config.clone();
        let selected_server = tokio::task::spawn_blocking(move || {
            crate::config::select_server(&config_owned, force_server_select)
        })
        .await
        .expect("spawn_blocking for select_server panicked")?;
        let mut auth_cache = crate::config::load_auth_cache().unwrap_or_default();
        let maybe_cached =
            crate::config::find_cached_auth_by_url(&auth_cache, &selected_server.url);

        let (base_url, network_quality) =
            Client::probe_server(&reqwest::Client::new(), &selected_server.url).await;

        if let Some((server_id, cached_entry)) = maybe_cached {
            let client =
                Client::from_cache(&selected_server.url, server_id, cached_entry, ws_tx.clone())
                    .await;
            if client.validate_token().await {
                return Some((client, network_quality));
            }
            println!(" - Expired auth token, re-authenticating...");
        }
        let client = match &selected_server.auth {
            AuthMethod::UserPass { username, password } => {
                Client::new(&base_url, username, password, ws_tx.clone()).await.ok()?
            }
            AuthMethod::Keyring { username } => {
                let (name, url) = (username.clone(), selected_server.url.clone());
                let mut password = tokio::task::spawn_blocking(move || {
                    crate::config::read_keyring_password(&name, &url)
                })
                .await
                .ok()
                .flatten()?;
                loop {
                    match Client::new(&base_url, username, &password, ws_tx.clone()).await {
                        Ok(client) => break client,
                        // a keyring password can go stale, ask for a new one instead of failing
                        Err(AuthError::InvalidCredentials) => {
                            let (username, url) = (username.clone(), selected_server.url.clone());
                            password = tokio::task::spawn_blocking(move || {
                                crate::config::prompt_keyring_password(&username, &url)
                            })
                            .await
                            .ok()
                            .flatten()?;
                        }
                        Err(_) => return None,
                    }
                }
            }
            AuthMethod::QuickConnect => Client::quick_connect(&base_url, ws_tx).await,
        };
        if client.access_token.is_empty() {
            println!(" ! Failed to authenticate. Please check your credentials and try again.");
            return None;
        }

        println!(" - Authenticated as {}.", client.user_name);

        auth_cache =
            crate::config::update_cache_with_new_auth(auth_cache, &selected_server, &client);
        if let Err(e) = crate::config::save_auth_cache(&auth_cache) {
            println!(" ! Failed to update auth cache: {}", e);
        }

        Some((client, network_quality))
    }

    // remove this at some point, migration step for cover art storage structure change
    async fn migrate_covers(pool: &Pool<Sqlite>, server_id: &str) {
        let base = data_dir().unwrap().join("jellyfin-tui");
        let covers = base.join("covers");

        let Ok(entries) = std::fs::read_dir(&covers) else {
            return;
        };
        let loose: Vec<PathBuf> =
            entries.flatten().map(|entry| entry.path()).filter(|path| path.is_file()).collect();
        if loose.is_empty() {
            return;
        }

        println!(
            " - Migrating your cached cover images to a new structure ({} files)...",
            loose.len()
        );

        let mut owners: Vec<(String, HashSet<String>)> =
            vec![(server_id.to_string(), Self::known_item_ids(pool).await)];

        for db in std::fs::read_dir(base.join("databases")).into_iter().flatten().flatten() {
            let path = db.path();
            if path.extension().is_none_or(|ext| ext != "db") {
                continue;
            }
            let Some(other_id) = path.file_stem().map(|id| id.to_string_lossy().into_owned())
            else {
                continue;
            };
            if other_id == server_id {
                continue;
            }
            let options = match SqliteConnectOptions::from_str(&path.to_string_lossy()).map(|o| {
                o.journal_mode(SqliteJournalMode::Wal).busy_timeout(Duration::from_secs(5))
            }) {
                Ok(options) => options,
                Err(e) => {
                    log::warn!("Could not open {} for cover migration: {}", other_id, e);
                    continue;
                }
            };
            match SqlitePoolOptions::new().max_connections(1).connect_with(options).await {
                Ok(other) => {
                    owners.push((other_id, Self::known_item_ids(&other).await));
                    other.close().await;
                }
                Err(e) => log::warn!("Could not open {} for cover migration: {}", other_id, e),
            }
        }

        for (owner, _) in &owners {
            if let Err(e) = std::fs::create_dir_all(covers.join(owner)) {
                log::error!("Could not create cover directory for {}: {}", owner, e);
                return;
            }
        }

        let (mut moved, mut deleted) = (0, 0);
        for path in loose {
            let file_name = match path.file_name() {
                Some(name) => name.to_string_lossy().into_owned(),
                None => continue,
            };
            let id = file_name.split('.').next().unwrap_or_default();

            match owners.iter().find(|(_, ids)| ids.contains(id)) {
                Some((owner, _)) => {
                    if std::fs::rename(&path, covers.join(owner).join(&file_name))
                        .log_warn("migrate cover art")
                        .is_ok()
                    {
                        moved += 1;
                    }
                }
                None => {
                    if std::fs::remove_file(&path).log_warn("remove orphaned cover art").is_ok() {
                        deleted += 1;
                    }
                }
            }
        }

        log::info!("Cover migration: {} moved, {} orphaned covers removed", moved, deleted);
    }

    /// Every item ID a server has artwork for, i.e. its tracks and albums.
    async fn known_item_ids(pool: &Pool<Sqlite>) -> HashSet<String> {
        sqlx::query_scalar::<_, String>("SELECT id FROM tracks UNION SELECT id FROM albums")
            .fetch_all(pool)
            .await
            .log_err("collect item ids for cover migration")
            .unwrap_or_default()
            .into_iter()
            .collect()
    }

    /// This will return the database path.
    /// If online, it will return the path to the database for the current server.
    /// If offline, it let the user choose which server's database to use.
    fn get_database_file(
        config: &serde_yaml::Value,
        client: &Option<Arc<Client>>,
    ) -> (String, String) {
        let data_dir = data_dir().unwrap().join("jellyfin-tui");
        let db_directory = data_dir.join("databases");

        if let Some(client) = client {
            return (
                db_directory
                    .join(format!("{}.db", client.server_id))
                    .to_string_lossy()
                    .into_owned(),
                client.server_id.clone(),
            );
        }

        let servers =
            config["servers"].as_sequence().expect(" ! Could not find servers in config file");

        let auth_cache = crate::config::load_auth_cache().unwrap_or_default();

        let available = servers
            .iter()
            .filter_map(|server| {
                let name = server.get("name")?.as_str()?;
                let url = server.get("url")?.as_str()?;

                let (server_id, _) = auth_cache
                    .iter()
                    .find(|(_, entry)| entry.known_urls.contains(&url.to_string()))?;

                let db_path = format!("{}.db", server_id);
                if db_directory.join(&db_path).exists() {
                    Some((name.to_string(), url.to_string(), db_path, server_id.clone()))
                } else {
                    None
                }
            })
            .collect::<Vec<(String, String, String, String)>>();

        match available.len() {
            0 => {
                println!(" ! There are no offline databases available.");
                std::process::exit(1);
            }
            _ => {
                let choices: Vec<String> = available
                    .iter()
                    .map(|(name, url, _, _)| format!("{} ({})", name, url))
                    .collect();

                let selection = Select::with_theme(&DialogTheme::default())
                    .with_prompt("The following servers are available offline. Select one to use:")
                    .default(0)
                    .items(&choices)
                    .interact()
                    .unwrap();

                let (_, _, db_path, server_id) = &available[selection];
                (
                    db_directory.join(db_path).to_string_lossy().into_owned(),
                    server_id.to_string().replace(".db", ""),
                )
            }
        }
    }

    /// Set `picker` from the config and theme. The terminal is queried once at startup, art on
    /// or off: after that crossterm is reading stdin, and a query's replies would land in the
    /// event stream and on screen.
    pub(crate) fn sync_picker(&mut self) {
        let art = self.config.get("art").and_then(|a| a.as_bool()).unwrap_or(true);
        if !art {
            self.picker = None;
            return;
        }
        let mut picker = self
            .resized_picker
            .as_ref()
            .or(self.terminal_picker.as_ref())
            .cloned()
            .unwrap_or_else(Picker::halfblocks);
        if let Some(Color::Rgb(r, g, b)) = self.theme.resolve_opt(&self.theme.background) {
            picker.set_background_color(Some(image::Rgba([r, g, b, 255])));
        }
        self.picker = Some(picker);
    }

    fn is_iterm2() -> bool {
        let has = |var: &str| std::env::var(var).is_ok_and(|v| v.contains("iTerm"));
        has("TERM_PROGRAM") || has("LC_TERMINAL")
    }

    fn window_cell_size() -> Option<(u16, u16)> {
        let size = crossterm::terminal::window_size().ok()?;
        if size.width == 0 || size.height == 0 || size.columns == 0 || size.rows == 0 {
            return None;
        }
        Some((size.width / size.columns, size.height / size.rows))
    }

    /// Follow a font size change (zoom) without querying the terminal: the cell size comes from
    /// the window's pixel size, which the kernel reports.
    pub(crate) fn refresh_picker_font_size(&mut self) {
        let Some(probed) = self.terminal_picker.as_ref() else {
            return;
        };
        let Some(cell) = Self::window_cell_size() else {
            return;
        };
        if Some(cell) == self.probed_cell_size {
            if self.resized_picker.take().is_some() {
                self.sync_picker();
            }
            return;
        }
        if let Some(current) = self.resized_picker.as_ref().map(|p| p.font_size()) {
            if (current.width, current.height) == cell {
                return;
            }
        }
        // deprecated in favour of the query, which is exactly what can't run here
        #[allow(deprecated)]
        let mut picker = Picker::from_fontsize(cell.into());
        picker.set_protocol_type(probed.protocol_type());
        self.resized_picker = Some(picker);
        self.sync_picker();
    }

    pub async fn init_library(
        pool: &sqlx::SqlitePool,
        online: bool,
    ) -> (Vec<Artist>, Vec<Album>, Vec<Playlist>) {
        if online {
            let artists = get_all_artists(pool).await.unwrap_or_default();
            let albums = get_all_albums(pool).await.unwrap_or_default();
            let playlists = get_all_playlists(pool).await.unwrap_or_default();
            (artists, albums, playlists)
        } else {
            let artists = get_artists_with_tracks(pool).await.unwrap_or_default();
            let albums = get_albums_with_tracks(pool).await.unwrap_or_default();
            let playlists = get_playlists_with_tracks(pool).await.unwrap_or_default();
            (artists, albums, playlists)
        }
    }

    /// Applies everything in `config.yaml` that a running app can adopt, and takes ownership of
    /// the parsed file. Runs once at startup and again on every save, so a new setting is wired
    /// into both paths by adding it here alone.
    ///
    /// What deliberately stays out of here is anything that owns a resource rather than a value:
    /// mpv's options are handed over when the player is spawned, the discord thread and its
    /// channel are built once, and so are the database pool and the http client. Re-reading those
    /// keys would mean tearing the resource down and rebuilding it mid-playback, which is a
    /// different feature from reloading a setting. The one-shot deprecation notices stay in `new`
    /// too - they belong to starting up, not to saving the file.
    fn apply_config(&mut self, config: serde_yaml::Value) {
        let (theme, user_themes, auto_color) =
            Self::load_theme_from_config(&config, &self.preferences);
        self.theme = theme;
        self.themes = user_themes;
        self.auto_color = auto_color;
        self.auto_color_fade_ms =
            config.get("auto_color_fade_ms").and_then(|v| v.as_u64()).unwrap_or(500);

        self.border_type = match config.get("rounded_corners").and_then(|b| b.as_bool()) {
            Some(false) => BorderType::Plain,
            _ => BorderType::Rounded,
        };

        self.lyrics_visibility = config
            .get("lyrics")
            .and_then(|v| v.as_str())
            .map(LyricsVisibility::from_config)
            .unwrap_or_default();
        self.album_column = AlbumColumn::from_config(config.get("album_column"));
        self.album_column_threshold =
            config.get("album_column_threshold").and_then(|v| v.as_u64()).unwrap_or(140) as u16;
        self.artist_album_count =
            config.get("artist_album_count").and_then(|v| v.as_bool()).unwrap_or(true);

        self.layout_mode = config
            .get("layout")
            .and_then(|v| v.as_str())
            .map(crate::config::LayoutMode::from_config)
            .unwrap_or_default();
        self.vertical_threshold =
            config.get("vertical_threshold").and_then(|v| v.as_u64()).unwrap_or(100) as u16;

        self.zen_mode_timeout = config
            .get("zen_mode_timeout_minutes")
            .and_then(|v| v.as_f64())
            .filter(|&v| v > 0.0)
            .map(|m| Duration::from_secs_f64(m * 60.0));

        // `true` => default 0.6s delay, a number => that many seconds (0 = instant),
        // false/omitted/negative => disabled
        self.auto_browse = config.get("auto_browse").and_then(|v| {
            if v.as_bool() == Some(true) { Some(0.6) } else { v.as_f64().filter(|&s| s >= 0.0) }
                .map(Duration::from_secs_f64)
        });

        self.symbols = config
            .get("symbols")
            .and_then(|v| serde_yaml::from_value(v.clone()).ok())
            .unwrap_or_default();
        self.spinner_stages = self.symbols.spinner_stages();
        // a shorter spinner would leave the index past its end
        self.spinner = 0;

        self.swap_play_pause =
            config.get("swap_play_pause").and_then(|a| a.as_bool()).unwrap_or(false);

        let default_title_fmt = r#"{title} – {artist} ({year})"#;
        (self.window_title_enabled, self.window_title_format) = match config.get("window_title") {
            Some(v) if v.is_bool() => (v.as_bool().unwrap_or(true), default_title_fmt.to_string()),
            Some(v) if v.is_string() => (true, v.as_str().unwrap_or(default_title_fmt).to_string()),
            _ => (true, default_title_fmt.to_string()),
        };

        // `enabled` is the user's runtime toggle, kept in preferences - only the shape of the
        // stream comes from the file
        self.transcoding.bitrate = config["transcoding"]["bitrate"]
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .unwrap_or(256);
        self.transcoding.container =
            config["transcoding"]["container"].as_str().unwrap_or("aac").to_string();

        // a broken keymap is fatal at startup (`new` checks this straight after) but must not
        // take the bindings away from a running app, so the old map stays until one parses
        match try_load_keymap(&config) {
            Ok(keymap) => {
                self.keymap = keymap;
                self.tab_labels = build_tab_labels(&self.keymap);
                self.keymap_error = None;
            }
            Err(err) => {
                self.keymap_error = Some(err.to_string());
            }
        }

        self.config = config;
        self.sync_picker();
    }

    /// This will re-compute the order of any list that allows sorting and filtering
    pub fn reorder_lists(&mut self) {
        let artist_id = self.get_id_of_selected(&self.artists, Selectable::Artist);
        let track_id = self.get_id_of_selected(&self.tracks, Selectable::Track);
        let album_id = self.get_id_of_selected(&self.albums, Selectable::Album);

        self.artists = self.original_artists.clone();
        self.albums = self.original_albums.clone();
        if let Some(facet) = &self.state.album_facet {
            self.albums.retain(|a| facet.matches(a));
        }
        self.playlists = self.original_playlists.clone();

        self.artists.sort_by_cached_key(|a| text::sort_key(&a.name));
        self.albums.sort_by_cached_key(|a| text::sort_key(&a.name));
        self.playlists.sort_by_cached_key(|a| text::fold(&a.name));

        match self.preferences.artist_filter {
            Filter::FavoritesFirst => {
                let mut favorites: Vec<_> =
                    self.artists.iter().filter(|a| a.user_data.is_favorite).cloned().collect();
                let mut non_favorites: Vec<_> =
                    self.artists.iter().filter(|a| !a.user_data.is_favorite).cloned().collect();
                match self.preferences.artist_sort {
                    Sort::Ascending => {
                        // this is the default
                    }
                    Sort::Descending => {
                        favorites.reverse();
                        non_favorites.reverse();
                    }
                    Sort::DateCreated => {
                        favorites.sort_by(|a, b| b.date_created.cmp(&a.date_created));
                        non_favorites.sort_by(|a, b| b.date_created.cmp(&a.date_created));
                    }
                    Sort::DateCreatedInverse => {
                        favorites.sort_by(|a, b| b.date_created.cmp(&a.date_created));
                        non_favorites.sort_by(|a, b| b.date_created.cmp(&a.date_created));
                        favorites.reverse();
                        non_favorites.reverse();
                    }
                    Sort::Random => {
                        let mut rng = rand::rng();
                        favorites.shuffle(&mut rng);
                        non_favorites.shuffle(&mut rng);
                    }
                    _ => {}
                }
                self.artists = favorites.into_iter().chain(non_favorites).collect();
            }
            Filter::Normal => {
                match self.preferences.artist_sort {
                    Sort::Ascending => {
                        // this is the default
                    }
                    Sort::Descending => {
                        self.artists.reverse();
                    }
                    Sort::DateCreated => {
                        self.artists.sort_by(|a, b| b.date_created.cmp(&a.date_created));
                    }
                    Sort::DateCreatedInverse => {
                        self.artists.sort_by(|a, b| b.date_created.cmp(&a.date_created));
                        self.artists.reverse();
                    }
                    Sort::Random => {
                        let mut rng = rand::rng();
                        self.artists.shuffle(&mut rng);
                    }
                    _ => {}
                }
            }
        }
        match self.preferences.album_filter {
            Filter::FavoritesFirst => {
                let mut favorites: Vec<_> =
                    self.albums.iter().filter(|a| a.user_data.is_favorite).cloned().collect();
                let mut non_favorites: Vec<_> = self
                    .albums
                    .iter()
                    .filter(|a: &&Album| !a.user_data.is_favorite)
                    .cloned()
                    .collect();

                // sort by preference
                match self.preferences.album_sort {
                    Sort::Ascending => {
                        // this is the default
                    }
                    Sort::Descending => {
                        favorites.reverse();
                        non_favorites.reverse();
                    }
                    Sort::DateCreated => {
                        favorites.sort_by(|a, b| b.date_created.cmp(&a.date_created));
                        non_favorites.sort_by(|a, b| b.date_created.cmp(&a.date_created));
                    }
                    Sort::DateCreatedInverse => {
                        favorites.sort_by(|a, b| a.date_created.cmp(&b.date_created));
                        non_favorites.sort_by(|a, b| a.date_created.cmp(&b.date_created));
                    }
                    Sort::PremiereDate => {
                        favorites.sort_by(|a, b| b.premiere_date.cmp(&a.premiere_date));
                        non_favorites.sort_by(|a, b| b.premiere_date.cmp(&a.premiere_date));
                    }
                    Sort::AlbumArtist => {
                        favorites.sort_by_cached_key(text::album_artist_key);
                        non_favorites.sort_by_cached_key(text::album_artist_key);
                    }
                    Sort::Duration => {
                        favorites.sort_by_key(|a| std::cmp::Reverse(a.run_time_ticks));
                        non_favorites.sort_by_key(|a| std::cmp::Reverse(a.run_time_ticks));
                    }
                    Sort::Random => {
                        let mut rng = rand::rng();
                        favorites.shuffle(&mut rng);
                        non_favorites.shuffle(&mut rng);
                    }
                    _ => {}
                }
                self.albums = favorites.into_iter().chain(non_favorites).collect();
            }
            Filter::Normal => {
                match self.preferences.album_sort {
                    Sort::Ascending => {
                        // this is the default
                    }
                    Sort::Descending => {
                        self.albums.reverse();
                    }
                    Sort::DateCreated => {
                        self.albums.sort_by(|a, b| b.date_created.cmp(&a.date_created));
                    }
                    Sort::DateCreatedInverse => {
                        self.albums.sort_by(|a, b| a.date_created.cmp(&b.date_created));
                    }
                    Sort::PremiereDate => {
                        self.albums.sort_by(|a, b| b.premiere_date.cmp(&a.premiere_date));
                    }
                    Sort::AlbumArtist => {
                        self.albums.sort_by_cached_key(text::album_artist_key);
                    }
                    Sort::Duration => {
                        self.albums.sort_by_key(|a| std::cmp::Reverse(a.run_time_ticks));
                    }
                    Sort::Random => {
                        let mut rng = rand::rng();
                        self.albums.shuffle(&mut rng);
                    }
                    _ => {}
                }
            }
        }
        let view = self.state.album_view;
        if view != AlbumView::Albums {
            (self.albums, self.album_group_counts) =
                album_groups::group_rows(view, &self.original_albums, self.album_group_sort(view));
        }
        match self.preferences.playlist_filter {
            Filter::FavoritesFirst => {
                let mut favorites: Vec<_> =
                    self.playlists.iter().filter(|a| a.user_data.is_favorite).cloned().collect();
                let mut non_favorites: Vec<_> =
                    self.playlists.iter().filter(|a| !a.user_data.is_favorite).cloned().collect();
                match self.preferences.playlist_sort {
                    Sort::Ascending => {
                        // this is the default
                    }
                    Sort::Descending => {
                        favorites.reverse();
                        non_favorites.reverse();
                    }
                    Sort::DateCreated => {
                        favorites.sort_by(|a, b| b.date_created.cmp(&a.date_created));
                        non_favorites.sort_by(|a, b| b.date_created.cmp(&a.date_created));
                    }
                    Sort::Random => {
                        let mut rng = rand::rng();
                        favorites.shuffle(&mut rng);
                        non_favorites.shuffle(&mut rng);
                    }
                    _ => {}
                }
                self.playlists = favorites.into_iter().chain(non_favorites).collect();
            }
            Filter::Normal => {
                match self.preferences.playlist_sort {
                    Sort::Ascending => {
                        // this is the default
                    }
                    Sort::Descending => {
                        self.playlists.reverse();
                    }
                    Sort::DateCreated => {
                        self.playlists.sort_by(|a, b| b.date_created.cmp(&a.date_created));
                    }
                    Sort::Random => {
                        let mut rng = rand::rng();
                        self.playlists.shuffle(&mut rng);
                    }
                    _ => {}
                }
            }
        }
        self.reposition_cursor(&artist_id, Selectable::Artist);
        self.reposition_cursor(&album_id, Selectable::Album);
        self.reposition_cursor(&track_id, Selectable::Track);
    }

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

        let track_id = self.get_id_of_selected(&self.tracks, Selectable::Track);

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

    fn discography_album_ids(&self) -> Vec<String> {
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

    pub async fn run(&mut self) -> std::result::Result<(), Box<dyn std::error::Error>> {
        // get playback state from the mpv thread
        let _ = self.receive_mpv_state().await.log_dbg("receive mpv state");
        self.cleanup_played_tracks().await;

        self.report_progress_if_needed().await?;
        self.flush_debounced_requests().await;
        self.handle_lyrics_scroll().await;

        // clone only when there is a new song or a scrobble to handle
        let current_song = self.state.queue.get(self.state.current_playback_state.current_index);
        if self.song_changed
            || self.should_scrobble
            || current_song.map_or("", |s| s.id.as_str()) != self.active_song_id
        {
            let current_song = current_song.cloned().unwrap_or_default();
            self.handle_scrobble(&current_song).await?;
            self.handle_song_change(&current_song).await?;
        }
        self.handle_discord(false).await?;

        self.handle_database_events().await?;

        self.process_terminal_events().await?;

        self.handle_auto_browse().await;

        if !self.zen_mode
            && self
                .zen_mode_timeout
                .is_some_and(|timeout| self.recent_input_activity.elapsed() >= timeout)
        {
            self.zen_mode = true;
            self.dirty = true;
        }

        // Pump the platform run-loop (macOS: delivers MPRemoteCommandCenter events;
        // no-op on Linux/stub backends).
        if let Some(ref c) = self.controls {
            c.tick();
        }

        self.handle_mpris_events().await;

        self.handle_sleep_timer().await;

        self.handle_state_autosave();

        self.handle_remote_commands().await;

        // a scan reports in waves: wait for a lull, and sync at most once per cooldown
        let cooled_down = self
            .last_library_sync
            .is_none_or(|t| t.elapsed().as_secs() >= LIBRARY_SYNC_COOLDOWN_SECS);
        if cooled_down
            && self
                .library_changed_at
                .is_some_and(|t| t.elapsed().as_secs() >= LIBRARY_CHANGE_QUIET_SECS)
        {
            self.library_changed_at = None;
            self.last_library_sync = Some(std::time::Instant::now());
            self.syncing_library_change = true;
            let _ = self
                .db
                .cmd_tx
                .send(Command::Update(UpdateCommand::Library))
                .await
                .log_dbg("queue library update");
        }

        if self
            .notification
            .as_ref()
            .is_some_and(|(_, level, raised)| raised.elapsed().as_secs() >= level.lifetime_secs())
        {
            self.notification = None;
            self.dirty = true;
        }

        // update spinners (all are the same)
        let now = Instant::now();
        if now.duration_since(self.last_spinner_tick).as_millis() >= 750 {
            self.last_spinner_tick = now;
            self.spinner = (self.spinner + 1) % self.spinner_stages.len();
            self.dirty = true;
        }

        // interpolate auto color, paced since every step is a full redraw
        let since_lerp = now.duration_since(self.last_theme_lerp);
        if since_lerp >= THEME_LERP_FRAME {
            self.last_theme_lerp = now;
            let dt = since_lerp.as_millis().min(33) as u64;
            if self.theme.tick_lerp(dt, self.auto_color_fade_ms) {
                self.dirty = true;
            }
        }

        if self.config_watcher.poll() {
            if let Ok((_, new_config)) = crate::config::get_config() {
                self.apply_config(new_config);
                // not a setting: the new theme's background is baked into the decoded image
                if let Some(current_song) =
                    self.state.queue.get(self.state.current_playback_state.current_index).cloned()
                {
                    self.update_cover_art(&current_song, true, false).await;
                }
                self.dirty = true;
            }
        }

        Ok(())
    }

    async fn receive_mpv_state(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        let mut latest = match self.receiver.try_recv() {
            Ok(v) => v,
            Err(std::sync::mpsc::TryRecvError::Empty) => return Ok(()),
            Err(e) => return Err(e.into()),
        };

        while let Ok(v) = self.receiver.try_recv() {
            latest = v;
        }

        self.update_playback_state(&latest).await;
        self.update_mpris_metadata();
        self.update_selected_queue_item(&latest);

        Ok(())
    }

    async fn update_playback_state(&mut self, state: &MpvPlaybackState) {
        self.dirty = true;

        let old_position = self.state.current_playback_state.position;
        let new_position = state.position;

        // stamp the time whenever position actually moves, to interpolate from
        if (new_position - old_position).abs() > f64::EPSILON {
            self.position_updated_at = Instant::now();
        }

        let playback = &mut self.state.current_playback_state;
        playback.position = new_position;
        playback.current_index = state.current_index;
        playback.duration = state.duration;
        playback.volume = state.volume;

        // Check if we should scrobble:
        // If new position is at the beginning (<= 3 seconds) and old position was at the end (>= 90% of duration)
        if playback.duration > 0.0 {
            let is_at_beginning = new_position <= 3.0;
            let was_at_end = old_position >= (playback.duration * 0.8);
            self.should_scrobble = is_at_beginning && was_at_end;
        }

        if self.last_meta_update.elapsed() >= Duration::from_secs_f64(2.0) {
            playback.audio_bitrate = state.audio_bitrate / 1000;
            self.last_meta_update = Instant::now();
        }
        playback.hr_channels = state.hr_channels.clone();
        playback.audio_samplerate = state.audio_samplerate;

        if !state.file_format.is_empty() {
            playback.file_format = state.file_format.clone();
        }

        self.buffering = state.buffering;

        // hold the anchor while paused/buffering so resuming doesn't jump the lyrics
        if self.paused || self.buffering {
            self.position_updated_at = Instant::now();
        }

        playback.seek_active = state.seek_active;
        playback.cached_to = state.cached_to;
        // end of queue reached or mpv stopped internally
        if state.idle_active && !self.state.queue.is_empty() {
            self.stop().await;
        }

        // casts to uint = position in SECONDS => update mpris position once every second
        if !self.paused && old_position as u64 != new_position as u64 {
            self.update_mpris_position(new_position);
        }
    }

    fn update_selected_queue_item(&mut self, state: &MpvPlaybackState) {
        if !self.state.selected_queue_item_manual_override {
            self.state.selected_queue_item.select(Some(state.current_index));
        }
    }

    /// Wipe out tracks in temporary queue before current index (temp queue is self-clearing)
    async fn cleanup_played_tracks(&mut self) {
        for i in (0..self.state.current_playback_state.current_index).rev() {
            if let Some(song) = self.state.queue.get(i) {
                if song.is_in_queue {
                    self.state.queue.remove(i);
                    self.mpv_handle.playlist_remove(i).await;

                    if let Some(selected) = self.state.selected_queue_item.selected() {
                        self.state.selected_queue_item.select(Some(selected.saturating_sub(1)));
                        self.state.current_playback_state.current_index -= 1;
                    }
                }
            }
        }
    }

    pub async fn report_progress_if_needed(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        let reported_song_id = self
            .state
            .queue
            .get(self.state.current_playback_state.current_index)
            .map(|s| s.id.clone())
            .unwrap_or_else(|| self.active_song_id.clone());

        let playback = &self.state.current_playback_state;

        let current = ProgressReportInternal {
            position: playback.position,
            paused: self.paused,
            volume: playback.volume,
            current_index: playback.current_index,
        };

        let should_report = match &self.state.last_reported {
            None => true,
            Some(prev) => {
                (current.position - prev.position).abs() >= 5.0
                    || current.paused != prev.paused
                    || (current.volume - prev.volume).abs() >= 1
                    || current.current_index != prev.current_index
            }
        };

        if should_report {
            let index_changed = self
                .state
                .last_reported
                .as_ref()
                .is_some_and(|prev| prev.current_index != current.current_index);

            self.state.last_reported = Some(current);
            if !self.active_song_id.is_empty() && !index_changed {
                self.scrobble_this = (
                    self.active_song_id.clone(),
                    (self.state.current_playback_state.position * 10_000_000.0) as u64,
                );
            }

            if self.client.is_some() {
                let _ = self
                    .db
                    .cmd_tx
                    .send(Command::Jellyfin(JellyfinCommand::ReportProgress {
                        progress_report: ProgressReport {
                            volume_level: playback.volume as u64,
                            play_method: if self.transcoding.enabled {
                                "Transcode"
                            } else {
                                "DirectPlay"
                            }
                            .into(),
                            playback_order: if self.state.shuffle { "Shuffle" } else { "Default" }
                                .into(),
                            repeat_mode: match self.preferences.repeat {
                                Repeat::None => "RepeatNone",
                                Repeat::One => "RepeatOne",
                                Repeat::All => "RepeatAll",
                                _ => "RepeatAll",
                            }
                            .into(),
                            is_paused: self.paused,
                            is_muted: false,
                            position_ticks: (playback.position * 10_000_000.0) as u64,
                            media_source_id: reported_song_id.clone(),
                            playback_start_time_ticks: 0,
                            can_seek: true,
                            item_id: reported_song_id,
                            event_name: "timeupdate".into(),
                            now_playing_queue: self
                                .state
                                .queue
                                .iter()
                                .skip(playback.current_index)
                                .map(|s| QueueItem { id: s.id.clone(), playlist_item_id: None })
                                .collect(),
                        },
                    }))
                    .await
                    .log_dbg("report progress");
            }
        }

        Ok(())
    }

    // if lyrics are time synced, we will scroll to the current lyric
    async fn handle_lyrics_scroll(&mut self) -> Option<()> {
        if let Some((_, lyrics, time_synced)) = &self.lyrics {
            if !*time_synced {
                return None;
            }
            // nudge lines in slightly early so they land as the vocal starts
            const LYRIC_EARLY_OFFSET_S: f64 = 0.25;
            // mpv only pushes a position once it has moved ~1s, so fill the gap with elapsed
            // time. Capped, so a gap in those pushes can't run the clock away on its own.
            const MAX_INTERPOLATION_S: f64 = 1.5;
            // further back than this is a seek, not interpolation overshooting a push
            const SEEK_BACK_S: f64 = 0.5;

            let mut current_time = self.state.current_playback_state.position;
            if !self.paused && !self.buffering {
                current_time +=
                    self.position_updated_at.elapsed().as_secs_f64().min(MAX_INTERPOLATION_S);
            }

            // interpolation can overshoot the next push by a fraction of a second - letting the
            // clock tick back there flicks the highlight to the previous line and back
            if current_time + SEEK_BACK_S >= self.lyric_clock {
                current_time = current_time.max(self.lyric_clock);
            }
            self.lyric_clock = current_time;

            let effective_time =
                ((current_time + LYRIC_EARLY_OFFSET_S).max(0.0) * 10_000_000.0) as u64;
            for (i, lyric) in lyrics.iter().enumerate() {
                if lyric.start >= effective_time {
                    let index = if i == 0 { 0 } else { i - 1 };
                    if self.state.selected_lyric_manual_override {
                        self.state.current_lyric = index;
                        break;
                    }
                    if index >= lyrics.len() {
                        self.state.selected_lyric.select(Some(0));
                        self.state.current_lyric = 0;
                    } else {
                        if self.state.current_lyric != index {
                            self.dirty = true;
                        }
                        self.state.selected_lyric.select(Some(index));
                        self.state.current_lyric = index;
                    }
                    break;
                }
            }
        }
        Some(())
    }

    async fn handle_scrobble(&mut self, song: &Song) -> Result<(), Box<dyn std::error::Error>> {
        let song_changed = song.id != self.active_song_id || self.song_changed;
        let should_scrobble = (self.should_scrobble || song_changed) && !self.paused;

        if should_scrobble && self.client.is_some() {
            self.should_scrobble = false;

            // Scrobble. The way to do scrobbling in jellyfin is using the last.fm jellyfin plugin.
            // Essentially, this event should be sent either way, the scrobbling is purely server side and not something we need to worry about.
            if !self.scrobble_this.0.is_empty() {
                let _ = self
                    .db
                    .cmd_tx
                    .send(Command::Jellyfin(JellyfinCommand::Stopped {
                        id: Some(self.scrobble_this.0.clone()),
                        position_ticks: Some(self.scrobble_this.1),
                    }))
                    .await
                    .log_dbg("scrobble stop");
                self.scrobble_this = (String::new(), 0);
            }
            let _ = self
                .db
                .cmd_tx
                .send(Command::Jellyfin(JellyfinCommand::Playing {
                    progress_report: ProgressReport {
                        volume_level: self.state.current_playback_state.volume as u64,
                        play_method: if self.transcoding.enabled {
                            "Transcode"
                        } else {
                            "DirectPlay"
                        }
                        .into(),
                        playback_order: if self.state.shuffle { "Shuffle" } else { "Default" }
                            .into(),
                        repeat_mode: match self.preferences.repeat {
                            Repeat::None => "RepeatNone",
                            Repeat::One => "RepeatOne",
                            Repeat::All => "RepeatAll",
                            _ => "RepeatAll",
                        }
                        .into(),
                        is_paused: self.paused,
                        is_muted: false,
                        position_ticks: (self.state.current_playback_state.position * 10_000_000.0)
                            as u64,
                        media_source_id: song.id.clone(),
                        playback_start_time_ticks: 0,
                        can_seek: true,
                        item_id: song.id.clone(),
                        event_name: "timeupdate".into(),
                        now_playing_queue: self
                            .state
                            .queue
                            .iter()
                            .skip(self.state.current_playback_state.current_index)
                            .map(|s| QueueItem { id: s.id.clone(), playlist_item_id: None })
                            .collect(),
                    },
                }))
                .await
                .log_dbg("report playing");
        }

        Ok(())
    }

    async fn handle_song_change(&mut self, song: &Song) -> Result<(), Box<dyn std::error::Error>> {
        // special case for sleep timer
        if matches!(self.sleep_timer, Some(SleepTimer::EndOfTrack))
            && song.id != self.active_song_id
        {
            self.pause().await;
            self.clear_sleep_timer().await;
            return Ok(());
        }

        if song.id == self.active_song_id && !self.song_changed {
            return Ok(()); // song hasn't changed since last run
        }

        self.song_changed = false;
        self.active_song_id = song.id.clone();
        self.state.selected_lyric_manual_override = false;

        let lyrics_pending = self.set_lyrics().await?;
        let _ = self
            .db
            .cmd_tx
            .send(Command::Update(UpdateCommand::SongPlayed { track_id: song.id.clone() }))
            .await
            .log_dbg("song played");

        if let Some((discord_tx, .., art_mode, status_display_type)) = &mut self.discord {
            let playback = &self.state.current_playback_state;
            let server_url = self.client.as_ref().map(|c| c.base_url.clone());
            let _ = discord_tx
                .try_send(crate::discord::DiscordCommand::Playing {
                    track: Box::new(song.clone()),
                    percentage_played: playback.position / playback.duration,
                    server_url,
                    paused: self.paused,
                    art: *art_mode,
                    status_display_type: status_display_type.clone(),
                })
                .log_dbg("discord song change");
        }

        self.update_cover_art(song, false, false).await;

        // if lyrics are still loading, defer the switch-away until they resolve
        if !lyrics_pending {
            self.fallback_from_lyrics_section();
        }

        let _ = self.set_window_title(Some(song)).log_dbg("set window title");

        if self.preferences.repeat == Repeat::Radio
            && self.state.queue.last().is_some_and(|t| t.id == self.active_song_id)
        {
            self.append_radio_tracks(10).await;
        }

        Ok(())
    }

    pub async fn handle_discord(&mut self, force: bool) -> Result<(), Box<dyn std::error::Error>> {
        if self.discord.is_none() {
            return Ok(());
        }

        if let Some((discord_tx, ref mut last_discord_update, art_mode, status_display_type)) =
            self.discord.as_mut()
        {
            if last_discord_update.elapsed() < Duration::from_secs(5) && !force {
                return Ok(()); // don't spam discord presence updates
            }
            *last_discord_update = Instant::now();

            let playback = &self.state.current_playback_state;
            let server_url = self.client.as_ref().map(|c| c.base_url.clone());
            match self.state.queue.get(self.state.current_playback_state.current_index).cloned() {
                Some(song) => {
                    let _ = discord_tx
                        .try_send(crate::discord::DiscordCommand::Playing {
                            track: Box::new(song),
                            percentage_played: playback.position / playback.duration,
                            server_url,
                            paused: self.paused,
                            art: *art_mode,
                            status_display_type: status_display_type.clone(),
                        })
                        .log_dbg("discord update");
                }
                None => {
                    let _ = discord_tx
                        .try_send(crate::discord::DiscordCommand::Stopped)
                        .log_dbg("discord stopped");
                }
            }
        }

        Ok(())
    }

    async fn handle_sleep_timer(&mut self) {
        let Some(timer) = self.sleep_timer else {
            return;
        };

        match timer {
            SleepTimer::At(deadline) => {
                let now = Instant::now();

                if now >= deadline {
                    self.pause().await;

                    if let Some(base) = self.sleep_timer_original_volume.take() {
                        self.mpv_handle.set_volume(base).await;
                        self.state.current_playback_state.volume = base;
                    }

                    self.sleep_timer = None;
                    return;
                }

                let remaining = deadline.saturating_duration_since(now).as_secs_f64();

                if remaining <= SLEEP_TIMER_FADE_SECS {
                    let base = *self
                        .sleep_timer_original_volume
                        .get_or_insert(self.state.current_playback_state.volume);

                    let factor = (remaining / SLEEP_TIMER_FADE_SECS).clamp(0.0, 1.0);
                    let volume = (base as f64 * factor).round() as i64;

                    self.mpv_handle.set_volume(volume).await;
                    self.state.current_playback_state.volume = volume;
                }
            }

            SleepTimer::EndOfTrack => {}
        }
    }

    pub fn sleep_timer_is_fading(&self) -> bool {
        match self.sleep_timer {
            Some(SleepTimer::At(deadline)) => {
                deadline.saturating_duration_since(Instant::now()).as_secs_f64()
                    <= SLEEP_TIMER_FADE_SECS
            }
            _ => false,
        }
    }

    fn handle_state_autosave(&mut self) {
        if self.last_state_saved.elapsed() < Duration::from_secs(10) {
            return;
        }
        self.last_state_saved = Instant::now();
        self.record_selected_track_id();
        let _ = self.state.save(&self.server_id, self.client.is_none()).log_err("autosave state");
    }

    /// A row index only means anything alongside the search term and collapse state it was recorded
    /// under, so `load_state` restores by id instead. Autosave *and* exit must both call this.
    fn record_selected_track_id(&mut self) {
        let row = self.state.selected_track.selected().unwrap_or(0);
        self.state.selected_track_id =
            self.track_view().track(&self.tracks, row).map(|t| t.id.clone()).unwrap_or_default();
    }

    /// Loads lyrics for the active song, returning `true` if we have nothing to show yet.
    /// Cached lyrics show right away, but we always refetch off-thread so server-side
    /// changes get picked up. An empty cache counts as a miss.
    async fn set_lyrics(&mut self) -> Result<bool, Box<dyn std::error::Error>> {
        // a new track is playing: drop the previous lyrics right away
        self.lyrics = None;
        self.lyrics_fetching = None;
        self.lyric_clock = 0.0;

        // nothing to load if lyrics are disabled or this track has none per its metadata
        if matches!(self.lyrics_visibility, LyricsVisibility::Never)
            || self.active_song_id.is_empty()
            || !self.current_track_has_lyrics()
        {
            return Ok(false);
        }
        let song_id = self.active_song_id.clone();

        let cached = get_lyrics(&self.db.pool, &song_id).await.ok().filter(|l| !l.is_empty());
        let have_cached = cached.is_some();
        if let Some(lyrics) = cached {
            self.apply_lyrics(song_id.clone(), lyrics);
        }

        let Some(client) = self.client.clone() else {
            return Ok(false);
        };
        let tx = self.db.status_tx.clone();
        if !have_cached {
            self.lyrics_fetching = Some(song_id.clone());
        }
        tokio::spawn(async move {
            let lyrics = client.lyrics(&song_id).await.ok();
            let _ = tx.send(Status::LyricsFetched { song_id, lyrics }).await;
        });
        Ok(!have_cached)
    }

    /// Whether the current track is expected to have lyrics, from its metadata.
    pub fn current_track_has_lyrics(&self) -> bool {
        self.state
            .queue
            .get(self.state.current_playback_state.current_index)
            .is_some_and(|s| s.has_lyrics)
    }

    /// Whether the lyrics panel should be shown, given the track's metadata and the preference.
    pub fn show_lyrics_panel(&self) -> bool {
        match self.lyrics_visibility {
            LyricsVisibility::Auto => self.current_track_has_lyrics(),
            LyricsVisibility::Always => true,
            LyricsVisibility::Never => false,
        }
    }

    pub fn apply_lyrics(&mut self, song_id: String, lyrics: Vec<Lyric>) {
        let time_synced = lyrics.iter().all(|l| l.start != 0);
        self.lyrics = Some((song_id, lyrics, time_synced));

        self.lyric_clock = 0.0;
        self.state.current_lyric = 0;

        self.state.selected_lyric.select_first();
    }

    pub fn fallback_from_lyrics_section(&mut self) {
        let has_lyrics = self.lyrics.as_ref().is_some_and(|(_, l, _)| !l.is_empty());
        if self.state.active_section == ActiveSection::Lyrics && !has_lyrics {
            let fallback = match self.state.last_section {
                ActiveSection::Tracks => ActiveSection::Tracks,
                ActiveSection::List => ActiveSection::List,
                ActiveSection::Queue => ActiveSection::Queue,
                _ => ActiveSection::Queue,
            };
            self.state.active_section = fallback;
        }
    }

    /// song - the current song
    /// force - whether to force update the cover art
    /// second_attempt - whether this was called after attempting to fetch the cover art in the background
    pub async fn update_cover_art(&mut self, song: &Song, force: bool, second_attempt: bool) {
        // When track_based_art is on, each track has its own art, so compare by song ID.
        // Otherwise, all tracks in an album share art, so comparing by album ID avoids
        // redundant reloads when consecutive tracks are from the same album.
        let cover_art_id =
            if self.preferences.track_based_art { song.id.clone() } else { song.album_id.clone() };
        if force || self.previous_song_parent_id != cover_art_id || self.cover_art.is_none() {
            self.previous_song_parent_id = cover_art_id;

            match self.get_cover_art(song, second_attempt).await {
                Ok(cover_image) => {
                    let p = format!("{}/{}", self.cover_art_dir, cover_image);

                    if let Ok(reader) = image::ImageReader::open(&p) {
                        if let Ok(img) = reader.decode() {
                            if let Some(picker) = &mut self.picker {
                                let image_fit_state = picker.new_resize_protocol(img.clone());
                                self.cover_art = Some(image_fit_state);
                                self.cover_art_path = p.clone();
                                self.cover_art_source = Some(img);
                                self.cover_art_fitted = None;
                            }
                            self.grab_primary_color(&p);
                        } else {
                            let fallback = self.theme.resolve(&self.theme.accent);
                            self.theme.set_primary_color(fallback);
                            Self::write_accent_color_file(fallback);
                        }
                    } else {
                        let fallback = self.theme.resolve(&self.theme.accent);
                        self.theme.set_primary_color(fallback);
                        Self::write_accent_color_file(fallback);
                    }
                }
                Err(_) => {
                    if second_attempt {
                        self.clear_cover_art();
                        let fallback = self.theme.resolve(&self.theme.accent);
                        self.theme.set_primary_color(fallback);
                        Self::write_accent_color_file(fallback);
                    }
                }
            }
        }
    }

    // called on terminal size change to fit the cover art again
    pub async fn refresh_cover_art(&mut self) {
        if self.cover_art_source.is_none() {
            if let Ok(reader) = image::ImageReader::open(&self.cover_art_path) {
                if let Ok(img) = reader.decode() {
                    self.cover_art_source = Some(img);
                }
            }
        }
        self.reset_cover_fit();
    }

    pub fn set_window_title(&self, song: Option<&Song>) -> std::io::Result<()> {
        if !self.window_title_enabled {
            return Ok(());
        }

        let title = match song {
            Some(s) => {
                let t = s.name.trim();
                let a = s.artist.trim();
                let al = s.album.trim();
                let y = if s.production_year > 0 {
                    s.production_year.to_string()
                } else {
                    String::new()
                };

                if t.is_empty() && a.is_empty() && al.is_empty() && y.is_empty() {
                    "jellyfin-tui".to_string()
                } else {
                    let mut out = self
                        .window_title_format
                        .replace("{title}", t)
                        .replace("{artist}", a)
                        .replace("{album}", al)
                        .replace("{year}", &y);
                    out = out.replace("( )", "").replace("()", "");
                    while out.contains("  ") {
                        out = out.replace("  ", " ");
                    }
                    out = out.trim().trim_matches(|c: char| " -–—".contains(c)).to_string();

                    if out.is_empty() {
                        "jellyfin-tui".to_string()
                    } else {
                        out
                    }
                }
            }
            None => "jellyfin-tui".to_string(),
        };

        let safe = title.replace(['\x1b', '\x07'], " ");
        let osc2 = format!("\x1b]2;{}\x07", safe);
        let osc0 = format!("\x1b]0;{}\x07", safe);

        let mut out = std::io::stdout();
        if env::var_os("TMUX").is_some() {
            let wrapped2 = format!("\x1bPtmux;\x1b{}\x1b\\", osc2);
            let wrapped0 = format!("\x1bPtmux;\x1b{}\x1b\\", osc0);
            out.write_all(wrapped2.as_bytes())?;
            out.write_all(wrapped0.as_bytes())?;
        } else {
            out.write_all(osc2.as_bytes())?;
            out.write_all(osc0.as_bytes())?;
        }
        out.flush()
    }

    pub fn load_theme_from_config(
        config: &serde_yaml::Value,
        preferences: &Preferences,
    ) -> (Theme, Vec<Theme>, bool) {
        let builtin_themes = Theme::builtin_themes();
        let user_themes = Theme::from_config(config);

        // find by name or default to first builtin
        let mut theme = user_themes
            .iter()
            .chain(builtin_themes.iter())
            .find(|t| t.name == preferences.theme)
            .cloned()
            .unwrap_or_else(|| builtin_themes[0].clone());

        let auto_color = config.get("auto_color").and_then(|a| a.as_bool()).unwrap_or(true);

        let accent = theme.resolve(&theme.accent);
        theme.set_primary_color(accent);

        (theme, user_themes, auto_color)
    }

    pub async fn draw(&mut self) -> std::result::Result<(), Box<dyn std::error::Error>> {
        // let the rats take over
        if self.dirty || self.dirty_clear {
            self.flush_frame()?;
        } else {
            // ratatui is an immediate mode tui which is cute, but it will be heavy on the cpu
            // we use a dirty draw flag and thread::sleep to throttle the bool check a bit
            // (blocking, a tokio timer would wake a worker thread)
            std::thread::sleep(Duration::from_millis(2));
        }

        Ok(())
    }

    /// Render one frame now. The terminal comes out of `self` for the duration, or
    /// `render_frame` could not borrow the rest of `self` inside the closure.
    pub fn flush_frame(&mut self) -> std::io::Result<()> {
        let Some(mut terminal) = self.terminal.take() else {
            return Ok(());
        };
        if self.dirty_clear {
            self.dirty_clear = false;
            let _ = clear_terminal(&mut terminal).log_warn("clear terminal");
        }
        let result = terminal.draw(|frame: &mut Frame| self.render_frame(frame)).map(|_| ());
        self.dirty = false;
        self.terminal = Some(terminal);
        result
    }

    /// Flash a message about something slow starting.
    pub fn notify(&mut self, text: impl Into<String>) {
        self.raise(Notice::Progress, text);
    }

    /// Flash a message about a refused action.
    pub fn warn(&mut self, text: impl Into<String>) {
        self.raise(Notice::Warning, text);
    }

    /// Flash a tip.
    pub fn tip(&mut self, text: impl Into<String>) {
        self.raise(Notice::Tip, text);
    }

    /// Flash a background failure.
    pub fn error(&mut self, text: impl Into<String>) {
        self.raise(Notice::Error, text);
    }

    fn raise(&mut self, level: Notice, text: impl Into<String>) {
        self.notification = Some((text.into(), level, Instant::now()));
        self.dirty = true;
        // drawn now, not next frame: a slow call right after this would block that frame
        let _ = self.flush_frame().log_warn("flush notification frame");
    }

    /// Bottom-right, sized to the message.
    fn render_notification(&self, screen: Rect, buf: &mut Buffer) {
        let Some((text, level, _)) = &self.notification else { return };
        let marker = match level {
            Notice::Progress => {
                format!(" {} ", self.spinner_stages.get(self.spinner).map_or("…", |s| s.as_str()))
            }
            Notice::Warning => " ! ".to_string(),
            Notice::Tip => " Tip ".to_string(),
            Notice::Error => " Error ".to_string(),
        };

        let width = screen.width.saturating_sub(4).clamp(1, 48);
        // borders and padding
        let inner = width.saturating_sub(4).max(1) as usize;
        let lines = helpers::wrap_to_width(text, inner).len().clamp(1, 4) as u16;
        let height = (lines + 2).min(screen.height);
        let area = Rect {
            x: screen.width.saturating_sub(width + 2),
            y: screen.height.saturating_sub(height + 1),
            width,
            height,
        };

        // <key> hints in the key colour, as in the pane footers
        let key = Style::default().fg(self.theme.primary_color).bold();
        let mut spans = vec![];
        let mut rest = text.as_str();
        while let Some((before, after)) = rest.split_once('<') {
            let Some((hint, tail)) = after.split_once('>') else { break };
            spans.push(Span::raw(before.to_string()));
            spans.push(Span::styled(format!("<{}>", hint), key));
            rest = tail;
        }
        spans.push(Span::raw(rest.to_string()));

        Clear.render(area, buf);
        Paragraph::new(Line::from(spans))
            .style(Style::default().fg(self.theme.resolve(&self.theme.foreground)))
            .wrap(Wrap { trim: true })
            .block(
                self.pane_block(true)
                    // marker rides the border, not the text
                    .title(Line::from(marker).fg(self.pane_accent(true)).bold())
                    .padding(Padding::horizontal(1))
                    .style(Style::default().bg(
                        self.theme.resolve_opt(&self.theme.background).unwrap_or(Color::Reset),
                    )),
            )
            .render(area, buf);
    }

    /// The key the user has bound to `action`, for the instruction footers.
    pub(crate) fn key_hint(&self, action: &Action, fallback: &str) -> String {
        crate::help::key_hint(&self.keymap, action, fallback)
    }

    /// This is the main render function for rataui. It's called every frame.
    pub fn render_frame(&mut self, frame: &mut Frame) {
        if let Some(background) = self.theme.resolve_opt(&self.theme.background) {
            let background_block = Block::default().style(Style::default().bg(background));
            frame.render_widget(background_block, frame.area());
        }

        if self.zen_mode {
            self.render_zen(frame);
            self.render_notification(frame.area(), frame.buffer_mut());
            if self.show_help {
                render_help_modal(
                    frame,
                    frame.area(),
                    &self.keymap,
                    &self.keymap_error,
                    &mut self.state.help_scroll_state,
                    self.border_type,
                    &self.theme,
                    &self.help_search,
                    self.help_searching,
                );
            }
            return;
        }

        let app_container = Layout::default()
            .direction(Direction::Vertical)
            .constraints(vec![Constraint::Min(1), Constraint::Percentage(100)])
            .split(frame.area());

        // render tabs
        self.render_tabs(app_container[0], frame.buffer_mut());

        match self.state.active_tab {
            ActiveTab::Library => {
                self.render_home(app_container[1], frame);
            }
            ActiveTab::Albums => {
                self.render_home(app_container[1], frame);
            }
            ActiveTab::Playlists => {
                self.render_playlists(app_container[1], frame);
            }
            ActiveTab::Search => {
                self.render_search(app_container[1], frame);
            }
        }
        self.render_notification(frame.area(), frame.buffer_mut());

        if self.show_help {
            render_help_modal(
                frame,
                frame.area(),
                &self.keymap,
                &self.keymap_error,
                &mut self.state.help_scroll_state,
                self.border_type,
                &self.theme,
                &self.help_search,
                self.help_searching,
            );
        }
    }

    fn render_tabs(&self, area: Rect, buf: &mut Buffer) {
        // split the area into left and right
        let tabs_layout = Layout::default()
            .direction(Direction::Horizontal)
            .constraints(vec![
                Constraint::Percentage(70),
                Constraint::Percentage(30),
                Constraint::Min(15),
            ])
            .split(area);

        let is_vertical = self.layout_mode.is_vertical(area.width, self.vertical_threshold);
        let mut labels: Vec<String> = if is_vertical {
            ["Lib", "Alb", "Plst", "Srch"].iter().map(|s| s.to_string()).collect()
        } else {
            self.tab_labels.to_vec()
        };
        // still "Genres" inside a genre; the pane title has the rest
        let view = self.state.album_facet.as_ref().map_or(self.state.album_view, |f| f.view());
        let album_tab = if is_vertical { view.short_name() } else { view.name() };
        labels[1] = labels[1].replacen(if is_vertical { "Alb" } else { "Albums" }, album_tab, 1);

        Tabs::new(labels)
            .style(Style::default().fg(self.theme.resolve(&self.theme.tab_inactive_foreground)))
            .highlight_style(
                Style::default().fg(self.theme.resolve(&self.theme.tab_active_foreground)),
            )
            .select(self.state.active_tab as usize)
            .divider(&self.symbols.dot)
            .padding(" ", " ")
            .render(tabs_layout[0], buf);

        self.render_status_bar(tabs_layout[1], tabs_layout[2], buf, false);
    }

    pub(crate) fn render_status_bar(
        &self,
        status_area: Rect,
        volume_area: Rect,
        buf: &mut Buffer,
        dim: bool,
    ) {
        let dim_mod = if dim { Modifier::DIM } else { Modifier::empty() };
        let mut status_bar: Vec<Span> = vec![];

        if self.mpv_handle.dead.load(Ordering::Relaxed) {
            status_bar.push(Span::raw("please restart").fg(Color::Red));
        }

        if self.network_quality == NetworkQuality::CzechTrain {
            status_bar
                .push(Span::raw("slow network").fg(self.theme.resolve(&self.theme.foreground_dim)));
        }
        if self.client.is_none() {
            status_bar.push(
                Span::raw("offline").fg(self.theme.resolve(&self.theme.foreground_secondary)),
            );
        }

        if self.db_updating {
            let text = match &self.update_progress {
                None | Some((UpdateStage::Fetching, _)) => "Sync starting".to_string(),
                Some((stage, progress)) => match progress {
                    Some(p) => format!("Sync {} {:.0}%", stage.label(), p * 100.0),
                    None => format!("Sync {}", stage.label()),
                },
            };
            let text = if self.syncing_library_change {
                format!("Library changed · {}", text)
            } else {
                text
            };
            let updating = format!("{} {}", self.spinner_stages[self.spinner], text);
            status_bar.push(Span::raw(updating).fg(self.theme.primary_color));
        }

        if let Some(timer) = &self.sleep_timer {
            let (label, color) = match timer {
                SleepTimer::At(deadline) => {
                    let remaining = deadline.saturating_duration_since(Instant::now());

                    let total_secs = remaining.as_secs();
                    let mins = total_secs / 60;
                    let secs = total_secs % 60;

                    let fading = total_secs <= 20;

                    let label = if total_secs >= 120 {
                        format!("({} in {} min)", self.symbols.sleep, mins)
                    } else {
                        format!("({} {:02}:{:02})", self.symbols.sleep, mins, secs)
                    };

                    let color = if fading {
                        Color::Yellow
                    } else {
                        self.theme.resolve(&self.theme.foreground_secondary)
                    };

                    (label, color)
                }

                SleepTimer::EndOfTrack => (
                    format!("({} after track)", self.symbols.sleep),
                    self.theme.resolve(&self.theme.foreground_secondary),
                ),
            };

            status_bar.push(Span::raw(label).fg(color).bold());
        }

        if self.state.shuffle {
            status_bar.push(
                Span::raw(format!("{} shuffle", self.symbols.shuffle))
                    .fg(self.theme.resolve(&self.theme.foreground)),
            );
        }

        if self.transcoding.enabled {
            let t = &self.transcoding;
            let text = format!("{}·{}", t.container, t.bitrate);

            status_bar.push(Span::raw(text).fg(self.theme.resolve(&self.theme.foreground)));
        }

        let repeat_indicator = match self.preferences.repeat {
            Repeat::None => "",
            Repeat::One => "R1",
            Repeat::All => "R*",
            Repeat::Radio => match self.preferences.radio_mode {
                RadioMode::Random => "R~:Rand",
                RadioMode::Similar => "R~:Sim",
                RadioMode::Continues => "R~:Cont",
            },
        };

        status_bar.push(Span::raw(repeat_indicator).fg(self.theme.resolve(&self.theme.foreground)));

        let volume_color = match self.state.current_playback_state.volume {
            0..=100 => (
                self.theme.resolve(&self.theme.foreground),
                self.theme.resolve(&self.theme.progress_fill),
            ),
            101..=120 => (Color::Yellow, Color::Yellow),
            _ => (Color::Red, Color::Red),
        };

        let mut spaced = Vec::new();
        let mut iterator = status_bar.into_iter();
        if let Some(first) = iterator.next() {
            spaced.push(first);
            for span in iterator {
                if span.content.is_empty() {
                    continue;
                }
                spaced.push(Span::raw(" "));
                spaced.push(span);
            }
        }

        Paragraph::new(Line::from(spaced))
            .alignment(Alignment::Right)
            .wrap(Wrap { trim: false })
            .style(Style::default().add_modifier(dim_mod))
            .render(status_area, buf);

        LineGauge::default()
            .block(Block::default().padding(Padding::horizontal(1)))
            .filled_style(
                Style::default().fg(volume_color.1).add_modifier(Modifier::BOLD | dim_mod),
            )
            .label(
                Line::from(format!("{}%", self.state.current_playback_state.volume))
                    .style(Style::default().fg(volume_color.0).add_modifier(dim_mod)),
            )
            .unfilled_style(
                Style::default()
                    .fg(self.theme.resolve(&self.theme.progress_track))
                    .add_modifier(Modifier::BOLD | dim_mod),
            )
            .ratio((self.state.current_playback_state.volume as f64 / 100.0).clamp(0.0, 1.0))
            .render(volume_area, buf);
    }

    /// Makes auto_browse open whatever is under the cursor, even if the row index didn't change.
    pub(crate) fn rearm_auto_browse(&mut self) {
        self.auto_browse_armed_index = None;
    }

    /// When auto_browse is on, open the item (discography / album / playlist) the
    /// selection has been resting on. Focus stays on the list so you can keep scrolling.
    async fn handle_auto_browse(&mut self) {
        let Some(timeout) = self.auto_browse else {
            return;
        };

        let tab = self.state.active_tab;
        let in_context = self.state.active_section == ActiveSection::List
            && !self.locally_searching
            && self.popup.current_menu.is_none()
            && matches!(tab, ActiveTab::Library | ActiveTab::Albums | ActiveTab::Playlists);

        if !in_context {
            // disarm so returning to a browsable list starts a fresh timeout
            self.auto_browse_armed_index = None;
            self.auto_browse_armed_tab = None;
            return;
        }

        let selected = match tab {
            ActiveTab::Library => self.state.selected_artist.selected(),
            ActiveTab::Albums => self.state.selected_album.selected(),
            ActiveTab::Playlists => self.state.selected_playlist.selected(),
            _ => None,
        };

        // (re)arm when the selection moves or we switch to a different list
        if self.auto_browse_armed_index != selected || self.auto_browse_armed_tab != Some(tab) {
            self.auto_browse_armed_index = selected;
            self.auto_browse_armed_tab = Some(tab);
            self.auto_browse_since = Instant::now();
            self.auto_browse_handled = false;
            // with no timeout there is nothing to wait for, and returning would render a frame
            // with the previous item still marked as the open one
            if !timeout.is_zero() {
                return;
            }
        }

        // only act once per rest, so we don't re-rank the list every tick
        if self.auto_browse_handled || self.auto_browse_since.elapsed() < timeout {
            return;
        }
        self.auto_browse_handled = true;

        // resolve the selection against the filtered list and open it, unless already open
        match tab {
            ActiveTab::Library => {
                let indices =
                    search_ranked_indices(&self.artists, &self.state.artists_search_term, true);
                let id = selected
                    .and_then(|i| indices.get(i))
                    .and_then(|&idx| self.artists.get(idx))
                    .map(|a| a.id.clone());
                if let Some(id) = id.filter(|id| *id != self.state.current_artist.id) {
                    self.discography(&id).await;
                    self.state.selected_track.select(Some(0));
                }
            }
            ActiveTab::Albums => {
                let indices =
                    search_ranked_indices(&self.albums, &self.state.albums_search_term, true);
                let id = selected
                    .and_then(|i| indices.get(i))
                    .and_then(|&idx| self.albums.get(idx))
                    .map(|a| a.id.clone());
                if let Some(id) = id.filter(|id| {
                    *id != self.state.current_album.id && !album_groups::is_group_row(id)
                }) {
                    self.album_tracks(&id).await;
                    self.state.selected_album_track.select(Some(0));
                }
            }
            ActiveTab::Playlists => {
                let indices =
                    search_ranked_indices(&self.playlists, &self.state.playlists_search_term, true);
                let id = selected
                    .and_then(|i| indices.get(i))
                    .and_then(|&idx| self.playlists.get(idx))
                    .map(|p| p.id.clone());
                if let Some(id) = id.filter(|id| *id != self.state.current_playlist.id) {
                    self.playlist(&id, Some(200)).await;
                    self.state.selected_playlist_track.select(Some(0));
                }
            }
            _ => {}
        }

        // keep focus on the list; the openers move it to Tracks
        self.state.active_section = ActiveSection::List;
        self.dirty = true;
    }

    // debounced discography refresh, so scrolling through artists doesn't spam updates
    pub fn queue_discography_update(&mut self, artist_id: String) {
        self.pending_discography_update = Some((artist_id, Instant::now()));
    }

    // how long a queued refresh waits before we actually send it
    const UPDATE_DEBOUNCE: Duration = Duration::from_millis(750);

    // how long an uncached open has to settle before we hit the network for it.
    // stops fast scrolling (auto_browse) from spamming jellyfin with requests
    const FETCH_DEBOUNCE: Duration = Duration::from_millis(200);

    // pops the payload if it's settled and still current, clears it if stale
    fn take_ready_fetch<T>(
        pending: &mut Option<(T, u64, Instant)>,
        current_generation: u64,
    ) -> Option<T> {
        let (_, generation, queued_at) = pending.as_ref()?;
        if *generation != current_generation {
            *pending = None; // superseded by a newer request
            return None;
        }
        if queued_at.elapsed() < Self::FETCH_DEBOUNCE {
            return None;
        }
        pending.take().map(|(payload, ..)| payload)
    }

    // runs every tick, sends off whatever's finished debouncing
    async fn flush_debounced_requests(&mut self) {
        if self
            .pending_discography_update
            .as_ref()
            .is_some_and(|(_, queued_at)| queued_at.elapsed() >= Self::UPDATE_DEBOUNCE)
        {
            if let Some((artist_id, _)) = self.pending_discography_update.take() {
                let _ = self
                    .db
                    .cmd_tx
                    .send(Command::Update(UpdateCommand::Discography { artist_id }))
                    .await
                    .log_dbg("queue discography update");
            }
        }

        if let Some(artist_id) = Self::take_ready_fetch(
            &mut self.pending_discography_fetch,
            self.discography_load.generation,
        ) {
            if let Some(client) = self.client.clone() {
                let tx = self.db.status_tx.clone();
                let generation = self.discography_load.generation;
                self.discography_load.task = Some(tokio::spawn(async move {
                    let tracks = client.discography(&artist_id).await.ok();
                    let _ =
                        tx.send(Status::DiscographyFetched { generation, artist_id, tracks }).await;
                }));
            }
        }

        if let Some(album_id) =
            Self::take_ready_fetch(&mut self.pending_album_fetch, self.album_load.generation)
        {
            if let Some(client) = self.client.clone() {
                let tx = self.db.status_tx.clone();
                let generation = self.album_load.generation;
                self.album_load.task = Some(tokio::spawn(async move {
                    let tracks = client.album_tracks(&album_id).await.ok();
                    let _ = tx.send(Status::AlbumTracksFetched { generation, tracks }).await;
                }));
            }
        }

        if let Some((playlist_id, limit)) =
            Self::take_ready_fetch(&mut self.pending_playlist_fetch, self.playlist_load.generation)
        {
            if let Some(client) = self.client.clone() {
                let tx = self.db.status_tx.clone();
                let generation = self.playlist_load.generation;
                self.playlist_load.task = Some(tokio::spawn(async move {
                    let result = client.playlist(&playlist_id, limit).await.ok().map(|d| {
                        let incomplete = d.items.len() != d.total_record_count as usize;
                        (d.items, incomplete)
                    });
                    let _ = tx.send(Status::PlaylistFetched { generation, result }).await;
                }));
            }
        }
    }

    // fetches the discography of an artist, switches active section to tracks
    pub async fn discography(&mut self, id: &str) {
        // already open or loading? just take focus, don't refetch (DB might not have
        // cached the last fetch yet). a failed fetch leaves this empty so it can retry
        if !id.is_empty()
            && id == self.state.current_artist.id
            && (!self.tracks.is_empty() || self.discography_load.loading)
        {
            self.state.active_section = ActiveSection::Tracks;
            return;
        }

        self.discography_stale = false;
        let generation = self.discography_load.begin();
        self.tracks = vec![];
        self.collapsed_albums.clear();
        self.pending_reveal = None;

        if id.is_empty() {
            return;
        }

        // set up front so the loading header shows the artist name
        self.state.current_artist =
            self.artists.iter().find(|a| a.id == id).cloned().unwrap_or_default();

        // DB first (fast); if it's empty, fetch online off the UI loop
        match get_discography(&self.db.pool, id, self.client.as_ref()).await {
            Ok(tracks) if !tracks.is_empty() => {
                self.state.active_section = ActiveSection::Tracks;
                self.group_tracks_into_albums(tracks, None);
                self.apply_default_collapse();
                if self.client.is_some() {
                    self.discography_stale = true;
                    self.queue_discography_update(id.to_string());
                }
            }
            // db empty or errored, fetch queued for flush_debounced_requests
            _ => {
                if self.client.is_some() {
                    self.discography_load.loading = true;
                    self.state.active_section = ActiveSection::Tracks;
                    self.pending_discography_fetch =
                        Some((id.to_string(), generation, Instant::now()));
                } else {
                    // a catch-all for db errors
                    let _ = self
                        .db
                        .cmd_tx
                        .send(Command::Update(UpdateCommand::OfflineRepair))
                        .await
                        .log_dbg("offline repair");
                }
            }
        }
        self.state.tracks_scroll_state = ScrollbarState::new(self.track_view().len());
    }

    pub async fn album_tracks(&mut self, album_id: &String) {
        // already open (or loading)? just take focus (see discography for the why)
        if album_id == &self.state.current_album.id
            && (!self.album_tracks.is_empty() || self.album_load.loading)
        {
            self.state.active_section = ActiveSection::Tracks;
            return;
        }

        let generation = self.album_load.begin();
        self.album_tracks = vec![];

        // self.albums may be narrowed to a genre / year
        let album = match self.original_albums.iter().find(|a| a.id == *album_id).cloned() {
            Some(album) => album,
            None => {
                return;
            }
        };
        // set up front so the loading header shows the album name
        self.state.current_album = album.clone();

        // DB first (fast); if it's empty, fetch online off the UI loop
        match get_album_tracks(&self.db.pool, &album.id, self.client.as_ref()).await {
            Ok(tracks) if !tracks.is_empty() => {
                self.state.active_section = ActiveSection::Tracks;
                self.album_tracks = tracks;
            }
            // fetch queued for flush_debounced_requests
            _ => {
                if self.client.is_some() {
                    self.album_load.loading = true;
                    self.state.active_section = ActiveSection::Tracks;
                    self.pending_album_fetch = Some((album.id.clone(), generation, Instant::now()));
                } else {
                    let _ = self
                        .db
                        .cmd_tx
                        .send(Command::Update(UpdateCommand::OfflineRepair))
                        .await
                        .log_dbg("offline repair");
                }
            }
        }
        self.state.album_tracks_scroll_state = ScrollbarState::new(self.album_tracks.len());

        if self.client.is_none() {
            return;
        }

        // refresh the album artists' discographies in the background
        for artist in &album.album_artists {
            let _ = self
                .db
                .cmd_tx
                .send(Command::Update(UpdateCommand::Discography { artist_id: artist.id.clone() }))
                .await
                .log_dbg("queue discography update");
        }
    }

    pub async fn playlist(&mut self, album_id: &String, limit: Option<usize>) {
        // already open (or loading)? just take focus (see discography for the why)
        if album_id == &self.state.current_playlist.id
            && (!self.playlist_tracks.is_empty() || self.playlist_load.loading)
        {
            self.state.active_section = ActiveSection::Tracks;
            return;
        }

        self.playlist_incomplete = false;
        self.playlist_stale = false;
        let generation = self.playlist_load.begin();

        let playlist = match self.playlists.iter().find(|a| a.id == *album_id).cloned() {
            Some(playlist) => playlist,
            None => {
                return;
            }
        };
        self.playlist_tracks = vec![];
        // set up front so the loading header shows the playlist name
        self.state.current_playlist = playlist.clone();

        // DB first (fast); if it's empty, fetch online off the UI loop
        match get_playlist_tracks(&self.db.pool, &playlist.id, self.client.as_ref()).await {
            Ok(tracks) if !tracks.is_empty() => {
                self.state.active_section = ActiveSection::Tracks;
                self.playlist_tracks = tracks;
                self.renumber_playlist_positions();
            }
            // fetch queued for flush_debounced_requests
            _ => {
                if self.client.is_some() {
                    self.playlist_load.loading = true;
                    self.state.active_section = ActiveSection::Tracks;
                    self.pending_playlist_fetch =
                        Some(((playlist.id.clone(), limit), generation, Instant::now()));
                } else {
                    let _ = self
                        .db
                        .cmd_tx
                        .send(Command::Update(UpdateCommand::OfflineRepair))
                        .await
                        .log_dbg("offline repair");
                }
            }
        }
        self.state.playlist_tracks_scroll_state = ScrollbarState::new(self.playlist_tracks.len());

        if self.client.is_none() {
            return;
        }

        self.playlist_stale = true;
        let _ = self
            .db
            .cmd_tx
            .send(Command::Update(UpdateCommand::Playlist { playlist_id: playlist.id.clone() }))
            .await
            .log_dbg("queue playlist update");
    }
    async fn get_cover_art(
        &mut self,
        song: &Song,
        second_attempt: bool,
    ) -> std::result::Result<String, Box<dyn std::error::Error>> {
        if song.album_id.is_empty() {
            return Err(Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Album ID is empty",
            )));
        }
        let cover_dir = PathBuf::from(&self.cover_art_dir);

        // When track_based_art is on, prefer the song's own image; fall back to the album image.
        // When track_based_art is off, only look for the album image (no fallback needed).
        let preferred_id =
            if self.preferences.track_based_art { song.id.clone() } else { song.album_id.clone() };
        let secondary_id =
            if self.preferences.track_based_art { Some(song.album_id.clone()) } else { None };

        // Helper: scan the covers dir for a valid cached file matching the given ID.
        let find_cached = |id: &str| -> Option<String> {
            let Ok(files) = std::fs::read_dir(&cover_dir) else { return None };
            for file in files.flatten() {
                let file_name = file.file_name().to_string_lossy().to_string();
                if file_name.contains(id) {
                    let path = cover_dir.join(&file_name);
                    if let Ok(reader) = image::ImageReader::open(&path) {
                        if reader.decode().is_ok() {
                            return Some(file_name);
                        } else {
                            log::warn!("Cached cover art for {} was invalid, removing…", id);
                            let _ =
                                std::fs::remove_file(&path).log_warn("remove invalid cover art");
                        }
                    }
                }
            }
            None
        };

        // 1. Preferred image available → use it directly.
        if let Some(file_name) = find_cached(&preferred_id) {
            return Ok(file_name);
        }

        // 2. Secondary (album) image available → show it immediately while the preferred
        //    image downloads in the background.
        if let Some(ref secondary) = secondary_id {
            if let Some(file_name) = find_cached(secondary) {
                if !second_attempt {
                    let _ = self
                        .db
                        .cmd_tx
                        .send(Command::Download(DownloadCommand::CoverArt {
                            item_id: preferred_id,
                        }))
                        .await
                        .log_dbg("queue cover art download");
                }
                return Ok(file_name);
            }
        }

        // 3. Nothing cached → trigger download of the preferred image and wait for it.
        if !second_attempt {
            let _ = self
                .db
                .cmd_tx
                .send(Command::Download(DownloadCommand::CoverArt { item_id: preferred_id }))
                .await
                .log_dbg("queue cover art download");
        }

        Err(Box::new(std::io::Error::new(std::io::ErrorKind::NotFound, "Artwork not found")))
    }

    pub fn get_image_buffer(img: image::DynamicImage) -> (Vec<u8>, color_thief::ColorFormat) {
        let rgba = img.to_rgba8();
        (rgba.to_vec(), color_thief::ColorFormat::Rgba)
    }

    fn write_accent_color_file(color: Color) {
        let Color::Rgb(r, g, b) = color else {
            return;
        };

        let Some(data_dir) = data_dir() else {
            log::debug!("Could not write accent color file: data dir not available");
            return;
        };

        let path = data_dir.join("jellyfin-tui").join("accent_color");
        if let Some(parent) = path.parent() {
            if let Err(err) = std::fs::create_dir_all(parent) {
                log::debug!(
                    "Could not write accent color file (create dir {}): {}",
                    parent.display(),
                    err
                );
                return;
            }
        }

        if let Err(err) = std::fs::write(&path, format!("#{:02x}{:02x}{:02x}", r, g, b)) {
            log::debug!("Could not write accent color file ({}): {}", path.display(), err);
        }
    }

    fn grab_primary_color(&mut self, p: &str) {
        if !self.auto_color {
            return;
        }
        let img = match image::open(p) {
            Ok(img) => img,
            Err(_) => return,
        };
        let (buffer, color_type) = Self::get_image_buffer(img);
        if let Ok(colors) = color_thief::get_palette(&buffer, color_type, 10, 8) {
            // // resolve theme background, or default black/white depending on dark
            // let bg = self.theme.resolve_opt(&self.theme.background).unwrap_or_else(|| {
            //     if self.theme.dark {
            //         Color::Black
            //     } else {
            //         Color::White
            //     }
            // });
            //
            // let bg_brightness = match bg {
            //     Color::Rgb(r, g, b) => 0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32,
            //     Color::Black => 0.0,
            //     Color::White => 255.0,
            //     _ => if self.theme.dark { 0.0 } else { 255.0 },
            // };

            let mut prominent_color = colors
                .iter()
                .filter(|color| {
                    // filter out too dark or light colors
                    let brightness =
                        0.299 * color.r as f32 + 0.587 * color.g as f32 + 0.114 * color.b as f32;
                    if self.theme.dark {
                        brightness > 50.0 && brightness < 200.0
                    } else {
                        brightness > 20.0 && brightness < 150.0
                    }
                })
                .max_by_key(|color| {
                    let maxc = color.r.max(color.g).max(color.b) as i32;
                    let minc = color.r.min(color.g).min(color.b) as i32;
                    let contrast = maxc - minc;

                    // saturation = (contrast / maxc) in 0..1 range
                    let saturation =
                        if maxc == 0 { 0.0 } else { (maxc - minc) as f32 / maxc as f32 };
                    let sat_bonus = (saturation * 10.0) as i32;

                    // penalize mid-tone orange (r > g > b) a bit (I'm an orange hater)
                    let brightness =
                        0.299 * color.r as f32 + 0.587 * color.g as f32 + 0.114 * color.b as f32;
                    let orangey = color.r > color.g
                        && color.g > color.b
                        && (color.r as i32 - color.b as i32) > 40;
                    let midtone = brightness > 80.0 && brightness < 180.0;
                    let penalty = if orangey && midtone { -50 } else { 0 };
                    let near_white_penalty =
                        if brightness > 200.0 && saturation < 0.118 { -180 } else { 0 };

                    contrast + penalty + sat_bonus + near_white_penalty
                })
                .unwrap_or(&colors[0]);

            // last ditch effort to avoid gray colors
            let maxc = prominent_color.r.max(prominent_color.g).max(prominent_color.b) as i32;
            let minc = prominent_color.r.min(prominent_color.g).min(prominent_color.b) as i32;
            let contrast = maxc - minc;
            let near_gray = (prominent_color.r as i32 - prominent_color.g as i32).abs() < 15
                && (prominent_color.g as i32 - prominent_color.b as i32).abs() < 15
                || (maxc > 0 && (contrast as f32 / maxc as f32) < 0.20);

            if near_gray {
                if let Some(c) = colors.iter().max_by_key(|c| {
                    let maxc = c.r.max(c.g).max(c.b) as i32;
                    let minc = c.r.min(c.g).min(c.b) as i32;
                    maxc - minc
                }) {
                    prominent_color = c;
                }
            }

            let max_chan = prominent_color.r.max(prominent_color.g).max(prominent_color.b);
            let scale = if max_chan == 0 { 1.0 } else { 255.0 / max_chan as f32 };
            let mut r = (prominent_color.r as f32 * scale) as u8;
            let mut g = (prominent_color.g as f32 * scale) as u8;
            let mut b = (prominent_color.b as f32 * scale) as u8;

            // enhance contrast against black and white
            let brightness = 0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32;

            if self.theme.dark {
                if brightness < 80.0 {
                    r = r.saturating_add(50);
                    g = g.saturating_add(50);
                    b = b.saturating_add(50);
                }
            } else if brightness > 200.0 {
                r = r.saturating_sub(50);
                g = g.saturating_sub(50);
                b = b.saturating_sub(50);
            } else if brightness < 40.0 {
                // ensure it's not *too* close to black
                r = r.saturating_add(30);
                g = g.saturating_add(30);
                b = b.saturating_add(30);
            }

            let color = Color::Rgb(r, g, b);
            self.theme.set_primary_color(color);
            Self::write_accent_color_file(color);
        } else {
            let fallback = self.theme.resolve(&self.theme.accent);
            self.theme.set_primary_color(fallback);
            Self::write_accent_color_file(fallback);
        }
    }

    pub fn save_state(&mut self) {
        let persist = self.config.get("persist").and_then(|a| a.as_bool()).unwrap_or(true);
        if !persist {
            return;
        }
        self.record_selected_track_id();
        let _ = self.state.save(&self.server_id, self.client.is_none()).log_err("save state");
    }

    pub async fn load_state(&mut self) -> std::result::Result<(), Box<dyn std::error::Error>> {
        self.last_term_size = crossterm::terminal::size()?;

        self.state.artists_scroll_state = ScrollbarState::new(self.artists.len());
        self.state.active_section = ActiveSection::List;
        self.state.selected_artist.select_first();
        self.state.selected_album.select_first();
        self.state.selected_playlist.select_first();

        let persist = self.config.get("persist").and_then(|a| a.as_bool()).unwrap_or(true);
        if !persist {
            self.reorder_lists();
            return Ok(());
        }

        let offline = self.client.is_none();
        match State::load(&self.server_id, offline) {
            Ok(state) => {
                self.state = state;
            }
            Err(e) => {
                log::warn!("Failed to load previous state. Starting fresh. Error: {:?}", e);
                self.reorder_lists();
                return Ok(());
            }
        }

        let mut needs_repair = false;
        self.state.queue.retain(|song| match helpers::normalize_mpvsafe_url(&song.url) {
            Ok(_) => true,
            Err(e) => {
                log::warn!("Removed song with invalid URL '{}': {:?}", song.url, e);
                if e.to_string().contains("No such file or directory") {
                    needs_repair = true;
                }
                false
            }
        });
        if needs_repair {
            let _ = self
                .db
                .cmd_tx
                .send(Command::Update(UpdateCommand::OfflineRepair))
                .await
                .log_dbg("offline repair");
        }

        self.reorder_lists();

        // do not restore to an open popup
        if self.state.active_section == ActiveSection::Popup {
            self.state.active_section = ActiveSection::List;
            self.state.last_section = ActiveSection::List;
        }

        // set the previous song as current
        if let Some(current_song) =
            self.state.queue.get(self.state.current_playback_state.current_index).cloned()
        {
            self.active_song_id = current_song.id.clone();
            let _ = self
                .db
                .cmd_tx
                .send(Command::Update(UpdateCommand::SongPlayed {
                    track_id: current_song.id.clone(),
                }))
                .await
                .log_dbg("song played");
            self.update_cover_art(&current_song, false, false).await;
        }
        // load lyrics
        self.set_lyrics().await?;

        self.buffering = true;

        let current_artist_id = self.state.current_artist.id.clone();
        let current_album_id = self.state.current_album.id.clone();
        let current_playlist_id = self.state.current_playlist.id.clone();

        let selected_track_id = self.state.selected_track_id.clone();
        let playlist_track_index = self.state.selected_playlist_track.selected().unwrap_or(0);
        let album_track_index = self.state.selected_album_track.selected().unwrap_or(0);

        self.discography(&current_artist_id).await;
        self.album_tracks(&current_album_id).await;
        self.playlist(&current_playlist_id, Some(200)).await;

        // Ensure correct scrollbar state and selection
        self.reposition_cursor(&current_artist_id, Selectable::Artist);
        self.reposition_cursor(&current_playlist_id, Selectable::Playlist);
        self.reposition_cursor(&current_album_id, Selectable::Album);

        self.reveal_track(&selected_track_id);
        self.playlist_track_select_by_index(playlist_track_index);
        self.album_track_select_by_index(album_track_index);

        if let Some(ref controls) = self.controls {
            controls.update(
                media_controls::NowPlaying::new()
                    .volume(self.state.current_playback_state.volume as f64 / 100.0),
            );
        }

        // handle expired session token in urls
        if let Some(client) = self.client.as_mut() {
            for song in &mut self.state.queue {
                song.url = client.song_url_sync(&song.id, Some(&self.transcoding));
            }
        }

        let _ = self.start_new_queue().await.log_err("initialize mpv queue");

        self.mpv_handle.play_index(self.state.current_playback_state.current_index).await;
        self.mpv_handle.set_volume(self.state.current_playback_state.volume).await;
        self.mpv_handle.set_repeat(self.preferences.repeat).await;

        self.pause().await;

        if let Some(song) = self.state.queue.get(self.state.current_playback_state.current_index) {
            let _ = self.set_window_title(Some(song)).log_dbg("set window title");

            if self.state.current_playback_state.position > 0.1 {
                self.hard_seek_target = Some(self.state.current_playback_state.position);
                self.mpv_handle
                    .hard_seek(self.state.current_playback_state.position, song.url.clone())
                    .await;
                self.buffering = true;
            }
        }

        Ok(())
    }

    pub async fn exit(&mut self) {
        self.save_state();
        if let Some(ref controls) = self.controls {
            controls.update(
                media_controls::NowPlaying::new().status(media_controls::PlaybackStatus::Stopped),
            );
        }
        if let Some((discord_tx, ..)) = &self.discord {
            let _ = discord_tx
                .try_send(crate::discord::DiscordCommand::Stopped)
                .log_dbg("discord stopped");
        }
        let _ = self.preferences.save().log_err("save preferences");
        if let Some(client) = self.client.as_mut() {
            let _ = client.stopped(None, None).await.log_err("send stopped event");
        }
        let _ = self.set_window_title(None).log_dbg("clear window title");
        self.exit = true;
    }
}
