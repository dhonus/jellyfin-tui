/* --------------------------
Cover art for the current song
    - Picks the terminal graphics protocol (`picker`) and follows font size changes
    - Finds the cached image, or asks the database worker to download it
    - Fits the decoded image to the box it is drawn in
    - Takes the accent colour from the cover when `auto_color` is on
    - Keeps the small covers the discography draws beside each album (`AlbumCovers`)
-------------------------- */
use crate::database::database::{Command, DownloadCommand};
use crate::helpers::LogErr;
use crate::tui::{App, Song};
use dirs::data_dir;
use image::imageops::FilterType;
use ratatui::layout::Size;
use ratatui::style::Color;
use ratatui_image::picker::{Picker, ProtocolType};
use ratatui_image::protocol::StatefulProtocol;
use ratatui_image::{FontSize, Resize};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};

/// Whole cover size in pixels, and the rows of it shown.
type Fit = ((u32, u32), Range<u16>);

struct Cover {
    /// Square, at full cover size.
    source: image::DynamicImage,
    fitted: Option<(Fit, Box<StatefulProtocol>)>,
}

/// Discography album covers by album id, loaded off the render path.
pub(crate) struct AlbumCovers {
    dir: PathBuf,
    /// `None` while loading or not on disk.
    covers: HashMap<String, Option<Cover>>,
    tx: Sender<(String, Option<image::DynamicImage>)>,
    rx: Receiver<(String, Option<image::DynamicImage>)>,
    pub(crate) fetch: crate::database::database::CoverFetch,
}

impl AlbumCovers {
    pub(crate) fn new(dir: &str) -> Self {
        let (tx, rx) = channel();
        Self { dir: PathBuf::from(dir), covers: HashMap::new(), tx, rx, fetch: Default::default() }
    }

    pub(crate) fn clear(&mut self) {
        self.covers.clear();
    }

    /// Fit every cover again, which uploads it again, keeping the decoded sources.
    pub(crate) fn refit(&mut self) {
        for cover in self.covers.values_mut().flatten() {
            cover.fitted = None;
        }
    }

    /// The cover fitted exactly to `cells` and cut to its `shown` rows, once loaded. The first
    /// ask starts the load, at `edge` pixels.
    pub(crate) fn get(
        &mut self,
        album_id: &str,
        edge: u32,
        cells: Size,
        shown: Range<u16>,
        picker: &Picker,
        rounded: bool,
    ) -> Option<&mut StatefulProtocol> {
        if !self.covers.contains_key(album_id) {
            self.covers.insert(album_id.to_string(), None);
            let (dir, id, tx) = (self.dir.clone(), album_id.to_string(), self.tx.clone());
            tokio::task::spawn_blocking(move || {
                let image = Self::load(&dir, &id, edge);
                let _ = tx.send((id, image));
            });
        }
        let Cover { source, fitted } = self.covers.get_mut(album_id)?.as_mut()?;

        let font = picker.font_size();
        let pixels =
            (cells.width as u32 * font.width as u32, cells.height as u32 * font.height as u32);
        // refit only when the box or the cut changes
        let key = (pixels, shown.clone());
        if fitted.as_ref().is_none_or(|(fitted_to, _)| *fitted_to != key) {
            // half blocks are two pixels a cell, too coarse to shape
            let mut image = if picker.protocol_type() == ProtocolType::Halfblocks {
                source.resize_to_fill(pixels.0, pixels.1, FilterType::Triangle)
            } else {
                shelved(source, pixels, font.height as u32, corner_radius(picker, rounded))
            };
            if shown != (0..cells.height) {
                let row = font.height as u32;
                image =
                    image.crop_imm(0, shown.start as u32 * row, pixels.0, shown.len() as u32 * row);
            }
            *fitted = Some((key, Box::new(picker.new_resize_protocol(image))));
        }
        fitted.as_mut().map(|(_, protocol)| protocol.as_mut())
    }

    /// Square-cropped to `edge` pixels. A file that won't decode is deleted so it's fetched again.
    fn load(dir: &std::path::Path, album_id: &str, edge: u32) -> Option<image::DynamicImage> {
        let path = std::fs::read_dir(dir).ok()?.flatten().map(|file| file.path()).find(|path| {
            let name = path.file_name().map_or_else(Default::default, |n| n.to_string_lossy());
            // a download still being written
            name.contains(album_id) && !name.ends_with(".part")
        })?;
        let Some(image) = image::ImageReader::open(&path).ok().and_then(|r| r.decode().ok()) else {
            log::warn!("Cached cover art for {} was invalid, removing…", album_id);
            let _ = std::fs::remove_file(&path).log_warn("remove invalid cover art");
            return None;
        };
        if image.width() == 0 || image.height() == 0 {
            return None;
        }
        Some(image.resize_to_fill(edge, edge, FilterType::Lanczos3))
    }

