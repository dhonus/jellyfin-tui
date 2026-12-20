use ratatui::prelude::Color;
use serde::{Deserialize, Serialize};
use std::str::FromStr;

// A color that can either be a fixed color, "auto" (use primary color), or "tinted" (base color
// blended slightly towards primary_color by the theme's tint_strength)
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(untagged)]
pub enum AutoColor {
    Fixed(Color),
    Auto,
    Tinted(Color),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Theme {
    pub name: String,
    pub dark: bool,

    // internal color value, not set by user. Overridden by set_primary_color() to `accent` or cover art color
    pub(crate) primary_color: Color,

    // !! when adding new colors, also update apply_overrides() !!
    pub(crate) background: Option<AutoColor>,
    // pub(crate) background_active: Option<AutoColor>, // TODO
    pub(crate) foreground: AutoColor,
    pub(crate) foreground_secondary: AutoColor,
    pub(crate) foreground_dim: AutoColor,
    pub(crate) foreground_disabled: AutoColor,
    pub(crate) section_title: AutoColor,
    pub(crate) accent: AutoColor,
    pub(crate) border: AutoColor,
    pub(crate) border_focused: AutoColor,
    pub(crate) selected_active_background: AutoColor,
    pub(crate) selected_active_foreground: AutoColor,
    pub(crate) selected_inactive_background: AutoColor,
    pub(crate) selected_inactive_foreground: AutoColor,
    pub(crate) scrollbar_thumb: AutoColor,
    pub(crate) scrollbar_track: AutoColor,
    pub(crate) progress_fill: AutoColor,
    /// Buffered-ahead stretch of the progress bar. Unset derives it from `progress_fill`.
    pub(crate) progress_buffered: Option<AutoColor>,
    pub(crate) progress_track: AutoColor,
    pub(crate) tab_active_foreground: AutoColor,
    pub(crate) tab_inactive_foreground: AutoColor,
    pub(crate) album_header_background: Option<AutoColor>,
    pub(crate) album_header_foreground: AutoColor,

    // auto-color interpolation
    #[serde(skip)]
    #[serde(default)]
    pub(crate) last_primary: Color,
    #[serde(skip)]
    #[serde(default)]
    pub(crate) target_primary: Color,
    #[serde(skip)]
    #[serde(default)]
    pub(crate) lerp_elapsed_ms: u64,

    // blend fixed colors slightly towards primary_color (0.0 = off, 0.07 = subtle tint)
    #[serde(default)]
    pub(crate) tint_strength: f32,
}

impl Default for Theme {
    fn default() -> Self {
        Theme {
            name: "Default".into(),
            dark: true,
            primary_color: Color::White,

            background: None,
            foreground: AutoColor::Fixed(Color::White),
            foreground_secondary: AutoColor::Fixed(Color::Gray),
            foreground_dim: AutoColor::Fixed(Color::Gray),
            foreground_disabled: AutoColor::Fixed(Color::Gray),
            section_title: AutoColor::Fixed(Color::White),
            accent: AutoColor::Fixed(Color::White),
            border: AutoColor::Fixed(Color::White),
            border_focused: AutoColor::Fixed(Color::White),
            selected_active_background: AutoColor::Fixed(Color::White),
            selected_active_foreground: AutoColor::Fixed(Color::Black),
            selected_inactive_background: AutoColor::Fixed(Color::White),
            selected_inactive_foreground: AutoColor::Fixed(Color::Black),
            scrollbar_thumb: AutoColor::Fixed(Color::White),
            scrollbar_track: AutoColor::Fixed(Color::Black),
            progress_fill: AutoColor::Fixed(Color::White),
            progress_buffered: None,
            progress_track: AutoColor::Fixed(Color::Black),
            tab_active_foreground: AutoColor::Fixed(Color::White),
            tab_inactive_foreground: AutoColor::Fixed(Color::Black),
            album_header_background: None,
            album_header_foreground: AutoColor::Fixed(Color::White),

            last_primary: Color::White,
            target_primary: Color::White,
            lerp_elapsed_ms: 0,
            tint_strength: 0.0,
        }
    }
}

impl Theme {
    pub fn builtin_themes() -> Vec<Self> {
        vec![
            Self::dark(),
            Self::light(),
            Self::tinted_dark(),
            Self::tinted_light(),
            Self::gruvbox_dark(),
            Self::gruvbox_light(),
            Self::nord_dark(),
            Self::nord_light(),
            Self::catppuccin_mocha(),
            Self::catppuccin_latte(),
            Self::catppuccin_frappe(),
            Self::tokyonight(),
            Self::tokyonight_light(),
            Self::kanagawa_wave(),
            Self::kanagawa_lotus(),
            Self::github_dark(),
            Self::github_light(),
            Self::monochrome_dark(),
            Self::monochrome_light(),
            Self::dracula_dark(),
        ]
    }

    // Load user-defined themes from the config. Array of themes, name is required.
    pub fn from_config(config: &serde_yaml::Value) -> Vec<Self> {
        let mut themes_vec = Vec::new();

        if let Some(themes) = config.get("themes").and_then(|v| v.as_sequence()) {
            for theme_cfg in themes {
                let name = theme_cfg
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Unnamed Theme")
                    .to_string();

                // you can either specify a base theme to override
                if let Some(base_name) = theme_cfg.get("base").and_then(|v| v.as_str()) {
                    if let Some(mut theme) = Theme::builtin_themes()
                        .into_iter()
                        .find(|t| t.name.eq_ignore_ascii_case(base_name))
                    {
                        theme.name = name;
                        Theme::apply_overrides(&mut theme, theme_cfg);
                        themes_vec.push(theme);
                        continue;
                    } else {
                        log::warn!(
                            "Theme '{}' specified unknown base '{}', skipping.",
                            name,
                            base_name
                        );
                        continue;
                    }
                }

                // or you can specify dark: true/false to start from a default theme
                if let Some(dark) = theme_cfg.get("dark").and_then(|v| v.as_bool()) {
                    let mut theme = if dark { Theme::dark() } else { Theme::light() };
                    theme.name = name;
                    Theme::apply_overrides(&mut theme, theme_cfg);
                    themes_vec.push(theme);
                } else {
                    log::warn!(
                        "Theme '{}' does not specify 'base' or 'dark' property, skipping.",
                        name
                    );
                }
            }
        }

        themes_vec
    }

