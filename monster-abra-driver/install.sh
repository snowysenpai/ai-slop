#!/usr/bin/env bash
# Install the monster_abra driver for the running kernel and for every future
# kernel (via a kernel-install plugin), then reload it.
# Usage: sudo ./install.sh
#
# Signing uses the Fedora akmods key by default. Override with:
#   sudo SIGN_KEY=/path/key.priv SIGN_CERT=/path/cert.der ./install.sh
set -euo pipefail

HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
KVER=$(uname -r)
PLUGIN=/etc/kernel/install.d/90-monster-abra.install
DEST=/lib/modules/$KVER/extra/monster-abra

[ "$(id -u)" -eq 0 ] || { echo "run with sudo"; exit 1; }

echo "==> Installing sources and kernel-install plugin"
install -Dm644 "$HERE/monster_abra.c" /usr/src/monster-abra/monster_abra.c
install -Dm644 "$HERE/Makefile" /usr/src/monster-abra/Makefile
install -Dm755 "$HERE/90-monster-abra.install" "$PLUGIN"

echo "==> Building for $KVER"
# Keep a backup of the first module we replace
[ -e "$DEST/monster_abra.ko.xz" ] && cp -n "$DEST/monster_abra.ko.xz" "$DEST/monster_abra.ko.xz.bak"
"$PLUGIN" add "$KVER"
[ -e "$DEST/monster_abra.ko.xz" ] || { echo "build failed, see above"; exit 1; }

echo "==> Reloading"
# thermal-kbd writes the keyboard LED; pause it while the driver reloads,
# but only bring it back if it was running before.
thermal_was_active=$(systemctl is-active thermal-kbd 2>/dev/null || true)
systemctl stop thermal-kbd 2>/dev/null || true
modprobe -r monster_abra 2>/dev/null || true
modprobe monster_abra
# UPower and tuned-ppd only look for the LED / platform_profile at startup
systemctl try-restart upower 2>/dev/null || true
systemctl try-restart tuned-ppd 2>/dev/null || true
[ "$thermal_was_active" = active ] && systemctl start thermal-kbd 2>/dev/null || true
# A freshly loaded driver starts with keyboard brightness 0; the control
# center daemon restores the saved keyboard state.
systemctl try-restart monster-control-center 2>/dev/null || true

echo "==> Done: $(modinfo -F parm monster_abra)"
echo "    Future kernels are handled by $PLUGIN"
exit 0
