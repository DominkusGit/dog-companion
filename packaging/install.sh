#!/bin/sh
set -eu
cd "$(dirname "$0")"
data=${XDG_DATA_HOME:-"$HOME/.local/share"}
bin="$HOME/.local/bin/dog-companion"
install -Dm755 dog-companion "$bin"
install -Dm644 dog-companion.png "$data/icons/hicolor/96x96/apps/dog-companion.png"
mkdir -p "$data/applications"
cat > "$data/applications/dog-companion.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Dog Companion
Comment=Play with your pixel dog on Wayland
Exec="$bin"
Icon=dog-companion
Terminal=false
StartupNotify=false
Categories=Utility;
Keywords=Pet;Puppy;Wayland;
DESKTOP
