# Bit Wave

A cross-platform audio and video player built with [GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui)
and [Woocraft](https://github.com/Reverier-Xu/woocraft).

Bit Wave aims to be a fast, native desktop player with a clean media library, playback controls,
lyrics, and hardware-accelerated video. The current build ships the window shell, redb-backed media
library and playlists, a responsive audio player with a pluggable lyrics registry, a custom
waveform seek bar, and mpv-backed video. The settings page is still a shell.

## Status

- Application shell: the Woocraft client-side frame is split horizontally into a collapsible
  sidebar and a player column. A full-width title bar overlays both; the player column owns the
  mpv video surface and the transport. mpv's composition background is transparent, so an idle
  buffer shows the themed window background and its rounded corners instead of a black rectangle.
- Sidebar: a `16rem` navigation surface with a title-bar gap, a Media Library button, a Playlists
  section backed by the redb catalog, and a now-playing row whose cover and two text rows switch
  back to the Player page. New playlists open a dialog; there is no hard-coded playlist data. It
  slides closed over 180 ms with an out-expo curve; the title-bar toggle, the menu item, or
  `Ctrl+B` brings it back.
- Media library: a redb catalog stores tracks, scan roots, and ordered playlist entries. Folder
  scans and metadata probes run on the background executor with progress, and rescanning prunes
  rows only after a complete directory walk.
- Audio player: a responsive cover + metadata + lyrics composition. Cover size, lyric type size,
  and gutters derive from the available rems; wide windows use two columns and narrow windows
  stack the cover above the lyrics. Auto-scroll and active-line emphasis are animated along keyed
  motion transitions.
- Lyrics: a dynamically registered provider registry ordered by priority. Built-in providers
  resolve sidecar `.lrc` files, embedded metadata, and the NetEase Cloud Music API; all file and
  network work is asynchronous. The UI has explicit loading, empty, and ready states.
- Video overlay: a same-sized stack over the mpv surface. The Player page stays fully transparent
  while video is active so the native surface shows through; audio uses the player composition.
  Library and Playlist pages are intentionally empty for now; Settings is a themed placeholder.
- Theme: follows the system light/dark appearance at startup and when it changes; the title bar
  also offers a manual toggle.
- Title bar: spans the entire window width and is always the topmost overlay. It holds the
  application icon and title at the far left, a sidebar toggle, a title menu with **Open
  Media**, **Toggle Sidebar**, and **Quit**, a language menu (`zh_CN`, `zh_TW`, `en_US`,
  `ja_JP`), and a theme toggle.
- Keyboard: `Ctrl+B` toggles the sidebar and `Ctrl+Q` quits the application.
- Playback: album art/cover video is disabled (`audio-display=no`, `cover-art-auto=no`), so audio
  media keeps the transparent idle surface and only real video tracks play.
- Video letterboxing: the player stage uses `PlayerView::transparent_stage()`, so mpv's
  transparent padding shows the window background instead of Woocraft's recessed track tone.
- Video chrome: while a video is present, the control bar and title bar sit on a background wash
  that extends 2rem past the component and fades from 80% `background` to transparent with a
  cubic ease-out. The title-bar wash is a separate layer constrained to the player column, so it
  never covers an expanded sidebar.
- Auto-hide: after five seconds without pointer or playback activity while a video is playing,
  the pointer, transport, and washes hide, leaving only the 2px progress rail. The title bar
  hides only while the sidebar is collapsed. Pointer movement, hovering either chrome area,
  pause, end, or any non-video state restores the chrome.
- Internationalization: application strings are loaded from embedded locale tables.
- Audio envelope: when a media file is opened, `symphonia` decodes it on the background executor
  and produces one normalized RMS point per second. Partial envelopes are streamed to the UI about
  every 150 ms, so the waveform fills in while the rest of the file is still being analysed.
- Progress bar: a custom seekable waveform rail — 2.5rem tall, a 2px primary/track line at the
  bottom, and 2px fully rounded waveform bars separated by 2px horizontal gaps with a 4px inset at
  the top and above the rail; the first and last bars are discarded. Bars start at full height and
  ease toward their analysed heights and span colours with per-bar, time-based out-expo
  smoothing, so partial analysis and seek/drag transitions do not jump; the unanalysed remainder
  stays at full height until its points arrive. A standard 2.5rem
  container above the rail holds the current time and total time as medium flat buttons, with
  large previous / play-pause / next controls centred between them. While dragging, the left
  button shows the pending time directly. The unplayed track uses the foreground at 10% opacity.
  Dragging previews the pending position in the warning colour and commits on release, mirroring
  the slider's non-immediate contract.
- Queue and settings pages: planned.

## Requirements

- Rust 1.100 or newer (edition 2024).
- Linux desktop development libraries required by GPUI's Wayland/X11 backends (for example
  `libxkbcommon`, `wayland-client`, `libX11`, and `fontconfig`).
