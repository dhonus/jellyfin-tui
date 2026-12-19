use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use std::io::stdout;

use crossterm::event::{
    DisableMouseCapture, EnableMouseCapture, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use crossterm::execute;
use ratatui::layout::{Margin, Position, Rect};

use crate::keyboard::{Action, ActiveSection, ActiveTab, SearchSection, Selectable};
use crate::tui::App;

const DOUBLE_CLICK: Duration = Duration::from_millis(400);
const WHEEL_BURST: Duration = Duration::from_millis(60);
const WHEEL_LATCH: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Target {
    Tab(u8), // 0 artists, 1 albums, 2 tracks
    Pane(ActiveSection),
    Search(u8),
    SearchBar,
    Popup,
    Seek,
    PlayPause,
    Volume,
    PlayerTitle,
    PlayerArtist(u8),
    PlayerAlbum,
    FacetBack, // "Back to years" etc
    Border(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Pointer {
    #[default]
    Default,
    Hand,
    ResizeColumns,
    ResizeRows,
}

#[derive(Debug, Clone, Copy)]
pub struct Hit {
    area: Rect,
    target: Target,
    body: Rect,
    offset: usize,
    len: usize,
}

#[derive(Default)]
pub struct MouseState {
    pub enabled: bool,
    hits: RefCell<Vec<Hit>>,
    last_click: Option<(Instant, Target, usize)>,
    wheel: Option<(Instant, bool, usize, Target)>, // last event, direction, streak, target
    pointer: Pointer,
    container: Cell<Rect>,
    dragging: Option<u8>,
}

/// Sets the mouse cursor shape (OSC 22). Terminals without support ignore it.
///
pub fn set_pointer(pointer: Pointer) {
    use std::io::Write;
    // iTerm2 only knows X11 names; any it doesn't know restores its default
    let iterm2 = App::is_iterm2();
    let shape = match pointer {
        Pointer::Default => "default",
        Pointer::Hand if iterm2 => "hand2",
        Pointer::Hand => "pointer",
        Pointer::ResizeColumns if iterm2 => "sb_h_double_arrow",
        Pointer::ResizeColumns => "ew-resize",
        Pointer::ResizeRows if iterm2 => "sb_v_double_arrow",
        Pointer::ResizeRows => "ns-resize",
    };
    let mut out = stdout();
    let _ = write!(out, "\x1b]22;{}\x1b\\", shape);
    let _ = out.flush();
}

impl MouseState {
    fn push(&self, hit: Hit) {
        if self.enabled {
            self.hits.borrow_mut().push(hit);
        }
    }

    /// The pane area of the last drawn Library/Albums/Playlists tab.
    pub fn container(&self) -> Rect {
        self.container.get()
    }

    pub fn clear(&self) {
        self.hits.borrow_mut().clear();
    }
}

impl App {
    pub(crate) fn set_mouse(&mut self, enabled: bool) {
        if enabled == self.mouse.enabled {
            return;
        }
        self.mouse.enabled = enabled;
        self.mouse.clear();
        // at startup main() turns capture on (once the screen is set up)
        if self.terminal.is_some() {
            let _ = if enabled {
                execute!(stdout(), EnableMouseCapture)
            } else {
                execute!(stdout(), DisableMouseCapture)
            };
        }
        if !enabled && self.mouse.pointer != Pointer::Default {
            self.mouse.pointer = Pointer::Default;
            set_pointer(Pointer::Default);
        }
    }

    /// Bordered list, starts inside borders and title
    pub(crate) fn hit_list(
        &self,
        area: Rect,
        target: Target,
        header: u16,
        offset: usize,
        len: usize,
    ) {
        let mut body = area.inner(Margin::new(1, 1));
        body.y += header.min(body.height);
        body.height = body.height.saturating_sub(header);
        self.mouse.push(Hit { area, target, body, offset, len });
    }

    pub(crate) fn hit(&self, area: Rect, target: Target) {
        self.mouse.push(Hit { area, target, body: area, offset: 0, len: 0 });
    }

    pub(crate) fn hit_borders(&self, container: Rect, vertical: bool) {
        self.mouse.container.set(container);
        for index in 0..2 {
            let edge = self.border_edge(container, vertical, index);
            let area = if vertical {
                Rect { y: edge.saturating_sub(1), height: 2, ..container }
            } else {
                Rect { x: edge.saturating_sub(1), width: 2, ..container }
            };
            self.hit(area.intersection(container), Target::Border(index));
        }
    }

    fn border_edge(&self, container: Rect, vertical: bool, index: u8) -> u16 {
        if vertical {
            let (_, center, _) = self.build_vertical_chunks(container);
            if index == 0 {
                center[0].y
            } else {
                center[0].bottom()
            }
        } else {
            let widths = self.preferences.horizontal_pane_widths(container.width);
            container.x + widths[0] + if index == 0 { 0 } else { widths[1] }
        }
    }

    fn drag_border(&mut self, index: u8, pos: Position) {
        let container = self.mouse.container.get();
        let vertical = self.layout_mode.is_vertical(container.width, self.vertical_threshold);
        let target = if vertical { pos.y } else { pos.x };
        // the pane before the boundary: growing it moves the boundary right or down
        let section = if index == 0 { ActiveSection::List } else { ActiveSection::Tracks };
        for _ in 0..200 {
            let edge = self.border_edge(container, vertical, index);
            // the mouse may sit on either border line
            let grow = match target {
                t if t > edge => true,
                t if t + 1 < edge => false,
                _ => break,
            };
            if !self.resize_pane(section, grow, vertical) {
                break;
            }
            let moved = self.border_edge(container, vertical, index);
            // stuck at a minimum, or stepped past the mouse
            if moved == edge || (grow && moved >= target) || (!grow && moved <= target + 1) {
                break;
            }
        }
        self.dirty = true;
    }

    pub async fn process_mouse_event(&mut self, ev: MouseEvent) {
        let pos = Position::new(ev.column, ev.row);
        if self.playlist_editing {
            return;
        }
        // last drawn is on top
        let hit = self.mouse.hits.borrow().iter().rev().find(|h| h.area.contains(pos)).copied();
        let row = hit.filter(|h| h.body.contains(pos)).and_then(|h| {
            let row = h.offset + (pos.y - h.body.y) as usize;
            (row < h.len).then_some(row)
        });

        match (ev.kind, self.mouse.dragging) {
            (MouseEventKind::Drag(MouseButton::Left), Some(index)) => {
                return self.drag_border(index, pos);
            }
            (MouseEventKind::Up(_), Some(_)) => {
                self.mouse.dragging = None;
                return;
            }
            (MouseEventKind::Down(MouseButton::Left), _) => {
                if let Some(Hit { target: Target::Border(index), .. }) = hit {
                    if self.state.active_section != ActiveSection::Popup && !self.show_help {
                        self.mouse.dragging = Some(index);
                        return;
                    }
                }
            }
            _ => {}
        }

        if ev.kind == MouseEventKind::Moved {
            let container = self.mouse.container.get();
            let vertical = self.layout_mode.is_vertical(container.width, self.vertical_threshold);
            // the hand over anything a click acts on, arrows over the pane borders
            let actionable = |h: &Hit| match h.target {
                Target::Pane(_) | Target::Search(_) | Target::Popup => row.is_some(),
                Target::Volume => false,
                _ => true,
            };
            let pointer = match hit {
                Some(Hit { target: Target::Border(_), .. }) if vertical => Pointer::ResizeRows,
                Some(Hit { target: Target::Border(_), .. }) => Pointer::ResizeColumns,
                Some(h) if actionable(&h) => Pointer::Hand,
                _ => Pointer::Default,
            };
            if pointer != self.mouse.pointer {
                self.mouse.pointer = pointer;
                set_pointer(pointer);
            }
            return;
        }

        let up = match ev.kind {
            MouseEventKind::ScrollUp => true,
            MouseEventKind::ScrollDown => false,
            MouseEventKind::Down(button) => {
                self.dirty = true;
                self.mouse.wheel = None;
                let button = match button {
                    MouseButton::Left if ev.modifiers.contains(KeyModifiers::CONTROL) => {
                        MouseButton::Right
                    }
                    button => button,
                };
                if let Some(hit) = hit {
                    self.click(hit, row, button, pos.x).await;
                }
                if self.state.active_tab != ActiveTab::Search {
                    self.searching = false;
                }
                return;
            }
            _ => return,
        };

        self.dirty = true;
        let action = if up { Action::Up } else { Action::Down };
        if self.show_help {
            return self.route_action(&action).await;
        }
        let Some((target, steps)) = self.wheel_step(up, hit.map(|h| h.target)) else { return };
        match target {
            Target::Volume => self.volume_delta(if up { 5 } else { -5 }).await,
            Target::Tab(_)
            | Target::SearchBar
            | Target::Seek
            | Target::PlayPause
            | Target::PlayerTitle
            | Target::PlayerArtist(_)
            | Target::PlayerAlbum
            | Target::FacetBack
            | Target::Border(_) => {}
            target => {
                if self.state.active_section != ActiveSection::Popup {
                    self.focus(target);
                } else if target != Target::Popup {
                    return;
                }
                for _ in 0..steps {
                    self.route_action(&action).await;
                }
            }
        }
    }

    async fn click(&mut self, hit: Hit, row: Option<usize>, button: MouseButton, column: u16) {
        if self.show_help {
            self.show_help = false;
            return;
        }
        let popup_open = self.state.active_section == ActiveSection::Popup;
        if popup_open && hit.target != Target::Popup {
            return self.route_action(&Action::Cancel).await;
        }
        if self.locally_searching {
            self.route_action(&Action::Enter).await;
        }

        match hit.target {
            Target::Tab(index) => return self.route_action(&Action::Tab(index)).await,
            Target::SearchBar => {
                self.searching = true;
                return;
            }
            Target::PlayPause => return self.play_pause().await,
            Target::Volume | Target::Border(_) => return,
            Target::Seek => return self.click_to_seek(hit.area, column).await,
            Target::PlayerTitle => {
                self.locate_now_playing().await;
                return;
            }
            Target::PlayerArtist(i) => return self.open_playing_artist(i as usize).await,
            Target::PlayerAlbum => return self.open_playing_album().await,
            Target::FacetBack => {
                self.focus(Target::Pane(ActiveSection::List));
                self.close_album_group();
                return;
            }
            target => {
                if matches!(target, Target::Search(_)) {
                    self.searching = false;
                }
                self.focus(target)
            }
        }

        let Some(row) = row else {
            if button == MouseButton::Right && matches!(hit.target, Target::Pane(_)) {
                self.route_action(&Action::Popup).await;
            }
            return;
        };
        self.select_row(hit.target, row);

        // album row collapsing
        if button == MouseButton::Left && self.is_album_header_row(hit, row) {
            self.mouse.last_click = None;
            return self.toggle_collapse_album();
        }

        let now = Instant::now();
        let double = self.mouse.last_click.is_some_and(|(at, target, last)| {
            target == hit.target && last == row && now.duration_since(at) < DOUBLE_CLICK
        });
        self.mouse.last_click = if double { None } else { Some((now, hit.target, row)) };

        match button {
            MouseButton::Left if double => self.route_action(&Action::Enter).await,
            MouseButton::Right if hit.target != Target::Popup => {
                self.route_action(&Action::Popup).await
            }
            _ => {}
        }
    }

    fn wheel_step(&mut self, up: bool, hovered: Option<Target>) -> Option<(Target, usize)> {
        let now = Instant::now();
        let gesture = self
            .mouse
            .wheel
            .filter(|&(at, dir, ..)| dir == up && now.duration_since(at) < WHEEL_LATCH);
        let target = gesture.map_or(hovered, |(.., target)| Some(target))?;
        let streak = match gesture {
            Some((at, _, n, _)) if now.duration_since(at) < WHEEL_BURST => n + 1,
            _ => 0,
        };
        self.mouse.wheel = Some((now, up, streak, target));
        let steps = match streak {
            0..=4 => 1,
            5..=11 => 2,
            _ => 3,
        };
        Some((target, steps))
    }

    fn is_album_header_row(&self, hit: Hit, row: usize) -> bool {
        if hit.target != Target::Pane(ActiveSection::Tracks)
            || self.state.active_tab != crate::keyboard::ActiveTab::Library
        {
            return false;
        }
        let view = self.track_view();
        let sticky = row == hit.offset
            && self.state.tracks_search_term.is_empty()
            && view.header_at_or_above(&self.tracks, row).is_some_and(|(header, _)| header < row);
        sticky || view.track(&self.tracks, row).is_some_and(|t| t.is_album_header())
    }

    /// Seeks to position in track on click
    ///
    async fn click_to_seek(&mut self, bar: Rect, column: u16) {
        let duration = self.state.current_playback_state.duration;
        if bar.width == 0 || duration <= 0.0 {
            return;
        }
        let ratio = (column.saturating_sub(bar.x) as f64 + 0.5) / bar.width as f64;
        let target = (ratio.clamp(0.0, 1.0) * duration) as i64;
        let position = self.state.current_playback_state.position as i64;
        self.execute_seek(target - position).await;
    }

    fn focus(&mut self, target: Target) {
        match target {
            Target::Pane(next) => {
                let current = self.state.active_section;
                if current == next {
                    return;
                }
                match current {
                    ActiveSection::Queue => self.state.selected_queue_item_manual_override = false,
                    ActiveSection::Lyrics => self.state.selected_lyric_manual_override = false,
                    _ => {}
                }
                if matches!(current, ActiveSection::List | ActiveSection::Tracks) {
                    self.state.last_section = current;
                }
                self.state.active_section = next;
            }
            Target::Search(section) => {
                self.state.search_section = match section {
                    0 => SearchSection::Artists,
                    1 => SearchSection::Albums,
                    _ => SearchSection::Tracks,
                };
            }
            _ => {}
        }
    }

    fn select_row(&mut self, target: Target, row: usize) {
        let state = &mut self.state;
        match target {
            Target::Pane(ActiveSection::Queue) => {
                state.selected_queue_item_manual_override = true;
                state.selected_queue_item.select(Some(row));
            }
            Target::Pane(ActiveSection::List | ActiveSection::Tracks) => {
                if let Some(which) = self.focused() {
                    self.select_by_index(which, row);
                }
            }
            Target::Popup => self.select_by_index(Selectable::Popup, row),
            Target::Search(section) => {
                let (list, scroll) = match section {
                    0 => (&mut state.selected_search_artist, &mut state.search_artist_scroll_state),
                    1 => (&mut state.selected_search_album, &mut state.search_album_scroll_state),
                    _ => (&mut state.selected_search_track, &mut state.search_track_scroll_state),
                };
                list.select(Some(row));
                *scroll = scroll.position(row);
            }
            _ => {}
        }
    }
}