    fn apply_overrides(theme: &mut Self, overrides: &serde_yaml::Value) {
        // Parse "tinted [color]" / "tinted:[color]" -> Tinted(color), falling back to base color
        let parse_tinted = |s: &str, fallback: Color| -> AutoColor {
            let rest = s["tinted".len()..].trim_start_matches([' ', ':', '\t']);
            if rest.is_empty() {
                AutoColor::Tinted(fallback)
            } else {
                match Color::from_str(rest) {
                    Ok(c) => AutoColor::Tinted(c),
                    Err(_) => {
                        log::warn!("Invalid tinted color '{}', using base color", rest);
                        AutoColor::Tinted(fallback)
                    }
                }
            }
        };

        let set_color = |key: &str, out: &mut AutoColor| {
            if let Some(s) = overrides.get(key).and_then(|v| v.as_str()) {
                if s.eq_ignore_ascii_case("auto") {
                    *out = AutoColor::Auto;
                } else if s.to_lowercase().starts_with("tinted") {
                    let fallback = match *out {
                        AutoColor::Fixed(c) | AutoColor::Tinted(c) => c,
                        AutoColor::Auto => Color::White,
                    };
                    *out = parse_tinted(s, fallback);
                } else {
                    match Color::from_str(s) {
                        Ok(c) => *out = AutoColor::Fixed(c),
                        Err(_) => log::warn!("Invalid color for '{}': {}", key, s),
                    }
                }
            }
        };

        let set_opt_color = |key: &str, out: &mut Option<AutoColor>| {
            if let Some(s) = overrides.get(key).and_then(|v| v.as_str()) {
                if s.eq_ignore_ascii_case("none") {
                    *out = None;
                } else if s.eq_ignore_ascii_case("auto") {
                    *out = Some(AutoColor::Auto);
                } else if s.to_lowercase().starts_with("tinted") {
                    let fallback = match out.as_ref() {
                        Some(AutoColor::Fixed(c) | AutoColor::Tinted(c)) => *c,
                        _ => Color::White,
                    };
                    *out = Some(parse_tinted(s, fallback));
                } else {
                    match Color::from_str(s) {
                        Ok(c) => *out = Some(AutoColor::Fixed(c)),
                        Err(_) => log::warn!("Invalid color for '{}': {}", key, s),
                    }
                }
            }
        };

        set_opt_color("background", &mut theme.background);
        set_opt_color("album_header_background", &mut theme.album_header_background);
        set_opt_color("progress_buffered", &mut theme.progress_buffered);

        set_color("foreground", &mut theme.foreground);
        set_color("foreground_dim", &mut theme.foreground_dim);
        set_color("foreground_secondary", &mut theme.foreground_secondary);
        set_color("foreground_disabled", &mut theme.foreground_disabled);
        set_color("section_title", &mut theme.section_title);
        set_color("accent", &mut theme.accent);
        set_color("border", &mut theme.border);
        set_color("border_focused", &mut theme.border_focused);
        set_color("selected_active_background", &mut theme.selected_active_background);
        set_color("selected_active_foreground", &mut theme.selected_active_foreground);
        set_color("selected_inactive_background", &mut theme.selected_inactive_background);
        set_color("selected_inactive_foreground", &mut theme.selected_inactive_foreground);
        set_color("scrollbar_thumb", &mut theme.scrollbar_thumb);
        set_color("scrollbar_track", &mut theme.scrollbar_track);
        set_color("progress_fill", &mut theme.progress_fill);
        set_color("progress_track", &mut theme.progress_track);
        set_color("tab_active_foreground", &mut theme.tab_active_foreground);
        set_color("tab_inactive_foreground", &mut theme.tab_inactive_foreground);
        set_color("album_header_foreground", &mut theme.album_header_foreground);

        if let Some(v) = overrides.get("tint_strength").and_then(|v| v.as_f64()) {
            theme.tint_strength = v as f32;
        }
    }

    pub fn set_primary_color(&mut self, color: Color) {
        if self.target_primary == color {
            return;
        }
        self.last_primary = self.primary_color;
        self.target_primary = color;
        self.lerp_elapsed_ms = 0;
    }

    /// Whether the primary colour is still fading.
    pub fn is_lerping(&self, lerp_duration_ms: u64) -> bool {
        self.lerp_elapsed_ms < lerp_duration_ms
    }

    pub fn tick_lerp(&mut self, dt_ms: u64, lerp_duration_ms: u64) -> bool {
        if !self.is_lerping(lerp_duration_ms) {
            self.primary_color = self.target_primary;
            return false;
        }
        self.lerp_elapsed_ms += dt_ms;
        // clamp to duration
        let elapsed = if self.lerp_elapsed_ms > lerp_duration_ms {
            lerp_duration_ms
        } else {
            self.lerp_elapsed_ms
        };

        let raw_t = elapsed as f32 / lerp_duration_ms as f32;

        // smoothstep
        let t = raw_t * raw_t * (3.0 - 2.0 * raw_t);
        let old = self.primary_color;
        self.primary_color = Self::lerp_color(self.last_primary, self.target_primary, t);

        old != self.target_primary
    }

    fn lerp_color(a: Color, b: Color, t: f32) -> Color {
        match (a, b) {
            (Color::Rgb(r1, g1, b1), Color::Rgb(r2, g2, b2)) => {
                let r = r1 as f32 + (r2 as f32 - r1 as f32) * t;
                let g = g1 as f32 + (g2 as f32 - g1 as f32) * t;
                let b = b1 as f32 + (b2 as f32 - b1 as f32) * t;
                Color::Rgb(r as u8, g as u8, b as u8)
            }
            (_, new) => new,
        }
    }

    pub fn resolve(&self, c: &AutoColor) -> Color {
        match c {
            AutoColor::Auto => self.primary_color,
            AutoColor::Tinted(Color::Rgb(r, g, b)) => {
                // only lerp rgb values
                if matches!(self.primary_color, Color::Rgb(_, _, _)) {
                    Self::lerp_color(Color::Rgb(*r, *g, *b), self.primary_color, self.tint_strength)
                } else {
                    Color::Rgb(*r, *g, *b)
                }
            }
            AutoColor::Tinted(base) | AutoColor::Fixed(base) => *base,
        }
    }

    pub fn resolve_opt(&self, c: &Option<AutoColor>) -> Option<Color> {
        c.as_ref().map(|a| self.resolve(a))
    }

    // Default, opinionated dark theme
    pub fn dark() -> Self {
        Self {
            name: "Dark".to_string(),
            dark: true,
            primary_color: Color::Blue,

            background: None,
            foreground: AutoColor::Fixed(Color::White),
            foreground_secondary: AutoColor::Fixed(Color::Rgb(160, 160, 160)),
            foreground_dim: AutoColor::Fixed(Color::Rgb(142, 142, 142)),
            foreground_disabled: AutoColor::Fixed(Color::Rgb(110, 110, 110)),
            section_title: AutoColor::Fixed(Color::White),
            accent: AutoColor::Fixed(Color::Blue),
            border: AutoColor::Fixed(Color::Rgb(55, 55, 55)),
            border_focused: AutoColor::Auto,

            selected_active_background: AutoColor::Fixed(Color::White),
            selected_active_foreground: AutoColor::Fixed(Color::Indexed(232)),
            selected_inactive_background: AutoColor::Fixed(Color::Indexed(235)),
            selected_inactive_foreground: AutoColor::Fixed(Color::White),

            scrollbar_thumb: AutoColor::Fixed(Color::Gray),
            scrollbar_track: AutoColor::Fixed(Color::DarkGray),

            progress_fill: AutoColor::Fixed(Color::White),
            progress_buffered: Some(AutoColor::Fixed(Color::Rgb(144, 144, 144))),
            progress_track: AutoColor::Fixed(Color::DarkGray),

            tab_active_foreground: AutoColor::Fixed(Color::White),
            tab_inactive_foreground: AutoColor::Fixed(Color::Rgb(100, 100, 100)),

            album_header_background: Some(AutoColor::Fixed(Color::Indexed(234))),
            album_header_foreground: AutoColor::Fixed(Color::White),

            ..Default::default()
        }
    }

