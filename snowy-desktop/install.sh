#!/bin/bash
# Builds the desktop and installs it for this user. Only the entry on the login screen needs root.
#   ./install.sh            install, or install again after a change
#   ./install.sh --update   get the newest version with git first
#   ./install.sh --remove   uninstall; settings, pinned clipboard entries and screenshots stay
set -euo pipefail
cd "$(dirname "$(readlink -f "$0")")"

bin="$HOME/.local/bin"
data="${XDG_DATA_HOME:-$HOME/.local/share}"
config="${XDG_CONFIG_HOME:-$HOME/.config}"
units="$config/systemd/user"
apps="$data/applications"
portals="$config/xdg-desktop-portal"
service=org.freedesktop.impl.portal.desktop.snowy.service
entry=/usr/share/wayland-sessions/snowy.desktop
login=/usr/local/libexec/snowy

refresh() {
    systemctl --user daemon-reload || true
    busctl --user call org.freedesktop.DBus / org.freedesktop.DBus ReloadConfig >/dev/null || true
    ! command -v update-desktop-database >/dev/null || update-desktop-database -q "$apps" || true
}

remove() {
    if [[ "${XDG_CURRENT_DESKTOP:-}" == Snowy* ]]; then
        echo "Snowy is running. Sign out, sign in to another desktop, and run this there." >&2
        exit 1
    fi
    # Without the programs of this folder the login screen still works, since it has its own, but nobody would expect it.
    if [ -d "$login" ]; then
        echo "Snowy is also the login screen. First run: sudo snowy-login --remove" >&2
        exit 1
    fi
    for name in compositor shell lock consent explorer settings theme terminal session; do
        rm -f "$bin/snowy-$name"
    done
    rm -f "$units/snowy-session.target" "$apps"/org.snowytr.Snowy{Explorer,Settings,Terminal}.desktop
    rm -f "$data/dbus-1/services/$service" "$data/xdg-desktop-portal/portals/snowy.portal" "$portals/snowy-portals.conf"
    # Drawn anew at every sign-in.
    rm -rf "$data/icons/Snowy" "$data/themes/Snowy" "$data/snowy/dconf"
    refresh
    echo "Removed. Still there: your settings in $config/snowy, pinned clipboard entries in $data/snowy, the log in ~/.local/state/snowy."
    [ ! -e "$entry" ] || printf 'To take it off the login screen, run:\n  sudo rm %s\n' "$entry"
}

# Says what is missing to build it, all at once.
check() {
    local missing=() library
    if ! command -v cargo >/dev/null; then
        echo "Rust is missing: install cargo with the package manager, or from https://rustup.rs" >&2
        exit 1
    fi
    for library in gtk4 gtk4-layer-shell-0 wayland-server xkbcommon libudev libinput gbm libdrm libseat libdisplay-info egl; do
        pkg-config --exists "$library" || missing+=("$library")
    done
    [ ${#missing[@]} = 0 ] && return
    echo "These libraries are missing, with what is needed to build against them: ${missing[*]}" >&2
    if command -v dnf >/dev/null; then
        printf 'To install them, run:\n  sudo dnf install' >&2
        printf " 'pkgconfig(%s)'" "${missing[@]}" >&2
        echo >&2
    else
        echo "The names are those of pkg-config. The packages often end in -dev." >&2
    fi
    exit 1
}

case "${1:-}" in
    --remove) remove; exit ;;
    --update) git pull --ff-only; exec ./install.sh ;;
    "") ;;
    *) sed -n '2,5s/^# *//p' install.sh; exit 1 ;;
esac

command -v pkg-config >/dev/null || { echo "pkg-config is missing." >&2; exit 1; }
check
programs=(compositor shell lock consent explorer settings theme)
if pkg-config --exists vte-2.91-gtk4; then
    programs+=(terminal)
else
    echo "Without vte291-gtk4-devel the terminal is left out."
fi
cargo build --release "${programs[@]/#/--package=snowy-}"
mkdir -p "$bin" "$units" "$apps"
# Replaced rather than overwritten, so a running session keeps its files.
for file in "${programs[@]/#/target/release/snowy-}" data/snowy-session; do
    install -m 755 "$file" "$bin/.$(basename "$file").new"
    mv -f "$bin/.$(basename "$file").new" "$bin/$(basename "$file")"
done
install -m 644 data/snowy-session.target "$units/"
for file in data/org.snowytr.*.desktop.in; do
    program=$(sed -n 's|^Exec=@BIN@/\([^ ]*\).*|\1|p' "$file")
    [ -x "$bin/$program" ] || continue
    sed "s|@BIN@|$bin|" "$file" > "$apps/$(basename "$file" .in)"
done
# Programs that ask the system for a file get the window of the Explorer.
mkdir -p "$data/dbus-1/services" "$data/xdg-desktop-portal/portals" "$portals"
sed "s|@BIN@|$bin|" "data/$service.in" > "$data/dbus-1/services/$service"
install -m 644 data/snowy.portal "$data/xdg-desktop-portal/portals/"
install -m 644 data/snowy-portals.conf "$portals/"
refresh
sed "s|@BIN@|$bin|" data/snowy.desktop.in > target/snowy.desktop

echo "Installed to $bin."
command -v xwayland-satellite >/dev/null || echo "Without xwayland-satellite, programs that only know X11 do not start."
if [ -d "$login" ] && ! cmp -s target/release/snowy-lock "$login/snowy-lock"; then
    echo "The login screen has copies of its own. To update them, run: sudo ./install-login.sh"
fi
if cmp -s target/snowy.desktop "$entry"; then
    echo "Sign out and choose Snowy on the login screen."
else
    echo "To add it to the login screen, run:"
    echo "  sudo install -m 644 '$PWD/target/snowy.desktop' $entry"
fi
