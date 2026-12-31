use crate::helpers::LogErr;
use crate::tui::Song;
use discord_rich_presence::activity::StatusDisplayType;
use discord_rich_presence::{activity, DiscordIpc, DiscordIpcClient};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{Receiver, Sender};

const MB_RETRY_BACKOFF: Duration = Duration::from_secs(5);
const RECONNECT_INTERVAL: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DiscordArt {
    Off,
    Local,
    MusicBrainz,
}

pub enum DiscordCommand {
    Playing {
        track: Box<Song>,
        percentage_played: f64,
        server_url: Option<String>,
        paused: bool,
        art: DiscordArt,
        status_display_type: StatusDisplayType,
    },
    Stopped,
}

/// Discord presence starts only if a discord id is set in the config.
pub fn spawn_from_config(
    config: &serde_yaml::Value,
) -> Option<(Sender<DiscordCommand>, tokio::time::Instant, DiscordArt, StatusDisplayType)> {
    let discord_id = config.get("discord").and_then(|d| d.as_u64())?;
    let art_mode = match config.get("discord_art") {
        None => DiscordArt::MusicBrainz,
        Some(v) if v.as_str() == Some("musicbrainz") => DiscordArt::MusicBrainz,
        Some(v) if v.as_str() == Some("local") || v.as_bool() == Some(true) => DiscordArt::Local,
        _ => DiscordArt::Off,
    };
    let display_type = config.get("discord_status").and_then(|d| d.as_str()).unwrap_or("state");
    let status_display_type = match display_type {
        "name" => StatusDisplayType::Name,
        "state" => StatusDisplayType::State,
        "details" => StatusDisplayType::Details,
        _ => {
            println!(" ! Invalid discord_status_display value. Defaulting to 'state'.");
            StatusDisplayType::State
        }
    };
    let (cmd_tx, cmd_rx) = tokio::sync::mpsc::channel::<DiscordCommand>(100);
    std::thread::spawn(move || {
        t_discord(cmd_rx, discord_id);
    });
    Some((cmd_tx, tokio::time::Instant::now(), art_mode, status_display_type))
}

pub fn t_discord(mut rx: Receiver<DiscordCommand>, client_id: u64) {
    let mut drpc: Option<DiscordIpcClient> = None;

    let mut last_track_id = String::new();
    let mut last_start_time: Option<chrono::DateTime<chrono::Local>> = None;
    let mut last_mb_album_id = String::new();
    let mut last_mb_art_url: Option<String> = None;
    // album whose lookup failed and when to retry it
    let mut mb_retry: Option<(String, Instant)> = None;
    // fresh connection per lookup, lookups are rare and idle ones can go stale
    let mb_client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(5))
        .pool_max_idle_per_host(0)
        .build()
        .ok();

    try_connect(&mut drpc, client_id);
    let mut last_connect_attempt = Instant::now();

    while let Some(mut cmd) = rx.blocking_recv() {
        while let Ok(newer) = rx.try_recv() {
            cmd = newer;
        }
        if drpc.is_none() {
            if last_connect_attempt.elapsed() >= RECONNECT_INTERVAL {
                last_connect_attempt = Instant::now();
                try_connect(&mut drpc, client_id);
            }
            if drpc.is_none() {
                continue;
            }
        }
        match cmd {
            DiscordCommand::Playing {
                track,
                percentage_played,
                server_url,
                paused,
                art,
                status_display_type,
            } => {
                let duration_secs = (track.run_time_ticks as f64 / 10_000_000f64)
                    .clamp(0.0, 60.0 * 60.0 * 24.0 * 7.0); // 7 day max for sanity, it overflowed before

                let percentage_played = percentage_played.clamp(0.0, 1.0);

                let elapsed_secs = (duration_secs * percentage_played).round() as i64;

                let elapsed = chrono::Duration::try_seconds(elapsed_secs)
                    .unwrap_or_else(|| chrono::Duration::seconds(0));

                let total = chrono::Duration::try_seconds(duration_secs.round() as i64)
                    .unwrap_or_else(|| chrono::Duration::seconds(0));

                let start_time = if track.id != last_track_id {
                    let start = chrono::Local::now() - elapsed;

                    last_track_id = track.id.clone();
                    last_start_time = Some(start);

                    start
                } else {
                    let expected = chrono::Local::now() - elapsed;

                    let should_resync = last_start_time
                        .map(|old| (old - expected).num_seconds().abs() > 2)
                        .unwrap_or(true);

                    if should_resync {
                        last_start_time = Some(expected);
                        expected
                    } else {
                        last_start_time.unwrap()
                    }
                };

                let end_time = start_time + total;

                let state = track.artist.chars().take(128).collect::<String>();

                // Note: Images cover-placeholder, paused and playing need to be registered
                // on Discord's dev portal to show up in the Rich Presence.
                let mut assets = activity::Assets::new();

                let art_url: Option<String> = match art {
                    DiscordArt::Off => None,
                    DiscordArt::Local => server_url.as_deref().map(|url| {
                        format!(
                            "{}/Items/{}/Images/Primary?fillHeight=480&fillWidth=480",
                            url, track.album_id
                        )
                    }),
                    DiscordArt::MusicBrainz => {
                        let backing_off = mb_retry.as_ref().is_some_and(|(album, t)| {
                            *album == track.album_id && Instant::now() < *t
                        });
                        if track.album_id != last_mb_album_id && !backing_off {
                            match resolve_musicbrainz_cover(&track, mb_client.as_ref()) {
                                Ok(url) => {
                                    mb_retry = None;
                                    last_mb_art_url = url;
                                    last_mb_album_id = track.album_id.clone();
                                }
                                Err(()) => {
                                    log::warn!("MusicBrainz lookup failed for {}", track.album);
                                    mb_retry = Some((
                                        track.album_id.clone(),
                                        Instant::now() + MB_RETRY_BACKOFF,
                                    ));
                                }
                            }
                        }
                        if track.album_id == last_mb_album_id {
                            last_mb_art_url.clone()
                        } else {
                            None
                        }
                    }
                };

                assets = match &art_url {
                    Some(url) => assets.large_image(url.as_str()),
                    None => assets.large_image("cover-placeholder"),
                }
                // This is supposed to only be shown when hovering over the large image in the status.
                // However, Discord also seems to show it as a third regular line of text now.
                .large_text(track.album.chars().take(128).collect::<String>());

                assets = if paused {
                    assets.small_image("paused").small_text("Paused")
                } else {
                    assets.small_image("playing").small_text("Playing")
                };

                let mut activity = activity::Activity::new()
                    .activity_type(activity::ActivityType::Listening)
                    .status_display_type(status_display_type)
                    .state(state.as_str())
                    .details(track.name)
                    .assets(assets);

                // Don't show timestamp if the song is paused, since Discord will continue counting up otherwise
                activity = if paused {
                    activity
                } else {
                    let ts = activity::Timestamps::new()
                        .start(start_time.timestamp())
                        .end(end_time.timestamp());
                    activity.timestamps(ts)
                };

                let send_result = drpc
                    .as_mut()
                    .ok_or_else(|| "Discord IPC not connected".to_string())
                    .and_then(|c| c.set_activity(activity).map_err(|e| e.to_string()));

                if let Err(e) = send_result {
                    log::debug!("Failed to set Discord activity: {}", e);
                    disconnect(&mut drpc);
                }
            }
            DiscordCommand::Stopped => {
                let cleared = drpc.as_mut().map(|c| {
                    c.clear_activity().or_else(|_| c.set_activity(activity::Activity::new()))
                });
                if let Some(Err(e)) = cleared {
                    log::debug!("Failed to clear Discord activity: {}", e);
                    disconnect(&mut drpc);
                }
            }
        }
    }
    log::info!("Discord command receiver closed, stopping Discord RPC client.");
    if let Some(mut c) = drpc.take() {
        let _ = c.clear_activity().log_dbg("discord clear activity on exit");
        let _ = c.close().log_dbg("discord close on exit");
    }
}