    pub fn light() -> Self {
        Self {
            name: "Light".to_string(),
            dark: false,
            primary_color: Color::Blue,

            background: Some(AutoColor::Fixed(Color::Rgb(246, 246, 244))),

            foreground: AutoColor::Fixed(Color::Rgb(30, 30, 30)),
            foreground_secondary: AutoColor::Fixed(Color::Rgb(80, 80, 80)),
            foreground_dim: AutoColor::Fixed(Color::Rgb(0x70, 0x70, 0x70)), // #707070
            foreground_disabled: AutoColor::Fixed(Color::Rgb(0xa8, 0xa8, 0xa8)), // #a8a8a8

            section_title: AutoColor::Fixed(Color::Rgb(20, 20, 20)),

            accent: AutoColor::Fixed(Color::Rgb(100, 100, 100)), // mid-gray

            border: AutoColor::Fixed(Color::Rgb(0xd0, 0xd0, 0xd0)), // #d0d0d0
            border_focused: AutoColor::Auto,

            selected_active_background: AutoColor::Fixed(Color::Rgb(220, 220, 220)), // bg-18
            selected_active_foreground: AutoColor::Fixed(Color::Rgb(20, 20, 20)),    // dark text
            selected_inactive_background: AutoColor::Fixed(Color::Rgb(236, 236, 236)), // bg-10
            selected_inactive_foreground: AutoColor::Fixed(Color::Rgb(80, 80, 80)), // mid-dark gray

            scrollbar_thumb: AutoColor::Fixed(Color::Rgb(120, 120, 120)),
            scrollbar_track: AutoColor::Fixed(Color::Rgb(220, 220, 220)),

            progress_fill: AutoColor::Fixed(Color::Rgb(60, 60, 60)), // strong dark gray
            progress_buffered: Some(AutoColor::Fixed(Color::Rgb(158, 158, 158))),
            progress_track: AutoColor::Fixed(Color::Rgb(210, 210, 210)),

            tab_active_foreground: AutoColor::Fixed(Color::Rgb(25, 25, 25)), // near black
            tab_inactive_foreground: AutoColor::Fixed(Color::Rgb(120, 120, 120)), // mid gray

            album_header_background: Some(AutoColor::Fixed(Color::Rgb(241, 241, 239))),
            album_header_foreground: AutoColor::Fixed(Color::Rgb(80, 80, 80)), // secondary

            ..Default::default()
        }
    }

    pub fn tinted_dark() -> Self {
        let mut t = Self::dark();
        t.name = "Tinted Dark".to_string();
        t.tint_strength = 0.06;
        t.background = Some(AutoColor::Tinted(Color::Rgb(18, 18, 18)));
        t.border = AutoColor::Tinted(Color::Rgb(55, 55, 55));
        t.selected_active_background = AutoColor::Tinted(Color::White);
        t.selected_active_foreground = AutoColor::Fixed(Color::Rgb(12, 12, 12));
        t.selected_inactive_background = AutoColor::Tinted(Color::Rgb(50, 50, 50));
        t.album_header_background = Some(AutoColor::Tinted(Color::Rgb(28, 28, 28)));
        t.scrollbar_thumb = AutoColor::Tinted(Color::Rgb(128, 128, 128));
        t.scrollbar_track = AutoColor::Tinted(Color::Rgb(48, 48, 48));
        t.progress_fill = AutoColor::Tinted(Color::White);
        t.progress_track = AutoColor::Tinted(Color::Rgb(48, 48, 48));
        t.progress_buffered = Some(AutoColor::Tinted(Color::Rgb(120, 120, 120)));
        t.tab_inactive_foreground = AutoColor::Tinted(Color::Rgb(100, 100, 100));
        t
    }

    pub fn tinted_light() -> Self {
        let mut t = Self::light();
        t.name = "Tinted Light".to_string();
        t.tint_strength = 0.06;
        t.background = Some(AutoColor::Tinted(Color::Rgb(246, 246, 244)));
        t.border = AutoColor::Tinted(Color::Rgb(208, 208, 208));
        t.selected_active_background = AutoColor::Tinted(Color::Rgb(220, 220, 220));
        t.selected_inactive_background = AutoColor::Tinted(Color::Rgb(236, 236, 236));
        t.album_header_background = Some(AutoColor::Tinted(Color::Rgb(241, 241, 239)));
        t.scrollbar_thumb = AutoColor::Tinted(Color::Rgb(120, 120, 120));
        t.scrollbar_track = AutoColor::Tinted(Color::Rgb(220, 220, 220));
        t.progress_track = AutoColor::Tinted(Color::Rgb(210, 210, 210));
        t.progress_buffered = Some(AutoColor::Tinted(Color::Rgb(158, 158, 158)));
        t.tab_inactive_foreground = AutoColor::Tinted(Color::Rgb(120, 120, 120));
        t
    }

    pub fn gruvbox_dark() -> Self {
        let bg = AutoColor::Fixed(Color::Rgb(0x28, 0x28, 0x28)); // #282828
        let bg_soft = AutoColor::Fixed(Color::Rgb(0x32, 0x30, 0x2f)); // #32302f
        let fg = AutoColor::Fixed(Color::Rgb(0xeb, 0xdb, 0xb2)); // #ebdbb2
        let fg_dim = AutoColor::Fixed(Color::Rgb(0x7c, 0x6f, 0x64));

        let blue = AutoColor::Fixed(Color::Rgb(0x83, 0xa5, 0x98)); // #83a598
        let green = AutoColor::Fixed(Color::Rgb(0xb8, 0xbb, 0x26));

        Self {
            name: "Gruvbox Dark".to_string(),
            dark: true,
            primary_color: Color::Rgb(0x83, 0xa5, 0x98),
            background: Some(bg),
            foreground: AutoColor::Fixed(Color::Rgb(235, 219, 178)),
            foreground_secondary: AutoColor::Fixed(Color::Rgb(0xd5, 0xc4, 0xa1)), // #d5c4a1
            foreground_dim: AutoColor::Fixed(Color::Rgb(0x92, 0x83, 0x74)),       // #928374
            foreground_disabled: AutoColor::Fixed(Color::Rgb(0x7c, 0x6f, 0x64)),  // #7c6f64
            section_title: fg,
            accent: blue,
            border: AutoColor::Fixed(Color::Rgb(0x3c, 0x38, 0x36)), // #3c3836
            border_focused: AutoColor::Auto,

            selected_active_background: AutoColor::Fixed(Color::Rgb(0xeb, 0xdb, 0xb2)), // #ebdbb2
            selected_active_foreground: AutoColor::Fixed(Color::Rgb(0x28, 0x28, 0x28)), // #282828
            selected_inactive_background: AutoColor::Fixed(Color::Rgb(0x3c, 0x38, 0x36)), // #3c3836
            selected_inactive_foreground: AutoColor::Fixed(Color::Rgb(0xeb, 0xdb, 0xb2)),

            scrollbar_thumb: fg_dim,
            scrollbar_track: bg_soft,
            progress_fill: green,
            progress_buffered: Some(AutoColor::Fixed(Color::Rgb(0x66, 0x5c, 0x54))), // #665c54
            progress_track: AutoColor::Fixed(Color::Rgb(0x3c, 0x38, 0x36)),          // #3c3836
            tab_active_foreground: fg,
            tab_inactive_foreground: fg_dim,
            album_header_background: Some(AutoColor::Fixed(Color::Rgb(0x32, 0x30, 0x2f))), // #32302f
            album_header_foreground: fg,

            ..Default::default()
        }
    }

