/* --------------------------
Main Library tab
    - This file defines the Library tab. The render_home function is called on every frame and generates all the widgets for the Library tab.
    - Layout is as such:
        outer_layout[0]: left - Artists list
        outer_layout[1]: center:
            center[0]: Tracks list
            center[1]: Bottom section with current song, progress bar, metadata, etc.
        outer_layout[2]: right:
            right[0]: Lyrics list
            right[1]: Queue list
-------------------------- */

use crate::database::extension::DownloadStatus;
use crate::select::SelectPane;
use crate::tui::App;
use crate::{helpers, keyboard::*, ui};

use crate::config::LyricsVisibility;
use crate::helpers::{format_release_date, PlayerLayout};
use crate::text::{find_all_subsequences, search_ranked_refs};
use ratatui::{
    prelude::*,
    widgets::*,
    widgets::{Block, Borders, Paragraph},
    Frame,
};
use ratatui_image::{Resize, StatefulImage};

/// Cells left of the covers.
const ALBUM_COVER_MARGIN: u16 = 2;
/// Narrower panes get no covers.
const ALBUM_COVER_MIN_PANE: u16 = 60;

/// The columns a tab is drawn in, outermost first.
pub(crate) type PaneChunks = std::rc::Rc<[Rect]>;

impl App {
    pub fn render_home(&mut self, app_container: Rect, frame: &mut Frame) {
        let is_vertical =
            self.layout_mode.is_vertical(app_container.width, self.vertical_threshold);
        let layout =
            if is_vertical { PlayerLayout::Compact } else { self.preferences.player_layout() };
        let (left, center, right) = if is_vertical {
            self.build_vertical_chunks(app_container)
        } else {
            self.build_horizontal_chunks(app_container, frame)
        };

        match self.state.active_tab {
            ActiveTab::Library => {
                self.render_library_artists(frame, left);
            }
            ActiveTab::Albums => {
                self.render_library_albums(frame, left);
            }
            _ => {}
        }
        self.render_library_center(frame, &center);
        self.render_player(frame, &center, layout);
        self.render_library_right(frame, right);
        self.hit_borders(app_container, is_vertical);
        self.create_popup(frame);
    }

    /// The wide layout shared by Library/Albums/Playlists: (list over artwork, tracks over the
    /// player, lyrics over the queue and download bar). Renders the artwork pane as it goes,
    /// since its size decides how much room the list gets.
    pub(crate) fn build_horizontal_chunks(
        &mut self,
        app_container: Rect,
        frame: &mut Frame,
    ) -> (PaneChunks, PaneChunks, PaneChunks) {
        let widths = self.preferences.horizontal_pane_widths(app_container.width);
        let outer_layout = Layout::horizontal(widths.map(Constraint::Length)).split(app_container);

        let left = self.render_artwork_pane(frame, outer_layout[0]);

        let center = Layout::default()
            .direction(Direction::Vertical)
            .constraints(vec![
                Constraint::Percentage(100),
                Constraint::Length(self.player_height(self.preferences.player_layout())),
            ])
            .split(outer_layout[1]);

        let has_lyrics = self.lyrics.as_ref().is_some_and(|(_, l, _)| !l.is_empty());
        let show_panel = self.show_lyrics_panel();

        let lyrics_slot_constraints = if show_panel {
            if has_lyrics && self.lyrics.as_ref().is_some_and(|(_, l, _)| l.len() != 1) {
                vec![
                    Constraint::Percentage(68),
                    Constraint::Percentage(32),
                    Constraint::Min(if self.download_item.is_some() { 3 } else { 0 }),
                ]
            } else {
                vec![
                    Constraint::Min(3),
                    Constraint::Percentage(100),
                    Constraint::Min(if self.download_item.is_some() { 3 } else { 0 }),
                ]
            }
        } else {
            vec![
                Constraint::Min(0),
                Constraint::Percentage(100),
                Constraint::Min(if self.download_item.is_some() { 3 } else { 0 }),
            ]
        };

        let right = Layout::default()
            .direction(Direction::Vertical)
            .constraints(lyrics_slot_constraints)
            .split(outer_layout[2]);

        (left, center, right)
    }

    /// The stacked layout shared by Library/Albums/Playlists in narrow mode, as the same
    /// (list, tracks + player, lyrics + queue + download) columns `build_horizontal_chunks` gives.
    /// From six rows: [list, tracks, lyrics, queue, download, player]. Lyrics is up to 5 rows
    /// (or 0 when hidden), download is 3 or 0, player is compact. The remaining space is
    /// split between list/tracks/queue using the preferred (a, b, c) vertical pane ratios.
    pub(crate) fn build_vertical_chunks(
        &self,
        app_container: Rect,
    ) -> (PaneChunks, PaneChunks, PaneChunks) {
        let player_height = self.player_height(PlayerLayout::Compact);
        let download_height = if self.download_item.is_some() { 3 } else { 0 };
        let lyrics_height = if self.show_lyrics_panel() {
            // up to 3 lines, fewer when that's all there is (a message counts as one); wrapped
            // at the width the pane renders them
            let width = (app_container.width as usize).saturating_sub(6);
            let lines = self.lyrics.as_ref().map_or(0, |(_, lyrics, _)| {
                lyrics.iter().take(3).map(|l| helpers::wrap_to_width(&l.text, width).len()).sum()
            });
            lines.clamp(1, 3) as u16 + 2
        } else {
            0
        };
        let (a, b, c) = self.preferences.vertical_pane_ratios;

        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints(vec![
                Constraint::Fill(a),
                Constraint::Fill(b),
                Constraint::Length(lyrics_height),
                Constraint::Fill(c),
                Constraint::Length(download_height),
                Constraint::Length(player_height),
            ])
            .split(app_container);

        (
            PaneChunks::from(vec![chunks[0]]),
            PaneChunks::from(vec![chunks[1], chunks[5]]),
            PaneChunks::from(vec![chunks[2], chunks[3], chunks[4]]),
        )
    }

    fn render_download_bar(&self, frame: &mut Frame, area: Rect) {
        let Some(download_item) = &self.download_item else {
            return;
        };
        let progress = (download_item.progress * 100.0).round() / 100.0;
        let progress_text = format!("{:.1}%", progress);

        let p = Paragraph::new(format!(
            "{} {} - {}",
            self.spinner_stages[self.spinner], progress_text, download_item.name,
        ))
        .style(Style::default().fg(self.theme.resolve(&self.theme.foreground)))
        .block(
            self.pane_block(false).title(self.pane_title("Downloading", false)).title_top(
                self.pane_count(
                    format!(
                        "{}/{}",
                        (download_item.done + 1).min(download_item.total),
                        download_item.total
                    ),
                    "",
                    false,
                )
                .right_aligned(),
            ),
        );

        frame.render_widget(p, area);
    }

    /// The left column: the list above, the cover in its own block below.
    pub(crate) fn render_artwork_pane(
        &mut self,
        frame: &mut Frame,
        outer_area: Rect,
    ) -> std::rc::Rc<[Rect]> {
        let whole = Layout::vertical([Constraint::Percentage(100)]).split(outer_area);
        if !self.preferences.player_layout().large_cover() {
            return whole;
        }

        let block = self.pane_block(false).title(self.pane_title("Artwork", false));
        let chunk_area = block.inner(outer_area);
        let resize =
            if self.preferences.crop_cover { Resize::Crop(None) } else { Resize::Scale(None) };
        let Some((img_area, cover_art)) = self.fit_cover(chunk_area.as_size(), resize) else {
            return whole;
        };

        let block_height = img_area.height + 2;
        let layout = Layout::vertical([
            Constraint::Length(outer_area.height.saturating_sub(block_height)), // list
            Constraint::Length(block_height),                                   // cover
        ])
        .split(outer_area);

        frame.render_widget(block, layout[1]);

        let inner = layout[1].inner(Margin { vertical: 1, horizontal: 1 });
        let centered = Rect {
            x: inner.x + (inner.width.saturating_sub(img_area.width)) / 2,
            y: inner.y + (inner.height.saturating_sub(img_area.height)) / 2,
            width: img_area.width,
            height: img_area.height,
        };
        frame.render_stateful_widget(StatefulImage::default(), centered, cover_art);
        self.hit(centered, crate::mouse::Target::PlayerTitle);

        layout
    }