// Ok(Some) = found, Ok(None) = not found, Err = transient failure (network, rate limit)
fn resolve_musicbrainz_cover(
    track: &Song,
    client: Option<&reqwest::blocking::Client>,
) -> Result<Option<String>, ()> {
    if let Some(mbid) = &track.musicbrainz_album_id {
        let url = format!("https://musicbrainz.org/ws/2/release/{}", mbid);
        let release = client.and_then(|c| mb_get(c, &url, &[("inc", "release-groups")]).ok());
        return Ok(release
            .flatten()
            .and_then(|r| cover_art_url(&r))
            .or_else(|| Some(format!("https://coverartarchive.org/release/{}/front-500", mbid))));
    }
    let client = client.ok_or(())?;
    let query = format!(
        "release:\"{}\" AND artist:\"{}\"",
        lucene_escape(&track.album),
        lucene_escape(&track.artist)
    );
    let json = mb_get(
        client,
        "https://musicbrainz.org/ws/2/release/",
        &[("query", &query), ("limit", "1")],
    )?;
    Ok(json.and_then(|j| cover_art_url(&j["releases"][0])))
}

// Err only when worth backing off; any other failure is a miss for this album
fn mb_get(
    client: &reqwest::blocking::Client,
    url: &str,
    params: &[(&str, &str)],
) -> Result<Option<serde_json::Value>, ()> {
    // MusicBrainz's global rate limit answers 503 at random, a retry usually gets through
    for attempt in 0..3 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_secs(1));
        }
        let Ok(resp) = client
            .get(url)
            .header(
                "User-Agent",
                concat!(
                    "jellyfin-tui/",
                    env!("CARGO_PKG_VERSION"),
                    " ( https://github.com/dhonus/jellyfin-tui )"
                ),
            )
            .query(params)
            .query(&[("fmt", "json")])
            .send()
        else {
            continue;
        };
        let status = resp.status();
        if status.is_server_error() || status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            continue;
        }
        if !status.is_success() {
            return Ok(None);
        }
        return Ok(resp.json().ok());
    }
    Err(())
}

// release-group art is the canonical cover; a single release's "front" may be e.g. an obi scan
fn cover_art_url(release: &serde_json::Value) -> Option<String> {
    let (kind, id) = match release["release-group"]["id"].as_str() {
        Some(rg) => ("release-group", rg),
        None => ("release", release["id"].as_str()?),
    };
    Some(format!("https://coverartarchive.org/{}/{}/front-500", kind, id))
}

fn lucene_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn disconnect(drpc: &mut Option<DiscordIpcClient>) {
    if let Some(mut c) = drpc.take() {
        let _ = c.close().log_dbg("discord close on disconnect");
    }
}

fn try_connect(drpc: &mut Option<DiscordIpcClient>, client_id: u64) {
    disconnect(drpc);
    let app_id = client_id.to_string();
    let mut client = DiscordIpcClient::new(&app_id);
    match client.connect() {
        Ok(()) => {
            *drpc = Some(client);
            log::info!("Discord RPC connected.");
        }
        Err(e) => log::debug!("Discord RPC connect failed: {e}"),
    }
}