    pub fn gruvbox_light() -> Self {
        let bg = AutoColor::Fixed(Color::Rgb(0xfb, 0xf1, 0xc7)); // #fbf1c7
        let bg_soft = AutoColor::Fixed(Color::Rgb(0xf2, 0xe5, 0xbc)); // #f2e5bc
        let bg_hl = AutoColor::Fixed(Color::Rgb(0xeb, 0xdb, 0xb2)); // #ebdbb2
        let fg = AutoColor::Fixed(Color::Rgb(0x3c, 0x38, 0x36)); // #3c3836
        let fg_dim = AutoColor::Fixed(Color::Rgb(0x7c, 0x6f, 0x64)); // #7c6f64
        let fg_light = AutoColor::Fixed(Color::Rgb(0xeb, 0xdb, 0xb2)); // for tracks on light bg

        let blue = AutoColor::Fixed(Color::Rgb(0x45, 0x85, 0x88)); // #458588
        let green = AutoColor::Fixed(Color::Rgb(0xb8, 0xbb, 0x26)); // #b8bb26

        Self {
            name: "Gruvbox Light".to_string(),
            dark: false,
            primary_color: Color::Rgb(0x45, 0x85, 0x88),
            background: Some(bg),
            foreground: fg,
            foreground_secondary: AutoColor::Fixed(Color::Rgb(0x66, 0x5c, 0x54)), // #665c54 fg3
            foreground_disabled: AutoColor::Fixed(Color::Rgb(0xa8, 0x99, 0x84)),  // #a89984 bg4
            foreground_dim: fg_dim,
            section_title: fg,
            accent: blue,
            border: AutoColor::Fixed(Color::Rgb(0xd5, 0xc4, 0xa1)), // #d5c4a1 bg2
            border_focused: AutoColor::Auto,
            selected_active_background: bg_hl,
            selected_active_foreground: fg,
            selected_inactive_background: bg_soft,
            selected_inactive_foreground: fg_dim,
            scrollbar_thumb: fg_dim,
            scrollbar_track: bg_soft,
            progress_fill: green,
            progress_buffered: Some(AutoColor::Fixed(Color::Rgb(217, 208, 129))),
            progress_track: fg_light,
            tab_active_foreground: fg,
            tab_inactive_foreground: fg_dim,
            album_header_background: Some(bg_soft),
            album_header_foreground: fg,

            ..Default::default()
        }
    }
    pub fn nord_dark() -> Self {
        let bg = AutoColor::Fixed(Color::Rgb(46, 52, 64)); // #2E3440
        let bg_soft = AutoColor::Fixed(Color::Rgb(59, 66, 82)); // #3B4252
        let fg = AutoColor::Fixed(Color::Rgb(216, 222, 233)); // #D8DEE9

        let accent = AutoColor::Fixed(Color::Rgb(136, 192, 208)); // #88C0D0

        let scrollbar_track = bg_soft;

        Self {
            name: "Nord Dark".to_string(),
            dark: true,
            primary_color: Color::Rgb(136, 192, 208),

            background: Some(bg),
            foreground: fg,
            foreground_secondary: AutoColor::Fixed(Color::Rgb(0xd8, 0xde, 0xe9)), // #d8dee9
            foreground_dim: AutoColor::Fixed(Color::Rgb(0x61, 0x6e, 0x88)),       // #616e88
            foreground_disabled: AutoColor::Fixed(Color::Rgb(0x4c, 0x56, 0x6a)),  // #4c566a

            section_title: fg,
            accent,
            border: AutoColor::Fixed(Color::Rgb(0x3b, 0x42, 0x52)), // #3b4252
            border_focused: AutoColor::Auto,

            selected_active_background: AutoColor::Fixed(Color::Rgb(0xd8, 0xde, 0xe9)), // #d8dee9
            selected_active_foreground: AutoColor::Fixed(Color::Rgb(0x2e, 0x34, 0x40)), // #2e3440
            selected_inactive_background: AutoColor::Fixed(Color::Rgb(0x43, 0x4c, 0x5e)), // #434c5e
            selected_inactive_foreground: AutoColor::Fixed(Color::Rgb(0xd8, 0xde, 0xe9)), // #d8dee9

            scrollbar_thumb: AutoColor::Fixed(Color::Rgb(0x61, 0x6e, 0x88)), // #616e88
            scrollbar_track,

            progress_fill: fg,
            progress_buffered: Some(AutoColor::Fixed(Color::Rgb(0x4c, 0x56, 0x6a))), // #4c566a
            progress_track: AutoColor::Fixed(Color::Rgb(0x3b, 0x42, 0x52)),          // #3b4252

            tab_active_foreground: fg,
            tab_inactive_foreground: AutoColor::Fixed(Color::Rgb(0x61, 0x6e, 0x88)), // #616e88

            album_header_background: Some(AutoColor::Fixed(Color::Rgb(0x3b, 0x42, 0x52))), // #3b4252
            album_header_foreground: fg,

            ..Default::default()
        }
    }

    pub fn nord_light() -> Self {
        let bg = AutoColor::Fixed(Color::Rgb(236, 239, 244)); // #ECEFF4
        let bg_soft = AutoColor::Fixed(Color::Rgb(229, 233, 240)); // #E5E9F0
        let bg_hl = AutoColor::Fixed(Color::Rgb(216, 222, 233)); // #D8DEE9
        let fg = AutoColor::Fixed(Color::Rgb(46, 52, 64)); // #2E3440

        let fg_dim = AutoColor::Fixed(Color::Rgb(82, 95, 116)); // #525F74
        let fg_secondary = AutoColor::Fixed(Color::Rgb(72, 83, 102)); // #485366

        let accent = AutoColor::Fixed(Color::Rgb(94, 129, 172)); // #5E81AC

        let selected_bg = AutoColor::Fixed(Color::Rgb(215, 220, 230)); // #D7DCE6
        let selected_fg = fg;
        let inactive_sel_bg = bg_soft;
        let inactive_sel_fg = fg_dim;

        let scrollbar_thumb = fg_dim;
        let scrollbar_track = bg_soft;

        Self {
            name: "Nord Light".to_string(),
            dark: false,
            primary_color: Color::Rgb(94, 129, 172),

            background: Some(bg),
            foreground: fg,
            foreground_secondary: fg_secondary,
            foreground_dim: fg_dim,
            foreground_disabled: AutoColor::Fixed(Color::Rgb(0x92, 0x9a, 0xaa)), // #929aaa between nord4 and nord3

            section_title: fg,
            accent,
            border: AutoColor::Fixed(Color::Rgb(0xc3, 0xca, 0xd6)), // #c3cad6 nord4 toward nord3
            border_focused: AutoColor::Auto,

            selected_active_background: selected_bg,
            selected_active_foreground: selected_fg,
            selected_inactive_background: inactive_sel_bg,
            selected_inactive_foreground: inactive_sel_fg,

            scrollbar_thumb,
            scrollbar_track,

            progress_fill: fg,
            progress_buffered: Some(AutoColor::Fixed(Color::Rgb(156, 162, 174))),
            progress_track: bg_hl,

            tab_active_foreground: fg,
            tab_inactive_foreground: AutoColor::Fixed(Color::Rgb(82, 95, 116)), // fg_dim

            album_header_background: Some(bg_soft),
            album_header_foreground: fg,

            ..Default::default()
        }
    }
    // ----------------- CATPPUCCIN --------------------

