#!/usr/bin/env bash
# Install the Monster Control Center (GUI + root D-Bus daemon) under /usr/local.
# Usage: sudo ./install.sh [--logo /path/to/monster-logo.png]
#
# The repo ships its own app icon. --logo installs your own copy of the
# Monster logo (not included, it's a trademark) for the titlebar and menu.
set -euo pipefail

LOGO=""
while [ $# -gt 0 ]; do
    case "$1" in
        --logo) LOGO=${2:?--logo needs a file}; shift 2 ;;
        *) echo "unknown option: $1"; exit 1 ;;
    esac
done
[ -z "$LOGO" ] || [ -f "$LOGO" ] || { echo "logo not found: $LOGO"; exit 1; }

HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
SHARE=/usr/local/share/monster-control-center
LIBEXEC=/usr/local/libexec/monster-control-center

[ "$(id -u)" -eq 0 ] || { echo "run with sudo"; exit 1; }
python3 -c "import dbus_next" 2>/dev/null || {
    echo "missing python3-dbus-next (sudo dnf install python3-dbus-next)"; exit 1; }

echo "==> Daemon"
install -Dm755 "$HERE/daemon/monster_abra_daemon.py" "$LIBEXEC/monster_abra_daemon.py"
install -Dm644 "$HERE/data/monster-control-center.service" /etc/systemd/system/monster-control-center.service
install -Dm644 "$HERE/data/com.snowy.MonsterControlCenter.conf" /etc/dbus-1/system.d/com.snowy.MonsterControlCenter.conf
install -Dm644 "$HERE/data/com.snowy.MonsterControlCenter.service" /usr/share/dbus-1/system-services/com.snowy.MonsterControlCenter.service

echo "==> GUI"
install -Dm644 "$HERE/gui/app.py" "$SHARE/gui/app.py"
install -Dm644 "$HERE/gui/style.css" "$SHARE/gui/style.css"
install -Dm644 "$HERE/assets/app-icon.png" "$SHARE/assets/app-icon.png"
if [ -n "$LOGO" ]; then
    install -Dm644 "$LOGO" "$SHARE/assets/monster-logo.png"
    ICON=$LOGO
else
    rm -f "$SHARE/assets/monster-logo.png"
    ICON=$HERE/assets/app-icon.png
fi
install -Dm644 "$ICON" /usr/local/share/icons/hicolor/256x256/apps/monster-control-center.png
install -Dm644 "$HERE/data/com.snowy.MonsterControlCenter.desktop" /usr/local/share/applications/com.snowy.MonsterControlCenter.desktop
cat > /usr/local/bin/monster-control-center <<WRAP
#!/usr/bin/bash
exec /usr/bin/python3 $SHARE/gui/app.py "\$@"
WRAP
chmod 755 /usr/local/bin/monster-control-center

echo "==> Reloading"
systemctl daemon-reload
systemctl reload dbus 2>/dev/null || systemctl reload dbus-broker 2>/dev/null || true
# The daemon owns the keyboard LED (including the Thermal effect), so it runs
# from boot and restores the saved brightness/colour/effect; restart it so the
# new version is live right away.
systemctl enable monster-control-center
systemctl restart monster-control-center
gtk-update-icon-cache -q /usr/local/share/icons/hicolor 2>/dev/null || true
update-desktop-database -q /usr/local/share/applications 2>/dev/null || true

echo "==> Done. Start it from the app menu or run: monster-control-center"
