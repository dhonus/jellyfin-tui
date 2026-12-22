/* --------------------------
Search tab
    - The entry point is the render_search function, it runs at each frame and renders the search tab.
    - The search tab is split into 2 parts, the search area and the results area.
    - The results area contains 3 lists, artists, albums, and tracks.
    - global_search_perform runs the search against the server, global_search opens the result
      picked with Enter.
-------------------------- */

use crate::client::{Album, Artist};
use crate::database::extension::{get_discography, get_tracks};
use crate::keyboard::*;
use crate::tui::App;

use crate::{helpers, text, ui};
use ratatui::{
    prelude::*,
    widgets::*,
    widgets::{Block, Borders, Paragraph},
    Frame,
};

pub const SEARCH_TRACK_PAGE_SIZE: u64 = 50;

impl App {
    pub fn render_search(&mut self, app_container: Rect, frame: &mut Frame) {
        // search bar up top, results in 3 lists. Artists, Albums, Tracks
        // split the app container into 2 parts
        let search_layout = Layout::default()
            .direction(Direction::Vertical)
            .constraints(vec![Constraint::Min(3), Constraint::Percentage(95)])
            .split(app_container);

        let search_area = search_layout[0];
        let results_area = search_layout[1];

        let total_pages = self.search_track_total.saturating_add(SEARCH_TRACK_PAGE_SIZE - 1)
            / SEARCH_TRACK_PAGE_SIZE;

        let fg = self.theme.resolve(&self.theme.foreground);
        let instructions = if self.searching {
            Line::from(vec![
                " Search ".fg(fg),
                self.key_hint(&Action::Enter, "<Enter>").fg(self.theme.primary_color).bold(),
                " Clear search ".fg(fg),
                self.key_hint(&Action::Delete, "<Delete>").fg(self.theme.primary_color).bold(),
                " Cancel ".fg(fg),
                format!("{} ", self.key_hint(&Action::Cancel, "<Esc>"))
                    .fg(self.theme.primary_color)
                    .bold(),
            ])
        } else {
            let mut parts = vec![
                " Go ".fg(fg),
                self.key_hint(&Action::Enter, "<Enter>").fg(self.theme.primary_color).bold(),
                " Search ".fg(fg),
                format!(
                    "{} {}",
                    self.key_hint(&Action::SearchLocally, "</>"),
                    self.key_hint(&Action::Tab(4), "<4>")
                )
                .fg(self.theme.primary_color)
                .bold(),
                " Next Section ".fg(fg),
                self.key_hint(&Action::CyclePrimaryPanes, "<Tab>")
                    .fg(self.theme.primary_color)
                    .bold(),
                " Previous Section ".fg(fg),
                self.key_hint(&Action::CycleSecondaryPanes, "<Shift-Tab>")
                    .fg(self.theme.primary_color)
                    .bold(),
            ];
            if total_pages > 1 && matches!(self.state.search_section, SearchSection::Tracks) {
                parts.push(" Prev/Next Page ".fg(fg));
                parts.push(
                    format!(
                        "{}/{} ",
                        self.key_hint(&Action::PageUp, "<PgUp>"),
                        self.key_hint(&Action::PageDown, "<PgDn>")
                    )
                    .fg(self.theme.primary_color)
                    .bold(),
                );
            } else {
                parts.push(" ".fg(fg));
            }
            Line::from(parts)
        };

        let title_line = Line::from(if self.searching {
            "Search".to_string()
        } else {
            format!("Matching: {}", self.search_term_last)
        })
        .fg(if self.searching {
            self.theme.primary_color
        } else {
            self.theme.resolve(&self.theme.section_title)
        });

        let block = Block::default()
            .borders(Borders::ALL)
            .title(title_line)
            .title_bottom(instructions.alignment(Alignment::Center))
            .border_type(self.border_type)
            .border_style(Style::default().fg(if self.searching {
                self.theme.primary_color
            } else {
                self.theme.resolve(&self.theme.border)
            }));

        let search_term =
            Paragraph::new(self.search_term.clone()).block(block).wrap(Wrap { trim: false });

        frame.render_widget(search_term, search_area);
        self.hit(search_area, crate::mouse::Target::SearchBar);

        // split results area into 3 parts — horizontal when wide, stacked vertically
        // when narrow, matching the Library/Playlists vertical layout threshold.
        let is_vertical = self.layout_mode.is_vertical(results_area.width, self.vertical_threshold);
        let results_layout = Layout::default()
            .direction(if is_vertical { Direction::Vertical } else { Direction::Horizontal })
            .constraints(vec![
                Constraint::Percentage(33),
                Constraint::Percentage(33),
                Constraint::Percentage(34),
            ])
            .split(results_area);

        let foreground = self.theme.resolve(&self.theme.foreground);
        let foreground_dim = self.theme.resolve(&self.theme.foreground_dim);

        let has_results = !self.search_result_artists.is_empty()
            || !self.search_result_albums.is_empty()
            || !self.search_result_tracks.is_empty();

        if !has_results {
            let body = if !self.search_term_last.is_empty() {
                Line::from(format!("No results for \"{}\"", self.search_term_last))
                    .fg(foreground_dim)
            } else if self.searching {
                Line::from(vec![
                    "Type what you're looking for, then ".fg(foreground),
                    self.key_hint(&Action::Enter, "<Enter>").fg(self.theme.primary_color).bold(),
                    " to search.".fg(foreground),
                ])
            } else {
                Line::from(vec![
                    "Search the whole library — artists, albums and tracks. Press ".fg(foreground),
                    self.key_hint(&Action::SearchLocally, "</>")
                        .fg(self.theme.primary_color)
                        .bold(),
                    " to start typing.".fg(foreground),
                ])
            };
            frame.render_widget(
                Paragraph::new(body).centered().wrap(Wrap { trim: false }).block(
                    self.pane_block(false).padding(Padding::new(0, 0, results_area.height / 2, 0)),
                ),
                results_area,
            );
            return;
        }

        let playing = self.state.queue.get(self.state.current_playback_state.current_index);

        // one letter can match thousands of rows, and it redraws on every keystroke
        let pane_height = |i: usize| (results_layout[i].height as usize).saturating_sub(2);
        let (artist_window, mut artist_state) = App::visible_window_list(
            &mut self.state.selected_search_artist,
            self.search_result_artists.len(),
            pane_height(0),
            10,
        );
        let (album_window, mut album_state) = App::visible_window_list(
            &mut self.state.selected_search_album,
            self.search_result_albums.len(),
            pane_height(1),
            10,
        );
        let (track_window, mut track_state) = App::visible_window_list(
            &mut self.state.selected_search_track,
            self.search_result_tracks.len(),
            pane_height(2),
            10,
        );

        // 3 lists, artists, albums, tracks
        let artists = self.search_result_artists[artist_window]
            .iter()
            .map(|artist| {
                let is_playing = playing.is_some_and(|song| {
                    song.album_artists.iter().any(|a| a.id == artist.id || a.name == artist.name)
                });
                let mut item = Text::default();
                if artist.user_data.is_favorite {
                    item.push_span(Span::styled(
                        format!("{} ", self.symbols.favorite),
                        Style::default().fg(self.theme.primary_color),
                    ));
                }
                item.push_span(Span::styled(
                    artist.name.as_str(),
                    if is_playing {
                        Style::default().fg(self.theme.primary_color).italic()
                    } else {
                        Style::default().fg(foreground)
                    },
                ));
                ListItem::new(item)
            })
            .collect::<Vec<ListItem>>();

        let albums = self.search_result_albums[album_window]
            .iter()
            .map(|album| {
                let is_playing = playing.is_some_and(|song| song.album_id == album.id);
                let mut item = Text::default();
                if album.user_data.is_favorite {
                    item.push_span(Span::styled(
                        format!("{} ", self.symbols.favorite),
                        Style::default().fg(self.theme.primary_color),
                    ));
                }
                item.push_span(Span::styled(
                    album.name.as_str(),
                    if is_playing {
                        Style::default().fg(self.theme.primary_color).italic()
                    } else {
                        Style::default().fg(foreground)
                    },
                ));
                let album_artists =
                    album.album_artists.iter().map(|a| a.name.as_str()).collect::<Vec<&str>>();
                if !album_artists.is_empty() {
                    item.push_span(Span::styled(
                        format!(" {} {}", self.symbols.separator, album_artists.join(", ")),
                        Style::default().fg(foreground_dim),
                    ));
                }
                ListItem::new(item)
            })
            .collect::<Vec<ListItem>>();

        let tracks = self.search_result_tracks[track_window]
            .iter()
            .map(|track| {
                let title = format!("{} - {}", track.name, track.album);

                let mut time_span_text =
                    format!("  {}", helpers::format_ticks(track.run_time_ticks));
                if track.has_lyrics {
                    time_span_text.push(' ');
                    time_span_text.push_str(&self.symbols.lyrics);
                }

                let mut item = Text::default();
                if track.user_data.is_favorite {
                    item.push_span(Span::styled(
                        format!("{} ", self.symbols.favorite),
                        Style::default().fg(self.theme.primary_color),
                    ));
                }
                item.push_span(Span::styled(
                    title,
                    if track.id == self.active_song_id {
                        Style::default().fg(self.theme.primary_color).italic()
                    } else {
                        Style::default().fg(foreground)
                    },
                ));
                item.push_span(Span::styled(
                    time_span_text,
                    Style::default().fg(foreground_dim).add_modifier(Modifier::ITALIC),
                ));
                ListItem::new(item)
            })
            .collect::<Vec<ListItem>>();

        let tracks_title = if total_pages > 1 {
            format!("Tracks ({}/{})", self.search_track_page + 1, total_pages)
        } else {
            "Tracks".to_string()
        };

        // Focused pane titles follow border_focused and carry a result count, the same as
        // the lists in every other tab.
        let result_block = |focused: bool, title: String, count: u64, unit: &str| {
            self.pane_block(focused)
                .title(self.pane_title(title, focused))
                .title_top(self.pane_count(count, unit, focused).right_aligned())
        };

        let artists_focused = matches!(self.state.search_section, SearchSection::Artists);
        let albums_focused = matches!(self.state.search_section, SearchSection::Albums);
        let tracks_focused = matches!(self.state.search_section, SearchSection::Tracks);

        let artists_list = List::new(artists)
            .block(result_block(
                artists_focused,
                "Artists".to_string(),
                self.search_result_artists.len() as u64,
                "artists",
            ))
            .highlight_symbol(self.selector())
            .highlight_style(self.selection_style(artists_focused))
            // no scroll_padding: the window holds it, and ratatui would scroll inside the slice
            .repeat_highlight_symbol(true);

        let albums_list = List::new(albums)
            .block(result_block(
                albums_focused,
                "Albums".to_string(),
                self.search_result_albums.len() as u64,
                "albums",
            ))
            .highlight_symbol(self.selector())
            .highlight_style(self.selection_style(albums_focused))
            .repeat_highlight_symbol(true);

        let tracks_list = List::new(tracks)
            .block(result_block(tracks_focused, tracks_title, self.search_track_total, "tracks"))
            .highlight_symbol(self.selector())
            .highlight_style(self.selection_style(tracks_focused))
            .repeat_highlight_symbol(true);

        frame.render_stateful_widget(artists_list, results_layout[0], &mut artist_state);
        frame.render_stateful_widget(albums_list, results_layout[1], &mut album_state);
        frame.render_stateful_widget(tracks_list, results_layout[2], &mut track_state);
        let state = &self.state;
        let lists = [
            (state.selected_search_artist.offset(), self.search_result_artists.len()),
            (state.selected_search_album.offset(), self.search_result_albums.len()),
            (state.selected_search_track.offset(), self.search_result_tracks.len()),
        ];
        for (i, (offset, len)) in lists.into_iter().enumerate() {
            let target = crate::mouse::Target::Search(i as u8);
            self.hit_list(results_layout[i], target, 0, offset, len);
        }

        ui::render_scrollbar(
            frame,
            results_layout[0],
            &mut self.state.search_artist_scroll_state,
            &self.theme,
        );
        ui::render_scrollbar(
            frame,
            results_layout[1],
            &mut self.state.search_album_scroll_state,
            &self.theme,
        );
        ui::render_scrollbar(
            frame,
            results_layout[2],
            &mut self.state.search_track_scroll_state,
            &self.theme,
        );
    }
}