    fn render_library_artists(&mut self, frame: &mut Frame, left: std::rc::Rc<[Rect]>) {
        let focused = self.state.active_section == ActiveSection::List;
        let artist_block = self.pane_block(focused);
        let artist_highlight_style = self.selection_style(focused);

        let artists = search_ranked_refs(&self.artists, &self.state.artists_search_term, true);

        // dynamic pageup/down height calc
        let artist_block_inner = artist_block.inner(left[0]);
        let playlist_block_inner_h = artist_block_inner.height as usize;
        self.left_list_height = playlist_block_inner_h.max(1);

        let items_len = artists.len();
        let (window, mut view_state) = Self::visible_window(
            &mut self.state.selected_artist,
            items_len,
            playlist_block_inner_h,
            10,
        );

        // no header: a number beside an artist can only be its album count, and the word
        let count_width = if self.artist_album_count {
            artists.iter().map(|a| helpers::figure_width(a.album_count)).max().unwrap_or(0)
        } else {
            0
        };
        let name_width = self.left_name_width(artist_block_inner, count_width);

        let items = artists[window]
            .iter()
            .map(|artist| {
                let is_playing = self
                    .state
                    .queue
                    .get(self.state.current_playback_state.current_index)
                    .is_some_and(|song| {
                        song.album_artists.iter().any(|a| a.id == artist.id)
                            || song.album_artists.iter().any(|a| a.name == artist.name)
                    });
                let color = if is_playing {
                    self.theme.primary_color
                } else {
                    self.theme.resolve(&self.theme.foreground)
                };
                let base_style = if is_playing {
                    Style::default().fg(color).italic()
                } else {
                    Style::default().fg(color)
                };

                let mut item = Text::default();
                if artist.user_data.is_favorite {
                    item.push_span(Span::styled(
                        format!("{} ", self.symbols.favorite),
                        Style::default().fg(self.theme.primary_color),
                    ));
                }

                // underline the matching search subsequence ranges
                let matches = find_all_subsequences(&self.state.artists_search_term, &artist.name);
                for span in ui::highlight_matches(&artist.name, &matches, base_style) {
                    item.push_span(span);
                }

                // 0 means the server didn't say, not no albums
                let count = if count_width > 0 && artist.album_count > 0 {
                    Text::from(artist.album_count.to_string())
                        .alignment(Alignment::Right)
                        .fg(self.theme.resolve(&self.theme.foreground_dim))
                } else {
                    Text::raw("")
                };

                Row::new(vec![Cell::from(Self::ellipsize(item, name_width)), Cell::from(count)])
            })
            .collect::<Vec<Row>>();

        let mut widths = vec![Constraint::Percentage(100)];
        if count_width > 0 {
            widths.push(Constraint::Length(count_width as u16));
        }
        widths.push(Constraint::Length(1)); // scrollbar compensation

        let list = Table::new(items, widths)
            .block(if self.state.artists_search_term.is_empty() {
                artist_block
                    .title_alignment(Alignment::Right)
                    .title_top(self.pane_title("All", focused).left_aligned())
                    .title_top(
                        self.pane_count(self.artists.len(), "artists", focused).right_aligned(),
                    )
                    .title_position(TitlePosition::Bottom)
            } else {
                artist_block
                    .title_alignment(Alignment::Right)
                    .title_top(
                        self.pane_title(
                            format!("Matching: {}", self.state.artists_search_term),
                            focused,
                        )
                        .left_aligned(),
                    )
                    .title_top(self.pane_count(items_len, "artists", focused).right_aligned())
                    .title_position(TitlePosition::Bottom)
            })
            .highlight_symbol(self.selector())
            .row_highlight_style(artist_highlight_style);

        frame.render_stateful_widget(list, left[0], &mut view_state);
        self.hit_list(
            left[0],
            crate::mouse::Target::Pane(ActiveSection::List),
            0,
            self.state.selected_artist.offset(),
            items_len,
        );

        ui::render_scrollbar(frame, left[0], &mut self.state.artists_scroll_state, &self.theme);

        if self.locally_searching && self.state.active_section == ActiveSection::List {
            frame.render_widget(
                self.pane_block(true).title(
                    self.pane_title(format!("Searching: {}", self.state.artists_search_term), true),
                ),
                left[0],
            );
        }
    }

    fn render_library_albums(&mut self, frame: &mut Frame, left: std::rc::Rc<[Rect]>) {
        let focused = self.state.active_section == ActiveSection::List;
        let album_block = self.pane_block(focused);
        let album_highlight_style = self.selection_style(focused);

        let albums = search_ranked_refs(&self.albums, &self.state.albums_search_term, true);

        // a bare figure beside a genre - or worse a year - doesn't say what it counts, so the
        // group views get a header. An album row doesn't need one, its figure is clearly a year
        let group_view = self.state.album_view != crate::album_groups::AlbumView::Albums;

        // dynamic pageup/down height calc
        let album_block_inner = album_block.inner(left[0]);
        let playlist_block_inner_h =
            (album_block_inner.height as usize).saturating_sub(group_view as usize);
        self.left_list_height = playlist_block_inner_h.max(1);

        let mut trailing_width =
            albums.iter().map(|a| self.album_trailing_width(a)).max().unwrap_or(0);
        if group_view {
            trailing_width = trailing_width.max("Albums".len());
        }
        let text_width = self.left_name_width(album_block_inner, trailing_width);
        // albums get an artist column, a group row has none
        let artist_width = if group_view { 0 } else { text_width * 3 / 10 };
        let name_width = text_width.saturating_sub(if group_view { 0 } else { artist_width + 1 });

        let items_len = albums.len();
        let (window, mut view_state) = Self::visible_window(
            &mut self.state.selected_album,
            items_len,
            playlist_block_inner_h,
            10,
        );

        let items = albums[window]
            .iter()
            .map(|album| {
                let is_playing = self
                    .state
                    .queue
                    .get(self.state.current_playback_state.current_index)
                    .is_some_and(|song| song.album_id == album.id);
                let color = if is_playing {
                    self.theme.primary_color
                } else {
                    self.theme.resolve(&self.theme.foreground)
                };
                let base_style = if is_playing {
                    Style::default().fg(color).italic()
                } else {
                    Style::default().fg(color)
                };

                let mut name = Line::default();
                if album.user_data.is_favorite {
                    name.push_span(Span::styled(
                        format!("{} ", self.symbols.favorite),
                        Style::default().fg(self.theme.primary_color),
                    ));
                }

                // underline the matching search subsequence ranges
                let matches = find_all_subsequences(&self.state.albums_search_term, &album.name);
                for span in ui::highlight_matches(&album.name, &matches, base_style) {
                    name.push_span(span);
                }

                let dim = Style::default().fg(self.theme.resolve(&self.theme.foreground_dim));
                let mut cells = vec![Cell::from(Self::ellipsize_line(name, name_width))];
                if !group_view {
                    let artists = album
                        .album_artists
                        .iter()
                        .map(|a| a.name.as_str())
                        .collect::<Vec<&str>>()
                        .join(", ");
                    cells.push(Cell::from(Self::ellipsize_line(
                        Line::from(Span::styled(artists, dim)),
                        artist_width,
                    )));
                }
                cells.push(Cell::from(
                    Text::from(self.album_trailing_figure(album))
                        .alignment(Alignment::Right)
                        .style(dim),
                ));
                Row::new(cells)
            })
            .collect::<Vec<Row>>();

        let accent = self.pane_accent(focused);
        let separator = &self.symbols.separator;
        let searching = !self.state.albums_search_term.is_empty();

        let mut title = match &self.state.album_facet {
            Some(facet) => Line::from(vec![
                Span::raw(format!("{} {} ", facet.view().name(), separator)),
                Span::styled(facet.label(), Style::default().fg(self.theme.primary_color)),
            ])
            .fg(accent),
            None if searching => Line::default().fg(accent),
            None => self.pane_title("All", focused),
        };
        if searching {
            if !title.spans.is_empty() {
                title.push_span(Span::raw(format!(" {} ", separator)));
            }
            title.push_span(Span::raw(format!("Matching: {}", self.state.albums_search_term)));
        }

        let count = if searching { items_len } else { self.albums.len() };
        let mut back_width = 0;
        let mut album_block = album_block
            .title_alignment(Alignment::Right)
            .title_top(title.left_aligned())
            .title_top(self.pane_count(count, self.album_pane_noun(), focused).right_aligned())
            .title_position(TitlePosition::Bottom);
        if let Some(facet) = &self.state.album_facet {
            let back = Line::from(vec![
                format!(" Back to {} ", facet.view().name().to_lowercase())
                    .fg(self.theme.resolve(&self.theme.section_title)),
                format!("{} ", self.key_hint(&Action::Cancel, "<Esc>"))
                    .fg(self.theme.primary_color)
                    .bold(),
            ]);
            back_width = back.width();
            album_block = album_block.title_bottom(back.centered());
        }

        let mut widths = vec![Constraint::Percentage(100)];
        if !group_view {
            widths.push(Constraint::Length(artist_width as u16));
        }
        widths.extend([
            Constraint::Length(trailing_width as u16),
            Constraint::Length(1), // scrollbar compensation
        ]);

        let mut list = Table::new(items, widths)
            .block(album_block)
            .highlight_symbol(self.selector())
            .row_highlight_style(album_highlight_style);
        if group_view {
            list = list.header(self.left_header(vec![
                Cell::from(self.album_pane_noun_singular()),
                Cell::from(Text::from("Albums").alignment(Alignment::Right)),
            ]));
        }

        frame.render_stateful_widget(list, left[0], &mut view_state);
        let offset = self.state.selected_album.offset();
        self.hit_list(
            left[0],
            crate::mouse::Target::Pane(ActiveSection::List),
            group_view as u16,
            offset,
            items_len,
        );
        if back_width > 0 {
            // centred between the corners, as ratatui places it
            let area = left[0];
            let inner = area.width.saturating_sub(2) as usize;
            let start = 1 + inner.saturating_sub(back_width) / 2;
            let row =
                Rect::new(area.x, area.bottom().saturating_sub(1), area.width.saturating_sub(1), 1);
            self.hit_span(row, start, back_width, crate::mouse::Target::FacetBack);
        }

        ui::render_scrollbar(frame, left[0], &mut self.state.albums_scroll_state, &self.theme);

        if self.locally_searching && self.state.active_section == ActiveSection::List {
            frame.render_widget(
                self.pane_block(true).title(
                    self.pane_title(format!("Searching: {}", self.state.albums_search_term), true),
                ),
                left[0],
            );
        }
    }

