# Bit Wave

A cross-platform audio and video player built with [GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui)
and [Woocraft](https://github.com/Reverier-Xu/woocraft).

Bit Wave aims to be a fast, native desktop player: a clean media library, a responsive now-playing
page with synchronized lyrics, and hardware-accelerated video through mpv.

## Status

Early development. The pieces below work end to end.

- **Shell**: Woocraft's client-side frame split into a collapsible `16rem` sidebar and a player
  column. A full-width title bar overlays both. The sidebar slides closed over 180 ms; the title-bar
  toggle, the title menu, or `Ctrl+B` brings it back.
- **Sidebar**: a Media Library entry, a Playlists section backed by the redb catalog, and a
  now-playing row whose cover and text rows switch back to the Player page. New playlists open a
  naming dialog; playlist creation is persisted, while the selected playlist is per-session.
- **Catalog**: redb stores tracks, scan roots, and ordered playlist entries. The scanner walks a
  root, reuses catalog rows whose size and mtime did not change, and probes only new or changed
  files. Rescanning prunes rows only after a complete directory walk. The Library page adds and
  rescans folders and shows scan progress.
- **Library page**: albums as artwork cards with hover play buttons, and every track as a dense
  list. The view toggle switches between the album grid and the song list; the search box filters
  titles, artists, albums, and paths. Opening an album swaps the grid for a cover hero, its
  metadata, play / shuffle / add-to-playlist actions, and the album's tracks. Right-clicking a
  song row or an album card opens the shared media menu: play, shuffle (albums), play next, add to
  queue, add to an existing or a new playlist, and remove from the open playlist.
- **Artwork**: the scanner reads the cover while it already has the container open and stores the
  encoded bytes in the catalog, keyed by album (or by file for untagged tracks). Embedded artwork
  covers FLAC, MP3/ID3v2, MP4/M4A, Ogg/Vorbis/Opus, APE tags, and Matroska/WebM attachments; a
  front-cover sidecar (`cover.jpg`, `folder.png`, `AlbumArt.jpg`, or the album folder's own name)
  is used when the file has none, including one parent folder for multi-disc releases. JPEG, PNG,
  WebP, BMP, GIF, and TIFF decode through `image`; the decoded covers are a bounded render cache,
  so pages never reopen media files. Albums without any artwork get a deterministic generated
  tile instead of a blank placeholder.
- **Playlist page**: a cover mosaic built from up to four albums, the playlist's name and running
  time, and play / shuffle / add / rename / delete actions. The add menu offers songs from the
  catalog through a searchable, multi-select library picker, or media files probed and indexed on
  import. Tracks render as the same rows as the library, with the row context menu carrying the
  remove action and the current track highlighted. Deleting a playlist asks for confirmation
  before it cascades.
- **Queue**: the session keeps an ordered queue independent of mpv's playlist. Play next inserts
  right after the playing entry and add to queue appends; a file opened on its own is already a
  one-entry queue, so extending playback never replaces what is already playing. The queue button in the
  transport raises a full-width drawer: the transport climbs to meet the title bar, the two
  gradient washes turn solid and merge into one surface, and the queue page fills the area directly
  below the progress rail. The queue page reuses the library's track rows, covers, and context menu;
  activating a row jumps within the existing queue instead of replacing it, and the row menu can
  remove an entry by queue position. The drawer is a page stack, so the player settings page lives
  there too.
- **Volume**: the transport's speaker button draws a 2px level line while hovered; the wheel nudges
  the volume in large steps and a click expands the button into a draggable slider. Clicking
  anywhere else, including any other transport control, folds it back to the button.
- **Player**: a responsive cover + metadata + lyrics composition. Cover size, lyric type size, and
  gutters derive from the available rems; wide windows use two columns and narrow windows stack the
  cover above the lyrics. Cover, metadata, and lyric state follow mpv's reports.
- **Lyrics**: a dynamically registered provider registry ordered by priority. Built-in providers
  resolve sidecar `.lrc` files (UTF-8/UTF-16/GB18030), embedded metadata tags, and the NetEase Cloud
  Music API; file and network work is asynchronous. The UI has explicit loading, empty, failed,
  and ready states, so a provider outage is not reported as "no lyrics".
- **Waveform**: `symphonia` decodes the file once on the background executor and reduces it to one
  normalized RMS point per second. Partial envelopes stream to the UI about every 150 ms, so the
  waveform fills in while the rest of the file is still being analysed. Loading another file cancels
  the running decode at its next report. If analysis fails, playback continues and the waveform
  stays at its full-height placeholder.
- **Transport**: a custom seekable waveform rail with queue, previous, play-pause, playback mode,
  next, volume, and settings controls, plus a left time label that follows the drag preview.
  Dragging shows the pending position in the warning colour and commits on release.
- **Playback modes**: the mode button cycles through sequential loop, shuffle, single-track repeat,
  and reverse loop. End of file follows the mode, while manual previous / next use the mode's
  direction; single-repeat's manual buttons behave like sequential. Switching modes never reloads
  the current media.
- **Player settings**: a drawer page sharing the queue's header, split into audio and video
  sections with no card chrome. Each section has an information line (track, codec, sample rate,
  resolution, frame rate) and an aligned control area. Audio: track selection, volume with ticks,
  speed, balance, and audio delay. Video: subtitle track selection, brightness, contrast,
  saturation, gamma, hue, zoom, and subtitle delay / scale / position. Sliders with signed ranges
  fill from the centre, and every value writes straight to mpv without disturbing playback.
- **Video**: the player column owns the mpv composition surface. Album art and cover video are
  disabled (`audio-display=no`, `cover-art-auto=no`), so audio keeps the transparent idle surface
  and only real video tracks play. mpv's background is transparent, so the window background and
  its rounded corners show through the letterbox.
- **Video chrome**: while a video plays, the transport and title bar sit on a background wash that
  fades out past the component. After five seconds without pointer or playback activity the pointer
  chrome and the wash hide, leaving only the progress rail; the title bar hides only while the
  sidebar is collapsed. Pointer movement, hovering either chrome area, pause, end, or any non-video
  state restores them. The pointer hides with the chrome and comes back as soon as the mouse moves.
- **Theme**: follows the system light/dark appearance at startup and when it changes; the title bar
  also offers a manual toggle.
- **Title bar**: application icon and title at the far left, a sidebar toggle, a title menu with
  **Open Media**, **Toggle Sidebar**, and **Quit**, a language menu over the shipped locales, and a
  theme toggle.
- **Keyboard**: `Ctrl+B` toggles the sidebar, `Ctrl+Q` quits, `Space` plays or pauses,
  `Ctrl+Left` / `Ctrl+Right` goes to the previous or next track, `Ctrl+U` opens the queue,
  `Ctrl+M` cycles the playback mode, and `Ctrl+,` opens player settings. Transport shortcuts
  stay out of the way while a text field has focus, so typing a space never toggles playback.
- **Planned**: playlist reordering and general application settings.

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
positional path) loads before the first paint.

## Layers

Woocraft's client-side decorations wrap the root element in `window_border()`, and the window
options come from `TitleBar::window_options()`. The player uses the composition video transport on
Linux, which introduces three visual layers:

1. **Base** — the root view: the navigation sidebar and the player stage with its `PlayerView`.
   While mpv is idle the stage paints the themed window background.
2. **Native** — the mpv composition surface inside the player stage, above the base layer.
3. **Overlay** — chrome mounted through `ui::chrome` (gpui's deferred layer). The stage mounts a
   same-sized `Stack` whose children are the pointer-activity catcher, the page surface, and the
   transport; the full-width title bar uses a higher deferred priority, so it always paints above
   the sidebar and that stack.

Anything that must stay visible while video plays has to live on the overlay layer; a base-layer
sibling would be covered by the video.

## Audio analysis

The waveform envelope is produced by `symphonia` with its full codec/container set, plus
`symphonia-opus` for Opus in Ogg and Matroska/WebM. It is pure Rust with no system library.
Decoding one file once on the background executor and reducing it to RMS per second is
intentionally cheaper than a beat/onset stack (`aubio`) or a loudness meter (`ebur128`);
`ffmpeg-next` would add a system FFmpeg dependency for codecs this player does not need.

## Development checks

```bash
cargo +nightly fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## Project layout

```text
.
├─ src/
│  ├─ main.rs        # application bootstrap and startup switches
│  ├─ app.rs         # root view: routing, chrome state, layer composition
│  ├─ probe.rs       # media truth source: extensions, container, tags, cover bytes
│  ├─ assets.rs      # embedded assets and the application icon key
│  ├─ actions.rs     # shared application actions
│  ├─ i18n.rs        # embedded locale tables
│  ├─ media/
│  │  ├─ mod.rs          # MediaSession, playback snapshot, metadata formatting
│  │  ├─ session.rs      # player ownership, loading, cancellable analysis
│  │  ├─ envelope.rs     # one-point-per-second RMS envelope
│  │  └─ artwork.rs      # embedded cover bytes to a gpui image
│  ├─ library/
│  │  ├─ mod.rs      # library entity, scanning and playlist operations
│  │  ├─ scanner.rs  # filesystem walk and metadata probing
│  │  └─ store.rs    # redb catalog schema
│  ├─ lyrics/
│  │  ├─ mod.rs           # request model and built-in registration
│  │  ├─ registry.rs      # priority-ordered provider registry
│  │  ├─ service.rs       # async fetch lifecycle and UI state
│  │  ├─ parser.rs        # LRC parsing and translation merging
│  │  └─ providers/       # local, embedded, and NetEase providers
│  └─ ui/
│     ├─ mod.rs            # layer model, geometry, chrome entry point
│     ├─ chrome.rs         # title bar and chrome auto-hide state
│     ├─ sidebar.rs        # collapsible navigation and playlists
│     ├─ player.rs         # responsive audio player page and lyrics panel
│     ├─ playlist_dialog.rs# playlist naming modal
│     ├─ stack.rs          # same-bounds overlay stack
│     ├─ gradient.rs       # eased chrome washes
│     └─ music_progress.rs # seekable waveform progress bar
├─ assets/icons/bitwave.svg
├─ locales/{en-US,zh-CN,zh-TW,ja-JP}.toml
├─ Cargo.toml
├─ rustfmt.toml
└─ taplo.toml
```

## Architecture rules

- **One media truth source.** `probe.rs` owns the playable extension list, container opening, and
  tag/duration/cover reading. The file picker and the scanner both use it, so a file the catalog
  indexes is a file the player can open.
- **Every load goes through `MediaSession::load`.** It starts playback and analysis together, so a
  new trigger — the file picker, a future drop target, a command-line argument — cannot skip the
  envelope by mistake. Views consume `MediaSession::snapshot` and its commands; they never drive mpv
  directly.
- **Domain code does not render.** `media`, `library`, and `lyrics` hold state and policy; `ui`
  builds elements; `app` owns the root layer order and routing.
- **Single sources for shared constants.** Geometry, the shipped locale list, and the application
  icon key each live in one place and are derived everywhere else.

Application translations are kept in flat TOML tables and registered with Woocraft through
`load_locale`, so `woocraft::translate` resolves application keys and built-in component strings
through the same lookup.

## License

Copyright 2026 Reverier-Xu.

Licensed under the [GNU General Public License v2.0 only](LICENSE)
(`GPL-2.0-only`). See [LICENSE](LICENSE) for the full text.
