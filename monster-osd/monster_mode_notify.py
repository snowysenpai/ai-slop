#!/usr/bin/env python3
"""Monster OSD'leri: fan tuşu modu, Fn klavye ışığı ve Windows tuşu kilidi.

- Modu EC kendisi değiştiriyor (0xA0 ofis <-> 0x20 oyun); odm_profile
  saniyede bir okunur, değişince ortada OSD gösterilir.
- Fn ile klavye ışığı değişince sürücü brightness_hw_changed'i günceller;
  poll() ile anında yakalanıp KDE'nin klavye parlaklığı OSD'si gösterilir.
- Windows tuşu kilidi değişince (uygulamadan ya da Fn kısayolundan) sürücü
  super_key_lock'u bildirir; aynı poll() döngüsünde yakalanır.
Root gerekmez.
"""

import glob
import os
import select
import subprocess
import time

PATTERN = "/sys/bus/wmi/devices/ABBC0F6F-*/control/odm_profile"
KBD_LED = "/sys/class/leds/monster:rgb:kbd_backlight"
SUPER_KEY_PATTERN = "/sys/bus/wmi/devices/ABBC0F6F-*/control/super_key_lock"

MODES = {
    "power_save": ("Ofis modu", "🤫 Sessiz ve serin", "battery-profile-powersave"),
    "gaming": ("Oyun modu", "🔥 Tam performans", "input-gaming"),
    "enthusiast": ("Enthusiast", "Performans profili", "battery-profile-performance"),
    "overboost": ("Overboost", "En yüksek performans", "battery-profile-performance"),
}


def read_profile():
    for path in glob.glob(PATTERN):
        try:
            with open(path) as f:
                return f.read().strip()
        except OSError:
            pass
    return None  # sürücü yüklü değil ya da yeniden yükleniyor


def show_osd(icon, text):
    """Ekranın ortasında, ses göstergesi gibi KDE OSD'si göster."""
    cmd = ["gdbus", "call", "--session", "--dest", "org.kde.plasmashell",
           "--object-path", "/org/kde/osdService",
           "--method", "org.kde.osdService.showText", icon, text]
    try:
        return subprocess.run(cmd, capture_output=True, timeout=5).returncode == 0
    except (OSError, subprocess.TimeoutExpired):
        return False


def osd(profile):
    title, _, icon = MODES.get(profile, ("Bilinmeyen mod", profile, "dialog-question"))
    return show_osd(icon, title)


def notify(profile, replace_id):
    if osd(profile):
        return replace_id
    # Plasma yoksa (ya da OSD servisi cevap vermezse) normal bildirime düş
    title, body, icon = MODES.get(profile, ("Bilinmeyen mod", profile, "dialog-question"))
    cmd = ["notify-send", "-a", "Monster", "-i", icon, "-t", "2500", "-p",
           title, body]
    if replace_id:
        cmd[1:1] = ["-r", replace_id]  # önceki bildirimin üstüne yaz, üst üste yığılmasın
    try:
        out = subprocess.run(cmd, capture_output=True, text=True, timeout=5)
        return out.stdout.strip() or replace_id
    except (OSError, subprocess.TimeoutExpired):
        return replace_id


def kbd_osd(percent):
    cmd = ["gdbus", "call", "--session", "--dest", "org.kde.plasmashell",
           "--object-path", "/org/kde/osdService",
           "--method", "org.kde.osdService.keyboardBrightnessChanged", str(percent)]
    try:
        subprocess.run(cmd, capture_output=True, timeout=5)
    except (OSError, subprocess.TimeoutExpired):
        pass


class SysfsWatch:
    """A sysfs attribute the driver sysfs_notify()s; reopened if the driver reloads."""

    def __init__(self, pattern, on_change):
        self.pattern = pattern
        self.on_change = on_change
        self.fd = None

    def ensure_open(self):
        if self.fd is not None:
            return True
        paths = glob.glob(self.pattern)
        if not paths:
            return False
        try:
            self.fd = os.open(paths[0], os.O_RDONLY)
        except OSError:
            return False
        try:
            self._read()  # sysfs poll: read once before waiting
        except OSError:
            pass          # brightness_hw_changed: ENODATA until the first change
        return True

    def _read(self):
        os.lseek(self.fd, 0, os.SEEK_SET)
        return os.read(self.fd, 64).decode().strip()

    def changed(self):
        try:
            self.on_change(self._read())
        except (OSError, ValueError):
            self.close()  # driver went away; reopen later

    def close(self):
        if self.fd is not None:
            os.close(self.fd)
        self.fd = None


def kbd_changed(value):
    with open(os.path.join(KBD_LED, "max_brightness")) as f:
        maximum = int(f.read()) or 1
    kbd_osd(round(int(value) * 100 / maximum))


def super_key_changed(value):
    if value == "1":
        show_osd("object-locked", "Windows tuşu kilitli")
    elif value == "0":
        show_osd("object-unlocked", "Windows tuşu açık")


def main():
    last = read_profile()
    replace_id = None
    watches = [
        SysfsWatch(os.path.join(KBD_LED, "brightness_hw_changed"), kbd_changed),
        SysfsWatch(SUPER_KEY_PATTERN, super_key_changed),
    ]
    next_profile_check = time.monotonic() + 1
    while True:
        timeout_ms = max(0, int((next_profile_check - time.monotonic()) * 1000))
        poller = select.poll()
        by_fd = {}
        for watch in watches:
            if watch.ensure_open():
                poller.register(watch.fd, select.POLLPRI | select.POLLERR)
                by_fd[watch.fd] = watch
        if by_fd:
            for fd, _ in poller.poll(timeout_ms):
                by_fd[fd].changed()
        else:
            time.sleep(timeout_ms / 1000)

        if time.monotonic() < next_profile_check:
            continue
        next_profile_check = time.monotonic() + 1
        current = read_profile()
        if current and last and current != last:
            replace_id = notify(current, replace_id)
        if current:
            last = current


if __name__ == "__main__":
    main()
