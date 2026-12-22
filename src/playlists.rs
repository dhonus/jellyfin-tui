/* --------------------------
The playlists tab is rendered here.
    - Editing playlists lives here too: reordering, removing and adding tracks.
-------------------------- */

use crate::client::{DiscographySong, Playlist};
use crate::database::database::{Command, MembershipCommand, UpdateCommand};
use crate::helpers::{
    playlist_add_diff, playlist_track_key, summarize_names, LogErr, PlayerLayout,
};
use crate::keyboard::*;
use crate::select::SelectPane;
use crate::tui::App;
use crate::{helpers, ui};

use crate::config::LyricsVisibility;
use crate::text::search_ranked_refs;
use ratatui::{prelude::*, widgets::*, Frame};

impl App {
    pub fn render_playlists(&mut self, app_container: Rect, frame: &mut Frame) {
        let show_lyrics_column = !matches!(self.lyrics_visibility, LyricsVisibility::Never);
        let is_vertical =
            self.layout_mode.is_vertical(app_container.width, self.vertical_threshold);
        let layout =
            if is_vertical { PlayerLayout::Compact } else { self.preferences.player_layout() };

        let (left, center, right) = if is_vertical {
            self.build_vertical_chunks(app_container)
        } else {
            self.build_horizontal_chunks(app_container, frame)
        };

        let list_focused = self.state.active_section == ActiveSection::List;
        let playlist_block = self.pane_block(list_focused);

        let playlist_highlight_style = self.selection_style(list_focused);
        let playlists =
            search_ranked_refs(&self.playlists, &self.state.playlists_search_term, true);

        // dynamic pageup/down height calc
        let playlist_block_inner = playlist_block.inner(left[0]);
        let playlist_block_inner_h = playlist_block_inner.height as usize;
        self.left_list_height = playlist_block_inner_h.max(1);

        let count_width = playlists
            .iter()
            .map(|p| crate::helpers::figure_width(p.child_count))
            .max()
            .unwrap_or(0);
        let name_width = self.left_name_width(playlist_block_inner, count_width);

        let items_len = playlists.len();
        let (window, mut view_state) = App::visible_window(
            &mut self.state.selected_playlist,
            items_len,
            playlist_block_inner_h,
            10,
        );

        let items = playlists[window]
            .iter()
            .map(|playlist| {
                let base_style = if playlist.id == self.state.current_playlist.id {
                    Style::default().fg(self.theme.primary_color).italic()
                } else {
                    Style::default().fg(self.theme.resolve(&self.theme.foreground))
                };

                let mut item = Text::default();
                if playlist.user_data.is_favorite {
                    item.push_span(Span::styled(
                        format!("{} ", self.symbols.favorite),
                        Style::default().fg(self.theme.primary_color),
                    ));
                }

                // underline the matching search subsequence ranges
                let matches = crate::text::find_all_subsequences(
                    &self.state.playlists_search_term,
                    &playlist.name,
                );
                for span in ui::highlight_matches(&playlist.name, &matches, base_style) {
                    item.push_span(span);
                }

                let count = match playlist.child_count {
                    0 => String::new(),
                    n => n.to_string(),
                };

                Row::new(vec![
                    Cell::from(App::ellipsize(item, name_width)),
                    Cell::from(
                        Text::from(count)
                            .alignment(Alignment::Right)
                            .fg(self.theme.resolve(&self.theme.foreground_dim)),
                    ),
                ])
            })
            .collect::<Vec<Row>>();

        let tracks_focused = self.state.active_section == ActiveSection::Tracks;

        let widths = vec![
            Constraint::Percentage(100),
            Constraint::Length(count_width as u16),
            Constraint::Length(1), // scrollbar compensation
        ];

        let list = Table::new(items, widths)
            .block(if self.state.playlists_search_term.is_empty() {
                playlist_block
                    .title_alignment(Alignment::Right)
                    .title_top(self.pane_title("All", list_focused).left_aligned())
                    .title_top(
                        self.pane_count(items_len, "playlists", list_focused).right_aligned(),
                    )
                    .title_position(TitlePosition::Bottom)
            } else {
                playlist_block
                    .title_alignment(Alignment::Right)
                    .title_top(
                        self.pane_title(
                            format!("Matching: {}", self.state.playlists_search_term),
                            list_focused,
                        )
                        .left_aligned(),
                    )
                    .title_top(
                        self.pane_count(items_len, "playlists", list_focused).right_aligned(),
                    )
                    .title_position(TitlePosition::Bottom)
            })
            .highlight_symbol(self.selector())
            .row_highlight_style(playlist_highlight_style);

        frame.render_stateful_widget(list, left[0], &mut view_state);
        let offset = self.state.selected_playlist.offset();
        self.hit_list(
            left[0],
            crate::mouse::Target::Pane(ActiveSection::List),
            0,
            offset,
            items_len,
        );

        ui::render_scrollbar(frame, left[0], &mut self.state.playlists_scroll_state, &self.theme);

        let track_block = self.pane_block(tracks_focused);
        let track_highlight_style = self.selection_style(tracks_focused);

        let playlist_tracks = search_ranked_refs(
            &self.playlist_tracks,
            &self.state.playlist_tracks_search_term,
            true,
        );

        // dynamic pageup/down height calc
        let table_block_inner = track_block.inner(center[0]);
        let header_h: u16 = 1;
        let table_body_h = table_block_inner.height.saturating_sub(header_h) as usize;
        self.track_list_height = table_body_h.max(1);

        let (window, mut view_state) = App::visible_window(
            &mut self.state.selected_playlist_track,
            playlist_tracks.len(),
            table_body_h,
            0,
        );

        let first = window.start;
        let items = playlist_tracks[window]
            .iter()
            .enumerate()
            .map(|(i, track)| {
                let i = first + i;
                let select_mode = self.select.is_active_in(SelectPane::Playlist);
                let is_selected = select_mode
                    && self.select.is_selected(&crate::helpers::playlist_track_key(track));
                let all_subsequences = crate::text::find_all_subsequences(
                    &self.state.playlist_tracks_search_term,
                    &track.name,
                );

                let dimmed = select_mode && !is_selected;
                let (color, number_color) = self.track_colors(track, dimmed, is_selected);

                let mut cells = vec![];
                if select_mode {
                    cells.push(crate::ui::mark_cell(if is_selected {
                        crate::ui::Mark::Selected
                    } else {
                        crate::ui::Mark::None
                    }));
                }
                cells.push(
                    Cell::from(format!("{}.", i + 1)).style(Style::default().fg(number_color)),
                );
                // title
                cells.push(Cell::from(if all_subsequences.is_empty() {
                    track.name.to_string().into()
                } else {
                    Line::from(ui::highlight_matches(
                        &track.name,
                        &all_subsequences,
                        Style::default().fg(color),
                    ))
                }));
                cells.push(Cell::from(track.artists.join(", ")));
                cells.push(Cell::from(track.album.clone()));

                self.push_track_status_cells(&mut cells, track, dimmed, show_lyrics_column);

                let mut row_style = Style::default().fg(color);
                if track.id == self.active_song_id {
                    row_style = row_style.italic();
                }

                Row::new(cells).style(row_style)
            })
            .collect::<Vec<Row>>();

        let track_instructions = if self.playlist_editing {
            Line::from(vec![
                " Moving track".fg(self.theme.primary_color).bold(),
                " Save ".fg(self.theme.resolve(&self.theme.section_title)),
                "<Enter>".fg(self.theme.primary_color).bold(),
                " Cancel ".fg(self.theme.resolve(&self.theme.section_title)),
                "<ESC> ".fg(self.theme.primary_color).bold(),
            ])
        } else {
            self.track_select_instructions(SelectPane::Playlist)
        };
        let mut widths = vec![];
        if self.select.is_active_in(SelectPane::Playlist) {
            widths.push(Constraint::Length(2)); // ✓
        }
        // whole list, so the numbers fit and the width holds while scrolling
        widths.push(Constraint::Length(playlist_tracks.len().to_string().len() as u16 + 2)); // No.
        widths.push(Constraint::Percentage(50)); // title and track even width
        widths.push(Constraint::Percentage(25));
        widths.push(Constraint::Percentage(25));
        self.push_track_status_widths(&mut widths, show_lyrics_column, "Duration".len() as u16);

        if self.playlist_tracks.is_empty() {
            // show a spinner while the playlist is being fetched
            let (body, title) = if self.playlist_load.loading {
                (
                    format!("{} Fetching playlist", self.spinner_stages[self.spinner]),
                    if self.state.current_playlist.name.is_empty() {
                        "Tracks".to_string()
                    } else {
                        self.state.current_playlist.name.clone()
                    },
                )
            } else if self.state.current_playlist.id.is_empty() {
                ("jellyfin-tui".to_string(), "Tracks".to_string())
            } else {
                ("No tracks in the current playlist".to_string(), "Tracks".to_string())
            };
            let message_paragraph = Paragraph::new(body)
                .fg(self.theme.resolve(&self.theme.foreground))
                .block(
                    track_block
                        .title(self.pane_title(title, tracks_focused).left_aligned())
                        .fg(self.theme.resolve(&self.theme.foreground))
                        .padding(Padding::new(0, 0, center[0].height / 2, 0))
                        .title_bottom(track_instructions.alignment(Alignment::Center)),
                )
                .wrap(Wrap { trim: false })
                .alignment(Alignment::Center);
            frame.render_widget(message_paragraph, center[0]);
        } else {
            // every matching row, not just the windowed ones built above
            let items_len = playlist_tracks.len();
            let duration =
                helpers::format_ticks(self.playlist_tracks.iter().map(|t| t.run_time_ticks).sum());

            let mut header_cells = vec![];
            if self.select.is_active_in(SelectPane::Playlist) {
                header_cells.push("");
            }
            header_cells.push("No.");
            header_cells.push("Title");
            header_cells.push("Artist");
            header_cells.push("Album");
            self.push_track_status_header(&mut header_cells, show_lyrics_column);

            let table = Table::new(items, widths)
                .block(
                    if self.state.playlist_tracks_search_term.is_empty()
                        && !self.state.current_playlist.name.is_empty()
                    {
                        track_block
                            .title(
                                self.pane_title(
                                    format!(
                                        "{}{}",
                                        self.state.current_playlist.name,
                                        if self.playlist_stale {
                                            format!(" {}", self.spinner_stages[self.spinner])
                                        } else {
                                            String::new()
                                        }
                                    ),
                                    tracks_focused,
                                )
                                .left_aligned(),
                            )
                            .title_top(
                                self.pane_meta(
                                    &[
                                        (
                                            self.playlist_tracks.len().to_string(),
                                            "tracks".to_string(),
                                        ),
                                        (duration, String::new()),
                                    ],
                                    tracks_focused,
                                )
                                .right_aligned(),
                            )
                            .title_top(
                                Line::from(if self.playlist_incomplete {
                                    format!(
                                        "{} Fetching remaining tracks",
                                        self.spinner_stages[self.spinner]
                                    )
                                } else {
                                    "".into()
                                })
                                .fg(self.theme.resolve(&self.theme.section_title))
                                .centered(),
                            )
                            .title_bottom(track_instructions.alignment(Alignment::Center))
                    } else {
                        track_block
                            .title(self.pane_title(
                                format!("Matching: {}", self.state.playlist_tracks_search_term),
                                tracks_focused,
                            ))
                            .title_top(
                                self.pane_count(items_len, "tracks", tracks_focused)
                                    .right_aligned(),
                            )
                            .title_bottom(track_instructions.alignment(Alignment::Center))
                    },
                )
                .row_highlight_style(track_highlight_style)
                .highlight_symbol(self.selector())
                .style(
                    Style::default()
                        .bg(self.theme.resolve_opt(&self.theme.background).unwrap_or(Color::Reset)),
                )
                .header(
                    Row::new(header_cells)
                        .style(Style::new().bold().fg(self.theme.resolve(&self.theme.foreground)))
                        .bottom_margin(0),
                );
            frame.render_widget(Clear, center[0]);
            frame.render_stateful_widget(table, center[0], &mut view_state);
            let offset = self.state.selected_playlist_track.offset();
            self.hit_list(
                center[0],
                crate::mouse::Target::Pane(ActiveSection::Tracks),
                1,
                offset,
                items_len,
            );
        }

        if self.locally_searching {
            let searching_instructions = Line::from(vec![
                " Confirm ".fg(self.theme.resolve(&self.theme.section_title)),
                "<Enter>".fg(self.theme.primary_color).bold(),
                " Clear and keep selection ".fg(self.theme.resolve(&self.theme.section_title)),
                "<Esc> ".fg(self.theme.primary_color).bold(),
            ]);
            if self.state.active_section == ActiveSection::Tracks {
                frame.render_widget(
                    self.pane_block(true)
                        .title(self.pane_title(
                            format!("Searching: {}", self.state.playlist_tracks_search_term),
                            true,
                        ))
                        .title_bottom(searching_instructions.alignment(Alignment::Center)),
                    center[0],
                );
            }
            if self.state.active_section == ActiveSection::List {
                frame.render_widget(
                    self.pane_block(true).title(self.pane_title(
                        format!("Searching: {}", self.state.playlists_search_term),
                        true,
                    )),
                    left[0],
                );
            }
        }

        ui::render_scrollbar(
            frame,
            center[0],
            &mut self.state.playlist_tracks_scroll_state,
            &self.theme,
        );

        self.render_player(frame, &center, layout);
        self.render_library_right(frame, right);
        self.hit_borders(app_container, is_vertical);

        self.create_popup(frame);
    }
}

