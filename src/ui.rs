/* --------------------------
Shared chrome for the main panes: border, title, count and selection highlight.
    - Every list and table in the app is built from these, so they can't drift apart.
    - Anything changed here shows up in Library, Albums, Playlists and Search at once.
-------------------------- */
use crate::client::DiscographySong;
use crate::database::extension::DownloadStatus;
use crate::helpers;
use crate::themes::theme::Theme;
use crate::tui::App;
use ratatui::prelude::*;
use ratatui::widgets::{
    Block, Borders, Cell, ListState, Row, Scrollbar, ScrollbarOrientation, TableState,
};
use unicode_truncate::UnicodeTruncateStr;

/// What a row shows in the select-mode gutter.
pub(crate) enum Mark {
    /// Nothing marked on or under this row.
    None,
    /// The row itself is marked, or everything under it is.
    Selected,
    /// Some of what's under this row is marked, but not all of it.
    Partial,
}

/// `text` as spans, with the `matches` byte ranges (from `text::find_all_subsequences`)
/// underlined.
pub(crate) fn highlight_matches<'a>(
    text: &'a str,
    matches: &[(usize, usize)],
    style: Style,
) -> Vec<Span<'a>> {
    let mut spans = Vec::new();
    let mut last_end = 0;
    for &(start, end) in matches {
        if last_end < start {
            spans.push(Span::styled(&text[last_end..start], style));
        }
        spans.push(Span::styled(&text[start..end], style.underlined()));
        last_end = end;
    }
    if last_end < text.len() {
        spans.push(Span::styled(&text[last_end..], style));
    }
    spans
}

/// The select-mode mark. Its own cell, so track and album-header marks share a column.
pub(crate) fn mark_cell(mark: Mark) -> Cell<'static> {
    Cell::from(match mark {
        Mark::None => "",
        Mark::Selected => "✓",
        Mark::Partial => "•",
    })
}

