# Dog Companion maintainer handoff

Dog Companion is a Rust desktop pet for **KDE Plasma on Wayland**. Other desktops and display sessions are untested. The project is a hobby app. [README.md](README.md) is the user-facing guide. This file describes the runtime contracts and where to make changes.

## Start here

| File | Responsibility |
| --- | --- |
| `src/main.rs` | CLI, Wayland setup and dispatch, movement and physics, animation selection, drawing, and runtime settings |
| `src/sprites.rs` | Bundled pixel art, tray portrait, custom PNG decoding, and animation frame layout |
| `src/reactions.rs` | Render-time pose transforms, transition blending, impact and music effects, and particles |
| `src/clicks.rs` | Click timing, weighted reactions, combos, and per-reaction visuals |
| `src/monitor.rs` | MPRIS playback polling, Linux resource sampling, and alert state |
| `src/tray.rs` | KDE StatusNotifierItem and D-Bus menu, including actions and checkmarks |
| `src/settings.rs` and `src/settings.py` | Preferences, Rust-to-Qt dialog protocol, sprite validation, and autostart |
| `packaging/arch/PKGBUILD` | Native Arch x86_64 package built from a checksum-pinned GitHub source archive |
| `package.sh` and `packaging/install.sh` | Legacy Linux archive and per-user installer |

## Process and event loop

- `main` loads settings, resolves any `--sprites DIRECTORY` override, and loads the sprite pack. Invalid settings fall back to defaults. An invalid pack logs its error and falls back to bundled art. `--validate-sprites DIRECTORY` validates and exits without connecting to Wayland. The Qt dialog invokes this mode.
- `run` owns the Wayland event queue, authoritative settings, the pack, movement, and rendering state. It dispatches Wayland events, consumes tray actions and playback updates, collects completed Settings dialog results, advances physics, samples resource usage, and draws as needed.
- The tray and MPRIS polling each run on a background thread, communicating with the main loop through channels. CPU/RAM sampling runs in the main loop once per second. The Qt Settings dialog runs in a child process.
- The loop flushes Wayland requests and polls the Wayland socket until the next deadline. Flight steps are scheduled at roughly 16 ms. Active visual effects redraw at 32 ms, walking at 62 ms, and ordinary frames at 125 ms. The loop limits outstanding animation buffers to three. Avoid unconditional redraws or blocking D-Bus calls in the main loop.

## Wayland surface and input

- The compositor selects an output for an all-edges-anchored, transparent parent layer surface on the `Top` layer. The parent uses exclusive zone **0** and requests no keyboard input. This lets Plasma reserve panel space and configure a smaller usable area, including if its panel starts after the dog. Using zone `-1` makes the dog ignore panel reservations.
- The dog and its effects are drawn on a small synchronized child subsurface. The parent stays fixed, so pointer coordinates stay in one space while the child moves. The child has an empty input region. Each redraw builds a sparse parent input region from visible dog pixels, with alpha at least 64. Transparent areas, bubbles, and particles pass clicks through.
- The configure handler acknowledges layer-shell configure events and updates logical bounds from the configured size. A grounded dog follows the new floor. The next draw updates the parent buffer and child position together. The floor is `usable_height - HEIGHT`, clamped to zero. The startup margin is horizontal only. Keep the sprite baseline aligned with the canvas bottom to avoid a visible gap above the panel.
- `Surface::resize_parent` stretches one transparent pixel through `wp_viewporter` when available, or uses a full-size transparent backing buffer. `Surface::draw` composites straight RGBA pixels, premultiplies into native-endian Wayland ARGB8888, and attaches a memory-backed shared-memory buffer. The buffer release callback destroys the buffer and releases the animation slot.
- Rendering uses logical coordinates. Fractional scale is in units of 120 and uses a viewport destination with buffer scale 1. Integer output scale is the fallback. Preserve logical positions and hit regions when changing buffer scaling.

## Movement and reaction priority