    pub fn catppuccin_mocha() -> Self {
        let bg = AutoColor::Fixed(Color::Rgb(30, 30, 46)); // #1e1e2e
        let bg_soft = AutoColor::Fixed(Color::Rgb(49, 50, 68)); // #313244
        let fg = AutoColor::Fixed(Color::Rgb(205, 214, 244)); // #cdd6f4
        let accent = AutoColor::Fixed(Color::Rgb(137, 180, 250)); // #89b4fa

        Self {
            name: "Catppuccin Mocha".to_string(),
            dark: true,
            primary_color: Color::Rgb(137, 180, 250),

            background: Some(bg),

            foreground: AutoColor::Fixed(Color::Rgb(205, 214, 244)),
            foreground_secondary: AutoColor::Fixed(Color::Rgb(0xba, 0xc2, 0xde)), // #bac2de
            foreground_dim: AutoColor::Fixed(Color::Rgb(0x93, 0x99, 0xb2)),       // #9399b2
            foreground_disabled: AutoColor::Fixed(Color::Rgb(0x6c, 0x70, 0x86)),  // #6c7086
            section_title: fg,
            accent,
            border: AutoColor::Fixed(Color::Rgb(0x31, 0x32, 0x44)), // #313244
            border_focused: AutoColor::Auto,

            selected_active_background: AutoColor::Fixed(Color::Rgb(0xcd, 0xd6, 0xf4)), // #cdd6f4
            selected_active_foreground: AutoColor::Fixed(Color::Rgb(0x1e, 0x1e, 0x2e)), // #1e1e2e
            selected_inactive_background: AutoColor::Fixed(Color::Rgb(0x31, 0x32, 0x44)), // #313244
            selected_inactive_foreground: AutoColor::Fixed(Color::Rgb(0xcd, 0xd6, 0xf4)), // #cdd6f4

            scrollbar_thumb: AutoColor::Fixed(Color::Rgb(0x93, 0x99, 0xb2)), // #9399b2
            scrollbar_track: bg_soft,

            progress_fill: fg,
            progress_buffered: Some(AutoColor::Fixed(Color::Rgb(0x58, 0x5b, 0x70))), // #585b70
            progress_track: AutoColor::Fixed(Color::Rgb(0x31, 0x32, 0x44)),          // #313244

            tab_active_foreground: fg,
            tab_inactive_foreground: AutoColor::Fixed(Color::Rgb(0x93, 0x99, 0xb2)), // #9399b2

            album_header_background: Some(AutoColor::Fixed(Color::Rgb(0x18, 0x18, 0x25))), // #181825
            album_header_foreground: fg,

            ..Default::default()
        }
    }

    pub fn catppuccin_latte() -> Self {
        let bg = AutoColor::Fixed(Color::Rgb(239, 241, 245)); // #eff1f5
        let bg_soft = AutoColor::Fixed(Color::Rgb(230, 233, 239)); // #e6e9ef
        let bg_hl = AutoColor::Fixed(Color::Rgb(204, 208, 218)); // #ccd0da
        let fg = AutoColor::Fixed(Color::Rgb(76, 79, 105)); // #4c4f69
        let fg_sec = AutoColor::Fixed(Color::Rgb(92, 95, 118));
        let fg_dim = AutoColor::Fixed(Color::Rgb(108, 111, 133)); // #6c6f85
        let accent = AutoColor::Fixed(Color::Rgb(30, 102, 245)); // #1e66f5

        Self {
            name: "Catppuccin Latte".to_string(),
            dark: false,
            primary_color: Color::Rgb(30, 102, 245),

            background: Some(bg),

            foreground: AutoColor::Fixed(Color::Rgb(76, 79, 105)),
            foreground_secondary: AutoColor::Fixed(Color::Rgb(92, 95, 118)),
            foreground_dim: AutoColor::Fixed(Color::Rgb(0x6c, 0x6f, 0x85)), // #6c6f85 subtext0
            foreground_disabled: AutoColor::Fixed(Color::Rgb(0x9c, 0xa0, 0xb0)), // #9ca0b0 overlay0
            section_title: fg,
            accent,
            border: AutoColor::Fixed(Color::Rgb(0xcc, 0xd0, 0xda)), // #ccd0da surface0
            border_focused: AutoColor::Auto,

            selected_active_background: AutoColor::Fixed(Color::Rgb(221, 225, 235)), // bg-18
            selected_active_foreground: fg,
            selected_inactive_background: AutoColor::Fixed(Color::Rgb(227, 230, 238)), // bg-10
            selected_inactive_foreground: fg_dim,

            scrollbar_thumb: fg_dim,
            scrollbar_track: bg_soft,

            progress_fill: fg,
            progress_buffered: Some(AutoColor::Fixed(Color::Rgb(159, 163, 178))),
            progress_track: bg_hl,

            tab_active_foreground: fg,
            tab_inactive_foreground: fg_dim,

            album_header_background: Some(bg_soft), // lighter than selection
            album_header_foreground: fg_sec,

            ..Default::default()
        }
    }

    pub fn catppuccin_frappe() -> Self {
        let bg = AutoColor::Fixed(Color::Rgb(48, 52, 70)); // #303446
        let bg_soft = AutoColor::Fixed(Color::Rgb(65, 69, 89)); // #414559
        let bg_hl = AutoColor::Fixed(Color::Rgb(81, 87, 109)); // #51576d

        let fg = AutoColor::Fixed(Color::Rgb(198, 208, 245)); // #c6d0f5
        let fg_sec = AutoColor::Fixed(Color::Rgb(181, 191, 226)); // #b5bfe2
        let fg_dim = AutoColor::Fixed(Color::Rgb(148, 156, 187)); // #949cbb

        let accent = AutoColor::Fixed(Color::Rgb(140, 170, 238)); // #8caaee (Blue)

        Self {
            name: "Catppuccin Frappe".to_string(),
            dark: true,
            primary_color: Color::Rgb(140, 170, 238),

            background: Some(bg),

            foreground: fg,
            foreground_secondary: fg_sec,
            foreground_dim: fg_dim,
            foreground_disabled: AutoColor::Fixed(Color::Rgb(0x73, 0x79, 0x94)), // #737994

            section_title: fg,
            accent,

            border: AutoColor::Fixed(Color::Rgb(0x41, 0x45, 0x59)), // #414559
            border_focused: AutoColor::Auto,

            selected_active_background: AutoColor::Fixed(Color::Rgb(0xc6, 0xd0, 0xf5)), // #c6d0f5
            selected_active_foreground: AutoColor::Fixed(Color::Rgb(0x30, 0x34, 0x46)), // #303446

            selected_inactive_background: AutoColor::Fixed(Color::Rgb(0x41, 0x45, 0x59)), // #414559
            selected_inactive_foreground: AutoColor::Fixed(Color::Rgb(198, 208, 245)),

            scrollbar_thumb: fg_dim,
            scrollbar_track: bg_soft,

            progress_fill: fg,
            progress_buffered: Some(AutoColor::Fixed(Color::Rgb(0x62, 0x68, 0x80))), // #626880
            progress_track: bg_hl,

            tab_active_foreground: fg,
            tab_inactive_foreground: fg_dim,

            album_header_background: Some(AutoColor::Fixed(Color::Rgb(0x29, 0x2c, 0x3c))), // #292c3c
            album_header_foreground: AutoColor::Fixed(Color::Rgb(0xc6, 0xd0, 0xf5)), // #c6d0f5

            ..Default::default()
        }
    }