    /// Individual widget rendering functions
    pub fn render_library_right(&mut self, frame: &mut Frame, right: std::rc::Rc<[Rect]>) {
        let has_lyrics = self.lyrics.as_ref().is_some_and(|(_, l, _)| !l.is_empty());

        let show_panel = self.show_lyrics_panel();

        if show_panel {
            let focused = self.state.active_section == ActiveSection::Lyrics;
            let lyrics_block = self.pane_block(focused);

            if !has_lyrics {
                let message = if self.lyrics_fetching.is_some() {
                    format!("{} Fetching lyrics", self.spinner_stages[self.spinner])
                } else {
                    "No lyrics available".to_string()
                };
                let message_paragraph = Paragraph::new(message)
                    .block(
                        lyrics_block
                            .title_alignment(Alignment::Left)
                            .title(self.pane_title("Lyrics", focused)),
                    )
                    .fg(self.theme.resolve(&self.theme.foreground))
                    .wrap(Wrap { trim: false })
                    .alignment(Alignment::Center);

                frame.render_widget(message_paragraph, right[0]);
            } else if let Some((_, lyrics, time_synced)) = &self.lyrics {
                // this will show the lyrics in a scrolling list
                let items = lyrics
                    .iter()
                    .enumerate()
                    .map(|(index, lyric)| {
                        let mut style = Style::default();
                        if *time_synced {
                            let is_current = index == self.state.current_lyric
                                && Some(index) != self.state.selected_lyric.selected();
                            if is_current {
                                style =
                                    style.fg(self.theme.primary_color).add_modifier(Modifier::BOLD);
                            } else {
                                if index > self.state.current_lyric {
                                    style = style.fg(self.theme.resolve(&self.theme.foreground));
                                } else {
                                    style =
                                        style.fg(self.theme.resolve(&self.theme.foreground_dim));
                                }
                            }
                        } else {
                            style = style.fg(self.theme.resolve(&self.theme.foreground));
                        }

                        let width = (right[0].width as usize).saturating_sub(6);
                        ListItem::new(Text::from(
                            helpers::wrap_to_width(&lyric.text, width).join("\n"),
                        ))
                        .style(style)
                    })
                    .collect::<Vec<ListItem>>();

                let list = List::new(items)
                    .block(
                        lyrics_block
                            .title_alignment(Alignment::Left)
                            .title(self.pane_title("Lyrics", focused)),
                    )
                    .highlight_symbol(self.selector())
                    // synced: the cursor is the playing line, so lit from anywhere. unsynced:
                    // a reading position, lit only while focused
                    .highlight_style(self.selection_style(*time_synced || focused))
                    .scroll_padding((right[0].height / 2) as usize)
                    .repeat_highlight_symbol(false);

                let position =
                    self.state.selected_lyric.selected().unwrap_or(self.state.current_lyric);
                let lyric_count = lyrics.len();

                frame.render_stateful_widget(list, right[0], &mut self.state.selected_lyric);

                // counts lyric lines, not rows, so wrapping makes the thumb coarser
                let mut lyrics_scroll_state = ScrollbarState::new(lyric_count).position(position);
                ui::render_scrollbar(frame, right[0], &mut lyrics_scroll_state, &self.theme);
            }
        }
        if show_panel && has_lyrics {
            self.hit_list(right[0], crate::mouse::Target::Pane(ActiveSection::Lyrics), 0, 0, 0);
        }
        self.render_library_queue(frame, right[1]);
        self.render_download_bar(frame, right[2]);
    }

    pub fn render_library_queue(&mut self, frame: &mut Frame, area: Rect) {
        let focused = self.state.active_section == ActiveSection::Queue;
        let queue_block = self.pane_block(focused);

        let total = self.state.queue.len();
        let height = area.height.saturating_sub(2) as usize;

        let current = self.state.current_playback_state.current_index;
        let auto_scroll = self.state.active_section != ActiveSection::Queue;
        if auto_scroll && !self.state.selected_queue_item_manual_override {
            self.state.selected_queue_item.select(Some(current));
        }

        let offset = if !auto_scroll {
            // ratatui only sees a slice now, so it can't follow the cursor for us
            Self::scroll_offset(
                self.state.selected_queue_item.selected(),
                self.state.selected_queue_item.offset(),
                total,
                height,
                0,
            )
        } else {
            current.saturating_sub(1).min(total.saturating_sub(height))
        };

        // redrawn on every progress tick, and a shuffled library runs to thousands of entries
        let start = offset.min(total);
        let end = start.saturating_add(height).saturating_add(1).min(total);

        // short of the cursor, and the scrollbar with a gap before it
        let width = (queue_block.inner(area).width as usize)
            .saturating_sub(Line::from(self.selector()).width() + 2);
        let items = self.state.queue[start..end]
            .iter()
            .enumerate()
            .map(|(row, song)| {
                let index = start + row;
                let mut text = Line::default();

                if song.is_in_queue {
                    text.push_span(Span::styled(
                        "+ ",
                        Style::default().fg(self.theme.primary_color),
                    ));
                }
                if song.is_favorite {
                    text.push_span(Span::styled(
                        format!("{} ", self.symbols.favorite),
                        Style::default().fg(self.theme.primary_color),
                    ));
                }

                let (main_fg, artist_fg) = if focused {
                    (
                        self.theme.resolve(&self.theme.foreground),
                        self.theme.resolve(&self.theme.foreground_dim),
                    )
                } else {
                    // queue NOT focused → dim history
                    if index < current {
                        (
                            self.theme.resolve(&self.theme.foreground_dim),
                            self.theme.resolve(&self.theme.foreground_dim),
                        )
                    } else {
                        (
                            self.theme.resolve(&self.theme.foreground),
                            self.theme.resolve(&self.theme.foreground_dim),
                        )
                    }
                };

                text.push_span(Span::styled(song.name.as_str(), Style::default().fg(main_fg)));

                let artists = Line::from(Span::styled(
                    format!(" {} {}", self.symbols.separator, song.artists.join(", ")),
                    Style::default().fg(artist_fg),
                ));

                ListItem::new(Self::ellipsize_with_trail(text, artists, width))
            })
            .collect::<Vec<ListItem>>();

        let queue_title = if self.state.shuffle {
            format!("{} Queue", self.symbols.shuffle)
        } else {
            "Queue".to_string()
        };

        if self.state.queue.is_empty() {
            let empty_message = Paragraph::new(vec![
                Line::from("Queue is empty").fg(self.theme.resolve(&self.theme.foreground_dim)),
                Line::from(vec![
                    self.key_hint(&Action::Enter, "<Enter>").fg(self.theme.primary_color).bold(),
                    " to play, ".fg(self.theme.resolve(&self.theme.foreground_dim)),
                    self.key_hint(&Action::QueueTempBack, "<e>")
                        .fg(self.theme.primary_color)
                        .bold(),
                    " to enqueue".fg(self.theme.resolve(&self.theme.foreground_dim)),
                ]),
            ])
            .block(
                queue_block
                    .title_alignment(Alignment::Right)
                    .title_top(self.pane_title(queue_title, focused).left_aligned())
                    .padding(Padding::new(0, 0, (area.height / 2).saturating_sub(1), 0)),
            )
            .alignment(Alignment::Center)
            .wrap(Wrap { trim: false });

            frame.render_widget(empty_message, area);
            return;
        }

        // counts down through the playing track
        let after: u64 = self.state.queue.iter().skip(current + 1).map(|s| s.run_time_ticks).sum();
        let playing = self.state.queue.get(current).map_or(0.0, |s| {
            (s.run_time_ticks as f64 / 10_000_000.0 - self.state.current_playback_state.position)
                .max(0.0)
        });
        let remaining_queue_duration =
            helpers::format_seconds(after / 10_000_000 + playing.ceil() as u64);

        let list = List::new(items)
            .block(
                queue_block
                    .title_alignment(Alignment::Right)
                    .title_top(self.pane_title(queue_title, focused).left_aligned())
                    .title_top(
                        self.pane_meta(
                            &[
                                (
                                    format!(
                                        "{}/{}",
                                        self.state.current_playback_state.current_index + 1,
                                        total
                                    ),
                                    String::new(),
                                ),
                                (remaining_queue_duration, String::new()),
                            ],
                            focused,
                        )
                        .right_aligned(),
                    )
                    .title_position(TitlePosition::Bottom),
            )
            .highlight_symbol(self.selector())
            .highlight_style(self.selection_style(true))
            .repeat_highlight_symbol(true);

        self.state.selected_queue_item = self.state.selected_queue_item.with_offset(offset);

        // off-screen cursor would be clamped onto an edge row
        let mut view_state = ratatui::widgets::ListState::default().with_selected(
            self.state
                .selected_queue_item
                .selected()
                .filter(|&s| s >= start && s < start + height)
                .map(|s| s - start),
        );
        frame.render_stateful_widget(list, area, &mut view_state);
        self.hit_list(area, crate::mouse::Target::Pane(ActiveSection::Queue), 0, start, total);

        let position = if auto_scroll {
            current
        } else {
            self.state.selected_queue_item.selected().unwrap_or(current)
        };
        let mut queue_scroll_state = ScrollbarState::new(total).position(position);
        ui::render_scrollbar(frame, area, &mut queue_scroll_state, &self.theme);
    }

