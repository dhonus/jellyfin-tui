/* --------------------------
Downloads: queueing tracks, albums and playlists for download, and removing them again.
-------------------------- */
use crate::client::{Album, DiscographySong};
use crate::database::database::{
    t_discography_updater, t_playlist_updater, Command, DownloadCommand, RemoveCommand, Status,
};
use crate::database::extension::{get_album_tracks, get_playlist_tracks, DownloadStatus};
use crate::keyboard::{ActiveSection, ActiveTab, Selectable};
use crate::tui::App;
use std::sync::Arc;

impl App {
    /// `d` / `D` on the album or playlist list acts on the whole album / playlist.
    async fn download_selected_container(&mut self, remove: bool) {
        let result = match self.state.active_tab {
            ActiveTab::Albums => {
                let id = self.selected_id(Selectable::Album);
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
                let id = self.selected_id(Selectable::Playlist);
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

    pub(crate) async fn download(&mut self, remove: bool) {
        if self.state.active_section == ActiveSection::List {
            self.download_selected_container(remove).await;
            return;
        }
        if self.state.active_section != ActiveSection::Tracks {
            return;
        }
        let Some(which) = self.focused() else {
            return;
        };
        let id = self.selected_id(which);

        // a discography header stands for its album
        if let (Selectable::Track, Some(album_id)) =
            (which, id.strip_prefix(crate::discography::ALBUM_HEADER_PREFIX))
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

        if let Some(track) =
            self.track_list_mut(which).and_then(|list| list.iter_mut().find(|t| t.id == id))
        {
            if remove {
                track.download_status = DownloadStatus::NotDownloaded;
            }
            let track = Box::new(track.clone());

            if remove {
                let _ = self.db.cmd_tx.send(Command::Remove(RemoveCommand::Track { track })).await;

                if self.client.is_none() {
                    self.tracks.retain(|t| t.id != id);
                    self.album_tracks.retain(|t| t.id != id);
                    self.playlist_tracks.retain(|t| t.id != id);
                    let _ = self.remove_from_queue_by_id(id).await;
                }
            } else {
                let already = match track.download_status {
                    DownloadStatus::Downloaded => Some("Already downloaded"),
                    DownloadStatus::Queued | DownloadStatus::Downloading => Some("Already queued"),
                    DownloadStatus::NotDownloaded => None,
                };
                if let Some(message) = already {
                    self.warn(message);
                    return;
                }
                // a download started from a playlist is filed under it
                let playlist_id = (which == Selectable::PlaylistTrack)
                    .then(|| self.state.current_playlist.id.clone());
                let _ = self
                    .db
                    .cmd_tx
                    .send(Command::Download(DownloadCommand::Track { track, playlist_id }))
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
