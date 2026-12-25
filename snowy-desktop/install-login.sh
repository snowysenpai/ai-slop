#!/bin/bash
# Makes Snowy the login screen, instead of the one that the system has now. Needs root:
#   sudo ./install-login.sh
#   sudo snowy-login --undo     back to the old one, also from a text console (Ctrl+Alt+F3)
#   sudo snowy-login --remove   the same, and deletes the copies of the programs
# The old one stays installed and takes over by itself if this one cannot start. Changes count from the next restart on;
# the session that is running is left alone.
set -euo pipefail

lib=/usr/local/libexec/snowy
shared=/var/lib/snowy-greeter
config=/etc/greetd/config.toml
drop_in=/etc/systemd/system/greetd.service.d/snowy.conf
state=/etc/greetd/before-snowy

[ "$(id -u)" = 0 ] || { echo "Run it with sudo." >&2; exit 1; }

if [ "${1:-}" = --undo ] || [ "${1:-}" = --remove ]; then
    old=$(cat "$state" 2>/dev/null || true)
    [ -n "$old" ] || { echo "Which login screen was there before is not known, nothing changed." >&2; exit 1; }
    systemctl cat "$old" >/dev/null || { echo "$old is not installed, nothing changed." >&2; exit 1; }
    systemctl disable greetd.service || true
    systemctl enable --force "$old"
    if [ "$1" = --remove ]; then
        rm -rf "$lib" "$shared" "$drop_in"
        [ ! -e "$config.before-snowy" ] || mv -f "$config.before-snowy" "$config"
        systemctl daemon-reload
        rm -f "$state" /usr/local/sbin/snowy-login
    fi
    echo "After a restart, $old is the login screen again."
    exit 0
fi

cd "$(dirname "$(readlink -f "$0")")"
user=${SUDO_USER:-}
[ -n "$user" ] && [ "$user" != root ] || { echo "Run it with sudo from your own account." >&2; exit 1; }
programs=(snowy-compositor snowy-lock snowy-theme)
for program in "${programs[@]}"; do
    [ -x "target/release/$program" ] || { echo "Run ./install.sh first, without sudo." >&2; exit 1; }
done
old=$(basename "$(readlink -f /etc/systemd/system/display-manager.service || true)")

if ! command -v greetd >/dev/null; then
    command -v dnf >/dev/null || { echo "Install greetd first." >&2; exit 1; }
    dnf install greetd
fi
# Its user has another name on some systems.
greeter=
for name in greetd _greetd greeter; do
    if id "$name" >/dev/null 2>&1; then greeter=$name; break; fi
done
[ -n "$greeter" ] || { echo "There is no user for greetd." >&2; exit 1; }

install -d -m 755 "$lib"
for file in "${programs[@]/#/target/release/}" data/snowy-greeter data/snowy-start; do
    install -m 755 "$file" "$lib/.new"
    mv -f "$lib/.new" "$lib/$(basename "$file")"
done
install -m 755 install-login.sh /usr/local/sbin/snowy-login
# SELinux only lets the login service run what is labelled as a program.
if command -v semanage >/dev/null; then
    semanage fcontext -a -t bin_t "$lib(/.*)?" 2>/dev/null || semanage fcontext -m -t bin_t "$lib(/.*)?"
fi
# Written by the user at every sign-in, read by the login screen.
install -d -m 755 -o "$user" -g "$(id -gn "$user")" "$shared"
if command -v restorecon >/dev/null; then
    restorecon -R "$lib" "$shared" /usr/local/sbin/snowy-login
fi
home=$(getent passwd "$user" | cut -d: -f6)
runuser -u "$user" -- env HOME="$home" USER="$user" XDG_CONFIG_HOME="$home/.config" "$lib/snowy-theme" --share ||
    echo "The wallpaper could not be copied; the next sign-in tries again."

[ -e "$config.before-snowy" ] || [ ! -e "$config" ] || cp -p "$config" "$config.before-snowy"
cat > "$config" <<END
# Written by install-login.sh of the Snowy desktop. The one from before is $config.before-snowy
[terminal]
vt = 1

[default_session]
command = "$lib/snowy-greeter"
user = "$greeter"
END
chmod 644 "$config"

if [ -n "$old" ] && [ "$old" != greetd.service ]; then
    echo "$old" > "$state"
fi
old=$(cat "$state" 2>/dev/null || true)
install -d -m 755 "$(dirname "$drop_in")"
{
    echo "[Unit]"
    echo "# If the login screen fails again and again, the old one takes over."
    [ -z "$old" ] || echo "OnFailure=$old"
    echo "StartLimitIntervalSec=60"
    echo "StartLimitBurst=3"
} > "$drop_in"
if command -v restorecon >/dev/null; then
    restorecon -R /etc/greetd "$(dirname "$drop_in")"
fi
systemctl daemon-reload
[ -z "$old" ] || systemctl disable "$old"
systemctl enable --force greetd.service

echo
echo "Done. After a restart, Snowy asks for the password."
echo "Back to ${old:-the old one}: sudo snowy-login --undo   (Ctrl+Alt+F3 opens a text console)"
