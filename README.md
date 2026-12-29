> [!WARNING]
> # 100% vibecoded and made for fun
> This is a hobby project built with AI assistance. Expect bugs and rough edges.
>
> **Supported environment:** KDE Plasma on Wayland only. Other desktop environments and display sessions are untested.

# Dog Companion

<img src="packaging/dog-companion.png" alt="Dog Companion icon" width="96" align="right">

A pixel-art desktop dog based on my real dog. He patrols the bottom of your
screen, dances to your music, and naps when things get quiet. Built in Rust
for KDE Plasma on Wayland.

- **Pet him.** Left-click for a reaction or click a few times quickly for zoomies.
- **Move him.** Drag him anywhere. Turn on **Gravity** in the tray to drop or
  toss him and watch him bounce.
- **Climb windows.** On KWin, he climbs the active window on his monitor and
  stays on top while it’s active. Leave at least 130 logical pixels above the window.
  Drop his paws near its top edge to keep him there until you drag him away
  or switch windows. With gravity enabled, he can also land on it during a fall.
- **Play music.** He dances with MPRIS-compatible players and can show the
  song title when playback starts, resumes, or changes tracks.
- **Let him nap.** He settles down after about a minute without attention or music.
- **Keep an eye on resources.** Optional CPU and RAM alerts appear beside him.

## Build and run

You’ll need Rust, a C toolchain, `pkg-config`, and development files for Pango,
Cairo, GLib, and D-Bus. The D-Bus package is `dbus` on Arch Linux,
`libdbus-1-dev` on Debian or Ubuntu, or `dbus-devel` on Fedora. Run these
commands from the repository root in a Plasma Wayland session.

```sh
cargo build --release --locked
./target/release/dog-companion
```

Open **Dog Companion** in the system tray for settings or to exit. The graphical
settings window requires Python 3 and PySide6 (available as `pyside6` on Arch).

### Install on Arch Linux

On Arch Linux, run `./package.sh` as a regular user with `base-devel` and the
dependencies listed in `packaging/arch/PKGBUILD` installed. It builds and tests
the current checkout, then writes a native package to `target/` by default.
The package version comes from `Cargo.toml`. After changing it, run
`cargo check` to refresh `Cargo.lock`. Bump `pkgrel` in the PKGBUILD when
releasing an update at the same version.

```sh
./package.sh
sudo pacman -U target/dog-companion-0.2.0-1-x86_64.pkg.tar.zst
```

Launch **Dog Companion** from Plasma’s app menu. Bubble text uses installed fonts for Unicode glyphs.

## Customize your dog

Use **Settings…** in the tray to choose a sprite pack folder, adjust alert
thresholds, or toggle gravity. Clear the folder field to return to the bundled
dog. Settings are saved in `$XDG_CONFIG_HOME/dog-companion/settings` (usually
`~/.config/dog-companion/settings`).

A sprite pack needs `idle/`, `dance/`, and `pet/` directories with transparent
PNGs numbered consecutively from `000.png`. Use matching canvas dimensions.
Frames are fitted into a 96 × 96 logical-pixel box, centered horizontally,
aligned at the bottom, and played at 8 FPS. The pet animation plays once.
Optional right-facing `walk/` frames are mirrored for leftward movement.
Optional right-facing `climb/` frames play as the dog scales a window and
mirror for leftward climbs. By default, climbing rotates the walk cycle 90° upward.
Without `walk/`, the app uses the idle frames. Without `sleep/`, it uses the
bundled nap. An invalid pack falls back to the bundled dog and logs the path.

To try a pack for one launch, run
`./target/release/dog-companion --sprites /path/to/pack`.

## Development

```sh
cargo fmt --check
cargo clippy
cargo test
```

See [HANDOFF.md](HANDOFF.md) for project notes.