    /// Takes in finished loads; true if any became drawable.
    pub(crate) fn poll(&mut self) -> bool {
        let mut ready = false;
        while let Ok((id, image)) = self.rx.try_recv() {
            // dropped meanwhile if not in the map
            if let (Some(slot @ None), Some(source)) = (self.covers.get_mut(&id), image) {
                *slot = Some(Cover { source, fitted: None });
                ready = true;
            }
        }
        ready
    }

    /// Forgets a cover that wasn't on disk, so the next frame loads the download.
    pub(crate) fn downloaded(&mut self, album_id: &str) {
        if matches!(self.covers.get(album_id), Some(None)) {
            self.covers.remove(album_id);
        }
    }
}

/// `source` filled into `pixels` with a sliver cut off the top and bottom, scaled to the `cell`
/// height, so stacked covers stand apart. Corners rounded to `radius`.
pub(crate) fn shelved(
    source: &image::DynamicImage,
    (width, height): (u32, u32),
    cell: u32,
    radius: u32,
) -> image::DynamicImage {
    let gap = (cell / 16).max(1);
    let mut inner = source
        .resize_to_fill(width, height.saturating_sub(2 * gap).max(1), FilterType::Triangle)
        .to_rgba8();
    round_corners(&mut inner, radius);
    let mut image = image::RgbaImage::new(width, height);
    image::imageops::replace(&mut image, &inner, 0, gap as i64);
    image.into()
}

/// `source` in `pixels`: filling them if `fill`, else fitted inside and centred. Corners rounded
/// to `radius`.
pub(crate) fn framed(
    source: &image::DynamicImage,
    (width, height): (u32, u32),
    fill: bool,
    radius: u32,
) -> image::DynamicImage {
    let mut inner = if fill {
        source.resize_to_fill(width, height, FilterType::Triangle)
    } else {
        source.resize(width, height, FilterType::Triangle)
    }
    .to_rgba8();
    round_corners(&mut inner, radius);
    let mut image = image::RgbaImage::new(width, height);
    let x = width.saturating_sub(inner.width()) / 2;
    let y = height.saturating_sub(inner.height()) / 2;
    image::imageops::replace(&mut image, &inner, x as i64, y as i64);
    image.into()
}

/// Every cover's corner radius in pixels: none unless `rounded`, or where half blocks are too
/// coarse to round.
fn corner_radius(picker: &Picker, rounded: bool) -> u32 {
    if !rounded || picker.protocol_type() == ProtocolType::Halfblocks {
        return 0;
    }
    (picker.font_size().height as u32 / 6).max(1)
}

/// Whole cells nearest `source`'s aspect within `available`, so a crop to them loses under
/// half a row or column.
fn crop_cells(source: &image::DynamicImage, font: FontSize, available: Size) -> Option<Size> {
    let (source_width, source_height) = (source.width(), source.height());
    let width = available.width.min(
        ((source_width * font.height as u32) as f32 / (source_height * font.width as u32) as f32
            * available.height as f32)
            .round() as u16,
    );
    let pixel_width = width as u32 * font.width as u32;
    let height = ((pixel_width * source_height) as f32 / (source_width * font.height as u32) as f32)
        .round()
        .max(1.0) as u16;
    (width > 0).then_some(Size::new(width, height))
}

/// Fades the corners out along a quarter circle, antialiased.
fn round_corners(image: &mut image::RgbaImage, radius: u32) {
    let (width, height) = image.dimensions();
    let radius = radius.min(width / 2).min(height / 2);
    let r = radius as f32;
    for y in 0..radius {
        for x in 0..radius {
            let distance = (r - x as f32 - 0.5).hypot(r - y as f32 - 0.5);
            let coverage = (r - distance + 0.5).clamp(0.0, 1.0);
            if coverage == 1.0 {
                continue;
            }
            for (x, y) in
                [(x, y), (width - 1 - x, y), (x, height - 1 - y), (width - 1 - x, height - 1 - y)]
            {
                let alpha = &mut image.get_pixel_mut(x, y).0[3];
                *alpha = (*alpha as f32 * coverage) as u8;
            }
        }
    }
}

/// Album ids with a cover file in `dir`.
pub(crate) fn covers_on_disk(dir: &std::path::Path) -> HashSet<String> {
    let Ok(files) = std::fs::read_dir(dir) else {
        return HashSet::new();
    };
    files
        .flatten()
        .filter_map(|file| {
            let name = file.file_name().to_string_lossy().into_owned();
            if name.ends_with(".part") {
                return None;
            }
            name.split('.').next().map(str::to_string)
        })
        .collect()
}

