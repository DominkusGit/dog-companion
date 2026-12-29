# Dog Companion handoff

A Rust desktop pet for KDE Plasma Wayland. The dog starts near the lower-right corner and walks along the bottom edge. Left-click to pet it, drag to reposition it, or exit from the tray menu. The optional gravity setting makes the dog fall back to the bottom after a drop.

## Architecture

- `src/main.rs` runs the Wayland event loop and renders the dog and bubbles with layer shell and shared-memory buffers. It applies tray and settings changes while the app runs.
- `src/monitor.rs` samples CPU and RAM from `/proc` and polls MPRIS playback on a background thread. The dog dances during playback and can show the track title.
- `src/tray.rs` serves a KDE StatusNotifierItem and D-Bus menu on a background thread. The menu toggles CPU alerts, RAM alerts, the music bubble, and gravity, opens Settings, and exits.
- `src/settings.rs` loads and saves preferences and launches the embedded native Qt dialog in `src/settings.py`. The dialog shares the tray icon and edits alert toggles and thresholds, the music bubble, gravity, the sprite pack path, and Start at login.
- `src/sprites.rs` provides the bundled dog and loads custom PNG packs with `idle`, `dance`, `pet`, and optional `walk` directories, each numbered from `000.png`. See [README.md](README.md) for the pack format.

CPU and RAM alerts default to 85% and 90% after three consecutive one-second samples. They rearm below 75% and 80% respectively. Preferences live in `$XDG_CONFIG_HOME/dog-companion/settings`. Start at login uses `$XDG_CONFIG_HOME/autostart/dog-companion.desktop`. Both paths default to `~/.config` when `XDG_CONFIG_HOME` is unset.

## Run and verify

Build with Rust, a C toolchain, pkg-config, and D-Bus development files. The settings window also requires Python 3 and PySide6. Launch in a Plasma Wayland session with layer-shell support.

```sh
cargo run
cargo run -- --sprites /path/to/pack  # Override the saved pack for this launch
cargo build --release
./target/release/dog-companion

cargo fmt --check
cargo check
cargo clippy
cargo test
```
