#!/usr/bin/env bash
# Build, sign (if a key is available), install and reload the monster_abra driver.
# Usage: sudo ./install.sh
#
# Signing uses the akmods key by default (Fedora). Override with:
#   sudo SIGN_KEY=/path/key.priv SIGN_CERT=/path/cert.der ./install.sh
set -euo pipefail

SRC=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
KVER=$(uname -r)
DEST=/lib/modules/$KVER/extra/monster-abra
KEY=${SIGN_KEY:-/etc/pki/akmods/private/private_key.priv}
CERT=${SIGN_CERT:-/etc/pki/akmods/certs/public_key.der}
SIGN=/usr/src/kernels/$KVER/scripts/sign-file
[ -x "$SIGN" ] || SIGN=/lib/modules/$KVER/build/scripts/sign-file

[ "$(id -u)" -eq 0 ] || { echo "run with sudo"; exit 1; }
BUILD_USER=${SUDO_USER:-root}

echo "==> Building"
rm -f "$SRC/monster_abra.ko"   # a root-owned leftover would block the user build
sudo -u "$BUILD_USER" make -C "/lib/modules/$KVER/build" M="$SRC" modules >/dev/null

echo "==> Signing"
# Strip debug info BEFORE signing (stripping afterwards breaks the signature)
strip --strip-debug "$SRC/monster_abra.ko"
if [ -r "$KEY" ] && [ -r "$CERT" ]; then
    "$SIGN" sha256 "$KEY" "$CERT" "$SRC/monster_abra.ko"
else
    echo "    no signing key found, skipping (module won't load with Secure Boot on)"
fi

echo "==> Installing"
mkdir -p "$DEST"
# Keep a backup of the first module we replace
[ -e "$DEST/monster_abra.ko.xz" ] && cp -n "$DEST/monster_abra.ko.xz" "$DEST/monster_abra.ko.xz.bak"
# The in-kernel xz decompressor only accepts CRC32 (same settings as the kernel's own)
xz --check=crc32 --lzma2=dict=1MiB -c "$SRC/monster_abra.ko" > "$DEST/monster_abra.ko.xz"
depmod -a "$KVER"

echo "==> Reloading"
systemctl stop thermal-kbd 2>/dev/null || true
modprobe -r monster_abra 2>/dev/null || true
modprobe monster_abra
# UPower and tuned-ppd only look for the LED / platform_profile at startup
systemctl try-restart upower 2>/dev/null || true
systemctl try-restart tuned-ppd 2>/dev/null || true
systemctl start thermal-kbd 2>/dev/null || true

echo "==> Done: $(modinfo -F parm monster_abra)"
echo "    Sensor cache: $(cat /sys/module/monster_abra/parameters/sensor_cache_ms) ms"
[ -e "$DEST/monster_abra.ko.xz.bak" ] && echo "    Previous module backed up as $DEST/monster_abra.ko.xz.bak"
exit 0
