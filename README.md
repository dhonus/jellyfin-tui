# jellyfin-tui

Jellyfin-tui is a music streaming client for the [Jellyfin](https://jellyfin.org) media server. Inspired by old MusicBee and cmus, its goal is to offer a self-hosted terminal music player with all the modern features you need.

## Features

- stream your music from Jellyfin (*Also works with [Navidrome](https://www.navidrome.org)'s Jellyfin API ([setup](#navidrome)).*)
- sixel **cover image**, courtesy of [ratatui-image](https://github.com/benjajaja/ratatui-image)
- lyrics with autoscroll (Jellyfin > 10.9)
- custom themes, color extraction from album art + smooth interpolated transitions + tinted variants
- Spotify-like double queue with order control, etc.
- full offline mode with metadata caching, track downloads, background updates and slow network fallback
- Last.fm scrobbling, you need [jellyfin-plugin-lastfm](https://github.com/danielfariati/jellyfin-plugin-lastfm)
- multi-library support
- vim-style keybindings
- MPRIS integration
- playlists (play/create/edit/reorder), select mode for bulk add/remove
- transcoding, shuffle, repeat modes, the works
- remote control from the Jellyfin web UI or any other Jellyfin client
- vertical layout for narrow terminals, resize panes with `Ctrl+Up/Down`
- works over ssh (and tmux)
- sleep timer
- fast and just kind of nifty really

If there is a feature you'd like to see, please open an issue :)

## Screenshots

![image](.github/screen.jpeg)

## Installation

### Pre-built binaries

Pre-built binaries for Linux and macOS are available on the [releases page](https://github.com/dhonus/jellyfin-tui/releases).
Download the binary for your platform, make it executable, and place it somewhere on your `PATH`.

### Arch Linux

[jellyfin-tui](https://aur.archlinux.org/packages/jellyfin-tui/) is available as a package in
the [AUR](https://aur.archlinux.org). You can install it with your
preferred [AUR helper](https://wiki.archlinux.org/title/AUR_helpers). Example:

```bash
paru -S jellyfin-tui
```

### Nix

[jellyfin-tui](https://search.nixos.org/packages?channel=unstable&show=jellyfin-tui&from=0&size=50&sort=relevance&type=packages&query=jellyfin-tui)
is available as a package in [Nixpkgs](https://search.nixos.org/packages).

### OpenSUSE
[jellyfin-tui](https://build.opensuse.org/package/show/home:nellahonusova/jellyfin-tui) is available as a package in
the [OBS](https://build.opensuse.org/). You can install it with [opi](https://github.com/openSUSE/opi):

```bash
opi jellyfin-tui
```

### Alpine Linux

[jellyfin-tui](https://pkgs.alpinelinux.org/package/edge/community/x86_64/jellyfin-tui) is available as a package in the
Alpine Linux community repository.

### Void Linux

[jellyfin-tui](https://voidlinux.org/packages/?arch=x86_64&q=jellyfin-tui) is available in the official repository. Installation:

```bash
xbps-install -S jellyfin-tui
```

### Other Linux

Jellyfin-tui depends on **libmpv2** (audio playback) and **sqlite3** (offline caching), both of which should be
available in your distribution's package manager. On Debian/Ubuntu based systems, you may need to install `libmpv-dev`
and `libssl-dev` as well for building.

```bash
# If you're new to rust:
# install rust from https://rustup.rs and make sure ~/.cargo/bin is in your PATH (add this to ~/.bashrc or ~/.zshrc etc.)
export PATH=$PATH:~/.cargo/bin/

# Arch
sudo pacman -S mpv sqlite
# Ubuntu/Debian
sudo apt install mpv libmpv-dev sqlite3 libssl-dev
```

```bash
# clone this repository
git clone https://github.com/dhonus/jellyfin-tui
cd jellyfin-tui

# optional: use latest tag
git fetch --tags
git checkout $(git tag | sort -V | tail -1)

cargo install --path .
```

### macOS

```bash
brew install mpv
git clone https://github.com/dhonus/jellyfin-tui
cd jellyfin-tui
# add exports to your shell profile (~/.zshrc etc.)
export LIBRARY_PATH="$LIBRARY_PATH:$(brew --prefix)/lib"
export PATH=$PATH:~/.cargo/bin/
cargo install --path .
```

---

## Configuration

When you run jellyfin-tui for the first time, it will guide you through creating a configuration file. You can
authenticate using either username/password, password file, or Jellyfin Quick Connect. Each of these options then uses
locally stored auth tokens for future logins.

During setup you choose whether the password goes in the **system keyring** or in **plaintext** in the config. If the keyring
is unavailable, you can fall back to plaintext. A server with a `username` but no `password` or `password_file` reads its
password from the keyring.

Run `jellyfin-tui --reset` to delete the config and saved login and run setup again.

The program **prints the config location** when run. On Linux, the configuration file is located at
`~/.config/jellyfin-tui/config.yaml`. Feel free to edit it manually if needed.

```yaml
servers:
  - name: Password Server
    url: 'https://jellyfin.example.com'
    username: 'username'
    password: 'imcool123'
    default: true # Add to skip server picker on startup. Use --select-server to override
  - name: Keyring Server
    url: 'https://jellyfin.example3.com'
    username: 'username' # no password set, read from the system keyring
  - name: Quick Connect Server
    url: 'http://localhost:8096'
    quick_connect: true # use Jellyfin Quick Connect
  - name: Password File Server
    url: 'https://jellyfin.example2.com'
    username: 'username'
    password_file: /home/myusername/.jellyfin-tui-password # use a file containing the password
  - name: Navidrome Server
    url: 'https://navidrome.example.com/jellyfin' # Navidrome serves its Jellyfin API under /jellyfin
    username: 'username'
    password: 'imcool123'

# All following settings are OPTIONAL. Values shown are the defaults, except `discord` and `mpv`, which are examples.

# Show album cover image
art: true
# Override startup detection (auto, kitty, sixel, iterm2, halfblocks).
art_protocol: auto
# Save and restore the state of the player (queue, volume, etc.)
persist: true
# Grab the primary color from the cover image (false => uses the current theme's `accent` instead)
auto_color: true
# Time in milliseconds to fade between colors when the track changes
auto_color_fade_ms: 500

# Show the lyrics pane only for tracks that have lyrics ('always' keeps it even when empty)
lyrics: 'auto' # options: 'auto', 'always', 'never'

# Show the Album column in the artist's discography: 'auto' hides it in panes narrower than
# album_column_threshold, where the track titles need the space more, but still shows it while
# searching.
album_column: auto # options: 'auto', true, false
album_column_threshold: 140 # columns; only used when album_column is 'auto'

# Show how many albums each artist has, beside their name in the Artists list
artist_album_count: true

# mouse support. Click, scroll and shift+drag to select in most terminals
mouse: false

# Layout mode: 'auto' switches to vertical below vertical_threshold columns
layout: auto # options: 'auto', 'vertical', 'horizontal'
vertical_threshold: 100 # columns; only used when layout is 'auto'

# Auto-enter zen mode (see below) after N idle minutes. 0/omitted = disabled.
zen_mode_timeout_minutes: 0

# Auto-open the selected artist/album/playlist once the selection rests on it, so
# you can scroll a list without pressing enter. `true` uses a sane default delay;
# a number sets the delay in seconds (e.g. 0.8), and 0 opens instantly on rest.
# false/omitted = disabled.
auto_browse: 0 # instant
auto_browse: false

# Swap the play and pause icons
swap_play_pause: false
# Custom symbols — useful for Nerd Font users. Each character of `spinner` is one animation frame.
symbols:
  favorite: "♥"
  shuffle: "⤮"
  play: "►"
  pause: "⏸︎"
  sleep: "⏾"
  downloaded: "⇊"
  queued: "◴"
  lyrics: "♪"
  selector: ">>"
  spinner: "◰◳◲◱"
  separator: "›"
  # between the bits of one line: stream details, album and year, tabs
  dot: "·"
  disc: "○"
  # the player's progress rail
  progress_filled: "─"
  progress_unfilled: "─"
  # popup markers: checked/unchecked for multi-select, radio_on/radio_off for single choices
  # and on/off settings
  checked: "☑"
  unchecked: "☐"
  radio_on: "●"
  radio_off: "○"
  editing: "E:"

rounded_corners: true
# Round the corners of cover art. Follows rounded_corners unless set.
rounded_art: true

# jellyfin arbitrarily limits the bitrate of transcoded audio to 256kbps, so aac@256 is the best you can do
transcoding:
  bitrate: 256
  # container: aac

# Discord Rich Presence. Shows your listening status on your Discord profile if Discord is running.
discord: APPLICATION_ID
# Displays album art on your Discord profile.
# "off"          - no art
# "musicbrainz"  - fetch from MusicBrainz/Cover Art Archive (default). Does not expose your server URL, but may occasionally miss.
# "local"        - use your Jellyfin server  !!CAUTION!! exposes your Jellyfin server URL to all Discord users
discord_art: "musicbrainz"
# Hides Discord status when a track is paused.
discord_hide_when_paused: false
# Sets the text shown in your Discord status. (Listening to {})
# name: jellyfin-tui
# state: artist
# details: track title
discord_status: "state"

# Customize the title of the terminal window
window_title: true # default -> {title} – {artist} ({year})
# window_title: false # disable
# Custom title: choose from current track's {title} {artist} {album} {year}
# window_title: "\"{title}\" by {artist} ({year}) – jellyfin-tui"

# Options specified here will be passed to mpv - https://mpv.io/manual/master/#options
mpv:
  replaygain: album
  af: lavfi=[loudnorm=I=-23:TP=-1]
  no-config: true
  log-file: /tmp/mpv.log
  # Load custom Lua scripts. Any script in ~/.local/share/jellyfin-tui/mpv-scripts/ is also loaded automatically.
  scripts:
    - /path/to/script.lua
```

### Navidrome

Since v0.64.0 [Navidrome](https://www.navidrome.org) ships an experimental Jellyfin API. It's off by default; enable it
with `Jellyfin.Enabled = true` in `navidrome.toml` (or `ND_JELLYFIN_ENABLED=true`), as described in
[Navidrome's docs](https://github.com/navidrome/navidrome/blob/master/server/jellyfin/README.md#enabling). Then point
jellyfin-tui at `https://<your-navidrome>/jellyfin`, like the example server above.

Everything works except "Run a Jellyfin task" (an admin API, not a music one). Open an issue if
something misbehaves.

## Theming

<details>
<summary>Click to reveal theming documentation</summary>
<br>

Jellyfin-tui comes with several **built-in themes** in both light and dark variants. You can switch between themes in
the **global popup**.

You can also define your own **custom themes** in the config by selecting a **base theme** and *overriding* any colors
you want.
Custom themes are hot-reloaded when you save the config file.

#### `accent_color` file
The `accent` color gets written to a file each time it changes. It lives in the data directory (for example
`~/.local/share/jellyfin-tui/accent_color` on Linux) and contains the hex RGB color. Use it with pywal or similar tools.

### Color formats

* `"#rrggbb"` (hex)
* `"red"`,`"white"`,`"gray"` (named)
* `"auto"` → uses the extracted accent from album art
* `"tinted"` → keeps the inherited base color but blends it slightly towards the album accent (strength controlled by
  `tint_strength`)
* `"tinted #rrggbb"` / `"tinted:#rrggbb"` → same as above but with an explicit base color
* `"none"` → disables optional backgrounds (`background`,`album_header_background` only)

### Overridable keys

<details>
<summary>Full list of keys</summary>
<br>

| Key                            | Description                                                                                                                           |
|--------------------------------|---------------------------------------------------------------------------------------------------------------------------------------|
| `background`                   | Main background color. Optional — `none` uses terminal bg.                                                                            |
| `foreground`                   | Primary text color.                                                                                                                   |
| `foreground_secondary`         | Secondary text (artists in player, ...).                                                                                              |
| `foreground_dim`               | Dimmed text for less important UI elements.                                                                                           |
| `foreground_disabled`          | Disabled or unavailable UI elements, disliked tracks.                                                                                 |
| `section_title`                | Titles of sections like *Albums*, *Artists*, etc.                                                                                     |
| `accent`                       | Fallback color for `"auto"`, applied when album art isn't available or if `auto_color` is disabled.                                   |
| `border`                       | Normal border color.                                                                                                                  |
| `border_focused`               | Border color when a widget is focused. `"auto"` uses primary (album) color.                                                           |
| `selected_active_background`   | Background of the currently selected row in the active section.                                                                      |
| `selected_active_foreground`   | Text color of the selected row in the active section.                                                                                 |
| `selected_inactive_background` | Background of selected rows in inactive sections.                                                                                     |
| `selected_inactive_foreground` | Foreground of selected rows in inactive sections.                                                                                     |
| `scrollbar_thumb`              | Scrollbar handle color.                                                                                                               |
| `scrollbar_track`              | Scrollbar track color.                                                                                                                |
| `progress_fill`                | Played/filled portion of progress bars.                                                                                               |
| `progress_buffered`            | Stretch the stream has buffered ahead of the playhead. Unset derives it from `progress_fill`; match `progress_track` to hide it.       |
| `progress_track`               | Unfilled portion of progress bars.                                                                                                    |
| `tab_active_foreground`        | Text color of the active tab.                                                                                                         |
| `tab_inactive_foreground`      | Text color of inactive tabs.                                                                                                          |
| `album_header_background`      | Background for album/artist header rows (optional).                                                                                   |
| `album_header_foreground`      | Foreground for album/artist header rows.                                                                                              |
| `tint_strength`                | `0.0`–`1.0` float. Controls how much `"tinted"` colors shift towards the album accent. Stock `0.0`, default tinted themes use `0.06`. |

</details>

### Example themes

```yaml
themes:
  - name: "Transparent Light"
    base: "Light"

    # remove background
    background: "none"

    # make active tab text use album accent color
    tab_active_foreground: "auto"

  - name: "Monochrome Dark (Tweaked)"
    base: "Monochrome Dark"

    # remove background and album header backgrounds
    background: "none"
    album_header_background: "none"

    # make progress bar follow album accent
    progress_fill: "auto"

    # high contrast row selection
    selected_active_background: "#eeeeee"
    selected_active_foreground: "black"

  - name: "Gruvbox Dark (Tinted)"
    base: "Gruvbox Dark"

    # surfaces shift subtly towards the album accent color
    tint_strength: 0.08
    background: "tinted"                       # inherits Gruvbox's background and tints it
    border: "tinted #3a3a3a"                   # explicit base color, tinted towards accent
    selected_inactive_background: "tinted"
    scrollbar_thumb: "tinted #808080"
    progress_track: "tinted"
```

> **Built-in tinted themes** — *Tinted Dark* and *Tinted Light* are available out of the box and apply the
> same treatment to the standard dark/light palettes. Switch to them from the theme picker.

The `"auto"` accent color is derived from album art by default. You can disable this by setting

```yaml
auto_color: false
```

in the config file. This will use the `accent` color defined in the theme for all `"auto"` usages instead.

---

</details>

## Keymap / Custom key bindings

jellyfin-tui supports fully customizable key bindings via the config file.

You can:

- add new bindings
- override existing bindings
- or disable defaults entirely

Press **`?`** inside jellyfin-tui to see all the available actions and your current bindings. Use the action names
exactly as shown there when defining your keymap.

> The **Help page** is the authoritative reference for all actions and bindings.

<details>
<summary>How to customize</summary>

### Basic example

```yaml
keymap:
  ctrl-c: Quit
  j: Down
  k: Up
  space: PlayPause
```

Each entry maps a key combination to an action.

### Adding new bindings

Adding a new key does not remove existing bindings.
For example, if you want to add `ctrl + s` as an additional key for shuffling the queue, you can do:

```yaml
keymap:
  ctrl-s: Shuffle
```

Both `ctrl + s` and the default `s` will now trigger the Shuffle action.

### Overriding existing bindings

If you bind a key that already exists, it replaces the previous action.

```yaml
keymap:
  ctrl-c: Reset
```

Now `ctrl + c` will trigger the Reset action instead of quitting.

### Disabling bindings

To unbind a particular keybinding, you can set its value to `null`.

```yaml
keymap:
  # the `Reset` action will now show (unbound) in the help page
  ctrl-x: null
```

To start with a completely empty keymap:

```yaml
keymap_inherit: false
# only `Quit`, `Down` and `Up` will be bound
keymap:
  ctrl-q: Quit
  j: Down
  k: Up
```

### Actions with parameters

Some actions accept parameters. It is important to use the correct syntax for these, which is
`!ActionName "parameters"`:

```yaml
keymap:
  # seek 10 seconds forward or backward
  ctrl-h: !Seek -10
  ctrl-l: !Seek 10
  # adjust volume by a delta (positive or negative)
  ctrl-up: !Volume 5
  ctrl-down: !Volume -5
  # run a shell command, in this case detaching from tmux
  q: !Shell "tmux detach"
```

</details>


<details>
<summary>Key syntax</summary>

The expected syntax format is `modifier-modifier-key: ActionName`. Modifiers can be `ctrl`, `alt`, or `shift` and can be
combined in any order. For example, `ctrl-shift-a` or `shift-ctrl-a` are both valid.

The key can be any single character, function key (e.g., F1, F2), or special key (e.g., Enter, Space).

### Examples

```yaml
ctrl-c: Quit
shift-enter: QueueTempBack
alt-j: Down
ctrl-left: ShrinkPane
ctrl-shift-s: GlobalShuffle
':': !Shell "notify-send hello"
```

### Special keys

```yaml
enter
esc
tab
backtab
left right up down
home end
pageup pagedown
delete backspace
space
```

</details>

![ image ](.github/help.png)

## Popup

There are only so many keys to bind, so some actions are hidden behind a popup. Press `p` to open it and `ESC` to close
it. To open the Global Popup, press `Shift+p`. The popup is context-sensitive and will show different options depending
on where you are in the program.

The **Global Popup** is grouped into Playback, Appearance, Library and Downloads:

| Option                                            | Description                                                                                                                                                                                                   |
|---------------------------------------------------|---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------|
| Sleep timer                                       | Fade out and pause after a set amount of time or pause when the current track ends. Great for listening before bed.                                                                                           |
| Incognito (don't report playback to Jellyfin)     | Nothing you play is reported to Jellyfin, so it won't be scrobbled or counted. Shown as `incognito` in the status bar until you turn it off or restart.                                                      |
| Theme                                             | Opens the theme picker                                                                                                                                                                                        |
| Player layout ({`large/medium/compact`})          | Player area size. Large cover art can be cropped to fill the pane (on by default).                                                                                                                            |
| Cover art source ({`track/album`})                | Determines whether to use the track's own artwork or the album's artwork when both are available. Also respected when downloading tracks for offline use.                                                     |
| Reset section widths                              | Resets the widths of all sections to their default values.                                                                                                                                                    |
| Select music libraries                            | If you have multiple music libraries, you can choose which one(s) to include in your library view.                                                                                                            |
| Synchronize with Jellyfin (runs every hour)       | Manually trigger a library synchronization with the Jellyfin server. This updates the local cache with any changes made on the server, such as new tracks, metadata updates, etc.                             |
| Run a Jellyfin task                               | Trigger any of the available Jellyfin background tasks, such as `Library: Download missing lyrics` or `Media Analysis`. Very useful for performing maintenance tasks without logging into the web interface.  |
| Repair offline downloads (could take a minute)    | Checks the integrity of downloaded tracks and repairs any issues by re-downloading them from the server. Useful if you encounter problems with offline playback or if your library has changed significantly. |
| Stop downloading and abort queued                 | Immediately stops all ongoing downloads and clears the download queue. Useful if you need to quickly free up bandwidth or system resources, or if you accidentally initiated a large number of downloads.     |

Regular popups include options relevant to the current context — album sort order, Instant Mix, track disliking, copying
a track or Last.fm URL, and more. For example, in the discography view:

![image](.github/popup.png)

## Queue

Jellyfin-tui has a double queue similar to Spotify. You can add songs to the queue by pressing `e` or `shift + enter`.
Press `Alt+Enter` (`PlayAll`) to play the entire discography, album, or playlist at once — this respects shuffle mode.
Learn more about what you can do with the queue by pressing `?` and reading through the key bindings.

![image](.github/queue.png)

## Select mode

Press `v` in a tracks pane to select multiple tracks; `space`/`enter` toggles the one under the cursor. Open the popup
to add them to a playlist, or press `Delete` in a playlist to remove them. `Esc` exits.

Playlists can hold the same track more than once. A repeated track can't be reordered, since Jellyfin can't tell the
copies apart.

## Genres & years

Press `2` again on the Albums tab to cycle Albums › Genres › Years. Sort order is in the popup.

![genres](.github/genres.png)

## Album collapsing

`o` collapses the album under the cursor in a discography, `O` collapses all. The popup sets the default: expanded,
collapsed, or auto (collapses artists with more than 5 albums).

![album-collapsing](.github/album_collapsing.png)

The same popup toggles album covers beside the discography (needs `art`), the divider after each album title, and the theme's background behind album headers.

## Zen Mode

Press `z` for a fullscreen now-playing view. `Esc` or `z` to leave. Playback keys still work, and `f` favorites the playing track.

`zen_mode_timeout_minutes` in `config.yaml` auto-enters it after N minutes idle (fractional ok, e.g. `0.5`). Off by
default.
![](.github/zen.png)

## Global Shuffle

You can shuffle from your entire library with the Global Shuffle feature. Open it with `Shift+S`, select from the
options it offers, and hit `Play` to start playing. You can filter by year range and downloaded-only tracks, and it
works in offline mode.

![.github/shuffle.png](.github/shuffle.png)

## Repeat & Radio

Repeat controls what happens when playback reaches the end.

* **Off** → stop playback
* **Repeat One (`R1`)** → loop the current track
* **Repeat All (`R*`)** → loop the current queue
* **Radio (`R~`)** → automatically add similar tracks to keep playback going

Press **`R`** to cycle repeat modes.

### Radio Modes

* **Random (`R~:Rand`)** → use a random track from the queue as the seed
* **Similar (`R~:Sim`)** → always use the first track as the seed
* **Continues (`R~:Cont`)** → each new track becomes the next seed

When radio is active, press **`Shift+R`** to cycle radio modes.

## Remote Control

Jellyfin-tui registers itself as a Jellyfin session and can be controlled from the Jellyfin web UI or any other client
that supports remote control (play/pause, stop, next/prev, seek, volume, play-queue).

![remote-controls](.github/remote_controls.gif)
  
## MPRIS

Jellyfin-tui integrates with the OS media controls — MPRIS on Linux (controllable via `playerctl` etc.) and
MPRemoteCommandCenter on macOS (media keys, Now Playing widget).

## Search

In the Track list and the Artists/Albums/Playlists lists you can search by pressing `/` and typing your query. The search is case-insensitive,
strips diacritics (so `boa` finds `bôa`), and will filter the results as you type. Pressing `ESC` will clear the search
and keep the current item selected.

You can search globally by switching to the Search tab. It will perform search using the Jellyfin API. Tracks are paginated. 

![search](.github/search.png)

## Downloading media / offline mode

Press **`d`** on a track or album to download it, or on an album or playlist in the left pane to download all of it.
**`Shift+d`** removes the download. Additional options are in the context popup.

![downloading](<.github/downloading.png>)

jellyfin-tui keeps a local cache of library metadata. Pass **`--offline`** at launch to run fully offline — only
downloaded tracks will be available. Playing a downloaded track always uses the local file instead of streaming.

## Database backups

Run `jellyfin-tui --backup` to back up the local databases, even while jellyfin-tui is running. `jellyfin-tui --restore`
lists the backups and puts one back; close jellyfin-tui first. The database it replaces is backed up too.

A backup is also taken before an update migrates the database. If you want to go back to an older version after that,
restore this backup first. Only the last 3 automatic backups are kept per server; your own are never removed.

Backups are in the `backups` directory next to `databases` in the data directory (for example
`~/.local/share/jellyfin-tui/backups` on Linux). Downloaded music, covers and the config are not included.

## Syncing with Jellyfin

Your library stays up to date on its own. New music and edits on the server show up within seconds, though a big
import can take a few minutes to fully appear. It also syncs on startup and every hour. Opening a discography, album,
or playlist shows the cached version right away and quietly picks up any changes. You can also sync manually from the
global popup.

Jellyfin is the source of truth — deleting music on the server will also remove it from jellyfin-tui, including any
downloaded files.

--- 

### Recommendations

Due to the nature of the project and Jellyfin itself, there are some limitations and things to keep in mind:

- jellyfin-tui assumes your music files are tagged correctly. See
  the [Jellyfin documentation](https://jellyfin.org/docs/general/server/media/music/) on how to tag them.
  Before assuming the program is broken, verify that they show up correctly in Jellyfin itself.
- **lyrics**: jellyfin-tui shows lyrics if they are available in Jellyfin. To scroll automatically with the song,
  they need to contain timestamps. I recommend using
  the [LrcLib Jellyfin plugin](https://github.com/jellyfin/jellyfin-plugin-lrclib) and running `Download missing lyrics`
  directly **within jellyfin-tui** (Global Popup > Run Jellyfin task > Library: Download missing lyrics), or
  alternatively the desktop application [LRCGET](https://github.com/tranxuanthang/lrcget), both by tranxuanthang. If
  you value their work, consider donating to keep this amazing free service running.

### Supported terminals

Not all terminals have the features needed to cover every aspect of jellyfin-tui. While rare, some terminals lack
sixel (or equivalent) support or have certain key event limitations. The following are tested and work well:

- kitty (recommended)
- iTerm2 (recommended; scrolling with album covers is slower, as every moved image is resent)
- ghostty
- contour
- wezterm
- foot

The following have issues:

- konsole, alacritty, gnome console, terminator (no sixel support and occasional strange behavior)