impl App {
    pub(crate) async fn global_search(&mut self) {
        if self.searching {
            self.global_search_perform().await;
            return;
        }

        // if not searching, we just go to the artist/etc we selected
        match self.state.search_section {
            SearchSection::Artists => {
                let artist = match self
                    .search_result_artists
                    .get(self.state.selected_search_artist.selected().unwrap_or(0))
                {
                    Some(artist) => artist,
                    None => return,
                };
                let artist_id = artist.id.clone();

                // in the Music tab, select this artist
                self.state.active_tab = ActiveTab::Library;
                self.state.active_section = ActiveSection::List;
                self.select_by_index(Selectable::Artist, 0);
                self.state.artists_search_term = String::from("");

                // find the artist in the artists list using .id
                let artist = self.artists.iter().find(|a| a.id == artist_id);

                if let Some(art) = artist {
                    let index = self.artists.iter().position(|a| a.id == art.id).unwrap_or(0);
                    self.select_by_index(Selectable::Artist, index);

                    let selected = self.state.selected_artist.selected().unwrap_or(0);
                    self.discography(&self.artists[selected].id.clone()).await;
                    self.select_track_row(0);
                }
            }
            SearchSection::Albums => {
                let album = match self
                    .search_result_albums
                    .get(self.state.selected_search_album.selected().unwrap_or(0))
                {
                    Some(album) => album,
                    None => return,
                };

                // in the Music tab, select this artist
                self.state.active_tab = ActiveTab::Library;
                self.state.active_section = ActiveSection::List;
                let album_id = album.id.clone();

                if album.album_artists.is_empty() {
                    return;
                }
                let mut artist_id = String::from("");
                for artist in &album.album_artists {
                    if self.original_artists.iter().any(|a| a.id == artist.id) {
                        let discography =
                            match get_discography(&self.db.pool, &artist.id, self.client.as_ref())
                                .await
                            {
                                Ok(tracks) if !tracks.is_empty() => Some(tracks),
                                _ => {
                                    if let Some(client) = self.client.as_ref() {
                                        client.discography(&artist.id).await.ok()
                                    } else {
                                        None
                                    }
                                }
                            };
                        if let Some(discography) = discography {
                            if discography.iter().any(|t| t.album_id == album_id) {
                                artist_id = artist.id.clone();
                                break;
                            }
                        }
                    }
                }

                if artist_id.is_empty() {
                    // if this fails, let's last attempt to find the artist by name
                    for artist in &album.album_artists {
                        if let Some(a) =
                            self.original_artists.iter().find(|a| a.name == artist.name)
                        {
                            artist_id = a.id.clone();
                            break;
                        }
                    }
                    if artist_id.is_empty() {
                        return;
                    }
                }

                self.state.artists_search_term = String::from("");

                let index = self.artists.iter().position(|a| a.id == artist_id).unwrap_or(0);
                self.select_by_index(Selectable::Artist, index);

                let selected = self.state.selected_artist.selected().unwrap_or(0);
                self.discography(&self.artists[selected].id.clone()).await;
                self.select_track_row(0);

                self.reveal_album(&album_id);
            }
            SearchSection::Tracks => {
                let track = match self
                    .search_result_tracks
                    .get(self.state.selected_search_track.selected().unwrap_or(0))
                {
                    Some(track) => track,
                    None => return,
                };

                // in the Music tab, select this artist
                self.state.active_tab = ActiveTab::Library;
                self.state.active_section = ActiveSection::List;

                let track_id = track.id.clone();
                let album_artists = track.album_artists.clone();
                if album_artists.is_empty() {
                    return;
                }
                let mut artist_id = String::from("");
                for artist in album_artists.clone() {
                    if self.original_artists.iter().any(|a| a.id == artist.id) {
                        let discography =
                            match get_discography(&self.db.pool, &artist.id, self.client.as_ref())
                                .await
                            {
                                Ok(tracks) if !tracks.is_empty() => Some(tracks),
                                _ => {
                                    if let Some(client) = self.client.as_ref() {
                                        client.discography(&artist.id).await.ok()
                                    } else {
                                        None
                                    }
                                }
                            };
                        if let Some(discography) = discography {
                            if discography.iter().any(|t| t.id == track_id) {
                                artist_id = artist.id.clone();
                                break;
                            }
                        }
                    }
                }
                if artist_id.is_empty() {
                    // if this fails, let's last attempt to find the artist by name
                    for artist in album_artists {
                        if let Some(a) =
                            self.original_artists.iter().find(|a| a.name == artist.name)
                        {
                            artist_id = a.id.clone();
                            break;
                        }
                    }
                    if artist_id.is_empty() {
                        return;
                    }
                }
                self.state.artists_search_term = String::from("");

                let index = self.artists.iter().position(|a| a.id == artist_id).unwrap_or(0);
                self.select_by_index(Selectable::Artist, index);

                let selected = self.state.selected_artist.selected().unwrap_or(0);
                self.discography(&self.artists[selected].id.clone()).await;
                self.select_track_row(0);

                self.reveal_track(&track_id);
            }
        }
    }