impl App {
    pub fn move_playlist_edit_step(&mut self, direction: i32) {
        if self.client.is_none() {
            // this is an online-only feature
            self.warn("Reordering needs a connection");
            return;
        }
        // make sure we don't let the user edit while a fetch is ongoing
        if self.playlist_incomplete || self.playlist_stale {
            self.warn("Playlist is still loading");
            return;
        }
        if !self.playlist_editing && !self.begin_playlist_edit() {
            return;
        }

        let idx = self.state.selected_playlist_track.selected().unwrap_or(0);

        let new_idx = (idx as i32 + direction) as isize;
        if new_idx < 0 || new_idx >= self.playlist_tracks.len() as isize {
            return;
        }

        let new_idx = new_idx as usize;

        // swap with neighbor (item keeps moving)
        self.playlist_tracks.swap(idx, new_idx);
        self.renumber_playlist_positions();
        self.select_by_index(Selectable::PlaylistTrack, new_idx);
    }

    /// Keep `playlist_position` equal to the entry's index after mutating `playlist_tracks`.
    pub(crate) fn renumber_playlist_positions(&mut self) {
        for (i, track) in self.playlist_tracks.iter_mut().enumerate() {
            track.playlist_position = i as i64;
        }
    }

    /// Start a reorder at the cursor. Returns false (and warns) for a repeated track, which the
    /// server's Move endpoint can't address unambiguously.
    fn begin_playlist_edit(&mut self) -> bool {
        if self.playlist_editing
            || self.select.is_active()
            || !self.state.playlist_tracks_search_term.is_empty()
        {
            return false;
        }

        let idx = self.state.selected_playlist_track.selected().unwrap_or(0);
        let Some(track) = self.playlist_tracks.get(idx) else {
            return false;
        };

        let copies = self.playlist_tracks.iter().filter(|t| t.id == track.id).count();
        if copies > 1 {
            let name = track.name.clone();
            self.warn(format!(
                "'{}' appears {} times — the server cannot move one copy",
                name, copies
            ));
            return false;
        }

        self.playlist_editing = true;
        self.playlist_edit_origin_index = Some(idx);
        true
    }