- `Movement` owns the displayed position, bounds, facing, drag state, and optional continuous `Flight`. Walking is allowed only on the floor, with space to move and no drag or flight. It steps two logical pixels and reverses at the horizontal bounds. The sprite flip follows its movement direction.
- A left press records the pointer-to-dog offset and interrupts any flight. Motion over four logical pixels becomes a drag. A release without a drag can register a pet. Other buttons do not move or exit the dog. Exit is a tray action.
- A throw uses the recent pointer velocity from Wayland event timestamps, allowing for timestamp wrap. Samples or releases more than 100 ms apart discard momentum. Launch speed is capped at 2,400 logical pixels per second. Gravity must be enabled to start flight. Switching it on with the dog raised starts a drop immediately unless it is being dragged.
- Flight integrates in steps of at most 1/240 second and caps catch-up at 100 ms. Gravity is 1,400 logical pixels per second squared. The side walls and floor reflect velocity with coefficients of 0.65 and 0.44 respectively. The ceiling clamps upward motion. Air drag and stronger ground friction slow horizontal movement. The flight ends once it has settled on the floor. A throw at or above the hard-throw threshold or with at least three bounces can trigger landing dizziness.
- `State::animation` selects in this order: drag/flight using an idle base sprite, active pet reaction, pause or landing-dizzy idle pose, dance during playback, sleep after roughly 60 seconds of inactivity, then walk or idle. Movement and playback reset inactivity. Walking by itself does not. A click on a sleeping dog uses the wake reaction recorded at press time.
- `Clicks` uses weighted hearts, wiggle, wag, and bark reactions for ordinary clicks. Clicks within 360 ms form a combo. Clicks three through six trigger zoomies, click seven triggers dizziness, and later clicks in the burst leave that reaction alone. Reaction visuals describe lift, shake, stretch, temporary flip, bubble, and particles.

## Sprites and rendering effects

- A `Pack` is five frame lists indexed by `IDLE`, `DANCE`, `PET`, `WALK`, and `SLEEP`. Frames are 96 × 96 straight RGBA. The 144 × 130 child canvas leaves room for bubbles and effects. `DOG_X` and `DOG_Y` place the sprite box at the lower right.
- Bundled art is procedural pixel art. `DogArt` draws on a two-pixel grid, with some details at single-pixel resolution. The head, ears, coat markings, brown eyes, and collar are shared by several poses. `walking_legs` phases the legs to keep a paw planted as the dog walks. Bundled cycles use a common authored baseline at row 92, then shift the entire cycle down by four pixels. Keep authored jump heights relative to that baseline.
- Custom packs require consecutive numbered transparent PNGs from `000.png` in `idle/`, `dance/`, and `pet/`. Missing `walk/` uses the custom idle frames. Missing `sleep/` uses the bundled nap. A directory that exists but has invalid or missing frames reports an error. Decoding bounds memory use and fits frames into the box while preserving aspect ratio, centering horizontally and aligning to the bottom. Consistent canvas sizes and trim across frames help feet stay in place.
- `Pose` applies flip, scale around the floor, lift, lean, and shake to sprite pixels. `DogFrames` keeps the current output and can blend from a snapshot for 220 ms on wake, dance transitions, and landing. `Impact` drives landing squash, fast-fall stretch, dust, and up to 2.5 seconds of landing dizziness. Keep effects separate from the source frames so custom packs continue to work.
- Bubble priority is resource alert, click text, short music reaction, song title, then sleep. `draw_bubble` uses bitmap text and scrolls overlong labels. `Pose::draw_cues` adds hearts, sparkles, dust, sweat, and stars separately. The tray portrait is drawn by `sprites::portrait` and sent as a StatusNotifier pixmap, separate from the packaged app-menu PNG.

## Media and resource monitoring

- The MPRIS worker polls about every two seconds. It lists and sorts player names, checks `PlaybackStatus`, and uses the first nonblank `xesam:title` it finds on a playing player. It reports only changed snapshots and reconnects when the session bus drops. The worker bounds individual calls and the overall polling pass, so a player that fails to respond cannot stall the animation.
- The main loop starts a five-second title window when playback starts, resumes, or supplies a different nonempty title. A title change also triggers a short note and hop. A transition from playing to paused triggers a brief question bubble. The **Music bubble** toggle gates the title display. Playback still drives dance, wake, and short music reactions.
- CPU usage is calculated from deltas of aggregate Linux `/proc/stat` counters, counting idle and I/O wait as idle. RAM usage is calculated from `MemTotal` and `MemAvailable` in `/proc/meminfo`. The first CPU sample establishes a baseline.
- Defaults are CPU high/rearm 85/75 and RAM 90/80. Three consecutive samples at or above the high threshold trigger a five-second alert. A sample below the low threshold rearms the alert. Sweat renders while a triggered resource is still at or above its high threshold. Changing an alert's configuration resets that alert's state.

## Tray, settings, and autostart