    async fn global_search_perform(&mut self) {
        let term = text::fold(&self.search_term);

        let artists = self
            .original_artists
            .iter()
            .filter(|a| text::fold(&a.name).contains(&term))
            .cloned()
            .collect::<Vec<Artist>>();
        self.search_result_artists = artists;
        self.search_result_artists.sort_by_cached_key(|a| text::sort_key(&a.name));

        self.state.selected_search_artist.select(Some(0));
        self.state.search_artist_scroll_state =
            self.state.search_artist_scroll_state.content_length(self.search_result_artists.len());

        let albums = self
            .original_albums
            .iter()
            .filter(|a| text::fold(&a.name).contains(&term))
            .cloned()
            .collect::<Vec<Album>>();
        self.search_result_albums = albums;
        self.search_result_albums.sort_by_cached_key(|a| text::sort_key(&a.name));

        self.state.selected_search_album.select(Some(0));
        self.state.search_album_scroll_state =
            self.state.search_album_scroll_state.content_length(self.search_result_albums.len());

        let tracks = match &self.client {
            Some(client) => {
                client.search_tracks(self.search_term.clone(), 0, SEARCH_TRACK_PAGE_SIZE).await
            }
            None => {
                let db_tracks =
                    get_tracks(&self.db.pool, &self.search_term).await.unwrap_or_default();
                let total = db_tracks.len() as u64;
                Ok((db_tracks, total))
            }
        };
        if let Ok((tracks, total)) = tracks {
            self.search_track_total = total;
            self.search_track_page = 0;
            self.search_result_tracks = tracks;
            self.state.selected_search_track.select(Some(0));
            self.state.search_track_scroll_state = self
                .state
                .search_track_scroll_state
                .content_length(self.search_result_tracks.len());
        }

        self.state.search_section = SearchSection::Artists;
        if self.search_result_artists.is_empty() {
            self.state.search_section = SearchSection::Albums;
        }
        if self.search_result_albums.is_empty() {
            self.state.search_section = SearchSection::Tracks;
        }
        if self.search_result_tracks.is_empty()
            && self.search_result_artists.is_empty()
            && self.search_result_albums.is_empty()
        {
            self.state.search_section = SearchSection::Artists;
        }
        self.search_term_last = self.search_term.clone();
        self.search_term = String::from("");

        self.searching = false;
    }