    pub fn cancel_playlist_edit(&mut self) {
        if !self.playlist_editing {
            return;
        }

        let Some(origin) = self.playlist_edit_origin_index else {
            return;
        };

        // The dragged entry stays selected, so the cursor is its current index.
        let current = self.state.selected_playlist_track.selected().unwrap_or(origin);
        if current < self.playlist_tracks.len() {
            let item = self.playlist_tracks.remove(current);
            let origin = origin.min(self.playlist_tracks.len());
            self.playlist_tracks.insert(origin, item);
        }
        self.renumber_playlist_positions();
        self.select_by_index(Selectable::PlaylistTrack, origin);

        self.playlist_editing = false;
        self.playlist_edit_origin_index = None;
    }

    pub async fn commit_playlist_edit(&mut self) {
        if !self.playlist_editing {
            return;
        }

        let Some(client) = self.client.as_ref() else { return };

        let playlist_id = self.state.current_playlist.id.clone();

        // the cursor is the entry's new index; the client call needs the media id
        let new_index = self
            .state
            .selected_playlist_track
            .selected()
            .unwrap_or(self.playlist_edit_origin_index.unwrap_or(0));
        let Some(media_id) = self.playlist_tracks.get(new_index).map(|t| t.id.clone()) else {
            self.playlist_editing = false;
            self.playlist_edit_origin_index = None;
            return;
        };

        let moved = client
            .move_playlist_item(&media_id, &playlist_id, new_index)
            .await
            .is_ok_and(|resp| resp.status().is_success());

        // mirror the new order locally; without this the pane re-reads the old positions out of
        // sqlite the next time the playlist is opened
        if moved {
            let track_ids: Vec<String> =
                self.playlist_tracks.iter().map(|t| t.id.clone()).collect();
            let _ = self
                .db
                .cmd_tx
                .send(Command::Membership(MembershipCommand::Reorder {
                    playlist_id: playlist_id.clone(),
                    track_ids,
                }))
                .await;
            self.renumber_playlist_positions();
        } else {
            self.cancel_playlist_edit();
            self.warn("Could not save the new order");
        }

        self.playlist_editing = false;
        self.playlist_edit_origin_index = None;
    }