- A GPU/driver stack supported by GPUI.
- `libmpv` and its development package, linked by Woocraft's `media` feature (for example
  `libmpv-dev` on Debian-based distributions or `mpv-libs-devel` on Fedora).

## Build and run

```bash
cargo run
```

Useful startup switches:

```bash
cargo run -- --no-sidebar
cargo run -- --no-sidebar --media /path/to/file.mp4
```

`--sidebar` and `--no-sidebar` choose the initial sidebar state; `--media <path>` (or one
positional path) loads through `MediaSession::load` before the first paint.

The window uses Woocraft's client-side decorations on Linux, so the root element is wrapped in
`window_border()` and the window options come from `TitleBar::window_options()`. The player uses the
composition video transport by default on Linux, which introduces three visual layers:

1. **Base** — the root view: the navigation sidebar and the player stage with its `PlayerView`.
2. **Native** — the mpv composition surface inside the player stage, above the base layer.
3. **Overlay** — chrome mounted through `ui::chrome` (gpui's deferred layer). The video stage
   mounts a same-sized overlay whose `Stack` layers the transport and future panels; the
   full-width title bar uses a higher deferred priority, so it always paints above the sidebar
   and that overlay.

Theme changes follow the system appearance. The window background uses the active theme; mpv's own
background is transparent, so it never paints over the rounded window corners.

## Audio analysis

The waveform envelope is produced by `symphonia` with its full codec/container set, plus
`symphonia-opus` for Opus in Ogg and Matroska/WebM. It is pure Rust with no system library.
Decoding one file once on the background executor and reducing it to RMS per second is
intentionally cheaper than a beat/onset stack (`aubio`) or a loudness meter (`ebur128`);
`ffmpeg-next` would add a system FFmpeg dependency for codecs this player does not need. If
analysis fails, playback continues and the waveform stays at its full-height placeholder.

Development checks:

```bash
cargo +nightly fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## Project layout

```text
.
├─ src/
│  ├─ main.rs        # application bootstrap
│  ├─ app.rs         # root view and layer composition
│  ├─ media/
│  │  ├─ music_track.rs # asynchronous one-point-per-second audio envelope
│  │  └─ session.rs     # player ownership and media domain state
│  ├─ library/
│  │  ├─ mod.rs     # library entity, scanning and playlist operations
│  │  ├─ scanner.rs # filesystem walk and metadata probing
│  │  └─ store.rs   # redb catalog schema
│  ├─ lyrics/
│  │  ├─ mod.rs           # request model and built-in registration
│  │  ├─ registry.rs      # dynamic priority-ordered provider registry
│  │  ├─ service.rs       # async fetch lifecycle and UI state
│  │  ├─ parser.rs        # LRC parsing and translation merging
│  │  └─ providers/       # local, embedded, and NetEase providers
│  ├─ theme.rs       # system appearance following
│  ├─ ui/
│  │  ├─ mod.rs            # layer model and chrome entry point
│  │  ├─ chrome.rs         # title bar
│  │  ├─ sidebar.rs        # collapsible navigation and playlists
│  │  ├─ player.rs         # responsive audio player page
│  │  ├─ stack.rs          # same-bounds video overlay stack
│  │  └─ music_progress.rs # custom seekable waveform progress bar
│  └─ i18n.rs        # application locale loading
├─ assets/
│  └─ icons/
│     └─ bitwave.svg # application icon
├─ locales/
│  ├─ en-US.toml
│  ├─ zh-CN.toml
│  ├─ zh-TW.toml
│  └─ ja-JP.toml
├─ Cargo.toml
├─ rustfmt.toml
└─ taplo.toml
```

`media` is the media domain: playback controls, media management, and the playback queue will be
sibling modules there, operating on `MediaSession`. All load triggers — the file picker, a future
drop target, a recent-files row, or a command-line argument — call `MediaSession::load` with a
`MediaSource`, which starts playback and waveform analysis together. Views consume that state;
they do not drive mpv directly. UI construction stays in `ui`, and root layer order stays in
`app`.

Application translations are kept in flat TOML tables and registered with Woocraft through
`load_locale`, so `woocraft::translate` resolves application keys and built-in component strings
through the same lookup.

## License

Copyright 2026 Reverier-Xu.

Licensed under the [GNU General Public License v2.0 only](LICENSE)
(`GPL-2.0-only`). See [LICENSE](LICENSE) for the full text.
