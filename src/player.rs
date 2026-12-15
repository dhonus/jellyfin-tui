use crate::client::RemoteCommand;
use crate::database::database::{Command, JellyfinCommand};
use crate::database::extension::get_tracks_by_ids;
use crate::helpers::LogErr;
use crate::keyboard::ActiveSection;
use crate::mpv::SeekFlag;
use crate::popup::{PopupMenu, ShuffleConfig};
use crate::tui::{App, RadioMode, Repeat, SleepTimer};
use media_controls::LoopStatus;
use std::time::Duration;
use tokio::time::Instant;

const SLEEP_TIMER_FADE_SECS: f64 = 20.0;

impl App {
    // WS command handling
    pub async fn handle_remote_commands(&mut self) {
        let mut pending = Vec::new();

        if let Some(rx) = &mut self.client_ws_rx {
            while let Ok(cmd) = rx.try_recv() {
                pending.push(cmd);
            }
        }

        for cmd in pending {
            match cmd {
                RemoteCommand::KeepAlive(_) => {}

                RemoteCommand::LibraryChanged { ids } => {
                    // playlist edits, ours included, come back as library changes
                    let playlists_only =
                        ids.iter().all(|id| self.original_playlists.iter().any(|p| p.id == *id));
                    log::info!(
                        "Library changed on the server: {} items{}",
                        ids.len(),
                        if playlists_only { ", playlists only, ignored" } else { "" }
                    );
                    if !playlists_only {
                        self.library_changed_at = Some(std::time::Instant::now());
                    }
                }

                RemoteCommand::SetVolume(vol) => {
                    self.state.current_playback_state.volume = vol;
                    self.mpv_handle.set_volume(vol).await;
                    if let Some(ref controls) = self.controls {
                        controls
                            .update(media_controls::NowPlaying::new().volume(vol as f64 / 100.0));
                    }
                }

                RemoteCommand::PlayItems { ids, start_index, .. } => {
                    let cached = get_tracks_by_ids(&self.db.pool, &ids).await.unwrap_or_default();

                    let cached_ids: std::collections::HashSet<_> =
                        cached.iter().map(|t| t.id.as_str()).collect();

                    let missing_ids: Vec<String> = ids
                        .iter()
                        .filter(|id| !cached_ids.contains(id.as_str()))
                        .cloned()
                        .collect();

                    let mut all = cached;

                    if !missing_ids.is_empty() {
                        let fetched = self
                            .client
                            .as_ref()
                            .unwrap()
                            .tracks_by_ids(&missing_ids)
                            .await
                            .unwrap_or_default();

                        all.extend(fetched);
                    }

                    log::info!(
                        "PlayItems: {} total, {} resolved, {} missing fetched",
                        ids.len(),
                        all.len(),
                        missing_ids.len()
                    );

                    let mut by_id: std::collections::HashMap<_, _> =
                        all.into_iter().map(|t| (t.id.clone(), t)).collect();

                    let tracks: Vec<_> = ids.iter().filter_map(|id| by_id.remove(id)).collect();

                    self.initiate_main_queue(&tracks, 0).await;

                    self.mpv_handle.play_index(start_index).await;
                }

                RemoteCommand::PlayPause => self.play_pause().await,

                RemoteCommand::Stop => {
                    self.stop().await;
                }

                RemoteCommand::NextTrack => {
                    self.next().await;
                }
                RemoteCommand::PreviousTrack => {
                    self.previous().await;
                }

                RemoteCommand::Seek(ticks) => {
                    let secs = ticks as f64 / 10_000_000.0;
                    self.notify_mpris_seek(secs);
                    self.mpv_handle.seek(secs, SeekFlag::Absolute).await;
                }
            }
        }
    }

    pub async fn play(&mut self) {
        if !self.paused || self.stopped {
            return;
        }
        self.mpv_handle.play().await;
        self.paused = false;
        // mpv sends nothing while paused, so the anchor is from before it - interpolating off it
        // would hand the lyrics the whole pause at once
        self.position_updated_at = tokio::time::Instant::now();

        let _ = self.handle_discord(true).await.log_dbg("discord update");
        let _ = self.report_progress_if_needed().await.log_dbg("report progress");

        self.update_mpris_position(self.state.current_playback_state.position);
    }

    pub async fn pause(&mut self) {
        if self.paused || self.stopped {
            return;
        }
        self.mpv_handle.pause().await;
        self.paused = true;

        let _ = self.handle_discord(true).await.log_dbg("discord update");
        let _ = self.report_progress_if_needed().await.log_dbg("report progress");

        self.update_mpris_position(self.state.current_playback_state.position);
    }

    pub async fn play_pause(&mut self) {
        if self.paused {
            self.play().await;
        } else {
            self.pause().await;
        }
    }

    pub async fn stop(&mut self) {
        self.stopped = true;
        self.paused = true;
        self.mpv_handle.stop().await;
        self.state.queue.clear();
        self.lyrics = None;
        self.clear_cover_art();
        let _ = self.handle_discord(true).await.log_dbg("discord update");
        self.update_mpris_position(self.state.current_playback_state.position);
        if self.reports(&self.active_song_id) {
            let _ = self
                .db
                .cmd_tx
                .send(Command::Jellyfin(JellyfinCommand::Stopped {
                    id: Some(self.active_song_id.clone()),
                    position_ticks: Some(
                        self.state.current_playback_state.position as u64 * 10_000_000,
                    ),
                }))
                .await
                .log_dbg("stopped report");
        }
    }