    /// Ask for confirmation before removing every selected track from the current playlist.
    pub fn request_playlist_selection_removal(&mut self) {
        if !self.select.is_active_in(SelectPane::Playlist) || self.select.is_empty() {
            return;
        }
        if self.state.current_playlist.id.is_empty() {
            return;
        }

        self.popup.global = false;
        self.state.last_section = self.state.active_section;
        self.state.active_section = ActiveSection::Popup;
        let order: Vec<String> = self.playlist_tracks.iter().map(playlist_track_key).collect();
        self.popup.current_menu = Some(crate::popup::PopupMenu::PlaylistTracksRemove {
            keys: self.select.ordered_keys(&order),
            playlist_name: self.state.current_playlist.name.clone(),
            playlist_id: self.state.current_playlist.id.clone(),
        });
        self.popup.selected.select(Some(1));
    }

    /// Remove the tracks named by the given entry-position keys; all copies of a track go.
    pub async fn remove_playlist_tracks(&mut self, keys: Vec<String>) {
        if keys.is_empty() {
            return;
        }

        let Some(client) = self.client.as_ref() else { return };
        let playlist_id = self.state.current_playlist.id.clone();
        if playlist_id.is_empty() {
            return;
        }
        let playlist_name = self.state.current_playlist.name.clone();

        let mut unique_ids: Vec<String> = Vec::new();
        for t in self.playlist_tracks.iter().filter(|t| keys.contains(&playlist_track_key(t))) {
            if !unique_ids.contains(&t.id) {
                unique_ids.push(t.id.clone());
            }
        }

        let mut removed_ids: Vec<String> = Vec::new();
        for id in &unique_ids {
            // a refused removal is still an Ok response
            let res = client.remove_from_playlist(id, &playlist_id).await;
            if res.and_then(|r| r.error_for_status()).is_ok() {
                removed_ids.push(id.clone());
            }
        }
        let removed_ok = removed_ids.len();

        if removed_ok > 0 {
            let duplicate_names: Vec<String> = removed_ids
                .iter()
                .filter_map(|id| {
                    let mut copies = self.playlist_tracks.iter().filter(|t| &t.id == id);
                    let first = copies.next()?;
                    let n = 1 + copies.count();
                    (n > 1).then(|| format!("'{}' ×{}", first.name, n))
                })
                .collect();

            let before = self.playlist_tracks.len();
            self.playlist_tracks.retain(|t| !removed_ids.contains(&t.id));
            let rows_removed = before - self.playlist_tracks.len();
            self.renumber_playlist_positions();
            self.select_by_index(Selectable::PlaylistTrack, 0);

            // server drops every copy
            let _ = self
                .db
                .cmd_tx
                .send(Command::Membership(MembershipCommand::RemoveTracks {
                    playlist_id: playlist_id.clone(),
                    track_ids: removed_ids,
                }))
                .await;
            let _ = self
                .db
                .cmd_tx
                .send(Command::Update(UpdateCommand::Playlist { playlist_id: playlist_id.clone() }))
                .await;

            if !duplicate_names.is_empty() {
                self.warn(format!(
                    "Removed all copies of {} from {}",
                    duplicate_names.join(", "),
                    playlist_name
                ));
            } else if removed_ok < unique_ids.len() {
                self.warn(format!(
                    "Removed {} of {} tracks from {}",
                    removed_ok,
                    unique_ids.len(),
                    playlist_name
                ));
            } else {
                self.notify(format!(
                    "Removed {} track{} from {}",
                    rows_removed,
                    if rows_removed == 1 { "" } else { "s" },
                    playlist_name
                ));
            }
        } else {
            self.warn(format!("Could not remove tracks from {}", playlist_name));
        }

        self.exit_select_mode();
    }

