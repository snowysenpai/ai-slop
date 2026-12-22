#!/bin/bash
# Builds and installs Task Manager for the current user. No root needed.
#   ./install.sh            install
#   ./install.sh --remove   uninstall (settings and app history stay)
set -euo pipefail
cd "$(dirname "$(readlink -f "$0")")"

id=org.snowytr.TaskManagerUbuntu
data="${XDG_DATA_HOME:-$HOME/.local/share}"
bin="$HOME/.local/bin/task-manager-ubuntu"
desktop="$data/applications/$id.desktop"
icon="$data/icons/hicolor/scalable/apps/$id.svg"

if [[ "${1:-}" == --remove ]]; then
    rm -f "$bin" "$desktop" "$icon"
    echo "Removed. Settings: ~/.config/task-manager-ubuntu, app history: ~/.local/share/task-manager-ubuntu"
    exit
fi

cargo build --release
install -Dm755 target/release/task-manager-ubuntu "$bin"
install -Dm644 "data/$id.svg" "$icon"
install -Dm644 "data/$id.desktop" "$desktop"
# The menu may not have ~/.local/bin in its PATH.
sed -i "s|^Exec=.*|Exec=\"$bin\"|" "$desktop"
update-desktop-database "$data/applications" 2>/dev/null || true
gtk-update-icon-cache -qtf "$data/icons/hicolor" 2>/dev/null || true
# A running KDE panel keeps its old icon list, and shows "?" for the new icon, until it is told to look again.
dbus-send --session --type=signal /KIconLoader org.kde.KIconLoader.iconChanged int32:0 2>/dev/null || true
echo "Installed. Start it from the menu (Task Manager / Görev Yöneticisi) or with: task-manager-ubuntu"