    // ---------------- TOKYO NIGHT --------------------

    pub fn tokyonight() -> Self {
        let bg = AutoColor::Fixed(Color::Rgb(26, 27, 38)); // #1a1b26
        let bg_soft = AutoColor::Fixed(Color::Rgb(36, 40, 59)); // #24283b
        let fg = AutoColor::Fixed(Color::Rgb(192, 202, 245)); // #c0caf5
        let accent = AutoColor::Fixed(Color::Rgb(122, 162, 247)); // #7aa2f7

        Self {
            name: "Tokyo Night".to_string(),
            dark: true,
            primary_color: Color::Rgb(122, 162, 247),

            background: Some(bg),

            foreground: AutoColor::Fixed(Color::Rgb(192, 202, 245)),
            foreground_secondary: AutoColor::Fixed(Color::Rgb(0xa9, 0xb1, 0xd6)), // #a9b1d6
            foreground_dim: AutoColor::Fixed(Color::Rgb(0x73, 0x7a, 0xa2)),       // #737aa2
            foreground_disabled: AutoColor::Fixed(Color::Rgb(0x54, 0x5c, 0x7e)),  // #545c7e

            section_title: fg,
            accent,
            border: AutoColor::Fixed(Color::Rgb(0x29, 0x2e, 0x42)), // #292e42
            border_focused: AutoColor::Auto,

            selected_active_background: AutoColor::Fixed(Color::Rgb(0xc0, 0xca, 0xf5)), // #c0caf5
            selected_active_foreground: AutoColor::Fixed(Color::Rgb(0x1a, 0x1b, 0x26)), // #1a1b26
            selected_inactive_background: AutoColor::Fixed(Color::Rgb(0x29, 0x2e, 0x42)), // #292e42
            selected_inactive_foreground: AutoColor::Fixed(Color::Rgb(0xc0, 0xca, 0xf5)), // #c0caf5

            scrollbar_thumb: AutoColor::Fixed(Color::Rgb(0x73, 0x7a, 0xa2)), // #737aa2
            scrollbar_track: bg_soft,

            progress_fill: fg,
            progress_buffered: Some(AutoColor::Fixed(Color::Rgb(0x56, 0x5f, 0x89))), // #565f89
            progress_track: AutoColor::Fixed(Color::Rgb(0x29, 0x2e, 0x42)),          // #292e42

            tab_active_foreground: fg,
            tab_inactive_foreground: AutoColor::Fixed(Color::Rgb(0x73, 0x7a, 0xa2)), // #737aa2

            album_header_background: Some(AutoColor::Fixed(Color::Rgb(0x16, 0x16, 0x1e))), // #16161e
            album_header_foreground: fg,

            ..Default::default()
        }
    }

    pub fn tokyonight_light() -> Self {
        let bg = AutoColor::Fixed(Color::Rgb(225, 226, 231));
        let bg_soft = AutoColor::Fixed(Color::Rgb(213, 214, 219));
        let bg_hl = AutoColor::Fixed(Color::Rgb(205, 213, 240)); // light blue
        let fg = AutoColor::Fixed(Color::Rgb(31, 35, 53));
        let fg_sec = AutoColor::Fixed(Color::Rgb(70, 80, 100));
        let fg_dim = AutoColor::Fixed(Color::Rgb(91, 96, 120));
        let accent = AutoColor::Fixed(Color::Rgb(46, 125, 233));

        Self {
            name: "Tokyo Night Light".to_string(),
            dark: false,
            primary_color: Color::Rgb(46, 125, 233),

            background: Some(bg),

            foreground: AutoColor::Fixed(Color::Rgb(31, 35, 53)),
            foreground_secondary: AutoColor::Fixed(Color::Rgb(70, 80, 100)),
            foreground_dim: AutoColor::Fixed(Color::Rgb(0x68, 0x70, 0x9a)), // #68709a dark5
            foreground_disabled: AutoColor::Fixed(Color::Rgb(0x89, 0x90, 0xb3)), // #8990b3 dark3

            section_title: fg,
            accent,
            border: AutoColor::Fixed(Color::Rgb(0xa8, 0xae, 0xcb)), // #a8aecb fg_gutter
            border_focused: AutoColor::Auto,

            selected_active_background: AutoColor::Fixed(Color::Rgb(207, 209, 217)), // bg-18
            selected_active_foreground: fg,
            selected_inactive_background: AutoColor::Fixed(Color::Rgb(214, 216, 223)), // bg-10
            selected_inactive_foreground: fg_dim,

            scrollbar_thumb: fg_dim,
            scrollbar_track: bg_soft,

            progress_fill: fg,
            progress_buffered: Some(AutoColor::Fixed(Color::Rgb(144, 151, 175))),
            progress_track: bg_hl,

            tab_active_foreground: fg,
            tab_inactive_foreground: fg_dim,

            album_header_background: Some(bg_soft), // lighter header
            album_header_foreground: fg_sec,

            ..Default::default()
        }
    }

    // ------------------- KANAGAWA --------------------

    pub fn kanagawa_wave() -> Self {
        let bg = AutoColor::Fixed(Color::Rgb(31, 31, 40)); // #1F1F28
        let bg_soft = AutoColor::Fixed(Color::Rgb(42, 42, 55)); // #2A2A37

        let fg = AutoColor::Fixed(Color::Rgb(220, 215, 186)); // #DCD7BA
        let fg_sec = AutoColor::Fixed(Color::Rgb(200, 192, 147)); // #C8C093

        let accent = AutoColor::Fixed(Color::Rgb(126, 156, 216)); // #7E9CD8

        let inactive_sel_fg = AutoColor::Fixed(Color::Rgb(220, 215, 186));

        Self {
            name: "Kanagawa Wave".into(),
            dark: true,
            primary_color: Color::Rgb(126, 156, 216),

            background: Some(bg),
            foreground: fg,
            foreground_secondary: fg_sec,
            foreground_dim: AutoColor::Fixed(Color::Rgb(0x72, 0x71, 0x69)), // #727169
            foreground_disabled: AutoColor::Fixed(Color::Rgb(0x54, 0x54, 0x6d)), // #54546d

            section_title: AutoColor::Fixed(Color::Rgb(220, 215, 186)),
            accent,
            border: AutoColor::Fixed(Color::Rgb(0x36, 0x36, 0x46)), // #363646
            border_focused: AutoColor::Auto,

            selected_active_background: AutoColor::Fixed(Color::Rgb(0xdc, 0xd7, 0xba)), // #dcd7ba
            selected_active_foreground: AutoColor::Fixed(Color::Rgb(0x1f, 0x1f, 0x28)), // #1f1f28
            selected_inactive_background: AutoColor::Fixed(Color::Rgb(0x36, 0x36, 0x46)), // #363646
            selected_inactive_foreground: inactive_sel_fg,

            scrollbar_thumb: AutoColor::Fixed(Color::Rgb(0x72, 0x71, 0x69)), // #727169
            scrollbar_track: bg_soft,
            progress_fill: AutoColor::Fixed(Color::Rgb(220, 215, 186)),
            progress_buffered: Some(AutoColor::Fixed(Color::Rgb(0x54, 0x54, 0x6d))), // #54546d
            progress_track: AutoColor::Fixed(Color::Rgb(0x36, 0x36, 0x46)),          // #363646

            tab_active_foreground: AutoColor::Fixed(Color::Rgb(220, 215, 186)),
            tab_inactive_foreground: AutoColor::Fixed(Color::Rgb(0x72, 0x71, 0x69)), // #727169

            album_header_background: Some(bg_soft),
            album_header_foreground: AutoColor::Fixed(Color::Rgb(220, 215, 186)),

            ..Default::default()
        }
    }