    /// Used to show an optimistic result before the server round trip has been reconciled.
    fn tracks_from_memory(&self, ids: &[String]) -> Vec<DiscographySong> {
        ids.iter()
            .filter_map(|id| {
                self.tracks
                    .iter()
                    .chain(self.album_tracks.iter())
                    .chain(self.playlist_tracks.iter())
                    .chain(self.search_result_tracks.iter())
                    .find(|t| &t.id == id && !t.is_album_header())
                    .cloned()
            })
            .collect()
    }

    /// Track ids as the server holds them now; `None` if that snapshot can't be read.
    async fn playlist_ids_on_server(&self, playlist_id: &str) -> Option<Vec<String>> {
        let client = self.client.as_ref()?;
        client.playlist_track_ids(playlist_id).await.log_err("playlist snapshot").ok()?
    }

    /// Add every selected track to the chosen playlist, then leave select mode.
    pub(crate) async fn add_selection_to_playlist(
        &mut self,
        track_ids: &[String],
        playlists: &[Playlist],
        playlist_id: &str,
    ) {
        let Some(playlist) = playlists.iter().find(|p| p.id == playlist_id) else {
            return;
        };

        let Some(client) = self.client.as_ref() else {
            return;
        };

        if track_ids.is_empty() {
            return;
        }

        // Jellyfin reports success even when it drops the request; snapshot around it to
        // learn what actually landed.
        let before = self.playlist_ids_on_server(playlist_id).await;

        let ok = client
            .add_to_playlist(track_ids, playlist_id)
            .await
            .log_err("add to playlist")
            .is_ok_and(|resp| resp.status().is_success());

        if !ok {
            self.set_generic_message(
                "Error adding tracks",
                &format!("Failed to add selected tracks to playlist {}.", playlist.name),
            );
            self.exit_select_mode();
            return;
        }

        let after = self.playlist_ids_on_server(playlist_id).await;
        let (added, skipped) = match (&before, &after) {
            (Some(before), Some(after)) => playlist_add_diff(before, after, track_ids),
            _ => (track_ids.to_vec(), Vec::new()),
        };

        let membership = match after {
            Some(after) if before.is_some() => MembershipCommand::Replace {
                playlist_id: playlist_id.to_string(),
                track_ids: after,
            },
            _ => MembershipCommand::AddTracks {
                playlist_id: playlist_id.to_string(),
                track_ids: added.clone(),
            },
        };
        let _ = self
            .db
            .cmd_tx
            .send(Command::Membership(membership))
            .await
            .log_dbg("mirror playlist membership");
        let _ = self
            .db
            .cmd_tx
            .send(Command::Update(UpdateCommand::Playlist { playlist_id: playlist_id.to_string() }))
            .await;

        // `playlist()` short-circuits when the id hasn't changed, so a playlist that is
        // already open would keep showing the pre-add list until something else evicted it
        if self.state.current_playlist.id == playlist_id && !added.is_empty() {
            let mut appended = self.tracks_from_memory(&added);
            self.playlist_tracks.append(&mut appended);
            self.renumber_playlist_positions();
            self.state.playlist_tracks_scroll_state =
                ratatui::widgets::ScrollbarState::new(self.playlist_tracks.len());
        }

        self.close_popup();

        let mut skipped_names: Vec<String> = Vec::new();
        for track in self.tracks_from_memory(&skipped) {
            if !skipped_names.contains(&track.name) {
                skipped_names.push(track.name);
            }
        }
        let skipped_label = if skipped_names.is_empty() {
            format!("{} track{}", skipped.len(), if skipped.len() == 1 { "" } else { "s" })
        } else {
            summarize_names(&skipped_names)
        };
        if added.is_empty() {
            self.warn(format!("Already in {}: {}", playlist.name, skipped_label));
        } else if skipped.is_empty() {
            self.notify(format!(
                "Added {} track{} to {}",
                added.len(),
                if added.len() == 1 { "" } else { "s" },
                playlist.name
            ));
        } else {
            self.warn(format!(
                "Added {} track{} to {} ({} already in the playlist)",
                added.len(),
                if added.len() == 1 { "" } else { "s" },
                playlist.name,
                skipped_label
            ));
        }

        self.exit_select_mode();
    }
}