    pub async fn reset(&mut self) {
        self.stop().await;
        self.state = crate::helpers::State::new();
        self.state.selected_artist.select_first();
        self.state.selected_track.select_first();
        self.state.selected_playlist.select_first();
        self.state.selected_playlist_track.select_first();
        self.state.selected_album.select_first();
        self.state.selected_album_track.select_first();

        self.state.artists_scroll_state =
            self.state.artists_scroll_state.content_length(self.artists.len());
        self.state.albums_scroll_state =
            self.state.albums_scroll_state.content_length(self.albums.len());
        self.state.playlists_scroll_state =
            self.state.playlists_scroll_state.content_length(self.playlists.len());

        self.tracks.clear();
        self.album_tracks.clear();
        self.playlist_tracks.clear();
    }

    pub async fn toggle_transcoding(&mut self) {
        if self.client.is_none() {
            return;
        }
        self.transcoding.enabled = !self.transcoding.enabled;
        self.preferences.transcoding = self.transcoding.enabled;
        let _ = self.preferences.save().log_err("save preferences");
    }

    pub async fn next(&mut self) {
        if self.stopped {
            return;
        }
        self.song_changed = true;
        self.mpv_handle.next().await;
        self.play().await;
        self.update_mpris_position(0.0);
        if self.reports(&self.active_song_id) {
            let _ = self
                .db
                .cmd_tx
                .send(Command::Jellyfin(JellyfinCommand::Stopped {
                    id: Some(self.active_song_id.clone()),
                    position_ticks: Some(
                        self.state.current_playback_state.position as u64 * 10_000_000,
                    ),
                }))
                .await
                .log_dbg("stopped report");
        }
    }

    pub async fn previous(&mut self) {
        if self.stopped {
            return;
        }
        self.song_changed = true;
        self.mpv_handle.previous(self.state.current_playback_state.position).await;
        self.update_mpris_position(0.0);
    }

    pub async fn cycle_repeat_mode(&mut self) {
        let mut loop_status = LoopStatus::None;
        match self.preferences.repeat {
            Repeat::None => {
                self.preferences.repeat = Repeat::All;
                loop_status = LoopStatus::Playlist;
            }
            Repeat::All => {
                self.preferences.repeat = Repeat::One;
                loop_status = LoopStatus::Track;
            }
            Repeat::One => {
                // radio is online-only, if ever added just keep the is_some block
                if self.client.is_some() {
                    self.preferences.repeat = Repeat::Radio;
                } else {
                    self.preferences.repeat = Repeat::None;
                }
            }
            Repeat::Radio => {
                self.preferences.repeat = Repeat::None;
            }
        }
        self.mpv_handle.set_repeat(self.preferences.repeat).await;
        let _ = self.preferences.save().log_err("save preferences");

        if let Some(ref controls) = self.controls {
            controls.update(media_controls::NowPlaying::new().loop_status(loop_status));
        }
    }

    pub async fn cycle_radio(&mut self) {
        if self.client.is_none() {
            self.warn("Radio needs a connection");
            return;
        }
        if self.preferences.repeat != Repeat::Radio {
            self.preferences.repeat = Repeat::Radio;
            let _ = self.preferences.save().log_err("save preferences");
            return;
        }
        match self.preferences.radio_mode {
            RadioMode::Random => {
                self.preferences.radio_mode = RadioMode::Similar;
            }
            RadioMode::Similar => {
                self.preferences.radio_mode = RadioMode::Continues;
            }
            RadioMode::Continues => {
                self.preferences.radio_mode = RadioMode::Random;
            }
        }
        let _ = self.preferences.save().log_err("save preferences");
    }

    pub async fn global_shuffle(&mut self) {
        self.state.last_section = self.state.active_section;
        self.state.active_section = ActiveSection::Popup;
        self.popup.current_menu = self.preferences.preferred_global_shuffle.clone();
        if self.popup.current_menu.is_none() {
            self.popup.current_menu = Some(PopupMenu::GlobalShuffle(ShuffleConfig::default()));
        }
        self.popup.global = true;
        self.popup.selected.select_last();
    }

    pub async fn toggle_shuffle(&mut self) {
        match self.state.shuffle {
            true => {
                self.do_unshuffle().await;
                self.state.shuffle = false;
            }
            false => {
                self.do_shuffle(false).await;
                self.state.shuffle = true;
            }
        }
        if let Some(ref controls) = self.controls {
            controls.update(media_controls::NowPlaying::new().shuffle(self.state.shuffle));
        }
    }

    pub async fn volume_delta(&mut self, delta: i64) {
        if delta > 0 {
            self.state.current_playback_state.volume =
                (self.state.current_playback_state.volume + delta).min(500);
        } else {
            self.state.current_playback_state.volume =
                (self.state.current_playback_state.volume.saturating_sub(delta.abs())).max(0);
        }
        self.mpv_handle.set_volume(self.state.current_playback_state.volume).await;
        if let Some(ref controls) = self.controls {
            controls.update(
                media_controls::NowPlaying::new()
                    .volume(self.state.current_playback_state.volume as f64 / 100.0),
            );
        }
    }

    pub fn sleep_in_minutes(&mut self, minutes: u64) {
        self.sleep_timer = Some(SleepTimer::At(Instant::now() + Duration::from_secs(minutes * 60)));
    }

    pub fn sleep_end_of_track(&mut self) {
        self.sleep_timer = Some(SleepTimer::EndOfTrack);
    }

    pub async fn clear_sleep_timer(&mut self) {
        if let Some(vol) = self.sleep_timer_original_volume.take() {
            self.mpv_handle.set_volume(vol).await;
            self.state.current_playback_state.volume = vol;
        }

        self.sleep_timer = None;
        self.dirty = true;
    }

    pub(crate) async fn handle_sleep_timer(&mut self) {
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
}