    fn render_library_center(&mut self, frame: &mut Frame, center: &std::rc::Rc<[Rect]>) {
        let focused = self.state.active_section == ActiveSection::Tracks;
        let track_block = self.pane_block(focused);

        // dynamic pageup/down height calc
        let table_block_inner = track_block.inner(center[0]);
        let header_h: u16 = 1;
        let table_body_h = table_block_inner.height.saturating_sub(header_h) as usize;
        self.track_list_height = table_body_h.max(1);

        let current_track = self.state.queue.get(self.state.current_playback_state.current_index);

        let mut track_highlight_style = self.selection_style(focused);

        let selected_track = match self.state.active_tab {
            ActiveTab::Library => self.selected_id(Selectable::Track),
            ActiveTab::Albums => self.selected_id(Selectable::AlbumTrack),
            _ => return,
        };
        if current_track.is_some() && current_track.unwrap().id == selected_track {
            track_highlight_style = track_highlight_style.add_modifier(Modifier::ITALIC);
        }

        match self.state.active_tab {
            ActiveTab::Library => {
                self.render_library_tracks_table(frame, center, track_block, track_highlight_style);
            }
            ActiveTab::Albums => {
                self.render_album_tracks_table(frame, center, track_block, track_highlight_style);
            }
            _ => {}
        }

        // change section Title to 'Searching: TERM' if locally searching
        if self.locally_searching {
            let searching_instructions = Line::from(vec![
                " Confirm ".fg(self.theme.resolve(&self.theme.section_title)),
                self.key_hint(&Action::Enter, "<Enter>").fg(self.theme.primary_color).bold(),
                " Clear and keep selection ".fg(self.theme.resolve(&self.theme.section_title)),
                format!("{} ", self.key_hint(&Action::Cancel, "<Esc>"))
                    .fg(self.theme.primary_color)
                    .bold(),
            ]);
            if self.state.active_section == ActiveSection::Tracks {
                frame.render_widget(
                    self.pane_block(true)
                        .title(self.pane_title(
                            format!(
                                "Searching: {}",
                                if self.state.active_tab == ActiveTab::Library {
                                    self.state.tracks_search_term.clone()
                                } else {
                                    self.state.album_tracks_search_term.clone()
                                }
                            ),
                            true,
                        ))
                        .title_bottom(searching_instructions.alignment(Alignment::Center)),
                    center[0],
                );
            }
        }

        ui::render_scrollbar(
            frame,
            center[0],
            if self.state.active_tab == ActiveTab::Library {
                &mut self.state.tracks_scroll_state
            } else {
                &mut self.state.album_tracks_scroll_state
            },
            &self.theme,
        );
    }