    pub fn kanagawa_lotus() -> Self {
        let bg = AutoColor::Fixed(Color::Rgb(242, 236, 188)); // #F2ECBC
        let bg_soft = AutoColor::Fixed(Color::Rgb(229, 223, 181)); // #E5DFB5
        let bg_hl = AutoColor::Fixed(Color::Rgb(221, 214, 168)); // #DDD6A8

        let fg = AutoColor::Fixed(Color::Rgb(84, 84, 100)); // #545464
        let fg_sec = AutoColor::Fixed(Color::Rgb(110, 110, 126)); // #6E6E7E

        let border = AutoColor::Fixed(Color::Rgb(197, 201, 197)); // #C5C9C5
        let accent = AutoColor::Fixed(Color::Rgb(106, 140, 188)); // #6A8CBC

        let selected_bg = AutoColor::Fixed(Color::Rgb(225, 218, 163)); // derived
        let selected_fg = AutoColor::Fixed(Color::Rgb(84, 84, 100));
        let inactive_sel_bg = AutoColor::Fixed(Color::Rgb(231, 225, 173));

        Self {
            name: "Kanagawa Lotus".into(),
            dark: false,
            primary_color: Color::Rgb(106, 140, 188),

            background: Some(bg),
            foreground: fg,
            foreground_secondary: fg_sec,
            foreground_dim: AutoColor::Fixed(Color::Rgb(0x71, 0x6e, 0x61)), // #716e61 lotusGray2
            foreground_disabled: AutoColor::Fixed(Color::Rgb(0xa0, 0x9c, 0xac)), // #a09cac lotusViolet1

            section_title: AutoColor::Fixed(Color::Rgb(84, 84, 100)),
            accent,
            border,
            border_focused: AutoColor::Auto,

            selected_active_background: selected_bg,
            selected_active_foreground: selected_fg,
            selected_inactive_background: inactive_sel_bg,
            selected_inactive_foreground: AutoColor::Fixed(Color::Rgb(0x71, 0x6e, 0x61)), // #716e61 lotusGray2

            scrollbar_thumb: AutoColor::Fixed(Color::Rgb(0x71, 0x6e, 0x61)), // #716e61 lotusGray2
            scrollbar_track: bg_soft,
            progress_fill: AutoColor::Fixed(Color::Rgb(84, 84, 100)),
            progress_buffered: Some(AutoColor::Fixed(Color::Rgb(173, 168, 144))),
            progress_track: bg_hl,

            tab_active_foreground: AutoColor::Fixed(Color::Rgb(84, 84, 100)),
            tab_inactive_foreground: AutoColor::Fixed(Color::Rgb(110, 110, 126)),

            album_header_background: Some(bg_soft),
            album_header_foreground: AutoColor::Fixed(Color::Rgb(110, 110, 126)),

            ..Default::default()
        }
    }

    // --------------------- GITHUB --------------------

    pub fn github_dark() -> Self {
        let bg = AutoColor::Fixed(Color::Rgb(13, 17, 23)); // #0d1117
        let bg_soft = AutoColor::Fixed(Color::Rgb(22, 27, 34)); // #161b22
        let fg = AutoColor::Fixed(Color::Rgb(201, 209, 217)); // #c9d1d9
        let fg_dim = AutoColor::Fixed(Color::Rgb(139, 148, 158)); // #8b949e
        let border = AutoColor::Fixed(Color::Rgb(48, 54, 61)); // #30363d
        let accent = AutoColor::Fixed(Color::Rgb(88, 166, 255)); // #58a6ff

        Self {
            name: "GitHub Dark".to_string(),
            dark: true,
            primary_color: Color::Rgb(88, 166, 255),

            background: Some(bg),
            foreground: AutoColor::Fixed(Color::Rgb(201, 209, 217)),
            foreground_secondary: AutoColor::Fixed(Color::Rgb(170, 178, 188)),
            foreground_dim: AutoColor::Fixed(Color::Rgb(139, 148, 158)),
            foreground_disabled: AutoColor::Fixed(Color::Rgb(110, 118, 130)),

            section_title: fg,
            accent,
            border: AutoColor::Fixed(Color::Rgb(33, 38, 45)), // bg+20
            border_focused: AutoColor::Auto,

            selected_active_background: AutoColor::Fixed(Color::Rgb(201, 209, 217)),
            selected_active_foreground: AutoColor::Fixed(Color::Rgb(22, 27, 34)),
            selected_inactive_background: AutoColor::Fixed(Color::Rgb(33, 38, 45)),
            selected_inactive_foreground: AutoColor::Fixed(Color::Rgb(201, 209, 217)),

            scrollbar_thumb: fg_dim,
            scrollbar_track: bg_soft,
            progress_fill: fg,
            progress_buffered: Some(AutoColor::Fixed(Color::Rgb(102, 108, 116))),
            progress_track: border,
            tab_active_foreground: fg,
            tab_inactive_foreground: fg_dim,
            album_header_background: Some(bg_soft),
            album_header_foreground: fg,

            ..Default::default()
        }
    }

    pub fn github_light() -> Self {
        let bg = AutoColor::Fixed(Color::Rgb(246, 248, 250)); // #f6f8fa
        let bg_soft = AutoColor::Fixed(Color::Rgb(238, 242, 247)); // #eef2f7
        let bg_hl = AutoColor::Fixed(Color::Rgb(234, 238, 242)); // #eaeef2
        let fg = AutoColor::Fixed(Color::Rgb(36, 41, 47)); // #24292f
        let fg_sec = AutoColor::Fixed(Color::Rgb(66, 72, 82));
        let fg_dim = AutoColor::Fixed(Color::Rgb(87, 96, 106)); // #57606a
        let accent = AutoColor::Fixed(Color::Rgb(9, 105, 218)); // #0969da

        Self {
            name: "GitHub Light".to_string(),
            dark: false,
            primary_color: Color::Rgb(9, 105, 218),
            background: Some(bg),
            foreground: AutoColor::Fixed(Color::Rgb(36, 41, 47)),
            foreground_secondary: AutoColor::Fixed(Color::Rgb(66, 72, 82)),
            foreground_dim: AutoColor::Fixed(Color::Rgb(0x6e, 0x77, 0x81)), // #6e7781 fg.subtle
            foreground_disabled: AutoColor::Fixed(Color::Rgb(0x8c, 0x95, 0x9f)), // #8c959f
            section_title: fg,
            accent,
            border: AutoColor::Fixed(Color::Rgb(0xd0, 0xd7, 0xde)), // #d0d7de border.default
            border_focused: AutoColor::Auto,
            selected_active_background: AutoColor::Fixed(Color::Rgb(232, 236, 240)), // bg-18
            selected_active_foreground: fg,
            selected_inactive_background: AutoColor::Fixed(Color::Rgb(238, 241, 245)), // bg-10
            selected_inactive_foreground: fg_dim,
            scrollbar_thumb: fg_dim,
            scrollbar_track: bg_soft,
            progress_fill: fg,
            progress_buffered: Some(AutoColor::Fixed(Color::Rgb(165, 169, 174))),
            progress_track: bg_hl,
            tab_active_foreground: fg,
            tab_inactive_foreground: fg_dim,
            // less prominent than selected
            album_header_background: Some(bg_soft),
            album_header_foreground: fg_sec,

            ..Default::default()
        }
    }