impl App {
    /// The bordered block every pane sits in. `focused` lights the border.
    pub(crate) fn pane_block(&self, focused: bool) -> Block<'static> {
        Block::new().borders(Borders::ALL).border_type(self.border_type).border_style(if focused {
            self.theme.resolve(&self.theme.border_focused)
        } else {
            self.theme.resolve(&self.theme.border)
        })
    }

    /// Colour for a pane's title and count. Follows the border.
    pub(crate) fn pane_accent(&self, focused: bool) -> Color {
        if focused {
            self.theme.resolve(&self.theme.border_focused)
        } else {
            self.theme.resolve(&self.theme.section_title)
        }
    }

    /// A pane's title, for the top-left corner.
    pub(crate) fn pane_title(&self, text: impl Into<String>, focused: bool) -> Line<'static> {
        Line::from(text.into()).fg(self.pane_accent(focused))
    }

    /// `(1234 artists)` for the top-right corner.
    pub(crate) fn pane_count(
        &self,
        count: impl std::fmt::Display,
        unit: &str,
        focused: bool,
    ) -> Line<'static> {
        self.pane_meta(&[(count.to_string(), unit.to_string())], focused)
    }

    /// `(57 tracks - 1:02:11)`. An empty unit renders the figure alone.
    pub(crate) fn pane_meta(&self, parts: &[(String, String)], focused: bool) -> Line<'static> {
        let text = parts
            .iter()
            .map(
                |(figure, unit)| {
                    if unit.is_empty() {
                        figure.clone()
                    } else {
                        format!("{} {}", figure, unit)
                    }
                },
            )
            .collect::<Vec<String>>()
            .join(" - ");

        Line::from(format!("({})", text)).fg(self.pane_accent(focused))
    }

    /// Clip a row to `width` columns with an ellipsis; ratatui would cut it without a mark.
    pub(crate) fn ellipsize<'a>(text: Text<'a>, width: usize) -> Text<'a> {
        // display width never exceeds byte length in UTF-8, so this skips the width scan
        let bytes: usize = text.lines.iter().flat_map(|l| &l.spans).map(|s| s.content.len()).sum();
        if bytes <= width || text.width() <= width {
            return text;
        }
        if width == 0 {
            return Text::default();
        }
        Text::from(
            text.lines
                .into_iter()
                .map(|line| Self::ellipsize_line(line, width))
                .collect::<Vec<_>>(),
        )
    }

    /// `name` then `trail` in `width` columns
    pub(crate) fn ellipsize_with_trail<'a>(
        name: Line<'a>,
        trail: Line<'a>,
        width: usize,
    ) -> Line<'a> {
        let name = Self::ellipsize_line(name, width.saturating_sub(trail.width().min(width / 5)));
        let trail = Self::ellipsize_line(trail, width.saturating_sub(name.width()));
        Line::from([name.spans, trail.spans].concat())
    }

    pub(crate) fn ellipsize_line<'a>(line: Line<'a>, width: usize) -> Line<'a> {
        if line.width() <= width {
            return line;
        }
        if width == 0 {
            return Line::default();
        }
        let budget = width - 1; // the ellipsis takes one
        let mut spans: Vec<Span<'a>> = vec![];
        let mut used = 0;
        let mut last_style = Style::default();

        for span in line.spans {
            last_style = span.style;
            if used + span.width() <= budget {
                used += span.width();
                spans.push(span);
                continue;
            }
            let (kept, _) = span.content.unicode_truncate(budget - used);
            if !kept.is_empty() {
                let kept = kept.to_string();
                spans.push(Span::styled(kept, span.style));
            }
            break;
        }

        spans.push(Span::styled("…", last_style));
        Line::from(spans)
    }

    /// What's left for the name column once the cursor, figure, scrollbar and gaps take theirs.
    pub(crate) fn left_name_width(&self, inner: Rect, trailing_width: usize) -> usize {
        (inner.width as usize)
            .saturating_sub(Line::from(self.selector()).width() + trailing_width + 1 + 2)
    }

    /// Header row for the left-hand lists.
    pub(crate) fn left_header(&self, cells: Vec<Cell<'static>>) -> Row<'static> {
        Row::new(cells)
            .style(Style::new().bold().fg(self.theme.resolve(&self.theme.section_title)))
            .bottom_margin(0)
    }

    /// The rows to build, and the state to render them with. Building every row and letting
    /// ratatui skip the off-screen ones costs allocations apiece — 273us against 10us for the
    /// forty you can see. The returned state is renumbered into the slice; `state` keeps the
    /// real index. `height` excludes any header row.
    pub(crate) fn visible_window(
        state: &mut TableState,
        len: usize,
        height: usize,
        padding: usize,
    ) -> (std::ops::Range<usize>, TableState) {
        Self::apply_scroll_padding(state, len, height, padding);

        let start = state.offset().min(len);
        // one spare: ratatui draws a partial row when the body doesn't divide evenly
        let end = start.saturating_add(height).saturating_add(1).min(len);
        let local =
            TableState::default().with_selected(state.selected().map(|s| s.saturating_sub(start)));

        (start..end, local)
    }

    /// `visible_window` for rows `lines(row)` tall. No scroll padding.
    pub(crate) fn visible_window_by_lines(
        state: &mut TableState,
        len: usize,
        height: usize,
        lines: impl Fn(usize) -> usize,
    ) -> (std::ops::Range<usize>, TableState) {
        if len == 0 {
            *state.offset_mut() = 0;
            return (0..0, TableState::default());
        }
        let mut start = state.offset().min(len - 1);
        if let Some(selected) = state.selected() {
            let selected = selected.min(len - 1);
            start = start.min(selected);
            let mut used: usize = (start..=selected).map(&lines).sum();
            while used > height && start < selected {
                used -= lines(start);
                start += 1;
            }
        }

        let mut filled = 0;
        let mut end = start;
        while end < len && filled < height {
            filled += lines(end);
            end += 1;
        }
        // near the end, fill the pane from above
        while start > 0 && filled + lines(start - 1) <= height {
            start -= 1;
            filled += lines(start);
        }
        *state.offset_mut() = start;

        let local =
            TableState::default().with_selected(state.selected().map(|s| s.saturating_sub(start)));
        (start..end, local)
    }

    /// Where the window starts. Keeps the cursor on screen — ratatui can't, once it only sees
    /// a slice — and holds `padding` rows either side, which `Table` has no equivalent for.
    /// Plain function over the numbers: `ListState` and `TableState` share no trait.
    pub(crate) fn scroll_offset(
        selected: Option<usize>,
        offset: usize,
        len: usize,
        height: usize,
        padding: usize,
    ) -> usize {
        let Some(selected) = selected else {
            return offset;
        };
        if height == 0 || len == 0 {
            return offset;
        }
        // a short viewport can't hold padding on both sides
        let padding = padding.min(height.saturating_sub(1) / 2);

        let offset = offset
            .min(selected.saturating_sub(padding))
            .max((selected + padding + 1).saturating_sub(height));
        offset.min(len.saturating_sub(height))
    }

    /// `visible_window` for the panes still on `List`.
    pub(crate) fn visible_window_list(
        state: &mut ListState,
        len: usize,
        height: usize,
        padding: usize,
    ) -> (std::ops::Range<usize>, ListState) {
        *state.offset_mut() =
            Self::scroll_offset(state.selected(), state.offset(), len, height, padding);

        let start = state.offset().min(len);
        let end = start.saturating_add(height).saturating_add(1).min(len);
        let local =
            ListState::default().with_selected(state.selected().map(|s| s.saturating_sub(start)));

        (start..end, local)
    }

    pub(crate) fn apply_scroll_padding(
        state: &mut TableState,
        len: usize,
        height: usize,
        padding: usize,
    ) {
        *state.offset_mut() =
            Self::scroll_offset(state.selected(), state.offset(), len, height, padding);
    }

    /// The list cursor, used verbatim - width is whatever is configured.
    pub(crate) fn selector(&self) -> String {
        self.symbols.selector.clone()
    }

    /// (title, number) colours for a track row: the playing track is lit, and disliked tracks
    /// and, in select mode, unmarked ones are dimmed.
    pub(crate) fn track_colors(
        &self,
        track: &DiscographySong,
        dimmed: bool,
        is_selected: bool,
    ) -> (Color, Color) {
        let color = if dimmed {
            self.theme.resolve(&self.theme.foreground_dim)
        } else if track.id == self.active_song_id {
            self.theme.primary_color
        } else if track.disliked {
            self.theme.resolve(&self.theme.foreground_dim)
        } else {
            self.theme.resolve(&self.theme.foreground)
        };

        let number_color = if dimmed || track.disliked {
            self.theme.resolve(&self.theme.foreground_dim)
        } else if track.id == self.active_song_id {
            self.theme.primary_color
        } else if is_selected {
            self.theme.resolve(&self.theme.foreground)
        } else {
            self.theme.resolve(&self.theme.foreground_dim)
        };
        (color, number_color)
    }

    /// The status columns every track table ends with: ⇊ (online only), ♥, ♪ (unless lyrics
    /// are off), plays and duration. `push_track_status_header` and `push_track_status_widths`
    /// describe the same columns.
    pub(crate) fn push_track_status_cells<'a>(
        &'a self,
        cells: &mut Vec<Cell<'a>>,
        track: &DiscographySong,
        dimmed: bool,
        show_lyrics_column: bool,
    ) {
        // ⇊ (download)
        if self.client.is_some() {
            cells.push(Cell::from(match track.download_status {
                DownloadStatus::Downloaded => Line::from(self.symbols.downloaded.as_str()),
                DownloadStatus::Queued => Line::from(self.symbols.queued.as_str()),
                DownloadStatus::Downloading => {
                    Line::from(self.spinner_stages[self.spinner].as_str())
                }
                DownloadStatus::NotDownloaded => Line::from(""),
            }));
        }

        // ♥ (favorite) - dims along with the rest of the row it sits on
        cells.push(
            Cell::from(if track.user_data.is_favorite { &self.symbols.favorite } else { "" })
                .style(Style::default().fg(if dimmed {
                    self.theme.resolve(&self.theme.foreground_dim)
                } else {
                    self.theme.primary_color
                })),
        );

        // ♪
        if show_lyrics_column {
            cells.push(Cell::from(if track.has_lyrics {
                self.symbols.lyrics.as_str()
            } else {
                ""
            }));
        }

        // plays
        cells.push(Cell::from(format!("{}", track.user_data.play_count)));

        // duration
        cells.push(Cell::from(
            Text::from(helpers::format_ticks(track.run_time_ticks)).alignment(Alignment::Right),
        ));
    }

    pub(crate) fn push_track_status_header<'a>(
        &'a self,
        header_cells: &mut Vec<&'a str>,
        show_lyrics_column: bool,
    ) {
        if self.client.is_some() {
            header_cells.push(&self.symbols.downloaded);
        }
        header_cells.push(&self.symbols.favorite);
        if show_lyrics_column {
            header_cells.push(self.symbols.lyrics.as_str());
        }
        header_cells.push("Plays");
        header_cells.push("Duration");
    }

    /// Ends with the scrollbar's compensation column, which the header and cells don't fill.
    pub(crate) fn push_track_status_widths(
        &self,
        widths: &mut Vec<Constraint>,
        show_lyrics_column: bool,
        duration_width: u16,
    ) {
        if self.client.is_some() {
            widths.push(Constraint::Length(1)); // ⇊
        }
        widths.push(Constraint::Length(1)); // ♥
        if show_lyrics_column {
            widths.push(Constraint::Length(1)); // ♪
        }
        widths.push(Constraint::Length(5)); // Plays
        widths.push(Constraint::Length(duration_width)); // Duration
        widths.push(Constraint::Length(2)); // scrollbar compensation
    }

    /// Lit while the pane has focus, muted otherwise.
    pub(crate) fn selection_style(&self, focused: bool) -> Style {
        let (bg, fg) = if focused {
            (&self.theme.selected_active_background, &self.theme.selected_active_foreground)
        } else {
            (&self.theme.selected_inactive_background, &self.theme.selected_inactive_foreground)
        };
        Style::default()
            .add_modifier(Modifier::BOLD)
            .bg(self.theme.resolve(bg))
            .fg(self.theme.resolve(fg))
    }
}