    /// These are split into two basically the same functions because the tracks are rendered differently
    ///
    fn render_library_tracks_table(
        &mut self,
        frame: &mut Frame,
        center: &std::rc::Rc<[Rect]>,
        track_block: Block,
        track_highlight_style: Style,
    ) {
        let focused = self.state.active_section == ActiveSection::Tracks;
        let view = self.track_view();
        let rows = view.rows();

        let show_disc = self
            .tracks
            .iter()
            .filter(|t| !t.is_album_header())
            .any(|t| (if t.parent_index_number > 0 { t.parent_index_number } else { 1 }) != 1);
        let show_lyrics_column = !matches!(self.lyrics_visibility, LyricsVisibility::Never);
        let show_album_column = self.album_column.is_visible(
            !self.state.tracks_search_term.is_empty(),
            center[0].width,
            self.album_column_threshold,
        );

        let select_mode = self.select.is_active_in(SelectPane::Library);
        let selection = self.state.selected_track.selected().unwrap_or(0);

        // from the whole list so the column doesn't jitter while scrolling, and from the
        // largest tick count rather than the longest string - longer never formats shorter
        let max_duration_len = rows
            .iter()
            .map(|&m| self.tracks[m].run_time_ticks)
            .max()
            .map_or(0, |ticks| helpers::format_ticks(ticks).len())
            .max("Duration".len());

        let table_inner = track_block.inner(center[0]);
        let body_height = (table_inner.height as usize).saturating_sub(1);

        // search results aren't grouped by album
        let covers = self.preferences.album_covers
            && self.picker.is_some()
            && self.state.tracks_search_term.is_empty()
            && center[0].width >= ALBUM_COVER_MIN_PANE;
        let cover_rows = self.preferences.album_cover_rows;
        let cover_width = self.square_width(cover_rows);
        // covers sit in the padding, clear of the cursor bar
        let track_block = if covers {
            track_block.padding(Padding::left(ALBUM_COVER_MARGIN + cover_width + 1))
        } else {
            track_block
        };

        // the header of an album scrolled into, drawn over the top row
        let searching = !self.state.tracks_search_term.is_empty();
        let sticky_header = |start: usize| {
            view.header_at_or_above(&self.tracks, start)
                .map(|(row, _)| row)
                .filter(|&row| !searching && row < start)
        };
        let (mut window, mut view_state) =
            Self::visible_window(&mut self.state.selected_track, rows.len(), body_height, 0);
        if sticky_header(window.start).is_some()
            && self.state.selected_track.selected() == Some(window.start)
        {
            *self.state.selected_track.offset_mut() -= 1;
            (window, view_state) =
                Self::visible_window(&mut self.state.selected_track, rows.len(), body_height, 0);
        }
        let mut models = rows[window.clone()].to_vec();
        if let Some(header) = sticky_header(window.start) {
            models[0] = rows[header];
        }
        // the window has a spare, partly drawn row
        let whole_rows = window.len().min(body_height);
        let cover_slots = if covers {
            crate::discography::album_cover_slots(
                &self.tracks,
                rows,
                window.start..window.start + whole_rows,
                cover_rows as usize,
            )
        } else {
            vec![]
        };

        let mut ruled_gaps: Vec<usize> = vec![];
        let items = models
            .iter()
            .enumerate()
            .map(|(line, &model)| {
                let track = &self.tracks[model];
                let title_str = track.name.to_string();

                if track.is_album_header() {
                    let duration = helpers::format_ticks(track.run_time_ticks);

                    let album_id = track.header_album_id().unwrap_or_default();
                    // by position, a lookup by id scans the whole discography
                    let album = &self.tracks[crate::discography::album_span(&self.tracks, model)];

                    let (any_queued, any_downloading, any_not_downloaded, all_downloaded) = album
                        .iter()
                        .fold((false, false, false, true), |(aq, ad, and, all), track| {
                            (
                                aq || matches!(track.download_status, DownloadStatus::Queued),
                                ad || matches!(track.download_status, DownloadStatus::Downloading),
                                and || matches!(
                                    track.download_status,
                                    DownloadStatus::NotDownloaded
                                ),
                                all && matches!(track.download_status, DownloadStatus::Downloaded),
                            )
                        });

                    let download_status =
                        match (any_queued, any_downloading, all_downloaded, any_not_downloaded) {
                            (_, true, _, false) => self.spinner_stages[self.spinner].as_str(),
                            (true, _, _, false) => &self.symbols.queued,
                            (_, _, true, false) => &self.symbols.downloaded,
                            _ => "",
                        };

                    let plays_current = self
                        .state
                        .queue
                        .get(self.state.current_playback_state.current_index)
                        .is_some_and(|s| s.album_id == album_id);
                    // a collapsed album hides the now-playing highlight, so surface it on the
                    // header.
                    let plays_hidden_current =
                        plays_current && self.collapsed_albums.contains(album_id);
                    // tick once the whole album is marked, dot while only part of it is
                    let album_mark = if select_mode {
                        let marked =
                            album.iter().filter(|t| self.select.is_selected(&t.id)).count();
                        match marked {
                            0 => crate::ui::Mark::None,
                            n if n == album.len() => crate::ui::Mark::Selected,
                            _ => crate::ui::Mark::Partial,
                        }
                    } else {
                        crate::ui::Mark::None
                    };
                    let header_fg = if plays_hidden_current {
                        self.theme.primary_color
                    } else {
                        self.theme.resolve(&self.theme.album_header_foreground)
                    };

                    // this is the dummy that symbolizes the name of the album
                    let mut cells = vec![];
                    if select_mode {
                        cells.push(crate::ui::mark_cell(album_mark));
                    }
                    cells.push(
                        Cell::from(if track.production_year > 0 {
                            track.production_year.to_string()
                        } else {
                            String::new()
                        })
                        .style(Style::default().fg(header_fg)),
                    );
                    // appears-on albums trail a dimmed album artist
                    let mut title = Line::from(title_str);
                    if track.appears_on && !track.album_artist.is_empty() {
                        title.push_span(
                            Span::from(format!(
                                " {} {}",
                                self.symbols.separator, track.album_artist
                            ))
                            .fg(self.theme.resolve(&self.theme.foreground_dim))
                            .not_bold(),
                        );
                    }
                    if plays_current {
                        title = title.italic();
                    }
                    let rule = (self.preferences.album_dividers
                        && !self.collapsed_albums.contains(album_id))
                    .then(|| {
                        // cells clip it to their width
                        Span::from("─".repeat(table_inner.width as usize))
                            .fg(self.theme.resolve(&self.theme.foreground_dim))
                            .not_bold()
                            .not_italic()
                    });
                    if let Some(rule) = &rule {
                        title.push_span(" ");
                        title.push_span(rule.clone());
                    }

                    // disc, ⇊, ♥, ♪, Plays: marks get their own cell, the rule spans the rest
                    let download =
                        (!download_status.is_empty()).then(|| Cell::from(download_status));
                    let favorite = track.user_data.is_favorite.then(|| {
                        Cell::from(self.symbols.favorite.as_str()).fg(self.theme.primary_color)
                    });
                    let columns = [
                        (show_disc, None),
                        (self.client.is_some(), download),
                        (true, favorite),
                        (show_lyrics_column, None),
                        (true, None),
                    ];
                    let mut pending = Some(Cell::from(title).fg(header_fg));
                    let mut span = if show_album_column { 2 } else { 1 };
                    for (_, mark) in columns.into_iter().filter(|(shown, _)| *shown) {
                        match (mark, &rule) {
                            (None, Some(rule)) => {
                                pending.get_or_insert_with(|| Cell::from(rule.clone()));
                                span += 1;
                            }
                            (mark, _) => {
                                if let Some(cell) = pending.take() {
                                    cells.push(cell.column_span(span));
                                }
                                // not unwrap_or_default: a default cell spans no columns
                                cells.push(mark.unwrap_or_else(|| Cell::from("")));
                                span = 0;
                            }
                        }
                    }
                    if let Some(cell) = pending {
                        cells.push(cell.column_span(span));
                    }

                    let slack = max_duration_len.saturating_sub(duration.len());
                    let duration = match rule.filter(|_| slack > 0) {
                        Some(rule) => {
                            ruled_gaps.push(line);
                            Line::from(vec![
                                Span::styled("─".repeat(slack - 1), rule.style),
                                Span::from(" "),
                                Span::from(duration),
                            ])
                        }
                        None => Line::from(duration),
                    };
                    cells.push(Cell::from(Text::from(duration).alignment(Alignment::Right)).bold());

                    let mut row = Row::new(cells).style(Style::default().fg(header_fg)).bold();
                    if let Some(album_header_background) = self
                        .theme
                        .resolve_opt(&self.theme.album_header_background)
                        .filter(|_| self.preferences.album_header_background)
                    {
                        row = row.bg(album_header_background);
                    }
                    return row;
                }

                let all_subsequences =
                    find_all_subsequences(&self.state.tracks_search_term, &track.name);

                let is_selected = select_mode && self.select.is_selected(&track.id);
                let dimmed = select_mode && !is_selected;
                let (color, number_color) = self.track_colors(track, dimmed, is_selected);

                let mut cells: Vec<Cell> = vec![];
                if select_mode {
                    cells.push(crate::ui::mark_cell(if is_selected {
                        crate::ui::Mark::Selected
                    } else {
                        crate::ui::Mark::None
                    }));
                }
                cells.push(
                    Cell::from(format!("{}.", track.index_number))
                        .style(Style::default().fg(number_color)),
                );
                cells.push(Cell::from(if all_subsequences.is_empty() {
                    title_str.into()
                } else {
                    Line::from(ui::highlight_matches(
                        &track.name,
                        &all_subsequences,
                        Style::default().fg(color),
                    ))
                }));

                if show_album_column {
                    cells.push(Cell::from(track.album.clone()));
                }

                if show_disc {
                    cells.push(Cell::from(if track.parent_index_number > 0 {
                        format!("{}", track.parent_index_number)
                    } else {
                        String::from("1")
                    }));
                }

                self.push_track_status_cells(&mut cells, track, dimmed, show_lyrics_column);

                let mut style = Style::default().fg(color);
                if track.id == self.active_song_id {
                    style = style.italic();
                }

                Row::new(cells).style(style)
            })
            .collect::<Vec<Row>>();

        let track_instructions = self.track_select_instructions(SelectPane::Library);

        let mut widths: Vec<Constraint> = vec![];
        if select_mode {
            widths.push(Constraint::Length(2)); // ✓
        }
        widths.push(Constraint::Length(4)); // No.
        if show_album_column {
            widths.push(Constraint::Percentage(70)); // Title
            widths.push(Constraint::Percentage(30)); // Album
        } else {
            widths.push(Constraint::Percentage(100)); // Title
        }
        if show_disc {
            widths.push(Constraint::Length(1));
        }
        self.push_track_status_widths(&mut widths, show_lyrics_column, max_duration_len as u16);

        if self.tracks.is_empty() {
            // show a spinner while the discography is being fetched
            let (body, title) = if self.discography_load.loading {
                (
                    format!("{} Fetching discography", self.spinner_stages[self.spinner]),
                    self.pane_title(
                        if self.state.current_artist.name.is_empty() {
                            "Tracks".to_string()
                        } else {
                            self.state.current_artist.name.clone()
                        },
                        focused,
                    ),
                )
            } else {
                ("jellyfin-tui".to_string(), self.pane_title("Tracks", focused))
            };
            let message_paragraph = Paragraph::new(body)
                .block(
                    track_block
                        .title(title)
                        .fg(self.theme.resolve(&self.theme.border))
                        .border_type(self.border_type)
                        .padding(Padding::new(0, 0, center[0].height / 2, 0))
                        .title_bottom(track_instructions.alignment(Alignment::Center)),
                )
                .fg(self.theme.resolve(&self.theme.foreground))
                .wrap(Wrap { trim: false })
                .alignment(Alignment::Center);
            frame.render_widget(message_paragraph, center[0]);
            return;
        }

        // every matching row, not just the windowed ones built above
        let items_len = rows.len();
        let duration = helpers::format_seconds(
            self.tracks
                .iter()
                .filter(|t| !t.is_album_header())
                .map(|t| t.run_time_ticks / 10_000_000)
                .sum::<u64>(),
        );

        // `selection` is a view row; self.tracks is model order
        let selected_is_album =
            rows.get(selection).is_some_and(|&model| self.tracks[model].is_album_header());

        let mut header_cells: Vec<&str> = vec![];
        if select_mode {
            header_cells.push("");
        }
        header_cells.push(if selected_is_album { "Yr." } else { "No." });
        header_cells.push("Title");
        if show_album_column {
            header_cells.push("Album");
        }
        if show_disc {
            header_cells.push(&self.symbols.disc);
        }
        self.push_track_status_header(&mut header_cells, show_lyrics_column);

        let table = Table::new(items, widths)
            .block(
                if self.state.tracks_search_term.is_empty()
                    && !self.state.current_artist.name.is_empty()
                {
                    track_block
                        .title(self.pane_title(
                            format!(
                                "{}{}",
                                self.state.current_artist.name,
                                if self.discography_stale {
                                    format!(" {}", self.spinner_stages[self.spinner])
                                } else {
                                    String::new()
                                }
                            ),
                            focused,
                        ))
                        .title_top(
                            self.pane_meta(
                                &[
                                    (
                                        self.tracks
                                            .iter()
                                            .filter(|t| !t.is_album_header())
                                            .count()
                                            .to_string(),
                                        "tracks".to_string(),
                                    ),
                                    (duration, String::new()),
                                ],
                                focused,
                            )
                            .right_aligned(),
                        )
                        .title_bottom(track_instructions.centered())
                } else {
                    track_block
                        .title(self.pane_title(
                            format!("Matching: {}", self.state.tracks_search_term),
                            focused,
                        ))
                        .title_top(self.pane_count(items_len, "tracks", focused).right_aligned())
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
        self.hit_list(
            center[0],
            crate::mouse::Target::Pane(ActiveSection::Tracks),
            1,
            self.state.selected_track.offset(),
            rows.len(),
        );

        Self::render_rule_gaps(
            frame,
            table_inner,
            &ruled_gaps,
            whole_rows,
            max_duration_len as u16,
        );

        if covers {
            self.render_album_covers(frame, table_inner, cover_width, cover_rows, cover_slots);
        }
    }

    /// The rule across the column gap before the duration, which no cell reaches.
    fn render_rule_gaps(
        frame: &mut Frame,
        area: Rect,
        rows: &[usize],
        whole_rows: usize,
        duration_width: u16,
    ) {
        // scrollbar compensation, gap, duration, gap
        let Some(x) = area.right().checked_sub(2 + 1 + duration_width + 1) else {
            return;
        };
        let buffer = frame.buffer_mut();
        for &row in rows.iter().filter(|&&row| row < whole_rows) {
            let y = area.y + 1 + row as u16;
            if x > area.x && y < area.bottom() {
                // a copy of the rule beside it, selection highlight and all
                buffer[(x, y)] = buffer[(x - 1, y)].clone();
            }
        }
    }

    /// Draws the covers into the strip left of the tracks.
    fn render_album_covers(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        width: u16,
        rows: u16,
        slots: Vec<crate::discography::CoverSlot>,
    ) {
        let Some(picker) = self.picker.as_ref() else {
            return;
        };
        let font = picker.font_size();
        let edge = (width as u32 * font.width as u32).max(rows as u32 * font.height as u32);

        for slot in slots {
            let Some(album_id) = self.tracks[slot.header].header_album_id() else {
                continue;
            };
            let cover = Rect {
                x: area.x + ALBUM_COVER_MARGIN,
                // under the column names
                y: area.y + 1 + slot.top as u16,
                width,
                height: slot.shown.len() as u16,
            };
            if cover.right() > area.right() || cover.bottom() > area.bottom() {
                continue;
            }
            let whole = Size::new(width, slot.rows as u16);
            let shown = slot.shown.start as u16..slot.shown.end as u16;
            let Some(image) =
                self.album_covers.get(album_id, edge, whole, shown, picker, self.rounded_art)
            else {
                continue;
            };
            frame.render_stateful_widget(
                StatefulImage::default().resize(Resize::Fit(None)),
                cover,
                image,
            );
            if self.covers_flipped {
                frame.buffer_mut()[cover.as_position()].modifier.insert(Modifier::DIM);
            }
        }
    }

    fn render_album_tracks_table(
        &mut self,
        frame: &mut Frame,
        center: &std::rc::Rc<[Rect]>,
        track_block: Block,
        track_highlight_style: Style,
    ) {
        let focused = self.state.active_section == ActiveSection::Tracks;
        let tracks =
            search_ranked_refs(&self.album_tracks, &self.state.album_tracks_search_term, true);

        let show_disc = self.album_tracks.iter().any(|t| t.parent_index_number > 1);
        let show_lyrics_column = !matches!(self.lyrics_visibility, LyricsVisibility::Never);

        let body_height = (track_block.inner(center[0]).height as usize).saturating_sub(1);
        let (window, mut view_state) = Self::visible_window(
            &mut self.state.selected_album_track,
            tracks.len(),
            body_height,
            0,
        );

        let items = tracks[window]
            .iter()
            .map(|track| {
                let all_subsequences =
                    find_all_subsequences(&self.state.album_tracks_search_term, &track.name);

                let select_mode = self.select.is_active_in(SelectPane::Album);
                let is_selected = select_mode && self.select.is_selected(&track.id);

                let dimmed = select_mode && !is_selected;
                let (color, number_color) = self.track_colors(track, dimmed, is_selected);

                let mut cells: Vec<Cell> = vec![];
                if select_mode {
                    cells.push(crate::ui::mark_cell(if is_selected {
                        crate::ui::Mark::Selected
                    } else {
                        crate::ui::Mark::None
                    }));
                }
                cells.push(
                    Cell::from(format!("{}.", track.index_number))
                        .style(Style::default().fg(number_color)),
                );
                cells.push(Cell::from(if all_subsequences.is_empty() {
                    track.name.to_string().into()
                } else {
                    Line::from(ui::highlight_matches(
                        &track.name,
                        &all_subsequences,
                        Style::default().fg(color),
                    ))
                }));

                if show_disc {
                    cells.push(Cell::from(if track.parent_index_number > 0 {
                        format!("{}", track.parent_index_number)
                    } else {
                        String::from("1")
                    }));
                }

                self.push_track_status_cells(&mut cells, track, dimmed, show_lyrics_column);

                let mut row_style = Style::default().fg(color);
                if track.id == self.active_song_id {
                    row_style = row_style.italic();
                }

                Row::new(cells).style(row_style)
            })
            .collect::<Vec<Row>>();

        let track_instructions = self.track_select_instructions(SelectPane::Album);

        let mut widths: Vec<Constraint> = vec![];
        if self.select.is_active_in(SelectPane::Album) {
            widths.push(Constraint::Length(2)); // ✓
        }
        // whole list, so the numbers fit and the width holds while scrolling
        widths.push(Constraint::Length(tracks.len().to_string().len() as u16 + 2)); // No.
        widths.push(Constraint::Percentage(100)); // Title
        if show_disc {
            widths.push(Constraint::Length(1));
        }
        self.push_track_status_widths(&mut widths, show_lyrics_column, "Duration".len() as u16);

        if self.album_tracks.is_empty() {
            // show a spinner while the album is being fetched
            let (body, title) = if self.album_load.loading {
                (
                    format!("{} Fetching album", self.spinner_stages[self.spinner]),
                    self.pane_title(
                        if self.state.current_album.name.is_empty() {
                            "Tracks".to_string()
                        } else {
                            self.state.current_album.name.clone()
                        },
                        focused,
                    ),
                )
            } else {
                ("jellyfin-tui".to_string(), self.pane_title("Tracks", focused))
            };
            let message_paragraph = Paragraph::new(body)
                .block(
                    track_block
                        .title(title)
                        .fg(self.theme.resolve(&self.theme.border))
                        .border_type(self.border_type)
                        .padding(Padding::new(0, 0, center[0].height / 2, 0))
                        .title_bottom(track_instructions.alignment(Alignment::Center)),
                )
                .fg(self.theme.resolve(&self.theme.foreground))
                .wrap(Wrap { trim: false })
                .alignment(Alignment::Center);
            frame.render_widget(message_paragraph, center[0]);
            return;
        }

        // every matching row, not just the windowed ones built above
        let items_len = tracks.len();
        let duration =
            helpers::format_ticks(self.album_tracks.iter().map(|t| t.run_time_ticks).sum::<u64>());

        let mut header_cells: Vec<&str> = vec![];
        if self.select.is_active_in(SelectPane::Album) {
            header_cells.push("");
        }
        header_cells.push("No.");
        header_cells.push("Title");
        if show_disc {
            header_cells.push(&self.symbols.disc);
        }
        self.push_track_status_header(&mut header_cells, show_lyrics_column);

        let release =
            format_release_date(&self.state.current_album.premiere_date).unwrap_or_default();

        let table = Table::new(items, widths)
            .block(
                if self.state.album_tracks_search_term.is_empty()
                    && !self.state.current_album.name.is_empty()
                {
                    track_block
                        .title(self.pane_title(
                            format!(
                                "{} - {}{}",
                                self.state.current_album.name,
                                self.state
                                    .current_album
                                    .album_artists
                                    .iter()
                                    .map(|a| a.name.as_str())
                                    .collect::<Vec<&str>>()
                                    .join(", "),
                                release
                            ),
                            focused,
                        ))
                        .title_top(
                            self.pane_meta(
                                &[
                                    (
                                        self.album_tracks
                                            .iter()
                                            .filter(|t| !t.is_album_header())
                                            .count()
                                            .to_string(),
                                        "tracks".to_string(),
                                    ),
                                    (duration, String::new()),
                                ],
                                focused,
                            )
                            .right_aligned(),
                        )
                        .title_bottom(track_instructions.alignment(Alignment::Center))
                } else {
                    track_block
                        .title(self.pane_title(
                            format!("Matching: {}", self.state.album_tracks_search_term),
                            focused,
                        ))
                        .title_top(self.pane_count(items_len, "tracks", focused).right_aligned())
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
        let offset = self.state.selected_album_track.offset();
        self.hit_list(
            center[0],
            crate::mouse::Target::Pane(ActiveSection::Tracks),
            1,
            offset,
            items_len,
        );
    }

    pub(crate) fn track_select_instructions<'a>(&self, pane: SelectPane) -> Line<'a> {
        let label = Style::default().fg(self.theme.resolve(&self.theme.section_title));
        let key = Style::default().fg(self.theme.primary_color).add_modifier(Modifier::BOLD);

        if self.select.is_active_in(pane) {
            let (action_label, action_key) = match pane {
                SelectPane::Playlist => (" Remove ", self.key_hint(&Action::Delete, "<Delete>")),
                SelectPane::Library | SelectPane::Album => {
                    (" Add to playlist ", self.key_hint(&Action::Popup, "<p>"))
                }
            };
            Line::from(vec![
                Span::styled(format!(" {} selected ", self.select.len()), key),
                Span::styled(" Toggle ", label),
                Span::styled(self.key_hint(&Action::PlayPause, "<space>"), key),
                Span::styled(action_label, label),
                Span::styled(action_key, key),
                Span::styled(" Exit ", label),
                Span::styled(self.key_hint(&Action::Cancel, "<esc>"), key),
            ])
        } else {
            let mut line = vec![
                Span::styled(" Help ", label),
                Span::styled(self.key_hint(&Action::Help, "<?>"), key),
            ];
            // select mode acts on the server, so it is not offered while offline
            if self.client.is_some() {
                line.push(Span::styled(" Select ", label));
                line.push(Span::styled(self.key_hint(&Action::ToggleSelectMode, "<v>"), key));
            }
            line.push(Span::styled(" Quit ", label));
            line.push(Span::styled(format!("{} ", self.key_hint(&Action::Quit, "<^C>")), key));
            Line::from(line)
        }
    }

    /// Columns covered by a square image `height` rows tall, from the terminal's cell aspect.
    fn square_width(&self, height: u16) -> u16 {
        let font = self.picker.as_ref().map(|picker| picker.font_size());
        match font {
            Some(font) if font.width > 0 => {
                ((height as f32 * font.height as f32) / font.width as f32).round() as u16
            }
            _ => height * 2,
        }
    }

    /// `flac · 44.1 kHz · stereo · 1005 kbps`, plus the transcode and download flags.
    fn player_metadata(&self, room: usize, value: Color) -> Line<'_> {
        let Some(song) = self.state.queue.get(self.state.current_playback_state.current_index)
        else {
            return Line::default();
        };
        let playback = &self.state.current_playback_state;

        if playback.audio_samplerate == 0 && playback.hr_channels.is_empty() {
            return Line::from(Span::styled(
                format!("{} Loading metadata", self.spinner_stages[self.spinner]),
                Style::default().fg(self.theme.resolve(&self.theme.foreground_dim)),
            ));
        }

        let dim = self.theme.resolve(&self.theme.foreground_dim);
        let khz = playback.audio_samplerate as f32 / 1000.0;
        let samplerate = if khz.fract() == 0.0 {
            format!("{} kHz", khz as u32)
        } else {
            format!("{:.1} kHz", khz)
        };

        // least telling last: what gets dropped when the line won't fit
        let mut figures = vec![
            playback.file_format.clone(),
            samplerate,
            playback.hr_channels.clone(),
            format!("{} kbps", playback.audio_bitrate),
        ];
        let mut flags = Vec::new();
        if song.is_transcoded {
            flags.push("tc".to_string());
        }
        if song.url.contains("jellyfin-tui/downloads") {
            flags.push(self.symbols.downloaded.clone());
        }

        let separator = format!(" {} ", self.symbols.dot);
        loop {
            let parts = figures.iter().chain(flags.iter()).collect::<Vec<_>>();
            let text = parts.iter().map(|p| p.as_str()).collect::<Vec<_>>().join(&separator);
            // styled on the span, not the line: ellipsize rebuilds lines from their spans
            if Span::raw(&text).width() <= room {
                let mut spans = Vec::new();
                for (i, part) in parts.into_iter().enumerate() {
                    if i > 0 {
                        spans.push(separator.clone().fg(dim));
                    }
                    spans.push(part.clone().fg(value));
                }
                return Line::from(spans);
            }
            if figures.len() > 1 {
                figures.pop();
            } else if !flags.is_empty() {
                flags.clear();
            } else {
                return Line::default();
            }
        }
    }

    /// The bottom strip: cover, then title / artists / album, over the progress rail.
    pub fn render_player(
        &mut self,
        frame: &mut Frame,
        center: &std::rc::Rc<[Rect]>,
        layout: PlayerLayout,
    ) {
        if layout == PlayerLayout::Medium {
            return self.render_player_medium(frame, center[1]);
        }
        let with_cover = self.cover_art.is_some() && !layout.large_cover();
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(self.border_type)
            .fg(self.theme.resolve(&self.theme.border))
            .padding(Padding::new(1, if with_cover { 2 } else { 1 }, 0, 0));
        let inner = block.inner(center[1]);
        frame.render_widget(block, center[1]);
        if inner.is_empty() {
            return;
        }
        if self.nothing_playing() {
            return self.render_player_idle(frame, inner);
        }

        // a fixed square slot - covers aren't all 1:1, and sizing it to each one would shift
        // the text on every song change
        let art_width =
            if with_cover { self.square_width(inner.height).min(inner.width / 3) } else { 0 };
        let columns = Layout::horizontal([
            Constraint::Length(art_width),
            Constraint::Length(if art_width > 0 { 2 } else { 0 }),
            Constraint::Fill(1),
        ])
        .split(inner);

        if art_width > 0 {
            let slot = columns[0];
            if let Some((size, art)) = self.fit_cover(slot.as_size(), Resize::Fit(None)) {
                let centered = Rect {
                    x: slot.x + slot.width.saturating_sub(size.width) / 2,
                    y: slot.y + slot.height.saturating_sub(size.height) / 2,
                    width: size.width,
                    height: size.height,
                };
                frame.render_stateful_widget(StatefulImage::default(), centered, art);
                self.hit(centered, crate::mouse::Target::PlayerTitle);
            }
        }

        let width = columns[2].width as usize;
        // three rows fit title, artists and rail, a fourth gives the album its own line. The
        // block is centred beside the cover, so a taller strip pads it evenly above and below
        let album_own_row = inner.height >= 4;
        // a constraint per row rather than one per line: over a short strip the solver drops
        // whichever row it likes, and the rail is the one that can't go
        let rows = Layout::vertical([
            Constraint::Length(1),                        // title
            Constraint::Length(1),                        // artists
            Constraint::Length(u16::from(album_own_row)), // album · year, and the details
            Constraint::Length(1),                        // rail
        ])
        .flex(layout::Flex::Center)
        .split(columns[2]);
        let (title_row, artists_row, album_row, rail_row) = (rows[0], rows[1], rows[2], rows[3]);

        let song = self.state.queue.get(self.state.current_playback_state.current_index);
        let Some(song) = song else {
            return;
        };

        let dim = self.theme.resolve(&self.theme.foreground_dim);

        let mut title = vec![
            if song.is_favorite {
                format!("{} ", self.symbols.favorite).fg(self.theme.primary_color)
            } else {
                Span::default()
            },
            song.name.as_str().fg(self.theme.resolve(&self.theme.foreground)).bold(),
        ];
        let title_width: usize = title.iter().map(Span::width).sum();
        let album_width = Span::raw(song.album.as_str()).width();
        let mut album = vec![song.album.as_str().fg(dim)];
        if song.production_year > 0 {
            album.push(format!(" {} {}", self.symbols.dot, song.production_year).fg(dim));
        }
        let artists = Line::from(vec![
            format!("{} ", self.symbols.separator).fg(dim),
            song.artists.join(", ").fg(self.theme.resolve(&self.theme.foreground)),
        ]);

        self.hit_span(title_row, 0, title_width, crate::mouse::Target::PlayerTitle);
        if !album_own_row {
            title.push(" — ".fg(dim));
            title.append(&mut album);
            self.hit_span(
                title_row,
                title_width + 3,
                album_width,
                crate::mouse::Target::PlayerAlbum,
            );
        }
        frame.render_widget(
            Paragraph::new(Self::ellipsize(Line::from(title).into(), width)),
            title_row,
        );

        // the details share a line with the last bit of text - alone against the right edge
        // they read as an orphan
        let (shared_row, shared_line) = if album_own_row {
            frame
                .render_widget(Paragraph::new(Self::ellipsize(artists.into(), width)), artists_row);
            (album_row, Line::from(album))
        } else {
            (artists_row, artists)
        };

        // whatever is left of the line once what shares it has had its say
        let room = width.saturating_sub(shared_line.width() + 2);
        let metadata = if room >= 8 {
            self.player_metadata(room, self.theme.resolve(&self.theme.foreground_dim))
        } else {
            Line::default()
        };
        let metadata_width = metadata.width();
        let line =
            Layout::horizontal([Constraint::Fill(1), Constraint::Length(metadata_width as u16)])
                .split(shared_row);

        frame.render_widget(
            Paragraph::new(Self::ellipsize(
                shared_line.into(),
                line[0].width.saturating_sub(1) as usize,
            )),
            line[0],
        );
        if album_own_row {
            self.hit_artists(artists_row, &song.artists);
            self.hit_span(line[0], 0, album_width, crate::mouse::Target::PlayerAlbum);
        } else {
            self.hit_artists(line[0], &song.artists);
        }
        frame.render_widget(
            Paragraph::new(Self::ellipsize(metadata.into(), metadata_width)).right_aligned(),
            line[1],
        );

        self.render_progress(frame, rail_row, Some(song));
    }

    fn render_player_medium(&mut self, frame: &mut Frame, area: Rect) {
        let with_cover = self.cover_art.is_some();
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(self.border_type)
            .fg(self.theme.resolve(&self.theme.border))
            .padding(Padding::new(1, if with_cover { 2 } else { 1 }, 0, 0));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        if inner.is_empty() {
            return;
        }
        if self.nothing_playing() {
            return self.render_player_idle(frame, inner);
        }

        let art_width =
            if with_cover { self.square_width(inner.height).min(inner.width / 3) } else { 0 };
        let columns = Layout::horizontal([
            Constraint::Length(art_width),
            Constraint::Length(if art_width > 0 { 2 } else { 0 }),
            Constraint::Fill(1),
        ])
        .split(inner);

        if art_width > 0 {
            let slot = columns[0];
            if let Some((size, art)) = self.fit_cover(slot.as_size(), Resize::Fit(None)) {
                let centered = Rect {
                    x: slot.x + slot.width.saturating_sub(size.width) / 2,
                    y: slot.y + slot.height.saturating_sub(size.height) / 2,
                    width: size.width,
                    height: size.height,
                };
                frame.render_stateful_widget(StatefulImage::default(), centered, art);
                self.hit(centered, crate::mouse::Target::PlayerTitle);
            }
        }

        let width = columns[2].width as usize;
        let rows = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .flex(layout::Flex::Center)
        .split(columns[2]);
        let (title_row, artists_row, rail_row, metadata_row) = (rows[0], rows[1], rows[2], rows[3]);

        let Some(song) = self.state.queue.get(self.state.current_playback_state.current_index)
        else {
            return;
        };

        let dim = self.theme.resolve(&self.theme.foreground_dim);
        let mut title = vec![
            if song.is_favorite {
                format!("{} ", self.symbols.favorite).fg(self.theme.primary_color)
            } else {
                Span::default()
            },
            song.name.as_str().fg(self.theme.resolve(&self.theme.foreground)).bold(),
        ];
        let title_width: usize = title.iter().map(Span::width).sum();
        self.hit_span(title_row, 0, title_width, crate::mouse::Target::PlayerTitle);
        self.hit_span(
            title_row,
            title_width + 3,
            Span::raw(song.album.as_str()).width(),
            crate::mouse::Target::PlayerAlbum,
        );
        self.hit_artists(artists_row, &song.artists);
        title.extend([" — ".fg(dim), song.album.as_str().fg(dim)]);
        if song.production_year > 0 {
            title.push(format!(" {} {}", self.symbols.dot, song.production_year).fg(dim));
        }
        let artists = Line::from(vec![
            format!("{} ", self.symbols.separator).fg(dim),
            song.artists.join(", ").fg(self.theme.resolve(&self.theme.foreground)),
        ]);

        frame.render_widget(
            Paragraph::new(Self::ellipsize(Line::from(title).into(), width)),
            title_row,
        );
        frame.render_widget(Paragraph::new(Self::ellipsize(artists.into(), width)), artists_row);

        self.render_progress(frame, rail_row, Some(song));

        let metadata = self.player_metadata(width, self.theme.resolve(&self.theme.foreground));
        frame.render_widget(
            Paragraph::new(Self::ellipsize(metadata.into(), width)).centered(),
            metadata_row,
        );
    }

    /// Click target over `width` cells from `start` in a one-line `row`, clipped to it
    fn hit_span(&self, row: Rect, start: usize, width: usize, target: crate::mouse::Target) {
        let x = row.x as usize + start;
        let end = (x + width).min(row.right() as usize);
        if x < end {
            self.hit(Rect::new(x as u16, row.y, (end - x) as u16, 1), target);
        }
    }

    /// One target per name of a `{separator} a, b, c` artists line
    fn hit_artists(&self, row: Rect, artists: &[String]) {
        let mut x = Span::raw(format!("{} ", self.symbols.separator)).width();
        for (i, name) in artists.iter().enumerate().take(u8::MAX as usize) {
            let width = Span::raw(name.as_str()).width();
            self.hit_span(row, x, width, crate::mouse::Target::PlayerArtist(i as u8));
            x += width + 2;
        }
    }

    fn nothing_playing(&self) -> bool {
        self.state.queue.get(self.state.current_playback_state.current_index).is_none()
    }

    /// Borders included. Idle, every layout shrinks to a single line.
    pub(crate) fn player_height(&self, layout: PlayerLayout) -> u16 {
        if self.nothing_playing() {
            3
        } else {
            layout.height()
        }
    }

    fn render_player_idle(&self, frame: &mut Frame, inner: Rect) {
        let [row] =
            Layout::vertical([Constraint::Length(1)]).flex(layout::Flex::Center).areas(inner);
        frame.render_widget(
            Paragraph::new("Nothing playing".fg(self.theme.resolve(&self.theme.foreground_dim)))
                .centered(),
            row,
        );
    }

    /// `► 26% ─────────────────  1:03 / 4:05`.
    fn render_progress(&self, frame: &mut Frame, area: Rect, song: Option<&crate::tui::Song>) {
        let total_seconds = song
            .map(|s| s.run_time_ticks as f64 / 10_000_000.0)
            .unwrap_or(0.0)
            .max(self.state.current_playback_state.duration);

        let position = if self.state.current_playback_state.seek_active {
            self.hard_seek_target.unwrap_or(self.state.current_playback_state.position)
        } else {
            self.state.current_playback_state.position
        }
        .clamp(0.0, total_seconds);

        let elapsed = helpers::format_seconds(position as u64);
        let total = helpers::format_seconds(total_seconds as u64);
        // sized for `<total> / <total>`, so the bar keeps its length as the position grows a digit
        let clock_width = (elapsed.len() + total.len() + 3).max(total.len() * 2 + 3) as u16;

        // play and pause aren't the same width in every font
        let glyph_width = Span::raw(&self.symbols.play)
            .width()
            .max(Span::raw(&self.symbols.pause).width())
            .max(1) as u16;
        let glyph = if self.buffering {
            self.spinner_stages[self.spinner].as_str()
        } else if self.paused ^ self.swap_play_pause {
            &self.symbols.pause
        } else {
            &self.symbols.play
        };

        let ratio = if total_seconds > 0.0 { position / total_seconds } else { 0.0 };
        let ratio = ratio.clamp(0.0, 1.0);

        let fg = self.theme.resolve(&self.theme.foreground);
        let percent = format!("{:.0}%", ratio * 100.0);
        let clock = Line::from(vec![
            elapsed.fg(fg),
            " / ".fg(self.theme.resolve(&self.theme.foreground_dim)),
            total.fg(fg),
        ]);

        let columns = Layout::horizontal([
            Constraint::Length(glyph_width),
            Constraint::Length(1),
            Constraint::Length(4), // `100%` is the widest the figure gets
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(2),
            Constraint::Length(clock_width),
        ])
        .split(area);

        frame.render_widget(Paragraph::new(glyph.fg(fg)), columns[0]);
        self.hit(columns[0], crate::mouse::Target::PlayPause);
        self.hit(columns[4], crate::mouse::Target::Seek);
        frame.render_widget(Paragraph::new(percent.fg(fg)).right_aligned(), columns[2]);
        frame.render_widget(Paragraph::new(clock).right_aligned(), columns[6]);
        let bar_area = columns[4];

        let bar = bar_area.width as usize;
        if bar == 0 {
            return;
        }
        let played = ((ratio * bar as f64).round() as usize).min(bar);
        let filled = if self.buffering {
            self.theme.primary_color
        } else {
            self.theme.resolve(&self.theme.progress_fill)
        };

        // a downloaded track is read off disk, so there is no buffer to draw
        let streaming = song.is_some_and(|song| !song.url.contains("jellyfin-tui/downloads"));
        let buffered = if streaming && total_seconds > 0.0 {
            let cached =
                (self.state.current_playback_state.cached_to / total_seconds).clamp(0.0, 1.0);
            ((cached * bar as f64).round() as usize).clamp(played, bar)
        } else {
            played
        };

        frame.render_widget(
            Paragraph::new(Line::from(vec![
                self.symbols.progress_filled.repeat(played).fg(filled).bold(),
                match self.theme.resolve_opt(&self.theme.progress_buffered) {
                    Some(color) => {
                        self.symbols.progress_unfilled.repeat(buffered - played).fg(color).bold()
                    }
                    None => self
                        .symbols
                        .progress_unfilled
                        .repeat(buffered - played)
                        .fg(filled)
                        .add_modifier(Modifier::DIM),
                },
                self.symbols
                    .progress_unfilled
                    .repeat(bar - buffered)
                    .fg(self.theme.resolve(&self.theme.progress_track))
                    .bold(),
            ])),
            bar_area,
        );
    }

    pub fn render_zen(&mut self, frame: &mut Frame) {
        let area = frame.area();
        let has_cover = self.cover_art.is_some();

        let has_lyrics =
            self.lyrics.as_ref().is_some_and(|(_, l, synced)| *synced && !l.is_empty());

        let vertical = Layout::default()
            .direction(Direction::Vertical)
            .constraints(if has_lyrics {
                vec![
                    Constraint::Percentage(5),
                    Constraint::Percentage(55),
                    Constraint::Percentage(25),
                    Constraint::Percentage(10),
                    Constraint::Percentage(5),
                ]
            } else {
                vec![
                    Constraint::Percentage(5),
                    Constraint::Percentage(65),
                    Constraint::Percentage(15),
                    Constraint::Percentage(10),
                    Constraint::Percentage(5),
                ]
            })
            .split(area);

        let top_bar_area = Rect { height: vertical[0].height.min(1), ..vertical[0] };
        let top_bar_layout = Layout::default()
            .direction(Direction::Horizontal)
            .constraints(vec![
                Constraint::Percentage(70),
                Constraint::Percentage(30),
                Constraint::Min(15),
            ])
            .split(top_bar_area);
        self.render_status_bar(top_bar_layout[1], top_bar_layout[2], frame.buffer_mut(), true);

        let cover_area = vertical[1];

        if has_cover {
            let margin = 1;
            let inset = Rect {
                x: cover_area.x + margin,
                y: cover_area.y + margin,
                width: cover_area.width.saturating_sub(margin * 2),
                height: cover_area.height.saturating_sub(margin * 2),
            };

            if let Some((img_size, cover_art)) =
                self.fit_cover(Size::new(inset.width, inset.height), Resize::Scale(None))
            {
                let centered = Rect {
                    x: inset.x + (inset.width.saturating_sub(img_size.width)) / 2,
                    y: inset.y + (inset.height.saturating_sub(img_size.height)) / 2,
                    width: img_size.width,
                    height: img_size.height,
                };
                frame.render_stateful_widget(StatefulImage::default(), centered, cover_art);
            }
        }

        let current_song = self.state.queue.get(self.state.current_playback_state.current_index);
        let lines: Vec<Line> = match current_song {
            Some(song) => {
                let title = Line::from(vec![
                    if song.is_favorite {
                        Span::styled(
                            format!("{} ", self.symbols.favorite),
                            Style::default().fg(self.theme.primary_color),
                        )
                    } else {
                        Span::default()
                    },
                    Span::styled(
                        &song.name,
                        Style::default()
                            .fg(self.theme.resolve(&self.theme.foreground))
                            .add_modifier(Modifier::BOLD),
                    ),
                ])
                .centered();

                let artists = Line::from(vec![Span::styled(
                    song.artists.join(", "),
                    Style::default().fg(self.theme.resolve(&self.theme.foreground)),
                )])
                .centered();

                let dim = self.theme.resolve(&self.theme.foreground_dim);
                let album = Line::from(vec![
                    song.album.as_str().fg(dim),
                    if song.production_year > 0 {
                        format!(" {} {}", self.symbols.dot, song.production_year).fg(dim)
                    } else {
                        Span::default()
                    },
                ])
                .centered();

                let mut result = vec![title, artists, album];

                if let Some((_, lyrics, time_synced)) = &self.lyrics {
                    if *time_synced && !lyrics.is_empty() {
                        result.push(Line::from("").centered());

                        let current_idx = self.state.current_lyric;

                        let start_idx = if current_idx > 0 { current_idx - 1 } else { 0 };
                        let end_idx = std::cmp::min(start_idx + 3, lyrics.len());

                        for (i, lyric) in lyrics.iter().enumerate().take(end_idx).skip(start_idx) {
                            let style = if i == current_idx {
                                Style::default()
                                    .fg(self.theme.resolve(&self.theme.foreground))
                                    .add_modifier(Modifier::BOLD)
                            } else {
                                Style::default().fg(self.theme.resolve(&self.theme.foreground_dim))
                            };
                            result.push(
                                Line::from(vec![Span::styled(&lyric.text, style)]).centered(),
                            );
                        }
                    }
                }

                result
            }
            None => vec![Line::from("Nothing playing")
                .fg(self.theme.resolve(&self.theme.foreground_dim))
                .centered()],
        };

        let (centered_info, progress_row) = if has_cover {
            let song_info_area = vertical[2];
            // clamped, or a long block would run past its slot and over the rail below
            let content_height = (lines.len() as u16).min(song_info_area.height);
            let info = Rect {
                y: song_info_area.y + (song_info_area.height - content_height) / 2,
                height: content_height,
                ..song_info_area
            };
            (info, vertical[3])
        } else {
            let below_info = 4;
            let content_height =
                (lines.len() as u16).min(area.height.saturating_sub(below_info + 2));
            let top = area.y + area.height.saturating_sub(content_height + below_info) / 2;
            let info = Rect { y: top, height: content_height, ..area };
            (info, Rect { y: top + content_height + 1, height: 1, ..area })
        };
        frame.render_widget(
            Paragraph::new(lines)
                .style(Style::default().fg(self.theme.resolve(&self.theme.foreground))),
            centered_info,
        );

        let progress_area = Layout::horizontal([
            Constraint::Percentage(10),
            Constraint::Percentage(80),
            Constraint::Percentage(10),
        ])
        .split(progress_row)[1];
        let progress_area = Rect { height: 1, ..progress_area };

        self.render_progress(frame, progress_area, current_song);

        let hint = Line::from(vec![
            "Exit ".fg(self.theme.resolve(&self.theme.foreground)),
            self.key_hint(&Action::Cancel, "<Esc>").fg(self.theme.primary_color).bold(),
        ])
        .centered();

        let hint_area = Rect { y: progress_area.y + 2, height: 1, ..area };
        if hint_area.y < area.bottom() {
            frame.render_widget(Paragraph::new(hint), hint_area);
        }
    }
}