impl App {
    /// Set `picker` from the config and theme. Auto-detection runs once at startup, art on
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
        // fitted for the old picker
        self.album_covers.clear();
        self.cover_art_fitted = None;
    }

    pub(crate) fn poll_album_covers(&mut self) {
        if self.album_covers.poll() {
            self.dirty = true;
        }
    }

    pub(crate) fn prefetch_album_covers(&mut self) {
        if !self.preferences.album_covers || self.picker.is_none() {
            return;
        }
        let ids = self
            .tracks
            .iter()
            .filter_map(|track| track.header_album_id())
            .map(str::to_string)
            .collect::<Vec<_>>();
        self.album_covers.covers.retain(|id, _| ids.contains(id));
        // stops the last artist's download now, not once this one is sent
        self.album_covers.fetch.next();
        if self.client.is_some() {
            self.pending_album_covers = Some((ids, tokio::time::Instant::now()));
        }
    }

    pub(crate) fn is_iterm2() -> bool {
        let has = |var: &str| std::env::var(var).is_ok_and(|v| v.contains("iTerm"));
        has("TERM_PROGRAM") || has("LC_TERMINAL")
    }

    pub(crate) fn window_cell_size() -> Option<(u16, u16)> {
        let size = crossterm::terminal::window_size().ok()?;
        if size.width == 0 || size.height == 0 || size.columns == 0 || size.rows == 0 {
            return None;
        }
        Some((size.width / size.columns, size.height / size.rows))
    }

    /// Use the kernel's cell size without querying the terminal on stdin.
    #[allow(deprecated)]
    pub(crate) fn window_picker() -> Option<Picker> {
        Self::window_cell_size().map(|cell| Picker::from_fontsize(cell.into()))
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

                    let Some(img) = image::ImageReader::open(&p).ok().and_then(|r| r.decode().ok())
                    else {
                        self.use_accent_fallback();
                        return;
                    };
                    if let Some(picker) = &mut self.picker {
                        let image_fit_state = picker.new_resize_protocol(img.clone());
                        self.cover_art = Some(image_fit_state);
                        self.cover_art_path = p.clone();
                        self.cover_art_source = Some(img);
                        self.cover_art_fitted = None;
                    }
                    self.grab_primary_color(&p);
                }
                Err(_) => {
                    if second_attempt {
                        self.clear_cover_art();
                        self.use_accent_fallback();
                    }
                }
            }
        }
    }

    // called on terminal size change to fit the cover art again
    pub async fn refresh_cover_art(&mut self) {
        // A new client needs Kitty images retransmitted even if the size hasn't changed.
        if self.picker.as_ref().is_some_and(|p| p.protocol_type() == ProtocolType::Kitty) {
            self.album_covers.refit();
        }
        if self.cover_art_source.is_none() {
            if let Ok(reader) = image::ImageReader::open(&self.cover_art_path) {
                if let Ok(img) = reader.decode() {
                    self.cover_art_source = Some(img);
                }
            }
        }
        self.cover_art_fitted = None;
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

    /// No colour to take from a cover: go back to the theme's accent.
    fn use_accent_fallback(&mut self) {
        let fallback = self.theme.resolve(&self.theme.accent);
        self.theme.set_primary_color(fallback);
        Self::write_accent_color_file(fallback);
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
        let buffer = img.to_rgba8();
        if let Ok(colors) = color_thief::get_palette(&buffer, color_thief::ColorFormat::Rgba, 10, 8)
        {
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
            self.use_accent_fallback();
        }
    }

    /// The cover shaped for `available` cells, and the cells it takes; rebuilt only when they
    /// change. `Resize::Crop` fills whole cells and cuts the overflow, `Fit` and `Scale` fit
    /// inside as they do.
    pub(crate) fn fit_cover(
        &mut self,
        available: Size,
        resize: Resize,
    ) -> Option<(Size, &mut StatefulProtocol)> {
        let (picker, source) = (self.picker.as_ref()?, self.cover_art_source.as_ref()?);
        let font = picker.font_size();
        if source.width() == 0 || source.height() == 0 || font.width == 0 || font.height == 0 {
            return None;
        }
        let fill = matches!(resize, Resize::Crop(_));
        let cells = if fill {
            crop_cells(source, font, available)?
        } else {
            resize.size_for(source, font, available)
        };
        if self.cover_art_fitted != Some((cells, fill)) {
            let pixels =
                (cells.width as u32 * font.width as u32, cells.height as u32 * font.height as u32);
            let radius = corner_radius(picker, self.rounded_art);
            self.cover_art = Some(picker.new_resize_protocol(framed(source, pixels, fill, radius)));
            self.cover_art_fitted = Some((cells, fill));
        }
        Some((cells, self.cover_art.as_mut()?))
    }

    pub(crate) fn clear_cover_art(&mut self) {
        self.cover_art = None;
        self.cover_art_source = None;
        self.cover_art_fitted = None;
        self.cover_art_path.clear();
    }
}