    pub(crate) async fn search_tracks_next_page(&mut self) {
        let total_pages = self.search_track_total.saturating_add(SEARCH_TRACK_PAGE_SIZE - 1)
            / SEARCH_TRACK_PAGE_SIZE;
        if self.search_track_page + 1 >= total_pages as usize {
            return;
        }
        self.search_track_page += 1;
        self.fetch_search_tracks_page().await;
    }

    pub(crate) async fn search_tracks_prev_page(&mut self) {
        if self.search_track_page == 0 {
            return;
        }
        self.search_track_page -= 1;
        self.fetch_search_tracks_page().await;
    }

    async fn fetch_search_tracks_page(&mut self) {
        let start_index = self.search_track_page as u64 * SEARCH_TRACK_PAGE_SIZE;
        let client = match &self.client {
            Some(c) => c.clone(),
            None => return,
        };
        match client
            .search_tracks(self.search_term_last.clone(), start_index, SEARCH_TRACK_PAGE_SIZE)
            .await
        {
            Ok((tracks, total)) => {
                self.search_track_total = total;
                self.search_result_tracks = tracks;
                self.state.selected_search_track.select(Some(0));
                self.state.search_track_scroll_state = self
                    .state
                    .search_track_scroll_state
                    .content_length(self.search_result_tracks.len());
            }
            Err(e) => {
                log::error!("Failed to fetch search tracks page {}: {}", self.search_track_page, e);
            }
        }
    }
}