pub fn centered_rect_percent(width_percent: u16, height_percent: u16, area: Rect) -> Rect {
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - height_percent) / 2),
            Constraint::Percentage(height_percent),
            Constraint::Percentage((100 - height_percent) / 2),
        ])
        .split(area);

    let horizontal = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - width_percent) / 2),
            Constraint::Percentage(width_percent),
            Constraint::Percentage((100 - width_percent) / 2),
        ])
        .split(vertical[1]);

    horizontal[1]
}

pub fn render_scrollbar(
    frame: &mut Frame,
    area: Rect,
    state: &mut ratatui::widgets::ScrollbarState,
    theme: &Theme, // pass only what you need
) {
    let scrollbar = Scrollbar::default()
        .orientation(ScrollbarOrientation::VerticalRight)
        .symbols(ratatui::symbols::scrollbar::VERTICAL)
        .begin_style(Style::default().fg(theme.resolve(&theme.foreground)))
        .end_style(Style::default().fg(theme.resolve(&theme.foreground)))
        .track_style(Style::default().fg(theme.resolve(&theme.scrollbar_track)))
        .thumb_style(Style::default().fg(theme.resolve(&theme.scrollbar_thumb)));

    frame.render_stateful_widget(
        scrollbar,
        area.inner(Margin { vertical: 1, horizontal: 1 }),
        state,
    );
}