- `tray::serve` exports `/StatusNotifierItem` and `/MenuBar` on the session bus. It tracks the owner of the StatusNotifier watcher and re-registers after Plasma or its tray restarts. The menu exposes CPU alerts, RAM alerts, Music bubble, Gravity, Settings, and Exit. Keep menu item IDs, the action mapping, and the four checkmark positions in sync.
- The live tray sends `IconPixmap` as A-R-G-B bytes and leaves `IconName` empty so Plasma uses the portrait. The `animal-dog` theme name is still used for the Settings dialog and autostart entry. The installed app launcher uses `dog-companion.png`.
- Settings default to resource alerts and music titles enabled, gravity disabled, and bundled sprites. Rust writes preferences atomically to `$XDG_CONFIG_HOME/dog-companion/settings` or `~/.config/dog-companion/settings`. The first line holds CPU enabled/high/low, RAM enabled/high/low, music enabled, and gravity enabled. The remaining bytes are the optional Unix sprite path. Preserve the byte-oriented path and older headers that omit gravity.
- `Settings::open` embeds and starts `settings.py` through `python3 -c`. Keep Python arguments and the stdout protocol aligned with Rust. On Save, the dialog returns one settings record. Cancel produces no record. `SettingsDialog` tracks one child and the opening snapshot. The main loop applies only dialog-changed toggles so concurrent tray edits survive. A successful save updates the running app and tray without restarting.
- CLI sprite overrides apply to the current process. The saved pack path is tracked separately so changing an unrelated toggle does not accidentally save the override. A valid pack selected in Settings replaces the active pack and saved path.
- **Start at login** is stored separately as `$XDG_CONFIG_HOME/autostart/dog-companion.desktop` or `~/.config/autostart/dog-companion.desktop`. Python writes the entry atomically using the path of the currently running executable. After switching install methods, toggle this setting off and on from the packaged app if the old entry still references a removed executable.

## Build, test, and troubleshoot

Install Rust with edition 2024 support, a C toolchain, pkg-config, and D-Bus, Pango, Cairo, and GLib development files. Bubble text uses installed fonts for Unicode glyphs. The Settings dialog needs Python 3 and PySide6.

```sh
cargo fmt --check
cargo clippy
cargo test
cargo build --release --locked
cargo run -- --validate-sprites /path/to/pack
cargo run
```

Unit tests exercise floor changes, physics and facing, click combos, animation priority, effect blending, long titles, sprite packs, settings parsing, and resource alerts. They do not require a compositor. For integration checks, use a real Plasma Wayland session and verify:

1. Doggie stands on the panel edge at startup and follows panel size changes. Check integer and fractional display scaling when modifying rendering.
2. Transparent space passes clicks through. Left click pets the dog, drag preserves the grab point, and right click leaves the process running.
3. Drop and throw the dog, turn gravity on while the dog is raised, and verify rebounds, facing changes, and landing reactions.
4. Test playback, track changes, pause/resume, timeout of the title bubble, sleep, and waking.
5. Check tray actions, the graphical dialog, valid and invalid packs, and persistence across restarts. Confirm which executable is running if a change seems missing.

## Packaging and updates

- The public repo is [DominkusGit/dog-companion](https://github.com/DominkusGit/dog-companion). Check the destination branch and current head before publishing. Some local workspace copies are separate from GitHub history. Preserve the upstream README and MIT license.
- From the GitHub checkout, run `makepkg -si` in `packaging/arch` as a regular user with Arch's `base-devel` installed. Use plain `makepkg` to build without installing. The package can also be installed or upgraded with `sudo pacman -U ./dog-companion-<version>-<release>-x86_64.pkg.tar.zst`.
- The Arch recipe fetches Cargo dependencies with `--locked`, then builds and tests with `--frozen`. Runtime dependencies include Cairo, D-Bus, GLib, glibc, libgcc, Pango, PySide6, and DejaVu fonts. The package installs `/usr/bin/dog-companion`, a desktop entry, the app icon, and the MIT license. Keep system installation inside the package and leave user settings outside it.
- Changing Rust or Python source in a checkout does not change the pinned Arch build. Publish the source commit first or make it available in the GitHub repository, update `_commit` and the archive SHA-256, and bump `pkgrel` for packaging changes within the same `pkgver`. The archive filename includes the commit to avoid reusing stale downloads. Rebuild, confirm the package file list and dependency metadata, and keep the README filename example current. The archive used by the recipe must contain `LICENSE`.
- The legacy `./package.sh` produces an archive under `target/` by default. Its installer copies the binary to `~/.local/bin` and the desktop entry and icon under `$XDG_DATA_HOME` or `~/.local/share`. When migrating to pacman, stale per-user launchers and binaries can shadow the packaged ones. Verify the system install before removing old files, preserve configuration, and refresh Plasma's application cache if needed.