    // -------------------- MONOCHROME ------------------

    pub fn monochrome_dark() -> Self {
        let bg = AutoColor::Fixed(Color::Rgb(16, 16, 16));
        let bg_soft = AutoColor::Fixed(Color::Rgb(24, 24, 24));
        let bg_hl = AutoColor::Fixed(Color::Rgb(42, 42, 42));
        let fg = AutoColor::Fixed(Color::Rgb(238, 238, 238));
        let fg_dim = AutoColor::Fixed(Color::Rgb(179, 179, 179));
        let border = AutoColor::Fixed(Color::Rgb(51, 51, 51));
        let accent = AutoColor::Fixed(Color::Rgb(179, 179, 179));

        Self {
            name: "Monochrome Dark".to_string(),
            dark: true,
            primary_color: Color::Rgb(179, 179, 179),

            background: Some(bg),
            foreground: AutoColor::Fixed(Color::Rgb(238, 238, 238)),
            foreground_secondary: AutoColor::Fixed(Color::Rgb(215, 215, 215)),
            foreground_dim: AutoColor::Fixed(Color::Rgb(179, 179, 179)),
            foreground_disabled: AutoColor::Fixed(Color::Rgb(140, 140, 140)),

            section_title: fg,
            accent,
            border,
            border_focused: AutoColor::Auto,
            selected_active_background: bg_hl,
            selected_active_foreground: fg,
            selected_inactive_background: bg_soft,
            selected_inactive_foreground: AutoColor::Fixed(Color::Rgb(215, 215, 215)),
            scrollbar_thumb: fg_dim,
            scrollbar_track: bg_soft,
            progress_fill: fg,
            progress_buffered: Some(AutoColor::Fixed(Color::Rgb(116, 116, 116))),
            progress_track: border,
            tab_active_foreground: fg,
            tab_inactive_foreground: fg_dim,
            album_header_background: Some(bg_soft),
            album_header_foreground: fg,

            ..Default::default()
        }
    }

    pub fn monochrome_light() -> Self {
        let bg = AutoColor::Fixed(Color::Rgb(255, 255, 255));
        let bg_soft = AutoColor::Fixed(Color::Rgb(242, 242, 242));
        let bg_hl = AutoColor::Fixed(Color::Rgb(230, 230, 230));
        let fg = AutoColor::Fixed(Color::Rgb(17, 17, 17));
        let fg_dim = AutoColor::Fixed(Color::Rgb(110, 110, 110));
        let border = AutoColor::Fixed(Color::Rgb(217, 217, 217));
        let accent = AutoColor::Fixed(Color::Rgb(102, 102, 102));

        Self {
            name: "Monochrome Light".to_string(),
            dark: false,
            primary_color: Color::Rgb(102, 102, 102),
            background: Some(bg),
            foreground: AutoColor::Fixed(Color::Rgb(17, 17, 17)),
            foreground_secondary: AutoColor::Fixed(Color::Rgb(60, 60, 60)),
            foreground_dim: AutoColor::Fixed(Color::Rgb(0x76, 0x76, 0x76)), // #767676
            foreground_disabled: AutoColor::Fixed(Color::Rgb(0xa8, 0xa8, 0xa8)), // #a8a8a8
            section_title: fg,
            accent,
            border,
            border_focused: AutoColor::Auto,
            selected_active_background: bg_hl,
            selected_active_foreground: fg,
            selected_inactive_background: bg_soft,
            selected_inactive_foreground: fg_dim,
            scrollbar_thumb: fg_dim,
            scrollbar_track: bg_soft,
            progress_fill: fg,
            progress_buffered: Some(AutoColor::Fixed(Color::Rgb(155, 155, 155))),
            progress_track: bg_hl,
            tab_active_foreground: fg,
            tab_inactive_foreground: fg_dim,
            // less prominent than selected
            album_header_background: Some(bg_soft),
            album_header_foreground: fg,

            ..Default::default()
        }
    }

    pub fn dracula_dark() -> Self {
        let bg = AutoColor::Fixed(Color::Rgb(0x28, 0x2a, 0x36)); // #282a36
        let bg_soft = AutoColor::Fixed(Color::Rgb(0x34, 0x37, 0x46)); // #343746
        let fg = AutoColor::Fixed(Color::Rgb(0xf8, 0xf8, 0xf2)); // #f8f8f2
        let fg_dim = AutoColor::Fixed(Color::Rgb(0x62, 0x72, 0xa4)); // comment
        let fg_disabled = AutoColor::Fixed(Color::Rgb(0x52, 0x58, 0x78));

        let purple = AutoColor::Fixed(Color::Rgb(0xbd, 0x93, 0xf9)); // purple
        let pink = AutoColor::Fixed(Color::Rgb(0xff, 0x79, 0xc6)); // pink

        Self {
            name: "Dracula".to_string(),
            dark: true,
            primary_color: Color::Rgb(0xbd, 0x93, 0xf9),

            background: Some(bg),

            foreground: fg,
            foreground_secondary: AutoColor::Fixed(Color::Rgb(0xe0, 0xe0, 0xe0)),
            foreground_dim: fg_dim,
            foreground_disabled: fg_disabled,

            section_title: fg,
            accent: purple,

            border: AutoColor::Fixed(Color::Rgb(0x44, 0x47, 0x5a)), // #44475a
            border_focused: AutoColor::Auto,

            selected_active_background: AutoColor::Fixed(Color::Rgb(0xf8, 0xf8, 0xf2)),
            selected_active_foreground: AutoColor::Fixed(Color::Rgb(0x28, 0x2a, 0x36)),

            selected_inactive_background: AutoColor::Fixed(Color::Rgb(0x44, 0x47, 0x5a)), // #44475a
            selected_inactive_foreground: fg,

            scrollbar_thumb: fg_dim,
            scrollbar_track: bg_soft,

            progress_fill: pink,
            progress_buffered: Some(AutoColor::Fixed(Color::Rgb(123, 78, 115))),
            progress_track: bg_soft,

            tab_active_foreground: fg,
            tab_inactive_foreground: fg_dim,

            album_header_background: Some(AutoColor::Fixed(Color::Rgb(0x21, 0x22, 0x2c))), // #21222c
            album_header_foreground: fg,

            ..Default::default()
        }
    }
}
